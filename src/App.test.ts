// Copyright 2026 hrzlgnm
// SPDX-License-Identifier: MIT

import { emit } from '@tauri-apps/api/event'
import { clearMocks, mockIPC } from '@tauri-apps/api/mocks'
import { cleanup, fireEvent, render, screen, within } from '@testing-library/svelte'
import { afterEach, expect, test, vi } from 'vitest'
import App from './App.svelte'

const account = {
  id: 1,
  emailAddress: 'me@example.org',
  username: 'me',
  url: 'https://dav.example.org/',
  calendars: 1,
  needsLogin: false,
  unsyncedChanges: 0,
}

const tracker = {
  email: 'ada@example.org',
  userName: 'Ada',
  needsLogin: false,
  editLock: null,
}

const calendar = { id: 1, accountId: 1, name: 'Work', gone: false, color: '#6e56cf' }

function serve(accounts: unknown[], more: Record<string, () => unknown> = {}) {
  const calls: [string, unknown][] = []
  mockIPC(
    (cmd, args) => {
      calls.push([cmd, args])
      if (more[cmd]) return more[cmd]()
      switch (cmd) {
        case 'list_accounts':
          return accounts
        case 'list_calendars':
          // Calendars belong to an Account: the fake matches the world.
          return accounts.length ? [calendar] : []
        case 'get_range':
          return { occurrences: [] }
        case 'get_autostart':
          return false
        case 'get_category_colors':
          return []
        case 'list_known_categories':
          return []
        case 'get_clockodo_status':
          return null
        case 'startup_reminders_ready':
          return true
        case 'get_time_customer_colors':
          return []
        case 'refresh_time_entries':
          return null
      }
      throw new Error(`unexpected command ${cmd}`)
    },
    { shouldMockEvents: true },
  )
  return calls
}

/** Whether an element sits in an inert subtree (jsdom keeps `inert` as a
 * property, without the attribute). */
const isInert = (element: Element | null): boolean =>
  !!element && ((element as HTMLElement).inert === true || isInert(element.parentElement))

afterEach(async () => {
  vi.restoreAllMocks()
  cleanup()
  await new Promise((resolve) => setTimeout(resolve))
  clearMocks()
})

test.each([
  { destination: 'first-run setup', accounts: [] },
  { destination: 'the calendar', accounts: [account] },
])('startup shows loading before opening $destination', async ({ accounts }) => {
  let first = true
  let reply: ((value: unknown) => void) | undefined
  serve(accounts, {
    list_accounts: () => {
      if (first) {
        first = false
        return new Promise((resolve) => (reply = resolve))
      }
      return accounts
    },
  })
  render(App)
  const status = screen.getByRole('status')
  expect(status.textContent).toBe('Loading accounts and reminders…')
  // Only the copy changed: the spinner is still the one status line.
  expect(status.querySelector('.spinner')).toBeTruthy()
  await vi.waitFor(() => expect(reply).toBeDefined())
  reply?.(accounts)
  if (accounts.length) {
    expect(await screen.findByRole('button', { name: /Commands/ })).toBeTruthy()
  } else {
    expect(await screen.findByRole('heading', { name: 'Accounts' })).toBeTruthy()
  }
  await vi.waitFor(() => expect(screen.queryByText('Loading accounts and reminders…')).toBeNull())
})

/** A promise whose answer the test hands out later. */
function deferred<T>() {
  let resolve: (value: T) => void = () => {}
  const promise = new Promise<T>((done) => (resolve = done))
  return { promise, resolve }
}

/** Lets queued promise callbacks and effects run. */
const flush = () => new Promise((resolve) => setTimeout(resolve))

