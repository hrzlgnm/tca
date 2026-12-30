// Copyright 2026 hrzlgnm
// SPDX-License-Identifier: MIT

// What the Week view says when something fails or is refused, and the
// keyboard paths around it.

import { cleanup, fireEvent, render, screen, waitFor, within } from '@testing-library/svelte'
import { afterEach, beforeEach, expect, test, vi } from 'vitest'
import type {
  AbsenceView,
  CalendarView,
  OccurrenceView,
  ReminderView,
  TimeEntryView,
  TimeTrackerStatus,
} from '../contract'
import {
  aCalendar,
  aDetail,
  anAbsence,
  anOccurrence,
  aTimeEntry,
  fakeCore,
  zoned,
  type FakeCore,
  type FakeOverrides,
} from '../testing/fake-core'
import { columns, weekDays } from '../shared/layout'
import WeekView from './WeekView.svelte'

type Args = Record<string, unknown>

const ada: TimeTrackerStatus = {
  email: 'ada@example.org',
  userName: 'Ada',
  needsLogin: false,
  editLock: null,
}

const timed = (
  title: string,
  start: string,
  end: string,
  more: Partial<OccurrenceView> = {},
): OccurrenceView =>
  anOccurrence({
    id: { calendarId: 1, uid: title, recurrenceId: null },
    title,
    start: zoned(start),
    end: zoned(end),
    ...more,
  })
const standup = (more: Partial<OccurrenceView> = {}) =>
  timed('Standup', '2026-12-16T09:00:00Z', '2026-12-16T10:00:00Z', more)
const weekly = (title: string, hour: string, day = '2026-12-16') =>
  timed(title, `${day}T${hour}:00:00Z`, `${day}T${hour}:30:00Z`, {
    id: { calendarId: 1, uid: title, recurrenceId: `${day.replaceAll('-', '')}T${hour}0000Z` },
    isSeries: true,
  })

interface Served {
  occurrences?: OccurrenceView[]
  entries?: TimeEntryView[]
  absences?: AbsenceView[]
  tracker?: TimeTrackerStatus | null
  calendars?: CalendarView[]
}

let core: FakeCore | undefined

function serve(served: Served, more: FakeOverrides = {}, props: object = {}) {
  const { occurrences = [], entries = [], absences = [] } = served
  core = fakeCore({
    list_calendars: served.calendars ?? [aCalendar({ id: 1, name: 'Work' })],
    get_calendar_range: { occurrences },
    get_time_tracking_range: { timeEntries: entries, absences, nonbusinessDays: [], targets: [] },
    get_clockodo_status: served.tracker ?? null,
    get_occurrence: (args: Args) => {
      const { uid } = args.id as OccurrenceView['id']
      return aDetail(occurrences.find((one) => one.id.uid === uid)!)
    },
    ...more,
  })
  render(WeekView, { zone: 'UTC', ...props })
}

const refuse = (message: string) => () => {
  throw { kind: 'internal', message, tried: [] }
}
const sent = (command: string) => core!.calls(command).map(([, args]) => args)
const says = (text: string | RegExp) =>
  waitFor(() => expect(screen.getByTestId('toast').textContent).toMatch(text))
const press = (key: string, more: KeyboardEventInit = {}, target: Element | Window = window) =>
  fireEvent.keyDown(target, { key, ...more })
const card = (name: RegExp) => screen.findByRole('article', { name })
const entry = (name = /Acme/) => screen.findByRole('button', { name })

const openPalette = async () => {
  await press('k', { ctrlKey: true })
  return screen.findByRole('combobox', { name: 'Command' })
}
async function command(name: string | RegExp) {
  await openPalette()
  await fireEvent.click(await screen.findByRole('option', { name }))
}

const HOUR = 60
const WIDTH = 700
/** Where a day of the shown week and an hour lie on the grid. */
function point(day: number, hours: number) {
  const grid = document.querySelector<HTMLElement>('.grid')!
  grid.getBoundingClientRect = () => new DOMRect(0, 0, WIDTH, 24 * HOUR)
  const column = columns(weekDays('2026-12-16'), '2026-12-16')[day]
  return { clientX: ((column.left + column.width / 2) / 100) * WIDTH, clientY: hours * HOUR }
}
async function dragEntry(
  target: Element,
  from: { clientX: number; clientY: number },
  to: typeof from,
  more: PointerEventInit = {},
) {
  const grid = document.querySelector('.grid')!
  target.closest<HTMLElement>('.run')!.getBoundingClientRect = () =>
    new DOMRect(from.clientX - 20, from.clientY - 30, 40, 60)
  await fireEvent.pointerDown(target, { ...from, button: 0, pointerId: 1 })
  await fireEvent.pointerMove(grid, { ...to, pointerId: 1, ...more })
  await fireEvent.pointerUp(grid, { ...to, pointerId: 1, ...more })
}

