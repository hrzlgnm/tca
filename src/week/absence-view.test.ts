// Copyright 2026 hrzlgnm
// SPDX-License-Identifier: MIT

// Booking and showing Absences (#128).

import { mdiAirplaneTakeoff } from '@mdi/js'
import { cleanup, fireEvent, render, screen, waitFor, within } from '@testing-library/svelte'
import { showLanguage } from '../i18n/i18n.svelte'
import { tick } from 'svelte'
import { afterEach, beforeEach, expect, onTestFinished, test, vi } from 'vitest'
import type {
  AbsenceView,
  CalendarView,
  OccurrenceView,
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
  rangeReads,
  zoned,
  type FakeCore,
} from '../testing/fake-core'
import { absenceDateText, absenceSpanText } from '../time-tracking/absence'
import { columns, weekDays } from '../shared/layout'
import WeekView from './WeekView.svelte'

const calendars = [aCalendar({ id: 1, name: 'Work' })]
const ada: TimeTrackerStatus = {
  email: 'ada@example.org',
  userName: 'Ada',
  needsLogin: false,
  editLock: null,
}

function timed(title: string, startUtc: string, endUtc: string): OccurrenceView {
  return anOccurrence({
    id: { calendarId: 1, uid: title, recurrenceId: null },
    title,
    // Trackable by default: public, with a Leading Category (ADR 0020).
    categories: ['Work'],
    start: zoned(startUtc),
    end: zoned(endUtc),
  })
}

const mockups: TimeEntryView = aTimeEntry()

/** The Absence Clockodo answers a booking with: enquired, not approved. */
const bookedAbsence: AbsenceView = anAbsence({
  id: 77,
  startDate: '2026-12-16',
  endDate: '2026-12-18',
  status: 'enquired',
  note: 'Christmas',
  countDays: 3,
})

interface Served {
  tracker?: TimeTrackerStatus | null
  entries?: TimeEntryView[]
  /** Entries the selected-span read answers with, when that span leaves
   * the shown week (#268). */
  spanEntries?: TimeEntryView[]
  /** Holds the selected-span range answer until resolved. */
  spanGate?: Promise<void>
  /** Rejects the selected-span range read. */
  spanError?: unknown
  occurrences?: OccurrenceView[]
  absences?: AbsenceView[]
  calendars?: CalendarView[]
  bookedAbsence?: AbsenceView
  bookError?: unknown
  /** The booking pickers the dialog stepper walks. */
  pickers?: unknown
  /** Rejects the Clockodo refresh, as offline does: the cache stays. */
  refreshError?: unknown
  /** What `delete_time_entry` rejects with. */
  deleteError?: unknown
  /** Holds `book_absence` answers until resolved. */
  bookGate?: Promise<void>
}

/** The fake serving the current test, closed after it. */
let core: FakeCore | undefined

function serve(served: Served) {
  const liveEntries = (served.entries ?? []).map((one) => ({ ...one }))
  const liveAbsences = (served.absences ?? []).map((one) => ({ ...one }))
  core = fakeCore({
    list_calendars: served.calendars ?? calendars,
    ...rangeReads(async (args: Record<string, unknown>) => {
      const toDate = (args as { query?: { toDate?: string } }).query?.toDate ?? ''
      const outside = served.spanEntries && toDate >= '2026-12-21'
      if (outside) {
        if (served.spanGate) await served.spanGate
        if (served.spanError) throw served.spanError
      }
      return {
        occurrences: served.occurrences ?? [],
        timeEntries: outside ? served.spanEntries : liveEntries,
        absences: liveAbsences,
      }
    }),
    get_clockodo_status: () => served.tracker ?? null,
    refresh_time_entries: () => {
      if (served.refreshError) throw served.refreshError
      return null
    },
    get_occurrence: (args: Record<string, unknown>) => {
      const { id } = args as { id: OccurrenceView['id'] }
      const occurrence = (served.occurrences ?? []).find((one) => one.id.uid === id.uid)
      return aDetail(occurrence!, { originalZone: null })
    },
    book_absence: () => {
      if (served.bookError) throw served.bookError
      const made = served.bookedAbsence ?? bookedAbsence
      const answer = () => {
        if (!liveAbsences.some((one) => one.id === made.id)) liveAbsences.push({ ...made })
        return made
      }
      return served.bookGate ? served.bookGate.then(answer) : answer()
    },
    get_clockodo_pickers: served.pickers ?? {
      customers: [],
      projects: [],
      subprojects: [],
      services: [],
    },
    get_clockodo_booking_pickers: served.pickers ?? {
      customers: [],
      projects: [],
      subprojects: [],
      services: [],
    },
    update_time_entry: { entry: mockups },
    delete_time_entry: (args: Record<string, unknown>) => {
      if (served.deleteError) throw served.deleteError
      const { entryId } = args as { entryId: number }
      const index = liveEntries.findIndex((one) => one.id === entryId)
      if (index >= 0) liveEntries.splice(index, 1)
      return null
    },
    book_tracking: { entry: { ...mockups, id: 900 } },
  })
  return core.calls()
}

/** Picks an Absence type in the booking form's own dropdown. */
async function pickType(label: string) {
  await fireEvent.click(screen.getByRole('button', { name: /^Type/ }))
  await fireEvent.click(await screen.findByRole('button', { name: label }))
}

/** The track dialog's own button, not the week header's "Book an Absence". */
const BOOK = /^Book(?! an Absence)/

/** The week header's one button to book an Absence (#615). */
const absenceButton = () => screen.findByRole('button', { name: 'Book an Absence' })
const queryAbsenceButton = () => screen.queryByRole('button', { name: 'Book an Absence' })
const absenceForm = () => screen.findByRole('dialog', { name: 'Book an Absence in Clockodo' })

/** Tracked today, the day the form opens on. */
const today: TimeEntryView = {
  ...mockups,
  start: '2026-12-16T08:00:00Z',
  end: '2026-12-16T09:00:00Z',
}

/** Serves the week, renders it and opens the Absence form on today. */
async function openAbsenceForm(served: Served = { tracker: ada }) {
  const calls = serve(served)
  render(WeekView, { zone: 'UTC' })
  await fireEvent.click(await absenceButton())
  await screen.findByRole('dialog', { name: 'Book an Absence in Clockodo' })
  return calls
}

beforeEach(() => {
  localStorage.clear()
  // Wednesday, December 16th, 2026, 10:30 UTC.
  vi.useFakeTimers({ toFake: ['Date'], now: new Date('2026-12-16T10:30:00Z') })
})

afterEach(async () => {
  cleanup()
  await new Promise((resolve) => setTimeout(resolve))
  core?.close()
  core = undefined
  vi.useRealTimers()
})