test.each([{ first: 'Accounts' }, { first: 'Reminders' }])(
  'startup stays on loading until both settle, $first first',
  async ({ first }) => {
    const accounts = deferred<unknown[]>()
    const reminders = deferred<boolean>()
    serve([account], {
      list_accounts: () => accounts.promise,
      startup_reminders_ready: () => reminders.promise,
    })
    render(App)
    const loading = () => screen.getByRole('status').textContent
    expect(loading()).toBe('Loading accounts and reminders…')

    const [settle, other] =
      first === 'Accounts'
        ? [() => accounts.resolve([account]), () => reminders.resolve(true)]
        : [() => reminders.resolve(true), () => accounts.resolve([account])]
    settle()
    await flush()
    // Whatever settled first, the screen waits for the other.
    expect(loading()).toBe('Loading accounts and reminders…')
    expect(screen.queryByRole('button', { name: /Commands/ })).toBeNull()

    other()
    expect(await screen.findByRole('button', { name: /Commands/ })).toBeTruthy()
    await vi.waitFor(() => expect(screen.queryByText('Loading accounts and reminders…')).toBeNull())
  },
)

test('with no Account, setup appears only once Reminders settled too', async () => {
  const reminders = deferred<boolean>()
  const calls = serve([], { startup_reminders_ready: () => reminders.promise })
  render(App)
  await vi.waitFor(() =>
    expect(calls.some(([cmd]) => cmd === 'startup_reminders_ready')).toBe(true),
  )
  // The empty Account list and the (absent) Time tracker are in: Reminders still plan.
  await flush()
  expect(screen.getByRole('status').textContent).toBe('Loading accounts and reminders…')
  expect(screen.queryByRole('heading', { name: 'Accounts' })).toBeNull()

  reminders.resolve(true)
  expect(await screen.findByRole('heading', { name: 'Accounts' })).toBeTruthy()
})

test('a failed Account read still waits for Reminders, then setup', async () => {
  const reminders = deferred<boolean>()
  const calls = serve([], {
    list_accounts: () => {
      throw new Error('unreadable')
    },
    startup_reminders_ready: () => reminders.promise,
  })
  render(App)
  await vi.waitFor(() =>
    expect(calls.some(([cmd]) => cmd === 'startup_reminders_ready')).toBe(true),
  )
  await flush()
  expect(screen.getByRole('status').textContent).toBe('Loading accounts and reminders…')
  expect(screen.queryByRole('heading', { name: 'Accounts' })).toBeNull()

  reminders.resolve(true)
  expect(await screen.findByRole('heading', { name: 'Accounts' })).toBeTruthy()
})

test('with only a Time tracker, the week view still waits for Reminders', async () => {
  const reminders = deferred<boolean>()
  const calls = serve([], {
    get_clockodo_status: () => tracker,
    startup_reminders_ready: () => reminders.promise,
  })
  render(App)
  await vi.waitFor(() =>
    expect(calls.some(([cmd]) => cmd === 'startup_reminders_ready')).toBe(true),
  )
  await flush()
  // The tracker alone would open the week view: the Reminder plan holds it.
  expect(screen.getByRole('status').textContent).toBe('Loading accounts and reminders…')
  expect(screen.queryByRole('button', { name: /Commands/ })).toBeNull()

  reminders.resolve(true)
  expect(await screen.findByRole('button', { name: /Commands/ })).toBeTruthy()
})

test('a rejected readiness query still opens the app', async () => {
  serve([account], {
    startup_reminders_ready: () => {
      throw new Error('broken signal')
    },
  })
  render(App)
  expect(await screen.findByRole('button', { name: /Commands/ })).toBeTruthy()
})

test('a readiness event releases startup when the query answered not ready', async () => {
  const calls = serve([account], { startup_reminders_ready: () => false })
  render(App)
  // The listener is registered before the query goes out.
  await vi.waitFor(() =>
    expect(calls.some(([cmd]) => cmd === 'startup_reminders_ready')).toBe(true),
  )
  await flush()
  expect(screen.getByRole('status').textContent).toBe('Loading accounts and reminders…')

  await emit('startupRemindersReady', null)
  expect(await screen.findByRole('button', { name: /Commands/ })).toBeTruthy()
})

