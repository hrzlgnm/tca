// Copyright 2026 hrzlgnm
// SPDX-License-Identifier: MIT

// Booking a Time entry from an Event (#44).

import { mdiCashMultiple } from '@mdi/js'
import { cleanup, fireEvent, render, screen, waitFor, within } from '@testing-library/svelte'
import { afterEach, beforeEach, expect, test, vi } from 'vitest'
import {
  timeEntrySnapshot,
  type Booked,
  type OccurrenceView,
  type TimeEntryView,
  type TimeTrackerStatus,
} from '../contract'
import {
  aCalendar,
  aDetail,
  anOccurrence,
  aTimeEntry,
  fakeCore,
  rangeReads,
  zoned,
  type FakeCore,
} from '../testing/fake-core'
import { forgetSpellModelAvailability } from '../spell/spellcheck'
import { columns, weekDays } from '../shared/layout'
import WeekView from './WeekView.svelte'

type Args = Record<string, unknown>

/** The track dialog's own button, not the week header's "Book an Absence". */
const BOOK = /^Book(?! an Absence)/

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
const review: TimeEntryView = aTimeEntry({
  id: 2,
  start: '2026-12-14T09:00:00Z',
  end: '2026-12-14T09:45:00Z',
  text: 'Review',
})
/** A Time entry whose times are off the quarter-hour grid (#207). */
const odd: TimeEntryView = aTimeEntry({
  id: 8,
  start: '2026-12-14T08:07:00Z',
  end: '2026-12-14T09:23:00Z',
  text: 'Odd',
})

interface Served {
  tracker?: TimeTrackerStatus | null
  entries?: TimeEntryView[]
  occurrences?: OccurrenceView[]
  /** What `book_tracking` answers. */
  booked?: Booked
  /** Holds range reads until resolved, for immediate-display tests. */
  rangeGate?: Promise<void>
  /** Holds `book_tracking` answers until resolved (#221). */
  bookGate?: Promise<void>
  /** Holds `book_tracking` answers in call order, instead of `bookGate`
   * (#241 review). */
  bookGates?: Promise<void>[]
  /** An entry Clockodo created before its answer arrived (#221): a range
   * read lists it while the booking is still in flight. */
  landedBeforeAnswer?: TimeEntryView
  /** The action `delete_time_entry` answers with, for Undo. */
  deleteUndo?: number
  /** Holds `delete_time_entry` answers until resolved (#221). */
  deleteGate?: Promise<void>
  /** Occurrences on a hidden Calendar: left out of the range, but found
   * by `get_occurrence` (ADR 0007). */
  hiddenOccurrences?: OccurrenceView[]
  /** What `delete_time_entry` rejects with (#221). */
  deleteError?: unknown
  /** Restricts `deleteError` to this entry id (#616 multi-entry runs). */
  deleteErrorFor?: number
  /** An entry Clockodo really booked despite an uncertain answer (#221):
   * the next range read shows it. */
  landedOnUncertain?: TimeEntryView
  /** What `get_tracking_suggestion` answers. */
  suggestion?: unknown
  /** Holds the suggestion answer until resolved (#243). */
  suggestionGate?: Promise<void>
  /** What `get_last_used_choice` answers (#126). */
  lastUsed?: unknown
  /** Fails `get_tracking_suggestion` and `get_last_used_choice`. */
  choiceError?: unknown
  /** Whether the Time tracking range read fails right now. */
  failTrackingRange?: () => boolean
  /** How many initial `get_clockodo_status` reads fail (#126 review). */
  statusFailures?: number
  /** What `get_clockodo_pickers` answers, instead of the booking lists: the
   * full lists an editor reads (#254). */
  fullPickers?: unknown
  /** What `get_clockodo_booking_pickers` answers (#254). */
  bookingPickers?: unknown
  /** Rejects the full picker read (#254). */
  fullPickersError?: unknown
  /** What `get_clockodo_pickers` answers, instead of the one-service lists. */
  pickers?: unknown
  /** Rejects the picker read (until unset, so a later open retries). */
  pickersError?: unknown
  /** Holds picker answers until resolved (#243). */
  pickersGate?: Promise<void>
  /** Holds picker answers in call order, instead of `pickersGate` (#254). */
  pickersGates?: Promise<void>[]
  preferences?: unknown[]
  preferencesError?: unknown
  /** Holds preference answers until resolved (#243). */
  preferencesGate?: Promise<void>
  /** What `book_tracking` rejects with, instead of answering. */
  bookError?: unknown
  updateError?: unknown
  /** Holds `update_time_entry` answers until resolved (#126 review). */
  updateGate?: Promise<unknown>
  /** Holds `refresh_time_entries` answers until resolved. */
  refreshGate?: Promise<void>
  /** Whether a local spell-check model is configured (#339). */
  spellModel?: boolean
  /** What `check_spelling` answers for a text (#339). */
  spellAnswer?: (text: string) => unknown
}

/** The fake serving the current test, closed after it. */
let core: FakeCore | undefined

function serve(served: Served) {
  const live = (served.entries ?? []).map((one) => ({ ...one }))
  const pickersFor = (full: boolean) => {
    const failure = full ? (served.fullPickersError ?? served.pickersError) : served.pickersError
    if (failure) throw failure
    const lists = full
      ? (served.fullPickers ?? served.pickers)
      : (served.bookingPickers ?? served.pickers)
    const answer = () =>
      lists ?? {
        customers: [{ id: 1, name: 'Acme', billableDefault: true, serviceAssignments: [] }],
        projects: [],
        subprojects: [],
        services: [{ id: 5, name: 'Meetings' }],
      }
    const read =
      core!
        .calls()
        .filter(
          ([called]) =>
            called === 'get_clockodo_pickers' || called === 'get_clockodo_booking_pickers',
        ).length - 1
    const gate = served.pickersGates?.[read] ?? served.pickersGate
    return gate ? gate.then(answer) : answer()
  }
  /** Deletes a save's covered entries as the core does: in order, up to the
   * first that `deleteError` refuses. */
  const settleCovered = ({ covered = [] }: { covered?: number[] }) => {
    if (!covered.length) return {}
    const deleted: number[] = []
    for (const id of covered) {
      if (
        served.deleteError &&
        (served.deleteErrorFor === undefined || id === served.deleteErrorFor)
      ) {
        const { message } = served.deleteError as { message: string }
        return { covered: { deleted, failure: { entryId: id, message } } }
      }
      const index = live.findIndex((one) => one.id === id)
      if (index >= 0) live.splice(index, 1)
      deleted.push(id)
    }
    return { covered: { deleted } }
  }
  core = fakeCore({
    list_calendars: calendars,
    ...rangeReads(() =>
      served.rangeGate
        ? served.rangeGate.then(() => ({
            occurrences: served.occurrences ?? [],
            timeEntries: live,
          }))
        : { occurrences: served.occurrences ?? [], timeEntries: live },
    ),
    spell_model_enabled: () => served.spellModel ?? false,
    check_spelling: (args: Args) => served.spellAnswer?.((args as { text: string }).text) ?? null,
    get_clockodo_status: () => {
      if (served.statusFailures) {
        served.statusFailures--
        throw { kind: 'internal', message: 'status boom' }
      }
      return served.tracker ?? null
    },
    ...(served.failTrackingRange && {
      get_time_tracking_range: () => {
        if (served.failTrackingRange!()) throw { kind: 'internal', message: 'range boom' }
        return { timeEntries: live, absences: [], nonbusinessDays: [], targets: [] }
      },
    }),
    refresh_time_entries: () => (served.refreshGate ? served.refreshGate.then(() => null) : null),
    get_occurrence: (args: Args) => {
      const { id } = args as { id: OccurrenceView['id'] }
      const occurrence = [...(served.occurrences ?? []), ...(served.hiddenOccurrences ?? [])].find(
        (one) => one.id.uid === id.uid,
      )
      return aDetail(occurrence!, { originalZone: null })
    },
    get_tracking_suggestion: (args: Args) => {
      // The dialog asks by the Event's Leading Category (ADR 0020).
      expect(args).toEqual({ category: 'Work' })
      if (served.choiceError) throw served.choiceError
      return served.suggestionGate
        ? served.suggestionGate.then(() => served.suggestion ?? null)
        : (served.suggestion ?? null)
    },
    get_last_used_choice: () => {
      if (served.choiceError) throw served.choiceError
      return served.lastUsed ?? null
    },
    update_time_entry: (args: Args) => {
      if (served.updateError) throw served.updateError
      const edit = (
        args as {
          edit: { entryId: number; start: string; end: string; text: string; covered?: number[] }
        }
      ).edit
      const apply = () => {
        const target = live.find((one) => one.id === edit.entryId)
        if (target) Object.assign(target, { start: edit.start, end: edit.end, text: edit.text })
        return { ...booked, ...settleCovered(edit) }
      }
      return served.updateGate ? served.updateGate.then(apply) : apply()
    },
    delete_time_entry: (args: Args) => {
      const { entryId } = args as { entryId: number }
      const remove = () => {
        const index = live.findIndex((one) => one.id === entryId)
        if (index >= 0) live.splice(index, 1)
        return served.deleteUndo ?? null
      }
      if (
        served.deleteError &&
        (served.deleteErrorFor === undefined || entryId === served.deleteErrorFor)
      ) {
        const fail = () => {
          throw served.deleteError
        }
        return served.deleteGate ? served.deleteGate.then(fail) : fail()
      }
      return served.deleteGate ? served.deleteGate.then(remove) : remove()
    },
    get_clockodo_pickers: () => pickersFor(true),
    get_clockodo_booking_pickers: () => pickersFor(false),
    get_customer_booking_preferences: () => {
      if (served.preferencesError) throw served.preferencesError
      const answer = () => served.preferences ?? []
      return served.preferencesGate ? served.preferencesGate.then(answer) : answer()
    },
    book_tracking: (args: Args) => {
      if (served.landedBeforeAnswer) live.push(served.landedBeforeAnswer)
      const answer = () => {
        if (served.bookError) {
          if (served.landedOnUncertain) live.push(served.landedOnUncertain)
          throw served.bookError
        }
        const entry = served.booked?.entry
        if (entry && !live.some((one) => one.id === entry.id)) live.push(entry)
        return { ...served.booked, ...settleCovered((args as { booking: object }).booking) }
      }
      const gate = served.bookGates?.[core!.calls('book_tracking').length - 1] ?? served.bookGate
      return gate ? gate.then(answer) : answer()
    },
  })
  return core.calls()
}

/** Picks a time from a field's hour and minute menus. */
async function setTime(label: string, value: string) {
  const trigger = screen.getByRole('button', { name: new RegExp(`^${label}`) })
  await fireEvent.click(trigger)
  let menu = await screen.findByRole('dialog', { name: `${label} time` })
  await fireEvent.click(
    within(within(menu).getByRole('group', { name: 'Hours' })).getByRole('button', {
      name: value.slice(0, 2),
    }),
  )
  await fireEvent.click(trigger)
  menu = await screen.findByRole('dialog', { name: `${label} time` })
  await fireEvent.click(
    within(within(menu).getByRole('group', { name: 'Minutes' })).getByRole('button', {
      name: value.slice(3, 5),
    }),
  )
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
  // The availability answer is shared per app run: each test is a new one.
  forgetSpellModelAvailability()
  vi.useRealTimers()
})

const booked = {
  entry: {
    ...mockups,
    id: 900,
    start: '2026-12-14T10:00:00Z',
    end: '2026-12-14T11:00:00Z',
    project: null,
    service: 'Meetings',
    text: 'Planning',
    billable: false,
    clipped: false,
    customerId: 1,
    projectId: 10,
    subprojectId: null,
    serviceId: 5,
  },
}

test('an Event end picked at its start books a quarter hour, not a whole day (#207)', async () => {
  const planning = timed('Planning', '2026-12-14T10:00:00Z', '2026-12-14T11:00:00Z')
  const calls = serve({ tracker: ada, occurrences: [planning], booked })
  render(WeekView, { zone: 'UTC' })

  await screen.findByRole('article', { name: /Planning/ })
  await fireEvent.keyDown(window, { key: 'Tab' })
  await fireEvent.keyDown(window, { key: 'c' })
  await fireEvent.click(await screen.findByRole('button', { name: 'Acme' }))
  await fireEvent.click(await screen.findByRole('button', { name: 'No project' }))
  await screen.findByRole('button', { name: BOOK })

  // An End at the Start would roll into a whole-day booking; it moves a
  // quarter hour past the Start instead.
  const end = screen.getByRole('button', { name: /^End/ })
  await fireEvent.click(end)
  const menu = await screen.findByRole('dialog', { name: 'End time' })
  await fireEvent.click(
    within(within(menu).getByRole('group', { name: 'Hours' })).getByRole('button', { name: '10' }),
  )
  expect(end.textContent).toContain('10:15')
  await fireEvent.click(screen.getByRole('button', { name: BOOK }))

  await waitFor(() => expect(calls.map(([cmd]) => cmd)).toContain('book_tracking'))
  const [, args] = calls.find(([cmd]) => cmd === 'book_tracking')!
  expect(args.booking).toMatchObject({
    start: '2026-12-14T10:00:00Z',
    end: '2026-12-14T10:15:00Z',
  })
})

test('c on a selected Event books it through the stepper and reports what Clockodo stored', async () => {
  const planning = timed('Planning', '2026-12-14T10:00:00Z', '2026-12-14T11:00:00Z')
  const calls = serve({ tracker: ada, occurrences: [planning], booked })
  render(WeekView, { zone: 'UTC' })

  await screen.findByRole('article', { name: /Planning/ })
  await fireEvent.keyDown(window, { key: 'Tab' })
  // The palette names the key, and the key runs the row.
  await fireEvent.keyDown(window, { key: 'k', ctrlKey: true })
  expect(
    screen.getByRole('option', { name: /Track “Planning”/ }).querySelector('kbd')?.textContent,
  ).toBe('c')
  await fireEvent.keyDown(window, { key: 'Escape' })
  await fireEvent.keyDown(window, { key: 'c' })
  // Customer, project (none), then confirm: with one service in the lists
  // the service step collapses (#127) and Meetings is preselected, shown.
  await fireEvent.click(await screen.findByRole('button', { name: 'Acme' }))
  await fireEvent.click(await screen.findByRole('button', { name: 'No project' }))
  const book = await screen.findByRole('button', { name: BOOK })
  const description = screen.getByRole('textbox', { name: 'Description' })
  // No Event text leaks into the entry (ADR 0024).
  expect(description).toHaveProperty('value', '')
  expect(document.activeElement).toBe(description)
  await fireEvent.input(description, { target: { value: 'Discussed roadmap' } })
  expect(screen.getByText('Meetings')).toBeTruthy()
  // Backspace back to the service step shows it selected, without bouncing
  // forward again; picking it re-advances to confirm.
  await fireEvent.keyDown(book.closest('.track') as HTMLElement, { key: 'Backspace' })
  expect(screen.queryByRole('button', { name: BOOK })).toBeNull()
  await fireEvent.click(
    within(within(screen.getByRole('dialog')).getByRole('list')).getByRole('button', {
      name: 'Meetings',
    }),
  )
  await fireEvent.click(await screen.findByRole('button', { name: BOOK }))

  await waitFor(() => expect(calls.map(([cmd]) => cmd)).toContain('book_tracking'))
  const [, args] = calls.find(([cmd]) => cmd === 'book_tracking')!
  expect(args.booking).toMatchObject({
    category: 'Work',
    choice: { customerId: 1, projectId: null, serviceId: 5 },
    start: '2026-12-14T10:00:00Z',
    end: '2026-12-14T11:00:00Z',
    text: 'Discussed roadmap',
  })
  // What Clockodo stored, billable as read back.
  const toast = await screen.findByText(/Booked 1h/)
  expect(toast.textContent).toContain('not billable')
  expect(screen.queryByRole('button', { name: /Undo|Redo/ })).toBeNull()
  await fireEvent.keyDown(window, { key: 'z', ctrlKey: true })
  expect(calls.map(([cmd]) => cmd)).not.toContain('undo_tracking')
})

const lastUsed = {
  customerId: 1,
  projectId: null,
  subprojectId: null,
  serviceId: 5,
  billable: true,
}

const manualBooked = booked

test('selecting a Customer applies its saved Project and Service defaults before confirmation', async () => {
  const planning = timed('Planning', '2026-12-14T10:00:00Z', '2026-12-14T11:00:00Z')
  const calls = serve({
    tracker: ada,
    occurrences: [planning],
    booked,
    pickers: {
      customers: [{ id: 1, name: 'Acme', billableDefault: true, serviceAssignments: [] }],
      projects: [
        {
          id: 10,
          customerId: 1,
          name: 'tca',
          billableDefault: true,
          serviceAssignments: [],
        },
      ],
      subprojects: [],
      services: [
        { id: 5, name: 'Meetings' },
        { id: 6, name: 'Development' },
      ],
    },
    preferences: [
      {
        customerId: 1,
        customer: 'Acme',
        projectDefaultSet: true,
        projectId: 10,
        project: 'tca',
        serviceId: 6,
        service: 'Development',
        hiddenFromPicker: false,
      },
    ],
  })
  render(WeekView, { zone: 'UTC' })

  await screen.findByRole('article', { name: /Planning/ })
  await fireEvent.keyDown(window, { key: 'Tab' })
  await fireEvent.keyDown(window, { key: 'c' })
  await fireEvent.click(await screen.findByRole('button', { name: 'Acme' }))

  expect(await screen.findByRole('button', { name: BOOK })).toBeTruthy()
  expect(screen.getByText('Acme')).toBeTruthy()
  expect(screen.getByText('tca')).toBeTruthy()
  expect(screen.getByText('Development')).toBeTruthy()
  await fireEvent.keyDown(screen.getByRole('button', { name: BOOK }).closest('.track')!, {
    key: 'Backspace',
  })
  expect(screen.queryByRole('button', { name: BOOK })).toBeNull()
  await fireEvent.click(screen.getByRole('button', { name: 'Meetings' }))
  expect(await screen.findByRole('button', { name: BOOK })).toBeTruthy()
  await fireEvent.click(screen.getByRole('button', { name: BOOK }))

  await waitFor(() => expect(calls.map(([cmd]) => cmd)).toContain('book_tracking'))
  const [, args] = calls.find(([cmd]) => cmd === 'book_tracking')!
  expect(args.booking).toMatchObject({
    choice: { customerId: 1, projectId: 10, serviceId: 5 },
  })
})

test('a Customer hidden from the picker in an Event mapping is explained and not preselected', async () => {
  const planning = timed('Planning', '2026-12-14T10:00:00Z', '2026-12-14T11:00:00Z')
  serve({
    tracker: ada,
    occurrences: [planning],
    suggestion: {
      choice: lastUsed,
      customer: 'Acme',
      project: null,
      subproject: null,
      service: 'Meetings',
    },
    preferences: [
      {
        customerId: 1,
        customer: 'Acme',
        projectDefaultSet: false,
        projectId: null,
        project: null,
        serviceId: null,
        service: null,
        hiddenFromPicker: true,
      },
    ],
    pickers: {
      customers: [{ id: 2, name: 'Globex', billableDefault: true, serviceAssignments: [] }],
      projects: [],
      subprojects: [],
      services: [{ id: 5, name: 'Meetings' }],
    },
  })
  render(WeekView, { zone: 'UTC' })

  await screen.findByRole('article', { name: /Planning/ })
  await fireEvent.keyDown(window, { key: 'Tab' })
  await fireEvent.keyDown(window, { key: 'c' })

  expect(
    await screen.findByText(/remembered Customer Acme is hidden from the booking picker/),
  ).toBeTruthy()
  expect(screen.getByRole('button', { name: 'Globex' })).toBeTruthy()
  expect(screen.queryByRole('button', { name: 'Acme' })).toBeNull()
  expect(screen.queryByRole('button', { name: BOOK })).toBeNull()
})

const hiddenAcme = {
  customerId: 1,
  customer: 'Acme',
  projectDefaultSet: false,
  projectId: null,
  project: null,
  serviceId: null,
  service: null,
  hiddenFromPicker: true,
}

const globex = { id: 2, name: 'Globex', billableDefault: true, serviceAssignments: [] }
const acme = { id: 1, name: 'Acme', billableDefault: true, serviceAssignments: [] }
const meetings = [{ id: 5, name: 'Meetings' }]
/** What a new booking reads: the core drops hidden Customers (#254). */
const bookingLists = {
  customers: [globex],
  projects: [],
  subprojects: [],
  services: meetings,
}
/** What an editor reads: every Customer, hidden ones included. */
const fullLists = { ...bookingLists, customers: [acme, globex] }

test('a hidden Customer can be revealed from the booking dialog (#254)', async () => {
  serve({
    tracker: ada,
    preferences: [hiddenAcme],
    bookingPickers: bookingLists,
  })
  render(WeekView, { zone: 'UTC' })

  await waitFor(() => expect(screen.getByRole('button', { name: 'Time tracking' })).toBeTruthy())
  await fireEvent.keyDown(window, { key: 'b' })
  const toggle = await screen.findByRole('checkbox', { name: /show hidden/i })
  expect((toggle as HTMLInputElement).checked).toBe(false)
})

test('revealing hidden Customers reads the full picker lists and marks them (#254)', async () => {
  const calls = serve({
    tracker: ada,
    preferences: [hiddenAcme],
    bookingPickers: bookingLists,
    fullPickers: fullLists,
  })
  render(WeekView, { zone: 'UTC' })

  await waitFor(() => expect(screen.getByRole('button', { name: 'Time tracking' })).toBeTruthy())
  await fireEvent.keyDown(window, { key: 'b' })
  await fireEvent.click(await screen.findByRole('checkbox', { name: /show hidden/i }))

  expect(await screen.findByRole('button', { name: /Acme.*hidden/ })).toBeTruthy()
  expect(screen.getByRole('button', { name: 'Globex' })).toBeTruthy()
  expect(calls.map(([cmd]) => cmd)).toContain('get_clockodo_pickers')
})

test('a revealed hidden Customer books like any other (#254)', async () => {
  const calls = serve({
    tracker: ada,
    preferences: [hiddenAcme],
    bookingPickers: bookingLists,
    fullPickers: fullLists,
    booked: manualBooked,
  })
  render(WeekView, { zone: 'UTC' })

  await waitFor(() => expect(screen.getByRole('button', { name: 'Time tracking' })).toBeTruthy())
  await fireEvent.keyDown(window, { key: 'b' })
  await fireEvent.click(await screen.findByRole('checkbox', { name: /show hidden/i }))
  await fireEvent.click(await screen.findByRole('button', { name: /Acme.*hidden/ }))
  await fireEvent.click(await screen.findByRole('button', { name: 'No project' }))
  await fireEvent.click(await screen.findByRole('button', { name: BOOK }))

  await waitFor(() => expect(calls.map(([cmd]) => cmd)).toContain('book_tracking'))
  const [, args] = calls.find(([cmd]) => cmd === 'book_tracking')!
  expect(args.booking).toMatchObject({ choice: { customerId: 1, serviceId: 5 } })
})

test('unchecking after picking a hidden Customer clears it and returns to the Customer step (#254)', async () => {
  serve({
    tracker: ada,
    preferences: [hiddenAcme],
    bookingPickers: bookingLists,
    fullPickers: fullLists,
  })
  render(WeekView, { zone: 'UTC' })

  await waitFor(() => expect(screen.getByRole('button', { name: 'Time tracking' })).toBeTruthy())
  await fireEvent.keyDown(window, { key: 'b' })
  await fireEvent.click(await screen.findByRole('checkbox', { name: /show hidden/i }))
  await fireEvent.click(await screen.findByRole('button', { name: /Acme.*hidden/ }))
  // The Customer chip jumps back to its step, where the reveal option lives.
  await fireEvent.click(screen.getByRole('button', { name: 'Acme' }))
  await fireEvent.click(screen.getByRole('checkbox', { name: /show hidden/i }))

  expect(screen.getByRole('textbox', { name: 'Search customer' })).toBeTruthy()
  expect(screen.queryByRole('button', { name: /Acme/ })).toBeNull()
  expect(screen.queryByRole('button', { name: BOOK })).toBeNull()
})

test('the reveal option is absent when nothing is hidden (#254)', async () => {
  serve({ tracker: ada, bookingPickers: bookingLists })
  render(WeekView, { zone: 'UTC' })

  await waitFor(() => expect(screen.getByRole('button', { name: 'Time tracking' })).toBeTruthy())
  await fireEvent.keyDown(window, { key: 'b' })
  await screen.findByRole('textbox', { name: 'Search customer' })
  expect(screen.queryByRole('checkbox', { name: /show hidden/i })).toBeNull()
})