beforeEach(() => {
  localStorage.clear()
  // Wednesday, December 16th, 2026, 10:30 UTC.
  vi.useFakeTimers({ toFake: ['Date'], now: new Date('2026-12-16T10:30:00Z') })
})

afterEach(async () => {
  cleanup()
  vi.useRealTimers()
  await new Promise((resolve) => setTimeout(resolve))
  core?.close()
  core = undefined
  localStorage.clear()
})

// ── Starting at login ────────────────────────────────────────────────

test.each([
  [false, true, 'tca starts at login.', "Don't start tca at login"],
  [true, false, "tca doesn't start at login.", 'Start tca at login'],
  [false, false, 'The system kept tca not starting at login.', 'Start tca at login'],
])('starting at login, from %s and kept at %s, is announced', async (was, kept, text, next) => {
  serve({}, { get_autostart: was, set_autostart: () => kept })
  await screen.findByRole('button', { name: /Work/ })
  await command(/tca at login$/)
  await says(text)
  expect(sent('set_autostart')).toEqual([{ enabled: !was }])
  await openPalette()
  expect(screen.getByRole('option', { name: next })).toBeTruthy()
})

test('a refused change of starting at login says why and keeps the command', async () => {
  serve({}, { set_autostart: refuse('no permission') })
  await screen.findByRole('button', { name: /Work/ })
  await command('Start tca at login')
  await says('no permission')
  await openPalette()
  expect(screen.getByRole('option', { name: 'Start tca at login' })).toBeTruthy()
})

// ── Moving a Series by keyboard ──────────────────────────────────────

test.each([
  ['Escape', {}],
  ['z', { ctrlKey: true }],
])('%s takes a nudged Series back before its scope is asked', async (key, more) => {
  serve({ occurrences: [weekly('Sync', '09')] }, { undo: refuse('not expected') })
  await card(/Sync, 09:00/)
  await press('Tab')
  await press('ArrowDown', { altKey: true })
  await card(/Sync, 09:15/)
  await press(key, more)
  await card(/Sync, 09:00/)
  // Nothing left to ask, and nothing was undone.
  await press('ArrowDown', { altKey: true })
  await press('Enter')
  expect(await screen.findByRole('dialog', { name: 'Move “Sync”' })).toBeTruthy()
  expect(sent('undo')).toEqual([])
  expect(sent('update_event')).toEqual([])
})

test('Enter asks the scope of a nudged Series at once, and Escape there reverts it', async () => {
  serve({ occurrences: [weekly('Sync', '09')] })
  await card(/Sync, 09:00/)
  await press('Tab')
  await press('ArrowDown', { altKey: true })
  await press('Enter')
  const question = await screen.findByRole('dialog', { name: 'Move “Sync”' })
  await press('Escape', {}, within(question).getByRole('listbox'))
  await card(/Sync, 09:00/)
  expect(sent('update_event')).toEqual([])
})

test('nudging another Series first asks about the one already nudged', async () => {
  serve({ occurrences: [weekly('Sync', '09'), weekly('Review', '11')] })
  await card(/Sync, 09:00/)
  await press('Tab')
  await press('ArrowDown', { altKey: true })
  await press('Tab')
  await press('ArrowDown', { altKey: true })
  expect(await screen.findByRole('dialog', { name: 'Move “Sync”' })).toBeTruthy()
  await card(/Review, 11:00/)
})

test('deleting a nudged Series puts it back and asks about the delete only', async () => {
  serve({ occurrences: [weekly('Sync', '09')] })
  await card(/Sync, 09:00/)
  await press('Tab')
  await press('ArrowDown', { altKey: true })
  await card(/Sync, 09:15/)
  await press('Delete')
  expect(await screen.findByRole('dialog', { name: 'Delete “Sync”' })).toBeTruthy()
  await card(/Sync, 09:00/)
  expect(screen.queryByRole('dialog', { name: 'Move “Sync”' })).toBeNull()
})