test('with no Account and no Time tracker, setup is the first screen and offers both', async () => {
  serve([])
  render(App)
  expect(await screen.findByRole('heading', { name: 'Accounts' })).toBeTruthy()
  expect(screen.getByRole('textbox', { name: 'Add calendar via email or server' })).toBeTruthy()
  expect(screen.getByRole('heading', { name: 'Time tracker' })).toBeTruthy()
  expect(screen.getByText('Clockodo alone is enough: the calendar is optional.')).toBeTruthy()
  expect(await screen.findByLabelText(/Clockodo email/)).toBeTruthy()
  expect(screen.queryByRole('button', { name: /Commands/ })).toBeNull()
})

test('a connected Time tracker alone opens the week view', async () => {
  serve([], { get_clockodo_status: () => tracker })
  render(App)
  expect(await screen.findByRole('button', { name: /Commands/ })).toBeTruthy()
  expect(screen.queryByRole('heading', { name: 'Accounts' })).toBeNull()
})

test('a Subscription alone opens the week view on a fresh install', async () => {
  const holidays = { id: 7, accountId: null, name: 'Holidays', gone: false, color: '#0b8fd6' }
  serve([], { list_calendars: () => [holidays] })
  render(App)
  expect(await screen.findByRole('button', { name: /Commands/ })).toBeTruthy()
  expect(screen.queryByRole('heading', { name: 'Accounts' })).toBeNull()
})

test('with a Time tracker and no Account, Accounts still opens from the week view', async () => {
  serve([], { get_clockodo_status: () => tracker })
  render(App)
  await screen.findByRole('button', { name: /Commands/ })

  await fireEvent.keyDown(window, { key: 'k', ctrlKey: true })
  await fireEvent.input(screen.getByRole('combobox'), { target: { value: 'accounts' } })
  await fireEvent.keyDown(screen.getByRole('combobox'), { key: 'Enter' })
  const dialog = await screen.findByRole('dialog', { name: 'Accounts' })
  expect(within(dialog).getByRole('heading', { name: 'Time tracker' })).toBeTruthy()
  expect(within(dialog).getByLabelText(/Add calendar via email or server/i)).toBeTruthy()
})

test('removing the last Account leaves the week view open, not setup', async () => {
  let accounts = [account]
  serve([account], {
    list_accounts: () => accounts,
    list_calendars: () => (accounts.length ? [calendar] : []),
    remove_account: async () => {
      accounts = []
      // The command announces the changed Calendar list, as the backend does.
      await emit('calendarChanged', null)
      return null
    },
  })
  render(App)
  await screen.findByRole('button', { name: /Commands/ })

  await fireEvent.keyDown(window, { key: ',', ctrlKey: true })
  const dialog = await screen.findByRole('dialog', { name: 'Accounts' })
  await within(dialog).findByText(account.emailAddress)
  await fireEvent.click(
    within(dialog).getByRole('button', { name: `Remove ${account.emailAddress}` }),
  )
  await vi.waitFor(() => expect(within(dialog).queryByText(account.emailAddress)).toBeNull())
  await fireEvent.click(within(dialog).getByRole('button', { name: 'Back to the calendar' }))

  // The startup decision runs at startup only: closing Accounts is not a reset.
  expect(screen.queryByRole('dialog', { name: 'Accounts' })).toBeNull()
  expect(screen.getByRole('button', { name: /Commands/ })).toBeTruthy()
  // The week re-read the Calendar list it lost: it says so instead of
  // drawing the removed Account's Calendars.
  expect(await screen.findByText(/No Calendars/)).toBeTruthy()
})

test('a Time tracker that needs login still counts as connected at startup', async () => {
  serve([], { get_clockodo_status: () => ({ ...tracker, needsLogin: true }) })
  render(App)
  expect(await screen.findByRole('button', { name: /Commands/ })).toBeTruthy()
})

test('a failed Time tracker read at startup is no Time tracker', async () => {
  serve([], {
    get_clockodo_status: () => {
      throw new Error('unreadable')
    },
  })
  render(App)
  expect(await screen.findByRole('heading', { name: 'Accounts' })).toBeTruthy()
})

test('a pending Time tracker read does not hold the week when an Account exists', async () => {
  serve([account], { get_clockodo_status: () => new Promise(() => {}) })
  render(App)
  expect(await screen.findByRole('button', { name: /Commands/ })).toBeTruthy()
})