test('the reveal option is absent when editing an entry (#254)', async () => {
  serve({
    tracker: ada,
    entries: [mockups],
    pickers: entryPickers,
    preferences: [hiddenAcme],
  })
  render(WeekView, { zone: 'UTC' })

  await fireEvent.click(await screen.findByRole('button', { name: /Acme · Website/ }))
  await fireEvent.click(await screen.findByRole('button', { name: /^Change/ }))

  await screen.findByRole('textbox', { name: 'Search customer' })
  expect(screen.queryByRole('checkbox', { name: /show hidden/i })).toBeNull()
  // The entry's own Customer stays offered even though it is hidden.
  expect(within(screen.getByRole('dialog')).getByRole('button', { name: /Acme/ })).toBeTruthy()
})

test('a failed reveal keeps the shown list and the toggle state, and says why (#254)', async () => {
  serve({
    tracker: ada,
    preferences: [hiddenAcme],
    bookingPickers: bookingLists,
    fullPickersError: { kind: 'internal', message: 'pickers boom' },
  })
  render(WeekView, { zone: 'UTC' })

  await waitFor(() => expect(screen.getByRole('button', { name: 'Time tracking' })).toBeTruthy())
  await fireEvent.keyDown(window, { key: 'b' })
  const toggle = await screen.findByRole('checkbox', { name: /show hidden/i })
  await fireEvent.click(toggle)

  expect((await screen.findByRole('alert')).textContent).toContain('pickers boom')
  // Nothing half-applied: the booking list stays, the box stays unchecked.
  expect((toggle as HTMLInputElement).checked).toBe(false)
  expect(screen.getByRole('button', { name: 'Globex' })).toBeTruthy()
  expect(screen.queryByRole('button', { name: /Acme/ })).toBeNull()
})

test('the reveal option waits for its list read (#254)', async () => {
  const served: Served = {
    tracker: ada,
    preferences: [hiddenAcme],
    bookingPickers: bookingLists,
    fullPickers: fullLists,
  }
  serve(served)
  render(WeekView, { zone: 'UTC' })

  await waitFor(() => expect(screen.getByRole('button', { name: 'Time tracking' })).toBeTruthy())
  await fireEvent.keyDown(window, { key: 'b' })
  const toggle = await screen.findByRole('checkbox', { name: /show hidden/i })
  let release!: () => void
  served.pickersGate = new Promise<void>((resolve) => (release = resolve))
  try {
    ;(toggle as HTMLElement).focus()
    await fireEvent.click(toggle)
    await waitFor(() => expect((toggle as HTMLInputElement).disabled).toBe(true))
    // Still checked while loading: the box shows what the user asked for.
    expect((toggle as HTMLInputElement).checked).toBe(true)
  } finally {
    release()
  }
  await waitFor(() => expect((toggle as HTMLInputElement).disabled).toBe(false))
  // The disabled box lost focus; it comes back once the read settles.
  await waitFor(() => expect(document.activeElement).toBe(toggle))
  expect(await screen.findByRole('button', { name: /Acme.*hidden/ })).toBeTruthy()
})

test('revealing hidden Customers suppresses the hidden remembered Customer warning (#254)', async () => {
  const planning = timed('Planning', '2026-12-14T10:00:00Z', '2026-12-14T11:00:00Z')
  serve({
    tracker: ada,
    occurrences: [planning],
    suggestion: {
      choice: lastUsed,
      customer: 'Acme',
      project: null,
      subproject: null,
      service: 'Meetings',
    },
    preferences: [hiddenAcme],
    bookingPickers: bookingLists,
    fullPickers: fullLists,
  })
  render(WeekView, { zone: 'UTC' })

  await screen.findByRole('article', { name: /Planning/ })
  await fireEvent.keyDown(window, { key: 'Tab' })
  await fireEvent.keyDown(window, { key: 'c' })
  expect(
    await screen.findByText(/remembered Customer Acme is hidden from the booking picker/),
  ).toBeTruthy()
  await fireEvent.click(screen.getByRole('checkbox', { name: /show hidden/i }))

  await waitFor(() =>
    expect(
      screen.queryByText(/remembered Customer Acme is hidden from the booking picker/),
    ).toBeNull(),
  )
})

test('an older stale-mapping refresh does not restore an unchecked hidden Customer (#254)', async () => {
  const served: Served = {
    tracker: ada,
    preferences: [hiddenAcme],
    bookingPickers: bookingLists,
    fullPickers: fullLists,
    bookError: { kind: 'staleMapping', message: 'mapping gone' },
  }
  const calls = serve(served)
  render(WeekView, { zone: 'UTC' })

  const pickerReads = () =>
    calls.filter(
      ([cmd]) => cmd === 'get_clockodo_pickers' || cmd === 'get_clockodo_booking_pickers',
    ).length

  await waitFor(() => expect(screen.getByRole('button', { name: 'Time tracking' })).toBeTruthy())
  await fireEvent.keyDown(window, { key: 'b' })
  await fireEvent.click(await screen.findByRole('checkbox', { name: /show hidden/i }))
  await fireEvent.click(await screen.findByRole('button', { name: /Acme.*hidden/ }))
  await fireEvent.click(await screen.findByRole('button', { name: 'No project' }))

  // The failed booking's recovery reads the full lists, and a later uncheck
  // reads the booking ones: hold both, and let the uncheck answer first.
  let releaseRecovery!: () => void
  let releaseUncheck!: () => void
  served.pickersGates = [
    Promise.resolve(),
    Promise.resolve(),
    new Promise<void>((resolve) => (releaseRecovery = resolve)),
    new Promise<void>((resolve) => (releaseUncheck = resolve)),
  ]
  await fireEvent.click(await screen.findByRole('button', { name: BOOK }))
  await waitFor(() => expect(pickerReads()).toBe(3))

  // Jump back to the Customer step and reveal off while recovery waits.
  await fireEvent.click(screen.getByRole('button', { name: 'Acme' }))
  await fireEvent.click(screen.getByRole('checkbox', { name: /show hidden/i }))
  await waitFor(() => expect(pickerReads()).toBe(4))
  releaseUncheck()
  await waitFor(() =>
    expect(
      (screen.getByRole('checkbox', { name: /show hidden/i }) as HTMLInputElement).disabled,
    ).toBe(false),
  )

  // The older full-list answer must not reseed the Customer just cleared.
  releaseRecovery()
  await new Promise((resolve) => setTimeout(resolve))
  expect(screen.queryByRole('button', { name: BOOK })).toBeNull()
  expect(screen.getByRole('textbox', { name: 'Search customer' })).toBeTruthy()
  // Nothing was quietly re-selected either: no hidden-Customer notice.
  expect(screen.queryByText(/remembered Customer Acme is hidden/)).toBeNull()
})

test('an unavailable Service default is explained even when a singleton can be selected', async () => {
  const planning = timed('Planning', '2026-12-14T10:00:00Z', '2026-12-14T11:00:00Z')
  serve({
    tracker: ada,
    occurrences: [planning],
    preferences: [
      {
        customerId: 1,
        customer: 'Acme',
        projectDefaultSet: false,
        projectId: null,
        project: null,
        serviceId: 99,
        service: 'Archived',
        hiddenFromPicker: false,
      },
    ],
  })
  render(WeekView, { zone: 'UTC' })

  await screen.findByRole('article', { name: /Planning/ })
  await fireEvent.keyDown(window, { key: 'Tab' })
  await fireEvent.keyDown(window, { key: 'c' })
  await fireEvent.click(await screen.findByRole('button', { name: 'Acme' }))
  await fireEvent.click(await screen.findByRole('button', { name: 'No project' }))

  expect(await screen.findByRole('button', { name: BOOK })).toBeTruthy()
  expect(screen.getByText(/Saved Service Archived is unavailable/)).toBeTruthy()
  expect(screen.getByText('Meetings')).toBeTruthy()
})

test('a seeded Customer does not apply its Service default after choosing a replacement Project', async () => {
  const calls = serve({
    tracker: ada,
    occurrences: [timed('Planning', '2026-12-14T10:00:00Z', '2026-12-14T11:00:00Z')],
    suggestion: {
      choice: {
        customerId: 1,
        projectId: 99,
        subprojectId: null,
        serviceId: 5,
        billable: true,
      },
      customer: 'Acme',
      project: 'Archived project',
      subproject: null,
      service: 'Meetings',
    },
    preferences: [
      {
        customerId: 1,
        customer: 'Acme',
        projectDefaultSet: false,
        projectId: null,
        project: null,
        serviceId: 6,
        service: 'Development',
        hiddenFromPicker: false,
      },
    ],
    pickers: {
      customers: [{ id: 1, name: 'Acme', billableDefault: true, serviceAssignments: [] }],
      projects: [
        {
          id: 10,
          customerId: 1,
          name: 'tca',
          billableDefault: true,
          serviceAssignments: [],
        },
      ],
      subprojects: [],
      services: [
        { id: 5, name: 'Meetings' },
        { id: 6, name: 'Development' },
      ],
    },
  })
  render(WeekView, { zone: 'UTC' })

  await screen.findByRole('article', { name: /Planning/ })
  await fireEvent.keyDown(window, { key: 'Tab' })
  await fireEvent.keyDown(window, { key: 'c' })
  expect(await screen.findByRole('button', { name: 'tca' })).toBeTruthy()
  await fireEvent.click(screen.getByRole('button', { name: 'tca' }))

  expect(await screen.findByRole('button', { name: 'Meetings' })).toBeTruthy()
  expect(screen.getByRole('button', { name: 'Development' })).toBeTruthy()
  expect(screen.queryByRole('button', { name: BOOK })).toBeNull()
  await fireEvent.click(screen.getByRole('button', { name: 'Meetings' }))
  await fireEvent.click(await screen.findByRole('button', { name: BOOK }))

  await waitFor(() => expect(calls.map(([cmd]) => cmd)).toContain('book_tracking'))
  const args = calls.find(([cmd]) => cmd === 'book_tracking')?.[1] as {
    booking: { choice: { projectId: number; serviceId: number } }
  }
  expect(args.booking.choice).toMatchObject({ projectId: 10, serviceId: 5 })
})

/** Lists containing the lane entries' booked ids, so an editor pre-fills. */
const entryPickers = {
  customers: [{ id: 1, name: 'Acme', billableDefault: true, serviceAssignments: [] }],
  projects: [
    {
      id: 10,
      customerId: 1,
      name: 'tca',
      billableDefault: true,
      countSubprojects: 0,
      serviceAssignments: [],
    },
  ],
  subprojects: [],
  services: [{ id: 5, name: 'Meetings' }],
}

test('b books a Time entry without an Event, pre-filled from the last-used choice (#126)', async () => {
  const calls = serve({ tracker: ada, booked: manualBooked, lastUsed })
  render(WeekView, { zone: 'UTC' })

  // No Event is needed — or selected. The shortcut books today (Wednesday
  // December 16th, 10:30) for one hour, seeded by the last-used choice.
  await waitFor(() => expect(screen.getByRole('button', { name: 'Time tracking' })).toBeTruthy())
  await fireEvent.keyDown(window, { key: 'k', ctrlKey: true })
  expect(
    screen.getByRole('option', { name: /New Time entry/ }).querySelector('kbd')?.textContent,
  ).toBe('b')
  await fireEvent.keyDown(window, { key: 'Escape' })
  await fireEvent.keyDown(window, { key: 'b' })
  const description = await screen.findByRole('textbox', { name: 'Description' })
  expect(document.activeElement).toBe(description)
  await fireEvent.input(description, { target: { value: 'Prepared release notes' } })
  await fireEvent.keyDown(document.querySelector('.track')!, { key: 'Enter' })

  await waitFor(() => expect(calls.map(([cmd]) => cmd)).toContain('book_tracking'))
  const [, args] = calls.find(([cmd]) => cmd === 'book_tracking')!
  expect(args.booking).toMatchObject({
    category: null,
    choice: lastUsed,
    start: '2026-12-16T10:30:00Z',
    end: '2026-12-16T11:30:00Z',
    text: 'Prepared release notes',
  })
  // No Event gained a tracked marker: there is no Event card at all, and
  // the toast still reports what Clockodo stored.
  expect(await screen.findByText(/Booked 1h/)).toBeTruthy()
})

test('the Description field is a three-row textarea (#510)', async () => {
  serve({ tracker: ada, lastUsed })
  render(WeekView, { zone: 'UTC' })
  await waitFor(() => expect(screen.getByRole('button', { name: 'Time tracking' })).toBeTruthy())

  await fireEvent.keyDown(window, { key: 'b' })
  const description = await screen.findByRole('textbox', { name: 'Description' })
  expect(description.tagName).toBe('TEXTAREA')
  expect(description).toHaveProperty('rows', 3)
  expect(description).toHaveProperty('placeholder', 'What did you work on?')
})

test('Enter in the Description starts a new line and books nothing (#510)', async () => {
  const calls = serve({ tracker: ada, booked: manualBooked, lastUsed })
  render(WeekView, { zone: 'UTC' })
  await waitFor(() => expect(screen.getByRole('button', { name: 'Time tracking' })).toBeTruthy())

  await fireEvent.keyDown(window, { key: 'b' })
  const description = await screen.findByRole('textbox', { name: 'Description' })
  await fireEvent.input(description, { target: { value: 'First line' } })
  // The default is not prevented: the textarea's own newline runs.
  expect(await fireEvent.keyDown(description, { key: 'Enter' })).toBe(true)
  expect(calls.map(([cmd]) => cmd)).not.toContain('book_tracking')
})

test('Book sends a multiline Description with its lines kept and its edges trimmed (#510)', async () => {
  const calls = serve({ tracker: ada, booked: manualBooked, lastUsed })
  render(WeekView, { zone: 'UTC' })
  await waitFor(() => expect(screen.getByRole('button', { name: 'Time tracking' })).toBeTruthy())

  await fireEvent.keyDown(window, { key: 'b' })
  const description = await screen.findByRole('textbox', { name: 'Description' })
  await fireEvent.input(description, {
    target: { value: '\n  First line\nSecond line  \n' },
  })
  await fireEvent.click(await screen.findByRole('button', { name: BOOK }))

  await waitFor(() => expect(calls.map(([cmd]) => cmd)).toContain('book_tracking'))
  const [, args] = calls.find(([cmd]) => cmd === 'book_tracking')!
  expect(args.booking).toMatchObject({ text: 'First line\nSecond line' })
})

test('a Description of only whitespace books as no text (#510)', async () => {
  const calls = serve({ tracker: ada, booked: manualBooked, lastUsed })
  render(WeekView, { zone: 'UTC' })
  await waitFor(() => expect(screen.getByRole('button', { name: 'Time tracking' })).toBeTruthy())

  await fireEvent.keyDown(window, { key: 'b' })
  const description = await screen.findByRole('textbox', { name: 'Description' })
  await fireEvent.input(description, { target: { value: ' \n\t ' } })
  await fireEvent.click(await screen.findByRole('button', { name: BOOK }))

  await waitFor(() => expect(calls.map(([cmd]) => cmd)).toContain('book_tracking'))
  const [, args] = calls.find(([cmd]) => cmd === 'book_tracking')!
  expect(args.booking).toMatchObject({ text: '' })
})

test('an existing multiline entry round-trips unchanged when saved untouched (#510)', async () => {
  const multiline = aTimeEntry({ id: 3, text: 'Line one\nLine two' })
  const calls = serve({ tracker: ada, entries: [multiline], pickers: entryPickers })
  render(WeekView, { zone: 'UTC' })

  await fireEvent.click(await screen.findByRole('button', { name: /Acme · Website/ }))
  await fireEvent.click(await screen.findByRole('button', { name: /^Change/ }))
  await fireEvent.click(await screen.findByRole('button', { name: 'Acme' }))
  await fireEvent.click(await screen.findByRole('button', { name: 'No project' }))
  const description = await screen.findByRole('textbox', { name: 'Description' })
  expect(description).toHaveProperty('value', 'Line one\nLine two')
  await fireEvent.click(await screen.findByRole('button', { name: /^Save/ }))

  await waitFor(() => expect(calls.map(([cmd]) => cmd)).toContain('update_time_entry'))
  const [, edit] = calls.find(([cmd]) => cmd === 'update_time_entry')!
  expect(edit.edit).toMatchObject({ text: 'Line one\nLine two' })
})

test('Backspace in the Description never steps the dialog back (#510)', async () => {
  serve({ tracker: ada, entries: [mockups], pickers: entryPickers })
  render(WeekView, { zone: 'UTC' })

  await fireEvent.click(await screen.findByRole('button', { name: /Acme · Website/ }))
  await fireEvent.click(await screen.findByRole('button', { name: /^Change/ }))
  await fireEvent.click(await screen.findByRole('button', { name: 'Acme' }))
  await fireEvent.click(await screen.findByRole('button', { name: 'No project' }))
  const description = await screen.findByRole('textbox', { name: 'Description' })
  // The default is not prevented: the textarea's own deletion runs.
  expect(await fireEvent.keyDown(description, { key: 'Backspace' })).toBe(true)
  // Still in the editor: the textarea kept the key.
  expect(screen.getByRole('textbox', { name: 'Description' })).toBe(description)
  expect(screen.getByRole('button', { name: /^Save/ })).toBeTruthy()
})

test('c opens the Customer step with its search focused, and Escape still closes (#507)', async () => {
  serve({ tracker: ada, entries: [mockups], pickers: entryPickers })
  render(WeekView, { zone: 'UTC' })

  await fireEvent.click(await screen.findByRole('button', { name: /Acme · Website/ }))
  await screen.findByRole('button', { name: /^Change/ })
  const track = document.querySelector('.track')!
  await fireEvent.keyDown(track, { key: 'c' })
  const search = await screen.findByRole('textbox', { name: 'Search customer' })
  expect(document.activeElement).toBe(search)

  await fireEvent.keyDown(search, { key: 'Escape' })
  await waitFor(() => expect(screen.queryByRole('dialog')).toBeNull())
})

test('opening an entry focuses its Description and typing edits it at once (#519)', async () => {
  const calls = serve({ tracker: ada, entries: [mockups], pickers: entryPickers })
  render(WeekView, { zone: 'UTC' })

  await fireEvent.click(await screen.findByRole('button', { name: /Acme · Website/ }))
  await screen.findByRole('button', { name: /^Change/ })
  const description = await screen.findByRole('textbox', { name: 'Description' })
  expect(document.activeElement).toBe(description)
  expect(description).toHaveProperty('value', 'Mockups')

  await fireEvent.input(description, { target: { value: 'Mockups revised' } })
  // Enter in the focused Description is a newline, never a save (#510).
  expect(await fireEvent.keyDown(description, { key: 'Enter' })).toBe(true)
  expect(calls.map(([cmd]) => cmd)).not.toContain('update_time_entry')

  await fireEvent.click(await screen.findByRole('button', { name: /^Save/ }))
  await waitFor(() => expect(calls.map(([cmd]) => cmd)).toContain('update_time_entry'))
  const [, args] = calls.find(([cmd]) => cmd === 'update_time_entry')!
  expect(args.edit).toMatchObject({ text: 'Mockups revised' })
})

test('e no longer jumps anywhere in the entry editor (#519)', async () => {
  serve({ tracker: ada, entries: [mockups], pickers: entryPickers })
  render(WeekView, { zone: 'UTC' })

  await fireEvent.click(await screen.findByRole('button', { name: /Acme · Website/ }))
  await screen.findByRole('button', { name: /^Change/ })
  const description = await screen.findByRole('textbox', { name: 'Description' })
  await fireEvent.keyDown(document.querySelector('.track')!, { key: 'e' })
  // Same opening view: no stepper, and the same Description field.
  expect(screen.getByRole('textbox', { name: 'Description' })).toBe(description)
  expect(screen.queryByRole('textbox', { name: 'Search customer' })).toBeNull()
})

test('c is an ordinary letter inside the Description and the search field (#519)', async () => {
  serve({ tracker: ada, entries: [mockups], pickers: entryPickers })
  render(WeekView, { zone: 'UTC' })

  await fireEvent.click(await screen.findByRole('button', { name: /Acme · Website/ }))
  await screen.findByRole('button', { name: /^Change/ })
  const track = document.querySelector('.track')!
  const description = await screen.findByRole('textbox', { name: 'Description' })
  await fireEvent.keyDown(description, { key: 'c' })
  // Still in the editor: no Customer search appeared.
  expect(screen.queryByRole('textbox', { name: 'Search customer' })).toBeNull()
  expect(screen.getByRole('textbox', { name: 'Description' })).toBe(description)

  await fireEvent.keyDown(track, { key: 'c' })
  const search = await screen.findByRole('textbox', { name: 'Search customer' })
  await fireEvent.keyDown(search, { key: 'c' })
  // Still on the Customer step: the letter stayed in the search.
  expect(screen.queryByRole('textbox', { name: 'Description' })).toBeNull()
  expect(screen.getByRole('textbox', { name: 'Search customer' })).toBe(search)
})

test('c with a modifier held does nothing (#519)', async () => {
  serve({ tracker: ada, entries: [mockups], pickers: entryPickers })
  render(WeekView, { zone: 'UTC' })

  await fireEvent.click(await screen.findByRole('button', { name: /Acme · Website/ }))
  await screen.findByRole('button', { name: /^Change/ })
  const track = document.querySelector('.track')!
  for (const modifier of [{ ctrlKey: true }, { metaKey: true }, { altKey: true }])
    await fireEvent.keyDown(track, { key: 'c', ...modifier })
  expect(screen.queryByRole('textbox', { name: 'Search customer' })).toBeNull()
  expect(screen.getByRole('textbox', { name: 'Description' })).toBeTruthy()
})

test('c waits for the picker lists (#519)', async () => {
  let releasePickers!: () => void
  serve({
    tracker: ada,
    entries: [mockups],
    pickers: entryPickers,
    pickersGate: new Promise<void>((resolve) => (releasePickers = resolve)),
  })
  render(WeekView, { zone: 'UTC' })

  await fireEvent.click(await screen.findByRole('button', { name: /Acme · Website/ }))
  const track = document.querySelector('.track')!
  await fireEvent.keyDown(track, { key: 'c' })
  expect(screen.queryByRole('textbox', { name: 'Search customer' })).toBeNull()
  // The entry's own text is already there to edit (see #243).
  expect(screen.getByRole('textbox', { name: 'Description' })).toBeTruthy()

  releasePickers()
  await screen.findByRole('button', { name: /^Change/ })
})

test('c works with Caps Lock on (#512 review)', async () => {
  serve({ tracker: ada, entries: [mockups], pickers: entryPickers })
  render(WeekView, { zone: 'UTC' })

  await fireEvent.click(await screen.findByRole('button', { name: /Acme · Website/ }))
  await screen.findByRole('button', { name: /^Change/ })
  await fireEvent.keyDown(document.querySelector('.track')!, { key: 'C' })
  expect(await screen.findByRole('textbox', { name: 'Search customer' })).toBeTruthy()
})

test('e does nothing in the stepper with an incomplete choice (#519)', async () => {
  serve({ tracker: ada, pickers: entryPickers })
  render(WeekView, { zone: 'UTC' })
  await waitFor(() => expect(screen.getByRole('button', { name: 'Time tracking' })).toBeTruthy())

  await fireEvent.keyDown(window, { key: 'b' })
  await screen.findByRole('textbox', { name: 'Search customer' })
  await fireEvent.keyDown(document.querySelector('.track')!, { key: 'e' })
  // No choice yet: e jumps nowhere, and Book would do nothing.
  expect(screen.queryByRole('textbox', { name: 'Description' })).toBeNull()
  expect(screen.getByRole('textbox', { name: 'Search customer' })).toBeTruthy()
})

test('c returns the keyboard to the Customer search from another step (#512 review)', async () => {
  serve({ tracker: ada, entries: [mockups], pickers: entryPickers })
  render(WeekView, { zone: 'UTC' })

  await fireEvent.click(await screen.findByRole('button', { name: /Acme · Website/ }))
  await fireEvent.click(await screen.findByRole('button', { name: /^Change/ }))
  await fireEvent.click(await screen.findByRole('button', { name: 'Acme' }))
  // On the project step, the search field is already mounted.
  await fireEvent.keyDown(document.querySelector('.track')!, { key: 'c' })
  const search = await screen.findByRole('textbox', { name: 'Search customer' })
  await waitFor(() => expect(document.activeElement).toBe(search))
})

test('c clears the search when it returns to the Customer step (#512 CodeRabbit)', async () => {
  serve({ tracker: ada, entries: [mockups], pickers: entryPickers })
  render(WeekView, { zone: 'UTC' })

  await fireEvent.click(await screen.findByRole('button', { name: /Acme · Website/ }))
  await fireEvent.click(await screen.findByRole('button', { name: /^Change/ }))
  await fireEvent.click(await screen.findByRole('button', { name: 'Acme' }))
  const projectSearch = await screen.findByRole('textbox', { name: 'Search project' })
  await fireEvent.input(projectSearch, { target: { value: 'tca' } })
  await fireEvent.click(await screen.findByRole('button', { name: 'tca' }))
  await fireEvent.keyDown(document.querySelector('.track')!, { key: 'c' })

  const customerSearch = await screen.findByRole('textbox', { name: 'Search customer' })
  expect(customerSearch).toHaveProperty('value', '')
  // Every Customer is offered, not only those matching the old query.
  expect(await screen.findByRole('button', { name: 'Acme' })).toBeTruthy()
})