test('a nudge onto the hidden weekend is refused, saying to show it first', async () => {
  localStorage.setItem('tca.showWeekend', 'false')
  const friday = timed('Late', '2026-12-18T23:00:00Z', '2026-12-18T23:45:00Z')
  serve({ occurrences: [friday] }, { update_event: { upserted: [], removed: [], undo: null } })
  await card(/Late/)
  await press('Tab')
  for (let i = 0; i < 4; i++) await press('ArrowDown', { altKey: true })
  await says('Show the weekend first')
  expect(sent('update_event')).toHaveLength(3)
})

// ── Moving a Time entry by keyboard ──────────────────────────────────

test('arrows on a Time entry move and resize it, one write each', async () => {
  const mockups = aTimeEntry()
  serve(
    { tracker: ada, entries: [mockups] },
    {
      update_time_entry: (args: Args) => {
        const { start, end } = args.edit as { start: string; end: string }
        return { entry: { ...mockups, start, end }, undo: 1 }
      },
    },
  )
  const spans = () =>
    sent('update_time_entry').map((args) => {
      const { start, end } = args.edit as { start: string; end: string }
      return `${start.slice(8, 16)}/${end.slice(8, 16)}`
    })
  for (const [key, shiftKey, span] of [
    ['ArrowUp', false, '14T07:45/14T08:45'],
    ['ArrowRight', false, '15T08:00/15T09:00'],
    ['ArrowUp', true, '14T08:00/14T08:45'],
    ['ArrowDown', true, '14T08:00/14T09:15'],
  ] as const) {
    const before = spans().length
    await press(key, { altKey: true, shiftKey }, await entry())
    await waitFor(() => expect(spans()).toHaveLength(before + 1))
    expect(spans().at(-1)).toBe(span)
    // The reload brings the entry back to where the fake serves it.
    await waitFor(async () =>
      expect((await entry()).getAttribute('aria-label')).toContain('08:00–09:00'),
    )
  }
})

test.each([
  [
    'before the edit lock',
    {},
    { editLock: '2026-12-15' },
    'ArrowDown',
    false,
    'This entry is before the edit lock',
  ],
  [
    'to 0 minutes',
    { end: '2026-12-14T08:15:00Z' },
    {},
    'ArrowUp',
    true,
    'The Time entry keeps at least 15 minutes',
  ],
  [
    'past midnight',
    { start: '2026-12-14T23:00:00Z', end: '2026-12-14T23:50:00Z' },
    {},
    'ArrowDown',
    false,
    'A Time entry stays on its day',
  ],
] as const)(
  'a Time entry is not moved %s, and the reason is said',
  async (_, more, tracker, key, shiftKey, reason) => {
    serve({ tracker: { ...ada, ...tracker }, entries: [aTimeEntry(more)] })
    await press(key, { altKey: true, shiftKey }, await entry())
    await says(reason)
    expect(sent('update_time_entry')).toEqual([])
  },
)

test('a Time entry is not moved to a day before the edit lock', async () => {
  const tuesday = aTimeEntry({ start: '2026-12-15T08:00:00Z', end: '2026-12-15T09:00:00Z' })
  serve({ tracker: { ...ada, editLock: '2026-12-15' }, entries: [tuesday] })
  await press('ArrowLeft', { altKey: true }, await entry())
  await says('Entries before 2026-12-15 are locked by the edit lock')

  const run = await entry()
  await dragEntry(run, point(1, 8.5), point(0, 8.5))
  await says('Entries before 2026-12-15 are locked by the edit lock')
  expect(sent('update_time_entry')).toEqual([])
})

test('moving a Time entry without a Customer id opens it to pick one', async () => {
  const old = aTimeEntry({ customerId: null, serviceId: null })
  serve({ tracker: ada, entries: [old] })
  await press('ArrowDown', { altKey: true }, await entry())
  expect(await screen.findByRole('textbox', { name: 'Search customer' })).toBeTruthy()
  await press('Escape', {}, document.querySelector('.track')!)
  await waitFor(() => expect(screen.queryByRole('dialog')).toBeNull())

  await dragEntry(await entry(), point(0, 8.5), point(1, 9.5))
  expect(await screen.findByRole('textbox', { name: 'Search customer' })).toBeTruthy()
  expect(sent('update_time_entry')).toEqual([])
})