test('with no Account, setup still waits for the Time tracker answer', async () => {
  let answer: (value: unknown) => void = () => {}
  serve([], { get_clockodo_status: () => new Promise((resolve) => (answer = resolve)) })
  render(App)
  // The empty Account list is in; only the tracker answer can decide now.
  await new Promise((resolve) => setTimeout(resolve))
  expect(screen.getByText('Loading accounts and reminders…')).toBeTruthy()
  answer(null)
  expect(await screen.findByRole('heading', { name: 'Accounts' })).toBeTruthy()
})

test('a failed Account read keeps setup first, even with a connected Time tracker', async () => {
  serve([], {
    list_accounts: () => {
      throw new Error('unreadable')
    },
    get_clockodo_status: () => tracker,
  })
  render(App)
  expect(await screen.findByRole('heading', { name: 'Accounts' })).toBeTruthy()
})

test('with nothing connected, Open the week view still opens it', async () => {
  serve([])
  render(App)
  await fireEvent.click(await screen.findByRole('button', { name: 'Open the week view' }))
  const commands = await screen.findByRole('button', { name: /Commands/ })
  // The pressed button is gone: the keyboard lands on a control that stays.
  await vi.waitFor(() => expect(document.activeElement).toBe(commands))
  // With no Calendar, the week says so instead of looking broken.
  expect(await screen.findByText(/No Calendars/)).toBeTruthy()
})

test('connecting the Time tracker on setup then opening the week view keeps it', async () => {
  let connected = false
  serve([], {
    connect_clockodo: () => ((connected = true), tracker),
    get_clockodo_status: () => (connected ? tracker : null),
  })
  render(App)
  await fireEvent.input(await screen.findByLabelText(/Clockodo email/), {
    target: { value: tracker.email },
  })
  await fireEvent.input(screen.getByLabelText(/API key/), { target: { value: 'secret' } })
  await fireEvent.click(screen.getByRole('button', { name: 'Connect' }))
  await fireEvent.click(await screen.findByRole('button', { name: 'Open the week view' }))
  expect(await screen.findByRole('button', { name: /Commands/ })).toBeTruthy()
})

test('first-run setup shows loading until the empty Account list arrives', async () => {
  let reply: ((value: unknown) => void) | undefined
  serve([], { list_accounts: () => new Promise((resolve) => (reply = resolve)) })
  render(App)
  // The startup label waits on this very read (and the tracker's).
  expect(await screen.findByText('Loading accounts and reminders…')).toBeTruthy()
  await vi.waitFor(() => expect(reply).toBeDefined())
  reply?.([])
  expect(await screen.findByRole('heading', { name: 'Accounts' })).toBeTruthy()
  await vi.waitFor(() => expect(screen.queryByText('Loading accounts and reminders…')).toBeNull())
})

test('Accounts shows loading until the list arrives each time it opens', async () => {
  let delayed = false
  const replies: ((value: unknown) => void)[] = []
  serve([account], {
    list_accounts: () => (delayed ? new Promise((resolve) => replies.push(resolve)) : [account]),
  })
  render(App)
  await screen.findByRole('button', { name: /Commands/ })

  for (let i = 0; i < 2; i++) {
    delayed = true
    await fireEvent.keyDown(window, { key: 'k', ctrlKey: true })
    await fireEvent.input(screen.getByRole('combobox'), { target: { value: 'accounts' } })
    await fireEvent.keyDown(screen.getByRole('combobox'), { key: 'Enter' })
    const dialog = await screen.findByRole('dialog', { name: 'Accounts' })
    await vi.waitFor(() => expect(replies).toHaveLength(i + 1))
    expect(within(dialog).getByRole('status').textContent).toBe('Loading accounts…')
    expect(within(dialog).queryByText(account.emailAddress)).toBeNull()

    delayed = false
    replies[i]([account])
    expect(await within(dialog).findByText(account.emailAddress)).toBeTruthy()
    expect(within(dialog).queryByText('Loading accounts…')).toBeNull()
    await fireEvent.click(within(dialog).getByRole('button', { name: 'Back to the calendar' }))
    await vi.waitFor(() =>
      expect(document.activeElement).toBe(screen.getByRole('button', { name: /Commands/ })),
    )
  }
})

