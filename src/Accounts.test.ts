// Copyright 2026 hrzlgnm
// SPDX-License-Identifier: MIT

import { fireEvent, render, screen } from '@testing-library/svelte'
import { expect, test, vi } from 'vitest'
import Accounts from './Accounts.svelte'
import { oneAccount, useFakeCore } from './accounts/testing'

const { serve, core } = useFakeCore()

const field = (name: RegExp) => screen.getByLabelText(name) as HTMLInputElement

test('a failed initial Account load replaces the loading message with the error', async () => {
  let reject: ((reason: unknown) => void) | undefined
  serve({
    list_accounts: () => new Promise((_, fail) => (reject = fail)),
  })
  render(Accounts)
  expect(screen.getByRole('status').textContent).toBe('Loading accounts…')
  await vi.waitFor(() => expect(reject).toBeDefined())
  reject?.({ kind: 'store', message: 'the store is busy', tried: [] })
  expect(await screen.findByRole('alert')).toHaveProperty('textContent', 'the store is busy')
  expect(screen.queryByText('Loading accounts…')).toBeNull()
})

test('the subscription field stays in view once the lists above it load', async () => {
  // jsdom has no layout, so no scrollIntoView: record what was loaded when it was asked for.
  const scrolled: { id: string; loaded: boolean }[] = []
  Element.prototype.scrollIntoView = function (this: Element) {
    scrolled.push({ id: this.id, loaded: screen.queryByText('Work') !== null })
  }
  try {
    let resolve: ((accounts: unknown) => void) | undefined
    serve({ list_accounts: () => new Promise((done) => (resolve = done)) })
    render(Accounts, { focus: 'subscribe' })
    const url = field(/calendar url/i)
    await vi.waitFor(() => expect(document.activeElement).toBe(url))
    await vi.waitFor(() => expect(resolve).toBeDefined())

    resolve?.([oneAccount])
    await screen.findByText('Work')
    await vi.waitFor(() => expect(scrolled.at(-1)).toEqual({ id: url.id, loaded: true }))
    expect(document.activeElement).toBe(url)
  } finally {
    delete (Element.prototype as Partial<Element>).scrollIntoView
  }
})

test('a calendarChanged event refreshes the list, surfacing a background needs-login', async () => {
  let needsLogin = false
  serve({
    list_accounts: () => [
      {
        id: 1,
        emailAddress: 'ada@example.org',
        aliasAddresses: [],
        url: 'https://dav.example.org/',
        username: 'ada',
        calendars: 2,
        needsLogin,
        unsyncedChanges: 0,
      },
    ],
  })
  render(Accounts)
  expect(await screen.findByText('ada@example.org')).toBeTruthy()
  expect(screen.queryByLabelText(/new password for/i)).toBeNull()

  // A background sync is refused for login and marks the Account; the
  // run end announces calendarChanged, and the open view must show the
  // re-login form without a remount.
  needsLogin = true
  await core().emit('calendarChanged', { calendarIds: [] })
  expect(await screen.findByLabelText(/new password for/i)).toBeTruthy()
})

test('sync activity snapshots do not reload Accounts settings', async () => {
  const calls = serve({ list_accounts: () => [] })
  render(Accounts)
  const reads = () => calls.filter(([cmd]) => cmd === 'list_accounts').length
  await vi.waitFor(() => expect(reads()).toBe(1))

  await core().emit('syncStatusChanged', {
    active: true,
    calendarIds: [1],
    timeTracking: false,
    planned: 2,
    completed: 0,
  })
  await new Promise((resolve) => setTimeout(resolve))

  expect(reads()).toBe(1)
})