test('a drop with Shift opens the entry at its new time instead of saving', async () => {
  serve({ tracker: ada, entries: [aTimeEntry()] })
  await dragEntry(await entry(), point(0, 8.5), point(1, 9.5), { shiftKey: true })
  const dialog = await screen.findByRole('dialog', { name: 'Edit a Time entry in Clockodo' })
  expect(within(dialog).getByRole('button', { name: /^Start/ }).textContent).toContain('09:00')
  expect(sent('update_time_entry')).toEqual([])
})

test('a copy Clockodo refuses says why and leaves the lane as it was', async () => {
  serve({ tracker: ada, entries: [aTimeEntry()] }, { book_tracking: refuse('no such Customer') })
  await dragEntry(await entry(), point(0, 8.5), point(1, 9.5), { ctrlKey: true })
  await says('no such Customer')
  await waitFor(() => expect(sent('refresh_time_entries').length).toBeGreaterThan(1))
  expect(screen.getAllByRole('button', { name: /Acme/ })).toHaveLength(1)
})

// ── Pasting a Time entry ─────────────────────────────────────────────

test('a copied Time entry is not pasted once Clockodo is disconnected', async () => {
  let tracker: TimeTrackerStatus | null = ada
  serve({ entries: [aTimeEntry()] }, { get_clockodo_status: () => tracker })
  const run = await entry()
  await fireEvent.focus(run)
  await press('c', { ctrlKey: true }, run)
  await says('Copied')
  tracker = null
  await core!.emit('clockodoChanged', null)
  await waitFor(() => expect(screen.queryByRole('button', { name: /Acme/ })).toBeNull())
  await press('v', { ctrlKey: true })
  await says('No Time tracker is connected')
  expect(sent('book_tracking')).toEqual([])
})

test('a copied Time entry without a Customer id is pasted through the dialog', async () => {
  serve({ tracker: ada, entries: [aTimeEntry({ customerId: null, serviceId: null })] })
  const run = await entry()
  await fireEvent.focus(run)
  await press('c', { ctrlKey: true }, run)
  await says('Copied')
  await press('v', { ctrlKey: true }, run)
  expect(await screen.findByRole('textbox', { name: 'Search customer' })).toBeTruthy()
  expect(sent('book_tracking')).toEqual([])
})

// ── Booking ──────────────────────────────────────────────────────────

test('booking on a locked day is refused before the dialog opens', async () => {
  serve({ tracker: { ...ada, editLock: '2026-12-17' } })
  await screen.findByRole('button', { name: /Absence/ })
  await press('b')
  await says('Entries before 2026-12-17 are locked by the edit lock')
  expect(screen.queryByRole('dialog')).toBeNull()

  await press('a')
  await says('Absences before 2026-12-17 are locked by the edit lock')
  expect(screen.queryByRole('dialog')).toBeNull()
})

test('booking from the Calendar view needs a fresh read of Clockodo', async () => {
  localStorage.setItem('tca.view', 'calendar')
  let broken = false
  serve(
    { tracker: ada },
    {
      refresh_time_entries: () => {
        if (broken) throw { kind: 'network', message: 'Clockodo is away', tried: [] }
        return null
      },
    },
  )
  await screen.findByRole('button', { name: /Work/ })
  await fireEvent.click(
    within(screen.getByRole('group', { name: 'Week view' })).getByRole('button', {
      name: 'Calendar',
    }),
  )
  broken = true
  await press('b')
  await says('Clockodo is away')
  expect(screen.queryByRole('dialog')).toBeNull()
})

// ── Absences ─────────────────────────────────────────────────────────

test('an Absence shows its details, holds the keys, and closes with Escape', async () => {
  serve({
    tracker: ada,
    occurrences: [standup()],
    absences: [
      anAbsence({
        halfDay: true,
        countHours: 2.5,
        sickNote: true,
        note: 'Dentist',
        publicNote: 'Back at noon',
      }),
    ],
  })
  await card(/Standup/)
  await fireEvent.click(screen.getByRole('button', { name: /Holiday from quota/ }))
  const popover = await screen.findByRole('dialog')
  for (const text of ['approved', '2.5', 'Dentist', 'Back at noon'])
    expect(popover.textContent).toContain(text)

  await press('Tab')
  expect(screen.queryByRole('article', { current: true })).toBeNull()
  await press('Escape')
  await waitFor(() => expect(screen.queryByRole('dialog')).toBeNull())
})