test('Change… keeps its name and is badged c (#507)', async () => {
  serve({ tracker: ada, entries: [mockups], pickers: entryPickers })
  render(WeekView, { zone: 'UTC' })

  await fireEvent.click(await screen.findByRole('button', { name: /Acme · Website/ }))
  const change = await screen.findByRole('button', { name: /^Change/ })
  expect(change.querySelector('kbd')?.textContent).toBe('c')
})

test('changing the Customer with c and saving sends it, keeping times and text (#507)', async () => {
  const twoCustomers = {
    ...entryPickers,
    customers: [
      ...entryPickers.customers,
      { id: 2, name: 'Globex', billableDefault: true, serviceAssignments: [] },
    ],
  }
  const calls = serve({ tracker: ada, entries: [mockups], pickers: twoCustomers })
  render(WeekView, { zone: 'UTC' })

  await fireEvent.click(await screen.findByRole('button', { name: /Acme · Website/ }))
  await screen.findByRole('button', { name: /^Change/ })
  await fireEvent.keyDown(document.querySelector('.track')!, { key: 'c' })
  await fireEvent.click(await screen.findByRole('button', { name: 'Globex' }))
  await fireEvent.click(await screen.findByRole('button', { name: 'No project' }))
  await fireEvent.click(await screen.findByRole('button', { name: /^Save/ }))

  await waitFor(() => expect(calls.map(([cmd]) => cmd)).toContain('update_time_entry'))
  const [, args] = calls.find(([cmd]) => cmd === 'update_time_entry')!
  expect(args.edit).toMatchObject({
    choice: { customerId: 2, projectId: null, serviceId: 5 },
    start: '2026-12-14T08:00:00Z',
    end: '2026-12-14T09:00:00Z',
    text: 'Mockups',
  })
})

test('Escape closes the dialog from the Description textarea (#510)', async () => {
  serve({ tracker: ada, lastUsed })
  render(WeekView, { zone: 'UTC' })
  await waitFor(() => expect(screen.getByRole('button', { name: 'Time tracking' })).toBeTruthy())

  await fireEvent.keyDown(window, { key: 'b' })
  const description = await screen.findByRole('textbox', { name: 'Description' })
  await fireEvent.keyDown(description, { key: 'Escape' })
  await waitFor(() => expect(screen.queryByRole('textbox', { name: 'Description' })).toBeNull())
})

test.each(['calendar', 'combined', 'entries'] as const)(
  'the New Time entry command opens manual booking in the %s view (#218)',
  async (view) => {
    localStorage.setItem('tca.weekView', view)
    const calls = serve({ tracker: ada, lastUsed })
    render(WeekView, { zone: 'UTC' })
    await screen.findByRole('button', { name: 'Time tracking' })

    await fireEvent.keyDown(window, { key: 'k', ctrlKey: true })
    await fireEvent.input(screen.getByRole('combobox'), { target: { value: 'new time entry' } })
    await fireEvent.keyDown(screen.getByRole('combobox'), { key: 'Enter' })

    // The existing dialog, on today's day at the current time for one hour,
    // pre-filled from the last-used choice.
    const dialog = await screen.findByRole('dialog', { name: /Book a Time entry in Clockodo/ })
    expect(await within(dialog).findByText(/10:30–11:30/)).toBeTruthy()
    // Calendar skips the periodic refresh, so only there is this read booking's.
    if (view === 'calendar') expect(calls.map(([cmd]) => cmd)).toContain('refresh_time_entries')

    // Cancelling books nothing: the command is wiring, not a new booking path.
    await fireEvent.keyDown(document.querySelector('.track')!, { key: 'Escape' })
    await waitFor(() => expect(screen.queryByRole('dialog')).toBeNull())
    expect(calls.map(([cmd]) => cmd)).not.toContain('book_tracking')
  },
)

test('b opens manual booking in the Calendar view (#218)', async () => {
  localStorage.setItem('tca.weekView', 'calendar')
  serve({ tracker: ada })
  render(WeekView, { zone: 'UTC' })
  await screen.findByRole('button', { name: 'Time tracking' })

  await fireEvent.keyDown(window, { key: 'b' })
  expect(await screen.findByRole('dialog', { name: /Book a Time entry in Clockodo/ })).toBeTruthy()
})

test('navigating during the Calendar refresh re-reads the shown week (#218)', async () => {
  localStorage.setItem('tca.weekView', 'calendar')
  const served: Served = { tracker: ada }
  const calls = serve(served)
  render(WeekView, { zone: 'UTC' })
  await screen.findByRole('button', { name: 'Time tracking' })

  let release!: () => void
  served.refreshGate = new Promise<void>((resolve) => (release = resolve))
  await fireEvent.keyDown(window, { key: 'b' })
  // The palette is gone but the read is still running: the week says so.
  expect(await screen.findByText('Reading Clockodo…')).toBeTruthy()
  // The read is in flight: move to the next week before it answers.
  await fireEvent.keyDown(window, { key: 'l' })
  release()

  expect(await screen.findByRole('dialog', { name: /Book a Time entry in Clockodo/ })).toBeTruthy()
  expect(screen.queryByText('Reading Clockodo…')).toBeNull()
  expect(calls.filter(([cmd]) => cmd === 'refresh_time_entries')).toHaveLength(2)
})

test('a failed range read says so instead of booking on old data in the Calendar view', async () => {
  localStorage.setItem('tca.weekView', 'calendar')
  let failing = false
  serve({ tracker: ada, failTrackingRange: () => failing })
  render(WeekView, { zone: 'UTC' })
  await screen.findByRole('button', { name: 'Time tracking' })

  failing = true
  await fireEvent.keyDown(window, { key: 'b' })
  expect((await screen.findByRole('alert')).textContent).toContain('range boom')
  expect(screen.queryByRole('dialog')).toBeNull()

  failing = false
  await fireEvent.keyDown(window, { key: 'b' })
  expect(await screen.findByRole('dialog', { name: /Book a Time entry in Clockodo/ })).toBeTruthy()
})

test('an Absence dialog opened during the Calendar read is not stacked on (#218)', async () => {
  localStorage.setItem('tca.weekView', 'calendar')
  const served: Served = { tracker: ada }
  serve(served)
  render(WeekView, { zone: 'UTC' })
  await screen.findByRole('button', { name: 'Time tracking' })

  let release!: () => void
  served.refreshGate = new Promise<void>((resolve) => (release = resolve))
  await fireEvent.keyDown(window, { key: 'b' })
  // Leave Calendar and open the Absence form while the read is pending.
  await fireEvent.keyDown(window, { key: 'w' })
  await fireEvent.keyDown(window, { key: 'a' })
  expect(await screen.findByRole('dialog', { name: 'Book an Absence in Clockodo' })).toBeTruthy()

  release()
  await new Promise((resolve) => setTimeout(resolve))
  expect(screen.queryByRole('dialog', { name: /Book a Time entry in Clockodo/ })).toBeNull()
})

test.each([
  [null, /No Time tracker is connected/],
  [{ ...ada, needsLogin: true }, /Clockodo needs login/],
] as [TimeTrackerStatus | null, RegExp][])(
  'a tracker lost during the Calendar refresh says why booking did not open (#218)',
  async (lost, message) => {
    localStorage.setItem('tca.weekView', 'calendar')
    const served: Served = { tracker: ada }
    serve(served)
    render(WeekView, { zone: 'UTC' })
    await screen.findByRole('button', { name: 'Time tracking' })

    // The refresh's status read finds the tracker gone or logged out.
    served.tracker = lost
    await fireEvent.keyDown(window, { key: 'b' })
    expect((await screen.findByRole('alert')).textContent).toMatch(message)
  },
)

test.each([
  ['no tracker', null],
  ['a tracker that needs login', { ...ada, needsLogin: true }],
] as [string, TimeTrackerStatus | null][])(
  'the New Time entry command is absent with %s (#218)',
  async (_name, tracker) => {
    serve({ tracker })
    render(WeekView, { zone: 'UTC' })
    await screen.findByRole('button', { name: /W51/ })

    await fireEvent.keyDown(window, { key: 'k', ctrlKey: true })
    await fireEvent.input(screen.getByRole('combobox'), { target: { value: 'new time entry' } })
    expect(screen.queryByText('New Time entry')).toBeNull()
  },
)

test('a confirmed Time entry appears before the range reload finishes', async () => {
  const served: Served = { tracker: ada, booked: manualBooked, lastUsed }
  const calls = serve(served)
  render(WeekView, { zone: 'UTC' })

  await screen.findByRole('button', { name: /W51/ })
  await waitFor(() => expect(screen.getByRole('button', { name: 'Time tracking' })).toBeTruthy())
  let releaseRange!: () => void
  served.rangeGate = new Promise<void>((resolve) => {
    releaseRange = resolve
  })

  try {
    await fireEvent.keyDown(window, { key: 'b' })
    await fireEvent.click(await screen.findByRole('button', { name: BOOK }))
    await waitFor(() => expect(calls.map(([cmd]) => cmd)).toContain('book_tracking'))
    expect(await screen.findByRole('button', { name: /Planning, Acme, Meetings/ })).toBeTruthy()
  } finally {
    releaseRange()
  }
})

test('a booking in flight is drawn at once, marked, and replaced by Clockodo’s answer (#221)', async () => {
  let releaseBook!: () => void
  const entry = {
    ...manualBooked.entry,
    start: '2026-12-16T10:30:00Z',
    end: '2026-12-16T11:30:00Z',
  }
  const served: Served = {
    tracker: ada,
    booked: { entry },
    lastUsed,
    bookGate: new Promise<void>((resolve) => (releaseBook = resolve)),
  }
  const calls = serve(served)
  render(WeekView, { zone: 'UTC' })

  await waitFor(() => expect(screen.getByRole('button', { name: 'Time tracking' })).toBeTruthy())
  try {
    await fireEvent.keyDown(window, { key: 'b' })
    await fireEvent.click(await screen.findByRole('button', { name: BOOK }))
    await waitFor(() => expect(calls.map(([cmd]) => cmd)).toContain('book_tracking'))

    // Drawn before Clockodo answers, as the requested span, and marked as
    // still in flight: no success is claimed yet.
    const temporary = await screen.findByRole('button', { name: /Acme, Meetings, 10:30/ })
    expect(temporary.getAttribute('aria-busy')).toBe('true')
    expect(temporary.getAttribute('title')).toBe('Booking in Clockodo…')
    expect(screen.queryByText(/Booked/)).toBeNull()

    // A range refresh while it is in flight neither drops it nor doubles it:
    // the projection reconciles by its own identity.
    const reads = calls.filter(([cmd]) => cmd === 'get_time_tracking_range').length
    await core!.emit('timeEntriesChanged', null)
    await waitFor(() =>
      expect(calls.filter(([cmd]) => cmd === 'get_time_tracking_range').length).toBeGreaterThan(
        reads,
      ),
    )
    expect(screen.getAllByRole('button', { name: /Acme, Meetings, 10:30/ })).toHaveLength(1)
  } finally {
    releaseBook()
  }

  // The answer replaces the projection exactly once.
  expect(await screen.findByText(/Booked 1h/)).toBeTruthy()
  await waitFor(() =>
    expect(screen.getAllByRole('button', { name: /Acme, Meetings, 10:30/ })).toHaveLength(1),
  )
  expect(
    screen.getByRole('button', { name: /Acme, Meetings, 10:30/ }).getAttribute('aria-busy'),
  ).not.toBe('true')
})

test('a range that already lists the booking draws it once, not beside its projection (#221)', async () => {
  let releaseBook!: () => void
  const entry = {
    ...manualBooked.entry,
    start: '2026-12-16T10:30:00Z',
    end: '2026-12-16T11:30:00Z',
    projectId: null,
  }
  const served: Served = {
    tracker: ada,
    lastUsed,
    booked: { entry },
    // Clockodo created it, but the answer is still on its way: a range read
    // already lists the real entry.
    landedBeforeAnswer: entry,
    bookGate: new Promise<void>((resolve) => (releaseBook = resolve)),
  }
  const calls = serve(served)
  render(WeekView, { zone: 'UTC' })

  await waitFor(() => expect(screen.getByRole('button', { name: 'Time tracking' })).toBeTruthy())
  try {
    await fireEvent.keyDown(window, { key: 'b' })
    await fireEvent.click(await screen.findByRole('button', { name: BOOK }))
    await waitFor(() => expect(calls.map(([cmd]) => cmd)).toContain('book_tracking'))

    const reads = calls.filter(([cmd]) => cmd === 'get_time_tracking_range').length
    await core!.emit('timeEntriesChanged', null)
    await waitFor(() =>
      expect(calls.filter(([cmd]) => cmd === 'get_time_tracking_range').length).toBeGreaterThan(
        reads,
      ),
    )
    // The range is authoritative: one entry, the confirmed one, drawn as
    // such rather than twice beside the temporary projection.
    await waitFor(() => {
      const buttons = screen.getAllByRole('button', { name: /Acme, Meetings, 10:30/ })
      expect(buttons).toHaveLength(1)
      expect(buttons[0].getAttribute('aria-busy')).not.toBe('true')
    })
  } finally {
    releaseBook()
  }
  await screen.findByText(/Booked 1h/)
  await waitFor(() =>
    expect(screen.getAllByRole('button', { name: /Acme, Meetings, 10:30/ })).toHaveLength(1),
  )
})

test('a booking in flight is never warned about as overlapping itself', async () => {
  const entry = {
    ...manualBooked.entry,
    start: '2026-12-16T10:30:00Z',
    end: '2026-12-16T11:30:00Z',
  }
  let releaseBook!: () => void
  const served: Served = {
    tracker: ada,
    entries: [],
    lastUsed,
    booked: { entry },
    bookGate: new Promise<void>((resolve) => (releaseBook = resolve)),
  }
  serve(served)
  render(WeekView, { zone: 'UTC' })

  await waitFor(() => expect(screen.getByRole('button', { name: 'Time tracking' })).toBeTruthy())
  await fireEvent.keyDown(window, { key: 'b' })
  await fireEvent.click(await screen.findByRole('button', { name: BOOK }))

  // The lane draws the booking while the dialog still waits for its answer.
  const temporary = await screen.findByRole('button', { name: /^Acme, Meetings, 10:30/ })
  expect(temporary.getAttribute('aria-busy')).toBe('true')
  expect(screen.getByRole('dialog')).toBeTruthy()
  expect(screen.queryByText(/^Overlaps/)).toBeNull()

  releaseBook()
  await waitFor(() => expect(screen.queryByRole('dialog')).toBeNull())
})

test('a pre-existing overlapping entry does not swallow the in-flight projection (#241 review)', async () => {
  const existing = {
    ...mockups,
    id: 800,
    start: '2026-12-16T10:30:00Z',
    end: '2026-12-16T11:30:00Z',
    project: null,
    projectId: null,
    service: 'Meetings',
    serviceId: 5,
    text: 'Earlier work',
  }
  const entry = {
    ...manualBooked.entry,
    start: '2026-12-16T10:30:00Z',
    end: '2026-12-16T11:30:00Z',
  }
  let releaseBook!: () => void
  const served: Served = {
    tracker: ada,
    entries: [existing],
    lastUsed,
    booked: { entry },
    bookGate: new Promise<void>((resolve) => (releaseBook = resolve)),
  }
  const calls = serve(served)
  render(WeekView, { zone: 'UTC' })

  await screen.findByRole('button', { name: /Earlier work/ })
  await fireEvent.keyDown(window, { key: 'b' })
  await fireEvent.click(await screen.findByRole('button', { name: BOOK }))
  await waitFor(() => expect(calls.map(([cmd]) => cmd)).toContain('book_tracking'))

  // A refresh whose range holds the earlier entry: it was there before the
  // booking, so it is not this booking's confirmation — the projection
  // stays visible beside it, still marked in flight.
  const reads = calls.filter(([cmd]) => cmd === 'get_time_tracking_range').length
  await core!.emit('timeEntriesChanged', null)
  await waitFor(() =>
    expect(calls.filter(([cmd]) => cmd === 'get_time_tracking_range').length).toBeGreaterThan(
      reads,
    ),
  )
  const temporary = screen.getByRole('button', { name: /^Acme, Meetings, 10:30/ })
  expect(temporary.getAttribute('aria-busy')).toBe('true')
  expect(screen.getByRole('button', { name: /Earlier work/ })).toBeTruthy()

  releaseBook()
  expect(await screen.findByText(/Booked 1h/)).toBeTruthy()
  // The confirmed entry replaces the projection; the earlier one remains.
  expect(screen.getByRole('button', { name: /^Planning, Acme, Meetings, 10:30/ })).toBeTruthy()
  expect(screen.queryByRole('button', { name: /^Acme, Meetings, 10:30/ })).toBeNull()
  expect(screen.getByRole('button', { name: /Earlier work/ })).toBeTruthy()
})

test("another operation's landing is not this booking's confirmation (#241 review)", async () => {
  const entry = {
    ...manualBooked.entry,
    start: '2026-12-16T10:30:00Z',
    end: '2026-12-16T11:30:00Z',
    projectId: null,
  }
  let releaseA!: () => void
  let releaseB!: () => void
  const served: Served = {
    tracker: ada,
    lastUsed,
    booked: { entry },
    bookGates: [
      new Promise<void>((resolve) => (releaseA = resolve)),
      new Promise<void>((resolve) => (releaseB = resolve)),
    ],
  }
  const calls = serve(served)
  render(WeekView, { zone: 'UTC' })

  await waitFor(() => expect(screen.getByRole('button', { name: 'Time tracking' })).toBeTruthy())
  // Booking A, left in flight with its dialog closed.
  await fireEvent.keyDown(window, { key: 'b' })
  await fireEvent.click(await screen.findByRole('button', { name: BOOK }))
  await waitFor(() => expect(calls.filter(([cmd]) => cmd === 'book_tracking')).toHaveLength(1))
  await fireEvent.keyDown(document.querySelector('.track')!, { key: 'Escape' })
  // Booking B over the same span, in flight before A lands.
  await fireEvent.keyDown(window, { key: 'b' })
  await fireEvent.click(await screen.findByRole('button', { name: BOOK }))
  await waitFor(() => expect(calls.filter(([cmd]) => cmd === 'book_tracking')).toHaveLength(2))
  const inFlight = await screen.findAllByRole('button', { name: /^Acme, Meetings, 10:30/ })
  expect(inFlight).toHaveLength(2)
  expect(inFlight.every((one) => one.getAttribute('aria-busy') === 'true')).toBe(true)

  releaseA()
  // A's confirmed entry shows; B's projection stays beside it, still in
  // flight — A's landing is not B's confirmation.
  expect(
    await screen.findByRole('button', { name: /^Planning, Acme, Meetings, 10:30/ }),
  ).toBeTruthy()
  const after = screen.getAllByRole('button', { name: /^Acme, Meetings, 10:30/ })
  expect(after).toHaveLength(1)
  expect(after[0].getAttribute('aria-busy')).toBe('true')

  releaseB()
  await waitFor(() =>
    expect(screen.queryByRole('button', { name: /^Acme, Meetings, 10:30/ })).toBeNull(),
  )
  expect(screen.getByRole('button', { name: /^Planning, Acme, Meetings, 10:30/ })).toBeTruthy()
})

test('a failed booking stops claiming the Time entry and says why (#221)', async () => {
  serve({
    tracker: ada,
    lastUsed,
    bookError: { kind: 'internal', message: 'Clockodo refused the booking' },
  })
  render(WeekView, { zone: 'UTC' })

  await waitFor(() => expect(screen.getByRole('button', { name: 'Time tracking' })).toBeTruthy())
  await fireEvent.keyDown(window, { key: 'b' })
  await fireEvent.click(await screen.findByRole('button', { name: BOOK }))

  expect((await screen.findByRole('alert')).textContent).toContain('Clockodo refused the booking')
  expect(screen.queryByRole('button', { name: /Acme, Meetings/ })).toBeNull()
})

test('a booking moved outside the shown week to a sick day refuses with the Absence named (#268)', async () => {
  serve({
    tracker: ada,
    lastUsed,
    bookError: {
      kind: 'validation',
      message: 'Cannot book work on 2026-12-21: Sick day',
    },
  })
  render(WeekView, { zone: 'UTC' })

  await waitFor(() => expect(screen.getByRole('button', { name: 'Time tracking' })).toBeTruthy())
  await fireEvent.keyDown(window, { key: 'b' })
  // Another week than the one shown: the dialog's own guard cannot know
  // its Absences, so the core's refusal is what the user sees.
  await fireEvent.input(screen.getByLabelText('Day'), { target: { value: '2026-12-21' } })
  await fireEvent.click(await screen.findByRole('button', { name: BOOK }))

  expect((await screen.findByRole('alert')).textContent).toContain('Sick day')
  expect(screen.queryByRole('button', { name: /Acme, Meetings/ })).toBeNull()
})

test('an uncertain booking reconciles from Clockodo and is never retried (#221)', async () => {
  const calls = serve({
    tracker: ada,
    lastUsed,
    bookError: { kind: 'bookingUncertain', message: 'Clockodo did not answer' },
    // It did land, though the answer was lost.
    landedOnUncertain: {
      ...manualBooked.entry,
      id: 901,
      start: '2026-12-16T10:30:00Z',
      end: '2026-12-16T11:30:00Z',
    },
  })
  render(WeekView, { zone: 'UTC' })

  await waitFor(() => expect(screen.getByRole('button', { name: 'Time tracking' })).toBeTruthy())
  await fireEvent.keyDown(window, { key: 'b' })
  await fireEvent.click(await screen.findByRole('button', { name: BOOK }))

  expect((await screen.findByRole('alert')).textContent).toContain('Clockodo did not answer')
  // The lane asks Clockodo again, and shows what it actually has.
  await waitFor(() => {
    const failed = calls.findIndex(([cmd]) => cmd === 'book_tracking')
    const refresh = calls.findIndex(([cmd], i) => i > failed && cmd === 'refresh_time_entries')
    expect(refresh).toBeGreaterThan(failed)
  })
  expect(await screen.findByRole('button', { name: /Acme, Meetings, 10:30/ })).toBeTruthy()
  // Never a blind retry of the non-idempotent POST.
  expect(calls.filter(([cmd]) => cmd === 'book_tracking')).toHaveLength(1)
})

test('a plain click in the empty lane opens a one-hour Time entry from the click (#126)', async () => {
  const calls = serve({ tracker: ada, entries: [mockups], booked: manualBooked, lastUsed })
  render(WeekView, { zone: 'UTC' })

  await screen.findByRole('button', { name: /Acme · Website/ })
  const grid = document.querySelector<HTMLElement>('.grid')!
  const HOUR = 60
  const WIDTH = 700
  grid.getBoundingClientRect = () => new DOMRect(0, 0, WIDTH, 24 * HOUR)
  // Monday (day 0) has a Time entry, so its lane is drawn on the right of
  // the column. Click it at noon: one hour, 12:00–13:00.
  const column = columns(weekDays('2026-12-16'), '2026-12-16')[0]
  const at = {
    clientX: ((column.left + column.width * 0.82) / 100) * WIDTH,
    clientY: 12 * HOUR,
  }
  await fireEvent.pointerDown(grid, { ...at, button: 0, pointerId: 1 })
  await fireEvent.pointerUp(grid, { ...at, pointerId: 1 })
  await fireEvent.click(await screen.findByRole('button', { name: BOOK }))

  await waitFor(() => expect(calls.map(([cmd]) => cmd)).toContain('book_tracking'))
  const [, args] = calls.find(([cmd]) => cmd === 'book_tracking')!
  expect(args.booking).toMatchObject({
    category: null,
    start: '2026-12-14T12:00:00Z',
    end: '2026-12-14T13:00:00Z',
    text: '',
  })
})

test('dragging in the empty lane opens a Time entry spanning the drag (#126)', async () => {
  const calls = serve({ tracker: ada, entries: [mockups], booked: manualBooked, lastUsed })
  render(WeekView, { zone: 'UTC' })

  await screen.findByRole('button', { name: /Acme · Website/ })
  const grid = document.querySelector<HTMLElement>('.grid')!
  const HOUR = 60
  const WIDTH = 700
  grid.getBoundingClientRect = () => new DOMRect(0, 0, WIDTH, 24 * HOUR)
  const column = columns(weekDays('2026-12-16'), '2026-12-16')[0]
  const x = ((column.left + column.width * 0.82) / 100) * WIDTH
  await fireEvent.pointerDown(grid, { clientX: x, clientY: 12 * HOUR, button: 0, pointerId: 1 })
  await fireEvent.pointerMove(grid, { clientX: x, clientY: 14 * HOUR, pointerId: 1 })
  // While dragging, the span to book previews in the lane, as a new
  // Event's ghost does in the grid (#126).
  const preview = await screen.findByTestId('lane-preview')
  expect(preview.textContent).toContain('12:00 – 14:00')
  await fireEvent.pointerUp(grid, { clientX: x, clientY: 14 * HOUR, pointerId: 1 })
  await waitFor(() => expect(screen.queryByTestId('lane-preview')).toBeNull())
  await fireEvent.click(await screen.findByRole('button', { name: BOOK }))

  await waitFor(() => expect(calls.map(([cmd]) => cmd)).toContain('book_tracking'))
  const [, args] = calls.find(([cmd]) => cmd === 'book_tracking')!
  expect(args.booking).toMatchObject({
    category: null,
    start: '2026-12-14T12:00:00Z',
    end: '2026-12-14T14:00:00Z',
  })
})

