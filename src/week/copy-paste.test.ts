// Copyright 2026 hrzlgnm
// SPDX-License-Identifier: MIT

// Copying and pasting Events and Time entries in the week view (#759),
// driven through the DOM against a mocked core.

import { cleanup, fireEvent, render, screen, waitFor, within } from '@testing-library/svelte'
import { afterEach, beforeEach, expect, test, vi } from 'vitest'
import type {
  AbsenceView,
  CalendarView,
  OccurrenceDetail,
  OccurrenceView,
  TimeEntryView,
  TimeTrackerStatus,
} from '../contract'
import {
  aCalendar,
  aDetail,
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

function timed(
  title: string,
  startUtc: string,
  endUtc: string,
  more: Partial<OccurrenceView> = {},
): OccurrenceView {
  return anOccurrence({
    id: { calendarId: 1, uid: title, recurrenceId: null },
    title,
    start: zoned(startUtc),
    end: zoned(endUtc),
    ...more,
  })
}
const standup = (more: Partial<OccurrenceView> = {}) =>
  timed('Standup', '2026-12-16T09:00:00Z', '2026-12-16T09:45:00Z', more)

/** Monday, 08:00 to 09:00. */
const mockups = aTimeEntry()

let core: FakeCore

interface Served {
  occurrences?: OccurrenceView[]
  entries?: TimeEntryView[]
  absences?: AbsenceView[]
  tracker?: TimeTrackerStatus | null
  calendars?: CalendarView[]
}

/** Serves a week that keeps what is created and booked in it. */
function serve(served: Served, more: FakeOverrides = {}) {
  const occurrences = [...(served.occurrences ?? [])]
  const entries = [...(served.entries ?? [])]
  let made = 0
  core = fakeCore({
    list_calendars: served.calendars ?? [aCalendar({ id: 1, name: 'Work' })],
    get_calendar_range: () => ({ occurrences: [...occurrences] }),
    get_time_tracking_range: () => ({
      timeEntries: [...entries],
      absences: served.absences ?? [],
      nonbusinessDays: [],
      targets: [],
    }),
    get_clockodo_status: served.tracker ?? null,
    refresh_time_entries: null,
    get_occurrence: (args: Args) => {
      const { id } = args as { id: OccurrenceView['id'] }
      return aDetail(occurrences.find((one) => one.id.uid === id.uid)!)
    },
    create_event: (args: Args) => {
      const { event } = args as { event: { title: string; start: unknown; end: unknown } }
      const utc = (at: unknown) =>
        typeof at === 'string' ? `${at}:00Z` : (at as { instantUtc: string }).instantUtc
      const card = timed(event.title, '2026-12-16T00:00:00Z', '2026-12-16T01:00:00Z', {
        id: { calendarId: 1, uid: `made-${++made}`, recurrenceId: null },
        ...((event as { allDay?: boolean }).allDay
          ? { allDay: true, start: event.start as string, end: event.end as string }
          : { start: zoned(utc(event.start)), end: zoned(utc(event.end)) }),
      })
      occurrences.push(card)
      return { upserted: [card], removed: [], undo: made }
    },
    book_tracking: (args: Args) => {
      const { booking } = args as { booking: { start: string; end: string; text: string } }
      const { start, end, text } = booking
      const entry = { ...mockups, id: 100 + ++made, start, end, text }
      entries.push(entry)
      return { entry, undo: made }
    },
    ...more,
  })
}

const HOUR = 60
const WIDTH = 700

/** Moves the pointer over a day and time of the shown week's grid. */
async function pointAt(day: number, hours: number, week = '2026-12-16') {
  const grid = document.querySelector<HTMLElement>('.grid')!
  grid.getBoundingClientRect = () => new DOMRect(0, 0, WIDTH, 24 * HOUR)
  const column = columns(weekDays(week), '2026-12-16')[day]
  const clientX = ((column.left + column.width / 2) / 100) * WIDTH
  await fireEvent.pointerMove(grid, { clientX, clientY: hours * HOUR })
}
/** Moves the pointer over a day of the all-day strip, above the grid. */
async function pointAtStrip(day: number) {
  await pointAt(day, 0)
  await leaveGrid()
  const column = columns(weekDays('2026-12-16'), '2026-12-16')[day]
  const clientX = ((column.left + column.width / 2) / 100) * WIDTH
  await fireEvent.pointerMove(document.querySelector('.adrow')!, { clientX, clientY: -10 })
}
const leaveGrid = () => fireEvent.pointerLeave(document.querySelector('.grid')!)

const press = (key: string, more: KeyboardEventInit = {}, target: Element | Window = window) =>
  fireEvent.keyDown(target, { key, ctrlKey: true, ...more })
const findToast = () => screen.findByTestId('toast')
const says = (text: string | RegExp) =>
  waitFor(async () => expect((await findToast()).textContent).toMatch(text))

/** Selects the first Event with the keyboard. */
async function selectEvent(name: RegExp) {
  await screen.findByRole('article', { name })
  await fireEvent.keyDown(window, { key: 'Tab' })
}
/** Focuses a Time entry, as a click or Tab does. */
async function focusEntry(name: RegExp) {
  const run = await screen.findByRole('button', { name })
  run.focus()
  return run
}
const created = () => core.calls('create_event').map(([, args]) => (args as { event: Args }).event)
const bookings = () =>
  core.calls('book_tracking').map(([, args]) => (args as { booking: Args }).booking)

/** Runs a palette command by what is typed for it. */
async function command(query: string) {
  await fireEvent.keyDown(document.activeElement ?? window, { key: 'k', ctrlKey: true })
  const input = await screen.findByRole('combobox', { name: 'Command' })
  await fireEvent.input(input, { target: { value: query } })
  await fireEvent.keyDown(input, { key: 'Enter' })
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
})

