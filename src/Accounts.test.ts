// Copyright 2026 hrzlgnm
// SPDX-License-Identifier: MIT

import { clearMocks, mockIPC } from '@tauri-apps/api/mocks'
import { emit } from '@tauri-apps/api/event'
import { cleanup, fireEvent, render, screen, within } from '@testing-library/svelte'
import { afterEach, expect, test, vi } from 'vitest'
import Accounts from './Accounts.svelte'
import type { CalendarView } from './api'

type Args = Record<string, unknown>

function serve(handlers: Record<string, (args: Args) => unknown>) {
  const calls: [string, Args][] = []
  // Most tests predate the Calendar rows: default to no Calendars unless
  // a test serves its own.
  const all: typeof handlers = {
    list_calendars: () => [],
    get_category_colors: () => [],
    list_known_categories: () => [],
    ...handlers,
  }
  mockIPC(
    (cmd, args) => {
      calls.push([cmd, args as Args])
      const handler = all[cmd]
      if (!handler) throw new Error(`unexpected command ${cmd}`)
      return handler(args as Args)
    },
    { shouldMockEvents: true },
  )
  return calls
}

afterEach(async () => {
  // Unmount first, and let the view stop listening through the mocked
  // IPC, before clearMocks deletes the event internals it needs.
  cleanup()
  await new Promise((resolve) => setTimeout(resolve))
  clearMocks()
  vi.restoreAllMocks()
})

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
  await emit('calendarChanged', { calendarIds: [] })
  expect(await screen.findByLabelText(/new password for/i)).toBeTruthy()
})