test('Esc cancels a manual booking and books nothing (#126)', async () => {
  const calls = serve({ tracker: ada, booked: manualBooked, lastUsed })
  render(WeekView, { zone: 'UTC' })

  await waitFor(() => expect(screen.getByRole('button', { name: 'Time tracking' })).toBeTruthy())
  await fireEvent.keyDown(window, { key: 'b' })
  await screen.findByRole('button', { name: BOOK })
  await fireEvent.keyDown(document.querySelector('.track')!, { key: 'Escape' })

  await waitFor(() => expect(screen.queryByRole('button', { name: BOOK })).toBeNull())
  expect(calls.map(([cmd]) => cmd)).not.toContain('book_tracking')
})

test('the overlap warning shows for a manual entry but never blocks it (#126)', async () => {
  const calls = serve({
    tracker: ada,
    entries: [{ ...mockups, start: '2026-12-14T12:00:00Z', end: '2026-12-14T13:00:00Z' }],
    booked: manualBooked,
    lastUsed,
  })
  render(WeekView, { zone: 'UTC' })

  await screen.findByRole('button', { name: /Acme · Website/ })
  const grid = document.querySelector<HTMLElement>('.grid')!
  const HOUR = 60
  const WIDTH = 700
  grid.getBoundingClientRect = () => new DOMRect(0, 0, WIDTH, 24 * HOUR)
  const column = columns(weekDays('2026-12-16'), '2026-12-16')[0]
  const at = {
    clientX: ((column.left + column.width * 0.82) / 100) * WIDTH,
    clientY: 12 * HOUR,
  }
  await fireEvent.pointerDown(grid, { ...at, button: 0, pointerId: 1 })
  await fireEvent.pointerUp(grid, { ...at, pointerId: 1 })
  expect(await screen.findByText(/Overlaps 1h of tracked time/)).toBeTruthy()
  await fireEvent.click(await screen.findByRole('button', { name: BOOK }))

  await waitFor(() => expect(calls.map(([cmd]) => cmd)).toContain('book_tracking'))
})

const coveringSuggestion = {
  choice: { customerId: 1, projectId: null, subprojectId: null, serviceId: 5, billable: true },
  customer: 'Acme',
  project: null,
  subproject: null,
  service: 'Meetings',
}
const smallEntry = aTimeEntry({
  id: 7,
  start: '2026-12-14T10:30:00Z',
  end: '2026-12-14T10:45:00Z',
  text: 'Stand-up',
})

/** Opens the Track dialog on the 10:00–12:00 Planning Event, which fully
 * covers `small` (10:30–10:45) unless a test moves it. */
async function openCoveringBooking() {
  await screen.findByRole('article', { name: /Planning/ })
  await fireEvent.keyDown(window, { key: 'Tab' })
  await fireEvent.keyDown(window, { key: 'c' })
  return screen.findByRole('dialog', { name: 'Track in Clockodo' })
}

test('booking over a smaller entry offers to delete it, and does (#616)', async () => {
  const planning = timed('Planning', '2026-12-14T10:00:00Z', '2026-12-14T12:00:00Z')
  const calls = serve({
    tracker: ada,
    occurrences: [planning],
    entries: [smallEntry],
    booked,
    suggestion: coveringSuggestion,
  })
  render(WeekView, { zone: 'UTC' })

  const dialog = await openCoveringBooking()
  const choice = within(dialog).getByRole('checkbox', { name: /Delete 1 covered Time entry/ })
  expect(choice).toHaveProperty('checked', true)
  expect(dialog.textContent).toContain('15m')
  expect(dialog.textContent).toContain('10:30–10:45')
  expect(dialog.textContent).toContain('Website · Design')
  await fireEvent.click(within(dialog).getByRole('button', { name: BOOK }))

  await waitFor(() =>
    expect(core!.calls('book_tracking')).toMatchObject([
      ['book_tracking', { booking: { covered: [7] } }],
    ]),
  )
  expect(await screen.findByText(/Deleted 1 covered entry/)).toBeTruthy()
  await waitFor(() => expect(screen.queryByRole('button', { name: /Stand-up/ })).toBeNull())
})

test('the toast after deleting offers Undo (#683)', async () => {
  serve({ tracker: ada, entries: [mockups, review], pickers: entryPickers, deleteUndo: 5 })
  render(WeekView, { zone: 'UTC' })
  await fireEvent.click(await screen.findByRole('button', { name: /Mockups/ }))
  await fireEvent.click(await screen.findByRole('button', { name: 'Delete' }))
  await screen.findByText('Deleted the Time entry')
  expect(screen.getByRole('button', { name: /^Undo/ })).toBeTruthy()
})

test('the toast after booking offers Undo (#683)', async () => {
  const planning = timed('Planning', '2026-12-14T10:00:00Z', '2026-12-14T12:00:00Z')
  serve({
    tracker: ada,
    occurrences: [planning],
    booked: { ...booked, undo: 4 },
    suggestion: coveringSuggestion,
  })
  render(WeekView, { zone: 'UTC' })
  const dialog = await openCoveringBooking()
  await fireEvent.click(within(dialog).getByRole('button', { name: BOOK }))
  await screen.findByText(/Booked 1h/)
  expect(screen.getByRole('button', { name: /^Undo/ })).toBeTruthy()
})

test('turning the covered choice off keeps every covered entry (#616)', async () => {
  const planning = timed('Planning', '2026-12-14T10:00:00Z', '2026-12-14T12:00:00Z')
  const calls = serve({
    tracker: ada,
    occurrences: [planning],
    entries: [smallEntry],
    booked,
    suggestion: coveringSuggestion,
  })
  render(WeekView, { zone: 'UTC' })

  const dialog = await openCoveringBooking()
  await fireEvent.click(within(dialog).getByRole('checkbox', { name: /Delete 1 covered/ }))
  // Stepping into Change and back to the confirm keeps the choice (#616).
  await fireEvent.click(within(dialog).getByRole('button', { name: /^Change/ }))
  await fireEvent.click(await screen.findByRole('button', { name: 'Acme' }))
  await fireEvent.click(await screen.findByRole('button', { name: 'No project' }))
  const confirm = await screen.findByRole('dialog', { name: 'Track in Clockodo' })
  expect(within(confirm).getByRole('checkbox', { name: /Delete 1 covered/ })).toHaveProperty(
    'checked',
    false,
  )
  await fireEvent.click(within(confirm).getByRole('button', { name: BOOK }))

  const toast = await screen.findByText(/Booked 1h/)
  expect(toast.textContent).not.toContain('Deleted')
  expect(core!.calls('book_tracking')).toMatchObject([
    ['book_tracking', { booking: { covered: [] } }],
  ])
  expect(await screen.findByRole('button', { name: /Stand-up/ })).toBeTruthy()
})

test('a failed booking deletes no covered entry (#616)', async () => {
  const planning = timed('Planning', '2026-12-14T10:00:00Z', '2026-12-14T12:00:00Z')
  const calls = serve({
    tracker: ada,
    occurrences: [planning],
    entries: [smallEntry],
    booked,
    suggestion: coveringSuggestion,
    bookError: { kind: 'internal', message: 'Clockodo refused the booking' },
  })
  render(WeekView, { zone: 'UTC' })

  const dialog = await openCoveringBooking()
  expect(within(dialog).getByRole('checkbox', { name: /Delete 1 covered/ })).toBeTruthy()
  await fireEvent.click(within(dialog).getByRole('button', { name: BOOK }))

  expect((await screen.findByRole('alert')).textContent).toContain('Clockodo refused the booking')
  expect(calls.map(([cmd]) => cmd)).not.toContain('delete_time_entry')
  expect(screen.getByRole('button', { name: /Stand-up/ })).toBeTruthy()
})

test('a failed covered deletion keeps the booking and reports what remains (#616)', async () => {
  const planning = timed('Planning', '2026-12-14T10:00:00Z', '2026-12-14T12:00:00Z')
  const calls = serve({
    tracker: ada,
    occurrences: [planning],
    entries: [smallEntry],
    booked: { ...booked, undo: 31 },
    suggestion: coveringSuggestion,
    deleteError: { kind: 'internal', message: 'Clockodo refused the deletion' },
  })
  render(WeekView, { zone: 'UTC' })

  const dialog = await openCoveringBooking()
  await fireEvent.click(within(dialog).getByRole('button', { name: BOOK }))

  await waitFor(() =>
    expect(core!.calls('book_tracking')).toMatchObject([
      ['book_tracking', { booking: { covered: [7] } }],
    ]),
  )
  const toast = await screen.findByText(/could not be deleted/)
  expect(toast.textContent).toContain('Clockodo refused the deletion')
  expect(toast.textContent).toContain('Booking saved')
  expect(toast.textContent).toContain('1 covered entry was not deleted')
  // What was saved can be undone from here.
  await fireEvent.click(screen.getByRole('button', { name: 'Undo' }))
  await waitFor(() => expect(core!.calls('undo')).toMatchObject([['undo', { actionId: 31 }]]))
  // The booking stands and the covered entry came back from Clockodo.
  expect(await screen.findByRole('button', { name: /Stand-up/ })).toBeTruthy()
})

test('an uncertain booking deletes no covered entry (#616)', async () => {
  const planning = timed('Planning', '2026-12-14T10:00:00Z', '2026-12-14T12:00:00Z')
  const calls = serve({
    tracker: ada,
    occurrences: [planning],
    entries: [smallEntry],
    booked,
    suggestion: coveringSuggestion,
    bookError: { kind: 'bookingUncertain', message: 'Clockodo did not answer' },
  })
  render(WeekView, { zone: 'UTC' })

  const dialog = await openCoveringBooking()
  await fireEvent.click(within(dialog).getByRole('button', { name: BOOK }))

  expect((await screen.findByRole('alert')).textContent).toContain('Clockodo did not answer')
  expect(calls.map(([cmd]) => cmd)).not.toContain('delete_time_entry')
  expect(screen.getByRole('button', { name: /Stand-up/ })).toBeTruthy()
})

test('a stopped covered run deletes in order, then says what remains (#616)', async () => {
  const planning = timed('Planning', '2026-12-14T10:00:00Z', '2026-12-14T12:00:00Z')
  const first = aTimeEntry({
    id: 7,
    start: '2026-12-14T10:15:00Z',
    end: '2026-12-14T10:30:00Z',
    text: 'Stand-up',
  })
  const second = aTimeEntry({
    id: 8,
    start: '2026-12-14T10:45:00Z',
    end: '2026-12-14T11:00:00Z',
    text: 'Review',
  })
  const calls = serve({
    tracker: ada,
    occurrences: [planning],
    entries: [second, first],
    booked,
    suggestion: coveringSuggestion,
    deleteError: { kind: 'internal', message: 'Clockodo refused the deletion' },
    deleteErrorFor: 8,
  })
  render(WeekView, { zone: 'UTC' })

  const dialog = await openCoveringBooking()
  expect(
    within(dialog).getByRole('checkbox', { name: /Delete 2 covered Time entries/ }),
  ).toBeTruthy()
  await fireEvent.click(within(dialog).getByRole('button', { name: BOOK }))

  await waitFor(() =>
    expect(core!.calls('book_tracking')).toMatchObject([
      ['book_tracking', { booking: { covered: [7, 8] } }],
    ]),
  )
  const toast = await screen.findByText(/could not be deleted/)
  expect(toast.textContent).toContain('1 covered entry was already deleted')
  expect(toast.textContent).toContain('1 covered entry was not deleted')
  // The first stayed deleted; the refused one came back from Clockodo.
  await waitFor(() => expect(screen.queryByRole('button', { name: /Stand-up/ })).toBeNull())
  expect(await screen.findByRole('button', { name: /Review/ })).toBeTruthy()
})

test('a failed save gives focus back to the covered choice it disabled (#616)', async () => {
  const planning = timed('Planning', '2026-12-14T10:00:00Z', '2026-12-14T12:00:00Z')
  serve({
    tracker: ada,
    occurrences: [planning],
    entries: [smallEntry],
    booked,
    suggestion: coveringSuggestion,
    bookError: { kind: 'internal', message: 'Clockodo refused the booking' },
  })
  render(WeekView, { zone: 'UTC' })

  const dialog = await openCoveringBooking()
  const box = within(dialog).getByRole('checkbox', { name: /Delete 1 covered/ })
  box.focus()
  await fireEvent.keyDown(box, { key: 'Enter' })
  // A browser drops focus off a checkbox the moment it is disabled; jsdom
  // keeps it, so the drop is played here to observe the restore.
  ;(box as HTMLInputElement).blur()

  await screen.findByRole('alert')
  await waitFor(() =>
    expect(document.activeElement).toBe(
      within(dialog).getByRole('checkbox', { name: /Delete 1 covered/ }),
    ),
  )
})

test('a read-only covered entry is never offered for deletion (#616)', async () => {
  const planning = timed('Planning', '2026-12-14T10:00:00Z', '2026-12-14T12:00:00Z')
  serve({
    tracker: ada,
    occurrences: [planning],
    entries: [{ ...smallEntry, clipped: true }],
    booked,
    suggestion: coveringSuggestion,
  })
  render(WeekView, { zone: 'UTC' })

  const dialog = await openCoveringBooking()
  expect(await within(dialog).findByText(/^Overlaps/)).toBeTruthy()
  expect(within(dialog).queryByRole('checkbox', { name: /covered/ })).toBeNull()
  expect(within(dialog).getByRole('button', { name: BOOK })).toHaveProperty('disabled', false)
})

test('an entry already being deleted is not offered as covered (#616)', async () => {
  let releaseDelete!: () => void
  serve({
    tracker: ada,
    occurrences: [timed('Planning', '2026-12-14T10:00:00Z', '2026-12-14T12:00:00Z')],
    entries: [smallEntry],
    pickers: entryPickers,
    suggestion: coveringSuggestion,
    deleteGate: new Promise<void>((resolve) => (releaseDelete = resolve)),
  })
  render(WeekView, { zone: 'UTC' })

  await fireEvent.click(await screen.findByRole('button', { name: /Stand-up/ }))
  await fireEvent.click(await screen.findByRole('button', { name: 'Delete' }))
  await waitFor(() => expect(screen.queryByRole('button', { name: /Stand-up/ })).toBeNull())
  await fireEvent.keyDown(document.querySelector('.track')!, { key: 'Escape' })
  await waitFor(() => expect(screen.queryByRole('dialog')).toBeNull())

  const dialog = await openCoveringBooking()
  expect(await within(dialog).findByText(/^Overlaps 15m of tracked time/)).toBeTruthy()
  expect(within(dialog).queryByRole('checkbox', { name: /covered/ })).toBeNull()
  releaseDelete()
})

test('editing an entry over a smaller one offers the same deletion on Save (#616)', async () => {
  const inside = aTimeEntry({
    id: 2,
    start: '2026-12-14T09:30:00Z',
    end: '2026-12-14T09:45:00Z',
    text: 'Review',
  })
  const calls = serve({ tracker: ada, entries: [mockups, inside], pickers: entryPickers })
  render(WeekView, { zone: 'UTC' })

  await fireEvent.click(await screen.findByRole('button', { name: /Mockups/ }))
  await fireEvent.click(await screen.findByRole('button', { name: /^Change/ }))
  await fireEvent.click(await screen.findByRole('button', { name: 'Acme' }))
  await fireEvent.click(await screen.findByRole('button', { name: 'tca' }))
  await screen.findByRole('button', { name: /^Save/ })
  await setTime('End', '10:00')
  const dialog = screen.getByRole('dialog', { name: 'Edit a Time entry in Clockodo' })
  expect(within(dialog).getByRole('checkbox', { name: /Delete 1 covered Time entry/ })).toBeTruthy()
  await fireEvent.click(within(dialog).getByRole('button', { name: /^Save/ }))

  await waitFor(() => expect(calls.map(([cmd]) => cmd)).toContain('update_time_entry'))
  await waitFor(() =>
    expect(core!.calls('update_time_entry')).toMatchObject([
      ['update_time_entry', { edit: { covered: [2] } }],
    ]),
  )
  expect(await screen.findByText(/Deleted 1 covered entry/)).toBeTruthy()
  await waitFor(() => expect(screen.queryByRole('button', { name: /Review/ })).toBeNull())
})

test('copying an entry over a smaller one offers the same deletion (#616)', async () => {
  const inside = aTimeEntry({
    id: 7,
    start: '2026-12-14T11:45:00Z',
    end: '2026-12-14T12:00:00Z',
    text: 'Stand-up',
  })
  const calls = serve({
    tracker: ada,
    entries: [mockups, inside],
    booked: manualBooked,
    pickers: entryPickers,
  })
  render(WeekView, { zone: 'UTC' })

  const run = await screen.findByRole('button', { name: /Mockups/ })
  const from = await lanePoint(8.5)
  const to = await lanePoint(12)
  await fireEvent.pointerDown(run, { ...from, button: 0, pointerId: 1 })
  await fireEvent.pointerMove(run, { ...to, pointerId: 1 })
  await fireEvent.pointerUp(run, { ...to, ctrlKey: true, shiftKey: true, pointerId: 1 })

  const dialog = await screen.findByRole('dialog', { name: 'Copy a Time entry in Clockodo' })
  expect(
    await within(dialog).findByRole('checkbox', { name: /Delete 1 covered Time entry/ }),
  ).toBeTruthy()
  await fireEvent.click(within(dialog).getByRole('button', { name: BOOK }))

  await waitFor(() => expect(calls.map(([cmd]) => cmd)).toContain('book_tracking'))
  await waitFor(() =>
    expect(core!.calls('book_tracking')).toMatchObject([
      ['book_tracking', { booking: { covered: [7] } }],
    ]),
  )
  expect(await screen.findByText(/Deleted 1 covered entry/)).toBeTruthy()
})

test('a direct lane drop over a covered entry deletes nothing (#616)', async () => {
  const inside = aTimeEntry({
    id: 2,
    start: '2026-12-14T09:30:00Z',
    end: '2026-12-14T09:45:00Z',
    text: 'Review',
  })
  const calls = serve({ tracker: ada, entries: [mockups, inside] })
  render(WeekView, { zone: 'UTC' })

  const run = await screen.findByRole('button', { name: /Mockups/ })
  const from = await lanePoint(8.5)
  const to = await lanePoint(9.5)
  await fireEvent.pointerDown(run, { ...from, button: 0, pointerId: 1 })
  await fireEvent.pointerMove(run, { ...to, pointerId: 1 })
  await fireEvent.pointerUp(run, { ...to, pointerId: 1 })

  await waitFor(() => expect(calls.map(([cmd]) => cmd)).toContain('update_time_entry'))
  expect(await screen.findByText(/Overlaps 15m of tracked time/)).toBeTruthy()
  expect(calls.map(([cmd]) => cmd)).not.toContain('delete_time_entry')
  expect(screen.getByRole('button', { name: /Review/ })).toBeTruthy()
})

test('clicking a lane entry edits it without offering Undo (#126)', async () => {
  const calls = serve({ tracker: ada, entries: [mockups], pickers: entryPickers })
  render(WeekView, { zone: 'UTC' })

  await fireEvent.click(await screen.findByRole('button', { name: /Acme · Website/ }))
  await fireEvent.click(await screen.findByRole('button', { name: /^Save/ }))
  await waitFor(() => expect(calls.map(([cmd]) => cmd)).toContain('update_time_entry'))
  const [, edit] = calls.find(([cmd]) => cmd === 'update_time_entry')!
  expect(edit.edit).toMatchObject({
    entryId: 1,
    expected: timeEntrySnapshot(mockups),
    choice: { customerId: 1, projectId: 10, serviceId: 5, billable: true },
    start: '2026-12-14T08:00:00Z',
    end: '2026-12-14T09:00:00Z',
    text: 'Mockups',
  })

  expect(screen.queryByRole('button', { name: /Undo|Redo/ })).toBeNull()
  await fireEvent.keyDown(window, { key: 'z', ctrlKey: true })
  expect(calls.map(([cmd]) => cmd)).not.toContain('restore_time_entry')
})

test('an entry can still be edited when saved preference loading fails', async () => {
  const served: Served = {
    tracker: ada,
    entries: [mockups],
    pickers: entryPickers,
    preferencesError: { kind: 'internal', message: 'local preference read failed' },
  }
  const calls = serve(served)
  render(WeekView, { zone: 'UTC' })

  await fireEvent.click(await screen.findByRole('button', { name: /Acme · Website/ }))
  expect(await screen.findByRole('button', { name: /^Save/ })).toBeTruthy()
  expect(
    await screen.findByText(
      'Customer booking preferences could not be loaded: local preference read failed',
    ),
  ).toBeTruthy()
  // A preferences-only failure is retryable too, not just a picker one.
  served.preferencesError = undefined
  await fireEvent.click(screen.getByRole('button', { name: 'Retry' }))
  await waitFor(() =>
    expect(
      screen.queryByText(
        'Customer booking preferences could not be loaded: local preference read failed',
      ),
    ).toBeNull(),
  )
  await fireEvent.click(screen.getByRole('button', { name: /^Save/ }))

  await waitFor(() => expect(calls.map(([cmd]) => cmd)).toContain('update_time_entry'))
})

test('deleting from the editor removes the entry without offering Undo (#126)', async () => {
  const calls = serve({ tracker: ada, entries: [mockups], pickers: entryPickers })
  render(WeekView, { zone: 'UTC' })

  await fireEvent.click(await screen.findByRole('button', { name: /Acme · Website/ }))
  await fireEvent.click(await screen.findByRole('button', { name: 'Delete' }))
  await waitFor(() =>
    expect(calls).toContainEqual(['delete_time_entry', { entryId: 1, zone: 'UTC' }]),
  )

  await waitFor(() => expect(screen.queryByRole('button', { name: /Acme · Website/ })).toBeNull())
  expect(screen.queryByRole('button', { name: /Undo|Redo/ })).toBeNull()
})

test('deleting a Time entry hides it before Clockodo answers, and settles on success (#221)', async () => {
  let releaseDelete!: () => void
  const served: Served = {
    tracker: ada,
    entries: [mockups, review],
    pickers: entryPickers,
    deleteGate: new Promise<void>((resolve) => (releaseDelete = resolve)),
  }
  const calls = serve(served)
  render(WeekView, { zone: 'UTC' })

  await fireEvent.click(await screen.findByRole('button', { name: /Mockups/ }))
  await fireEvent.click(await screen.findByRole('button', { name: 'Delete' }))
  await waitFor(() =>
    expect(calls).toContainEqual(['delete_time_entry', { entryId: 1, zone: 'UTC' }]),
  )
  // Gone before the answer, and only the deleted entry.
  await waitFor(() => expect(screen.queryByRole('button', { name: /Mockups/ })).toBeNull())
  expect(screen.getByRole('button', { name: /Review/ })).toBeTruthy()

  releaseDelete()
  expect(await screen.findByText('Deleted the Time entry')).toBeTruthy()
  // The editor closes with the settled deletion.
  expect(screen.queryByRole('dialog', { name: 'Edit a Time entry in Clockodo' })).toBeNull()
  await waitFor(() => expect(screen.queryByRole('button', { name: /Mockups/ })).toBeNull())
  expect(screen.getByRole('button', { name: /Review/ })).toBeTruthy()
})

test('a confirmed deletion leaves a Track dialog opened meanwhile alone (#588)', async () => {
  let releaseDelete!: () => void
  serve({
    tracker: ada,
    entries: [mockups, review],
    pickers: entryPickers,
    deleteGate: new Promise<void>((resolve) => (releaseDelete = resolve)),
  })
  render(WeekView, { zone: 'UTC' })

  await fireEvent.click(await screen.findByRole('button', { name: /Mockups/ }))
  await fireEvent.click(await screen.findByRole('button', { name: 'Delete' }))
  await waitFor(() => expect(screen.queryByRole('button', { name: /Mockups/ })).toBeNull())
  await fireEvent.keyDown(document.querySelector('.track')!, { key: 'Escape' })
  await waitFor(() => expect(screen.queryByRole('dialog')).toBeNull())

  await fireEvent.click(screen.getByRole('button', { name: /Review/ }))
  const description = await screen.findByLabelText<HTMLInputElement>('Description')
  await fireEvent.input(description, { target: { value: 'Second review' } })

  releaseDelete()
  expect(await screen.findByText('Deleted the Time entry')).toBeTruthy()
  // Past the outro a closing dialog would still be mounted for.
  await new Promise((resolve) => setTimeout(resolve, 300))
  expect(screen.getByRole('dialog', { name: 'Edit a Time entry in Clockodo' })).toBeTruthy()
  expect(screen.getByLabelText<HTMLInputElement>('Description').value).toBe('Second review')
})