// ── The palette ──────────────────────────────────────────────────────

test.each([
  ['Edit “Standup”', 'Title'],
  ['Move to calendar…', 'Title'],
  ['Attendees of “Standup”…', 'Add attendee'],
])('the palette’s %s opens the selected Event at its %s', async (name, field) => {
  serve({ occurrences: [standup()] })
  await card(/Standup/)
  await press('Tab')
  await command(name)
  const popover = await screen.findByRole('dialog', { name: 'Standup' })
  await waitFor(() => expect(document.activeElement).toBe(within(popover).getByLabelText(field)))
})

test('the palette deletes the selected Event', async () => {
  serve({ occurrences: [standup()] }, { delete_event: { upserted: [], removed: [], undo: 1 } })
  await card(/Standup/)
  await press('Tab')
  await command('Delete “Standup”')
  await waitFor(() =>
    expect(sent('delete_event')).toEqual([{ id: standup().id, scope: 'all', displayZone: 'UTC' }]),
  )
})

test('the palette opens an Invitation to answer it', async () => {
  serve({ occurrences: [standup({ isInvitation: true, readOnly: true })] })
  await card(/Standup/)
  await press('Tab')
  await openPalette()
  expect(screen.queryByRole('option', { name: 'Edit “Standup”' })).toBeNull()
  await fireEvent.click(screen.getByRole('option', { name: /^Reply to “Standup”/ }))
  expect(await screen.findByRole('dialog', { name: 'Standup' })).toBeTruthy()
})

test('the palette books an Absence', async () => {
  serve({ tracker: ada })
  await screen.findByRole('button', { name: /Absence/ })
  await command(/^Book an Absence in Clockodo/)
  expect(await screen.findByRole('dialog', { name: 'Book an Absence in Clockodo' })).toBeTruthy()
})

test('without a writable Calendar the palette says why there is no new Event', async () => {
  serve({ calendars: [aCalendar({ id: 1, name: 'Work', readOnly: true })] })
  await screen.findByRole('button', { name: /Work/ })
  await openPalette()
  const blocked = screen.getByRole('option', {
    name: /^New Event — no writable Calendar is available/,
  })
  expect(blocked.getAttribute('aria-disabled')).toBe('true')
  await fireEvent.click(blocked)
  expect(screen.queryByRole('dialog', { name: 'New Event' })).toBeNull()
})

// ── Calendars ────────────────────────────────────────────────────────

test('hiding the Calendar of the selected Event clears the selection', async () => {
  serve({ occurrences: [standup()] }, { set_calendar_hidden: null })
  await card(/Standup/)
  await press('Tab')
  expect(screen.getByRole('article', { current: true })).toBeTruthy()
  await command('Hide Calendar “Work”')
  await waitFor(() => expect(sent('set_calendar_hidden')).toHaveLength(1))
  await openPalette()
  expect(screen.queryByRole('option', { name: 'Edit “Standup”' })).toBeNull()
})

test('a Calendar gone from the server is named so in the legend and cannot be toggled', async () => {
  serve({
    calendars: [
      aCalendar({ id: 1, name: 'Work' }),
      aCalendar({ id: 2, name: 'Old club', gone: true }),
    ],
  })
  await screen.findByRole('button', { name: /Work/ })
  expect(screen.getByText(/Old club/).textContent).toContain('gone from server')
  expect(screen.queryByRole('button', { name: /Old club/ })).toBeNull()
})

// ── The mini-month ───────────────────────────────────────────────────

test('the mini-month pages over the turn of the year', async () => {
  serve({})
  await fireEvent.click(await screen.findByRole('button', { name: /W51/ }))
  const month = await screen.findByRole('dialog', { name: 'Pick a week' })
  await fireEvent.click(within(month).getByRole('button', { name: 'Next month' }))
  await waitFor(() => expect(month.textContent).toMatch(/January.*2027/))
  await fireEvent.click(within(month).getByRole('button', { name: 'Previous month' }))
  await waitFor(() => expect(month.textContent).toMatch(/December.*2026/))
})