test('the palette shortcut opens the form on today, books, and offers no Undo', async () => {
  const calls = serve({ tracker: ada })
  render(WeekView, { zone: 'UTC' })
  await absenceButton()

  // The palette names the key the shortcut presses.
  await fireEvent.keyDown(window, { key: 'k', ctrlKey: true })
  expect(
    screen.getByRole('option', { name: /Book an Absence/ }).querySelector('kbd')?.textContent,
  ).toBe('a')
  await fireEvent.keyDown(window, { key: 'Escape' })

  await fireEvent.keyDown(window, { key: 'a' })
  const dialog = await screen.findByRole('dialog', { name: 'Book an Absence in Clockodo' })
  const start = screen.getByLabelText(/Start date/)
  // Today, in the week shown, is the form's start.
  expect(start).toHaveProperty('value', '2026-12-16')
  // The type dropdown is the app's own: a trigger naming the current type.
  expect(screen.getByRole('button', { name: /^Type/ }).textContent).toContain('Holiday from quota')
  await fireEvent.input(screen.getByLabelText(/End date/), { target: { value: '2026-12-18' } })
  const noteInput = screen.getByLabelText(/^Note/)
  // No UTF-16 maxlength: the 512-character limit is checked on submit.
  expect(noteInput.getAttribute('maxlength')).toBeNull()
  await fireEvent.input(noteInput, { target: { value: 'Christmas' } })
  await fireEvent.input(screen.getByLabelText(/Public note/), {
    target: { value: 'Office closed' },
  })
  await fireEvent.click(screen.getByRole('button', { name: 'Book Absence' }))

  await waitFor(() => expect(calls.map(([cmd]) => cmd)).toContain('book_absence'))
  const [, args] = calls.find(([cmd]) => cmd === 'book_absence')!
  expect(args.booking).toEqual({
    absenceType: 1,
    startDate: '2026-12-16',
    endDate: '2026-12-18',
    halfDay: false,
    countHours: null,
    sickNote: false,
    note: 'Christmas',
    publicNote: 'Office closed',
    expectedLogin: 'ada@example.org',
  })
  // The status Clockodo assigned is the one named; the booking is
  // read-only afterwards, with no Undo offered.
  expect(await screen.findByText(/enquired — awaiting approval/)).toBeTruthy()
  expect(dialog).toBeTruthy()
  expect(screen.queryByRole('button', { name: /Undo|Redo/ })).toBeNull()
  expect(calls.map(([cmd]) => cmd)).not.toContain('delete_absence')
  // The booked Absence joins the All-day strip at once, as one bar for its
  // whole span.
  expect(
    await screen.findAllByRole('button', { name: /Holiday from quota, enquired/ }),
  ).toHaveLength(1)
})

test('the tracked-time warning follows the selected dates outside the shown week', async () => {
  const outside: TimeEntryView = {
    ...mockups,
    id: 2,
    start: '2026-12-21T09:00:00Z',
    end: '2026-12-21T10:00:00Z',
    text: 'Outside the week',
  }
  const calls = await openAbsenceForm({ tracker: ada, entries: [], spanEntries: [outside] })
  // Nothing tracked in the shown week, where the form opens.
  expect(screen.queryByText(/already have tracked time/)).toBeNull()

  await fireEvent.input(screen.getByLabelText(/Start date/), { target: { value: '2026-12-21' } })
  await waitFor(() =>
    expect(
      calls.some(([cmd, args]) => cmd === 'refresh_time_entries' && args.fromDate === '2026-12-21'),
    ).toBe(true),
  )
  expect(
    await screen.findByText((content) =>
      content.includes(`You already have tracked time on ${absenceDateText('2026-12-21')}`),
    ),
  ).toBeTruthy()
  // The span was refreshed from Clockodo before it was read.
  const refresh = calls.filter(([cmd]) => cmd === 'refresh_time_entries').at(-1)
  expect(refresh?.[1]).toMatchObject({ fromDate: '2026-12-21', toDate: '2026-12-21' })

  await fireEvent.click(screen.getByRole('button', { name: 'Remove' }))
  await waitFor(() => expect(calls.map(([cmd]) => cmd)).toContain('delete_time_entry'))
  expect(calls.find(([cmd]) => cmd === 'delete_time_entry')?.[1].entryId).toBe(2)
  await waitFor(() => expect(screen.queryByRole('button', { name: 'Remove' })).toBeNull())
})

test('the header button opens the form on today, and Esc books nothing', async () => {
  const calls = serve({ tracker: ada })
  render(WeekView, { zone: 'UTC' })
  await fireEvent.click(await absenceButton())
  const dialog = await screen.findByRole('dialog', { name: 'Book an Absence in Clockodo' })
  expect(screen.getByLabelText(/Start date/)).toHaveProperty('value', '2026-12-16')

  await fireEvent.keyDown(dialog, { key: 'Escape' })
  await waitFor(() =>
    expect(screen.queryByRole('dialog', { name: 'Book an Absence in Clockodo' })).toBeNull(),
  )
  expect(calls.map(([cmd]) => cmd)).not.toContain('book_absence')
})

test('the header button wears the airplane, and the palette still runs the Absence form', async () => {
  serve({ tracker: ada })
  render(WeekView, { zone: 'UTC' })
  const button = await absenceButton()
  // The glyph is decoration: the accessible name is the action alone.
  expect(button.querySelector('path')?.getAttribute('d')).toBe(mdiAirplaneTakeoff)
  await fireEvent.click(button)
  const dialog = await screen.findByRole('dialog', { name: 'Book an Absence in Clockodo' })
  await fireEvent.keyDown(dialog, { key: 'Escape' })
  await waitFor(() =>
    expect(screen.queryByRole('dialog', { name: 'Book an Absence in Clockodo' })).toBeNull(),
  )

  await fireEvent.keyDown(window, { key: 'k', ctrlKey: true })
  const input = screen.getByRole('combobox', { name: 'Command' })
  await fireEvent.input(input, { target: { value: 'absence' } })
  expect(screen.getByRole('option', { name: /^Book an Absence in Clockodo/ })).toBeTruthy()
  // Running it still opens the form.
  await fireEvent.keyDown(input, { key: 'Enter' })
  await screen.findByRole('dialog', { name: 'Book an Absence in Clockodo' })
})

test('half-day, hours and sick-note fields follow the chosen type and dates', async () => {
  serve({ tracker: ada })
  render(WeekView, { zone: 'UTC' })
  await fireEvent.click(await absenceButton())
  await screen.findByRole('dialog', { name: 'Book an Absence in Clockodo' })

  expect(screen.getByLabelText(/Half day/)).toBeTruthy()
  expect(screen.queryByLabelText(/Hours/)).toBeNull()
  expect(screen.queryByRole('button', { name: /^Sick note/ })).toBeNull()

  await pickType('Reduction of overtime')
  expect(screen.getByLabelText(/Hours/)).toBeTruthy()
  expect(screen.queryByLabelText(/Half day/)).toBeNull()

  await pickType('Sick day')
  expect(screen.getByRole('button', { name: /^Sick note/ })).toBeTruthy()
  expect(screen.queryByLabelText(/Hours/)).toBeNull()
  expect(screen.getByLabelText(/Half day/)).toBeTruthy()

  // A multi-day span takes the half-day choice away.
  await fireEvent.input(screen.getByLabelText(/End date/), { target: { value: '2026-12-18' } })
  expect(screen.queryByLabelText(/Half day/)).toBeNull()

  // An end before the start is refused in the form, with nothing booked.
  await fireEvent.input(screen.getByLabelText(/End date/), { target: { value: '2026-12-13' } })
  await fireEvent.click(screen.getByRole('button', { name: 'Book Absence' }))
  expect((await screen.findByRole('alert')).textContent).toContain(
    'end date is before the start date',
  )
})