test('a failed Time entry deletion brings it back from Clockodo (#221)', async () => {
  let releaseDelete!: () => void
  serve({
    tracker: ada,
    entries: [mockups],
    pickers: entryPickers,
    deleteError: { kind: 'internal', message: 'Clockodo refused the deletion' },
    deleteGate: new Promise<void>((resolve) => (releaseDelete = resolve)),
  })
  render(WeekView, { zone: 'UTC' })

  await fireEvent.click(await screen.findByRole('button', { name: /Mockups/ }))
  await fireEvent.click(await screen.findByRole('button', { name: 'Delete' }))
  // Hidden at once, then restored by the authoritative range on failure.
  await waitFor(() => expect(screen.queryByRole('button', { name: /Mockups/ })).toBeNull())
  releaseDelete()
  expect((await screen.findByRole('alert')).textContent).toContain('Clockodo refused the deletion')
  expect(await screen.findByRole('button', { name: /Mockups/ })).toBeTruthy()
})

test('an entry being deleted still counts as overlapping until Clockodo confirms (#241 review)', async () => {
  let releaseDelete!: () => void
  serve({
    tracker: ada,
    occurrences: [timed('Planning', '2026-12-14T10:00:00Z', '2026-12-14T11:00:00Z')],
    entries: [{ ...mockups, start: '2026-12-14T10:00:00Z', end: '2026-12-14T11:00:00Z' }],
    pickers: entryPickers,
    suggestion: {
      choice: { customerId: 1, projectId: null, subprojectId: null, serviceId: 5, billable: true },
      customer: 'Acme',
      project: null,
      subproject: null,
      service: 'Meetings',
    },
    deleteGate: new Promise<void>((resolve) => (releaseDelete = resolve)),
  })
  render(WeekView, { zone: 'UTC' })

  await fireEvent.click(
    await screen.findByRole('button', { name: /Acme · Website, Design, 10:00/ }),
  )
  await fireEvent.click(await screen.findByRole('button', { name: 'Delete' }))
  // Hidden from the lane, but a pending deletion is no confirmed absence.
  await waitFor(() =>
    expect(screen.queryByRole('button', { name: /Acme · Website, Design, 10:00/ })).toBeNull(),
  )
  await fireEvent.keyDown(document.querySelector('.track')!, { key: 'Escape' })
  await waitFor(() => expect(screen.queryByRole('dialog')).toBeNull())
  await fireEvent.keyDown(window, { key: 'Tab' })
  await fireEvent.keyDown(window, { key: 'c' })
  expect(await screen.findByText(/^Overlaps 1h of tracked time/)).toBeTruthy()

  releaseDelete()
  await screen.findByText('Deleted the Time entry')
  await fireEvent.keyDown(window, { key: 'c' })
  expect(await screen.findByRole('button', { name: BOOK })).toBeTruthy()
  expect(screen.queryByText(/^Overlaps/)).toBeNull()
})

test('an entry before the edit lock opens read-only, with the reason (#126)', async () => {
  serve({ tracker: { ...ada, editLock: '2026-12-15' }, entries: [mockups] })
  render(WeekView, { zone: 'UTC' })

  await fireEvent.click(await screen.findByRole('button', { name: /Acme · Website/ }))
  const dialog = await screen.findByRole('dialog', { name: 'Edit a Time entry in Clockodo' })
  expect(dialog.textContent).toContain('before the edit lock')
  // The booking path stays; the Customer/color row is gone (#210).
  expect(dialog.textContent).toContain('Acme')
  expect(dialog.textContent).toContain('Website')
  expect(dialog.textContent).not.toContain('No color known')
  expect(screen.queryByRole('button', { name: /^Save/ })).toBeNull()
  expect(screen.queryByRole('button', { name: 'Delete' })).toBeNull()
  // The read-only view keeps no editable Description (#519).
  expect(screen.queryByRole('textbox', { name: 'Description' })).toBeNull()
})

test('the popover marks a billable entry with a symbol and omits it otherwise (#210)', async () => {
  serve({
    tracker: { ...ada, editLock: '2026-12-15' },
    entries: [mockups, { ...review, billable: false }],
  })
  render(WeekView, { zone: 'UTC' })

  const runs = await screen.findAllByRole('button', { name: /Acme · Website/ })
  await fireEvent.click(runs[0])
  const billable = await screen.findByRole('dialog', { name: 'Edit a Time entry in Clockodo' })
  expect(
    within(billable)
      .getByRole('img', { name: 'Billable' })
      .querySelector('path')
      ?.getAttribute('d'),
  ).toBe(mdiCashMultiple)
  expect(billable.textContent).not.toContain('not billable')
  await fireEvent.click(within(billable).getByRole('button', { name: 'Close' }))
  await waitFor(() => expect(screen.queryByRole('dialog')).toBeNull())

  await fireEvent.click(runs[1])
  const plain = await screen.findByRole('dialog', { name: 'Edit a Time entry in Clockodo' })
  expect(within(plain).queryByRole('img', { name: 'Billable' })).toBeNull()
  expect(plain.textContent).not.toContain('billable')
})

const lanePoint = async (hours: number) => {
  const grid = document.querySelector<HTMLElement>('.grid')!
  const HOUR = 60
  const WIDTH = 700
  grid.getBoundingClientRect = () => new DOMRect(0, 0, WIDTH, 24 * HOUR)
  const column = columns(weekDays('2026-12-16'), '2026-12-16')[0]
  return { clientX: ((column.left + column.width * 0.82) / 100) * WIDTH, clientY: hours * HOUR }
}

test('dragging a lane entry moves it on drop, keeping its span (#126)', async () => {
  const calls = serve({ tracker: ada, entries: [mockups] })
  render(WeekView, { zone: 'UTC' })

  const run = await screen.findByRole('button', { name: /Acme · Website/ })
  const from = await lanePoint(8.5)
  const to = await lanePoint(10)
  await fireEvent.pointerDown(run, { ...from, button: 0, pointerId: 1 })
  await fireEvent.pointerMove(run, { ...to, pointerId: 1 })
  // While dragging, the destination span previews in the lane.
  const preview = await screen.findByTestId('entry-preview')
  expect(preview.textContent).toContain('Mockups')
  expect(preview.textContent).toContain('09:30 – 10:30')
  await fireEvent.pointerUp(run, { ...to, pointerId: 1 })
  await waitFor(() => expect(screen.queryByTestId('entry-preview')).toBeNull())

  await waitFor(() => expect(calls.map(([cmd]) => cmd)).toContain('update_time_entry'))
  const [, edit] = calls.find(([cmd]) => cmd === 'update_time_entry')!
  expect(edit.edit).toMatchObject({
    entryId: 1,
    expected: timeEntrySnapshot(mockups),
    start: '2026-12-14T09:30:00Z',
    end: '2026-12-14T10:30:00Z',
  })
})

test('a failed drop resyncs from Clockodo before reloading (#126 review)', async () => {
  const calls = serve({
    tracker: ada,
    entries: [mockups],
    updateError: { kind: 'bookingUncertain', message: 'Clockodo did not answer' },
  })
  render(WeekView, { zone: 'UTC' })

  const run = await screen.findByRole('button', { name: /Acme · Website/ })
  const from = await lanePoint(8.5)
  const to = await lanePoint(10)
  await fireEvent.pointerDown(run, { ...from, button: 0, pointerId: 1 })
  await fireEvent.pointerMove(run, { ...to, pointerId: 1 })
  await fireEvent.pointerUp(run, { ...to, pointerId: 1 })

  await waitFor(() => {
    const cmds = calls.map(([cmd]) => cmd)
    const failed = cmds.lastIndexOf('update_time_entry')
    expect(failed).toBeGreaterThan(-1)
    const refreshed = cmds.indexOf('refresh_time_entries', failed + 1)
    expect(refreshed).toBeGreaterThan(failed)
    expect(cmds.indexOf('get_time_tracking_range', refreshed + 1)).toBeGreaterThan(refreshed)
  })
})

test('a week switch while a failed drop resyncs does not paint the stale rows', async () => {
  let releaseRefresh!: () => void
  const refreshGate = new Promise<void>((resolve) => (releaseRefresh = resolve))
  const calls = serve({
    tracker: ada,
    entries: [mockups],
    updateError: { kind: 'bookingUncertain', message: 'Clockodo did not answer' },
    refreshGate,
  })
  render(WeekView, { zone: 'UTC' })

  const run = await screen.findByRole('button', { name: /Acme · Website/ })
  const from = await lanePoint(8.5)
  const to = await lanePoint(10)
  await fireEvent.pointerDown(run, { ...from, button: 0, pointerId: 1 })
  await fireEvent.pointerMove(run, { ...to, pointerId: 1 })
  await fireEvent.pointerUp(run, { ...to, pointerId: 1 })

  // The failed drop's authoritative refresh is held; switch week meanwhile.
  await waitFor(() => {
    const cmds = calls.map(([cmd]) => cmd)
    const failed = cmds.lastIndexOf('update_time_entry')
    expect(failed).toBeGreaterThan(-1)
    expect(cmds.indexOf('refresh_time_entries', failed + 1)).toBeGreaterThan(failed)
  })
  const reads = calls.filter(([cmd]) => cmd === 'get_time_tracking_range').length
  await fireEvent.keyDown(window, { key: 'l' })
  await screen.findByRole('button', { name: /W52/ })
  // The preload was dropped before the refresh, so the switch reads again.
  await waitFor(() =>
    expect(calls.filter(([cmd]) => cmd === 'get_time_tracking_range').length).toBeGreaterThan(
      reads,
    ),
  )
  releaseRefresh()
})

test('Ctrl+dragging a lane entry copies it on drop, unlinked (#126)', async () => {
  const copy = { ...mockups, id: 2, start: '2026-12-14T11:30:00Z', end: '2026-12-14T12:30:00Z' }
  let releaseBook!: () => void
  const calls = serve({
    tracker: ada,
    entries: [mockups],
    booked: { ...manualBooked, entry: copy },
    bookGate: new Promise<void>((resolve) => (releaseBook = resolve)),
  })
  render(WeekView, { zone: 'UTC' })

  const run = await screen.findByRole('button', { name: /Acme · Website/ })
  const from = await lanePoint(8.5)
  const to = await lanePoint(12)
  await fireEvent.pointerDown(run, { ...from, button: 0, pointerId: 1 })
  await fireEvent.pointerMove(run, { ...to, pointerId: 1 })
  await fireEvent.pointerUp(run, { ...to, ctrlKey: true, pointerId: 1 })

  await waitFor(() => expect(calls.map(([cmd]) => cmd)).toContain('book_tracking'))
  const [, args] = calls.find(([cmd]) => cmd === 'book_tracking')!
  expect(args.booking).toMatchObject({
    category: null,
    start: '2026-12-14T11:30:00Z',
    end: '2026-12-14T12:30:00Z',
    text: 'Mockups',
  })
  // The copy is drawn while Clockodo books it (#221), then settled.
  const temporary = screen.getByRole('button', { name: /Mockups, Acme · Website, Design, 11:30/ })
  expect(temporary.getAttribute('aria-busy')).toBe('true')
  releaseBook()
  // The copy is in the lane by then, but must not overlap itself.
  expect(await screen.findByText(/^Booked 1h/)).toBeTruthy()
  expect(screen.queryByText(/Overlaps/)).toBeNull()
})

test('Ctrl+Shift+drop lets you edit a copied Time entry description before booking', async () => {
  const calls = serve({
    tracker: ada,
    entries: [mockups],
    booked: manualBooked,
    pickers: entryPickers,
  })
  render(WeekView, { zone: 'UTC' })

  const run = await screen.findByRole('button', { name: /Acme · Website/ })
  const from = await lanePoint(8.5)
  const to = await lanePoint(12)
  await fireEvent.pointerDown(run, { ...from, button: 0, pointerId: 1 })
  await fireEvent.pointerMove(run, { ...to, pointerId: 1 })
  await fireEvent.pointerUp(run, { ...to, ctrlKey: true, shiftKey: true, pointerId: 1 })

  const copyDialog = await screen.findByRole('dialog', { name: 'Copy a Time entry in Clockodo' })
  const description = await screen.findByRole('textbox', { name: 'Description' })
  // The path names the Customer; no Customer/color row above it (#210).
  expect(copyDialog.textContent).toContain('Acme')
  expect(copyDialog.textContent).not.toContain('No color known')
  expect(description).toHaveProperty('value', 'Mockups')
  expect(document.activeElement).toBe(description)
  await fireEvent.input(description, { target: { value: 'Reviewed mockups' } })
  await fireEvent.click(await screen.findByRole('button', { name: BOOK }))

  await waitFor(() => expect(calls.map(([cmd]) => cmd)).toContain('book_tracking'))
  const [, args] = calls.find(([cmd]) => cmd === 'book_tracking')!
  expect(args.booking).toMatchObject({
    category: null,
    start: '2026-12-14T11:30:00Z',
    end: '2026-12-14T12:30:00Z',
    text: 'Reviewed mockups',
  })
})

test('Shift+drop opens the editor on the pending move; Esc applies nothing (#126)', async () => {
  const calls = serve({ tracker: ada, entries: [mockups], pickers: entryPickers })
  render(WeekView, { zone: 'UTC' })

  const run = await screen.findByRole('button', { name: /Acme · Website/ })
  const from = await lanePoint(8.5)
  const to = await lanePoint(12)
  await fireEvent.pointerDown(run, { ...from, button: 0, pointerId: 1 })
  await fireEvent.pointerMove(run, { ...to, pointerId: 1 })
  await fireEvent.pointerUp(run, { ...to, shiftKey: true, pointerId: 1 })

  const dialog = await screen.findByRole('dialog', { name: 'Edit a Time entry in Clockodo' })
  await waitFor(() => expect(dialog.textContent).toContain('11:30–12:30'))
  await fireEvent.keyDown(dialog.querySelector('.track')!, { key: 'Escape' })
  await waitFor(() => expect(screen.queryByRole('dialog')).toBeNull())
  expect(calls.map(([cmd]) => cmd)).not.toContain('update_time_entry')
  expect(calls.map(([cmd]) => cmd)).not.toContain('book_tracking')
})

test('Escape on the focused lane button mid-drag cancels the pending move (#126 review)', async () => {
  const calls = serve({ tracker: ada, entries: [mockups] })
  render(WeekView, { zone: 'UTC' })

  const run = await screen.findByRole('button', { name: /Acme · Website/ })
  const from = await lanePoint(8.5)
  const to = await lanePoint(12)
  await fireEvent.pointerDown(run, { ...from, button: 0, pointerId: 1 })
  await fireEvent.pointerMove(run, { ...to, pointerId: 1 })
  await fireEvent.keyDown(run, { key: 'Escape' })
  await fireEvent.pointerUp(run, { ...to, pointerId: 1 })

  expect(calls.map(([cmd]) => cmd)).not.toContain('update_time_entry')
  expect(calls.map(([cmd]) => cmd)).not.toContain('book_tracking')
})

test('a failed tracker-status read is retried on the next refresh (#126 review)', async () => {
  serve({ tracker: ada, statusFailures: 1 })
  render(WeekView, { zone: 'UTC' })

  await waitFor(() => expect(screen.queryByRole('button', { name: 'Time tracking' })).toBeNull())
  await fireEvent.focus(window)
  expect(await screen.findByRole('button', { name: 'Time tracking' })).toBeTruthy()
})

test('an entry turns read-only in the mounted view when the lock boundary advances (#126 review)', async () => {
  const tracker = { ...ada }
  serve({ tracker, entries: [mockups] })
  render(WeekView, { zone: 'UTC' })

  await screen.findByRole('button', { name: /Acme · Website/ })
  // The boundary crosses the entry's day: the next status read reports
  // it, and the mounted view's next opening is read-only.
  tracker.editLock = '2026-12-15'
  await fireEvent.focus(window)
  await fireEvent.click(await screen.findByRole('button', { name: /Acme · Website/ }))

  const dialog = await screen.findByRole('dialog', { name: 'Edit a Time entry in Clockodo' })
  expect(dialog.textContent).toContain('before the edit lock')
  expect(screen.queryByRole('button', { name: /^Save/ })).toBeNull()
})

test('saving a DST-fold entry unchanged keeps both original instants (#126 review)', async () => {
  vi.setSystemTime(new Date('2026-10-21T10:00:00Z'))
  const fold = {
    ...mockups,
    id: 7,
    start: '2026-10-25T00:30:00Z',
    end: '2026-10-25T01:15:00Z',
    text: 'Fold',
  }
  const calls = serve({ tracker: ada, entries: [fold], pickers: entryPickers })
  render(WeekView, { zone: 'Europe/Berlin' })

  await fireEvent.click(await screen.findByRole('button', { name: /Acme · Website/ }))
  await fireEvent.click(await screen.findByRole('button', { name: /^Save/ }))
  await waitFor(() => expect(calls.map(([cmd]) => cmd)).toContain('update_time_entry'))
  const [, edit] = calls.find(([cmd]) => cmd === 'update_time_entry')!
  expect(edit.edit).toMatchObject({
    entryId: 7,
    start: '2026-10-25T00:30:00Z',
    end: '2026-10-25T01:15:00Z',
  })
})

test('saving an entry with off-grid times unchanged keeps them exact (#207)', async () => {
  const calls = serve({ tracker: ada, entries: [odd], pickers: entryPickers })
  render(WeekView, { zone: 'UTC' })

  await fireEvent.click(await screen.findByRole('button', { name: /Acme · Website/ }))
  await fireEvent.click(await screen.findByRole('button', { name: /^Save/ }))
  await waitFor(() => expect(calls.map(([cmd]) => cmd)).toContain('update_time_entry'))
  const [, edit] = calls.find(([cmd]) => cmd === 'update_time_entry')!
  expect(edit.edit).toMatchObject({
    entryId: 8,
    start: '2026-12-14T08:07:00Z',
    end: '2026-12-14T09:23:00Z',
  })
})

test('editing a Time entry picks times from the quarter-hour menus (#207)', async () => {
  const calls = serve({ tracker: ada, entries: [odd], pickers: entryPickers })
  render(WeekView, { zone: 'UTC' })

  await fireEvent.click(await screen.findByRole('button', { name: /Acme · Website/ }))
  await fireEvent.click(await screen.findByRole('button', { name: /Change/ }))
  await fireEvent.click(await screen.findByRole('button', { name: 'Acme' }))
  await fireEvent.click(await screen.findByRole('button', { name: 'tca' }))
  // The singleton service is preselected, and the entry's own times are seeded.
  const start = await screen.findByRole('button', { name: /^Start/ })
  expect(start.textContent).toContain('08:07')

  // 09:07 is a changed off-grid time: it cannot be saved.
  await fireEvent.click(start)
  let menu = await screen.findByRole('dialog', { name: 'Start time' })
  await fireEvent.click(
    within(within(menu).getByRole('group', { name: 'Hours' })).getByRole('button', { name: '09' }),
  )
  expect(screen.getByRole('button', { name: /^Save/ })).toHaveProperty('disabled', true)
  await fireEvent.click(screen.getByRole('button', { name: /^Save/ }))
  expect(calls.map(([cmd]) => cmd)).not.toContain('update_time_entry')

  // Choosing the quarter minute commits it; the untouched end stays exact.
  await fireEvent.click(start)
  menu = await screen.findByRole('dialog', { name: 'Start time' })
  await fireEvent.click(
    within(within(menu).getByRole('group', { name: 'Minutes' })).getByRole('button', {
      name: '00',
    }),
  )
  await fireEvent.click(screen.getByRole('button', { name: /^Save/ }))
  await waitFor(() => expect(calls.map(([cmd]) => cmd)).toContain('update_time_entry'))
  const [, edit] = calls.find(([cmd]) => cmd === 'update_time_entry')!
  expect(edit.edit).toMatchObject({
    entryId: 8,
    start: '2026-12-14T09:00:00Z',
    end: '2026-12-14T09:23:00Z',
  })
})

test('booking picks times from the quarter-hour menus (#207)', async () => {
  const calls = serve({ tracker: ada, booked: manualBooked, lastUsed })
  render(WeekView, { zone: 'UTC' })

  await waitFor(() => expect(screen.getByRole('button', { name: 'Time tracking' })).toBeTruthy())
  await fireEvent.keyDown(window, { key: 'b' })
  await fireEvent.click(await screen.findByRole('button', { name: /Change/ }))
  await fireEvent.click(await screen.findByRole('button', { name: 'Acme' }))
  await fireEvent.click(await screen.findByRole('button', { name: 'No project' }))
  const end = await screen.findByRole('button', { name: /^End/ })
  expect(end.textContent).toContain('11:30')

  await fireEvent.click(end)
  const menu = await screen.findByRole('dialog', { name: 'End time' })
  await fireEvent.click(
    within(within(menu).getByRole('group', { name: 'Minutes' })).getByRole('button', {
      name: '45',
    }),
  )
  await fireEvent.click(screen.getByRole('button', { name: BOOK }))
  await waitFor(() => expect(calls.map(([cmd]) => cmd)).toContain('book_tracking'))
  const [, args] = calls.find(([cmd]) => cmd === 'book_tracking')!
  expect(args.booking).toMatchObject({
    start: '2026-12-16T10:30:00Z',
    end: '2026-12-16T11:45:00Z',
  })
})

test('a picked time cannot invert the span: the end moves past the start (#207)', async () => {
  const calls = serve({ tracker: ada, entries: [mockups], pickers: entryPickers })
  render(WeekView, { zone: 'UTC' })

  await fireEvent.click(await screen.findByRole('button', { name: /Acme · Website/ }))
  await fireEvent.click(await screen.findByRole('button', { name: /Change/ }))
  await fireEvent.click(await screen.findByRole('button', { name: 'Acme' }))
  await fireEvent.click(await screen.findByRole('button', { name: 'tca' }))

  // Picking the start at the end (08:00–09:00 → 09:00–) moves the end
  // a quarter hour past it.
  const start = await screen.findByRole('button', { name: /^Start/ })
  await fireEvent.click(start)
  let menu = await screen.findByRole('dialog', { name: 'Start time' })
  await fireEvent.click(
    within(within(menu).getByRole('group', { name: 'Hours' })).getByRole('button', { name: '09' }),
  )
  expect(screen.getByRole('button', { name: /^End/ }).textContent).toContain('09:15')
  await fireEvent.click(screen.getByRole('button', { name: /^Save/ }))
  await waitFor(() => expect(calls.map(([cmd]) => cmd)).toContain('update_time_entry'))
  let [, edit] = calls.find(([cmd]) => cmd === 'update_time_entry')!
  expect(edit.edit).toMatchObject({
    entryId: 1,
    start: '2026-12-14T09:00:00Z',
    end: '2026-12-14T09:15:00Z',
  })
})

test('picking an end before the start moves it a quarter hour past the start (#207)', async () => {
  const calls = serve({ tracker: ada, entries: [mockups], pickers: entryPickers })
  render(WeekView, { zone: 'UTC' })

  await fireEvent.click(await screen.findByRole('button', { name: /Acme · Website/ }))
  await fireEvent.click(await screen.findByRole('button', { name: /Change/ }))
  await fireEvent.click(await screen.findByRole('button', { name: 'Acme' }))
  await fireEvent.click(await screen.findByRole('button', { name: 'tca' }))

  // 08:00–09:00: an end picked at 07:xx cannot precede the start.
  const end = await screen.findByRole('button', { name: /^End/ })
  await fireEvent.click(end)
  const menu = await screen.findByRole('dialog', { name: 'End time' })
  await fireEvent.click(
    within(within(menu).getByRole('group', { name: 'Hours' })).getByRole('button', { name: '07' }),
  )
  expect(end.textContent).toContain('08:15')
  await fireEvent.click(screen.getByRole('button', { name: /^Save/ }))
  await waitFor(() => expect(calls.map(([cmd]) => cmd)).toContain('update_time_entry'))
  const [, edit] = calls.find(([cmd]) => cmd === 'update_time_entry')!
  expect(edit.edit).toMatchObject({
    entryId: 1,
    start: '2026-12-14T08:00:00Z',
    end: '2026-12-14T08:15:00Z',
  })
})