test('Ctrl+C and Ctrl+V put a copy of the Event at the slot under the pointer', async () => {
  serve({ occurrences: [standup()] })
  render(WeekView, { zone: 'UTC' })
  await selectEvent(/Standup/)
  await press('c')
  await says('Copied “Standup”')

  // Friday, within the 14:15 slot.
  await pointAt(4, 14.45)
  await press('v')
  await says('Pasted “Standup”')
  expect(created()).toEqual([
    { calendarId: 1, title: 'Standup', start: '2026-12-18T14:15', end: '2026-12-18T15:00' },
  ])
})

test('a copy keeps the fields of the Event, but no attendees and no repeat', async () => {
  const dentist = standup({
    class: 'private',
    transparency: 'free',
    categories: ['Health'],
    isSeries: true,
  })
  serve(
    { occurrences: [dentist] },
    {
      get_occurrence: () =>
        aDetail(dentist, {
          location: 'Main St 1',
          description: 'Bring the card',
          reminders: [15],
          attendees: [
            { address: 'bob@example.org', name: 'Bob', partstat: 'accepted', isOrganizer: false },
          ] as unknown as OccurrenceDetail['attendees'],
        }),
    },
  )
  render(WeekView, { zone: 'UTC' })
  await selectEvent(/Standup/)
  await press('c')
  await pointAt(3, 14)
  await press('v')
  await says('Pasted')
  expect(created()).toEqual([
    {
      calendarId: 1,
      title: 'Standup',
      start: '2026-12-17T14:00',
      end: '2026-12-17T14:45',
      location: 'Main St 1',
      description: 'Bring the card',
      categories: ['Health'],
      class: 'private',
      transparency: 'free',
      reminders: [15],
    },
  ])
})

test('a paste off the grid keeps the time of day, on the selected day or today', async () => {
  serve({ occurrences: [timed('Review', '2026-12-14T09:00:00Z', '2026-12-14T09:30:00Z')] })
  render(WeekView, { zone: 'UTC' })
  await selectEvent(/Review/)
  await press('c')
  await says('Copied')
  await pointAt(4, 14)
  await leaveGrid()
  await press('v')
  await says('Pasted')
  await fireEvent.keyDown(window, { key: 'Escape' })
  await press('v')
  await waitFor(() => expect(created()).toHaveLength(2))
  expect(created().map((event) => event.start)).toEqual(['2026-12-14T09:00', '2026-12-16T09:00'])
})

