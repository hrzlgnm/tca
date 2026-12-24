// Copyright 2026 hrzlgnm
// SPDX-License-Identifier: MIT

import { fireEvent, render, screen } from '@testing-library/svelte'
import { expect, test, vi } from 'vitest'
import Accounts from '../Accounts.svelte'
import { useFakeCore, type Args } from './testing'

const { serve } = useFakeCore()

const field = (name: RegExp) => screen.getByLabelText(name) as HTMLInputElement
const advancedBox = () => screen.getByRole('checkbox', { name: /^advanced$/i }) as HTMLInputElement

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
          aliasAddresses: [],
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
        aliasAddresses: [],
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
        aliasAddresses: [],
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

test('a second Log in waits for the first to finish', async () => {
  let reply: (value: unknown) => void = () => {}
  const calls = serve({
    list_accounts: () => [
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

test('a running removal marks Remove unavailable', async () => {
  let release!: () => void
  const gate = new Promise<void>((resolve) => (release = resolve))
  serve({
    list_accounts: () => [
      {
        id: 7,
        emailAddress: 'Work',
        aliasAddresses: [],
        url: 'https://dav.example.org/',
        username: 'ada',
        calendars: 1,
        needsLogin: false,
        unsyncedChanges: 0,
      },
    ],
    remove_account: async () => {
      await gate
      throw { kind: 'network', message: 'the server went away' }
    },
  })
  render(Accounts)
  const remove = await screen.findByRole('button', { name: 'Remove Work' })
  expect(remove.getAttribute('aria-disabled')).toBe('false')
  await fireEvent.click(remove)
  await vi.waitFor(() => expect(remove.getAttribute('aria-disabled')).toBe('true'))
  release()
  await screen.findByText('the server went away')
  await vi.waitFor(() => expect(remove.getAttribute('aria-disabled')).toBe('false'))
})

test('a changed server forgets the last lookup failure', async () => {
  serve({
    list_accounts: () => [],
    preview_account_setup: () => {
      throw { kind: 'validation', message: 'no CalDAV there', tried: ['https://a.example/: 404'] }
    },
  })
  render(Accounts)
  const address = field(/add calendar via email or server/i)
  await fireEvent.input(address, { target: { value: 'ada@a.example' } })
  await fireEvent.click(screen.getByRole('button', { name: /continue/i }))
  expect(await screen.findByText('no CalDAV there')).toBeTruthy()
  await fireEvent.input(address, { target: { value: 'ada@b.example' } })
  expect(screen.queryByText('no CalDAV there')).toBeNull()
})

const anAccount = (over: Record<string, unknown> = {}) => ({
  id: 7,
  emailAddress: 'Work',
  aliasAddresses: [],
  url: 'https://dav.example.org/',
  username: 'ada',
  calendars: 1,
  needsLogin: false,
  unsyncedChanges: 0,
  ...over,
})

test('focus follows the setup form through Continue and Add Account', async () => {
  let accounts: unknown[] = []
  serve({
    list_accounts: () => accounts,
    preview_account_setup: () => ({ url: 'https://dav.example.org/', via: 'wellKnown' }),
    add_account: () => {
      accounts = [anAccount({ id: 1, emailAddress: 'ada@example.org' })]
      return { id: 1, url: 'https://dav.example.org/', calendars: ['Work'] }
    },
  })
  render(Accounts)
  const address = field(/add calendar via email or server/i)
  await fireEvent.input(address, { target: { value: 'ada@example.org' } })
  const proceed = screen.getByRole('button', { name: /continue/i })
  proceed.focus()
  await fireEvent.click(proceed)
  // The found server asks for its password next.
  await vi.waitFor(() => expect(document.activeElement).toBe(field(/app password/i)))

  await fireEvent.input(field(/app password/i), { target: { value: 's3cret' } })
  await fireEvent.click(screen.getByRole('button', { name: /add account/i }))
  // A new Account starts over at the address.
  await screen.findByText(/added with/i)
  await vi.waitFor(() => expect(document.activeElement).toBe(address))
})

test('a failed lookup puts focus on the field to fix: the address, or Advanced when it opens', async () => {
  let tried: string[] = []
  serve({
    list_accounts: () => [],
    preview_account_setup: () => {
      throw { kind: 'network', message: 'no server there', tried }
    },
  })
  render(Accounts)
  const address = field(/add calendar via email or server/i)
  await fireEvent.input(address, { target: { value: 'ada@example.org' } })
  const proceed = screen.getByRole('button', { name: /continue/i })
  proceed.focus()
  await fireEvent.click(proceed)
  await screen.findByRole('alert')
  await vi.waitFor(() => expect(document.activeElement).toBe(address))

  // Discovery tried URLs and opened Advanced: the server URL is what to fix.
  tried = ['https://example.org/.well-known/caldav: 404']
  proceed.focus()
  await fireEvent.click(proceed)
  await vi.waitFor(() => expect(document.activeElement).toBe(field(/advanced: server url/i)))
})

test('a failed Add Account puts focus on the app password', async () => {
  serve({
    list_accounts: () => [],
    preview_account_setup: () => ({ url: 'https://dav.example.org/', via: 'wellKnown' }),
    add_account: () => {
      throw { kind: 'needsLogin', message: 'wrong password' }
    },
  })
  render(Accounts)
  await fireEvent.input(field(/add calendar via email or server/i), {
    target: { value: 'ada@example.org' },
  })
  await fireEvent.click(screen.getByRole('button', { name: /continue/i }))
  const password = await screen.findByLabelText(/app password/i)
  await fireEvent.input(password, { target: { value: 'nope' } })
  const add = screen.getByRole('button', { name: /add account/i })
  add.focus()
  await fireEvent.click(add)
  await screen.findByText('wrong password')
  await vi.waitFor(() => expect(document.activeElement).toBe(password))
})

test('focus stays in the row after Log in: on Remove once it worked, on the password when not', async () => {
  let needsLogin = true
  let refuse = true
  serve({
    list_accounts: () => [anAccount({ needsLogin })],
    log_in_again: () => {
      if (refuse) throw { kind: 'needsLogin', message: 'wrong password' }
      needsLogin = false
      return null
    },
  })
  render(Accounts)
  const password = await screen.findByLabelText(/new password for work/i)
  await fireEvent.input(password, { target: { value: 'nope' } })
  const logIn = screen.getByRole('button', { name: /log in/i })
  logIn.focus()
  await fireEvent.click(logIn)
  await screen.findByText('wrong password')
  await vi.waitFor(() => expect(document.activeElement).toBe(password))

  refuse = false
  await fireEvent.click(logIn)
  await vi.waitFor(() => expect(screen.queryByText(/needs login/i)).toBeNull())
  await vi.waitFor(() =>
    expect(document.activeElement).toBe(screen.getByRole('button', { name: 'Remove Work' })),
  )
})

test('removing an Account leaves focus on the setup address, not the page', async () => {
  let accounts = [anAccount()]
  serve({
    list_accounts: () => accounts,
    remove_account: () => {
      accounts = []
      return null
    },
  })
  render(Accounts)
  const remove = await screen.findByRole('button', { name: 'Remove Work' })
  remove.focus()
  await fireEvent.click(remove)
  await vi.waitFor(() => expect(screen.queryByText('Work')).toBeNull())
  await vi.waitFor(() =>
    expect(document.activeElement).toBe(field(/add calendar via email or server/i)),
  )
})

test('a failed Add Account that is not a wrong login puts focus on Add Account', async () => {
  serve({
    list_accounts: () => [],
    preview_account_setup: () => ({ url: 'https://dav.example.org/', via: 'wellKnown' }),
    add_account: () => {
      throw { kind: 'network', message: 'the server went away' }
    },
  })
  render(Accounts)
  await fireEvent.input(field(/add calendar via email or server/i), {
    target: { value: 'ada@example.org' },
  })
  await fireEvent.click(screen.getByRole('button', { name: /continue/i }))
  await fireEvent.input(await screen.findByLabelText(/app password/i), {
    target: { value: 's3cret' },
  })
  const add = screen.getByRole('button', { name: /add account/i })
  add.focus()
  await fireEvent.click(add)
  await screen.findByText('the server went away')
  await vi.waitFor(() => expect(document.activeElement).toBe(add))
})

test('a refused Log in leaves focus where the user tabbed to meanwhile', async () => {
  let release!: () => void
  const gate = new Promise<void>((resolve) => (release = resolve))
  serve({
    list_accounts: () => [anAccount({ needsLogin: true })],
    log_in_again: async () => {
      await gate
      throw { kind: 'needsLogin', message: 'wrong password' }
    },
  })
  render(Accounts)
  await fireEvent.input(await screen.findByLabelText(/new password for work/i), {
    target: { value: 'nope' },
  })
  const logIn = screen.getByRole('button', { name: /log in/i })
  logIn.focus()
  await fireEvent.click(logIn)
  const remove = screen.getByRole('button', { name: 'Remove Work' })
  remove.focus()
  release()
  await screen.findByText('wrong password')
  await new Promise((resolve) => setTimeout(resolve))
  expect(document.activeElement).toBe(remove)
})