test('the sick note is a Without / With dropdown, offered for the sick-day types only', async () => {
  await openAbsenceForm()

  // No sick note question for a type that does not allow one.
  expect(screen.queryByRole('button', { name: /^Sick note/ })).toBeNull()

  await pickType('Sick day')
  // A dropdown trigger naming the current value, not a checkbox.
  const trigger = screen.getByRole('button', { name: /^Sick note/ })
  expect(trigger.textContent).toContain('Without sick note')
  expect(screen.queryByRole('checkbox', { name: /Sick note/ })).toBeNull()

  await fireEvent.click(trigger)
  const menu = await screen.findByRole('dialog', { name: 'Sick note' })
  const options = within(menu).getAllByRole('button')
  expect(options.map((one) => one.textContent?.trim())).toEqual([
    'Without sick note',
    'With sick note',
  ])
  expect(options[0].getAttribute('aria-pressed')).toBe('true')
  await fireEvent.click(options[1])
  expect(trigger.textContent).toContain('With sick note')

  // The child type allows one too...
  await pickType('Sick day of a child')
  expect(screen.getByRole('button', { name: /^Sick note/ }).textContent).toContain('With sick note')
  // ...another type hides it...
  await pickType('Holiday from quota')
  expect(screen.queryByRole('button', { name: /^Sick note/ })).toBeNull()
  // ...and switching back starts from the neutral value again.
  await pickType('Sick day')
  expect(screen.getByRole('button', { name: /^Sick note/ }).textContent).toContain(
    'Without sick note',
  )
})

test('Escape closes the sick note menu, not the form', async () => {
  await openAbsenceForm()
  await pickType('Sick day')
  await fireEvent.click(screen.getByRole('button', { name: /^Sick note/ }))
  // Opening puts focus on the first option, so the menu hears the key.
  const first = await screen.findByRole('button', { name: 'Without sick note' })
  await fireEvent.keyDown(first, { key: 'Escape' })

  await waitFor(() => expect(screen.queryByRole('dialog', { name: 'Sick note' })).toBeNull())
  expect(screen.getByRole('dialog', { name: 'Book an Absence in Clockodo' })).toBeTruthy()
  expect(document.activeElement).toBe(screen.getByRole('button', { name: /^Sick note/ }))
})

test('Escape closes the type menu, not the form', async () => {
  await openAbsenceForm()
  await fireEvent.click(screen.getByRole('button', { name: /^Type/ }))
  // Opening puts focus on the first option, so the menu hears the key.
  const first = await screen.findByRole('button', { name: 'Holiday from quota' })
  await fireEvent.keyDown(first, { key: 'Escape' })

  await waitFor(() => expect(screen.queryByRole('dialog', { name: 'Absence type' })).toBeNull())
  expect(screen.getByRole('dialog', { name: 'Book an Absence in Clockodo' })).toBeTruthy()
})

test('Escape closes an open menu from its trigger too', async () => {
  await openAbsenceForm()
  await pickType('Sick day')
  const trigger = screen.getByRole('button', { name: /^Sick note/ })
  await fireEvent.click(trigger)
  await screen.findByRole('dialog', { name: 'Sick note' })

  // Shift+Tab from the first option lands back on the trigger, outside the menu.
  trigger.focus()
  await fireEvent.keyDown(trigger, { key: 'Escape' })
  await waitFor(() => expect(screen.queryByRole('dialog', { name: 'Sick note' })).toBeNull())
  expect(screen.getByRole('dialog', { name: 'Book an Absence in Clockodo' })).toBeTruthy()
  expect(document.activeElement).toBe(trigger)
})

test('Escape still closes the form after switching away from a sick-day type', async () => {
  await openAbsenceForm()
  await pickType('Sick day')
  await fireEvent.click(screen.getByRole('button', { name: /^Sick note/ }))
  await screen.findByRole('dialog', { name: 'Sick note' })

  // Picking another type unmounts the sick note menu; it must not stay "open".
  await pickType('Holiday from quota')
  expect(screen.queryByRole('dialog', { name: 'Sick note' })).toBeNull()
  await fireEvent.keyDown(screen.getByRole('dialog', { name: 'Book an Absence in Clockodo' }), {
    key: 'Escape',
  })
  await waitFor(() =>
    expect(screen.queryByRole('dialog', { name: 'Book an Absence in Clockodo' })).toBeNull(),
  )
})

test.each([
  { typeLabel: 'Sick day', absenceType: 4, option: 'With sick note', sickNote: true },
  { typeLabel: 'Sick day', absenceType: 4, option: 'Without sick note', sickNote: false },
  { typeLabel: 'Sick day of a child', absenceType: 5, option: 'With sick note', sickNote: true },
])(
  'the sick note "$option" travels with a $typeLabel booking',
  async ({ typeLabel, absenceType, option, sickNote }) => {
    const calls = await openAbsenceForm()
    await pickType(typeLabel)
    await fireEvent.click(screen.getByRole('button', { name: /^Sick note/ }))
    await fireEvent.click(await screen.findByRole('button', { name: option }))
    await fireEvent.click(screen.getByRole('button', { name: 'Book Absence' }))

    await waitFor(() => expect(calls.map(([cmd]) => cmd)).toContain('book_absence'))
    const [, args] = calls.find(([cmd]) => cmd === 'book_absence')!
    expect(args.booking).toMatchObject({ absenceType, sickNote })
  },
)

test('booked Absences shade their days and open read-only', async () => {
  const holiday: AbsenceView = {
    id: 1,
    startDate: '2026-12-14',
    endDate: '2026-12-16',
    absenceType: 1,
    status: 'approved',
    halfDay: false,
    note: 'Christmas',
    countDays: 3,
  }
  const sickHalf: AbsenceView = {
    id: 2,
    startDate: '2026-12-17',
    endDate: '2026-12-17',
    absenceType: 4,
    status: 'enquired',
    halfDay: true,
    sickNote: true,
  }
  serve({
    tracker: ada,
    absences: [holiday, sickHalf],
    // A Time entry gives Monday a lane to draw in.
    entries: [mockups],
    occurrences: [
      timed('Planning', '2026-12-14T10:00:00Z', '2026-12-14T11:00:00Z'),
      timed('Review', '2026-12-17T14:00:00Z', '2026-12-17T15:00:00Z'),
    ],
  })
  render(WeekView, { zone: 'UTC' })

  // One bar per Absence in the All-day strip, spanning its dates.
  const chips = await screen.findAllByRole('button', { name: /Holiday from quota, approved/ })
  expect(chips).toHaveLength(1)
  const chip = chips[0]
  const halfChip = await screen.findByRole('button', { name: /Sick day, enquired/ })
  expect(halfChip.className).toContain('enquired')
  // The sick-day family reads in the danger tone; leave does not.
  expect(halfChip.className).toContain('sick')
  expect(chip.className).not.toContain('sick')

  await fireEvent.click(chip)
  const details = await screen.findByRole('dialog', { name: /Absence: Holiday from quota/ })
  expect(details.textContent).toContain(absenceSpanText(holiday))
  expect(details.textContent).toContain('approved')
  expect(details.textContent).toContain('Christmas')
})