test('a manual booking’s end picked before its start moves past it (#207)', async () => {
  const calls = serve({ tracker: ada, booked: manualBooked, lastUsed })
  render(WeekView, { zone: 'UTC' })

  await waitFor(() => expect(screen.getByRole('button', { name: 'Time tracking' })).toBeTruthy())
  await fireEvent.keyDown(window, { key: 'b' })
  await fireEvent.click(await screen.findByRole('button', { name: /Change/ }))
  await fireEvent.click(await screen.findByRole('button', { name: 'Acme' }))
  await fireEvent.click(await screen.findByRole('button', { name: 'No project' }))
  // The manual span seeds at 10:30–11:30.
  const end = await screen.findByRole('button', { name: /^End/ })
  // An hour strictly before the start clamps to the quarter after it.
  await fireEvent.click(end)
  let menu = await screen.findByRole('dialog', { name: 'End time' })
  await fireEvent.click(
    within(within(menu).getByRole('group', { name: 'Hours' })).getByRole('button', { name: '09' }),
  )
  expect(end.textContent).toContain('10:45')
  // An end at the start does not flatten the span either.
  await fireEvent.click(end)
  menu = await screen.findByRole('dialog', { name: 'End time' })
  await fireEvent.click(
    within(within(menu).getByRole('group', { name: 'Minutes' })).getByRole('button', {
      name: '30',
    }),
  )
  expect(end.textContent).toContain('10:45')
  await fireEvent.click(screen.getByRole('button', { name: BOOK }))
  await waitFor(() => expect(calls.map(([cmd]) => cmd)).toContain('book_tracking'))
  const [, args] = calls.find(([cmd]) => cmd === 'book_tracking')!
  expect(args.booking).toMatchObject({
    start: '2026-12-16T10:30:00Z',
    end: '2026-12-16T10:45:00Z',
  })
})

test('a cleared Day field disables booking instead of breaking the dialog', async () => {
  serve({
    tracker: ada,
    occurrences: [timed('Planning', '2026-12-14T10:00:00Z', '2026-12-14T11:00:00Z')],
  })
  render(WeekView, { zone: 'UTC' })

  await screen.findByRole('article', { name: /Planning/ })
  await fireEvent.keyDown(window, { key: 'Tab' })
  await fireEvent.keyDown(window, { key: 'c' })
  await fireEvent.click(await screen.findByRole('button', { name: 'Acme' }))
  await fireEvent.click(await screen.findByRole('button', { name: 'No project' }))
  // The only service is preselected (#127): already at confirm.
  await screen.findByRole('button', { name: BOOK })
  await fireEvent.input(await screen.findByLabelText('Day'), { target: { value: '' } })
  expect(screen.getByRole('button', { name: BOOK })).toHaveProperty('disabled', true)
})

test('a cleared Day still moves an edited entry whole onto the next pick (#207)', async () => {
  const calls = serve({ tracker: ada, entries: [mockups], pickers: entryPickers })
  render(WeekView, { zone: 'UTC' })

  await fireEvent.click(await screen.findByRole('button', { name: /Acme · Website/ }))
  await fireEvent.click(await screen.findByRole('button', { name: /Change/ }))
  await fireEvent.click(await screen.findByRole('button', { name: 'Acme' }))
  await fireEvent.click(await screen.findByRole('button', { name: 'tca' }))
  // Clearing the Day field must not lose the End day's anchor.
  await fireEvent.input(await screen.findByLabelText('Day'), { target: { value: '' } })
  await fireEvent.input(screen.getByLabelText('Day'), { target: { value: '2026-12-16' } })
  await fireEvent.click(screen.getByRole('button', { name: /^Save/ }))
  await waitFor(() => expect(calls.map(([cmd]) => cmd)).toContain('update_time_entry'))
  const [, edit] = calls.find(([cmd]) => cmd === 'update_time_entry')!
  expect(edit.edit).toMatchObject({
    entryId: 1,
    start: '2026-12-16T08:00:00Z',
    end: '2026-12-16T09:00:00Z',
  })
})

test('a fold entry keeps its end when a new start still precedes it (#207)', async () => {
  vi.setSystemTime(new Date('2026-10-21T10:00:00Z'))
  // 02:30 summer time to 02:15 winter time, Berlin: the wall labels
  // invert across the fold while the instants stay ordered.
  const fold = {
    ...mockups,
    id: 7,
    start: '2026-10-25T00:30:00Z',
    end: '2026-10-25T01:15:00Z',
    text: 'Fold',
  }
  const calls = serve({ tracker: ada, entries: [fold], pickers: entryPickers })
  render(WeekView, { zone: 'Europe/Berlin' })

  await fireEvent.click(await screen.findByRole('button', { name: /Acme · Website/ }))
  await fireEvent.click(await screen.findByRole('button', { name: /Change/ }))
  await fireEvent.click(await screen.findByRole('button', { name: 'Acme' }))
  await fireEvent.click(await screen.findByRole('button', { name: 'tca' }))
  // Picking the start deeper into the repeated hour must not touch the
  // unchanged end: its label reads earlier, its instant does not.
  const start = await screen.findByRole('button', { name: /^Start/ })
  await fireEvent.click(start)
  const menu = await screen.findByRole('dialog', { name: 'Start time' })
  await fireEvent.click(
    within(within(menu).getByRole('group', { name: 'Minutes' })).getByRole('button', {
      name: '45',
    }),
  )
  await fireEvent.click(screen.getByRole('button', { name: /^Save/ }))

  await waitFor(() => expect(calls.map(([cmd]) => cmd)).toContain('update_time_entry'))
  const [, edit] = calls.find(([cmd]) => cmd === 'update_time_entry')!
  expect(edit.edit).toMatchObject({
    entryId: 7,
    start: '2026-10-25T00:45:00Z',
    end: '2026-10-25T01:15:00Z',
  })
})

test('a clamp past midnight does not stick the next day onto later entry edits (#207)', async () => {
  const late = {
    ...mockups,
    id: 9,
    start: '2026-12-16T23:00:00Z',
    end: '2026-12-16T23:30:00Z',
    text: 'Late',
  }
  const calls = serve({ tracker: ada, entries: [late], pickers: entryPickers })
  render(WeekView, { zone: 'UTC' })

  await fireEvent.click(await screen.findByRole('button', { name: /Acme · Website/ }))
  await fireEvent.click(await screen.findByRole('button', { name: /Change/ }))
  await fireEvent.click(await screen.findByRole('button', { name: 'Acme' }))
  await fireEvent.click(await screen.findByRole('button', { name: 'tca' }))
  // The start past the end clamps the end onto midnight.
  const start = await screen.findByRole('button', { name: /^Start/ })
  await fireEvent.click(start)
  let menu = await screen.findByRole('dialog', { name: 'Start time' })
  await fireEvent.click(
    within(within(menu).getByRole('group', { name: 'Minutes' })).getByRole('button', {
      name: '45',
    }),
  )
  expect(screen.getByRole('button', { name: /^End/ }).textContent).toContain('00:00')
  // Moving both clocks back into the day must not keep that next day.
  await fireEvent.click(start)
  menu = await screen.findByRole('dialog', { name: 'Start time' })
  await fireEvent.click(
    within(within(menu).getByRole('group', { name: 'Hours' })).getByRole('button', { name: '08' }),
  )
  const end = screen.getByRole('button', { name: /^End/ })
  await fireEvent.click(end)
  menu = await screen.findByRole('dialog', { name: 'End time' })
  await fireEvent.click(
    within(within(menu).getByRole('group', { name: 'Hours' })).getByRole('button', { name: '09' }),
  )
  await fireEvent.click(screen.getByRole('button', { name: /^Save/ }))

  await waitFor(() => expect(calls.map(([cmd]) => cmd)).toContain('update_time_entry'))
  const [, edit] = calls.find(([cmd]) => cmd === 'update_time_entry')!
  expect(edit.edit).toMatchObject({
    entryId: 9,
    start: '2026-12-16T08:45:00Z',
    end: '2026-12-16T09:00:00Z',
  })
})

test('a cleared End date disables booking instead of booking garbage (#207)', async () => {
  const planning = timed('Planning', '2026-12-14T10:00:00Z', '2026-12-14T11:00:00Z')
  const calls = serve({ tracker: ada, occurrences: [planning], booked })
  render(WeekView, { zone: 'UTC' })

  await screen.findByRole('article', { name: /Planning/ })
  await fireEvent.keyDown(window, { key: 'Tab' })
  await fireEvent.keyDown(window, { key: 'c' })
  await fireEvent.click(await screen.findByRole('button', { name: 'Acme' }))
  await fireEvent.click(await screen.findByRole('button', { name: 'No project' }))
  await screen.findByRole('button', { name: BOOK })
  await fireEvent.input(screen.getByLabelText('End date'), { target: { value: '' } })
  expect(screen.getByRole('button', { name: BOOK })).toHaveProperty('disabled', true)
  expect(calls.map(([cmd]) => cmd)).not.toContain('book_tracking')
})

test('editing a 23:30 manual span times stays on the same day (#126 review)', async () => {
  vi.setSystemTime(new Date('2026-12-16T23:30:00Z'))
  const calls = serve({ tracker: ada, booked: manualBooked, lastUsed })
  render(WeekView, { zone: 'UTC' })

  await waitFor(() => expect(screen.getByRole('button', { name: 'Time tracking' })).toBeTruthy())
  await fireEvent.keyDown(window, { key: 'b' })
  await fireEvent.click(await screen.findByRole('button', { name: /Change/ }))
  await fireEvent.click(await screen.findByRole('button', { name: 'Acme' }))
  await fireEvent.click(await screen.findByRole('button', { name: 'No project' }))
  await setTime('Start', '09:00')
  await setTime('End', '10:00')
  await fireEvent.click(await screen.findByRole('button', { name: BOOK }))

  await waitFor(() => expect(calls.map(([cmd]) => cmd)).toContain('book_tracking'))
  const [, args] = calls.find(([cmd]) => cmd === 'book_tracking')!
  expect(args.booking).toMatchObject({
    category: null,
    start: '2026-12-16T09:00:00Z',
    end: '2026-12-16T10:00:00Z',
  })
})

test('b uses the selected All-day Event\u2019s date (#126 review)', async () => {
  const calls = serve({
    tracker: ada,
    booked: manualBooked,
    lastUsed,
    occurrences: [
      {
        ...timed('Holiday', '2026-12-14T00:00:00Z', '2026-12-15T00:00:00Z'),
        allDay: true,
        start: '2026-12-14',
        end: '2026-12-15',
      },
    ],
  })
  render(WeekView, { zone: 'UTC' })

  const bar = (await screen.findByText(/Holiday/)).closest('[data-key]')!
  await fireEvent.click(bar)
  await fireEvent.keyDown(await screen.findByLabelText('Title'), { key: 'Escape' })
  await fireEvent.keyDown(window, { key: 'b' })
  await fireEvent.click(await screen.findByRole('button', { name: BOOK }))

  await waitFor(() => expect(calls.map(([cmd]) => cmd)).toContain('book_tracking'))
  const [, args] = calls.find(([cmd]) => cmd === 'book_tracking')!
  expect(args.booking).toMatchObject({ start: '2026-12-14T10:30:00Z' })
})

test('b in the repeated hour preserves the current instant (#126 review)', async () => {
  vi.setSystemTime(new Date('2026-11-01T06:30:00Z'))
  const calls = serve({ tracker: ada, booked: manualBooked, lastUsed })
  render(WeekView, { zone: 'America/New_York' })

  await waitFor(() => expect(screen.getByRole('button', { name: 'Time tracking' })).toBeTruthy())
  await fireEvent.keyDown(window, { key: 'b' })
  await fireEvent.click(await screen.findByRole('button', { name: BOOK }))

  await waitFor(() => expect(calls.map(([cmd]) => cmd)).toContain('book_tracking'))
  const [, args] = calls.find(([cmd]) => cmd === 'book_tracking')!
  expect(args.booking).toMatchObject({
    start: '2026-11-01T06:30:00Z',
    end: '2026-11-01T07:30:00Z',
  })
})

test('dragging in the lane to midnight books to the day boundary (#126 review)', async () => {
  const calls = serve({ tracker: ada, entries: [mockups], booked: manualBooked, lastUsed })
  render(WeekView, { zone: 'UTC' })

  await screen.findByRole('button', { name: /Acme · Website/ })
  const grid = document.querySelector<HTMLElement>('.grid')!
  const HOUR = 60
  const WIDTH = 700
  grid.getBoundingClientRect = () => new DOMRect(0, 0, WIDTH, 24 * HOUR)
  const column = columns(weekDays('2026-12-16'), '2026-12-16')[0]
  const x = ((column.left + column.width * 0.82) / 100) * WIDTH
  await fireEvent.pointerDown(grid, { clientX: x, clientY: 23 * HOUR, button: 0, pointerId: 1 })
  await fireEvent.pointerMove(grid, { clientX: x, clientY: 24 * HOUR, pointerId: 1 })
  await fireEvent.pointerUp(grid, { clientX: x, clientY: 24 * HOUR, pointerId: 1 })
  await fireEvent.click(await screen.findByRole('button', { name: BOOK }))

  await waitFor(() => expect(calls.map(([cmd]) => cmd)).toContain('book_tracking'))
  const [, args] = calls.find(([cmd]) => cmd === 'book_tracking')!
  expect(args.booking).toMatchObject({
    start: '2026-12-14T23:00:00Z',
    end: '2026-12-15T00:00:00Z',
  })
})

test('an unchanged 23:30–00:30 manual seed does not book (#126 review)', async () => {
  vi.setSystemTime(new Date('2026-12-16T23:30:00Z'))
  const calls = serve({ tracker: ada, booked: manualBooked, lastUsed })
  render(WeekView, { zone: 'UTC' })

  await waitFor(() => expect(screen.getByRole('button', { name: 'Time tracking' })).toBeTruthy())
  await fireEvent.keyDown(window, { key: 'b' })
  const book = await screen.findByRole('button', { name: BOOK })
  expect((book as HTMLButtonElement).disabled).toBe(true)
  expect(calls.map(([cmd]) => cmd)).not.toContain('book_tracking')
})

test('b with a today Event selected preserves the repeated-hour instant (#126 review)', async () => {
  vi.setSystemTime(new Date('2026-11-01T06:30:00Z'))
  const calls = serve({
    tracker: ada,
    booked: manualBooked,
    lastUsed,
    occurrences: [timed('Standup', '2026-11-01T13:00:00Z', '2026-11-01T14:00:00Z')],
  })
  render(WeekView, { zone: 'America/New_York' })

  await screen.findByRole('article', { name: /Standup/ })
  await fireEvent.keyDown(window, { key: 'Tab' })
  await fireEvent.keyDown(window, { key: 'b' })
  await fireEvent.click(await screen.findByRole('button', { name: BOOK }))

  await waitFor(() => expect(calls.map(([cmd]) => cmd)).toContain('book_tracking'))
  const [, args] = calls.find(([cmd]) => cmd === 'book_tracking')!
  expect(args.booking).toMatchObject({
    start: '2026-11-01T06:30:00Z',
    end: '2026-11-01T07:30:00Z',
  })
})

test('a multi-day Event keeps its seeded end day when booked (#126 review)', async () => {
  const calls = serve({
    tracker: ada,
    occurrences: [timed('Retreat', '2026-12-18T09:00:00Z', '2026-12-21T10:00:00Z')],
    booked,
    suggestion: {
      choice: { customerId: 1, projectId: null, subprojectId: null, serviceId: 5, billable: true },
      customer: 'Acme',
      project: null,
      subproject: null,
      service: 'Meetings',
    },
  })
  render(WeekView, { zone: 'UTC' })

  await screen.findAllByRole('article', { name: /Retreat/ })
  await fireEvent.keyDown(window, { key: 'Tab' })
  await fireEvent.keyDown(window, { key: 'c' })
  await fireEvent.click(await screen.findByRole('button', { name: BOOK }))

  await waitFor(() => expect(calls.map(([cmd]) => cmd)).toContain('book_tracking'))
  const [, args] = calls.find(([cmd]) => cmd === 'book_tracking')!
  expect(args.booking).toMatchObject({
    start: '2026-12-18T09:00:00Z',
    end: '2026-12-21T10:00:00Z',
  })
})

test('dragging a second-pass fold entry keeps its pass (#126 review)', async () => {
  vi.setSystemTime(new Date('2026-10-21T10:00:00Z'))
  const fold = {
    ...mockups,
    id: 9,
    start: '2026-10-25T01:10:00Z',
    end: '2026-10-25T01:40:00Z',
    text: 'Fold move',
  }
  const calls = serve({ tracker: ada, entries: [fold], pickers: entryPickers })
  render(WeekView, { zone: 'Europe/Berlin' })

  const run = await screen.findByRole('button', { name: /Acme · Website/ })
  const grid = document.querySelector<HTMLElement>('.grid')!
  const HOUR = 60
  const WIDTH = 700
  grid.getBoundingClientRect = () => new DOMRect(0, 0, WIDTH, 24 * HOUR)
  const column = columns(weekDays('2026-10-21'), '2026-10-21')[6]
  const x = ((column.left + column.width * 0.82) / 100) * WIDTH
  const from = { clientX: x, clientY: 2.4167 * HOUR }
  const to = { clientX: x, clientY: 2.6667 * HOUR }
  await fireEvent.pointerDown(run, { ...from, button: 0, pointerId: 1 })
  await fireEvent.pointerMove(run, { ...to, pointerId: 1 })
  await fireEvent.pointerUp(run, { ...to, pointerId: 1 })

  await waitFor(() => expect(calls.map(([cmd]) => cmd)).toContain('update_time_entry'))
  const [, edit] = calls.find(([cmd]) => cmd === 'update_time_entry')!
  expect(edit.edit).toMatchObject({
    entryId: 9,
    start: '2026-10-25T01:25:00Z',
    end: '2026-10-25T01:55:00Z',
  })
})

test('a drag into the spring-forward gap previews where the drop books (#134 review)', async () => {
  vi.setSystemTime(new Date('2026-03-25T10:00:00Z'))
  // 01:00–01:30 CET on the Sunday clocks skip 02:00–03:00.
  const early = {
    ...mockups,
    id: 9,
    start: '2026-03-29T00:00:00Z',
    end: '2026-03-29T00:30:00Z',
    text: 'Gap move',
  }
  const calls = serve({ tracker: ada, entries: [early], pickers: entryPickers })
  render(WeekView, { zone: 'Europe/Berlin' })

  const run = await screen.findByRole('button', { name: /Gap move/ })
  const grid = document.querySelector<HTMLElement>('.grid')!
  const HOUR = 60
  const WIDTH = 700
  grid.getBoundingClientRect = () => new DOMRect(0, 0, WIDTH, 24 * HOUR)
  const column = columns(weekDays('2026-03-25'), '2026-03-25')[6]
  const x = ((column.left + column.width * 0.82) / 100) * WIDTH
  const from = { clientX: x, clientY: 1.25 * HOUR }
  // 02:30 on the wall does not exist that day: the drop books 03:30.
  const to = { clientX: x, clientY: 2.75 * HOUR }
  await fireEvent.pointerDown(run, { ...from, button: 0, pointerId: 1 })
  await fireEvent.pointerMove(run, { ...to, pointerId: 1 })
  const preview = await screen.findByTestId('entry-preview')
  expect(preview.textContent).toContain('03:30 – 04:00')
  await fireEvent.pointerUp(run, { ...to, pointerId: 1 })

  await waitFor(() => expect(calls.map(([cmd]) => cmd)).toContain('update_time_entry'))
  const [, edit] = calls.find(([cmd]) => cmd === 'update_time_entry')!
  expect(edit.edit).toMatchObject({ start: '2026-03-29T01:30:00Z', end: '2026-03-29T02:00:00Z' })
})

test('opening the editor during a pending drop shows the settled fields (#126 review)', async () => {
  let release!: () => void
  const gate = new Promise<void>((resolve) => (release = resolve))
  const calls = serve({ tracker: ada, entries: [mockups], pickers: entryPickers, updateGate: gate })
  render(WeekView, { zone: 'UTC' })

  const run = await screen.findByRole('button', { name: /Acme · Website/ })
  const from = await lanePoint(8.5)
  const to = await lanePoint(10)
  await fireEvent.pointerDown(run, { ...from, button: 0, pointerId: 1 })
  await fireEvent.pointerMove(run, { ...to, pointerId: 1 })
  await fireEvent.pointerUp(run, { ...to, pointerId: 1 })
  // The drop is still in flight; the trailing click is suppressed, and
  // the next click must wait for the drop to settle before opening.
  await fireEvent.click(run)
  await fireEvent.click(run)
  expect(screen.queryByRole('dialog', { name: 'Edit a Time entry in Clockodo' })).toBeNull()

  release()
  const dialog = await screen.findByRole('dialog', { name: 'Edit a Time entry in Clockodo' })
  await waitFor(() => expect(dialog.textContent).toContain('09:30–10:30'))
  expect(calls.map(([cmd]) => cmd)).toContain('update_time_entry')
})

test('with several services available the picker still lists them all (#127)', async () => {
  serve({
    tracker: ada,
    occurrences: [timed('Planning', '2026-12-14T10:00:00Z', '2026-12-14T11:00:00Z')],
    pickers: {
      customers: [{ id: 1, name: 'Acme', billableDefault: true, serviceAssignments: [] }],
      projects: [],
      subprojects: [],
      services: [
        { id: 5, name: 'Meetings' },
        { id: 6, name: 'Support' },
      ],
    },
  })
  render(WeekView, { zone: 'UTC' })

  await screen.findByRole('article', { name: /Planning/ })
  await fireEvent.keyDown(window, { key: 'Tab' })
  await fireEvent.keyDown(window, { key: 'c' })
  await fireEvent.click(await screen.findByRole('button', { name: 'Acme' }))
  await fireEvent.click(await screen.findByRole('button', { name: 'No project' }))
  // No preselection and no collapse: both services are offered to pick from.
  expect(await screen.findByRole('button', { name: 'Meetings' })).toBeTruthy()
  expect(screen.getByRole('button', { name: 'Support' })).toBeTruthy()
  expect(screen.queryByRole('button', { name: BOOK })).toBeNull()
  await fireEvent.click(screen.getByRole('button', { name: 'Support' }))
  await screen.findByRole('button', { name: BOOK })
})

test('a deselected remembered service is replaced by the singleton, keeping the remembered billable', async () => {
  const calls = serve({
    tracker: ada,
    occurrences: [timed('Planning', '2026-12-14T10:00:00Z', '2026-12-14T11:00:00Z')],
    suggestion: {
      choice: {
        customerId: 1,
        projectId: null,
        subprojectId: null,
        serviceId: 99,
        billable: false,
      },
      customer: 'Acme',
      project: null,
      subproject: null,
      service: 'Retired',
    },
  })
  render(WeekView, { zone: 'UTC' })

  await screen.findByRole('article', { name: /Planning/ })
  await fireEvent.keyDown(window, { key: 'Tab' })
  await fireEvent.keyDown(window, { key: 'c' })
  // The one remaining service is preselected under its own label, and the
  // remembered choice was not billable — that survives the replacement.
  expect(await screen.findByText('Only available service')).toBeTruthy()
  expect(screen.getByText('Meetings')).toBeTruthy()
  await fireEvent.click(await screen.findByRole('button', { name: BOOK }))

  await waitFor(() => expect(calls.map(([cmd]) => cmd)).toContain('book_tracking'))
  const args = calls.find(([cmd]) => cmd === 'book_tracking')?.[1] as {
    booking: { choice: { serviceId: number; billable: boolean } }
  }
  expect(args.booking.choice).toMatchObject({ serviceId: 5, billable: false })
})

test('a fully tracked Event looks like any other and still books, with the overlap warning (#569)', async () => {
  serve({
    tracker: ada,
    occurrences: [timed('Planning', '2026-12-14T10:00:00Z', '2026-12-14T11:00:00Z')],
    entries: [{ ...mockups, start: '2026-12-14T10:00:00Z', end: '2026-12-14T11:00:00Z' }],
    suggestion: {
      choice: { customerId: 1, projectId: null, subprojectId: null, serviceId: 5, billable: true },
      customer: 'Acme',
      project: null,
      subproject: null,
      service: 'Meetings',
    },
  })
  render(WeekView, { zone: 'UTC' })

  await screen.findByRole('button', { name: /Acme · Website/ })
  const card = screen.getByRole('article', { name: /Planning/ })
  expect(card.getAttribute('aria-label')).not.toContain('tracked')
  expect(card.textContent).not.toContain('✓')
  await fireEvent.keyDown(window, { key: 'Tab' })
  await fireEvent.keyDown(window, { key: 'c' })
  const dialog = await screen.findByRole('dialog', { name: 'Track in Clockodo' })
  expect(await within(dialog).findByText(/^Overlaps 1h of tracked time/)).toBeTruthy()
  // An entry with exactly the Event's span is a duplicate, not eaten (#616).
  expect(within(dialog).queryByRole('checkbox', { name: /covered/ })).toBeNull()
  expect(within(dialog).getByRole('button', { name: BOOK })).toHaveProperty('disabled', false)
})