// ── Reminders and Events opened from outside ─────────────────────────

const reminder = (more: Partial<ReminderView> = {}): ReminderView => ({
  calendarId: 1,
  uid: 'Standup',
  recurrenceId: null,
  triggerAt: '2026-12-16T08:50:00Z',
  title: 'Standup',
  location: null,
  meetingUrl: null,
  startAt: '2026-12-16T11:00:00Z',
  endAt: '2026-12-16T12:00:00Z',
  ...more,
})

test('Recent Reminders says when there are none and when they cannot be read', async () => {
  let broken = false
  serve({}, { recent_reminders: () => (broken ? refuse('store is busy')() : []) })
  await screen.findByRole('button', { name: /Work/ })
  await command('Recent Reminders…')
  await says('No Reminders shown in the last day')
  await waitFor(() => expect(screen.queryByRole('combobox')).toBeNull())

  broken = true
  await command('Recent Reminders…')
  await says('store is busy')
})

test('a Snooze that fails says why and keeps the Reminder listed', async () => {
  serve({}, { recent_reminders: [reminder()], snooze_reminder: refuse('store is busy') })
  await screen.findByRole('button', { name: /Work/ })
  await command('Recent Reminders…')
  const snooze = { name: 'Snooze “Standup”, Wed 16 Dec 11:00' }
  await fireEvent.click(await screen.findByRole('option', snooze))
  await says('store is busy')
  expect(screen.getByRole('option', snooze)).toBeTruthy()
})

test('a Reminder without a start is listed by its title alone', async () => {
  serve({}, { recent_reminders: [reminder({ startAt: null, endAt: null })] })
  await screen.findByRole('button', { name: /Work/ })
  await command('Recent Reminders…')
  expect(await screen.findByRole('option', { name: 'Open “Standup”' })).toBeTruthy()
})

test('an all-day Event opened from outside shows its week, a missing one changes nothing', async () => {
  const fair = anOccurrence({
    id: { calendarId: 1, uid: 'Fair', recurrenceId: null },
    title: 'Fair',
    allDay: true,
    start: '2027-01-06',
    end: '2027-01-07',
  })
  let known = false
  serve({}, { get_occurrence: () => (known ? aDetail(fair) : refuse('gone')()) })
  await screen.findByRole('button', { name: /W51/ })
  await core!.emit('openOccurrence', fair.id)
  await waitFor(() => expect(sent('get_occurrence')).toHaveLength(1))
  expect(screen.getByRole('button', { name: /W51/ })).toBeTruthy()

  known = true
  await core!.emit('openOccurrence', fair.id)
  expect(await screen.findByRole('dialog', { name: 'Fair' })).toBeTruthy()
  expect(screen.getByRole('button', { name: /January.*W1\b/ })).toBeTruthy()
})

// ── What a card tells ────────────────────────────────────────────────

test('an all-day card names its Categories, class, Free, answer and cancellation', async () => {
  serve({
    occurrences: [
      anOccurrence({
        id: { calendarId: 1, uid: 'Fair', recurrenceId: null },
        title: 'Fair',
        allDay: true,
        start: '2026-12-16',
        end: '2026-12-17',
        categories: ['Sales'],
        class: 'private',
        transparency: 'free',
        declined: true,
        cancelled: true,
        conflict: true,
        changed: true,
      }),
    ],
  })
  const label = (await card(/Fair/)).getAttribute('aria-label')!
  for (const text of [
    'all day',
    'Sales',
    'Private',
    'Free',
    'declined',
    'cancelled',
    'not synced: a Conflict waits for you',
    'time, place or repeat changed',
  ])
    expect(label).toContain(text)
})

test('an all-day card reaching past the week shows that it goes on', async () => {
  serve({
    tracker: ada,
    occurrences: [
      anOccurrence({
        id: { calendarId: 1, uid: 'Fair', recurrenceId: null },
        title: 'Fair',
        allDay: true,
        start: '2026-12-10',
        end: '2026-12-28',
      }),
    ],
    absences: [anAbsence({ startDate: '2026-12-10', endDate: '2026-12-28' })],
  })
  expect((await card(/Fair/)).textContent?.trim()).toMatch(/^‹\s?Fair ›$/)
  expect(screen.getByRole('button', { name: /Holiday from quota/ }).textContent?.trim()).toMatch(
    /^‹\s?Holiday from quota ›$/,
  )
})