test('with Accounts, the week view shows; Accounts open from the palette', async () => {
  serve([account])
  render(App)
  await screen.findByRole('button', { name: /Commands/ })

  await fireEvent.keyDown(window, { key: 'k', ctrlKey: true })
  await fireEvent.input(screen.getByRole('combobox'), { target: { value: 'accounts' } })
  // The row prints the chord the App handles...
  expect(screen.getByRole('option', { name: /Accounts/ }).querySelector('kbd')?.textContent).toBe(
    'Ctrl ,',
  )
  // ...and, with the palette closed, that chord opens Accounts.
  await fireEvent.keyDown(window, { key: 'Escape' })
  await fireEvent.keyDown(window, { key: ',', ctrlKey: true })
  expect(await screen.findByRole('heading', { name: 'Accounts' })).toBeTruthy()
  const configDialog = screen.getByRole('dialog', { name: 'Accounts' })
  expect(configDialog.querySelector('[aria-labelledby=\"tracker-title\"]')).toBeTruthy()
  // Focus moves in, and the calendar behind can't be reached.
  expect(screen.getByRole('dialog', { name: 'Accounts' }).contains(document.activeElement)).toBe(
    true,
  )
  expect(screen.getByRole('textbox', { name: 'Add calendar via email or server' })).toBeTruthy()
  expect(isInert(screen.getByRole('button', { name: /Commands/, hidden: true }))).toBe(true)

  // The week view's shortcuts wait while Accounts are open.
  await fireEvent.keyDown(window, { key: 'm' })
  expect(screen.queryByRole('dialog', { name: 'Pick a week' })).toBeNull()

  // Tab wraps around inside the dialog, both ways.
  const dialog = screen.getByRole('dialog', { name: 'Accounts' })
  const stops = [...dialog.querySelectorAll<HTMLElement>('button:not(:disabled), input')]
  stops.at(-1)!.focus()
  await fireEvent.keyDown(stops.at(-1)!, { key: 'Tab' })
  expect(document.activeElement).toBe(stops[0])
  await fireEvent.keyDown(stops[0], { key: 'Tab', shiftKey: true })
  expect(document.activeElement).toBe(stops.at(-1))

  // Outside pointers and Escape cannot bypass modal dismissal semantics.
  await fireEvent.pointerDown(document.body)
  expect(screen.getByRole('dialog', { name: 'Accounts' })).toBeTruthy()
  await fireEvent.keyDown(dialog, { key: 'Escape' })

  await fireEvent.keyDown(window, { key: 'k', ctrlKey: true })
  await fireEvent.input(screen.getByRole('combobox'), { target: { value: 'accounts' } })
  await fireEvent.keyDown(screen.getByRole('combobox'), { key: 'Enter' })
  await screen.findByRole('dialog', { name: 'Accounts' })
  await fireEvent.click(screen.getByRole('button', { name: 'Back to the calendar' }))

  // Closing hands focus back to the calendar, not to the gone palette.
  expect(screen.queryByRole('heading', { name: 'Accounts' })).toBeNull()
  await vi.waitFor(() =>
    expect(document.activeElement).toBe(screen.getByRole('button', { name: /Commands/ })),
  )
})