test('tracked time on the span warns without blocking the booking', async () => {
  const calls = serve({ tracker: ada, entries: [today] })
  render(WeekView, { zone: 'UTC' })
  await fireEvent.click(await absenceButton())
  await screen.findByRole('dialog', { name: 'Book an Absence in Clockodo' })
  expect((await screen.findByText(/already have tracked time/)).textContent).toContain(
    'already have tracked time',
  )

  await fireEvent.click(screen.getByRole('button', { name: 'Book Absence' }))
  await waitFor(() => expect(calls.map(([cmd]) => cmd)).toContain('book_absence'))
})

test('the span read shows its loading status, and the warning only after it lands', async () => {
  let release!: () => void
  const gate = new Promise<void>((resolve) => (release = resolve))
  const outside: TimeEntryView = {
    ...mockups,
    id: 2,
    start: '2026-12-21T09:00:00Z',
    end: '2026-12-21T10:00:00Z',
  }
  await openAbsenceForm({ tracker: ada, spanEntries: [outside], spanGate: gate })
  await fireEvent.input(screen.getByLabelText(/Start date/), { target: { value: '2026-12-21' } })

  expect(await screen.findByText(/Reading tracked time on these dates/)).toBeTruthy()
  expect(screen.queryByText(/already have tracked time/)).toBeNull()
  release()
  expect(await screen.findByText(/already have tracked time/)).toBeTruthy()
})

test('a failed span read shows its error and no shown-week warning', async () => {
  await openAbsenceForm({
    tracker: ada,
    entries: [{ ...mockups, start: '2026-12-19T08:00:00Z', end: '2026-12-19T09:00:00Z' }],
    spanEntries: [],
    spanError: { kind: 'network', message: 'Clockodo is offline' },
  })
  await fireEvent.input(screen.getByLabelText(/Start date/), { target: { value: '2026-12-18' } })
  await fireEvent.input(screen.getByLabelText(/End date/), { target: { value: '2026-12-22' } })

  expect(await screen.findByText(/Could not read the tracked time on these dates/)).toBeTruthy()
  // The shown week's Dec 19 entry is not presented as the selected span's.
  expect(screen.queryByText(/already have tracked time/)).toBeNull()
  expect(screen.queryByRole('button', { name: 'Remove' })).toBeNull()
})

test('rapid span edits refresh only the latest span', async () => {
  const calls = await openAbsenceForm({ tracker: ada, spanEntries: [] })
  const start = screen.getByLabelText(/Start date/)
  await fireEvent.input(start, { target: { value: '2026-12-21' } })
  await fireEvent.input(start, { target: { value: '2026-12-22' } })

  await waitFor(() =>
    expect(
      calls.some(([cmd, args]) => cmd === 'refresh_time_entries' && args.fromDate === '2026-12-22'),
    ).toBe(true),
  )
  expect(
    calls.some(([cmd, args]) => cmd === 'refresh_time_entries' && args.fromDate === '2026-12-21'),
  ).toBe(false)
})

test('the warned tracked entry is listed and can be removed from the tracker', async () => {
  const calls = serve({ tracker: ada, entries: [today] })
  render(WeekView, { zone: 'UTC' })
  await fireEvent.click(await absenceButton())
  await screen.findByRole('dialog', { name: 'Book an Absence in Clockodo' })

  // Listed in the form with its time, Project and Service.
  const form = screen.getByRole('dialog', { name: 'Book an Absence in Clockodo' })
  expect((await within(form).findByText(/08:00–09:00/)).textContent).toContain('Website · Design')

  await fireEvent.click(screen.getByRole('button', { name: 'Remove' }))
  await waitFor(() => expect(calls.map(([cmd]) => cmd)).toContain('delete_time_entry'))
  const [, args] = calls.find(([cmd]) => cmd === 'delete_time_entry')!
  expect(args).toEqual({ entryId: 1, zone: 'UTC' })
  // The warning goes with it, and the Absence form stays open.
  await waitFor(() => expect(screen.queryByText(/already have tracked time/)).toBeNull())
  expect(screen.getByRole('dialog', { name: 'Book an Absence in Clockodo' })).toBeTruthy()
  // Focus moved on deliberately instead of falling to the body.
  await waitFor(() => expect(document.activeElement).toBe(screen.getByLabelText(/Start date/)))
})

test('a sick day blocks booking work on its days, naming the Absence', async () => {
  const sick: AbsenceView = {
    id: 5,
    startDate: '2026-12-16',
    endDate: '2026-12-16',
    absenceType: 4,
    status: 'approved',
    halfDay: false,
  }
  serve({ tracker: ada, absences: [sick] })
  render(WeekView, { zone: 'UTC' })
  await screen.findByRole('button', { name: /Sick day, approved/ })

  await fireEvent.keyDown(window, { key: 'b' })
  expect((await screen.findByRole('alert')).textContent).toContain(
    `Cannot book work on ${absenceDateText('2026-12-16')}: Sick day`,
  )
  expect(screen.queryByRole('dialog', { name: 'Book a Time entry in Clockodo' })).toBeNull()
})

test('a blocked day shows a not-allowed surface that refuses a lane drag', async () => {
  const sick: AbsenceView = {
    id: 5,
    startDate: '2026-12-14',
    endDate: '2026-12-14',
    absenceType: 4,
    status: 'approved',
    halfDay: false,
  }
  // A Time entry draws Monday's lane, where the press would otherwise book.
  serve({ tracker: ada, absences: [sick], entries: [mockups] })
  render(WeekView, { zone: 'UTC' })
  await screen.findByRole('button', { name: /Sick day, approved/ })
  const overlay = document.querySelector('.absence-block') as HTMLElement
  expect(overlay).toBeTruthy()
  expect(overlay.title).toContain('Sick day')
  expect(getComputedStyle(overlay).cursor).toBe('not-allowed')

  const grid = document.querySelector<HTMLElement>('.grid')!
  const HOUR = 60
  const WIDTH = 700
  grid.getBoundingClientRect = () => new DOMRect(0, 0, WIDTH, 24 * HOUR)
  const column = columns(weekDays('2026-12-16'), '2026-12-16')[0]
  const x = ((column.left + column.width * 0.82) / 100) * WIDTH
  // The press lands on the overlay, as the pointer would.
  await fireEvent.pointerDown(overlay, { clientX: x, clientY: 12 * HOUR, button: 0, pointerId: 1 })
  await fireEvent.pointerMove(grid, { clientX: x, clientY: 14 * HOUR, pointerId: 1 })
  expect(screen.queryByTestId('lane-preview')).toBeNull()
  await fireEvent.pointerUp(grid, { clientX: x, clientY: 14 * HOUR, pointerId: 1 })
  expect(screen.queryByRole('dialog', { name: 'Book a Time entry in Clockodo' })).toBeNull()
})