test('one copy pastes several times, in another week too, and each paste is selected', async () => {
  serve({ occurrences: [standup()] })
  render(WeekView, { zone: 'UTC' })
  await selectEvent(/Standup/)
  await press('c')
  await fireEvent.keyDown(window, { key: 'l' })
  await says('Copied')
  await pointAt(0, 8, '2026-12-23')
  await press('v')
  await waitFor(() => expect(created()).toHaveLength(1))
  await pointAt(1, 8, '2026-12-23')
  await press('v')
  await waitFor(() => expect(created()).toHaveLength(2))
  expect(created().map((event) => event.start)).toEqual(['2026-12-21T08:00', '2026-12-22T08:00'])
  await waitFor(() =>
    expect(document.querySelector('article[aria-current]')?.getAttribute('data-key')).toContain(
      'made-2',
    ),
  )
})

test('a paste with nothing selected shows the week it lands in', async () => {
  serve({ occurrences: [standup()] })
  render(WeekView, { zone: 'UTC' })
  await selectEvent(/Standup/)
  await press('c')
  await says('Copied')
  await fireEvent.keyDown(window, { key: 'Escape' })
  await fireEvent.keyDown(window, { key: 'l' })
  await waitFor(() => expect(document.querySelector('.head.today')).toBeNull())
  await press('v')
  await waitFor(() => expect(created()).toMatchObject([{ start: '2026-12-16T09:00' }]))
  expect(document.querySelector('.head.today')).toBeTruthy()
})

test('an All-day Event is pasted on the pointed day, as long as it was', async () => {
  const trip = anOccurrence({
    id: { calendarId: 1, uid: 'Trip', recurrenceId: null },
    title: 'Trip',
    allDay: true,
    start: '2026-12-14',
    end: '2026-12-16',
  })
  serve({ occurrences: [trip] })
  render(WeekView, { zone: 'UTC' })
  await selectEvent(/Trip/)
  await press('c')
  await pointAt(3, 14)
  await press('v')
  await waitFor(() => expect(created()).toHaveLength(1))
  await pointAtStrip(2)
  await press('v')
  await waitFor(() => expect(created()).toHaveLength(2))
  expect(created()).toEqual([
    { calendarId: 1, title: 'Trip', allDay: true, start: '2026-12-17', end: '2026-12-19' },
    { calendarId: 1, title: 'Trip', allDay: true, start: '2026-12-16', end: '2026-12-18' },
  ])
})

test('a pasted Event really lasts as long across a clock change', async () => {
  // Berlin's clocks go back on Sunday, October 25th: 02:00 to 03:00 repeats.
  vi.setSystemTime(new Date('2026-10-21T10:30:00Z'))
  serve({ occurrences: [timed('Shift', '2026-10-21T00:30:00Z', '2026-10-21T01:30:00Z')] })
  render(WeekView, { zone: 'Europe/Berlin' })
  await selectEvent(/Shift/)
  await press('c')
  const grid = document.querySelector<HTMLElement>('.grid')!
  grid.getBoundingClientRect = () => new DOMRect(0, 0, WIDTH, 24 * HOUR)
  const column = columns(weekDays('2026-10-21'), '2026-10-21')[6]
  await fireEvent.pointerMove(grid, {
    clientX: ((column.left + column.width / 2) / 100) * WIDTH,
    clientY: 2.5 * HOUR,
  })
  await press('v')
  await waitFor(() => expect(created()).toHaveLength(1))
  expect(created()[0]).toMatchObject({
    start: '2026-10-25T02:30',
    end: {
      local: '2026-10-25T02:30:00',
      zoneId: 'Europe/Berlin',
      instantUtc: '2026-10-25T01:30:00Z',
    },
  })
})