test.each([
  { name: 'Control', chord: { ctrlKey: true } },
  { name: 'Command', chord: { metaKey: true } },
])('$name+, opens Accounts over the calendar, and again does not close it', async ({ chord }) => {
  serve([account])
  render(App)
  await screen.findByRole('button', { name: /Commands/ })

  // A plain comma is no chord...
  await fireEvent.keyDown(window, { key: ',' })
  expect(screen.queryByRole('dialog', { name: 'Accounts' })).toBeNull()
  // ...Alt alone is no chord...
  await fireEvent.keyDown(window, { key: ',', altKey: true })
  expect(screen.queryByRole('dialog', { name: 'Accounts' })).toBeNull()
  // ...and neither is the chord with Alt on top.
  await fireEvent.keyDown(window, { key: ',', altKey: true, ...chord })
  expect(screen.queryByRole('dialog', { name: 'Accounts' })).toBeNull()

  await fireEvent.keyDown(window, { key: ',', ...chord })
  const dialog = await screen.findByRole('dialog', { name: 'Accounts' })
  expect(dialog.contains(document.activeElement)).toBe(true)
  expect(isInert(screen.getByRole('button', { name: /Commands/, hidden: true }))).toBe(true)

  // Not a toggle: the chord again, from inside the dialog, leaves it open.
  await fireEvent.keyDown(document.activeElement as Element, { key: ',', ...chord })
  expect(screen.getAllByRole('dialog', { name: 'Accounts' })).toHaveLength(1)

  await fireEvent.keyDown(dialog, { key: 'Escape' })
  await vi.waitFor(() => expect(screen.queryByRole('dialog', { name: 'Accounts' })).toBeNull())

  // The palette's own chord still works afterwards.
  await fireEvent.keyDown(window, { key: 'k', ctrlKey: true })
  expect(await screen.findByRole('dialog', { name: 'Commands' })).toBeTruthy()
})

test('asking to subscribe lands on the URL field once, not on later openings', async () => {
  serve([account])
  render(App)
  await screen.findByRole('button', { name: /Commands/ })
  await fireEvent.keyDown(window, { key: 'k', ctrlKey: true })
  await fireEvent.input(screen.getByRole('combobox'), { target: { value: 'subscribe' } })
  await fireEvent.keyDown(screen.getByRole('combobox'), { key: 'Enter' })
  const field = await screen.findByLabelText(/calendar url/i)
  await vi.waitFor(() => expect(document.activeElement).toBe(field))
  await fireEvent.keyDown(screen.getByRole('dialog', { name: 'Accounts' }), { key: 'Escape' })
  await vi.waitFor(() => expect(screen.queryByRole('dialog', { name: 'Accounts' })).toBeNull())

  await fireEvent.keyDown(window, { key: ',', ctrlKey: true })
  const dialog = await screen.findByRole('dialog', { name: 'Accounts' })
  await new Promise((resolve) => requestAnimationFrame(() => resolve(null)))
  await new Promise((resolve) => setTimeout(resolve, 20))
  expect(dialog.contains(document.activeElement)).toBe(true)
  expect(document.activeElement).not.toBe(screen.getByLabelText(/calendar url/i))
})

test('the settings chord does not stack Accounts on an open dialog', async () => {
  serve([account])
  render(App)
  await screen.findByRole('button', { name: /Commands/ })
  await fireEvent.keyDown(window, { key: 'k', ctrlKey: true })
  expect(screen.getByRole('dialog', { name: 'Commands' })).toBeTruthy()

  await fireEvent.keyDown(window, { key: ',', ctrlKey: true })
  expect(screen.queryByRole('dialog', { name: 'Accounts' })).toBeNull()
})

test('the settings chord leaves first-run setup alone', async () => {
  serve([])
  render(App)
  await screen.findByRole('button', { name: 'Open the week view' })

  await fireEvent.keyDown(window, { key: ',', ctrlKey: true })
  expect(screen.queryByRole('dialog', { name: 'Accounts' })).toBeNull()
  expect(screen.getByRole('heading', { name: 'Accounts' })).toBeTruthy()
  expect(screen.getByLabelText(/Add calendar via email or server/i)).toBeTruthy()
})

test('a lookup in flight disables opening the week view', async () => {
  let lookedUp: (value: unknown) => void = () => {}
  serve([], {
    preview_account_setup: () => new Promise((resolve) => (lookedUp = resolve)),
  })
  render(App)
  await fireEvent.input(await screen.findByLabelText(/Add calendar via email or server/i), {
    target: { value: 'new@example.org' },
  })
  await fireEvent.click(screen.getByRole('button', { name: 'Continue' }))
  const open = screen.getByRole('button', { name: 'Open the week view' }) as HTMLButtonElement
  expect(open.disabled).toBe(true)

  lookedUp({ url: 'https://dav.example.org/', via: 'wellKnown' })
  await vi.waitFor(() => expect(open.disabled).toBe(false))
})