test('a Time entry drag onto a blocked day previews nothing and applies nothing', async () => {
  const sick: AbsenceView = {
    id: 5,
    startDate: '2026-12-15',
    endDate: '2026-12-15',
    absenceType: 4,
    status: 'approved',
    halfDay: false,
  }
  const calls = serve({ tracker: ada, absences: [sick], entries: [mockups] })
  render(WeekView, { zone: 'UTC' })

  const run = await screen.findByRole('button', { name: /Acme · Website/ })
  const grid = document.querySelector<HTMLElement>('.grid')!
  const HOUR = 60
  const WIDTH = 700
  grid.getBoundingClientRect = () => new DOMRect(0, 0, WIDTH, 24 * HOUR)
  const dayColumns = columns(weekDays('2026-12-16'), '2026-12-16')
  const point = (day: number, hours: number) => ({
    clientX: ((dayColumns[day].left + dayColumns[day].width * 0.82) / 100) * WIDTH,
    clientY: hours * HOUR,
  })
  const from = point(0, 8.5)
  // Tuesday, the sick day.
  const to = point(1, 8.5)
  await fireEvent.pointerDown(run, { ...from, button: 0, pointerId: 1 })
  await fireEvent.pointerMove(run, { ...to, pointerId: 1 })
  expect(screen.queryByTestId('entry-preview')).toBeNull()
  await fireEvent.pointerUp(run, { ...to, pointerId: 1 })

  expect((await screen.findByRole('alert')).textContent).toContain('Cannot move work onto')
  expect(calls.map(([cmd]) => cmd)).not.toContain('update_time_entry')
})

test('the booking dialog refuses moving its span onto a blocked day', async () => {
  const sick: AbsenceView = {
    id: 5,
    startDate: '2026-12-15',
    endDate: '2026-12-15',
    absenceType: 4,
    status: 'approved',
    halfDay: false,
  }
  const calls = serve({
    tracker: ada,
    absences: [sick],
    pickers: {
      customers: [{ id: 1, name: 'Acme', billableDefault: true, serviceAssignments: [] }],
      projects: [],
      subprojects: [],
      services: [{ id: 5, name: 'Meetings' }],
    },
  })
  render(WeekView, { zone: 'UTC' })
  await screen.findByRole('button', { name: /Sick day, approved/ })

  await fireEvent.keyDown(window, { key: 'b' })
  await fireEvent.click(await screen.findByRole('button', { name: 'Acme' }))
  await fireEvent.click(await screen.findByRole('button', { name: 'No project' }))
  const day = screen.getByLabelText('Day')
  await fireEvent.input(day, { target: { value: '2026-12-15' } })
  await fireEvent.click(screen.getByRole('button', { name: BOOK }))

  expect(screen.getByRole('alert').textContent).toContain('Cannot book work on')
  expect(calls.map(([cmd]) => cmd)).not.toContain('book_tracking')
})

test('a half day blocks no booking: Clockodo does not say which half is off (#614)', async () => {
  const sickHalf: AbsenceView = {
    id: 5,
    startDate: '2026-12-14',
    endDate: '2026-12-14',
    absenceType: 4,
    status: 'approved',
    halfDay: true,
  }
  serve({ tracker: ada, absences: [sickHalf], entries: [mockups] })
  render(WeekView, { zone: 'UTC' })
  await screen.findByRole('button', { name: /Sick day, approved/ })
  expect(document.querySelector('.absence-block')).toBeNull()
})

test('home office is an Absence on a working day: booking stays allowed', async () => {
  const homeOffice: AbsenceView = {
    id: 6,
    startDate: '2026-12-16',
    endDate: '2026-12-16',
    absenceType: 8,
    status: 'approved',
    halfDay: false,
  }
  serve({ tracker: ada, absences: [homeOffice] })
  render(WeekView, { zone: 'UTC' })
  await screen.findByRole('button', { name: /Home office, approved/ })

  await fireEvent.keyDown(window, { key: 'b' })
  expect(await screen.findByRole('dialog', { name: 'Book a Time entry in Clockodo' })).toBeTruthy()
  expect(screen.queryByRole('alert')).toBeNull()
})

test('tracking an Event on a sick day is refused by the dialog, until its Day moves off (#569)', async () => {
  const sick: AbsenceView = {
    id: 5,
    startDate: '2026-12-16',
    endDate: '2026-12-16',
    absenceType: 4,
    status: 'enquired',
    halfDay: false,
  }
  const calls = serve({
    tracker: ada,
    absences: [sick],
    occurrences: [timed('Planning', '2026-12-16T10:00:00Z', '2026-12-16T11:00:00Z')],
    pickers: {
      customers: [{ id: 1, name: 'Acme', billableDefault: true, serviceAssignments: [] }],
      projects: [],
      subprojects: [],
      services: [{ id: 5, name: 'Meetings' }],
    },
  })
  render(WeekView, { zone: 'UTC' })
  await screen.findByRole('article', { name: /Planning/ })
  await screen.findByRole('button', { name: /Sick day, enquired/ })

  await fireEvent.keyDown(window, { key: 'Tab' })
  await fireEvent.keyDown(window, { key: 'c' })
  const dialog = await screen.findByRole('dialog', { name: 'Track in Clockodo' })
  expect(within(dialog).getByRole('alert').textContent).toContain(
    `Cannot book work on ${absenceDateText('2026-12-16')}: Sick day`,
  )
  await fireEvent.click(await screen.findByRole('button', { name: 'Acme' }))
  await fireEvent.click(await screen.findByRole('button', { name: 'No project' }))
  const book = screen.getByRole('button', { name: BOOK })
  expect(book).toHaveProperty('disabled', true)
  await fireEvent.keyDown(book.closest('.track')!, { key: 'Enter' })
  expect(calls.map(([cmd]) => cmd)).not.toContain('book_tracking')

  await fireEvent.input(screen.getByLabelText('Day'), { target: { value: '2026-12-17' } })
  expect(within(dialog).queryByRole('alert')).toBeNull()
  expect(book).toHaveProperty('disabled', false)
})

test('c stays offered for an Event on a home office day', async () => {
  const homeOffice: AbsenceView = {
    id: 6,
    startDate: '2026-12-16',
    endDate: '2026-12-16',
    absenceType: 8,
    status: 'approved',
    halfDay: false,
  }
  serve({
    tracker: ada,
    absences: [homeOffice],
    occurrences: [timed('Planning', '2026-12-16T10:00:00Z', '2026-12-16T11:00:00Z')],
  })
  render(WeekView, { zone: 'UTC' })
  await screen.findByRole('article', { name: /Planning/ })

  await fireEvent.keyDown(window, { key: 'Tab' })
  await fireEvent.keyDown(window, { key: 'c' })
  expect(await screen.findByRole('dialog', { name: 'Track in Clockodo' })).toBeTruthy()
})