test('an older Account list arriving late does not replace a newer one', async () => {
  const replies: ((value: unknown) => void)[] = []
  serve({
    list_accounts: () => new Promise((resolve) => replies.push(resolve)),
    preview_account_setup: () => ({ url: 'https://dav.example.org/', via: 'wellKnown' }),
    add_account: () => ({ id: 1, url: 'https://dav.example.org/', calendars: ['Work'] }),
  })
  render(Accounts)
  await vi.waitFor(() => expect(replies.length).toBe(1))

  await fireEvent.input(field(/add calendar via email or server/i), {
    target: { value: 'ada@example.org' },
  })
  await fireEvent.click(screen.getByRole('button', { name: /continue/i }))
  await fireEvent.input(await screen.findByLabelText(/app password/i), { target: { value: 'pw' } })
  await fireEvent.click(screen.getByRole('button', { name: /add account/i }))
  await vi.waitFor(() => expect(replies.length).toBe(2))

  const account = {
    id: 1,
    emailAddress: 'ada@example.org',
    aliasAddresses: [],
    url: 'https://dav.example.org/',
    username: 'ada',
    calendars: 1,
    needsLogin: false,
    unsyncedChanges: 0,
  }
  replies[1]([account])
  expect(await screen.findByText('ada@example.org', { selector: '.name' })).toBeTruthy()
  replies[0]([])
  await new Promise((resolve) => setTimeout(resolve, 20))
  expect(screen.queryByText('ada@example.org', { selector: '.name' })).toBeTruthy()
})

test('a failed Account list says so until a later list arrives', async () => {
  let lists = 0
  serve({
    list_accounts: () => {
      lists += 1
      if (lists === 2) throw { kind: 'store', message: 'the store is busy', tried: [] }
      return [
        {
          id: 7,
          emailAddress: 'Work',
          aliasAddresses: [],
          url: 'https://dav.example.org/',
          username: 'ada',
          calendars: 1,
          needsLogin: true,
          unsyncedChanges: 0,
        },
      ]
    },
    log_in_again: () => null,
  })
  render(Accounts)
  const logIn = async () => {
    await fireEvent.input(field(/new password for work/i), { target: { value: 'n3w' } })
    await fireEvent.click(screen.getByRole('button', { name: /log in/i }))
  }

  await screen.findByText(/needs login/i)
  await logIn()
  expect(await screen.findByText('the store is busy')).toBeTruthy()
  await logIn()
  await vi.waitFor(() => expect(lists).toBe(3))
  await vi.waitFor(() => expect(screen.queryByText('the store is busy')).toBeNull())
})

test('a failed Calendar list does not discard the Accounts that loaded', async () => {
  serve({
    list_accounts: () => [oneAccount],
    list_calendars: () => {
      throw new Error('calendars boom')
    },
  })
  render(Accounts)

  expect(await screen.findByText('Work')).toBeTruthy()
  expect(await screen.findByRole('alert')).toBeTruthy()
})

test.each([
  { list: 'no Account', accounts: [] },
  { list: 'an existing Account', accounts: [oneAccount] },
])('with $list, the setup form comes before everything it lists', async ({ accounts }) => {
  serve({ list_accounts: () => accounts })
  const { container } = render(Accounts)
  await vi.waitFor(() => expect(screen.queryByText('Loading accounts…')).toBeNull())

  // Preferences are not Accounts' to show.
  for (const name of ['Categories', 'Known words', 'Reminders']) {
    expect(screen.queryByRole('heading', { name })).toBeNull()
  }
  const later = [screen.getByRole('heading', { name: 'Subscriptions' })]
  if (accounts.length) {
    later.unshift(screen.getByText(oneAccount.emailAddress, { selector: '.name' }))
  }
  const order = [
    screen.getByRole('heading', { name: 'Accounts' }),
    field(/add calendar via email or server/i),
    ...later,
  ]
  const inDocument = [...container.querySelectorAll<HTMLElement>('*')]
  expect(inDocument.filter((element) => order.includes(element))).toEqual(order)
})

test('a failed Account list says so above the setup form', async () => {
  serve({
    list_accounts: () => {
      throw { kind: 'store', message: 'the store is busy', tried: [] }
    },
  })
  render(Accounts)
  const alert = await screen.findByRole('alert')
  const address = field(/add calendar via email or server/i)
  expect(alert.compareDocumentPosition(address) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy()
})