test('Accounts stay open while an Account is being looked up', async () => {
  let answer: (value: unknown) => void = () => {}
  serve([account], {
    preview_account_setup: () => new Promise((resolve) => (answer = resolve)),
  })
  render(App)
  await screen.findByRole('button', { name: /Commands/ })
  await fireEvent.keyDown(window, { key: 'k', ctrlKey: true })
  await fireEvent.input(screen.getByRole('combobox'), { target: { value: 'accounts' } })
  await fireEvent.keyDown(screen.getByRole('combobox'), { key: 'Enter' })
  await fireEvent.input(await screen.findByLabelText(/Add calendar via email or server/i), {
    target: { value: 'new@example.org' },
  })
  await fireEvent.click(screen.getByRole('button', { name: 'Continue' }))

  // Leaving now would hide what the lookup answers.
  const back = screen.getByRole('button', { name: 'Back to the calendar' }) as HTMLButtonElement
  expect(back.disabled).toBe(true)
  const workingDialog = screen.getByRole('dialog', { name: 'Accounts' })
  await fireEvent.pointerDown(document.body)
  expect(workingDialog).toBeTruthy()
  await fireEvent.keyDown(workingDialog, { key: 'Escape' })
  expect(screen.getByRole('heading', { name: 'Accounts' })).toBeTruthy()

  answer({ url: 'https://dav.example.org/', via: 'wellKnown' })
  await vi.waitFor(() => expect(back.disabled).toBe(false))
})

test('the week follows the system time zone when it changes', async () => {
  const calls = serve([account])
  render(App)
  await screen.findByRole('button', { name: /Commands/ })
  const resolved = Intl.DateTimeFormat.prototype.resolvedOptions
  vi.spyOn(Intl.DateTimeFormat.prototype, 'resolvedOptions').mockImplementation(function (
    this: Intl.DateTimeFormat,
  ) {
    return { ...resolved.call(this), timeZone: 'Pacific/Auckland' }
  })
  await fireEvent.focus(window)
  await vi.waitFor(() =>
    expect(calls.filter(([cmd]) => cmd === 'get_range').at(-1)?.[1]).toMatchObject({
      query: { displayZone: 'Pacific/Auckland' },
    }),
  )
})

test('Accounts stay open while the Time tracker is connecting', async () => {
  let answer: (value: unknown) => void = () => {}
  serve([account], {
    get_clockodo_status: () => null,
    connect_clockodo: () => new Promise((resolve) => (answer = resolve)),
  })
  render(App)
  await screen.findByRole('button', { name: /Commands/ })
  await fireEvent.keyDown(window, { key: 'k', ctrlKey: true })
  await fireEvent.input(screen.getByRole('combobox'), { target: { value: 'accounts' } })
  await fireEvent.keyDown(screen.getByRole('combobox'), { key: 'Enter' })
  await fireEvent.input(await screen.findByLabelText(/Clockodo email/), {
    target: { value: 'ada@example.org' },
  })
  await fireEvent.input(screen.getByLabelText(/API key/), { target: { value: 'secret' } })
  await fireEvent.click(screen.getByRole('button', { name: 'Connect' }))

  // Closing now would let another connect race this one.
  const back = screen.getByRole('button', { name: 'Back to the calendar' }) as HTMLButtonElement
  await vi.waitFor(() => expect(back.disabled).toBe(true))
  await fireEvent.keyDown(screen.getByRole('dialog', { name: 'Accounts' }), { key: 'Escape' })
  expect(screen.getByRole('heading', { name: 'Time tracker' })).toBeTruthy()

  answer({ email: 'ada@example.org', userName: 'Ada', needsLogin: false })
  await vi.waitFor(() => expect(back.disabled).toBe(false))
})