test('sync activity snapshots do not reload Accounts settings', async () => {
  const calls = serve({ list_accounts: () => [] })
  render(Accounts)
  const reads = () => calls.filter(([cmd]) => cmd === 'list_accounts').length
  await vi.waitFor(() => expect(reads()).toBe(1))

  await emit('syncStatusChanged', {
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
    preview_account_setup: (args) => {
      if ((args.form as Args).advancedUrl)
        return { url: 'https://posteo.de:8443/', via: 'advanced' }
      throw {
        kind: 'needsServerUrl',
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

test('when the found server lists no calendars the Advanced URL field opens', async () => {
  serve({
    list_accounts: () => [],
    preview_account_setup: () => ({ url: 'https://example.org/', via: 'input' }),
    add_account: () => {
      throw {
        kind: 'noCalendars',
        message: 'https://example.org/ has no calendars for events',
        tried: [],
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
  expect(advancedBox().checked).toBe(true)
  expect(field(/server url/i)).toBeTruthy()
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

const calendarRow = (over: Partial<CalendarView> = {}): CalendarView => ({
  id: 1,
  accountId: 7,
  name: 'Work',
  serverName: 'Work',
  displayNameOverride: null,
  defaultReminder: null,
  calendarReminderTimed: null,
  calendarReminderAllDay: null,
  sourceRemindersSilenced: false,
  gone: false,
  disabled: false,
  readOnly: false,
  color: '#6e56cf',
  hidden: false,
  isDefault: false,
  ...over,
})

const oneAccount = {
  id: 7,
  emailAddress: 'Work',
  url: 'https://dav.example.org/',
  username: 'ada',
  calendars: 2,
  needsLogin: false,
  unsyncedChanges: 0,
}

test('a Calendar row shows badges, the differing server name, and toggles Disabled', async () => {
  let calendars = [
    calendarRow({
      name: 'My Work',
      serverName: 'Work',
      displayNameOverride: 'My Work',
      hidden: true,
    }),
    calendarRow({ id: 2, name: 'Old', gone: true }),
    calendarRow({ id: 3, name: 'Shared', readOnly: true }),
  ]
  const calls = serve({
    list_accounts: () => [oneAccount],
    list_calendars: () => calendars,
    set_calendar_disabled: (args) => {
      calendars = calendars.map((c) =>
        c.id === (args as Args).calendarId
          ? { ...c, disabled: (args as Args).disabled as boolean }
          : c,
      )
      return null
    },
  })
  render(Accounts)

  expect(await screen.findByText('My Work')).toBeTruthy()
  expect(document.querySelector('.calendars')?.textContent).toContain('Server name: Work')
  expect(screen.getByText('Hidden')).toBeTruthy()
  // A read-only Calendar keeps its words and gains the legend's eye.
  const readOnlyBadge = screen.getByText(/Read-only/)
  expect(readOnlyBadge.querySelector('[aria-hidden="true"]')?.textContent).toBe('👁️')
  // A gone Calendar keeps its frozen name but gets no toggle and no editor.
  expect(screen.getByText('Gone')).toBeTruthy()
  expect(screen.queryByLabelText('Enable Old')).toBeNull()
  expect(screen.queryByLabelText('Display name for Old')).toBeNull()
  expect(screen.queryByLabelText('Default for new Events: Old')).toBeNull()
  expect(screen.queryByLabelText('Default Reminder for Old')).toBeNull()

  const toggle = screen.getByLabelText('Enable My Work') as HTMLInputElement
  expect(toggle.checked).toBe(true)
  await fireEvent.click(toggle)
  await vi.waitFor(() =>
    expect(calls).toContainEqual(['set_calendar_disabled', { calendarId: 1, disabled: true }]),
  )
  await vi.waitFor(() => expect(screen.getByText('Disabled')).toBeTruthy())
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

test('a rejected toggle restores the checkbox to the persisted state', async () => {
  serve({
    list_accounts: () => [oneAccount],
    list_calendars: () => [calendarRow()],
    set_calendar_disabled: () => {
      throw new Error('toggle boom')
    },
  })
  render(Accounts)

  const toggle = (await screen.findByLabelText('Enable Work')) as HTMLInputElement
  expect(toggle.checked).toBe(true)
  await fireEvent.click(toggle)
  await screen.findByRole('alert')
  await vi.waitFor(() => expect(toggle.checked).toBe(true))
})

test('busy stays set until every overlapping operation settles', async () => {
  let releaseSave!: () => void
  const saveGate = new Promise<void>((resolve) => (releaseSave = resolve))
  serve({
    list_accounts: () => [oneAccount],
    list_calendars: () => [calendarRow()],
    set_calendar_display_name: async () => {
      await saveGate
      return null
    },
    set_calendar_disabled: () => null,
  })
  render(Accounts)

  await fireEvent.input(await screen.findByLabelText('Display name for Work'), {
    target: { value: 'Mine' },
  })
  await fireEvent.click(screen.getByRole('button', { name: 'Save' }))
  // While the save hangs, a toggle runs and finishes first.
  await fireEvent.click(screen.getByLabelText('Enable Work'))
  await vi.waitFor(() =>
    expect((screen.getByRole('button', { name: /continue/i }) as HTMLButtonElement).disabled).toBe(
      true,
    ),
  )
  releaseSave()
  await vi.waitFor(() =>
    expect((screen.getByRole('button', { name: /continue/i }) as HTMLButtonElement).disabled).toBe(
      false,
    ),
  )
})

test('saving a Display name sends it for that Calendar; blank clears it server-side', async () => {
  let calendars = [calendarRow()]
  const calls = serve({
    list_accounts: () => [oneAccount],
    list_calendars: () => calendars,
    set_calendar_display_name: (args) => {
      const { calendarId, displayName } = args as Args
      calendars = calendars.map((c) =>
        c.id === calendarId
          ? {
              ...c,
              name: (displayName as string) || c.serverName,
              displayNameOverride: (displayName as string) || null,
            }
          : c,
      )
      return null
    },
  })
  render(Accounts)

  await fireEvent.input(await screen.findByLabelText('Display name for Work'), {
    target: { value: '  Mine  ' },
  })
  await fireEvent.click(screen.getByRole('button', { name: 'Save' }))
  await vi.waitFor(() =>
    expect(calls).toContainEqual([
      'set_calendar_display_name',
      { calendarId: 1, displayName: 'Mine' },
    ]),
  )
})

test('a Default Reminder saves for its Calendar and Clear sends none', async () => {
  let calendars = [calendarRow({ defaultReminder: 15 })]
  const calls = serve({
    list_accounts: () => [oneAccount],
    list_calendars: () => calendars,
    set_calendar_default_reminder: (args) => {
      const { calendarId, defaultReminder } = args as Args
      calendars = calendars.map((calendar) =>
        calendar.id === calendarId
          ? { ...calendar, defaultReminder: defaultReminder as number | null }
          : calendar,
      )
      return null
    },
  })
  render(Accounts)

  const field = (await screen.findByLabelText('Default Reminder for Work')) as HTMLInputElement
  expect(field.value).toBe('15')
  expect(screen.getByText('15 min before start')).toBeTruthy()

  await fireEvent.input(field, { target: { value: '90' } })
  expect(screen.getByText('1 h 30 min before start')).toBeTruthy()
  await fireEvent.click(
    within(field.closest('form')!).getByRole('button', { name: 'Save Default Reminder for Work' }),
  )
  await vi.waitFor(() =>
    expect(calls).toContainEqual([
      'set_calendar_default_reminder',
      { calendarId: 1, defaultReminder: 90 },
    ]),
  )

  const clear = await screen.findByRole('button', { name: 'Clear Default Reminder for Work' })
  await fireEvent.click(clear)
  await vi.waitFor(() =>
    expect(calls).toContainEqual([
      'set_calendar_default_reminder',
      { calendarId: 1, defaultReminder: null },
    ]),
  )
  await vi.waitFor(() =>
    expect(screen.queryByRole('button', { name: 'Clear Default Reminder for Work' })).toBeNull(),
  )
  // The button unmounted: focus stays in the field it belonged to.
  await vi.waitFor(() => expect(document.activeElement).toBe(field))
})

test('a refused Clear restores the stored Default Reminder', async () => {
  serve({
    list_accounts: () => [oneAccount],
    list_calendars: () => [calendarRow({ defaultReminder: 15 })],
    set_calendar_default_reminder: () => {
      throw { kind: 'readOnly', message: 'that Calendar is gone', tried: [] }
    },
  })
  render(Accounts)

  const field = (await screen.findByLabelText('Default Reminder for Work')) as HTMLInputElement
  expect(field.value).toBe('15')
  await fireEvent.click(screen.getByRole('button', { name: 'Clear Default Reminder for Work' }))
  expect((await screen.findByRole('alert')).textContent).toContain('gone')
  await vi.waitFor(() => expect(field.value).toBe('15'))
})

test('a Default Reminder the core refuses is reported', async () => {
  const calls = serve({
    list_accounts: () => [oneAccount],
    list_calendars: () => [calendarRow()],
    set_calendar_default_reminder: () => {
      throw {
        kind: 'validation',
        message: 'a Default Reminder must be within 366 days of the start',
        tried: [],
      }
    },
  })
  render(Accounts)

  const field = (await screen.findByLabelText('Default Reminder for Work')) as HTMLInputElement
  await fireEvent.input(field, { target: { value: '999999' } })
  await fireEvent.click(
    within(field.closest('form')!).getByRole('button', { name: 'Save Default Reminder for Work' }),
  )
  expect(calls).toContainEqual([
    'set_calendar_default_reminder',
    { calendarId: 1, defaultReminder: 999999 },
  ])
  expect((await screen.findByRole('alert')).textContent).toContain('within 366 days')
  // The refused draft gives way to the value still stored.
  await vi.waitFor(() => expect(field.value).toBe(''))
})

test('typing that starts while Clear is pending is kept', async () => {
  let release!: () => void
  const gate = new Promise<void>((resolve) => (release = resolve))
  let calendars = [calendarRow({ defaultReminder: 15 })]
  serve({
    list_accounts: () => [oneAccount],
    list_calendars: () => calendars,
    set_calendar_default_reminder: async (args) => {
      await gate
      calendars = calendars.map((calendar) =>
        calendar.id === 1
          ? { ...calendar, defaultReminder: (args as Args).defaultReminder as number | null }
          : calendar,
      )
      return null
    },
  })
  render(Accounts)

  const field = (await screen.findByLabelText('Default Reminder for Work')) as HTMLInputElement
  await fireEvent.click(screen.getByRole('button', { name: 'Clear Default Reminder for Work' }))
  await fireEvent.input(field, { target: { value: '90' } })
  release()
  // The settled Clear does not erase what was typed after it was pressed.
  await vi.waitFor(() => expect(field.value).toBe('90'))
})

test('a refused save restores the value an overlapping save stored', async () => {
  let release!: () => void
  const gate = new Promise<void>((resolve) => (release = resolve))
  let calendars = [calendarRow({ defaultReminder: 15 })]
  serve({
    list_accounts: () => [oneAccount],
    list_calendars: () => calendars,
    set_calendar_default_reminder: async (args) => {
      const value = (args as Args).defaultReminder as number | null
      if (value === 999999) {
        throw { kind: 'validation', message: 'too far from the start', tried: [] }
      }
      // The core stores before its answer settles.
      calendars = calendars.map((calendar) =>
        calendar.id === 1 ? { ...calendar, defaultReminder: value } : calendar,
      )
      await gate
      return null
    },
  })
  render(Accounts)

  const field = (await screen.findByLabelText('Default Reminder for Work')) as HTMLInputElement
  await fireEvent.input(field, { target: { value: '90' } })
  await fireEvent.click(
    within(field.closest('form')!).getByRole('button', { name: 'Save Default Reminder for Work' }),
  )
  await fireEvent.input(field, { target: { value: '999999' } })
  await fireEvent.click(
    within(field.closest('form')!).getByRole('button', { name: 'Save Default Reminder for Work' }),
  )
  await screen.findByRole('alert')
  // Not the stale 15 this row was captured with: the first save's 90.
  await vi.waitFor(() => expect(field.value).toBe('90'))
  release()
})

test('the default Calendar radio reflects the list and choosing another replaces it across Accounts', async () => {
  let calendars = [
    calendarRow({ id: 1, accountId: 7, name: 'Work', isDefault: true }),
    calendarRow({ id: 2, accountId: 8, name: 'Home', isDefault: false }),
  ]
  const calls = serve({
    list_accounts: () => [oneAccount, { ...oneAccount, id: 8, emailAddress: 'Home' }],
    list_calendars: () => calendars,
    set_calendar_default: (args) => {
      calendars = calendars.map((c) => ({ ...c, isDefault: c.id === (args as Args).calendarId }))
      return null
    },
  })
  render(Accounts)

  const work = (await screen.findByLabelText('Default for new Events: Work')) as HTMLInputElement
  const home = screen.getByLabelText('Default for new Events: Home') as HTMLInputElement
  expect(work.checked).toBe(true)
  expect(home.checked).toBe(false)

  await fireEvent.click(home)
  await vi.waitFor(() => expect(calls).toContainEqual(['set_calendar_default', { calendarId: 2 }]))
  // After the refreshed list exactly one radio is checked in the whole view.
  await vi.waitFor(() => expect(home.checked).toBe(true))
  expect(work.checked).toBe(false)
})

test('a refused default change reports an error and keeps the persisted radio', async () => {
  serve({
    list_accounts: () => [oneAccount],
    list_calendars: () => [
      calendarRow({ id: 1, name: 'Work', isDefault: true }),
      calendarRow({ id: 2, name: 'Home' }),
    ],
    set_calendar_default: () => {
      throw { kind: 'internal', message: 'default boom' }
    },
  })
  render(Accounts)

  const home = (await screen.findByLabelText('Default for new Events: Home')) as HTMLInputElement
  await fireEvent.click(home)
  expect((await screen.findByRole('alert')).textContent?.trim()).toBe('default boom')
  await vi.waitFor(() => expect(home.checked).toBe(false))
  expect((screen.getByLabelText('Default for new Events: Work') as HTMLInputElement).checked).toBe(
    true,
  )
})

test('the default radio stays focusable while busy and ignores activation', async () => {
  let releaseSave!: () => void
  const saveGate = new Promise<void>((resolve) => (releaseSave = resolve))
  const calls = serve({
    list_accounts: () => [oneAccount],
    list_calendars: () => [
      calendarRow({ id: 1, name: 'Work', isDefault: true }),
      calendarRow({ id: 2, name: 'Home' }),
    ],
    set_calendar_display_name: async () => {
      await saveGate
      return null
    },
  })
  render(Accounts)

  const name = await screen.findByLabelText('Display name for Work')
  await fireEvent.input(name, { target: { value: 'Mine' } })
  await fireEvent.click(within(name.closest('form')!).getByRole('button', { name: 'Save' }))

  const home = (await screen.findByLabelText('Default for new Events: Home')) as HTMLInputElement
  await vi.waitFor(() => expect(home.getAttribute('aria-disabled')).toBe('true'))
  expect(home.disabled).toBe(false)
  await fireEvent.click(home)
  // The activation was cancelled: the group still shows the persisted choice.
  expect(home.checked).toBe(false)
  expect(calls.some(([cmd]) => cmd === 'set_calendar_default')).toBe(false)

  releaseSave()
  await vi.waitFor(() =>
    expect(
      (screen.getByLabelText('Default for new Events: Home') as HTMLInputElement).checked,
    ).toBe(false),
  )
})

test('picking a Calendar colour saves it at once and leaves other Calendars alone', async () => {
  let calendars = [
    calendarRow({ id: 1, name: 'Work', color: '#6e56cf' }),
    calendarRow({ id: 2, name: 'Home', color: '#0b8fd6' }),
  ]
  const calls = serve({
    list_accounts: () => [oneAccount],
    list_calendars: () => calendars,
    set_calendar_color: (args) => {
      const { calendarId, color } = args as Args
      calendars = calendars.map((c) => (c.id === calendarId ? { ...c, color: color as string } : c))
      return null
    },
  })
  render(Accounts)

  const work = await screen.findByRole('group', { name: 'Colour of Work' })
  expect(
    within(work)
      .getByRole('button', { name: 'Use colour Violet for Work' })
      .getAttribute('aria-pressed'),
  ).toBe('true')
  await fireEvent.click(within(work).getByRole('button', { name: 'Use colour Pink for Work' }))

  await vi.waitFor(() =>
    expect(calls).toContainEqual(['set_calendar_color', { calendarId: 1, color: '#d63f8c' }]),
  )
  await vi.waitFor(() =>
    expect(
      within(screen.getByRole('group', { name: 'Colour of Work' }))
        .getByRole('button', {
          name: 'Use colour Pink for Work',
        })
        .getAttribute('aria-pressed'),
    ).toBe('true'),
  )
  // The other Calendar keeps its own stored colour.
  expect(
    within(screen.getByRole('group', { name: 'Colour of Home' }))
      .getByRole('button', {
        name: 'Use colour Blue for Home',
      })
      .getAttribute('aria-pressed'),
  ).toBe('true')
})

test('Read-only and Disabled Calendars keep colour choices, gone Calendars have none', async () => {
  const calls = serve({
    list_accounts: () => [oneAccount],
    list_calendars: () => [
      calendarRow({ id: 1, name: 'Shared', readOnly: true }),
      calendarRow({ id: 2, name: 'Off', disabled: true }),
      calendarRow({ id: 3, name: 'Old', gone: true }),
    ],
    set_calendar_color: () => null,
  })
  render(Accounts)

  const shared = await screen.findByRole('group', { name: 'Colour of Shared' })
  const off = screen.getByRole('group', { name: 'Colour of Off' })
  expect(screen.queryByRole('group', { name: 'Colour of Old' })).toBeNull()

  await fireEvent.click(within(shared).getByRole('button', { name: 'Use colour Pink for Shared' }))
  await fireEvent.click(within(off).getByRole('button', { name: 'Use colour Amber for Off' }))
  await vi.waitFor(() =>
    expect(calls).toContainEqual(['set_calendar_color', { calendarId: 1, color: '#d63f8c' }]),
  )
  await vi.waitFor(() =>
    expect(calls).toContainEqual(['set_calendar_color', { calendarId: 2, color: '#d98a0b' }]),
  )
  // The custom picker is a local display preference too: read-only is fine.
  await fireEvent.change(
    within(screen.getByRole('group', { name: 'Colour of Shared' })).getByLabelText(
      'Custom colour for Shared',
    ),
    { target: { value: '#123456' } },
  )
  await vi.waitFor(() =>
    expect(calls).toContainEqual(['set_calendar_color', { calendarId: 1, color: '#123456' }]),
  )
})

test('a Calendar keeps its swatches disabled while its colour save is in flight', async () => {
  let color = '#6e56cf'
  let settle: ((value: unknown) => void) | undefined
  const calls = serve({
    list_accounts: () => [oneAccount],
    list_calendars: () => [calendarRow({ color })],
    set_calendar_color: (args) => {
      color = (args as Args).color as string
      return new Promise((resolve) => (settle = resolve))
    },
  })
  render(Accounts)

  const swatch = async (name: string) =>
    within(await screen.findByRole('group', { name: 'Colour of Work' })).getByRole('button', {
      name,
    })
  const next = await swatch('Use colour Pink for Work')
  next.focus()
  await fireEvent.click(next)
  // The swatch stays focusable while its save runs, so keyboard focus
  // is not dropped to the body.
  expect(next.getAttribute('aria-disabled')).toBe('true')
  expect(document.activeElement).toBe(next)
  // Picking the displayed colour again would be compared against the stale
  // list and dropped: it waits instead.
  await fireEvent.click(await swatch('Use colour Violet for Work'))
  expect(calls.filter(([cmd]) => cmd === 'set_calendar_color')).toHaveLength(1)

  settle?.(null)
  await vi.waitFor(() =>
    expect(
      within(screen.getByRole('group', { name: 'Colour of Work' }))
        .getByRole('button', { name: 'Use colour Pink for Work' })
        .getAttribute('aria-pressed'),
    ).toBe('true'),
  )
  await vi.waitFor(() =>
    expect(
      within(screen.getByRole('group', { name: 'Colour of Work' }))
        .getByRole('button', { name: 'Use colour Violet for Work' })
        .getAttribute('aria-disabled'),
    ).toBe('false'),
  )
})

test('a saved colour stays shown when the refreshed list fails', async () => {
  let lists = 0
  serve({
    list_accounts: () => [oneAccount],
    list_calendars: () => {
      lists++
      if (lists > 1) throw new Error('calendars boom')
      return [calendarRow()]
    },
    set_calendar_color: () => null,
  })
  render(Accounts)

  const work = await screen.findByRole('group', { name: 'Colour of Work' })
  await fireEvent.click(within(work).getByRole('button', { name: 'Use colour Pink for Work' }))

  // The save succeeded; a failed re-read must not bring the stale colour back.
  await vi.waitFor(() =>
    expect(
      within(screen.getByRole('group', { name: 'Colour of Work' }))
        .getByRole('button', { name: 'Use colour Pink for Work' })
        .getAttribute('aria-pressed'),
    ).toBe('true'),
  )
})

test('a failed colour save is reported and the stored colour stays selected', async () => {
  serve({
    list_accounts: () => [oneAccount],
    list_calendars: () => [calendarRow()],
    set_calendar_color: () => {
      throw { kind: 'internal', message: 'colour boom' }
    },
  })
  render(Accounts)

  const work = await screen.findByRole('group', { name: 'Colour of Work' })
  await fireEvent.click(within(work).getByRole('button', { name: 'Use colour Pink for Work' }))

  expect((await screen.findByRole('alert')).textContent?.trim()).toBe('colour boom')
  expect(
    within(screen.getByRole('group', { name: 'Colour of Work' }))
      .getByRole('button', {
        name: 'Use colour Violet for Work',
      })
      .getAttribute('aria-pressed'),
  ).toBe('true')
})

test('a custom Calendar colour is active when it is not a preset, and saves on commit', async () => {
  let calendars = [calendarRow({ color: '#123456' })]
  const calls = serve({
    list_accounts: () => [oneAccount],
    list_calendars: () => calendars,
    set_calendar_color: (args) => {
      const { calendarId, color } = args as Args
      calendars = calendars.map((c) => (c.id === calendarId ? { ...c, color: color as string } : c))
      return null
    },
  })
  render(Accounts)

  const work = await screen.findByRole('group', { name: 'Colour of Work' })
  const custom = () => within(work).getByLabelText('Custom colour for Work') as HTMLInputElement
  expect(custom().value).toBe('#123456')
  // A stored colour that is no preset belongs to the custom picker.
  expect(custom().classList.contains('active')).toBe(true)
  expect(custom().getAttribute('aria-current')).toBe('true')
  expect(
    within(work)
      .getByRole('button', { name: 'Use colour Violet for Work' })
      .getAttribute('aria-pressed'),
  ).toBe('false')

  await fireEvent.change(custom(), { target: { value: '#d63f8c' } })
  await vi.waitFor(() =>
    expect(calls).toContainEqual(['set_calendar_color', { calendarId: 1, color: '#d63f8c' }]),
  )
  await vi.waitFor(() =>
    expect(
      within(screen.getByRole('group', { name: 'Colour of Work' }))
        .getByRole('button', { name: 'Use colour Pink for Work' })
        .getAttribute('aria-pressed'),
    ).toBe('true'),
  )
  expect(custom().classList.contains('active')).toBe(false)
  expect(custom().getAttribute('aria-current')).toBeNull()
})

test('a custom colour picker waits while its save is in flight', async () => {
  let settle: ((value: unknown) => void) | undefined
  const calls = serve({
    list_accounts: () => [oneAccount],
    list_calendars: () => [calendarRow({ color: '#6e56cf' })],
    set_calendar_color: () => new Promise((resolve) => (settle = resolve)),
  })
  render(Accounts)

  await screen.findByRole('group', { name: 'Colour of Work' })
  const custom = () =>
    within(screen.getByRole('group', { name: 'Colour of Work' })).getByLabelText(
      'Custom colour for Work',
    ) as HTMLInputElement
  await fireEvent.change(custom(), { target: { value: '#123456' } })
  expect(custom().getAttribute('aria-disabled')).toBe('true')
  // A second pick while the first is in flight would race and lose one.
  await fireEvent.change(custom(), { target: { value: '#654321' } })
  expect(calls.filter(([cmd]) => cmd === 'set_calendar_color')).toHaveLength(1)

  settle?.(null)
  await vi.waitFor(() => expect(custom().getAttribute('aria-disabled')).toBe('false'))
})

test('a failed custom colour save falls back to the stored colour', async () => {
  serve({
    list_accounts: () => [oneAccount],
    list_calendars: () => [calendarRow({ color: '#6e56cf' })],
    set_calendar_color: () => {
      throw { kind: 'internal', message: 'colour boom' }
    },
  })
  render(Accounts)

  await screen.findByRole('group', { name: 'Colour of Work' })
  const custom = () =>
    within(screen.getByRole('group', { name: 'Colour of Work' })).getByLabelText(
      'Custom colour for Work',
    ) as HTMLInputElement
  await fireEvent.change(custom(), { target: { value: '#123456' } })

  expect((await screen.findByRole('alert')).textContent?.trim()).toBe('colour boom')
  await vi.waitFor(() => expect(custom().value).toBe('#6e56cf'))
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
    set_category_color: (args) => {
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
    set_category_color: (args) => {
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

// Subscriptions (#366): public calendars followed by URL, listed apart
// from Accounts.

const subscribed = (over: Partial<CalendarView> = {}): CalendarView => ({
  id: 7,
  accountId: null,
  subscription: {
    url: 'https://example.org/holidays.ics?token=s3cret',
    kind: 'feed',
    lastRefresh: '2026-12-15T08:00:00Z',
    lastError: null,
  },
  name: 'Holidays',
  serverName: 'Holidays',
  displayNameOverride: null,
  defaultReminder: null,
  calendarReminderTimed: null,
  calendarReminderAllDay: null,
  sourceRemindersSilenced: false,
  gone: false,
  disabled: false,
  readOnly: true,
  color: '#0b8fd6',
  hidden: false,
  isDefault: false,
  ...over,
})

const subscriptions = () => screen.getByRole('region', { name: 'Subscriptions' })

test('Check shows the detected kind and name, and Subscribe sends the URL and optional name', async () => {
  let calendars: CalendarView[] = []
  const calls = serve({
    list_accounts: () => [],
    list_calendars: () => calendars,
    preview_subscription: () => ({
      url: 'https://example.org/holidays.ics',
      kind: 'feed',
      name: 'Holidays',
      events: 12,
    }),
    add_subscription: () => {
      calendars = [subscribed()]
      return { calendarId: 7, kind: 'feed', name: 'Holidays' }
    },
  })
  render(Accounts)
  const region = await screen.findByRole('region', { name: 'Subscriptions' })
  const url = within(region).getByLabelText(/calendar url/i) as HTMLInputElement
  // Nothing to subscribe to before Check found something.
  expect(within(region).queryByRole('button', { name: /^subscribe$/i })).toBeNull()
  await fireEvent.input(url, { target: { value: ' webcal://example.org/holidays.ics ' } })
  await fireEvent.click(within(region).getByRole('button', { name: /^check$/i }))
  const found = await within(region).findByRole('status')
  expect(found.textContent).toContain('iCalendar feed')
  expect(found.textContent).toContain('Holidays')
  expect(found.textContent).toContain('12 Events')
  expect(found.textContent).toContain('read-only')
  expect(calls).toContainEqual([
    'preview_subscription',
    { url: ' webcal://example.org/holidays.ics ' },
  ])

  await fireEvent.input(within(region).getByLabelText(/name \(optional\)/i), {
    target: { value: 'Days off' },
  })
  await fireEvent.click(within(region).getByRole('button', { name: /^subscribe$/i }))
  await vi.waitFor(() =>
    expect(calls).toContainEqual([
      'add_subscription',
      { url: ' webcal://example.org/holidays.ics ', name: 'Days off' },
    ]),
  )
  expect(await within(region).findByText('Holidays')).toBeTruthy()
  expect(url.value).toBe('')
})

test('editing the URL after Check asks for another Check before Subscribe', async () => {
  serve({
    list_accounts: () => [],
    preview_subscription: () => ({
      url: 'https://example.org/a.ics',
      kind: 'caldav',
      name: 'Team',
      events: null,
    }),
  })
  render(Accounts)
  const region = await screen.findByRole('region', { name: 'Subscriptions' })
  const url = within(region).getByLabelText(/calendar url/i)
  await fireEvent.input(url, { target: { value: 'https://example.org/a.ics' } })
  await fireEvent.click(within(region).getByRole('button', { name: /^check$/i }))
  expect((await within(region).findByRole('status')).textContent).toContain('CalDAV')
  await fireEvent.input(url, { target: { value: 'https://example.org/b.ics' } })
  expect(within(region).queryByRole('button', { name: /^subscribe$/i })).toBeNull()
})

test('a failed Check shows its message and saves nothing', async () => {
  const calls = serve({
    list_accounts: () => [],
    preview_subscription: () => {
      throw {
        kind: 'needsLogin',
        message: 'this calendar on example.org needs a login; add it as an Account',
        tried: [],
      }
    },
  })
  render(Accounts)
  const region = await screen.findByRole('region', { name: 'Subscriptions' })
  await fireEvent.input(within(region).getByLabelText(/calendar url/i), {
    target: { value: 'https://example.org/private.ics' },
  })
  await fireEvent.click(within(region).getByRole('button', { name: /^check$/i }))
  expect((await within(region).findByRole('alert')).textContent).toContain('add it as an Account')
  expect(calls.some(([cmd]) => cmd === 'add_subscription')).toBe(false)
})

test('a Subscription is listed apart from Accounts with only the controls that apply', async () => {
  serve({
    list_accounts: () => [
      {
        id: 1,
        emailAddress: 'ada@example.org',
        url: 'https://dav.example.org/',
        username: 'ada',
        calendars: 1,
        needsLogin: false,
        unsyncedChanges: 0,
      },
    ],
    list_calendars: () => [
      subscribed(),
      { ...subscribed({ id: 3, accountId: 1, subscription: null, readOnly: false }), name: 'Work' },
    ],
  })
  render(Accounts)
  const region = await screen.findByRole('region', { name: 'Subscriptions' })
  const row = (await within(region).findByText('Holidays')).closest('li') as HTMLElement
  expect(within(region).queryByText('Work')).toBeNull()
  // The Account's list does not show the Subscription.
  const account = screen.getByText('ada@example.org').closest('li') as HTMLElement
  expect(within(account).queryByText('Holidays')).toBeNull()
  // Enable, Display name, colour and hide remain.
  expect(within(row).getByRole('checkbox', { name: 'Enable Holidays' })).toBeTruthy()
  expect(within(row).getByLabelText('Display name for Holidays')).toBeTruthy()
  expect(within(row).getByRole('group', { name: 'Colour of Holidays' })).toBeTruthy()
  expect(within(row).getByRole('checkbox', { name: 'Show Holidays in the week' })).toBeTruthy()
  // Nothing can be created there: no Default Reminder or default choice.
  expect(within(row).queryByLabelText(/default reminder/i)).toBeNull()
  expect(within(row).queryByLabelText(/default for new events/i)).toBeNull()
  // The secret URL is never shown, only its host.
  expect(row.textContent).toContain('example.org')
  expect(row.textContent).not.toContain('s3cret')
})

test('hiding a Subscription keeps it enabled', async () => {
  const calls = serve({
    list_accounts: () => [],
    list_calendars: () => [subscribed()],
    set_calendar_hidden: () => null,
  })
  render(Accounts)
  const region = await screen.findByRole('region', { name: 'Subscriptions' })
  await fireEvent.click(
    await within(region).findByRole('checkbox', { name: 'Show Holidays in the week' }),
  )
  await vi.waitFor(() =>
    expect(calls).toContainEqual(['set_calendar_hidden', { calendarId: 7, hidden: true }]),
  )
  expect(calls.some(([cmd]) => cmd === 'set_calendar_disabled')).toBe(false)
})

test('a refresh error shows with its host and Retry queues a refresh', async () => {
  const calls = serve({
    list_accounts: () => [],
    list_calendars: () => [
      subscribed({
        subscription: {
          url: 'https://example.org/holidays.ics',
          kind: 'feed',
          lastRefresh: null,
          lastError: 'example.org could not be refreshed: the server answered 500',
        },
      }),
    ],
    refresh_subscription: () => null,
  })
  render(Accounts)
  const region = await screen.findByRole('region', { name: 'Subscriptions' })
  expect((await within(region).findByRole('alert')).textContent).toContain('example.org')
  await fireEvent.click(within(region).getByRole('button', { name: 'Retry Holidays' }))
  expect(calls).toContainEqual(['refresh_subscription', { calendarId: 7 }])
})

test('Remove asks first, saying the Events go and booked Time entries stay', async () => {
  let calendars = [subscribed()]
  const calls = serve({
    list_accounts: () => [],
    list_calendars: () => calendars,
    remove_subscription: () => {
      calendars = []
      return null
    },
  })
  const confirm = vi.spyOn(window, 'confirm').mockReturnValueOnce(false).mockReturnValueOnce(true)
  render(Accounts)
  const region = await screen.findByRole('region', { name: 'Subscriptions' })
  const remove = await within(region).findByRole('button', { name: 'Remove Holidays' })
  await fireEvent.click(remove)
  expect(confirm.mock.calls[0][0]).toMatch(/Events and local tracking links/)
  expect(confirm.mock.calls[0][0]).toMatch(/Time entries stay in Clockodo/)
  expect(calls.some(([cmd]) => cmd === 'remove_subscription')).toBe(false)
  await fireEvent.click(remove)
  await vi.waitFor(() => expect(calls).toContainEqual(['remove_subscription', { calendarId: 7 }]))
  await vi.waitFor(() => expect(within(subscriptions()).queryByText('Holidays')).toBeNull())
})

test('a Disabled Subscription shows its last error but offers no Retry', async () => {
  serve({
    list_accounts: () => [],
    list_calendars: () => [
      subscribed({
        disabled: true,
        subscription: {
          url: 'https://example.org/holidays.ics',
          kind: 'feed',
          lastRefresh: null,
          lastError: 'example.org could not be refreshed: the server answered 500',
        },
      }),
    ],
  })
  render(Accounts)
  const region = await screen.findByRole('region', { name: 'Subscriptions' })
  expect((await within(region).findByRole('alert')).textContent).toContain('example.org')
  expect(within(region).queryByRole('button', { name: 'Retry Holidays' })).toBeNull()
})

test('removing a Subscription leaves focus on the URL field, not the page', async () => {
  let calendars = [subscribed()]
  serve({
    list_accounts: () => [],
    list_calendars: () => calendars,
    remove_subscription: () => {
      calendars = []
      return null
    },
  })
  vi.spyOn(window, 'confirm').mockReturnValue(true)
  render(Accounts)
  const region = await screen.findByRole('region', { name: 'Subscriptions' })
  const remove = await within(region).findByRole('button', { name: 'Remove Holidays' })
  remove.focus()
  await fireEvent.click(remove)
  const url = within(region).getByLabelText(/calendar url/i)
  await vi.waitFor(() => expect(document.activeElement).toBe(url))
})

test('focus follows the Subscription form when Check and Subscribe settle', async () => {
  serve({
    list_accounts: () => [],
    list_calendars: () => [],
    preview_subscription: () => ({
      url: 'https://example.org/holidays.ics',
      kind: 'feed',
      name: 'Holidays',
      events: 12,
    }),
    add_subscription: () => ({ calendarId: 7, kind: 'feed', name: 'Holidays' }),
  })
  render(Accounts)
  const region = await screen.findByRole('region', { name: 'Subscriptions' })
  const url = within(region).getByLabelText(/calendar url/i) as HTMLInputElement
  await fireEvent.input(url, { target: { value: 'https://example.org/holidays.ics' } })
  const check = within(region).getByRole('button', { name: /^check$/i })
  check.focus()
  await fireEvent.click(check)
  // The Check button is gone: the keyboard lands on what replaced it.
  const subscribe = await within(region).findByRole('button', { name: /^subscribe$/i })
  await vi.waitFor(() => expect(document.activeElement).toBe(subscribe))
  await fireEvent.click(subscribe)
  // Done: back to the empty URL field for the next one.
  await vi.waitFor(() => expect(document.activeElement).toBe(url))
})

test('Calendar Reminder controls show on Read-only Calendars and Subscriptions, never beside a Default Reminder', async () => {
  serve({
    list_accounts: () => [oneAccount],
    list_calendars: () => [
      calendarRow({ readOnly: true }),
      calendarRow({
        id: 2,
        name: 'Holidays',
        accountId: null,
        readOnly: true,
        subscription: {
          url: 'https://example.org/holidays.ics',
          kind: 'feed',
          lastRefresh: null,
          lastError: null,
        },
      }),
      calendarRow({ id: 3, name: 'Writable' }),
    ],
  })
  render(Accounts)

  expect(await screen.findByLabelText('Reminder for timed Events in Work')).toBeTruthy()
  expect(screen.getByLabelText('Reminder for All-day Events in Work')).toBeTruthy()
  expect(screen.getAllByText("Silence the source's Reminders").length).toBe(2)
  expect(screen.queryByLabelText('Default Reminder for Work')).toBeNull()

  expect(screen.getByLabelText('Reminder for timed Events in Holidays')).toBeTruthy()
  expect(screen.queryByLabelText('Default Reminder for Holidays')).toBeNull()

  expect(screen.queryByLabelText('Reminder for timed Events in Writable')).toBeNull()
  expect(screen.getByLabelText('Default Reminder for Writable')).toBeTruthy()
})

test('Calendar Reminder choices and Off are sent', async () => {
  let calendars = [calendarRow({ readOnly: true })]
  const calls = serve({
    list_accounts: () => [oneAccount],
    list_calendars: () => calendars,
    set_calendar_reminder: (args) => {
      const { calendarId, timed, allDay, silenced } = args as Args
      calendars = calendars.map((calendar) =>
        calendar.id === calendarId
          ? {
              ...calendar,
              calendarReminderTimed: timed as number | null,
              calendarReminderAllDay: allDay as number | null,
              sourceRemindersSilenced: silenced as boolean,
            }
          : calendar,
      )
      return null
    },
  })
  render(Accounts)

  const timed = await screen.findByLabelText('Reminder for timed Events in Work')
  await fireEvent.click(timed)
  await fireEvent.click(screen.getByRole('option', { name: '15 min' }))
  await fireEvent.click(screen.getByRole('button', { name: 'Save Reminders for Work' }))
  await vi.waitFor(() =>
    expect(calls).toContainEqual([
      'set_calendar_reminder',
      { calendarId: 1, timed: 15, allDay: null, silenced: false },
    ]),
  )

  await fireEvent.click(timed)
  await fireEvent.click(screen.getByRole('option', { name: 'Off' }))
  await fireEvent.click(screen.getByRole('button', { name: 'Save Reminders for Work' }))
  await vi.waitFor(() =>
    expect(calls).toContainEqual([
      'set_calendar_reminder',
      { calendarId: 1, timed: null, allDay: null, silenced: false },
    ]),
  )

  const allDay = screen.getByLabelText('Reminder for All-day Events in Work')
  await fireEvent.click(allDay)
  await fireEvent.click(screen.getByRole('option', { name: '1 day before, 09:00' }))
  await fireEvent.click(screen.getByLabelText("Silence the source's Reminders for Work"))
  await fireEvent.click(screen.getByRole('button', { name: 'Save Reminders for Work' }))
  await vi.waitFor(() =>
    expect(calls).toContainEqual([
      'set_calendar_reminder',
      { calendarId: 1, timed: null, allDay: 900, silenced: true },
    ]),
  )

  // A custom offset is a string draft until it is sent as minutes.
  await fireEvent.click(timed)
  await fireEvent.click(screen.getByRole('option', { name: 'Custom…' }))
  await fireEvent.input(screen.getByLabelText('Custom minutes for timed Events in Work'), {
    target: { value: '90' },
  })
  await fireEvent.click(screen.getByRole('button', { name: 'Save Reminders for Work' }))
  await vi.waitFor(() =>
    expect(calls).toContainEqual([
      'set_calendar_reminder',
      { calendarId: 1, timed: 90, allDay: 900, silenced: true },
    ]),
  )

  // A blank Custom field is incomplete input, not a silent clear.
  await fireEvent.click(screen.getByLabelText('Reminder for timed Events in Work'))
  await fireEvent.click(screen.getByRole('option', { name: 'Custom…' }))
  await fireEvent.input(screen.getByLabelText('Custom minutes for timed Events in Work'), {
    target: { value: '' },
  })
  await fireEvent.click(screen.getByRole('button', { name: 'Save Reminders for Work' }))
  expect((await screen.findByRole('alert')).textContent).toContain('Enter the custom minutes')
})