const planned = timed('Planning', '2026-12-14T10:00:00Z', '2026-12-14T11:00:00Z')
test.each([
  ['private', { ...planned, class: 'private' }],
  ['confidential', { ...planned, class: 'confidential' }],
  ['All-day', { ...planned, allDay: true, start: '2026-12-14', end: '2026-12-15' }],
] as [string, OccurrenceView][])(
  'the %s Event never opens Track, by key or palette (#569)',
  async (_name, occurrence) => {
    serve({ tracker: ada, occurrences: [occurrence] })
    render(WeekView, { zone: 'UTC' })

    await screen.findByText('Planning')
    await fireEvent.keyDown(window, { key: 'Tab' })
    await fireEvent.keyDown(window, { key: 'c' })
    expect(screen.queryByRole('dialog')).toBeNull()
    await fireEvent.keyDown(window, { key: 'k', ctrlKey: true })
    await fireEvent.input(screen.getByRole('combobox'), { target: { value: 'track' } })
    expect(screen.queryByText(/Track “/)).toBeNull()
  },
)

test('an Event opened from a hidden Calendar offers booking too', async () => {
  const quiet = timed('Quiet', '2026-12-14T10:00:00Z', '2026-12-14T11:00:00Z')
  serve({ tracker: ada, hiddenOccurrences: [quiet] })
  render(WeekView, { zone: 'UTC' })
  await screen.findByRole('group', { name: 'Week view' })
  expect(screen.queryByRole('article', { name: /Quiet/ })).toBeNull()

  await core!.emit('openOccurrence', quiet.id)
  const popover = await screen.findByRole('dialog', { name: 'Quiet' })
  expect(within(popover).getByRole('button', { name: 'Track in Clockodo' })).toBeTruthy()
})

test.each([
  ['login', { ...ada, needsLogin: true }, /Clockodo needs login/],
  ['the edit lock', { ...ada, editLock: '2026-12-15' }, /before 2026-12-15 are locked/],
] as [string, TimeTrackerStatus, RegExp][])(
  'the Track dialog itself refuses for %s (#569)',
  async (_name, tracker, message) => {
    const calls = serve({
      tracker,
      occurrences: [timed('Planning', '2026-12-14T10:00:00Z', '2026-12-14T11:00:00Z')],
      pickers: {
        customers: [{ id: 1, name: 'Acme', billableDefault: true, serviceAssignments: [] }],
        projects: [],
        subprojects: [],
        services: [{ id: 5, name: 'Meetings' }],
      },
    })
    render(WeekView, { zone: 'UTC' })

    await screen.findByRole('article', { name: /Planning/ })
    await fireEvent.keyDown(window, { key: 'Tab' })
    await fireEvent.keyDown(window, { key: 'c' })
    const dialog = await screen.findByRole('dialog', { name: 'Track in Clockodo' })
    expect(within(dialog).getByRole('alert').textContent).toMatch(message)
    if (!tracker.needsLogin) {
      await fireEvent.click(await within(dialog).findByRole('button', { name: 'Acme' }))
      await fireEvent.click(await within(dialog).findByRole('button', { name: 'No project' }))
    }
    // An unfinished span changes nothing about either.
    await fireEvent.input(within(dialog).getByLabelText('End date'), {
      target: { value: '' },
    })
    expect(within(dialog).getByRole('alert').textContent).toMatch(message)
    expect(within(dialog).queryByText('Asking Clockodo…')).toBeNull()
    // Without a login Clockodo is not even asked, so the dialog offers a way out.
    const close = within(dialog).queryByRole('button', { name: 'Close' })
    expect(!!close).toBe(!!tracker.needsLogin)
    if (tracker.needsLogin) {
      await fireEvent.click(close!)
      expect(screen.queryByRole('dialog')).toBeNull()
      expect(calls.map(([cmd]) => cmd)).not.toContain('get_clockodo_booking_pickers')
    }
  },
)

test('an entry opened while login is needed asks Clockodo nothing', async () => {
  const calls = serve({ tracker: { ...ada, needsLogin: true }, entries: [mockups] })
  render(WeekView, { zone: 'UTC' })

  await fireEvent.click(await screen.findByRole('button', { name: /Acme · Website/ }))
  const dialog = await screen.findByRole('dialog', { name: 'Edit a Time entry in Clockodo' })
  expect(within(dialog).getByText(/Clockodo needs login/)).toBeTruthy()
  expect(within(dialog).getAllByRole('button', { name: 'Close' })).toHaveLength(1)
  const asked = calls.map(([cmd]) => cmd)
  expect(asked).not.toContain('get_clockodo_pickers')
  expect(asked).not.toContain('get_customer_booking_preferences')
})

test('a refused remembered booking can be moved off the locked day in place', async () => {
  serve({
    tracker: { ...ada, editLock: '2026-12-15' },
    occurrences: [timed('Planning', '2026-12-14T10:00:00Z', '2026-12-14T11:00:00Z')],
    pickers: entryPickers,
    suggestion: {
      choice: { customerId: 1, projectId: null, subprojectId: null, serviceId: 5, billable: true },
      customer: 'Acme',
      project: null,
      subproject: null,
      service: 'Meetings',
    },
  })
  render(WeekView, { zone: 'UTC' })

  await screen.findByRole('article', { name: /Planning/ })
  await fireEvent.keyDown(window, { key: 'Tab' })
  await fireEvent.keyDown(window, { key: 'c' })
  const dialog = await screen.findByRole('dialog', { name: 'Track in Clockodo' })
  const book = await within(dialog).findByRole('button', { name: BOOK })
  expect(book).toHaveProperty('disabled', true)
  const day = within(dialog).getByLabelText('Day')
  day.focus()
  await fireEvent.input(day, { target: { value: '2026-12-16' } })

  // The fields stay, and keep the focus, once the refusal is gone.
  expect(within(dialog).queryByRole('alert')).toBeNull()
  expect(document.activeElement).toBe(day)
  expect(day.isConnected).toBe(true)
  expect(book).toHaveProperty('disabled', false)
})

test('an entry moved onto a locked day is refused by the Track dialog (#569)', async () => {
  serve({
    tracker: { ...ada, editLock: '2026-12-14' },
    entries: [mockups],
    pickers: entryPickers,
  })
  render(WeekView, { zone: 'UTC' })

  await fireEvent.click(await screen.findByRole('button', { name: /Acme · Website/ }))
  const dialog = await screen.findByRole('dialog', { name: 'Edit a Time entry in Clockodo' })
  expect(within(dialog).queryByRole('alert')).toBeNull()
  await fireEvent.input(screen.getByLabelText('Day'), { target: { value: '2026-12-11' } })
  expect(within(dialog).getByRole('alert').textContent).toContain('before 2026-12-14 are locked')
  expect(within(dialog).getByRole('button', { name: /^Save/ })).toHaveProperty('disabled', true)
})

test('an Event still being created offers no Track (#569)', async () => {
  serve({ tracker: ada })
  render(WeekView, { zone: 'UTC' })
  await screen.findByRole('group', { name: 'Week view' })

  const from = await lanePoint(13)
  const to = { ...from, clientY: from.clientY + 60 }
  const grid = document.querySelector('.grid')!
  await fireEvent.pointerDown(grid, { ...from, button: 0, pointerId: 1 })
  await fireEvent.pointerMove(grid, { ...to, pointerId: 1 })
  await fireEvent.pointerUp(grid, { ...to, pointerId: 1 })
  const popover = await screen.findByRole('dialog', { name: 'New Event' })
  expect(within(popover).queryByRole('button', { name: 'Track in Clockodo' })).toBeNull()
  await fireEvent.keyDown(window, { key: 'c' })
  expect(screen.queryByRole('dialog', { name: 'Track in Clockodo' })).toBeNull()
})

test('booking from an Event sends its span, its Leading Category and an empty text (#569)', async () => {
  const calls = serve({
    tracker: ada,
    occurrences: [
      {
        ...timed('Planning', '2026-12-14T10:00:00Z', '2026-12-14T11:00:00Z'),
        description: 'Sprint goals',
        categories: ['Work', 'Internal'],
      },
    ],
    suggestion: {
      choice: { customerId: 1, projectId: null, subprojectId: null, serviceId: 5, billable: true },
      customer: 'Acme',
      project: null,
      subproject: null,
      service: 'Meetings',
    },
    booked,
  })
  render(WeekView, { zone: 'UTC' })

  await screen.findByRole('article', { name: /Planning/ })
  await fireEvent.keyDown(window, { key: 'Tab' })
  await fireEvent.keyDown(window, { key: 'c' })
  await fireEvent.click(await screen.findByRole('button', { name: BOOK }))

  await waitFor(() => expect(calls.map(([cmd]) => cmd)).toContain('book_tracking'))
  const sent = (name: string) => calls.find(([cmd]) => cmd === name)![1]
  expect(sent('get_tracking_suggestion')).toEqual({ category: 'Work' })
  expect(sent('book_tracking').booking).toEqual({
    category: 'Work',
    choice: { customerId: 1, projectId: null, subprojectId: null, serviceId: 5, billable: true },
    start: '2026-12-14T10:00:00Z',
    end: '2026-12-14T11:00:00Z',
    text: '',
    zone: 'UTC',
    covered: [],
  })
})

test('an uncategorised public Event is booked without a mapping (ADR 0020)', async () => {
  const calls = serve({
    tracker: ada,
    occurrences: [
      {
        ...timed('Planning', '2026-12-14T10:00:00Z', '2026-12-14T11:00:00Z'),
        categories: [],
      },
    ],
  })
  render(WeekView, { zone: 'UTC' })

  await screen.findByRole('article', { name: /Planning/ })
  await fireEvent.keyDown(window, { key: 'Tab' })
  await fireEvent.keyDown(window, { key: 'c' })
  await screen.findByRole('dialog', { name: 'Track in Clockodo' })
  // No Category, so no mapping to suggest.
  expect(calls.map(([cmd]) => cmd)).not.toContain('get_tracking_suggestion')
})

test('booking from an Event starts with an empty text and names no title (ADR 0024)', async () => {
  serve({
    tracker: ada,
    occurrences: [
      {
        ...timed('Planning', '2026-12-14T10:00:00Z', '2026-12-14T11:00:00Z'),
        description: 'Sprint goals\nand risks',
      },
    ],
    // Held, so the dialog stays on its first step with the text field.
    pickersGate: new Promise<void>(() => {}),
  })
  render(WeekView, { zone: 'UTC' })

  await screen.findByRole('article', { name: /Planning/ })
  await fireEvent.keyDown(window, { key: 'Tab' })
  await fireEvent.keyDown(window, { key: 'c' })
  await screen.findByRole('dialog', { name: 'Track in Clockodo' })
  expect(await screen.findByRole('textbox', { name: 'Description' })).toHaveProperty('value', '')
  expect(screen.getByRole('dialog', { name: 'Track in Clockodo' }).textContent).not.toMatch(
    /Planning|Sprint/,
  )
})

test('a booking dialog closed by a refresh hands focus to the view switch', async () => {
  const planning = timed('Planning', '2026-12-14T10:00:00Z', '2026-12-14T11:00:00Z')
  const occurrences = [planning]
  serve({ tracker: ada, occurrences })
  render(WeekView, { zone: 'UTC' })

  await screen.findByRole('article', { name: /Planning/ })
  await fireEvent.keyDown(window, { key: 'Tab' })
  await fireEvent.keyDown(window, { key: 'c' })
  const dialog = await screen.findByRole('dialog', { name: 'Track in Clockodo' })
  await waitFor(() => expect(dialog.contains(document.activeElement)).toBe(true))

  occurrences.splice(0, 1, { ...planning, class: 'private' })
  await core!.emit('calendarChanged', null)

  await waitFor(() =>
    expect(screen.queryByRole('dialog', { name: 'Track in Clockodo' })).toBeNull(),
  )
  const modes = screen.getByRole('group', { name: 'Week view' })
  await waitFor(() =>
    expect(document.activeElement).toBe(within(modes).getByRole('button', { pressed: true })),
  )
})

test('an open Event that turns private loses its Track action on refresh', async () => {
  const planning = timed('Planning', '2026-12-14T10:00:00Z', '2026-12-14T11:00:00Z')
  const occurrences = [planning]
  serve({ tracker: ada, occurrences })
  render(WeekView, { zone: 'UTC' })

  await screen.findByRole('article', { name: /Planning/ })
  await fireEvent.keyDown(window, { key: 'Tab' })
  await fireEvent.keyDown(window, { key: 'Enter' })
  const popover = await screen.findByRole('dialog', { name: 'Planning' })
  expect(within(popover).getByRole('button', { name: 'Track in Clockodo' })).toBeTruthy()

  occurrences.splice(0, 1, { ...planning, class: 'private' })
  await core!.emit('calendarChanged', null)

  await waitFor(() =>
    expect(within(popover).queryByRole('button', { name: 'Track in Clockodo' })).toBeNull(),
  )
  // The class picker follows the new class too, not the loaded one.
  expect(within(popover).getByRole('combobox', { name: 'Class' }).textContent).toContain('Private')
})

test('an unconfirmed booking keeps the confirm line and can’t be booked again from it', async () => {
  serve({
    tracker: ada,
    occurrences: [timed('Planning', '2026-12-14T10:00:00Z', '2026-12-14T11:00:00Z')],
    suggestion: {
      choice: { customerId: 1, projectId: null, subprojectId: null, serviceId: 5, billable: true },
      customer: 'Acme',
      project: null,
      subproject: null,
      service: 'Meetings',
    },
    bookError: { kind: 'bookingUncertain', message: 'Clockodo did not answer' },
  })
  render(WeekView, { zone: 'UTC' })

  await screen.findByRole('article', { name: /Planning/ })
  await fireEvent.keyDown(window, { key: 'Tab' })
  await fireEvent.keyDown(window, { key: 'c' })
  await fireEvent.click(await screen.findByRole('button', { name: BOOK }))

  expect((await screen.findByRole('alert')).textContent).toContain('Clockodo did not answer')
  expect(screen.getByText(/Mapping from Category Work/)).toBeTruthy()
  expect(screen.getByRole('button', { name: BOOK })).toHaveProperty('disabled', true)
})

test('c in the popover tracks from the read-only details, and is only a letter in the edit form', async () => {
  const invite = {
    ...timed('Invite', '2026-12-14T10:00:00Z', '2026-12-14T11:00:00Z'),
    isInvitation: true,
    readOnly: true,
  }
  const planning = timed('Planning', '2026-12-15T10:00:00Z', '2026-12-15T11:00:00Z')
  const calls = serve({ tracker: ada, occurrences: [invite, planning] })
  render(WeekView, { zone: 'UTC' })

  // The edit form: c is typed into the title, never a booking.
  await screen.findByRole('article', { name: /Planning/ })
  await fireEvent.keyDown(window, { key: 'Tab' })
  await fireEvent.keyDown(window, { key: 'Tab' })
  await fireEvent.keyDown(window, { key: 'Enter' })
  const title = await screen.findByLabelText('Title')
  await fireEvent.keyDown(title, { key: 'c' })
  // No c hint on the form's button: c can't reach it there.
  expect(
    within(screen.getByRole('button', { name: 'Track in Clockodo' })).queryByText('c'),
  ).toBeNull()
  expect(screen.queryByRole('dialog', { name: /in Clockodo/ })).toBeNull()
  expect(calls.map(([cmd]) => cmd)).not.toContain('get_clockodo_pickers')
  await fireEvent.keyDown(title, { key: 'Escape' })

  // The read-only details: c books, as in the week.
  await fireEvent.keyDown(window, { key: 'Tab' })
  await fireEvent.keyDown(window, { key: 'Enter' })
  const details = await screen.findByRole('dialog', { name: 'Invite' })
  await fireEvent.keyDown(within(details).getByRole('document'), { key: 'c' })
  expect(await screen.findByRole('dialog', { name: 'Track in Clockodo' })).toBeTruthy()
  expect(screen.queryByRole('dialog', { name: 'Invite' })).toBeNull()
})

// Opening the dialog immediately (#243): local data first, Clockodo's
// answers fill in as they arrive, and later opens reuse them.

test('tracking an Event opens with its span before Clockodo answers (#243)', async () => {
  let release!: () => void
  const planning = timed('Planning', '2026-12-14T10:00:00Z', '2026-12-14T11:00:00Z')
  serve({
    tracker: ada,
    occurrences: [planning],
    pickersGate: new Promise<void>((resolve) => (release = resolve)),
  })
  render(WeekView, { zone: 'UTC' })

  await screen.findByRole('article', { name: /Planning/ })
  await fireEvent.keyDown(window, { key: 'Tab' })
  await fireEvent.keyDown(window, { key: 'c' })
  const dialog = await screen.findByRole('dialog', { name: 'Track in Clockodo' })
  // Known at once: the Event's span.
  expect(dialog.textContent).toContain('10:00')
  expect(dialog.textContent).toContain('11:00')

  release()
  expect(await screen.findByRole('button', { name: 'Acme' })).toBeTruthy()
})

test('a manual Time entry is editable before the picker answers (#243)', async () => {
  let release!: () => void
  serve({
    tracker: ada,
    lastUsed,
    pickersGate: new Promise<void>((resolve) => (release = resolve)),
  })
  render(WeekView, { zone: 'UTC' })

  await waitFor(() => expect(screen.getByRole('button', { name: 'Time tracking' })).toBeTruthy())
  await fireEvent.keyDown(window, { key: 'b' })
  // The clicked span and the description are there before the lists.
  await screen.findByRole('textbox', { name: 'Description' })
  expect(screen.getByRole('button', { name: /^Start/ })).toBeTruthy()
  expect(screen.getByRole('button', { name: /^End/ })).toBeTruthy()

  release()
  await waitFor(() => expect(screen.getByRole('dialog').textContent).toContain('Acme'))
  expect(screen.getByRole('button', { name: BOOK })).toHaveProperty('disabled', false)
})

test('editing a Time entry shows its fields and choice before Clockodo answers (#243)', async () => {
  let release!: () => void
  const calls = serve({
    tracker: ada,
    entries: [mockups],
    pickers: entryPickers,
    pickersGate: new Promise<void>((resolve) => (release = resolve)),
  })
  render(WeekView, { zone: 'UTC' })

  await fireEvent.click(await screen.findByRole('button', { name: /Acme · Website/ }))
  const dialog = await screen.findByRole('dialog', { name: 'Edit a Time entry in Clockodo' })
  expect(dialog.textContent).toContain('Acme')
  expect(dialog.textContent).toContain('Website')
  expect(dialog.textContent).toContain('Design')
  expect(dialog.textContent).toContain('08:00–09:00')
  expect(screen.getByRole('textbox', { name: 'Description' })).toHaveProperty('value', 'Mockups')
  // The known fields stay editable while the lists are pending.
  expect(screen.getByRole('button', { name: /^Start/ })).toBeTruthy()
  expect(screen.getByRole('button', { name: /^End/ })).toBeTruthy()
  // The write waits for the fresh lists: a choice they have not validated
  // yet is never bookable (#243).
  expect(screen.queryByRole('button', { name: /^Save/ })).toBeNull()

  release()
  await waitFor(() => expect(calls.some(([cmd]) => cmd === 'get_clockodo_pickers')).toBe(true))
  expect(await screen.findByRole('button', { name: /^Save/ })).toHaveProperty('disabled', false)
})

test('copying a Time entry shows its fields and choice before Clockodo answers (#243)', async () => {
  let release!: () => void
  serve({
    tracker: ada,
    entries: [mockups],
    pickers: entryPickers,
    pickersGate: new Promise<void>((resolve) => (release = resolve)),
  })
  render(WeekView, { zone: 'UTC' })

  const run = await screen.findByRole('button', { name: /Acme · Website/ })
  const from = await lanePoint(8.5)
  const to = await lanePoint(12)
  await fireEvent.pointerDown(run, { ...from, button: 0, pointerId: 1 })
  await fireEvent.pointerMove(run, { ...to, pointerId: 1 })
  await fireEvent.pointerUp(run, { ...to, ctrlKey: true, shiftKey: true, pointerId: 1 })

  const dialog = await screen.findByRole('dialog', { name: 'Copy a Time entry in Clockodo' })
  expect(dialog.textContent).toContain('Acme')
  expect(dialog.textContent).toContain('11:30–12:30')
  const description = await screen.findByRole('textbox', { name: 'Description' })
  expect(description).toHaveProperty('value', 'Mockups')
  release()
  expect(await screen.findByRole('button', { name: BOOK })).toBeTruthy()
})

test('a second open reuses the picker and preference answers (#243)', async () => {
  const calls = serve({ tracker: ada, lastUsed })
  render(WeekView, { zone: 'UTC' })

  await waitFor(() => expect(screen.getByRole('button', { name: 'Time tracking' })).toBeTruthy())
  await fireEvent.keyDown(window, { key: 'b' })
  await screen.findByRole('button', { name: BOOK })
  await fireEvent.keyDown(document.querySelector('.track')!, { key: 'Escape' })
  await waitFor(() => expect(screen.queryByRole('dialog')).toBeNull())

  await fireEvent.keyDown(window, { key: 'b' })
  await screen.findByRole('button', { name: BOOK })
  // The cached answer is shown at once, not just reused silently.
  expect(screen.getByRole('dialog').textContent).toContain('Acme')

  expect(calls.filter(([cmd]) => cmd.includes('pickers'))).toHaveLength(1)
  expect(calls.filter(([cmd]) => cmd === 'get_customer_booking_preferences')).toHaveLength(1)
})

test('a successful booking drops the cached choices (#243)', async () => {
  const calls = serve({ tracker: ada, lastUsed, booked: manualBooked })
  render(WeekView, { zone: 'UTC' })

  await waitFor(() => expect(screen.getByRole('button', { name: 'Time tracking' })).toBeTruthy())
  await fireEvent.keyDown(window, { key: 'b' })
  await fireEvent.click(await screen.findByRole('button', { name: BOOK }))
  await waitFor(() => expect(calls.map(([cmd]) => cmd)).toContain('book_tracking'))
  await waitFor(() => expect(screen.queryByRole('dialog')).toBeNull())

  await fireEvent.keyDown(window, { key: 'b' })
  await screen.findByRole('button', { name: BOOK })
  expect(calls.filter(([cmd]) => cmd.includes('pickers'))).toHaveLength(2)
  expect(calls.filter(([cmd]) => cmd === 'get_customer_booking_preferences')).toHaveLength(2)
})

test('clockodoChanged drops the cached choices (#243)', async () => {
  const calls = serve({ tracker: ada, lastUsed })
  render(WeekView, { zone: 'UTC' })

  await waitFor(() => expect(screen.getByRole('button', { name: 'Time tracking' })).toBeTruthy())
  await fireEvent.keyDown(window, { key: 'b' })
  await screen.findByRole('button', { name: BOOK })
  await fireEvent.keyDown(document.querySelector('.track')!, { key: 'Escape' })
  await waitFor(() => expect(screen.queryByRole('dialog')).toBeNull())

  await core!.emit('clockodoChanged', null)
  await fireEvent.keyDown(window, { key: 'b' })
  await screen.findByRole('button', { name: BOOK })
  expect(calls.filter(([cmd]) => cmd.includes('pickers'))).toHaveLength(2)
})

test('a failed picker read keeps the dialog usable and retries on request (#243)', async () => {
  const served: Served = {
    tracker: ada,
    lastUsed,
    pickersError: { kind: 'internal', message: 'Clockodo unreachable' },
  }
  const calls = serve(served)
  render(WeekView, { zone: 'UTC' })

  await waitFor(() => expect(screen.getByRole('button', { name: 'Time tracking' })).toBeTruthy())
  await fireEvent.keyDown(window, { key: 'b' })
  await screen.findByRole('textbox', { name: 'Description' })
  expect((await screen.findByRole('alert')).textContent).toContain('Clockodo unreachable')
  // The known fields stay editable; nothing spins or empties.
  expect(screen.getByRole('button', { name: /^Start/ })).toBeTruthy()
  expect(screen.getByRole('button', { name: 'Close' })).toBeTruthy()

  served.pickersError = undefined
  await fireEvent.click(screen.getByRole('button', { name: 'Retry' }))
  await waitFor(() => expect(screen.getByRole('dialog').textContent).toContain('Acme'))

  // The retried answer is cached: closing and reopening reads nothing new.
  await fireEvent.keyDown(document.querySelector('.track')!, { key: 'Escape' })
  await waitFor(() => expect(screen.queryByRole('dialog')).toBeNull())
  await fireEvent.keyDown(window, { key: 'b' })
  await waitFor(() => expect(screen.getByRole('dialog').textContent).toContain('Acme'))
  expect(calls.filter(([cmd]) => cmd.includes('pickers'))).toHaveLength(2)
})

test('a stale mapping re-reads the lists and falls back to the Service step (#243)', async () => {
  const served: Served = {
    tracker: ada,
    lastUsed,
    bookError: { kind: 'staleMapping', message: 'Clockodo no longer offers that Service' },
  }
  serve(served)
  render(WeekView, { zone: 'UTC' })

  await waitFor(() => expect(screen.getByRole('button', { name: 'Time tracking' })).toBeTruthy())
  await fireEvent.keyDown(window, { key: 'b' })
  await screen.findByRole('button', { name: BOOK })
  // The fresh lists no longer offer the remembered Service, nor a
  // singleton to replace it: the stepper goes back to the Service step.
  served.pickers = {
    customers: [{ id: 1, name: 'Acme', billableDefault: true, serviceAssignments: [] }],
    projects: [],
    subprojects: [],
    services: [
      { id: 6, name: 'Development' },
      { id: 7, name: 'Support' },
    ],
  }
  await fireEvent.click(screen.getByRole('button', { name: BOOK }))

  expect((await screen.findByRole('alert')).textContent).toContain('no longer offers')
  expect(await screen.findByRole('textbox', { name: 'Search service' })).toBeTruthy()
})