test('a copy from a read-only Calendar goes to the default one, or is refused', async () => {
  const calendars = [
    aCalendar({ id: 1, name: 'Holidays', readOnly: true }),
    aCalendar({ id: 2, name: 'Work' }),
    aCalendar({ id: 3, name: 'Home', isDefault: true }),
  ]
  serve({ occurrences: [standup({ readOnly: true, calendarReadOnly: true })], calendars })
  const { unmount } = render(WeekView, { zone: 'UTC' })
  await selectEvent(/Standup/)
  await press('c')
  await press('v')
  await waitFor(() => expect(created()).toMatchObject([{ calendarId: 3 }]))
  unmount()
  core.close()

  serve({ occurrences: [standup({ readOnly: true })], calendars: calendars.slice(0, 1) })
  render(WeekView, { zone: 'UTC' })
  await selectEvent(/Standup/)
  await press('c')
  await press('v')
  await says('No writable Calendar is available')
  expect(created()).toEqual([])
})

test('a paste waits for the copy, and a failed copy keeps the one before', async () => {
  let answer!: () => void
  const gate = new Promise<void>((resolve) => (answer = resolve))
  let reads = 0
  const other = timed('Review', '2026-12-17T09:00:00Z', '2026-12-17T10:00:00Z')
  serve(
    { occurrences: [standup(), other] },
    {
      get_occurrence: () => {
        if (reads++) throw { kind: 'internal', message: 'detail boom' }
        return gate.then(() => aDetail(standup()))
      },
    },
  )
  render(WeekView, { zone: 'UTC' })
  await selectEvent(/Standup/)
  await press('c')
  await pointAt(4, 14)
  await press('v')
  expect(created()).toEqual([])
  answer()
  await waitFor(() => expect(created()).toMatchObject([{ title: 'Standup' }]))
  await waitFor(() =>
    expect(document.querySelector('article[aria-current]')?.getAttribute('data-key')).toContain(
      'made-1',
    ),
  )

  await fireEvent.keyDown(window, { key: 'Tab', shiftKey: true })
  await press('c')
  await says('detail boom')
  await press('v')
  await waitFor(() => expect(created()).toHaveLength(2))
  expect(created()[1].title).toBe('Standup')
})

test('the chords stand down in text, with text selected and on repeat', async () => {
  serve({ occurrences: [standup()] })
  render(WeekView, { zone: 'UTC' })
  await selectEvent(/Standup/)
  const selection = vi
    .spyOn(window, 'getSelection')
    .mockReturnValue({ toString: () => 'some text' } as Selection)
  // Not handled: the webview copies the text.
  expect(await press('c')).toBe(true)
  selection.mockRestore()
  await press('v')
  expect(screen.queryByTestId('toast')).toBeNull()

  await press('c')
  await says('Copied')
  await fireEvent.keyDown(window, { key: '/' })
  const input = await screen.findByRole('combobox', { name: 'Command' })
  expect(await press('v', {}, input)).toBe(true)
  await fireEvent.keyDown(input, { key: 'Escape' })
  await press('v', { repeat: true })
  await press('v', { shiftKey: true })
  await new Promise((resolve) => setTimeout(resolve))
  expect(created()).toEqual([])

  // A layout with other letters: the key in c's and v's place.
  await press('м', { code: 'KeyV' })
  await waitFor(() => expect(created()).toHaveLength(1))
})

test('a paste onto the hidden weekend is refused', async () => {
  // Saturday.
  vi.setSystemTime(new Date('2026-12-19T10:30:00Z'))
  serve({ occurrences: [standup()] })
  render(WeekView, { zone: 'UTC' })
  await selectEvent(/Standup/)
  await press('c')
  await says('Copied')
  await fireEvent.keyDown(window, { key: 'W', shiftKey: true })
  await fireEvent.keyDown(window, { key: 'Escape' })
  await press('v')
  await says('Show the weekend first')
  expect(created()).toEqual([])
})

