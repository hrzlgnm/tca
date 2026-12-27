// Copyright 2026 hrzlgnm
// SPDX-License-Identifier: MIT

import { cleanup, fireEvent, render, screen, within } from '@testing-library/svelte'
import { afterEach, expect, test, vi } from 'vitest'
import App from './App.svelte'
import { showLanguage } from './i18n/i18n.svelte'
import { aCalendar, fakeCore, type FakeCore, type FakeOverrides } from './testing/fake-core'

const account = {
  id: 1,
  emailAddress: 'me@example.org',
  aliasAddresses: [],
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

const calendar = aCalendar({ id: 1, name: 'Work' })

/** The fake serving the current test, closed after it. */
let core: FakeCore | undefined

function serve(accounts: unknown[], more: FakeOverrides = {}) {
  core = fakeCore({
    list_accounts: accounts,
    // Calendars belong to an Account: the fake matches the world.
    list_calendars: accounts.length ? [calendar] : [],
    get_calendar_range: { occurrences: [] },
    ...more,
  })
  return core.calls()
}

/** Whether an element sits in an inert subtree (jsdom keeps `inert` as a
 * property, without the attribute). */
const isInert = (element: Element | null): boolean =>
  !!element && ((element as HTMLElement).inert === true || isInert(element.parentElement))

afterEach(async () => {
  vi.restoreAllMocks()
  cleanup()
  await new Promise((resolve) => setTimeout(resolve))
  core?.close()
  core = undefined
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

  await core!.emit('startupRemindersReady', null)
  expect(await screen.findByRole('button', { name: /Commands/ })).toBeTruthy()
})

test('with no Account and no Time tracker, setup is the first screen and offers both', async () => {
  serve([])
  render(App)
  expect(await screen.findByRole('heading', { name: 'Accounts' })).toBeTruthy()
  const address = screen.getByRole('textbox', { name: 'Add calendar via email or server' })
  const subscriptions = screen.getByRole('heading', { name: 'Subscriptions' })
  expect(
    address.compareDocumentPosition(subscriptions) & Node.DOCUMENT_POSITION_FOLLOWING,
  ).toBeTruthy()
  // Setup stays on connecting something: no tabs, no preferences.
  expect(screen.queryByRole('tab')).toBeNull()
  for (const name of ['Preferences', 'Categories', 'Known words', 'Reminders']) {
    expect(screen.queryByRole('heading', { name })).toBeNull()
  }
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

test('with a Time tracker and no Account, the Accounts tab still opens from the week view', async () => {
  serve([], { get_clockodo_status: () => tracker })
  render(App)
  await screen.findByRole('button', { name: /Commands/ })

  await fireEvent.keyDown(window, { key: 'k', ctrlKey: true })
  await fireEvent.input(screen.getByRole('combobox'), { target: { value: 'accounts' } })
  await fireEvent.keyDown(screen.getByRole('combobox'), { key: 'Enter' })
  const dialog = await screen.findByRole('dialog', { name: 'Settings' })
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
      await core!.emit('calendarChanged', null)
      return null
    },
  })
  render(App)
  await screen.findByRole('button', { name: /Commands/ })

  await fireEvent.keyDown(window, { key: ',', ctrlKey: true })
  const dialog = await screen.findByRole('dialog', { name: 'Settings' })
  await fireEvent.click(within(dialog).getByRole('tab', { name: 'Accounts' }))
  await within(dialog).findByText(account.emailAddress)
  await fireEvent.click(
    within(dialog).getByRole('button', { name: `Remove ${account.emailAddress}` }),
  )
  await vi.waitFor(() => expect(within(dialog).queryByText(account.emailAddress)).toBeNull())
  await fireEvent.click(within(dialog).getByRole('button', { name: 'Back to the calendar' }))

  // The startup decision runs at startup only: closing Settings is not a reset.
  expect(screen.queryByRole('dialog', { name: 'Settings' })).toBeNull()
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
    const dialog = await screen.findByRole('dialog', { name: 'Settings' })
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

/** Runs the first palette command matching `query`. */
async function runCommand(query: string) {
  await fireEvent.keyDown(window, { key: 'k', ctrlKey: true })
  await fireEvent.input(screen.getByRole('combobox'), { target: { value: query } })
  await fireEvent.keyDown(screen.getByRole('combobox'), { key: 'Enter' })
}

const selectedTab = () => screen.getByRole('tab', { selected: true }).textContent?.trim()

test.each([
  { query: 'settings', tab: 'Preferences', badge: 'Ctrl ,' },
  { query: 'accounts', tab: 'Accounts', badge: undefined },
])('the palette finds “$query” and opens Settings on $tab', async ({ query, tab, badge }) => {
  serve([account])
  render(App)
  await screen.findByRole('button', { name: /Commands/ })
  await fireEvent.keyDown(window, { key: 'k', ctrlKey: true })
  await fireEvent.input(screen.getByRole('combobox'), { target: { value: query } })
  const option = screen.getByRole('option', { name: new RegExp(`^${query}…`, 'i') })
  expect(option.querySelector('kbd')?.textContent).toBe(badge)
  await fireEvent.keyDown(window, { key: 'Escape' })

  await runCommand(query)
  await screen.findByRole('dialog', { name: 'Settings' })
  expect(selectedTab()).toBe(tab)
})

test('Add an Account on an empty week opens Settings on Accounts', async () => {
  serve([], { get_clockodo_status: () => tracker })
  render(App)
  await fireEvent.click(await screen.findByRole('button', { name: 'Add an Account' }))
  await screen.findByRole('dialog', { name: 'Settings' })
  expect(selectedTab()).toBe('Accounts')
})

test('Settings reopened while it still fades out opens on the tab asked for', async () => {
  serve([], { get_clockodo_status: () => tracker })
  render(App)
  const add = await screen.findByRole('button', { name: 'Add an Account' })
  // Hold the closing transition open: jsdom has no animations of its own.
  const animate = Element.prototype.animate
  Element.prototype.animate = () =>
    ({ cancel() {}, finished: new Promise(() => {}), currentTime: 0 }) as unknown as Animation
  try {
    await fireEvent.keyDown(window, { key: ',', ctrlKey: true })
    const dialog = await screen.findByRole('dialog', { name: 'Settings' })
    await fireEvent.keyDown(dialog, { key: 'Escape' })
    expect(screen.queryByRole('dialog', { name: 'Settings' })).toBe(dialog)
    await fireEvent.click(add)
    expect(selectedTab()).toBe('Accounts')
  } finally {
    Element.prototype.animate = animate
  }
})

test('with a Subscription and no Account, Preferences is reachable', async () => {
  serve([], { list_calendars: () => [aCalendar({ id: 7, accountId: null, name: 'Holidays' })] })
  render(App)
  await screen.findByRole('button', { name: /Commands/ })
  await fireEvent.keyDown(window, { key: ',', ctrlKey: true })
  await screen.findByRole('dialog', { name: 'Settings' })
  expect(screen.getByRole('heading', { name: 'Known words' })).toBeTruthy()
})

test('Settings stay open while a Category colour is being saved', async () => {
  let answer: (value: unknown) => void = () => {}
  serve([account], {
    list_known_categories: () => ['Work'],
    set_category_color: () => new Promise((resolve) => (answer = resolve)),
  })
  render(App)
  await screen.findByRole('button', { name: /Commands/ })
  await fireEvent.keyDown(window, { key: ',', ctrlKey: true })
  await fireEvent.click(await screen.findByRole('button', { name: 'Use colour Pink for Work' }))
  const back = screen.getByRole('button', { name: 'Back to the calendar' }) as HTMLButtonElement
  await vi.waitFor(() => expect(back.disabled).toBe(true))
  const dialog = screen.getByRole('dialog', { name: 'Settings' })
  await fireEvent.keyDown(dialog, { key: 'Escape' })
  expect(back.disabled).toBe(true)

  answer(null)
  await vi.waitFor(() => expect(back.disabled).toBe(false))
  await fireEvent.keyDown(dialog, { key: 'Escape' })
  await vi.waitFor(() => expect(screen.queryByRole('dialog', { name: 'Settings' })).toBeNull())
})

test('Tab still wraps around in Settings while a save locks its tabs', async () => {
  serve([account], {
    list_known_categories: () => ['Work'],
    set_category_color: () => new Promise(() => {}),
  })
  render(App)
  await screen.findByRole('button', { name: /Commands/ })
  await fireEvent.keyDown(window, { key: ',', ctrlKey: true })
  await fireEvent.click(await screen.findByRole('button', { name: 'Use colour Pink for Work' }))
  const locked = screen.getByRole('tab', { name: 'Preferences' }) as HTMLButtonElement
  await vi.waitFor(() => expect(locked.disabled).toBe(true))

  const dialog = screen.getByRole('dialog', { name: 'Settings' })
  const stops = [
    ...dialog.querySelectorAll<HTMLElement>('button:not(:disabled), input:not(:disabled)'),
  ]
  stops.at(-1)!.focus()
  await fireEvent.keyDown(stops.at(-1)!, { key: 'Tab' })
  expect(document.activeElement).toBe(stops[0])
})

test('Settings opens over the week view, keeps the keyboard, and hands it back', async () => {
  serve([account])
  render(App)
  await screen.findByRole('button', { name: /Commands/ })
  await fireEvent.keyDown(window, { key: ',', ctrlKey: true })
  const configDialog = await screen.findByRole('dialog', { name: 'Settings' })
  expect(selectedTab()).toBe('Preferences')
  expect(configDialog.style.width).toBe('960px')
  // Focus moves in, and the calendar behind can't be reached.
  expect(screen.getByRole('dialog', { name: 'Settings' }).contains(document.activeElement)).toBe(
    true,
  )
  expect(isInert(screen.getByRole('button', { name: /Commands/, hidden: true }))).toBe(true)

  // The week view's shortcuts wait while Settings is open.
  await fireEvent.keyDown(window, { key: 'm' })
  expect(screen.queryByRole('dialog', { name: 'Pick a week' })).toBeNull()

  // Tab wraps around inside the dialog, both ways.
  const dialog = screen.getByRole('dialog', { name: 'Settings' })
  const stops = [...dialog.querySelectorAll<HTMLElement>('button:not(:disabled), input')].filter(
    (stop) => stop.tabIndex >= 0,
  )
  stops.at(-1)!.focus()
  await fireEvent.keyDown(stops.at(-1)!, { key: 'Tab' })
  expect(document.activeElement).toBe(stops[0])
  await fireEvent.keyDown(stops[0], { key: 'Tab', shiftKey: true })
  expect(document.activeElement).toBe(stops.at(-1))

  // Outside pointers and Escape cannot bypass modal dismissal semantics.
  await fireEvent.pointerDown(document.body)
  expect(screen.getByRole('dialog', { name: 'Settings' })).toBeTruthy()
  await fireEvent.keyDown(dialog, { key: 'Escape' })

  await runCommand('accounts')
  const paletteDialog = await screen.findByRole('dialog', { name: 'Settings' })
  expect((paletteDialog as HTMLElement).style.width).toBe('960px')
  await fireEvent.click(screen.getByRole('button', { name: 'Back to the calendar' }))

  // Closing hands focus back to the calendar, not to the gone palette.
  expect(screen.queryByRole('dialog', { name: 'Settings' })).toBeNull()
  await vi.waitFor(() =>
    expect(document.activeElement).toBe(screen.getByRole('button', { name: /Commands/ })),
  )
})

test.each([
  { name: 'Control', chord: { ctrlKey: true } },
  { name: 'Command', chord: { metaKey: true } },
])('$name+, opens Settings over the calendar, and again does not close it', async ({ chord }) => {
  serve([account])
  render(App)
  await screen.findByRole('button', { name: /Commands/ })

  // A plain comma is no chord...
  await fireEvent.keyDown(window, { key: ',' })
  expect(screen.queryByRole('dialog', { name: 'Settings' })).toBeNull()
  // ...Alt alone is no chord...
  await fireEvent.keyDown(window, { key: ',', altKey: true })
  expect(screen.queryByRole('dialog', { name: 'Settings' })).toBeNull()
  // ...and neither is the chord with Alt on top.
  await fireEvent.keyDown(window, { key: ',', altKey: true, ...chord })
  expect(screen.queryByRole('dialog', { name: 'Settings' })).toBeNull()

  await fireEvent.keyDown(window, { key: ',', ...chord })
  const dialog = await screen.findByRole('dialog', { name: 'Settings' })
  expect(dialog.contains(document.activeElement)).toBe(true)
  expect(isInert(screen.getByRole('button', { name: /Commands/, hidden: true }))).toBe(true)

  // Not a toggle: the chord again, from inside the dialog, leaves it open.
  await fireEvent.keyDown(document.activeElement as Element, { key: ',', ...chord })
  expect(screen.getAllByRole('dialog', { name: 'Settings' })).toHaveLength(1)

  await fireEvent.keyDown(dialog, { key: 'Escape' })
  await vi.waitFor(() => expect(screen.queryByRole('dialog', { name: 'Settings' })).toBeNull())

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
  await fireEvent.keyDown(screen.getByRole('dialog', { name: 'Settings' }), { key: 'Escape' })
  await vi.waitFor(() => expect(screen.queryByRole('dialog', { name: 'Settings' })).toBeNull())

  await fireEvent.keyDown(window, { key: ',', ctrlKey: true })
  const dialog = await screen.findByRole('dialog', { name: 'Settings' })
  await new Promise((resolve) => requestAnimationFrame(() => resolve(null)))
  await new Promise((resolve) => setTimeout(resolve, 20))
  expect(dialog.contains(document.activeElement)).toBe(true)
  await fireEvent.click(within(dialog).getByRole('tab', { name: 'Accounts' }))
  await new Promise((resolve) => setTimeout(resolve, 40))
  expect(document.activeElement).not.toBe(screen.getByLabelText(/calendar url/i))
})

test('the settings chord does not stack Settings on an open dialog', async () => {
  serve([account])
  render(App)
  await screen.findByRole('button', { name: /Commands/ })
  await fireEvent.keyDown(window, { key: 'k', ctrlKey: true })
  expect(screen.getByRole('dialog', { name: 'Commands' })).toBeTruthy()

  await fireEvent.keyDown(window, { key: ',', ctrlKey: true })
  expect(screen.queryByRole('dialog', { name: 'Settings' })).toBeNull()
})

test('the settings chord leaves first-run setup alone', async () => {
  serve([])
  render(App)
  await screen.findByRole('button', { name: 'Open the week view' })

  await fireEvent.keyDown(window, { key: ',', ctrlKey: true })
  expect(screen.queryByRole('dialog', { name: 'Settings' })).toBeNull()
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
  const workingDialog = screen.getByRole('dialog', { name: 'Settings' })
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
    expect(calls.filter(([cmd]) => cmd === 'get_calendar_range').at(-1)?.[1]).toMatchObject({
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
  await fireEvent.keyDown(screen.getByRole('dialog', { name: 'Settings' }), { key: 'Escape' })
  expect(screen.getByRole('heading', { name: 'Time tracker' })).toBeTruthy()

  answer({ email: 'ada@example.org', userName: 'Ada', needsLogin: false })
  await vi.waitFor(() => expect(back.disabled).toBe(false))
})

test('first-run setup reads in German when German is active', async () => {
  showLanguage({ preference: 'de', locale: 'de-DE' })
  serve([])
  render(App)
  expect(await screen.findByRole('button', { name: 'Wochenansicht öffnen' })).toBeTruthy()
  expect(screen.getByText('Clockodo allein genügt: Der Kalender ist optional.')).toBeTruthy()
  expect(screen.getByRole('button', { name: 'Weiter' })).toBeTruthy()
  expect(await screen.findByRole('button', { name: 'Verbinden' })).toBeTruthy()
})

/** Opens About from the palette, the fake answering `get_app_version`. */
async function openAbout(version: unknown = '9.8.7', query = 'About tca…', name = 'About tca') {
  const calls = serve([account], { get_app_version: version })
  render(App)
  await screen.findByRole('button', { name: /Commands|Befehle/ })
  await runCommand(query)
  return { calls, dialog: await screen.findByRole('dialog', { name }) }
}

const aboutGone = () =>
  vi.waitFor(() => expect(screen.queryByRole('dialog', { name: /tca/ })).toBeNull())

test('the palette opens About tca, which shows the version the shell answers', async () => {
  const { calls, dialog } = await openAbout()
  expect(screen.queryByRole('dialog', { name: 'Commands' })).toBeNull()
  expect(dialog.getAttribute('aria-modal')).toBe('true')
  expect(within(dialog).getByText('tca')).toBeTruthy()
  expect(await within(dialog).findByText('Version 9.8.7')).toBeTruthy()
  expect(calls.filter(([command]) => command === 'get_app_version')).toHaveLength(1)
})

test('About lists no shortcut in the palette', async () => {
  serve([account])
  render(App)
  await screen.findByRole('button', { name: /Commands/ })
  await fireEvent.keyDown(window, { key: 'k', ctrlKey: true })
  const option = screen.getByRole('option', { name: 'About tca…' })
  expect(option.querySelector('kbd')).toBeNull()
  expect(option.getAttribute('aria-disabled')).not.toBe('true')
})

test('About opens with no Calendar and no Time tracker', async () => {
  serve([], { get_app_version: '9.8.7' })
  render(App)
  await fireEvent.click(await screen.findByRole('button', { name: 'Open the week view' }))
  await screen.findByRole('button', { name: /Commands/ })
  await runCommand('About tca…')
  const dialog = await screen.findByRole('dialog', { name: 'About tca' })
  expect(await within(dialog).findByText('Version 9.8.7')).toBeTruthy()
})

test('About keeps the keyboard while it is open', async () => {
  const { dialog } = await openAbout()
  const close = within(dialog).getByRole('button', { name: 'Close' })
  expect(document.activeElement).toBe(close)
  expect(isInert(screen.getByRole('button', { name: /Commands/, hidden: true }))).toBe(true)

  // Tab wraps around both ways: a default left alone would leave the dialog.
  for (const shiftKey of [false, true]) {
    expect(await fireEvent.keyDown(close, { key: 'Tab', shiftKey })).toBe(false)
    expect(document.activeElement).toBe(close)
  }

  // Neither the week's shortcuts nor the settings chord open anything.
  await fireEvent.keyDown(close, { key: 'k', ctrlKey: true })
  await fireEvent.keyDown(close, { key: '?' })
  await fireEvent.keyDown(close, { key: ',', ctrlKey: true })
  expect(screen.getAllByRole('dialog')).toEqual([dialog])
})

test.each([
  {
    way: 'Escape',
    dismiss: (dialog: HTMLElement) =>
      fireEvent.keyDown(within(dialog).getByRole('button'), { key: 'Escape' }),
  },
  {
    way: 'the Close button',
    dismiss: (dialog: HTMLElement) => fireEvent.click(within(dialog).getByRole('button')),
  },
  {
    way: 'a press on the scrim',
    dismiss: (dialog: HTMLElement) => fireEvent.click(dialog.previousElementSibling as Element),
  },
])('$way closes About and hands the focus back to Commands', async ({ dismiss }) => {
  const { dialog } = await openAbout()
  await dismiss(dialog)
  await aboutGone()
  const button = screen.getByRole('button', { name: /Commands/ })
  expect(document.activeElement).toBe(button)
  expect(isInert(button)).toBe(false)
  // The week's shortcuts are back.
  await fireEvent.keyDown(window, { key: 'k', ctrlKey: true })
  expect(screen.getByRole('dialog', { name: 'Commands' })).toBeTruthy()
})

test('About opens before the version arrives', async () => {
  let answer = (_version: string) => {}
  const { dialog } = await openAbout(() => new Promise((resolve) => (answer = resolve)))
  const status = within(dialog).getByRole('status')
  expect(status.textContent?.trim()).toBe('Loading…')
  expect(within(dialog).queryByText(/^Version/)).toBeNull()
  answer('9.8.7')
  // The same status element, so that a screen reader announces the version.
  await vi.waitFor(() => expect(status.textContent?.trim()).toBe('Version 9.8.7'))
  expect(within(dialog).getByRole('status')).toBe(status)
  expect(within(dialog).queryByText('Loading…')).toBeNull()
})

test('About says when the version cannot be read, and still closes', async () => {
  const { dialog } = await openAbout(() => Promise.reject(new Error('no answer')))
  expect((await within(dialog).findByRole('alert')).textContent).toBe(
    'The version could not be read.',
  )
  await fireEvent.click(within(dialog).getByRole('button', { name: 'Close' }))
  await aboutGone()
  expect(document.activeElement).toBe(screen.getByRole('button', { name: /Commands/ }))
})

test('About reads in German, and follows a language change while open', async () => {
  showLanguage({ preference: 'de', locale: 'de-DE' })
  const { dialog } = await openAbout('9.8.7', 'Über tca…', 'Über tca')
  expect(within(dialog).getByText('tca')).toBeTruthy()
  expect(await within(dialog).findByText('Version 9.8.7')).toBeTruthy()
  expect(within(dialog).getByRole('button', { name: 'Schließen' })).toBeTruthy()

  showLanguage({ preference: 'en', locale: 'en-GB' })
  expect(await screen.findByRole('dialog', { name: 'About tca' })).toBe(dialog)
  expect(within(dialog).getByText('Version 9.8.7')).toBeTruthy()
  expect(within(dialog).getByRole('button', { name: 'Close' })).toBeTruthy()
})