// ── Ways into Settings ───────────────────────────────────────────────

test('without a Calendar the week offers to add an Account or subscribe', async () => {
  const onsettings = vi.fn()
  serve({ calendars: [] }, {}, { onsettings })
  await fireEvent.click(await screen.findByRole('button', { name: 'Add an Account' }))
  await fireEvent.click(screen.getByRole('button', { name: 'Subscribe to a public calendar' }))
  expect(onsettings.mock.calls.map((call) => call.slice(1))).toEqual([
    ['accounts'],
    ['accounts', 'subscribe'],
  ])
})

test('the palette opens each part of Settings and About', async () => {
  const onsettings = vi.fn()
  const onabout = vi.fn()
  serve({}, {}, { onsettings, onabout })
  await screen.findByRole('button', { name: /Work/ })
  for (const name of [/^Settings…/, /^Accounts…/, /^Subscribe to a public/, /^About tca/])
    await command(name)
  expect(onsettings.mock.calls.map((call) => call.slice(1))).toEqual([
    ['preferences'],
    ['accounts'],
    ['accounts', 'subscribe'],
  ])
  expect(onabout).toHaveBeenCalledTimes(1)
})

test('with every Calendar hidden the week offers to show them all', async () => {
  serve(
    { calendars: [aCalendar({ id: 1, name: 'Work', hidden: true })] },
    { set_calendar_hidden: null },
  )
  await fireEvent.click(await screen.findByRole('button', { name: 'Show all' }))
  await waitFor(() =>
    expect(sent('set_calendar_hidden')).toEqual([{ calendarId: 1, hidden: false }]),
  )
})

// ── Decisions in the popover that fail ───────────────────────────────

const openStandup = async () => {
  await card(/Standup/)
  await press('Tab')
  await press('Enter')
  return screen.findByRole('dialog', { name: 'Standup' })
}

test('a Conflict whose decision fails stays open and says why', async () => {
  const conflicted = standup({ conflict: true })
  serve(
    { occurrences: [conflicted] },
    {
      get_occurrence: () =>
        aDetail(conflicted, { conflict: { changeId: 7, reason: 'rejected-403' } }),
      retry_pending_change: refuse('store is busy'),
    },
  )
  const popover = await openStandup()
  const conflict = await within(popover).findByRole('group', { name: 'Conflict' })
  await fireEvent.click(within(conflict).getByRole('button', { name: 'Try again' }))
  await says('store is busy')
  expect(screen.getByRole('dialog', { name: 'Standup' })).toBeTruthy()
})

test('an Event gone since its popover opened closes it quietly', async () => {
  const invite = standup({ isInvitation: true, readOnly: true })
  let gone = false
  serve(
    { occurrences: [invite] },
    {
      get_occurrence: () => {
        if (gone) throw { kind: 'notFound', message: 'gone', tried: [] }
        return aDetail(invite, {
          replySupported: true,
          attendees: [
            {
              email: 'me@example.com',
              name: null,
              role: 'required',
              partstat: 'needsAction',
              delivery: null,
              isMe: true,
            },
          ],
        })
      },
      reply_event: () => {
        gone = true
        return { upserted: [invite], removed: [], undo: null }
      },
    },
  )
  const popover = await openStandup()
  await fireEvent.click(await within(popover).findByRole('button', { name: /Decline/ }))
  await waitFor(() => expect(sent('reply_event')).toHaveLength(1))
  await waitFor(() => expect(screen.queryByRole('dialog')).toBeNull())
  expect(screen.queryByRole('alert')).toBeNull()
})

// ── Redo ─────────────────────────────────────────────────────────────

test('the redo chord redoes the last undone action and says so', async () => {
  const action = { id: 3, kind: 'edit', title: 'Standup', reversible: true }
  serve(
    { occurrences: [standup()] },
    {
      get_undo_state: { undo: null, redo: action },
      redo: {
        outcome: { outcome: 'done', action, notifies: false },
        changed: { upserted: [], removed: [] },
      },
    },
  )
  await card(/Standup/)
  await press('z', { ctrlKey: true, shiftKey: true })
  await waitFor(() => expect(sent('redo')).toHaveLength(1))
  await says('Redid edit “Standup”')
})