test('the full and booking picker lists are cached separately (#243)', async () => {
  const calls = serve({ tracker: ada, entries: [mockups], pickers: entryPickers, lastUsed })
  render(WeekView, { zone: 'UTC' })
  const reads = (cmd: string) => calls.filter(([each]) => each === cmd).length

  // The editor reads the full list.
  await fireEvent.click(await screen.findByRole('button', { name: /Acme · Website/ }))
  await screen.findByRole('button', { name: /^Save/ })
  await fireEvent.keyDown(document.querySelector('.track')!, { key: 'Escape' })
  await waitFor(() => expect(screen.queryByRole('dialog')).toBeNull())
  expect(reads('get_clockodo_pickers')).toBe(1)
  expect(reads('get_clockodo_booking_pickers')).toBe(0)

  // A new booking reads the booking list, never reconstructing it.
  await fireEvent.keyDown(window, { key: 'b' })
  await waitFor(() => expect(screen.getByRole('dialog').textContent).toContain('Acme'))
  expect(reads('get_clockodo_booking_pickers')).toBe(1)
  expect(reads('get_clockodo_pickers')).toBe(1)

  // Each kind reuses its own answer.
  await fireEvent.keyDown(document.querySelector('.track')!, { key: 'Escape' })
  await waitFor(() => expect(screen.queryByRole('dialog')).toBeNull())
  await fireEvent.click(screen.getByRole('button', { name: /Acme · Website/ }))
  await screen.findByRole('button', { name: /^Save/ })
  expect(reads('get_clockodo_pickers')).toBe(1)
  expect(reads('get_clockodo_booking_pickers')).toBe(1)
})

test('a late picker answer does not undo an Alt-B billable change (#243)', async () => {
  let release!: () => void
  const calls = serve({
    tracker: ada,
    lastUsed,
    booked: manualBooked,
    pickersGate: new Promise<void>((resolve) => (release = resolve)),
  })
  render(WeekView, { zone: 'UTC' })

  await waitFor(() => expect(screen.getByRole('button', { name: 'Time tracking' })).toBeTruthy())
  await fireEvent.keyDown(window, { key: 'b' })
  await screen.findByRole('textbox', { name: 'Description' })
  // lastUsed is billable; the user turns it off before the lists arrive.
  await fireEvent.keyDown(document.querySelector('.track')!, { key: 'b', altKey: true })
  release()
  await fireEvent.click(await screen.findByRole('button', { name: BOOK }))

  await waitFor(() => expect(calls.map(([cmd]) => cmd)).toContain('book_tracking'))
  const args = calls.find(([cmd]) => cmd === 'book_tracking')?.[1] as {
    booking: { choice: { billable: boolean } }
  }
  expect(args.booking.choice.billable).toBe(false)
})

test('a deletion drops the cached choices (#243)', async () => {
  const calls = serve({ tracker: ada, entries: [mockups, review], pickers: entryPickers })
  render(WeekView, { zone: 'UTC' })

  await fireEvent.click(await screen.findByRole('button', { name: /Mockups/ }))
  await fireEvent.click(await screen.findByRole('button', { name: 'Delete' }))
  await waitFor(() => expect(screen.queryByRole('button', { name: /Mockups/ })).toBeNull())
  // The editor closed with the deletion: opening another entry reads again.
  await fireEvent.click(await screen.findByRole('button', { name: /Review/ }))
  await screen.findByRole('button', { name: /^Save/ })
  expect(calls.filter(([cmd]) => cmd === 'get_clockodo_pickers')).toHaveLength(2)
})

test('a picker success does not hide the Retry for a failed preference read (#243)', async () => {
  let release!: () => void
  serve({
    tracker: ada,
    lastUsed,
    preferencesError: { kind: 'internal', message: 'preference boom' },
    pickersGate: new Promise<void>((resolve) => (release = resolve)),
  })
  render(WeekView, { zone: 'UTC' })

  await waitFor(() => expect(screen.getByRole('button', { name: 'Time tracking' })).toBeTruthy())
  await fireEvent.keyDown(window, { key: 'b' })
  expect((await screen.findByRole('alert')).textContent).toContain('preference boom')
  // The picker answers later: its success must not clear the other failure.
  release()
  await waitFor(() => expect(screen.getByRole('dialog').textContent).toContain('Acme'))
  expect(screen.getByRole('button', { name: 'Retry' })).toBeTruthy()
})

test('a late singleton preselection does not undo an Alt-B billable change (#243)', async () => {
  let release!: () => void
  const calls = serve({
    tracker: ada,
    lastUsed: { ...lastUsed, serviceId: 99 },
    booked: manualBooked,
    pickersGate: new Promise<void>((resolve) => (release = resolve)),
  })
  render(WeekView, { zone: 'UTC' })

  await waitFor(() => expect(screen.getByRole('button', { name: 'Time tracking' })).toBeTruthy())
  await fireEvent.keyDown(window, { key: 'b' })
  await screen.findByRole('textbox', { name: 'Description' })
  await fireEvent.keyDown(document.querySelector('.track')!, { key: 'b', altKey: true })
  release()
  // The remembered service vanished; the one remaining service is preselected.
  await screen.findByText('Only available service')
  await fireEvent.click(await screen.findByRole('button', { name: BOOK }))

  await waitFor(() => expect(calls.map(([cmd]) => cmd)).toContain('book_tracking'))
  const args = calls.find(([cmd]) => cmd === 'book_tracking')?.[1] as {
    booking: { choice: { billable: boolean } }
  }
  expect(args.booking.choice.billable).toBe(false)
})

test('simultaneous list failures are both shown (#243)', async () => {
  serve({
    tracker: ada,
    lastUsed,
    pickersError: { kind: 'internal', message: 'pickers boom' },
    preferencesError: { kind: 'internal', message: 'prefs boom' },
  })
  render(WeekView, { zone: 'UTC' })

  await waitFor(() => expect(screen.getByRole('button', { name: 'Time tracking' })).toBeTruthy())
  await fireEvent.keyDown(window, { key: 'b' })
  await waitFor(() => {
    const alerts = screen
      .getAllByRole('alert')
      .map((one) => one.textContent)
      .join(' ')
    expect(alerts).toContain('pickers boom')
    expect(alerts).toContain('prefs boom')
  })
})

test('a late Tracking suggestion keeps the stepper the user is in (#243)', async () => {
  let release!: () => void
  serve({
    tracker: ada,
    occurrences: [timed('Planning', '2026-12-14T10:00:00Z', '2026-12-14T11:00:00Z')],
    suggestionGate: new Promise<void>((resolve) => (release = resolve)),
    suggestion: {
      choice: lastUsed,
      customer: 'Acme',
      project: null,
      subproject: null,
      service: 'Meetings',
    },
  })
  render(WeekView, { zone: 'UTC' })

  await screen.findByRole('article', { name: /Planning/ })
  await fireEvent.keyDown(window, { key: 'Tab' })
  await fireEvent.keyDown(window, { key: 'c' })
  await fireEvent.click(await screen.findByRole('button', { name: 'Acme' }))
  await fireEvent.click(await screen.findByRole('button', { name: 'No project' }))
  // The singleton service collapses the last step: the stepper's confirm
  // shows the editable time fields.
  expect(await screen.findByRole('button', { name: /^Start/ })).toBeTruthy()

  release()
  await screen.findByText(/Mapping from Category Work/)
  // The late suggestion does not switch to the one-line confirm.
  expect(screen.getByRole('button', { name: /^Start/ })).toBeTruthy()
})

test('saved Customer defaults apply when preferences arrive after the pick (#243)', async () => {
  let release!: () => void
  serve({
    tracker: ada,
    occurrences: [timed('Planning', '2026-12-14T10:00:00Z', '2026-12-14T11:00:00Z')],
    preferencesGate: new Promise<void>((resolve) => (release = resolve)),
    preferences: [
      {
        customerId: 1,
        customer: 'Acme',
        projectDefaultSet: true,
        projectId: 10,
        project: 'tca',
        serviceId: 6,
        service: 'Development',
        hiddenFromPicker: false,
      },
    ],
    pickers: {
      customers: [{ id: 1, name: 'Acme', billableDefault: true, serviceAssignments: [] }],
      projects: [
        { id: 10, customerId: 1, name: 'tca', billableDefault: true, serviceAssignments: [] },
      ],
      subprojects: [],
      services: [
        { id: 5, name: 'Meetings' },
        { id: 6, name: 'Development' },
      ],
    },
  })
  render(WeekView, { zone: 'UTC' })

  await screen.findByRole('article', { name: /Planning/ })
  await fireEvent.keyDown(window, { key: 'Tab' })
  await fireEvent.keyDown(window, { key: 'c' })
  await fireEvent.click(await screen.findByRole('button', { name: 'Acme' }))
  release()

  expect(await screen.findByText('Development')).toBeTruthy()
  expect(await screen.findByRole('button', { name: BOOK })).toBeTruthy()
})

test('a lane drop drops the cached choices (#243)', async () => {
  const calls = serve({ tracker: ada, entries: [mockups], pickers: entryPickers })
  render(WeekView, { zone: 'UTC' })

  // Warm the editor's full list, then close it.
  const run = await screen.findByRole('button', { name: /Acme · Website/ })
  await fireEvent.click(run)
  await screen.findByRole('button', { name: /^Save/ })
  await fireEvent.keyDown(document.querySelector('.track')!, { key: 'Escape' })
  await waitFor(() => expect(screen.queryByRole('dialog')).toBeNull())
  expect(calls.filter(([cmd]) => cmd === 'get_clockodo_pickers')).toHaveLength(1)

  // A drop is an edit too.
  const from = await lanePoint(8.5)
  const to = await lanePoint(10)
  await fireEvent.pointerDown(run, { ...from, button: 0, pointerId: 1 })
  await fireEvent.pointerMove(run, { ...to, pointerId: 1 })
  await fireEvent.pointerUp(run, { ...to, pointerId: 1 })
  await waitFor(() => expect(calls.map(([cmd]) => cmd)).toContain('update_time_entry'))

  // Reopening reads again instead of reusing the pre-drop answer.
  const reopened = await screen.findByRole('button', { name: /Acme · Website/ })
  await fireEvent.click(reopened)
  await fireEvent.click(reopened)
  await screen.findByRole('button', { name: /^Save/ })
  expect(calls.filter(([cmd]) => cmd === 'get_clockodo_pickers')).toHaveLength(2)
})

test('the Time entry text checks with the model only when its AI button is pressed (#339)', async () => {
  const calls = serve({
    tracker: ada,
    entries: [mockups],
    pickers: entryPickers,
    spellModel: true,
    spellAnswer: () => [{ start: 0, end: 7, replacement: 'Meeting' }],
  })
  render(WeekView, { zone: 'UTC' })

  // Copying shows the text field in its confirm step, unlike a plain edit.
  const run = await screen.findByRole('button', { name: /Acme · Website/ })
  const from = await lanePoint(8.5)
  const to = await lanePoint(12)
  await fireEvent.pointerDown(run, { ...from, button: 0, pointerId: 1 })
  await fireEvent.pointerMove(run, { ...to, pointerId: 1 })
  await fireEvent.pointerUp(run, { ...to, ctrlKey: true, shiftKey: true, pointerId: 1 })
  const dialog = await screen.findByRole('dialog', { name: 'Copy a Time entry in Clockodo' })
  const description = (await within(dialog).findByRole('textbox', {
    name: 'Description',
  })) as HTMLInputElement
  // Typing alone never asks the model. The fake clock runs past the old
  // debounce, so a reintroduced one would show.
  vi.useFakeTimers({ toFake: ['setTimeout', 'clearTimeout'] })
  await fireEvent.input(description, { target: { value: 'Meating' } })
  await vi.advanceTimersByTimeAsync(1_000)
  expect(calls.filter(([cmd]) => cmd === 'check_spelling')).toEqual([])
  vi.useRealTimers()

  const field = description.closest('.spell-field') as HTMLElement
  const button = await within(field).findByRole('button', {
    name: 'Check Description spelling with AI',
  })
  await fireEvent.click(button)
  await waitFor(() =>
    expect(calls.filter(([cmd]) => cmd === 'check_spelling')).toEqual([
      ['check_spelling', { text: 'Meating' }],
    ]),
  )

  await fireEvent.click(description)
  const menu = field.querySelector('.spell-menu') as HTMLElement
  await fireEvent.click(await within(menu).findByRole('option', { name: 'Meeting' }))
  expect(description.value).toBe('Meeting')
})

/** Two levels below the Customer, so every step of the stepper shows. */
const deepLists = {
  customers: [acme, globex],
  projects: [{ id: 10, customerId: 1, name: 'tca', billableDefault: true, serviceAssignments: [] }],
  subprojects: [
    { id: 20, projectId: 10, name: 'Phase 2', billableDefault: false, serviceAssignments: [] },
  ],
  services: [...meetings, { id: 6, name: 'Development' }],
}

const inTrack = () => within(document.querySelector<HTMLElement>('.track')!)

async function openManualBooking() {
  await waitFor(() => expect(screen.getByRole('button', { name: 'Time tracking' })).toBeTruthy())
  await fireEvent.keyDown(window, { key: 'b' })
  await screen.findByRole('textbox', { name: 'Search customer' })
}

async function pickEveryStep() {
  for (const name of ['Acme', 'tca', 'Phase 2', 'Development'])
    await fireEvent.click(await inTrack().findByRole('button', { name }))
  await inTrack().findByRole('button', { name: BOOK })
}

test('a booking picked down to the Subproject sends every level', async () => {
  const calls = serve({ tracker: ada, booked, pickers: deepLists })
  render(WeekView, { zone: 'UTC' })
  await openManualBooking()
  await pickEveryStep()

  await fireEvent.click(inTrack().getByRole('button', { name: BOOK }))
  await waitFor(() => expect(calls.map(([cmd]) => cmd)).toContain('book_tracking'))
  const [, args] = calls.find(([cmd]) => cmd === 'book_tracking')!
  // Billable follows the lowest level that says so.
  expect(args.booking).toMatchObject({
    choice: { customerId: 1, projectId: 10, subprojectId: 20, serviceId: 6, billable: false },
  })
})

test.each([
  ['Customer', { ...deepLists, customers: [globex] }, 'customer'],
  ['Project', { ...deepLists, projects: [], subprojects: [] }, 'project'],
  ['Subproject', { ...deepLists, subprojects: [] }, 'service'],
  ['Service', { ...deepLists, services: [...meetings, { id: 7, name: 'Support' }] }, 'service'],
])('a picked %s Clockodo no longer offers goes back to its step', async (_, fresh, step) => {
  const served: Served = {
    tracker: ada,
    pickers: deepLists,
    bookError: { kind: 'staleMapping', message: 'Clockodo no longer offers this' },
  }
  serve(served)
  render(WeekView, { zone: 'UTC' })
  await openManualBooking()
  await pickEveryStep()

  served.pickers = fresh
  await fireEvent.click(inTrack().getByRole('button', { name: BOOK }))
  expect(await screen.findByRole('textbox', { name: `Search ${step}` })).toBeTruthy()
  expect(screen.getByRole('alert').textContent).toContain('no longer offers')
  expect(inTrack().queryByRole('button', { name: BOOK })).toBeNull()
})

test('Enter takes the first match and Backspace goes back a step', async () => {
  serve({ tracker: ada, pickers: deepLists })
  render(WeekView, { zone: 'UTC' })
  await openManualBooking()

  const customer = screen.getByRole('textbox', { name: 'Search customer' })
  await fireEvent.input(customer, { target: { value: 'ac' } })
  await fireEvent.keyDown(customer, { key: 'Enter' })
  const project = await screen.findByRole('textbox', { name: 'Search project' })
  // Backspace edits a typed search first.
  await fireEvent.input(project, { target: { value: 'x' } })
  await fireEvent.keyDown(project, { key: 'Backspace' })
  expect(screen.getByRole('textbox', { name: 'Search project' })).toBeTruthy()
  await fireEvent.input(project, { target: { value: '' } })
  await fireEvent.keyDown(project, { key: 'Backspace' })
  expect(await screen.findByRole('textbox', { name: 'Search customer' })).toBeTruthy()
})

test('a saved Project or Service that is gone is named and has to be picked', async () => {
  const defaults = { ...hiddenAcme, hiddenFromPicker: false, projectDefaultSet: true }
  serve({
    tracker: ada,
    pickers: deepLists,
    preferences: [
      { ...defaults, projectId: 99, project: 'Old site' },
      {
        ...defaults,
        customerId: 2,
        customer: 'Globex',
        projectId: null,
        serviceId: 99,
        service: 'Typing',
      },
    ],
  })
  render(WeekView, { zone: 'UTC' })
  await openManualBooking()
  await fireEvent.click(inTrack().getByRole('button', { name: 'Acme' }))
  expect(await screen.findByText(/Saved Project Old site is unavailable/)).toBeTruthy()
  expect(screen.getByRole('textbox', { name: 'Search project' })).toBeTruthy()

  // Globex is saved with no Project, so only its Service is left to pick.
  await fireEvent.click(inTrack().getByRole('button', { name: 'Acme' }))
  await fireEvent.click(await inTrack().findByRole('button', { name: 'Globex' }))
  expect(await screen.findByText(/Saved Service Typing is unavailable/)).toBeTruthy()
  expect(screen.queryByText(/Old site/)).toBeNull()
  expect(screen.getByRole('textbox', { name: 'Search service' })).toBeTruthy()
})

test('a choice without any Service says to assign one in Clockodo', async () => {
  serve({ tracker: ada, pickers: { ...deepLists, services: [] } })
  render(WeekView, { zone: 'UTC' })
  await openManualBooking()
  await fireEvent.click(inTrack().getByRole('button', { name: 'Globex' }))
  await fireEvent.click(await inTrack().findByRole('button', { name: 'No project' }))
  expect(await screen.findByText(/No service is available for this choice/)).toBeTruthy()
  expect(inTrack().queryByRole('button', { name: BOOK })).toBeNull()
})

test('a remembered choice that cannot be read says why and leaves the steps', async () => {
  const failure = { kind: 'internal', message: 'choice boom', tried: [] }
  serve({
    tracker: ada,
    choiceError: failure,
    occurrences: [timed('Planning', '2026-12-14T10:00:00Z', '2026-12-14T11:00:00Z')],
  })
  render(WeekView, { zone: 'UTC' })
  await screen.findByRole('article', { name: /Planning/ })
  await openManualBooking()
  expect((await screen.findByRole('alert')).textContent).toContain('choice boom')
  expect(inTrack().getByRole('button', { name: 'Acme' })).toBeTruthy()

  await fireEvent.keyDown(document.querySelector('.track')!, { key: 'Escape' })
  await waitFor(() => expect(screen.queryByRole('dialog')).toBeNull())
  await fireEvent.keyDown(window, { key: 'Tab' })
  await fireEvent.keyDown(window, { key: 'c' })
  expect((await screen.findByRole('alert')).textContent).toContain('choice boom')
  expect(await inTrack().findByRole('button', { name: 'Acme' })).toBeTruthy()
})

test('an Event booked to an end before its start ends the next day', async () => {
  const calls = serve({
    tracker: ada,
    booked,
    occurrences: [timed('Planning', '2026-12-14T10:00:00Z', '2026-12-14T11:00:00Z')],
  })
  render(WeekView, { zone: 'UTC' })
  await screen.findByRole('article', { name: /Planning/ })
  await fireEvent.keyDown(window, { key: 'Tab' })
  await fireEvent.keyDown(window, { key: 'c' })
  await fireEvent.click(await screen.findByRole('button', { name: 'Acme' }))
  await fireEvent.click(await screen.findByRole('button', { name: 'No project' }))
  await screen.findByRole('button', { name: BOOK })

  await setTime('End', '02:00')
  await fireEvent.click(screen.getByRole('button', { name: BOOK }))
  await waitFor(() => expect(calls.map(([cmd]) => cmd)).toContain('book_tracking'))
  const [, args] = calls.find(([cmd]) => cmd === 'book_tracking')!
  expect(args.booking).toMatchObject({
    start: '2026-12-14T10:00:00Z',
    end: '2026-12-15T02:00:00Z',
  })
})

test('revealing hidden Customers drops a picked Project the fresh list no longer has', async () => {
  const withProject = {
    customers: [globex],
    projects: [
      { id: 10, customerId: 2, name: 'Website', billableDefault: true, serviceAssignments: [] },
    ],
    subprojects: [],
    services: meetings,
  }
  const customerOnly = {
    customers: [globex],
    projects: [],
    subprojects: [],
    services: meetings,
  }
  serve({
    tracker: ada,
    preferences: [hiddenAcme],
    bookingPickers: withProject,
    fullPickers: customerOnly,
  })
  render(WeekView, { zone: 'UTC' })
  await waitFor(() => expect(screen.getByRole('button', { name: 'Time tracking' })).toBeTruthy())
  await fireEvent.keyDown(window, { key: 'b' })
  await fireEvent.click(await screen.findByRole('button', { name: 'Globex' }))
  await fireEvent.click(await screen.findByRole('button', { name: 'Website' }))
  await screen.findByRole('button', { name: BOOK })

  // Go back to the Customer step and reveal hidden Customers: the fresh
  // full lists no longer carry Website, so the picked Project falls back.
  for (let i = 0; i < 3; i++) {
    await fireEvent.keyDown(document.querySelector('.track')!, { key: 'Backspace' })
  }
  await fireEvent.click(screen.getByRole('checkbox', { name: /show hidden/i }))
  await screen.findByRole('textbox', { name: 'Search project' })
  expect(screen.queryByRole('button', { name: BOOK })).toBeNull()
})

test('a failed preference read shows Retry in the stepper when no seed is available', async () => {
  serve({
    tracker: ada,
    lastUsed: null,
    preferencesError: { kind: 'internal', message: 'prefs boom' },
    pickers: {
      customers: [acme],
      projects: [],
      subprojects: [],
      services: meetings,
    },
  })
  render(WeekView, { zone: 'UTC' })
  await waitFor(() => expect(screen.getByRole('button', { name: 'Time tracking' })).toBeTruthy())
  await fireEvent.keyDown(window, { key: 'b' })
  expect((await screen.findByRole('alert')).textContent).toContain('prefs boom')
  expect(screen.getByRole('button', { name: 'Retry' })).toBeTruthy()
  expect(screen.getByRole('button', { name: 'Acme' })).toBeTruthy()
})

test('a failed save in the entry editor stays open and reports its reason', async () => {
  const calls = serve({
    tracker: ada,
    entries: [mockups],
    pickers: entryPickers,
    updateError: { kind: 'network', message: 'save failed' },
  })
  render(WeekView, { zone: 'UTC' })
  await fireEvent.click(await screen.findByRole('button', { name: /Acme · Website/ }))
  const dialog = await screen.findByRole('dialog', { name: 'Edit a Time entry in Clockodo' })
  await fireEvent.click(await within(dialog).findByRole('button', { name: /^Save/ }))
  expect((await within(dialog).findByRole('alert')).textContent).toContain('save failed')
  await waitFor(() => expect(calls.map(([cmd]) => cmd)).toContain('update_time_entry'))
})

test('revealing hidden Customers clears a picked Service the fresh list drops', async () => {
  const project = {
    id: 10,
    customerId: 2,
    name: 'Website',
    billableDefault: true,
    serviceAssignments: [],
  }
  const twoServices = [
    { id: 5, name: 'Meetings' },
    { id: 6, name: 'Development' },
  ]
  serve({
    tracker: ada,
    preferences: [hiddenAcme],
    bookingPickers: {
      customers: [globex],
      projects: [project],
      subprojects: [],
      services: twoServices,
    },
    fullPickers: {
      customers: [globex],
      projects: [project],
      subprojects: [],
      services: [{ id: 6, name: 'Development' }],
    },
  })
  render(WeekView, { zone: 'UTC' })
  await waitFor(() => expect(screen.getByRole('button', { name: 'Time tracking' })).toBeTruthy())
  await fireEvent.keyDown(window, { key: 'b' })
  await fireEvent.click(await screen.findByRole('button', { name: 'Globex' }))
  await fireEvent.click(await screen.findByRole('button', { name: 'Website' }))
  await fireEvent.click(await screen.findByRole('button', { name: 'Meetings' }))
  await screen.findByRole('button', { name: BOOK })
  for (let i = 0; i < 3; i++) {
    await fireEvent.keyDown(document.querySelector('.track')!, { key: 'Backspace' })
  }
  await fireEvent.click(screen.getByRole('checkbox', { name: /show hidden/i }))
  expect(await screen.findByRole('textbox', { name: 'Search service' })).toBeTruthy()
})