test('offline, the last fetched Absences stay visible from the cache', async () => {
  serve({
    tracker: ada,
    refreshError: { kind: 'network', message: 'offline' },
    absences: [{ ...bookedAbsence, startDate: '2026-12-14', endDate: '2026-12-14' }],
  })
  render(WeekView, { zone: 'UTC' })
  expect(await screen.findByRole('button', { name: /Holiday from quota, enquired/ })).toBeTruthy()
})

test('with no tracker connected, no Absence shows and none can be booked', async () => {
  serve({
    tracker: null,
    absences: [{ ...bookedAbsence, startDate: '2026-12-14', endDate: '2026-12-14' }],
  })
  render(WeekView, { zone: 'UTC' })
  // The week behaves as Calendar: no lane, no chips, no Absence button.
  await screen.findAllByRole('columnheader')
  expect(screen.queryByRole('button', { name: /Holiday from quota/ })).toBeNull()
  expect(queryAbsenceButton()).toBeNull()
  await fireEvent.keyDown(window, { key: 'a' })
  expect(screen.queryByRole('dialog', { name: 'Book an Absence in Clockodo' })).toBeNull()
})

test('Calendar only draws no Absence', async () => {
  serve({
    tracker: ada,
    absences: [{ ...bookedAbsence, startDate: '2026-12-14', endDate: '2026-12-14' }],
  })
  render(WeekView, { zone: 'UTC' })
  await screen.findByRole('button', { name: /Holiday from quota, enquired/ })

  const modes = screen.getByRole('group', { name: 'Week view' })
  await fireEvent.click(within(modes).getByRole('button', { name: 'Calendar' }))
  await waitFor(() =>
    expect(screen.queryByRole('button', { name: /Holiday from quota/ })).toBeNull(),
  )
})

test('switching to Calendar from a focused Absence keeps focus on the switch', async () => {
  serve({
    tracker: ada,
    absences: [{ ...bookedAbsence, startDate: '2026-12-14', endDate: '2026-12-14' }],
  })
  render(WeekView, { zone: 'UTC' })
  const bar = await screen.findByRole('button', { name: /Holiday from quota, enquired/ })
  bar.focus()
  // Combined -> Time entries keeps the bar; Time entries -> Calendar drops it.
  await fireEvent.keyDown(window, { key: 'w' })
  await fireEvent.keyDown(window, { key: 'w' })

  const modes = screen.getByRole('group', { name: 'Week view' })
  await waitFor(() =>
    expect(document.activeElement).toBe(within(modes).getByRole('button', { name: 'Calendar' })),
  )
})

test('a switch away from an open Absence popover hands focus to the view switch', async () => {
  serve({
    tracker: ada,
    absences: [{ ...bookedAbsence, startDate: '2026-12-14', endDate: '2026-12-14' }],
  })
  render(WeekView, { zone: 'UTC' })
  await fireEvent.click(await screen.findByRole('button', { name: /Holiday from quota, enquired/ }))
  const pop = document.querySelector<HTMLElement>('.pop')!
  expect(pop).toBeTruthy()
  pop.focus()

  const modes = screen.getByRole('group', { name: 'Week view' })
  await fireEvent.click(within(modes).getByRole('button', { name: 'Calendar' }))
  await waitFor(() =>
    expect(document.activeElement).toBe(within(modes).getByRole('button', { name: 'Calendar' })),
  )
})

test('a tracker that needs login greys Absences and offers no booking', async () => {
  serve({
    tracker: { ...ada, needsLogin: true },
    absences: [{ ...bookedAbsence, startDate: '2026-12-14', endDate: '2026-12-14' }],
  })
  render(WeekView, { zone: 'UTC' })
  const chip = await screen.findByRole('button', { name: /Holiday from quota/ })
  expect(chip.className).toContain('stale')
  expect(queryAbsenceButton()).toBeNull()

  await fireEvent.keyDown(window, { key: 'a' })
  expect(screen.queryByRole('dialog', { name: 'Book an Absence in Clockodo' })).toBeNull()
})

test('one header button books an Absence in both Time tracking views, none in Calendar (#615)', async () => {
  serve({ tracker: ada })
  render(WeekView, { zone: 'UTC' })
  const button = await absenceButton()
  // Just before Commands, and in no day header.
  expect(button.nextElementSibling).toBe(screen.getByRole('button', { name: /Commands/ }))
  expect(button.title).toBe('Book an Absence (a)')
  const inDayHeaders = () =>
    screen.getAllByRole('columnheader').flatMap((head) => within(head).queryAllByRole('button'))
  expect(inDayHeaders()).toHaveLength(0)

  const modes = screen.getByRole('group', { name: 'Week view' })
  await fireEvent.click(within(modes).getByRole('button', { name: 'Time tracking' }))
  await absenceButton()
  expect(inDayHeaders()).toHaveLength(0)

  // The focused button goes with the lane; the keyboard stays in the header.
  ;(await absenceButton()).focus()
  await fireEvent.keyDown(window, { key: 'w' })
  await waitFor(() => expect(queryAbsenceButton()).toBeNull())
  await waitFor(() =>
    expect(document.activeElement).toBe(within(modes).getByRole('button', { name: 'Calendar' })),
  )
})

test('the header button needs no Calendar (#615)', async () => {
  serve({ tracker: ada, calendars: [] })
  render(WeekView, { zone: 'UTC' })
  await screen.findByText(/No Calendars/)
  await fireEvent.click(await absenceButton())
  await absenceForm()
})

test('the header button opens the form on the selected Event’s day (#615)', async () => {
  const calls = serve({
    tracker: ada,
    occurrences: [timed('Planning', '2026-12-14T10:00:00Z', '2026-12-14T11:00:00Z')],
  })
  render(WeekView, { zone: 'UTC' })
  await screen.findByRole('article', { name: /Planning/ })
  await fireEvent.keyDown(window, { key: 'Tab' })

  // Enter and Space are the button's own: they never open the Event.
  const button = await absenceButton()
  button.focus()
  expect(await fireEvent.keyDown(button, { key: 'Enter' })).toBe(true)
  expect(await fireEvent.keyDown(button, { key: ' ' })).toBe(true)
  await fireEvent.click(button)

  await absenceForm()
  expect(screen.getByLabelText(/Start date/)).toHaveProperty('value', '2026-12-14')
  expect(calls.map(([cmd]) => cmd)).not.toContain('get_occurrence')
})

test('the header button on a locked day announces the edit lock (#361, #615)', async () => {
  // Today, Wednesday the 16th, is before the Friday lock.
  serve({ tracker: { ...ada, editLock: '2026-12-18' } })
  render(WeekView, { zone: 'UTC' })
  await fireEvent.click(await absenceButton())

  expect(screen.queryByRole('dialog', { name: 'Book an Absence in Clockodo' })).toBeNull()
  const toast = await screen.findByTestId('toast')
  expect(toast.textContent).toContain('Absences before 2026-12-18 are locked by the edit lock')
})