test('the toast and Ctrl+Z undo a paste', async () => {
  const undo = { id: 1, kind: 'create', title: 'Standup', reversible: true }
  serve(
    { occurrences: [standup()] },
    {
      undo: { outcome: { outcome: 'done', action: undo, notifies: false }, changed: null },
      get_undo_state: { undo, redo: null },
    },
  )
  render(WeekView, { zone: 'UTC' })
  await selectEvent(/Standup/)
  await press('c')
  await press('v')
  await says('Pasted')
  await fireEvent.click(within(await findToast()).getByRole('button', { name: 'Undo' }))
  await waitFor(() => expect(core.calls('undo')).toHaveLength(1))
  // The paste's own action, as the core numbered it.
  expect(Object.values(core.calls('undo')[0][1] as Args)).toContain(1)
  await says('Undid create “Standup”')
  await press('z')
  await waitFor(() => expect(core.calls('undo')).toHaveLength(2))
})

test('a paste still works once the original is gone', async () => {
  const original = standup()
  serve(
    { occurrences: [original] },
    { delete_event: () => ({ upserted: [], removed: [original.id] }) },
  )
  render(WeekView, { zone: 'UTC' })
  await selectEvent(/Standup/)
  await press('c')
  await says('Copied')
  await fireEvent.keyDown(window, { key: 'Delete' })
  await says('Deleted')
  await press('v')
  await waitFor(() => expect(created()).toMatchObject([{ title: 'Standup' }]))
})

test('a paste waiting for a copy that fails pastes nothing', async () => {
  let refuse!: () => void
  const gate = new Promise<void>((resolve) => (refuse = resolve))
  let reads = 0
  serve(
    { occurrences: [standup()] },
    {
      get_occurrence: () => {
        if (!reads++) return aDetail(standup())
        return gate.then(() => {
          throw { kind: 'internal', message: 'detail boom' }
        })
      },
    },
  )
  render(WeekView, { zone: 'UTC' })
  await selectEvent(/Standup/)
  await press('c')
  await says('Copied')
  await press('c')
  await press('v')
  refuse()
  await says('detail boom')
  await new Promise((resolve) => setTimeout(resolve))
  expect(created()).toEqual([])
  // The earlier copy is still there for the next one.
  await press('v')
  await waitFor(() => expect(created()).toHaveLength(1))
})

test('the chords stand down in the popover and the week picker', async () => {
  serve({ occurrences: [standup()] })
  render(WeekView, { zone: 'UTC' })
  await selectEvent(/Standup/)
  await press('c')
  await says('Copied')
  await fireEvent.keyDown(window, { key: 'Enter' })
  const popover = await screen.findByRole('dialog', { name: /Standup/ })
  expect(await press('v', {}, popover)).toBe(true)
  await fireEvent.keyDown(within(popover).getByLabelText('Title'), { key: 'Escape' })
  await waitFor(() => expect(screen.queryByRole('dialog')).toBeNull())
  await fireEvent.keyDown(window, { key: 'm' })
  await screen.findByRole('dialog', { name: 'Pick a week' })
  await press('v')
  await new Promise((resolve) => setTimeout(resolve))
  expect(created()).toEqual([])
})

test('a paste in another week checks the Absences of the week it lands in', async () => {
  const sick: AbsenceView = {
    id: 5,
    startDate: '2026-12-16',
    endDate: '2026-12-16',
    absenceType: 4,
    status: 'approved',
    halfDay: false,
  }
  serve(
    { entries: [mockups], tracker: ada },
    {
      get_time_tracking_range: (args: Args) => {
        const { fromDate, toDate } = (args as { query: Record<string, string> }).query
        const here = fromDate <= '2026-12-16' && '2026-12-16' <= toDate
        return {
          timeEntries: here ? [mockups] : [],
          absences: here ? [sick] : [],
          nonbusinessDays: [],
          targets: [],
        }
      },
    },
  )
  render(WeekView, { zone: 'UTC' })
  const run = await focusEntry(/Mockups/)
  await press('c')
  await says('Copied')
  run.blur()
  await fireEvent.keyDown(window, { key: 'l' })
  await waitFor(() => expect(document.querySelector('button.ad.absence')).toBeNull())
  await press('v')
  expect((await screen.findByRole('alert')).textContent).toMatch(/Dec 16|16 Dec/)
  expect(bookings()).toEqual([])
})

