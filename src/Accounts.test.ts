// Copyright 2026 hrzlgnm
// SPDX-License-Identifier: MIT

import { fireEvent, render, screen, within } from '@testing-library/svelte'
import { expect, test, vi } from 'vitest'
import Accounts from './Accounts.svelte'
import type { CalendarView } from './api'
import { calendarRow, oneAccount, useFakeCore, type Args } from './accounts/testing'

const { serve, core } = useFakeCore()

const field = (name: RegExp) => screen.getByLabelText(name) as HTMLInputElement
const advancedBox = () => screen.getByRole('checkbox', { name: /^advanced$/i }) as HTMLInputElement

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

test('a calendarChanged event refreshes the list, surfacing a background needs-login', async () => {
  let needsLogin = false
  serve({
    list_accounts: () => [
      {
        id: 1,
        emailAddress: 'ada@example.org',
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

test('an email fills the user name, the URL is shown, then the password adds the Account', async () => {
  let accounts: unknown[] = []
  const calls = serve({
    list_accounts: () => accounts,
    preview_account_setup: () => ({ url: 'https://dav.example.org/', via: 'wellKnown' }),
    add_account: () => {
      accounts = [
        {
          id: 1,
          emailAddress: 'ada@example.org',
          url: 'https://dav.example.org/',
          username: 'ada',
          calendars: 2,
          needsLogin: false,
          unsyncedChanges: 0,
        },
      ]
      return { id: 1, url: 'https://dav.example.org/', calendars: ['Work', 'Home'] }
    },
  })
  render(Accounts)

  await fireEvent.input(field(/add calendar via email or server/i), {
    target: { value: 'ada@example.org' },
  })
  expect(field(/user name/i).value).toBe('ada')
  await fireEvent.click(screen.getByRole('button', { name: /continue/i }))

  expect(await screen.findByText('https://dav.example.org/')).toBeTruthy()
  await fireEvent.input(field(/app password/i), { target: { value: 's3cret' } })
  await fireEvent.click(screen.getByRole('button', { name: /add account/i }))

  expect(await screen.findByText(/added with Work, Home/i)).toBeTruthy()
  expect(advancedBox().checked).toBe(false)
  expect(screen.queryByLabelText(/server url/i)).toBeNull()
  expect(await screen.findByText('ada@example.org')).toBeTruthy()
  expect(calls.find(([cmd]) => cmd === 'add_account')?.[1]).toMatchObject({
    form: { address: 'ada@example.org', username: 'ada', advancedUrl: null },
    url: 'https://dav.example.org/',
    password: 's3cret',
  })
})

test('when discovery fails the Advanced URL field opens and says what failed', async () => {
  serve({
    list_accounts: () => [],
    preview_account_setup: (args: Args) => {
      if ((args.form as Args).advancedUrl)
        return { url: 'https://posteo.de:8443/', via: 'advanced' }
      throw {
        kind: 'validation',
        message: 'no calendar server was found',
        tried: ['https://posteo.de/.well-known/caldav: the server answered 404 Not Found'],
      }
    },
  })
  render(Accounts)

  expect(screen.queryByLabelText(/server url/i)).toBeNull()
  await fireEvent.input(field(/add calendar via email or server/i), {
    target: { value: 'ada@posteo.de' },
  })
  await fireEvent.click(screen.getByRole('button', { name: /continue/i }))

  expect(await screen.findByText(/well-known\/caldav: the server answered 404/)).toBeTruthy()
  expect(advancedBox().checked).toBe(true)
  await fireEvent.input(field(/server url/i), { target: { value: 'https://posteo.de:8443/' } })
  await fireEvent.click(screen.getByRole('button', { name: /continue/i }))
  expect(await screen.findByText('https://posteo.de:8443/')).toBeTruthy()
})

test('an Account that needs login says so and takes a new password', async () => {
  let needsLogin = true
  const calls = serve({
    list_accounts: () => [
      {
        id: 7,
        emailAddress: 'Work',
        url: 'https://dav.example.org/',
        username: 'ada',
        calendars: 1,
        needsLogin,
        unsyncedChanges: 0,
      },
    ],
    log_in_again: () => {
      needsLogin = false
      return null
    },
  })
  render(Accounts)

  expect(await screen.findByText(/needs login/i)).toBeTruthy()
  await fireEvent.input(field(/new password for work/i), { target: { value: 'n3w' } })
  await fireEvent.click(screen.getByRole('button', { name: /log in/i }))

  await vi.waitFor(() => expect(screen.queryByText(/needs login/i)).toBeNull())
  expect(calls.find(([cmd]) => cmd === 'log_in_again')?.[1]).toMatchObject({
    id: 7,
    password: 'n3w',
  })
})

test('removing an Account with unsynced changes warns first and keeps it when declined', async () => {
  const calls = serve({
    list_accounts: () => [
      {
        id: 3,
        emailAddress: 'Work',
        url: 'https://dav.example.org/',
        username: 'ada',
        calendars: 1,
        needsLogin: false,
        unsyncedChanges: 2,
      },
    ],
    remove_account: () => null,
  })
  const confirm = vi.spyOn(window, 'confirm').mockReturnValue(false)
  render(Accounts)

  await fireEvent.click(await screen.findByRole('button', { name: /remove work/i }))
  expect(confirm).toHaveBeenCalledWith(expect.stringMatching(/2 changes in Work .* not synced/i))
  expect(calls.some(([cmd]) => cmd === 'remove_account')).toBe(false)

  confirm.mockReturnValue(true)
  await fireEvent.click(screen.getByRole('button', { name: /remove work/i }))
  await vi.waitFor(() => expect(calls.some(([cmd]) => cmd === 'remove_account')).toBe(true))
})

test('the form is locked while the server is looked up, and a changed address forgets the password', async () => {
  let reply: (value: unknown) => void = () => {}
  serve({
    list_accounts: () => [],
    preview_account_setup: () => new Promise((resolve) => (reply = resolve)),
  })
  render(Accounts)

  await fireEvent.input(field(/add calendar via email or server/i), {
    target: { value: 'ada@example.org' },
  })
  await fireEvent.click(screen.getByRole('button', { name: /continue/i }))
  await vi.waitFor(() =>
    expect(field(/add calendar via email or server/i).matches(':disabled')).toBe(true),
  )
  expect(advancedBox().matches(':disabled')).toBe(true)

  reply({ url: 'https://dav.example.org/', via: 'wellKnown' })
  await vi.waitFor(() =>
    expect(field(/add calendar via email or server/i).matches(':disabled')).toBe(false),
  )
  await fireEvent.input(field(/app password/i), { target: { value: 's3cret' } })
  await fireEvent.input(field(/add calendar via email or server/i), {
    target: { value: 'ada@other.example' },
  })
  expect(screen.queryByLabelText(/app password/i)).toBeNull()

  await fireEvent.click(screen.getByRole('button', { name: /continue/i }))
  reply({ url: 'https://dav.other.example/', via: 'wellKnown' })
  await vi.waitFor(() => expect(field(/app password/i).value).toBe(''))
})

test('when the found server lists no calendars the refusal is shown', async () => {
  serve({
    list_accounts: () => [],
    preview_account_setup: () => ({ url: 'https://example.org/', via: 'input' }),
    add_account: () => {
      throw {
        kind: 'validation',
        message: 'https://example.org/ has no calendars for events',
      }
    },
  })
  render(Accounts)

  await fireEvent.input(field(/add calendar via email or server/i), {
    target: { value: 'https://example.org/' },
  })
  await fireEvent.click(screen.getByRole('button', { name: /continue/i }))
  await fireEvent.input(await screen.findByLabelText(/app password/i), { target: { value: 'pw' } })
  expect(screen.queryByLabelText(/server url/i)).toBeNull()
  await fireEvent.click(screen.getByRole('button', { name: /add account/i }))

  expect(await screen.findByText(/has no calendars for events/)).toBeTruthy()
  // No discovery attempts to show: Advanced stays as the user left it.
  expect(advancedBox().checked).toBe(false)
  expect(screen.queryByLabelText(/server url/i)).toBeNull()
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

test('a changed user name forgets the typed password', async () => {
  serve({
    list_accounts: () => [],
    preview_account_setup: () => ({ url: 'https://dav.example.org/', via: 'wellKnown' }),
  })
  render(Accounts)

  await fireEvent.input(field(/add calendar via email or server/i), {
    target: { value: 'ada@example.org' },
  })
  await fireEvent.click(screen.getByRole('button', { name: /continue/i }))
  await fireEvent.input(await screen.findByLabelText(/app password/i), {
    target: { value: 's3cret' },
  })
  await fireEvent.input(field(/user name/i), { target: { value: 'bob' } })

  expect(field(/app password/i).value).toBe('')
  expect(screen.getByText('https://dav.example.org/')).toBeTruthy()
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

test('a second Log in waits for the first to finish', async () => {
  let reply: (value: unknown) => void = () => {}
  const calls = serve({
    list_accounts: () => [
      {
        id: 7,
        emailAddress: 'Work',
        url: 'https://dav.example.org/',
        username: 'ada',
        calendars: 1,
        needsLogin: true,
        unsyncedChanges: 0,
      },
    ],
    log_in_again: () => new Promise((resolve) => (reply = resolve)),
  })
  render(Accounts)

  await fireEvent.input(await screen.findByLabelText(/new password for work/i), {
    target: { value: 'old' },
  })
  const form = screen.getByRole('button', { name: /log in/i }).closest('form')!
  await fireEvent.submit(form)
  await vi.waitFor(() => expect(field(/new password for work/i).matches(':disabled')).toBe(true))
  await fireEvent.submit(form)

  expect(calls.filter(([cmd]) => cmd === 'log_in_again')).toHaveLength(1)
  reply(null)
  await vi.waitFor(() => expect(field(/new password for work/i).matches(':disabled')).toBe(false))
})

test('ticking Advanced shows the server URL field and Continue tries only that URL', async () => {
  const calls = serve({
    list_accounts: () => [],
    preview_account_setup: () => ({ url: 'https://dav.example.org/', via: 'advanced' }),
  })
  render(Accounts)
  const sent = () =>
    (calls.filter(([cmd]) => cmd === 'preview_account_setup').at(-1)?.[1].form as Args).advancedUrl

  expect(advancedBox().checked).toBe(false)
  expect(screen.queryByLabelText(/server url/i)).toBeNull()
  await fireEvent.input(field(/add calendar via email or server/i), {
    target: { value: 'ada@example.org' },
  })
  await fireEvent.click(advancedBox())
  // Ticked but left empty, Advanced still lets discovery run.
  await fireEvent.click(screen.getByRole('button', { name: /continue/i }))
  await screen.findByText('https://dav.example.org/')
  expect(sent()).toBeNull()
  await fireEvent.input(field(/server url/i), { target: { value: 'https://dav.example.org/' } })
  await fireEvent.click(screen.getByRole('button', { name: /continue/i }))
  await screen.findByText('https://dav.example.org/')
  expect(sent()).toBe('https://dav.example.org/')

  await fireEvent.click(advancedBox())
  expect(screen.queryByLabelText(/server url/i)).toBeNull()
  await fireEvent.click(screen.getByRole('button', { name: /continue/i }))
  await screen.findByText('https://dav.example.org/')
  expect(sent()).toBeNull()

  await fireEvent.click(advancedBox())
  expect(field(/server url/i).value).toBe('https://dav.example.org/')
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

test('toggling Advanced after a server was found forgets it and the password', async () => {
  serve({
    list_accounts: () => [],
    preview_account_setup: () => ({ url: 'https://dav.example.org/', via: 'wellKnown' }),
  })
  render(Accounts)

  await fireEvent.input(field(/add calendar via email or server/i), {
    target: { value: 'ada@example.org' },
  })
  await fireEvent.click(screen.getByRole('button', { name: /continue/i }))
  await fireEvent.input(await screen.findByLabelText(/app password/i), {
    target: { value: 's3cret' },
  })
  await fireEvent.click(advancedBox())

  expect(screen.queryByText('https://dav.example.org/')).toBeNull()
  expect(screen.queryByLabelText(/app password/i)).toBeNull()
  expect(screen.getByRole('button', { name: /continue/i })).toBeTruthy()
  await fireEvent.click(advancedBox())
  await fireEvent.click(screen.getByRole('button', { name: /continue/i }))
  await vi.waitFor(() => expect(field(/app password/i).value).toBe(''))
})

test('the Categories section lists Events and configured colours once, sorted', async () => {
  serve({
    list_accounts: () => [oneAccount],
    get_category_colors: () => [{ name: 'work', color: '#6e56cf' }],
    list_known_categories: () => ['Private', 'Work'],
  })
  render(Accounts)
  await screen.findByRole('group', { name: 'Colour of Private' })
  // `Work` and `work` are one Category: one row, the first spelling kept.
  expect(
    screen
      .getAllByRole('group', { name: /^Colour of / })
      .map((group) => group.getAttribute('aria-label')),
  ).toEqual(['Colour of Private', 'Colour of Work'])
})

test('a Category swatch saves at once, and None clears it', async () => {
  let colors = [{ name: 'Work', color: '#6e56cf' }]
  const calls = serve({
    list_accounts: () => [oneAccount],
    get_category_colors: () => colors,
    list_known_categories: () => ['Work'],
    set_category_color: (args: Args) => {
      const { name, color } = args as { name: string; color: string | null }
      colors = color === null ? colors.filter((one) => one.name !== name) : [{ name, color }]
      return null
    },
  })
  render(Accounts)

  const group = await screen.findByRole('group', { name: 'Colour of Work' })
  expect(
    within(group)
      .getByRole('button', { name: 'Use colour Violet for Work' })
      .getAttribute('aria-pressed'),
  ).toBe('true')
  await fireEvent.click(within(group).getByRole('button', { name: 'Use colour Pink for Work' }))
  await vi.waitFor(() =>
    expect(calls).toContainEqual(['set_category_color', { name: 'Work', color: '#d63f8c' }]),
  )
  await vi.waitFor(() =>
    expect(
      within(screen.getByRole('group', { name: 'Colour of Work' }))
        .getByRole('button', { name: 'Use colour Pink for Work' })
        .getAttribute('aria-pressed'),
    ).toBe('true'),
  )

  const none = () =>
    within(screen.getByRole('group', { name: 'Colour of Work' })).getByRole('button', {
      name: 'No colour for Work',
    })
  await vi.waitFor(() => expect(none().getAttribute('aria-disabled')).toBe('false'))
  await fireEvent.click(none())
  await vi.waitFor(() =>
    expect(calls).toContainEqual(['set_category_color', { name: 'Work', color: null }]),
  )
})

test('a custom Category colour saves on commit, releases None, and None clears it', async () => {
  let colors: { name: string; color: string }[] = []
  const calls = serve({
    list_accounts: () => [oneAccount],
    get_category_colors: () => colors,
    list_known_categories: () => ['Work'],
    set_category_color: (args: Args) => {
      const { name, color } = args as { name: string; color: string | null }
      colors = color === null ? [] : [{ name, color }]
      return null
    },
  })
  render(Accounts)

  const group = await screen.findByRole('group', { name: 'Colour of Work' })
  const custom = () =>
    within(screen.getByRole('group', { name: 'Colour of Work' })).getByLabelText(
      'Custom colour for Work',
    ) as HTMLInputElement
  const none = () =>
    within(screen.getByRole('group', { name: 'Colour of Work' })).getByRole('button', {
      name: 'No colour for Work',
    })

  // No colour yet: None stays pressed and the picker shows a neutral value.
  expect(none().getAttribute('aria-pressed')).toBe('true')
  expect(custom().value).toBe('#808080')
  expect(within(group).getAllByRole('button', { name: /Use colour .* for Work/ })).toHaveLength(7)

  await fireEvent.change(custom(), { target: { value: '#123456' } })
  await vi.waitFor(() =>
    expect(calls).toContainEqual(['set_category_color', { name: 'Work', color: '#123456' }]),
  )
  await vi.waitFor(() => expect(none().getAttribute('aria-pressed')).toBe('false'))
  expect(custom().classList.contains('active')).toBe(true)

  await vi.waitFor(() => expect(none().getAttribute('aria-disabled')).toBe('false'))
  await fireEvent.click(none())
  await vi.waitFor(() =>
    expect(calls).toContainEqual(['set_category_color', { name: 'Work', color: null }]),
  )
  await vi.waitFor(() => expect(custom().value).toBe('#808080'))
})

test('a failed custom Category colour falls back to the stored colour', async () => {
  serve({
    list_accounts: () => [oneAccount],
    get_category_colors: () => [{ name: 'Work', color: '#6e56cf' }],
    list_known_categories: () => ['Work'],
    set_category_color: () => {
      throw { kind: 'internal', message: 'category colour boom' }
    },
  })
  render(Accounts)

  await screen.findByRole('group', { name: 'Colour of Work' })
  const custom = () =>
    within(screen.getByRole('group', { name: 'Colour of Work' })).getByLabelText(
      'Custom colour for Work',
    ) as HTMLInputElement
  await fireEvent.change(custom(), { target: { value: '#123456' } })

  expect((await screen.findByRole('alert')).textContent?.trim()).toBe('category colour boom')
  await vi.waitFor(() => expect(custom().value).toBe('#6e56cf'))
})

test('a failed None save restores the stored colour even when the refresh fails', async () => {
  let reads = 0
  serve({
    list_accounts: () => [oneAccount],
    get_category_colors: () => {
      reads++
      if (reads > 1) throw new Error('colors boom')
      return [{ name: 'Work', color: '#6e56cf' }]
    },
    list_known_categories: () => ['Work'],
    set_category_color: () => {
      throw { kind: 'internal', message: 'none boom' }
    },
  })
  render(Accounts)

  const none = () =>
    within(screen.getByRole('group', { name: 'Colour of Work' })).getByRole('button', {
      name: 'No colour for Work',
    })
  await screen.findByRole('group', { name: 'Colour of Work' })
  await fireEvent.click(none())
  expect(await screen.findByText('none boom')).toBeTruthy()
  // The re-read failed too: the optimistic removal must still roll back.
  await vi.waitFor(() => expect(none().getAttribute('aria-pressed')).toBe('false'))
})

test('the Categories section hints when there is nothing to colour', async () => {
  serve({ list_accounts: () => [oneAccount] })
  render(Accounts)
  expect(await screen.findByText(/Categories on your Events/)).toBeTruthy()
})