test('the first editable day still books an Absence (#361)', async () => {
  // Today, Wednesday the 16th, is the lock's own date.
  serve({ tracker: { ...ada, editLock: '2026-12-16' } })
  render(WeekView, { zone: 'UTC' })
  await fireEvent.click(await absenceButton())
  await absenceForm()
  expect(screen.getByLabelText(/Start date/)).toHaveProperty('value', '2026-12-16')
})

test('the shortcut on a locked day announces the edit lock instead of opening the form (#361)', async () => {
  serve({ tracker: { ...ada, editLock: '2026-12-18' } })
  render(WeekView, { zone: 'UTC' })
  // Today, Wednesday the 16th, is before the Friday lock.
  await absenceButton()

  await fireEvent.keyDown(window, { key: 'a' })

  expect(screen.queryByRole('dialog', { name: 'Book an Absence in Clockodo' })).toBeNull()
  const toast = await screen.findByTestId('toast')
  expect(toast.textContent).toContain('Absences before 2026-12-18 are locked by the edit lock')
})

test('a failed removal resyncs the lane and keeps the error visible', async () => {
  const calls = serve({
    tracker: ada,
    entries: [today],
    deleteError: { kind: 'bookingUncertain', message: 'Clockodo did not answer' },
  })
  render(WeekView, { zone: 'UTC' })
  await fireEvent.click(await absenceButton())
  await screen.findByRole('dialog', { name: 'Book an Absence in Clockodo' })

  await fireEvent.click(await screen.findByRole('button', { name: 'Remove' }))
  await waitFor(() => expect(calls.map(([cmd]) => cmd)).toContain('refresh_time_entries'))
  const cmds = calls.map(([cmd]) => cmd)
  const deleted = cmds.indexOf('delete_time_entry')
  expect(cmds.lastIndexOf('refresh_time_entries')).toBeGreaterThan(deleted)
  expect(screen.getByRole('alert').textContent).toContain('Clockodo did not answer')
})

test('Ctrl-copying an entry onto its own blocked Absence day is refused', async () => {
  const sick: AbsenceView = {
    id: 5,
    startDate: '2026-12-14',
    endDate: '2026-12-14',
    absenceType: 4,
    status: 'approved',
    halfDay: false,
  }
  const calls = serve({ tracker: ada, absences: [sick], entries: [mockups] })
  render(WeekView, { zone: 'UTC' })

  const run = await screen.findByRole('button', { name: /Acme · Website/ })
  const grid = document.querySelector<HTMLElement>('.grid')!
  const HOUR = 60
  const WIDTH = 700
  grid.getBoundingClientRect = () => new DOMRect(0, 0, WIDTH, 24 * HOUR)
  const column = columns(weekDays('2026-12-16'), '2026-12-16')[0]
  const x = ((column.left + column.width * 0.82) / 100) * WIDTH
  await fireEvent.pointerDown(run, { clientX: x, clientY: 8.5 * HOUR, button: 0, pointerId: 1 })
  await fireEvent.pointerMove(run, { clientX: x, clientY: 10 * HOUR, ctrlKey: true, pointerId: 1 })
  // A copy is new work: the "already on this Absence" exception is an
  // edit's, so the preview agrees with the refused drop.
  expect(screen.queryByTestId('entry-preview')).toBeNull()
  await fireEvent.pointerUp(run, { clientX: x, clientY: 10 * HOUR, ctrlKey: true, pointerId: 1 })

  expect((await screen.findByRole('alert')).textContent).toContain('Cannot move work onto')
  expect(calls.map(([cmd]) => cmd)).not.toContain('book_tracking')
})

test('Enter on a focused Absence bar does not open the selected Event', async () => {
  const holiday: AbsenceView = {
    id: 1,
    startDate: '2026-12-14',
    endDate: '2026-12-14',
    absenceType: 1,
    status: 'approved',
    halfDay: false,
  }
  const calls = serve({
    tracker: ada,
    absences: [holiday],
    occurrences: [timed('Planning', '2026-12-14T10:00:00Z', '2026-12-14T11:00:00Z')],
  })
  render(WeekView, { zone: 'UTC' })
  await screen.findByRole('article', { name: /Planning/ })
  await fireEvent.keyDown(window, { key: 'Tab' })

  const bar = await screen.findByRole('button', { name: /Holiday from quota, approved/ })
  await fireEvent.keyDown(bar, { key: 'Enter' })
  expect(calls.map(([cmd]) => cmd)).not.toContain('get_occurrence')
})

test('pressing the header button again keeps the open form and its uncertain booking', async () => {
  const calls = await openAbsenceForm({
    tracker: ada,
    bookError: { kind: 'bookingUncertain', message: 'Clockodo did not answer' },
  })
  await fireEvent.input(screen.getByLabelText(/Start date/), { target: { value: '2026-12-17' } })
  await fireEvent.click(screen.getByRole('button', { name: 'Book Absence' }))
  await screen.findByRole('alert')

  await fireEvent.click(await absenceButton())
  await tick()

  // The same form: its draft stays, and it can't book a second time.
  expect(screen.getByLabelText(/Start date/)).toHaveProperty('value', '2026-12-17')
  const book = screen.getByRole('button', { name: 'Book Absence' })
  expect(book).toHaveProperty('disabled', true)
  await fireEvent.click(book)
  expect(calls.filter(([cmd]) => cmd === 'book_absence')).toHaveLength(1)
})

test('an outside press while booking keeps the form open', async () => {
  let release!: () => void
  serve({ tracker: ada, bookGate: new Promise<void>((resolve) => (release = resolve)) })
  render(WeekView, { zone: 'UTC' })
  await fireEvent.click(await absenceButton())
  const form = () => screen.queryByRole('dialog', { name: 'Book an Absence in Clockodo' })
  await form()
  await fireEvent.click(screen.getByRole('button', { name: 'Book Absence' }))
  // In flight: the busy form cannot be dismissed by an outside press,
  // so a later uncertain answer still reaches it.
  await waitFor(() => expect(screen.queryByRole('button', { name: 'Book Absence' })).toBeNull())
  await fireEvent.pointerDown(document.body)
  expect(form()).toBeTruthy()

  release()
  await waitFor(() => expect(form()).toBeNull())
})

test('a booking answered after a view switch closed its form is still announced', async () => {
  let release!: () => void
  await openAbsenceForm({
    tracker: ada,
    bookGate: new Promise<void>((resolve) => (release = resolve)),
  })
  await fireEvent.click(screen.getByRole('button', { name: 'Book Absence' }))
  const modes = screen.getByRole('group', { name: 'Week view' })
  await fireEvent.click(within(modes).getByRole('button', { name: 'Calendar' }))
  const form = () => screen.queryByRole('dialog', { name: 'Book an Absence in Clockodo' })
  await waitFor(() => expect(form()).toBeNull())

  release()
  expect(await screen.findByText(/enquired — awaiting approval/)).toBeTruthy()
})