test('the palette copies and pastes, naming the item, once there is one', async () => {
  serve({ occurrences: [standup()], entries: [mockups], tracker: ada })
  render(WeekView, { zone: 'UTC' })
  await focusEntry(/Mockups/)
  await fireEvent.keyDown(document.activeElement!, { key: '/' })
  expect(await screen.findByRole('option', { name: /Copy “Mockups”/ })).toBeTruthy()
  expect(screen.queryByRole('option', { name: /Paste/ })).toBeNull()
  await fireEvent.keyDown(screen.getByRole('combobox', { name: 'Command' }), { key: 'Escape' })
  await focusEntry(/Mockups/)
  await command('Copy “Mockups”')
  await says('Copied “Mockups”')

  // The palette hides what the pointer was on: the original's time, today.
  await pointAt(4, 14)
  await command('Paste “Mockups”')
  await waitFor(() => expect(bookings()).toMatchObject([{ start: '2026-12-16T08:00:00Z' }]))
})

test('Ctrl+V books a copy of the Time entry under the pointer, and focuses it', async () => {
  serve({ entries: [mockups], tracker: ada, occurrences: [standup()] })
  render(WeekView, { zone: 'UTC' })
  // The focused Time entry wins over the selected Event.
  await selectEvent(/Standup/)
  const run = await focusEntry(/Mockups/)
  await press('c', {}, run)
  await says('Copied “Mockups”')
  await pointAt(4, 14.2)
  await press('v', {}, run)
  await says('Booked 1h')
  expect(created()).toEqual([])
  expect(bookings()).toMatchObject([
    {
      category: null,
      start: '2026-12-18T14:00:00Z',
      end: '2026-12-18T15:00:00Z',
      text: 'Mockups',
      choice: { customerId: mockups.customerId, serviceId: mockups.serviceId },
    },
  ])
  await waitFor(() => expect((document.activeElement as HTMLElement).dataset.key).toBe('lane:101'))
})

test('a Time entry behind the edit lock can be copied, but not pasted there', async () => {
  serve({ entries: [mockups], tracker: { ...ada, editLock: '2026-12-16' } })
  render(WeekView, { zone: 'UTC' })
  await focusEntry(/Mockups/)
  await press('c')
  await says('Copied')
  await pointAt(1, 14)
  await press('v')
  await says(/edit lock|2026-12-16/)
  expect(bookings()).toEqual([])
  await pointAt(3, 14)
  await press('v')
  await waitFor(() => expect(bookings()).toHaveLength(1))
})

test('a Time entry is not pasted over an Absence or midnight, or without a login', async () => {
  const sick: AbsenceView = {
    id: 5,
    startDate: '2026-12-18',
    endDate: '2026-12-18',
    absenceType: 4,
    status: 'approved',
    halfDay: false,
  }
  let tracker = ada
  serve(
    { entries: [mockups], absences: [sick], tracker: ada },
    { get_clockodo_status: () => tracker },
  )
  render(WeekView, { zone: 'UTC' })
  await focusEntry(/Mockups/)
  await press('c')
  await says('Copied')
  await pointAt(4, 14)
  await press('v')
  expect((await screen.findByRole('alert')).textContent).toMatch(/Dec 18|18 Dec/)
  await pointAt(3, 23.5)
  await press('v')
  await says('that would cross midnight')
  expect(bookings()).toEqual([])
  tracker = { ...ada, needsLogin: true }
  cleanup()
  render(WeekView, { zone: 'UTC' })
  await focusEntry(/Mockups/)
  await press('c')
  await says('Copied')
  await press('v')
  await says('Clockodo needs login')
  expect(bookings()).toEqual([])
})

test('a pasted Time entry warns of an overlap', async () => {
  const review = aTimeEntry({
    id: 2,
    start: '2026-12-17T14:30:00Z',
    end: '2026-12-17T15:30:00Z',
    text: 'Review',
  })
  serve({ entries: [mockups, review], tracker: ada })
  render(WeekView, { zone: 'UTC' })
  await focusEntry(/Mockups/)
  await press('c')
  await pointAt(3, 14)
  await press('v')
  await says(/Overlaps 30m of tracked time/)
})

test('a Time entry of several days is not copied, and says why', async () => {
  serve({
    entries: [aTimeEntry({ start: '2026-12-14T22:00:00Z', end: '2026-12-15T02:00:00Z' })],
    tracker: ada,
  })
  render(WeekView, { zone: 'UTC' })
  const [run] = await screen.findAllByRole('button', { name: /Mockups/ })
  run.focus()
  await press('c')
  await says('Multi-day Time tracking is read-only')
})

test('an incomplete Time entry opens the Track dialog on the pasted span', async () => {
  serve(
    { entries: [aTimeEntry({ serviceId: null })], tracker: ada },
    {
      get_clockodo_pickers: { customers: [], projects: [], subprojects: [], services: [] },
      get_clockodo_booking_pickers: { customers: [], projects: [], subprojects: [], services: [] },
      get_customer_booking_preferences: [],
      get_last_used_choice: null,
      spell_model_enabled: false,
    },
  )
  render(WeekView, { zone: 'UTC' })
  await focusEntry(/Mockups/)
  await press('c')
  await pointAt(3, 14)
  await press('v')
  expect(await screen.findByRole('dialog', { name: 'Copy a Time entry in Clockodo' })).toBeTruthy()
  expect(bookings()).toEqual([])
})

test('a view that does not show the copied kind refuses it, naming one that does', async () => {
  serve({ occurrences: [standup()], entries: [mockups], tracker: ada })
  render(WeekView, { zone: 'UTC' })
  await focusEntry(/Mockups/)
  await press('c')
  await says('Copied “Mockups”')
  const views = within(screen.getByRole('group', { name: 'Week view' }))
  await fireEvent.click(views.getByRole('button', { name: 'Calendar' }))
  await press('v')
  await says('shows no Time entries: switch to “Calendar + Time tracking”')

  await selectEvent(/Standup/)
  await press('c')
  await says('Copied “Standup”')
  await fireEvent.click(views.getByRole('button', { name: 'Time tracking' }))
  await press('v')
  await says('shows no Events: switch to “Calendar + Time tracking”')
  expect(created()).toEqual([])
  expect(bookings()).toEqual([])
})

test('over the all-day strip, a timed copy lands on that day at its own time', async () => {
  serve({ occurrences: [standup()], entries: [mockups], tracker: ada })
  render(WeekView, { zone: 'UTC' })
  await selectEvent(/Standup/)
  await press('c')
  await pointAtStrip(4)
  await press('v')
  await waitFor(() =>
    expect(created()).toMatchObject([{ start: '2026-12-18T09:00', end: '2026-12-18T09:45' }]),
  )

  await focusEntry(/Mockups/)
  await press('c')
  await says('Copied “Mockups”')
  await pointAtStrip(3)
  await press('v')
  await waitFor(() =>
    expect(bookings()).toMatchObject([
      { start: '2026-12-17T08:00:00Z', end: '2026-12-17T09:00:00Z' },
    ]),
  )
})

test('an Event of seconds keeps its exact length, pasted or duplicated', async () => {
  serve({ occurrences: [timed('Ping', '2026-12-16T09:00:00Z', '2026-12-16T09:00:20Z')] })
  render(WeekView, { zone: 'Europe/Berlin' })
  await selectEvent(/Ping/)
  await command('Duplicate')
  await waitFor(() => expect(created()).toHaveLength(1))
  await press('c')
  await pointAt(4, 14)
  await press('v')
  await waitFor(() => expect(created()).toHaveLength(2))
  const end = (local: string, instantUtc: string) => ({
    local,
    zoneId: 'Europe/Berlin',
    instantUtc,
  })
  expect(created()).toMatchObject([
    { start: '2026-12-17T10:00', end: end('2026-12-17T10:00:20', '2026-12-17T09:00:20Z') },
    { start: '2026-12-18T14:00', end: end('2026-12-18T14:00:20', '2026-12-18T13:00:20Z') },
  ])
})