test('a form reopened during its outro starts fresh, and a late booking answer leaves it alone', async () => {
  // The closing form's outro never ends, so the reopen lands during it.
  const animate = vi
    .spyOn(Element.prototype, 'animate')
    .mockImplementation(
      () =>
        ({ cancel() {}, finished: new Promise(() => {}), currentTime: 0 }) as unknown as Animation,
    )
  onTestFinished(() => animate.mockRestore())
  let release!: () => void
  await openAbsenceForm({
    tracker: ada,
    bookGate: new Promise<void>((resolve) => (release = resolve)),
  })
  await fireEvent.input(screen.getByLabelText(/Start date/), { target: { value: '2026-12-17' } })
  await fireEvent.click(screen.getByRole('button', { name: 'Book Absence' }))
  const modes = screen.getByRole('group', { name: 'Week view' })
  await fireEvent.click(within(modes).getByRole('button', { name: 'Calendar' }))
  await fireEvent.click(within(modes).getByRole('button', { name: 'Calendar + Time tracking' }))
  await fireEvent.click(await absenceButton())
  const start = () => screen.getAllByLabelText<HTMLInputElement>(/Start date/).at(-1)!
  await waitFor(() => expect(start().value).toBe('2026-12-16'))

  release()
  expect(await screen.findByText(/enquired — awaiting approval/)).toBeTruthy()
  expect(start().value).toBe('2026-12-16')
  expect(screen.getByRole('button', { name: 'Book Absence' })).toBeTruthy()
})

test('an overtime reduction does not block work booking', async () => {
  const overtime: AbsenceView = {
    id: 9,
    startDate: '2026-12-16',
    endDate: '2026-12-16',
    absenceType: 3,
    status: 'approved',
    halfDay: false,
    countHours: 2,
  }
  serve({ tracker: ada, absences: [overtime] })
  render(WeekView, { zone: 'UTC' })
  await screen.findByRole('button', { name: /Reduction of overtime, approved/ })
  // Its hours sit at no known time of day: no blocked surface, and booking opens.
  expect(document.querySelector('.absence-block')).toBeNull()
  await fireEvent.keyDown(window, { key: 'b' })
  expect(await screen.findByRole('dialog', { name: 'Book a Time entry in Clockodo' })).toBeTruthy()
})

test('a half-day Absence clashes with no tracked time, morning or afternoon', async () => {
  const at = (id: number, start: string, end: string) => ({
    ...mockups,
    id,
    start: `2026-12-16T${start}:00Z`,
    end: `2026-12-16T${end}:00Z`,
  })
  serve({ tracker: ada, entries: [at(1, '08:00', '09:00'), at(2, '14:00', '15:00')] })
  render(WeekView, { zone: 'UTC' })
  await fireEvent.click(await absenceButton())
  await screen.findByRole('dialog', { name: 'Book an Absence in Clockodo' })
  expect(await screen.findByText(/already have tracked time/)).toBeTruthy()
  await fireEvent.click(screen.getByLabelText(/Half day/))
  await waitFor(() => expect(screen.queryByText(/already have tracked time/)).toBeNull())
})

test('an uncertain booking resyncs the lane and keeps its message', async () => {
  const calls = serve({
    tracker: ada,
    bookError: { kind: 'bookingUncertain', message: 'Clockodo did not answer' },
  })
  render(WeekView, { zone: 'UTC' })
  await fireEvent.click(await absenceButton())
  await screen.findByRole('dialog', { name: 'Book an Absence in Clockodo' })
  await fireEvent.click(screen.getByRole('button', { name: 'Book Absence' }))

  const cmds = calls.map(([cmd]) => cmd)
  await waitFor(() =>
    expect(cmds.lastIndexOf('refresh_time_entries')).toBeGreaterThan(cmds.indexOf('book_absence')),
  )
  expect(screen.getByRole('alert').textContent).toContain('Clockodo did not answer')
  // Latched: the same form never posts again.
  expect(screen.getByRole('button', { name: 'Book Absence' }).hasAttribute('disabled')).toBe(true)
})

test('the Absence form refuses invalid dates, years, hours and note lengths before booking', async () => {
  const calls = await openAbsenceForm()
  const form = screen.getByRole('dialog', { name: 'Book an Absence in Clockodo' })
  ;(form.querySelector('form') as HTMLFormElement).noValidate = true
  const start = screen.getByLabelText(/Start date/)
  const end = screen.getByLabelText(/End date/)
  const submit = () => fireEvent.click(screen.getByRole('button', { name: 'Book Absence' }))

  await fireEvent.input(start, { target: { value: '2026-12-31' } })
  await fireEvent.input(end, { target: { value: '2027-01-01' } })
  await submit()
  expect((await within(form).findByRole('alert')).textContent).toContain('same calendar year')

  await fireEvent.input(start, { target: { value: '' } })
  await submit()
  expect((await within(form).findByRole('alert')).textContent).toContain('start date')

  await fireEvent.input(start, { target: { value: '2026-12-16' } })
  await fireEvent.input(end, { target: { value: '2026-12-16' } })
  await pickType('Reduction of overtime')
  await submit()
  expect((await within(form).findByRole('alert')).textContent).toContain('hours')

  const hours = screen.getByLabelText(/Hours/)
  for (const value of ['0', '1001']) {
    await fireEvent.input(hours, { target: { value } })
    await submit()
    expect((await within(form).findByRole('alert')).textContent).toContain('hours')
  }

  await pickType('Holiday from quota')
  await fireEvent.input(screen.getByLabelText(/^Note/), { target: { value: 'x'.repeat(513) } })
  await submit()
  expect((await within(form).findByRole('alert')).textContent).toContain('note is too long')

  await fireEvent.input(screen.getByLabelText(/^Note/), { target: { value: '' } })
  await fireEvent.input(screen.getByLabelText(/^Public note/), {
    target: { value: 'x'.repeat(513) },
  })
  await submit()
  expect((await within(form).findByRole('alert')).textContent).toContain('public note is too long')

  expect(calls.map(([cmd]) => cmd)).not.toContain('book_absence')
})

test('an open Absence form and Absence details follow a language change', async () => {
  const sick: AbsenceView = {
    id: 8,
    startDate: '2026-12-18',
    endDate: '2026-12-18',
    absenceType: 4,
    status: 'approved',
    halfDay: true,
    sickNote: true,
    countHours: 2,
    note: 'Private note',
    publicNote: 'Public note',
  }
  serve({ tracker: ada, absences: [sick] })
  render(WeekView, { zone: 'UTC' })
  const chip = await screen.findByRole('button', { name: /Sick day, approved/ })
  await fireEvent.click(chip)
  const details = await screen.findByRole('dialog', { name: /Absence: Sick day/ })
  expect(details.textContent).toContain('Half day')
  expect(details.textContent).toContain('Private note')
  expect(details.textContent).toContain('Public note')
  showLanguage({ preference: 'de', locale: 'de-DE' })
  expect(await screen.findByRole('dialog', { name: /Abwesenheit: Krank/ })).toBeTruthy()
  await fireEvent.keyDown(window, { key: 'Escape' })
  showLanguage({ preference: 'en', locale: 'en-GB' })
})
