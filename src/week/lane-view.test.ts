// Copyright 2026 hrzlgnm
// SPDX-License-Identifier: MIT

// The Time-entry lane as the week view draws it (decision #16).

import { mdiCashMultiple, mdiLock } from '@mdi/js'
import { cleanup, fireEvent, render, screen, waitFor, within } from '@testing-library/svelte'
import { afterEach, beforeEach, expect, test, vi } from 'vitest'
import type {
  AbsenceView,
  CalendarView,
  OccurrenceView,
  TargetHoursView,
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
import { columns, weekDays } from '../shared/layout'
import WeekView from './WeekView.svelte'

type Args = Record<string, unknown>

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

interface Served {
  tracker?: TimeTrackerStatus | null
  entries?: TimeEntryView[]
  occurrences?: OccurrenceView[]
  /** What list_calendars answers; changed between pulls to connect one. */
  calendars?: CalendarView[]
  /** Holds the Calendar list answer until resolved. */
  calendarsGate?: Promise<void>
  /** Rejects the range read, as a store error does. */
  rangeError?: unknown
  /** Holds the update answer until resolved. */
  updateGate?: Promise<void>
  /** What the fake stores for an edit, when it differs from its answer: a
   * test can then prove an assertion came from the reload. */
  storedSpan?: { start: string; end: string }
  /** The text the tracker stores and answers with, when it normalizes the
   * one sent: a following write must expect it, not the text it sent. */
  storedText?: string
  /** Holds each update answer, in call order, until its gate resolves. */
  updateGates?: Promise<void>[]
  /** Runs as each update arrives, before the check: another client may
   * change the stored entries there. */
  beforeUpdate?: (entries: TimeEntryView[]) => void
  /** Holds each Clockodo refresh until resolved. */
  refreshGate?: Promise<void>
  absences?: AbsenceView[]
  targets?: TargetHoursView[]
}

/** The fake serving the current test, closed after it. */
let core: FakeCore | undefined

function serve(served: Served) {
  // A private copy per test: the fake stores edits back here, and the
  // fixtures above are shared between tests.
  const laneEntries = (served.entries ?? []).map((one) => ({ ...one }))
  const pickers = {
    customers: [{ id: 1, name: 'Acme', billableDefault: true, serviceAssignments: [5] }],
    projects: [
      {
        id: 10,
        clipped: false,
        customerId: 1,
        name: 'Website',
        billableDefault: true,
        countSubprojects: 0,
        serviceAssignments: [],
      },
    ],
    subprojects: [],
    services: [{ id: 5, name: 'Design' }],
  }
  core = fakeCore({
    list_calendars: () =>
      served.calendarsGate
        ? served.calendarsGate.then(() => served.calendars ?? calendars)
        : (served.calendars ?? calendars),
    ...rangeReads(() => {
      if (served.rangeError) throw served.rangeError
      return {
        occurrences: served.occurrences ?? [],
        timeEntries: laneEntries,
        absences: served.absences ?? [],
        targets: served.targets,
      }
    }),
    get_clockodo_status: () => served.tracker ?? null,
    get_occurrence: (args: Args) => {
      const { id } = args as { id: OccurrenceView['id'] }
      const found = (served.occurrences ?? []).find((one) => one.id.uid === id.uid)
      return aDetail(found!, { originalZone: null })
    },
    refresh_time_entries: () => (served.refreshGate ? served.refreshGate.then(() => null) : null),
    get_clockodo_pickers: pickers,
    get_clockodo_booking_pickers: pickers,
    // The edited entry is stored back, as Clockodo would: a reload after
    // the write serves it, and a queued second press reads its result (#508).
    update_time_entry: async (args: Args) => {
      const gate = served.updateGates?.shift()
      if (served.updateGate) await served.updateGate
      if (gate) await gate
      served.beforeUpdate?.(laneEntries)
      const { edit } = args as {
        edit: {
          entryId: number
          start: string
          end: string
          text: string
          expected: { start: string; end: string; text: string | null }
        }
      }
      const target =
        laneEntries.find((one) => one.id === edit.entryId) ?? aTimeEntry({ id: edit.entryId })
      // An edit expecting other fields than stored is refused, as the core
      // does (#518).
      const { start, end, text } = edit.expected
      if (target.start !== start || target.end !== end || (target.text ?? null) !== text)
        throw {
          kind: 'validation',
          message: 'this Time entry changed since it was loaded; refresh and try again',
        }
      const stored = served.storedSpan ?? { start: edit.start, end: edit.end }
      Object.assign(target, { ...stored, text: served.storedText ?? edit.text })
      // The answer is the requested span; the store may hold another one.
      return { entry: { ...target, start: edit.start, end: edit.end } }
    },
  })
  return core.calls()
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

const refreshes = (calls: [string, Args][]) =>
  calls.filter(([cmd]) => cmd === 'refresh_time_entries')

test('Time entries run beside the day, merged back to back, with times, duration and the day’s totals', async () => {
  const calls = serve({
    tracker: ada,
    entries: [mockups, review],
    occurrences: [timed('Workshop', '2026-12-14T09:00:00Z', '2026-12-14T11:00:00Z')],
  })
  render(WeekView, { zone: 'UTC' })

  // Adjacent same-choice entries merge into one run of two targets,
  // each showing its own start and duration (#126 review).
  const parts = await screen.findAllByRole('button', { name: /Acme · Website/ })
  expect(parts).toHaveLength(2)
  expect(parts[0].closest<HTMLElement>('.lane')?.style.getPropertyValue('--customer-color')).toBe(
    '',
  )
  // Each titled by its booking text, its customer and project on hover.
  expect(parts[0].getAttribute('aria-label')).toBe(
    'Mockups, Acme · Website, Design, 08:00–09:00, Alt+arrows move, Alt+Shift+↑/↓ resize',
  )
  expect(parts[0].querySelector('.t')?.textContent).toBe('Mockups')
  expect(parts[0].title).toBe('Acme · Website')
  expect(parts[0].textContent).toContain('08:00 · 1h')
  expect(parts[1].getAttribute('aria-label')).toBe(
    'Review, Acme · Website, Design, 09:00–09:45, Alt+arrows move, Alt+Shift+↑/↓ resize',
  )
  expect(parts[1].textContent).toContain('09:00 · 45m')
  // The header counts tracked time only; nothing is planned (#569).
  const monday = screen.getAllByRole('columnheader')[0]
  expect(within(monday).getByTitle('Tracked 1h 45m').textContent?.trim()).toBe('Tracked 1h 45m')
  expectNoPlannedTime()
  await waitFor(() =>
    expect(refreshes(calls)).toContainEqual([
      'refresh_time_entries',
      { fromDate: '2026-12-14', toDate: '2026-12-20', displayZone: 'UTC' },
    ]),
  )
})

test('one customer keeps the same tint and each segment its own details across day boundaries', async () => {
  const overnight: TimeEntryView = {
    ...mockups,
    start: '2026-12-15T23:00:00Z',
    end: '2026-12-16T01:00:00Z',
    colorCode: 3,
  }
  serve({ tracker: ada, entries: [overnight] })
  render(WeekView, { zone: 'UTC' })

  const parts = await screen.findAllByRole('button', { name: /Acme · Website/ })
  expect(parts).toHaveLength(2)
  expect(
    parts.map((part) =>
      part.closest<HTMLElement>('.lane')?.style.getPropertyValue('--customer-color'),
    ),
  ).toEqual(['#9de34a', '#9de34a'])
  // Each day's segment keeps its own start and elapsed length.
  expect(parts.map(timing)).toEqual(['23:00 · 1h', '00:00 · 1h'])
})

/** A card's start and duration: the billable icon adds no text, only a
 * trailing separator to strip. */
const timing = (part: HTMLElement) =>
  part
    .querySelector('.m')
    ?.textContent?.replace(/\s*·\s*$/, '')
    .trim()

/** The two stacked lines of a card: its heading, then its time details. */
function lines(part: HTMLElement) {
  const heading = part.querySelector<HTMLElement>('.t')
  const details = part.querySelector<HTMLElement>('.m')
  expect(heading).not.toBeNull()
  expect(details).not.toBeNull()
  // In a column the two are on separate lines; in a row they share one.
  expect(getComputedStyle(part).flexDirection).toBe('column')
  expect(heading!.nextElementSibling).toBe(details)
  return { heading: heading!.textContent?.trim(), details: timing(part) }
}

test('the card marks a billable entry with a symbol and leaves a non-billable one plain', async () => {
  serve({ tracker: ada, entries: [mockups, { ...review, billable: false }] })
  render(WeekView, { zone: 'UTC' })

  const parts = await screen.findAllByRole('button', { name: /Acme · Website/ })
  expect(parts[0].querySelector('.m svg path')?.getAttribute('d')).toBe(mdiCashMultiple)
  expect(parts[1].querySelector('.m svg path')).toBeNull()
})

test.each(['combined', 'entries'] as const)(
  'a Time entry card stacks its heading over its start and duration in the %s view',
  async (view) => {
    localStorage.setItem('tca.weekView', view)
    const long = 'A very long description that would push the time details off the line'
    serve({ tracker: ada, entries: [{ ...mockups, text: long }] })
    render(WeekView, { zone: 'UTC' })

    const part = await screen.findByRole('button', { name: /Acme · Website/ })
    expect(lines(part)).toEqual({ heading: long, details: '08:00 · 1h' })
  },
)

test('a Time entry without a description keeps its Customer and Project heading', async () => {
  serve({ tracker: ada, entries: [{ ...mockups, text: null }] })
  render(WeekView, { zone: 'UTC' })

  const part = await screen.findByRole('button', { name: /Acme · Website/ })
  expect(lines(part)).toEqual({ heading: 'Acme · Website', details: '08:00 · 1h' })
})

test('a Time entry shorter than 30 minutes stays one compact line and still opens', async () => {
  serve({
    tracker: ada,
    entries: [{ ...mockups, end: '2026-12-14T08:20:00Z' }],
  })
  render(WeekView, { zone: 'UTC' })

  const part = await screen.findByRole('button', { name: /Acme · Website/ })
  expect(part.classList.contains('short')).toBe(true)
  // No room for a second line: just the heading, on the one line.
  expect(part.querySelector('.m')).toBeNull()
  expect(getComputedStyle(part).flexDirection).toBe('row')

  await fireEvent.click(part)
  expect(await screen.findByRole('dialog', { name: 'Edit a Time entry in Clockodo' })).toBeTruthy()
})

test('a Time entry before the edit lock is marked uneditable, and one after it is not', async () => {
  const after: TimeEntryView = {
    ...mockups,
    id: 3,
    start: '2026-12-16T08:00:00Z',
    end: '2026-12-16T09:00:00Z',
    text: 'After',
  }
  serve({ tracker: { ...ada, editLock: '2026-12-15' }, entries: [mockups, after] })
  render(WeekView, { zone: 'UTC' })

  const [before, editable] = await screen.findAllByRole('button', { name: /Acme · Website/ })
  expect(before.classList.contains('locked')).toBe(true)
  expect(editable.classList.contains('locked')).toBe(false)
  // The lock is said, not only shown: in the name, the marker and the hint.
  expect(before.getAttribute('aria-label')).toContain('locked by the edit lock')
  expect(before.getAttribute('aria-label')).toContain('2026-12-15')
  expect(
    before.querySelector('[aria-label="Locked by the edit lock"] path')?.getAttribute('d'),
  ).toBe(mdiLock)
  expect(before.title).toContain('2026-12-15')
  // Still a button: the pointer, not not-allowed, since it opens details.
  expect(getComputedStyle(before).cursor).toBe('pointer')
  expect(editable.getAttribute('aria-label')).not.toContain('locked')
  expect(editable.querySelector('[aria-label="Locked by the edit lock"]')).toBeNull()

  // Still readable: the read-only editor opens with the reason.
  await fireEvent.click(before)
  const dialog = await screen.findByRole('dialog', { name: 'Edit a Time entry in Clockodo' })
  expect(dialog.textContent).toContain('before the edit lock')
})

test('a merged run marks only the parts before the edit lock', async () => {
  const overnight: TimeEntryView = {
    ...mockups,
    id: 4,
    start: '2026-12-14T23:00:00Z',
    end: '2026-12-15T01:00:00Z',
    text: 'Overnight',
  }
  const next: TimeEntryView = {
    ...mockups,
    id: 5,
    start: '2026-12-15T01:00:00Z',
    end: '2026-12-15T02:00:00Z',
    text: 'Next',
  }
  serve({ tracker: { ...ada, editLock: '2026-12-15' }, entries: [overnight, next] })
  render(WeekView, { zone: 'UTC' })

  const overnightParts = await screen.findAllByRole('button', { name: /Overnight/ })
  const editable = screen.getByRole('button', { name: /Next/ })
  // The overnight entry started on the 14th, so its part drawn on the
  // 15th is locked too, even though it shares a run with the editable one.
  const merged = overnightParts.find((part) => part.closest('.lane') === editable.closest('.lane'))
  expect(merged?.classList.contains('locked')).toBe(true)
  expect(editable.classList.contains('locked')).toBe(false)
})

test('a short Time entry before the edit lock still carries the marker', async () => {
  serve({
    tracker: { ...ada, editLock: '2026-12-15' },
    entries: [{ ...mockups, end: '2026-12-14T08:20:00Z' }],
  })
  render(WeekView, { zone: 'UTC' })

  const part = await screen.findByRole('button', { name: /Acme · Website/ })
  expect(part.classList.contains('short')).toBe(true)
  expect(part.classList.contains('locked')).toBe(true)
  expect(part.querySelector('[aria-label="Locked by the edit lock"]')).toBeTruthy()
})

test.each([
  ['no edit lock', ada],
  ['a tracker that needs login', { ...ada, needsLogin: true, editLock: '2026-12-15' }],
])('no lock mark with %s', async (_state, tracker: TimeTrackerStatus) => {
  serve({ tracker, entries: [mockups] })
  render(WeekView, { zone: 'UTC' })

  const part = await screen.findByRole('button', { name: /Acme · Website/ })
  expect(part.classList.contains('locked')).toBe(false)
  expect(part.querySelector('[aria-label="Locked by the edit lock"]')).toBeNull()
  expect(document.querySelector('.edit-lock')).toBeNull()
})

test('a day before the edit lock locks the lane against new Time entries', async () => {
  serve({ tracker: { ...ada, editLock: '2026-12-15' }, entries: [mockups] })
  render(WeekView, { zone: 'UTC' })

  const overlay = await waitFor(() => {
    const found = document.querySelector<HTMLElement>('.edit-lock')
    expect(found).not.toBeNull()
    return found!
  })
  expect(overlay.title).toContain('2026-12-15')
  expect(getComputedStyle(overlay).cursor).toBe('not-allowed')

  // A press on the locked surface starts no booking.
  await fireEvent.pointerDown(overlay, { button: 0, clientX: 10, clientY: 10, pointerId: 1 })
  await fireEvent.pointerUp(overlay, { button: 0, clientX: 10, clientY: 10, pointerId: 1 })
  expect(screen.queryByRole('dialog')).toBeNull()

  // The Time entry drawn above it still opens its read-only details.
  await fireEvent.click(screen.getByRole('button', { name: /Acme · Website/ }))
  expect(await screen.findByRole('dialog', { name: 'Edit a Time entry in Clockodo' })).toBeTruthy()
})

test('a locked colored entry keeps its dashed border in the Time entries view', async () => {
  localStorage.setItem('tca.weekView', 'entries')
  serve({ tracker: { ...ada, editLock: '2026-12-15' }, entries: [{ ...mockups, colorCode: 3 }] })
  render(WeekView, { zone: 'UTC' })

  const part = await screen.findByRole('button', { name: /Acme · Website/ })
  expect(part.closest('.lane')?.classList.contains('colored')).toBe(true)
  expect(getComputedStyle(part).borderStyle).toBe('dashed')
})

test('a needs-login tracker opens the editor with the login reason, not a stale lock', async () => {
  serve({ tracker: { ...ada, needsLogin: true, editLock: '2026-12-15' }, entries: [mockups] })
  render(WeekView, { zone: 'UTC' })

  const part = await screen.findByRole('button', { name: /Acme · Website/ })
  await fireEvent.click(part)
  const dialog = await screen.findByRole('dialog', { name: 'Edit a Time entry in Clockodo' })
  expect(dialog.textContent).toContain('needs login')
  expect(dialog.textContent).not.toContain('before the edit lock')
  expect(screen.queryByRole('button', { name: /^Save/ })).toBeNull()
})

test('a fold-crossing Time entry shows its wall start and elapsed duration', async () => {
  vi.setSystemTime(new Date('2026-10-21T10:00:00Z'))
  // 02:30 CEST to 03:30 CET on the Sunday the clocks fall back: two hours
  // pass while the wall clock moves one.
  serve({
    tracker: ada,
    entries: [{ ...mockups, start: '2026-10-25T00:30:00Z', end: '2026-10-25T02:30:00Z' }],
  })
  render(WeekView, { zone: 'Europe/Berlin' })

  const part = await screen.findByRole('button', { name: /Acme · Website/ })
  expect(timing(part)).toBe('02:30 · 2h')
})

test('adjacent entries keep their own start and duration in the Time entries view', async () => {
  localStorage.setItem('tca.weekView', 'entries')
  serve({ tracker: ada, entries: [mockups, review] })
  render(WeekView, { zone: 'UTC' })

  const parts = await screen.findAllByRole('button', { name: /Acme · Website/ })
  expect(parts.map(timing)).toEqual(['08:00 · 1h', '09:00 · 45m'])
})

test('a short entry beside another keeps its own drawn height', async () => {
  const ten = (id: number, start: string, end: string): TimeEntryView => ({
    ...mockups,
    id,
    start,
    end,
    text: `Entry ${id}`,
  })
  serve({
    tracker: ada,
    entries: [
      ten(1, '2026-12-14T08:00:00Z', '2026-12-14T08:10:00Z'),
      ten(2, '2026-12-14T08:10:00Z', '2026-12-14T08:20:00Z'),
    ],
  })
  render(WeekView, { zone: 'UTC' })

  const parts = await screen.findAllByRole('button', { name: /Acme · Website/ })
  expect(parts).toHaveLength(2)
  // HOUR is 60 with no measured height: the first is drawn only as tall
  // as its ten minutes, never into the entry starting at its end.
  expect(parseFloat(parts[0].style.height)).toBeLessThanOrEqual(10)
  expect(parts.every((part) => part.classList.contains('short'))).toBe(true)
})

test('Time entry details truncate instead of spilling on a narrow card', async () => {
  serve({ tracker: ada, entries: [{ ...mockups, text: 'A very long description' }] })
  render(WeekView, { zone: 'UTC' })

  const part = await screen.findByRole('button', { name: /Acme · Website/ })
  const details = getComputedStyle(part.querySelector('.m')!)
  expect(details.whiteSpace).toBe('nowrap')
  expect(details.overflow).toBe('hidden')
  expect(details.textOverflow).toBe('ellipsis')
  expect(details.maxWidth).toBe('100%')
})

test('customers have distinct quiet tints while run labels and accessible names stay intact', async () => {
  const second: TimeEntryView = {
    ...mockups,
    id: 3,
    start: '2026-12-14T09:00:00Z',
    end: '2026-12-14T10:00:00Z',
    customerId: 2,
    colorCode: 4,
    billable: false,
  }
  serve({
    tracker: ada,
    entries: [{ ...mockups, colorCode: 3 }, second],
  })
  render(WeekView, { zone: 'UTC' })

  const runs = await screen.findAllByRole('button', { name: /Acme · Website/ })
  expect(runs).toHaveLength(2)
  expect(runs.map((run) => run.closest('.lane')?.getAttribute('style'))).toEqual(
    expect.arrayContaining([
      expect.stringContaining('--customer-color: #9de34a'),
      expect.stringContaining('--customer-color: #39e6ca'),
    ]),
  )
  expect(runs[0].getAttribute('aria-label')).toBe(
    'Mockups, Acme · Website, Design, 08:00–09:00, Alt+arrows move, Alt+Shift+↑/↓ resize',
  )
  expect(runs[0].querySelector('.t')?.textContent).toBe('Mockups')
  expect(runs[1].classList.contains('unbillable')).toBe(true)
})

test('a custom customer color appears in the lane but not as a row in the editor', async () => {
  serve({ tracker: ada, entries: [{ ...mockups, colorCode: 0x1123456 }] })
  render(WeekView, { zone: 'UTC' })
  const run = await screen.findByRole('button', { name: /Acme · Website/ })
  expect(run.closest<HTMLElement>('.lane')?.style.getPropertyValue('--customer-color')).toBe(
    '#123456',
  )
  await fireEvent.click(run)
  const editor = await screen.findByRole('dialog', { name: 'Edit a Time entry in Clockodo' })
  // The booking path keeps the Customer; the Customer/color row is gone (#210).
  for (const text of ['Acme', 'Website', 'Design']) expect(editor.textContent).toContain(text)
  expect(editor.textContent).not.toContain('#123456')
})

test('Time entries distinguish known and unknown customer colors', async () => {
  localStorage.setItem('tca.weekView', 'entries')
  serve({
    tracker: ada,
    entries: [
      { ...mockups, colorCode: 0x1ffffff },
      { ...review, customerId: 2, colorCode: 0x1000000 },
      {
        ...mockups,
        id: 3,
        customerId: 3,
        start: '2026-12-14T10:00:00Z',
        end: '2026-12-14T11:00:00Z',
      },
    ],
  })
  render(WeekView, { zone: 'UTC' })

  const runs = await screen.findAllByRole('button', { name: /Acme · Website/ })
  const lanes = runs.map((run) => run.closest<HTMLElement>('.lane')!)
  expect(lanes.map((lane) => lane.style.getPropertyValue('--customer-color'))).toEqual([
    '#ffffff',
    '#000000',
    '',
  ])
  expect(lanes.map((lane) => lane.classList.contains('colored'))).toEqual([true, true, false])
})

test('a run opens its editor, pre-filled from the entry (#126)', async () => {
  serve({
    tracker: ada,
    entries: [
      { ...mockups, colorCode: 3 },
      { ...review, colorCode: 3 },
    ],
  })
  render(WeekView, { zone: 'UTC' })
  // The two entries merge into one run; each segment is its own target,
  // and the second opens the second entry (#126 review).
  const runs = await screen.findAllByRole('button', { name: /Acme · Website/ })
  expect(runs).toHaveLength(2)
  await fireEvent.click(runs[1])

  const editor = await screen.findByRole('dialog', { name: 'Edit a Time entry in Clockodo' })
  for (const text of ['Acme', 'Website', 'Design', '09:00–09:45', 'Review']) {
    expect(editor.textContent).toContain(text)
  }
  expect(editor.textContent).not.toContain('Light green')
  expect(await within(editor).findByRole('button', { name: /^Save/ })).toBeTruthy()
  await fireEvent.keyDown(editor.querySelector('.track')!, { key: 'Escape' })
  await waitFor(() => expect(screen.queryByRole('dialog')).toBeNull())
})

test('w cycles Calendar, combined and entries, and the choice is remembered', async () => {
  serve({
    tracker: ada,
    entries: [mockups],
    occurrences: [timed('Workshop', '2026-12-14T09:00:00Z', '2026-12-14T11:00:00Z')],
  })
  const { unmount } = render(WeekView, { zone: 'UTC' })
  await screen.findByRole('button', { name: /Acme · Website/ })
  await screen.findByText('Workshop')
  const pressed = (name: string) =>
    screen.getByRole('button', { name }).getAttribute('aria-pressed')

  // Default (no stored view): Calendar + Time entries, as the lane was.
  expect(pressed('Calendar + Time tracking')).toBe('true')
  // The palette names the cycle's key.
  await fireEvent.keyDown(window, { key: 'k', ctrlKey: true })
  expect(screen.getByRole('option', { name: /Next view/ }).querySelector('kbd')?.textContent).toBe(
    'w',
  )
  await fireEvent.keyDown(window, { key: 'Escape' })
  await fireEvent.keyDown(window, { key: 'w' })
  await waitFor(() => expect(pressed('Time tracking')).toBe('true'))
  expect(screen.queryByText('Workshop')).toBeNull()
  expect(await screen.findByRole('button', { name: /Acme · Website/ })).toBeTruthy()
  await fireEvent.keyDown(window, { key: 'w' })
  await waitFor(() => expect(pressed('Calendar')).toBe('true'))
  expect(screen.queryByRole('button', { name: /Acme · Website/ })).toBeNull()
  expect(screen.getByText('Workshop')).toBeTruthy()
  unmount()

  render(WeekView, { zone: 'UTC' })
  await screen.findByText('Workshop')
  expect(screen.getByRole('button', { name: 'Calendar' }).getAttribute('aria-pressed')).toBe('true')
  expect(screen.queryByRole('button', { name: /Acme · Website/ })).toBeNull()
  await fireEvent.click(screen.getByRole('button', { name: 'Calendar + Time tracking' }))
  expect(await screen.findByRole('button', { name: /Acme · Website/ })).toBeTruthy()
})

test('w leaves focus in the mini-month it keeps open', async () => {
  serve({ tracker: ada })
  render(WeekView, { zone: 'UTC' })
  await fireEvent.click(await screen.findByRole('button', { name: /December.*2026.*W51/ }))
  const picker = screen.getByRole('dialog', { name: 'Pick a week' })
  const modes = await screen.findByRole('group', { name: 'Week view' })
  const day = picker.querySelector<HTMLButtonElement>('.mmd')!
  day.focus()

  await fireEvent.keyDown(window, { key: 'w' })
  await waitFor(() =>
    expect(
      within(modes).getByRole('button', { name: 'Time tracking' }).getAttribute('aria-pressed'),
    ).toBe('true'),
  )
  // The picker stays open, so its arrow keys must keep working.
  await waitFor(() => expect(document.activeElement).toBe(day))
  expect(screen.getByRole('dialog', { name: 'Pick a week' })).toBeTruthy()
})

test('the palette reaches each view (#134)', async () => {
  serve({ tracker: ada, entries: [mockups] })
  render(WeekView, { zone: 'UTC' })
  await screen.findByRole('button', { name: /Acme · Website/ })

  for (const [query, view] of [
    ['View: Calendar', 'Calendar'],
    ['View: Time tracking', 'Time tracking'],
    ['View: Calendar + Time tracking', 'Calendar + Time tracking'],
  ] as const) {
    await fireEvent.keyDown(window, { key: 'k', ctrlKey: true })
    await fireEvent.input(screen.getByRole('combobox'), { target: { value: query } })
    await fireEvent.keyDown(screen.getByRole('combobox'), { key: 'Enter' })
    await waitFor(() =>
      expect(screen.getByRole('button', { name: view }).getAttribute('aria-pressed')).toBe('true'),
    )
  }
  expect(await screen.findByRole('button', { name: /Acme · Website/ })).toBeTruthy()
})

test('the old plural view name is gone from the switcher and the palette (#409)', async () => {
  serve({ tracker: ada, entries: [mockups] })
  render(WeekView, { zone: 'UTC' })
  await screen.findByRole('button', { name: /Acme · Website/ })

  expect(screen.queryByRole('button', { name: 'Time entries' })).toBeNull()
  expect(screen.queryByRole('button', { name: 'Calendar + Time entries' })).toBeNull()

  await fireEvent.keyDown(window, { key: 'k', ctrlKey: true })
  const options = screen.getAllByRole('option').map((option) => option.textContent ?? '')
  expect(options.some((text) => text.includes('Time entries'))).toBe(false)
})

test('the old lane toggle off opens as Calendar, and on (or absent) as combined (#134)', async () => {
  localStorage.setItem('tca.timeLane', 'off')
  serve({ tracker: ada, entries: [mockups] })
  const { unmount } = render(WeekView, { zone: 'UTC' })
  const calendar = await screen.findByRole('button', { name: 'Calendar' })
  expect(calendar.getAttribute('aria-pressed')).toBe('true')
  expect(screen.queryByRole('button', { name: /Acme · Website/ })).toBeNull()
  unmount()

  localStorage.setItem('tca.timeLane', 'on')
  render(WeekView, { zone: 'UTC' })
  expect(await screen.findByRole('button', { name: /Acme · Website/ })).toBeTruthy()
  expect(
    screen.getByRole('button', { name: 'Calendar + Time tracking' }).getAttribute('aria-pressed'),
  ).toBe('true')
})

test('a tracker that needs login keeps the cached lane greyed and asks Clockodo nothing', async () => {
  const calls = serve({
    tracker: { ...ada, needsLogin: true },
    entries: [{ ...mockups, colorCode: 3 }],
  })
  render(WeekView, { zone: 'UTC' })
  const run = await screen.findByRole('button', { name: /Acme · Website/ })
  expect(run.closest('.lane')?.classList.contains('stale')).toBe(true)
  expect(run.closest('.lane')?.getAttribute('style')).toContain('--customer-color: #9de34a')
  expect(refreshes(calls)).toEqual([])
})

test('without a Time tracker there is no lane, no toggle and no refresh', async () => {
  const calls = serve({ tracker: null })
  render(WeekView, { zone: 'UTC' })
  await screen.findByRole('button', { name: /Commands/ })
  expect(screen.queryByRole('button', { name: 'Time tracking' })).toBeNull()
  expect(refreshes(calls)).toEqual([])
})

test('timeEntriesChanged re-pulls the week, and clockodoChanged re-reads the tracker', async () => {
  let entries: TimeEntryView[] = []
  let tracker: TimeTrackerStatus | null = null
  core = fakeCore({
    list_calendars: calendars,
    ...rangeReads(() => ({ occurrences: [], timeEntries: entries })),
    get_clockodo_status: () => tracker,
  })
  render(WeekView, { zone: 'UTC' })
  await screen.findByRole('button', { name: /Commands/ })

  tracker = ada
  await core!.emit('clockodoChanged', null)
  expect(await screen.findByRole('button', { name: 'Time tracking' })).toBeTruthy()
  entries = [mockups]
  await core!.emit('timeEntriesChanged', null)
  expect(await screen.findByRole('button', { name: /Acme · Website/ })).toBeTruthy()
})

test('refused preference storage still shows the week, the lane on, and w works', async () => {
  const refuse = () => {
    throw new DOMException('refused', 'SecurityError')
  }
  vi.spyOn(Storage.prototype, 'getItem').mockImplementation(refuse)
  vi.spyOn(Storage.prototype, 'setItem').mockImplementation(refuse)
  try {
    serve({ tracker: ada, entries: [mockups] })
    render(WeekView, { zone: 'UTC' })
    await screen.findByRole('button', { name: /Acme · Website/ })
    await fireEvent.keyDown(window, { key: 'w' })
    await waitFor(() =>
      expect(
        screen.getByRole('button', { name: 'Time tracking' }).getAttribute('aria-pressed'),
      ).toBe('true'),
    )
    await fireEvent.keyDown(window, { key: 'w' })
    await waitFor(() => expect(screen.queryByRole('button', { name: /Acme · Website/ })).toBeNull())
  } finally {
    vi.restoreAllMocks()
  }
})

/** Timed public Events: one on the day of `mockups`, one on an empty day. */
const plannedWeek = [
  timed('Workshop', '2026-12-14T09:00:00Z', '2026-12-14T11:00:00Z'),
  timed('Planning', '2026-12-15T10:00:00Z', '2026-12-15T11:00:00Z'),
]

/** Nothing derived from a Calendar is drawn or offered on the lane. */
function expectNoPlannedTime() {
  expect(screen.queryByText('not tracked')).toBeNull()
  expect(screen.queryByTitle(/Planned, not tracked/)).toBeNull()
  expect(screen.queryByTitle(/^Track “/)).toBeNull()
  expect(screen.queryByTitle(/planned/)).toBeNull()
}

test('the Time tracking view draws the lane full width on every day, with tracked time only (#568)', async () => {
  localStorage.setItem('tca.weekView', 'entries')
  serve({ tracker: ada, entries: [mockups], occurrences: plannedWeek })
  render(WeekView, { zone: 'UTC' })

  const run = await screen.findByRole('button', { name: /Acme · Website/ })
  expect(screen.queryByText('Workshop')).toBeNull()
  expect(document.querySelector('.grid')?.classList.contains('entries')).toBe(true)
  const monday = columns(weekDays('2026-12-16'), '2026-12-16')[0]
  expect(run.closest<HTMLElement>('.lane')?.style.left).toContain(`${monday.left}%`)
  expectNoPlannedTime()
  const [mondayHead, tuesdayHead] = screen.getAllByRole('columnheader')
  expect(within(mondayHead).getByTitle('Tracked 1h').textContent?.trim()).toBe('Tracked 1h')
  expect(within(tuesdayHead).getByTitle('Tracked 0m').textContent?.trim()).toBe('Tracked 0m')
})

test('the combined view draws Events beside runs with no planned time (#569)', async () => {
  serve({ tracker: ada, entries: [mockups], occurrences: plannedWeek })
  render(WeekView, { zone: 'UTC' })

  expect(await screen.findByRole('button', { name: /Acme · Website/ })).toBeTruthy()
  expect(screen.getByRole('article', { name: /Workshop/ })).toBeTruthy()
  const [monday, tuesday] = screen.getAllByRole('columnheader')
  expect(within(monday).getByTitle('Tracked 1h').textContent?.trim()).toBe('Tracked 1h')
  // Tuesday has an Event but no lane, so no total either.
  expect(within(tuesday).queryByTitle(/Tracked/)).toBeNull()
  expectNoPlannedTime()
})

test('a press in the Time entries view books a Time entry, never an Event (#134, #126)', async () => {
  localStorage.setItem('tca.weekView', 'entries')
  const calls = serve({ tracker: ada, entries: [mockups] })
  render(WeekView, { zone: 'UTC' })
  await screen.findByRole('button', { name: /Acme · Website/ })

  const grid = document.querySelector<HTMLElement>('.grid')!
  const HOUR = 60
  const WIDTH = 700
  grid.getBoundingClientRect = () => new DOMRect(0, 0, WIDTH, 24 * HOUR)
  // Tuesday has no Time entries, but the entries view's lane is every day.
  const tuesday = columns(weekDays('2026-12-16'), '2026-12-16')[1]
  const at = { clientX: ((tuesday.left + 2) / 100) * WIDTH, clientY: 12 * HOUR }
  await fireEvent.pointerDown(grid, { ...at, button: 0, pointerId: 1 })
  await fireEvent.pointerMove(grid, { ...at, clientY: 14 * HOUR, pointerId: 1 })
  await fireEvent.pointerUp(grid, { ...at, clientY: 14 * HOUR, pointerId: 1 })

  expect(await screen.findByRole('dialog', { name: /Book a Time entry in Clockodo/ })).toBeTruthy()
  expect(calls.map(([cmd]) => cmd)).not.toContain('create_event')
})

test('the Time tracking view offers no Event to track: no key or command (#568)', async () => {
  // Selected in the combined view first, where the command is offered.
  serve({ tracker: ada, entries: [mockups], occurrences: plannedWeek })
  render(WeekView, { zone: 'UTC' })
  await screen.findByText('Workshop')
  await fireEvent.keyDown(window, { key: 'Tab' })
  await fireEvent.keyDown(window, { key: 'k', ctrlKey: true })
  await fireEvent.input(screen.getByRole('combobox'), { target: { value: 'track' } })
  expect(screen.getByText(/Track “Workshop”/)).toBeTruthy()
  await fireEvent.keyDown(screen.getByRole('combobox'), { key: 'Escape' })

  await fireEvent.click(screen.getByRole('button', { name: 'Time tracking' }))
  await waitFor(() => expect(screen.queryByText('Workshop')).toBeNull())
  expectNoPlannedTime()
  // Tab is left to the browser, whose only stops on the lane are entries.
  const tab = new KeyboardEvent('keydown', { key: 'Tab', bubbles: true, cancelable: true })
  window.dispatchEvent(tab)
  expect(tab.defaultPrevented).toBe(false)
  const stops = [...document.querySelectorAll('.grid button')]
  expect(stops).toEqual(screen.getAllByRole('button', { name: /Acme · Website/ }))
  await fireEvent.keyDown(window, { key: 'c' })
  expect(screen.queryByRole('dialog')).toBeNull()

  await fireEvent.keyDown(window, { key: 'k', ctrlKey: true })
  await fireEvent.input(screen.getByRole('combobox'), { target: { value: 'track' } })
  expect(screen.queryByText(/Track “/)).toBeNull()
})

test('switching to Time tracking closes an open Event Track dialog (#568)', async () => {
  serve({ tracker: ada, entries: [mockups], occurrences: plannedWeek })
  render(WeekView, { zone: 'UTC' })
  await screen.findByRole('article', { name: /Workshop/ })
  await fireEvent.keyDown(window, { key: 'Tab' })
  await fireEvent.keyDown(window, { key: 'c' })
  expect(await screen.findByRole('dialog', { name: 'Track in Clockodo' })).toBeTruthy()

  await fireEvent.click(screen.getByRole('button', { name: 'Time tracking' }))
  await waitFor(() => expect(screen.queryByRole('dialog')).toBeNull())
})

test('the Calendar view has no Event tracking actions or markers, but keeps Time entry booking (#134, #218)', async () => {
  localStorage.setItem('tca.weekView', 'calendar')
  const calls = serve({
    tracker: ada,
    entries: [{ ...mockups, start: '2026-12-14T10:00:00Z', end: '2026-12-14T11:00:00Z' }],
    occurrences: [timed('Planning', '2026-12-14T10:00:00Z', '2026-12-14T11:00:00Z')],
  })
  render(WeekView, { zone: 'UTC' })
  const card = await screen.findByRole('article', { name: /Planning/ })
  expect(card.textContent).not.toContain('✓')
  expect(within(card).queryByTitle(/Tracked/)).toBeNull()
  expect(card.getAttribute('aria-label')).not.toContain('tracked')
  expect(screen.queryByRole('button', { name: /Acme · Website/ })).toBeNull()
  expect(refreshes(calls)).toEqual([])

  await fireEvent.keyDown(window, { key: 'Tab' })
  await fireEvent.keyDown(window, { key: 'c' })
  expect(screen.queryByRole('dialog')).toBeNull()

  await fireEvent.keyDown(window, { key: 'Enter' })
  const popover = await screen.findByRole('dialog', { name: 'Planning' })
  expect(within(popover).queryByRole('button', { name: /Track in Clockodo/ })).toBeNull()
  await fireEvent.keyDown(within(popover).getByLabelText('Title'), { key: 'Escape' })
  await waitFor(() => expect(screen.queryByRole('dialog')).toBeNull())

  await fireEvent.keyDown(window, { key: 'k', ctrlKey: true })
  await fireEvent.input(screen.getByRole('combobox'), { target: { value: 'view:' } })
  expect(screen.getByText('View: Calendar')).toBeTruthy()
  await fireEvent.input(screen.getByRole('combobox'), { target: { value: 'track' } })
  expect(screen.queryByText(/Track “Planning”/)).toBeNull()
  // Booking a Time entry needs no lane: the command stays offered (#218).
  await fireEvent.input(screen.getByRole('combobox'), { target: { value: 'new time' } })
  expect(screen.getByText('New Time entry')).toBeTruthy()
})

test('without a tracker a stored Time-entries view behaves as Calendar, with no switch (#134)', async () => {
  localStorage.setItem('tca.weekView', 'entries')
  serve({ tracker: null, entries: [mockups] })
  render(WeekView, { zone: 'UTC' })
  await screen.findByRole('button', { name: /Commands/ })
  expect(screen.queryByRole('button', { name: 'Time tracking' })).toBeNull()
  expect(screen.queryByRole('button', { name: /Acme · Website/ })).toBeNull()
})

test('a tracker that needs login keeps a stored Time-entries view, greyed (#134)', async () => {
  localStorage.setItem('tca.weekView', 'entries')
  serve({
    tracker: { ...ada, needsLogin: true },
    entries: [mockups],
    occurrences: [timed('Workshop', '2026-12-14T09:00:00Z', '2026-12-14T11:00:00Z')],
  })
  render(WeekView, { zone: 'UTC' })
  const run = await screen.findByRole('button', { name: /Acme · Website/ })
  expect(run.closest('.lane')?.classList.contains('stale')).toBe(true)
  expect(screen.getByRole('button', { name: 'Time tracking' }).getAttribute('aria-pressed')).toBe(
    'true',
  )
  expect(screen.queryByText('Workshop')).toBeNull()
  expectNoPlannedTime()
})

test('the keyboard reaches a run from the palette, and Enter there is the run’s, not the selected Event’s', async () => {
  serve({
    tracker: ada,
    entries: [mockups],
    occurrences: [timed('Workshop', '2026-12-14T09:00:00Z', '2026-12-14T11:00:00Z')],
  })
  render(WeekView, { zone: 'UTC' })
  const run = await screen.findByRole('button', { name: /Acme · Website/ })
  await screen.findByText('Workshop')
  await fireEvent.keyDown(window, { key: 'Tab' })

  await fireEvent.keyDown(window, { key: 'k', ctrlKey: true })
  await fireEvent.input(screen.getByRole('combobox'), { target: { value: 'go to time' } })
  await fireEvent.keyDown(screen.getByRole('combobox'), { key: 'Enter' })
  await waitFor(() => expect(document.activeElement).toBe(run))

  // The button's own Enter: the window leaves it alone.
  const enter = new KeyboardEvent('keydown', { key: 'Enter', bubbles: true, cancelable: true })
  run.dispatchEvent(enter)
  expect(enter.defaultPrevented).toBe(false)
  expect(screen.queryByRole('dialog', { name: /Workshop/ })).toBeNull()
})

test('leaving Calendar refreshes the Time entries it skipped (#134 review)', async () => {
  localStorage.setItem('tca.weekView', 'calendar')
  const calls = serve({
    tracker: ada,
    entries: [mockups],
    occurrences: [timed('Workshop', '2026-12-14T09:00:00Z', '2026-12-14T11:00:00Z')],
  })
  render(WeekView, { zone: 'UTC' })
  await screen.findByText('Workshop')
  await waitFor(() => expect(calls.map(([cmd]) => cmd)).toContain('get_clockodo_status'))
  expect(refreshes(calls)).toHaveLength(0)

  await fireEvent.click(screen.getByRole('button', { name: 'Calendar + Time tracking' }))
  await waitFor(() => expect(refreshes(calls)).toHaveLength(1))
})

test('switching to Calendar closes an open entry editor (#134 review)', async () => {
  localStorage.setItem('tca.weekView', 'entries')
  serve({ tracker: ada, entries: [mockups] })
  render(WeekView, { zone: 'UTC' })

  await fireEvent.click(await screen.findByRole('button', { name: /Acme · Website/ }))
  expect(await screen.findByRole('dialog')).toBeTruthy()
  await fireEvent.click(screen.getByRole('button', { name: 'Calendar' }))
  await waitFor(() => expect(screen.queryByRole('dialog')).toBeNull())
})

test('the view switch buttons keep Tab, Enter and Space (#134 review)', async () => {
  serve({
    tracker: ada,
    entries: [mockups],
    occurrences: [timed('Workshop', '2026-12-14T09:00:00Z', '2026-12-14T11:00:00Z')],
  })
  render(WeekView, { zone: 'UTC' })
  await screen.findByText('Workshop')

  const button = screen.getByRole('button', { name: 'Calendar' })
  button.focus()
  for (const key of ['Tab', 'Enter', ' ']) {
    const press = new KeyboardEvent('keydown', { key, bubbles: true, cancelable: true })
    button.dispatchEvent(press)
    expect(press.defaultPrevented).toBe(false)
  }
  // Tab moved no Event selection.
  expect(document.querySelector('.ev.selected')).toBeNull()
})

test('a view change cancels a pending lane press (#134 review)', async () => {
  localStorage.setItem('tca.weekView', 'entries')
  serve({ tracker: ada, entries: [mockups] })
  render(WeekView, { zone: 'UTC' })
  await screen.findByRole('button', { name: /Acme · Website/ })

  const grid = document.querySelector<HTMLElement>('.grid')!
  grid.getBoundingClientRect = () => new DOMRect(0, 0, 700, 24 * 60)
  const tuesday = columns(weekDays('2026-12-16'), '2026-12-16')[1]
  const at = { clientX: ((tuesday.left + 2) / 100) * 700, clientY: 12 * 60, pointerId: 1 }
  await fireEvent.pointerDown(grid, { ...at, button: 0 })
  await fireEvent.keyDown(window, { key: 'w' })
  await fireEvent.pointerUp(grid, at)

  await new Promise((resolve) => setTimeout(resolve))
  expect(screen.queryByRole('dialog', { name: /Book a Time entry in Clockodo/ })).toBeNull()
})

const holiday: AbsenceView = {
  id: 77,
  startDate: '2026-12-15',
  endDate: '2026-12-15',
  absenceType: 1,
  status: 'approved',
  halfDay: false,
  note: null,
  countDays: 1,
}

test('with no Calendar the lane draws Time entries and Absences, and books a manual entry', async () => {
  serve({ tracker: ada, entries: [mockups], calendars: [], absences: [holiday] })
  render(WeekView, { zone: 'UTC' })

  expect(await screen.findByRole('button', { name: /Acme · Website/ })).toBeTruthy()
  expect(await screen.findByRole('button', { name: /Holiday from quota/ })).toBeTruthy()
  // An Absence books as it does with Calendars.
  await fireEvent.keyDown(window, { key: 'a' })
  const absenceForm = await screen.findByRole('dialog', { name: 'Book an Absence in Clockodo' })
  await fireEvent.keyDown(absenceForm, { key: 'Escape' })
  await waitFor(() => expect(screen.queryByRole('dialog')).toBeNull())
  // The manual booking dialog behaves exactly as it does with Calendars.
  await fireEvent.keyDown(window, { key: 'b' })
  expect(await screen.findByRole('dialog', { name: /Book a Time entry in Clockodo/ })).toBeTruthy()
})

test('the No Calendars notice appears only once the empty list has loaded', async () => {
  let release!: () => void
  const calendarsGate = new Promise<void>((resolve) => (release = resolve))
  serve({ tracker: ada, calendars: [], calendarsGate })
  render(WeekView, { zone: 'UTC' })

  await screen.findByRole('button', { name: /Commands/ })
  expect(screen.queryByText(/No Calendars/)).toBeNull()
  release()
  expect(await screen.findByText(/No Calendars/)).toBeTruthy()
})

test('with no Calendar the chrome says so, hides calendar-only actions, and they return with one', async () => {
  localStorage.setItem('tca.weekView', 'calendar')
  const served: Served = { tracker: ada, entries: [mockups], calendars: [] }
  serve(served)
  const opened: unknown[] = []
  render(WeekView, {
    zone: 'UTC',
    onsettings: (_: Element | null, tab: string, focus?: string) => opened.push([tab, focus]),
  })

  // The stored Calendar view falls back to the Time entries, unstored-wise.
  expect(await screen.findByRole('button', { name: /Acme · Website/ })).toBeTruthy()
  expect(localStorage.getItem('tca.weekView')).toBe('calendar')
  expect(
    screen.getByRole('button', { name: 'Calendar + Time tracking' }).getAttribute('aria-pressed'),
  ).toBe('true')

  // The notice appears once the empty list has loaded, with a way to add one.
  expect((await screen.findByText(/No Calendars/)).closest('p')).toBeTruthy()
  await fireEvent.click(screen.getByRole('button', { name: 'Add an Account' }))
  // A public calendar needs no Account: subscribing is offered beside it.
  await fireEvent.click(screen.getByRole('button', { name: 'Subscribe to a public calendar' }))
  expect(opened).toEqual([
    ['accounts', undefined],
    ['accounts', 'subscribe'],
  ])
  // The legend stays empty instead of claiming placeholder Calendars.
  expect(screen.getByRole('list', { name: 'Calendars' }).children).toHaveLength(0)

  // Calendar view is visible but disabled, here and in the palette.
  const calendarButton = screen.getByRole('button', { name: 'Calendar' }) as HTMLButtonElement
  expect(calendarButton.disabled).toBe(true)
  await fireEvent.keyDown(window, { key: 'k', ctrlKey: true })
  const input = screen.getByRole('combobox', { name: 'Command' })
  await fireEvent.input(input, { target: { value: 'View: Calendar' } })
  expect(screen.getByRole('option', { name: 'View: Calendar' }).getAttribute('aria-disabled')).toBe(
    'true',
  )
  // Sync now is gone; what can work stays.
  await fireEvent.input(input, { target: { value: 'sync' } })
  expect(screen.queryByRole('option', { name: /Sync now/ })).toBeNull()
  await fireEvent.input(input, { target: { value: 'new time' } })
  expect(screen.getByRole('option', { name: /New Time entry/ })).toBeTruthy()
  await fireEvent.input(input, { target: { value: 'accounts' } })
  expect(screen.getByRole('option', { name: /Accounts/ })).toBeTruthy()
  // An Event still says what it needs instead of failing silently.
  await fireEvent.input(input, { target: { value: 'Standup mon 09-10' } })
  expect(screen.getByRole('option', { name: /^Create “Standup”/ })).toBeTruthy()
  await fireEvent.keyDown(input, { key: 'Enter' })
  expect(await screen.findByText('Add an Account first')).toBeTruthy()

  // A Calendar connected meanwhile brings the Calendar view and Sync now back.
  served.calendars = calendars
  await core!.emit('calendarChanged', null)
  await waitFor(() => expect(calendarButton.disabled).toBe(false))
  expect(calendarButton.getAttribute('aria-pressed')).toBe('true')
  await fireEvent.keyDown(window, { key: 'k', ctrlKey: true })
  await fireEvent.input(screen.getByRole('combobox', { name: 'Command' }), {
    target: { value: 'sync' },
  })
  expect(screen.getByRole('option', { name: /Sync now/ })).toBeTruthy()
})

test('with no Calendar w cycles only the Time-entry views', async () => {
  serve({ tracker: ada, entries: [mockups], calendars: [] })
  render(WeekView, { zone: 'UTC' })
  await screen.findByRole('button', { name: /Acme · Website/ })

  const pressed = (name: string) =>
    screen.getByRole('button', { name }).getAttribute('aria-pressed')
  expect(pressed('Calendar + Time tracking')).toBe('true')
  await fireEvent.keyDown(window, { key: 'w' })
  await waitFor(() => expect(pressed('Time tracking')).toBe('true'))
  await fireEvent.keyDown(window, { key: 'w' })
  await waitFor(() => expect(pressed('Calendar + Time tracking')).toBe('true'))
  expect(pressed('Calendar')).toBe('false')
})

test('a Calendar appearing ends the fallback with the same cleanup as a switch', async () => {
  localStorage.setItem('tca.weekView', 'calendar')
  const served: Served = { tracker: ada, entries: [mockups], calendars: [] }
  serve(served)
  render(WeekView, { zone: 'UTC' })

  // Open from the fallback's lane, which a Calendar would take away.
  await fireEvent.click(await screen.findByRole('button', { name: /Acme · Website/ }))
  expect(await screen.findByRole('dialog', { name: 'Edit a Time entry in Clockodo' })).toBeTruthy()

  served.calendars = calendars
  await core!.emit('calendarChanged', null)
  await waitFor(() => expect(screen.queryByRole('dialog')).toBeNull())
  const calendarView = screen.getByRole('button', { name: 'Calendar' })
  expect(calendarView.getAttribute('aria-pressed')).toBe('true')
  // The focused editor is gone: the keyboard lands on the switch that stays.
  await waitFor(() => expect(document.activeElement).toBe(calendarView))
})

test('a failed range read still retires the Occurrences of Calendars no longer listed', async () => {
  const served: Served = {
    tracker: ada,
    occurrences: [timed('Workshop', '2026-12-14T09:00:00Z', '2026-12-14T11:00:00Z')],
  }
  serve(served)
  render(WeekView, { zone: 'UTC' })
  await screen.findByText('Workshop')

  // The last Account goes: the list is authoritative and empty, the range read
  // fails. Its old rows must not stay drawn under No Calendars.
  served.calendars = []
  served.rangeError = new Error('store unavailable')
  await core!.emit('calendarChanged', null)
  expect(await screen.findByText(/No Calendars/)).toBeTruthy()
  await waitFor(() => expect(screen.queryByText('Workshop')).toBeNull())
})

test('Tab leaves Commands and the No Calendars action for the next control', async () => {
  serve({ tracker: ada, calendars: [] })
  render(WeekView, { zone: 'UTC', onsettings: () => {} })
  await screen.findByText(/No Calendars/)

  const tabLeaves = (element: Element) => {
    const press = new KeyboardEvent('keydown', { key: 'Tab', bubbles: true, cancelable: true })
    element.dispatchEvent(press)
    return !press.defaultPrevented
  }
  expect(tabLeaves(screen.getByRole('button', { name: /Commands/ }))).toBe(true)
  expect(tabLeaves(screen.getByRole('button', { name: 'Add an Account' }))).toBe(true)
})

test('with only Subscriptions the week shows and New Event says no writable Calendar is available', async () => {
  localStorage.setItem('tca.weekView', 'calendar')
  const subscriptionOnly = [
    { id: 7, accountId: null, name: 'Holidays', gone: false, readOnly: true, color: '#0b8fd6' },
  ] as unknown as typeof calendars
  serve({ tracker: null, entries: [], calendars: subscriptionOnly } as unknown as Served)
  render(WeekView, { zone: 'UTC', onsettings: () => {} })
  expect(await screen.findByRole('list', { name: 'Calendars' })).toBeTruthy()
  await vi.waitFor(() => expect(screen.queryByText(/No Calendars/)).toBeNull())
  await fireEvent.keyDown(window, { key: 'k', ctrlKey: true })
  const input = screen.getByRole('combobox', { name: 'Command' })
  await fireEvent.input(input, { target: { value: 'new event' } })
  const option = screen.getByRole('option', { name: /New Event/ })
  expect(option.textContent).toContain('no writable Calendar is available')
  expect(option.getAttribute('aria-disabled')).toBe('true')
  await fireEvent.input(input, { target: { value: 'subscribe' } })
  expect(screen.getByRole('option', { name: /Subscribe to a public calendar/ })).toBeTruthy()
})

test('Alt+↓ on a focused Time entry moves it one snap step and writes it (#508)', async () => {
  const calls = serve({ tracker: ada, entries: [mockups] })
  render(WeekView, { zone: 'UTC' })

  const run = await screen.findByRole('button', { name: /Acme · Website/ })
  run.focus()
  await fireEvent.keyDown(run, { key: 'ArrowDown', altKey: true })

  await waitFor(() => expect(calls.map(([cmd]) => cmd)).toContain('update_time_entry'))
  const [, args] = calls.find(([cmd]) => cmd === 'update_time_entry')!
  expect(args.edit).toMatchObject({
    entryId: 1,
    start: '2026-12-14T08:15:00Z',
    end: '2026-12-14T09:15:00Z',
  })
})

test('Alt+Shift+↓ on a focused Time entry resizes its end (#508)', async () => {
  const calls = serve({ tracker: ada, entries: [mockups] })
  render(WeekView, { zone: 'UTC' })

  const run = await screen.findByRole('button', { name: /Acme · Website/ })
  run.focus()
  await fireEvent.keyDown(run, { key: 'ArrowDown', altKey: true, shiftKey: true })

  await waitFor(() => expect(calls.map(([cmd]) => cmd)).toContain('update_time_entry'))
  const [, args] = calls.find(([cmd]) => cmd === 'update_time_entry')!
  expect(args.edit).toMatchObject({
    entryId: 1,
    start: '2026-12-14T08:00:00Z',
    end: '2026-12-14T09:15:00Z',
  })
})

test('repeated keyboard presses accumulate (#508)', async () => {
  const calls = serve({ tracker: ada, entries: [mockups] })
  render(WeekView, { zone: 'UTC' })

  const run = await screen.findByRole('button', { name: /Acme · Website/ })
  run.focus()
  await fireEvent.keyDown(run, { key: 'ArrowDown', altKey: true })
  await fireEvent.keyDown(run, { key: 'ArrowDown', altKey: true })

  await waitFor(() => expect(calls.filter(([cmd]) => cmd === 'update_time_entry')).toHaveLength(2))
  const edits = calls.filter(([cmd]) => cmd === 'update_time_entry').map(([, args]) => args)
  expect(edits.at(-1)!.edit).toMatchObject({
    start: '2026-12-14T08:30:00Z',
    end: '2026-12-14T09:30:00Z',
  })
})

test('quick presses chain each write from the answer before and keep the drawn span (#518)', async () => {
  const gates: Array<() => void> = []
  const updateGates = [0, 1, 2].map(() => new Promise<void>((resolve) => gates.push(resolve)))
  const calls = serve({ tracker: ada, entries: [mockups], storedText: 'Normalized', updateGates })
  render(WeekView, { zone: 'UTC' })

  const run = await screen.findByRole('button', { name: /Acme · Website/ })
  run.focus()
  const card = () => screen.getByRole('button', { name: /Acme · Website/ })
  for (let press = 0; press < 3; press++)
    await fireEvent.keyDown(card(), { key: 'ArrowDown', altKey: true })
  expect(timing(card())).toBe('08:45 · 1h')

  const updates = () => calls.filter(([cmd]) => cmd === 'update_time_entry')
  // Each landing write leaves the later presses drawn: no reload paints
  // the stored span over them in between.
  gates[0]()
  await waitFor(() => expect(updates()).toHaveLength(2))
  expect(timing(card())).toBe('08:45 · 1h')
  // A pull landing meanwhile paints the stored 08:15 under the drawn span.
  const ranges = () => calls.filter(([cmd]) => cmd === 'get_time_tracking_range').length
  const pulls = ranges()
  await core!.emit('timeEntriesChanged', null)
  await waitFor(() => expect(ranges()).toBeGreaterThan(pulls))
  await new Promise((resolve) => setTimeout(resolve))
  expect(timing(card())).toBe('08:45 · 1h')
  gates[1]()
  await waitFor(() => expect(updates()).toHaveLength(3))
  expect(timing(card())).toBe('08:45 · 1h')
  gates[2]()

  await waitFor(() => expect(screen.getByText(/Updated/)).toBeTruthy())
  expect(screen.queryByText('Error')).toBeNull()
  // The second and third writes expect what the tracker answered before.
  expect(
    updates().map(([, args]) => (args.edit as { expected: { text: string } }).expected.text),
  ).toEqual([mockups.text, 'Normalized', 'Normalized'])
  expect(updates().at(-1)![1].edit).toMatchObject({
    start: '2026-12-14T08:45:00Z',
    end: '2026-12-14T09:45:00Z',
  })
  await waitFor(() => expect(timing(card())).toBe('08:45 · 1h'))
})

test('a lost keyboard write reports once, drops the presses queued behind it and resyncs (#518)', async () => {
  let release!: () => void
  const calls = serve({
    tracker: ada,
    entries: [mockups],
    updateGate: new Promise<void>((resolve) => (release = resolve)),
    // Someone else moves the entry before the first write arrives: it loses.
    beforeUpdate: (entries) => {
      if (entries[0].start !== mockups.start) return
      Object.assign(entries[0], { start: '2026-12-14T10:00:00Z', end: '2026-12-14T11:00:00Z' })
    },
  })
  render(WeekView, { zone: 'UTC' })

  const run = await screen.findByRole('button', { name: /Acme · Website/ })
  run.focus()
  await fireEvent.keyDown(run, { key: 'ArrowDown', altKey: true })
  await fireEvent.keyDown(run, { key: 'ArrowDown', altKey: true })
  release()

  expect(await screen.findByText(/changed since it was loaded/)).toBeTruthy()
  await waitFor(() =>
    expect(timing(screen.getByRole('button', { name: /Acme · Website/ }))).toBe('10:00 · 1h'),
  )
  await new Promise((resolve) => setTimeout(resolve))
  expect(screen.getAllByText(/changed since it was loaded/)).toHaveLength(1)
  // The press behind the lost write never went out.
  expect(calls.filter(([cmd]) => cmd === 'update_time_entry')).toHaveLength(1)
})

test('a press while a lost keyboard write resyncs is refused, not sent from the stale span (#518 review)', async () => {
  let refreshed!: () => void
  const calls = serve({
    tracker: ada,
    entries: [mockups],
    refreshGate: new Promise<void>((resolve) => (refreshed = resolve)),
    beforeUpdate: (entries) => {
      if (entries[0].start !== mockups.start) return
      Object.assign(entries[0], { start: '2026-12-14T10:00:00Z', end: '2026-12-14T11:00:00Z' })
    },
  })
  render(WeekView, { zone: 'UTC' })

  const card = () => screen.getByRole('button', { name: /Acme · Website/ })
  await screen.findByRole('button', { name: /Acme · Website/ })
  await fireEvent.keyDown(card(), { key: 'ArrowDown', altKey: true })
  expect(await screen.findByText(/changed since it was loaded/)).toBeTruthy()
  await waitFor(() => expect(refreshes(calls)).not.toHaveLength(0))

  // The lane still draws the lost 08:15 while Clockodo is re-read.
  await fireEvent.keyDown(card(), { key: 'ArrowDown', altKey: true })
  expect(await screen.findByText('This Time entry is reloading from Clockodo')).toBeTruthy()
  refreshed()
  await waitFor(() => expect(timing(card())).toBe('10:00 · 1h'))
  await new Promise((resolve) => setTimeout(resolve))
  expect(calls.filter(([cmd]) => cmd === 'update_time_entry')).toHaveLength(1)
})

test('a drag cannot start between the queued keyboard writes of one entry (#518 review)', async () => {
  const gates: Array<() => void> = []
  const updateGates = [0, 1].map(() => new Promise<void>((resolve) => gates.push(resolve)))
  const calls = serve({ tracker: ada, entries: [mockups], updateGates })
  render(WeekView, { zone: 'UTC' })

  const card = () => screen.getByRole('button', { name: /Acme · Website/ })
  await screen.findByRole('button', { name: /Acme · Website/ })
  await fireEvent.keyDown(card(), { key: 'ArrowDown', altKey: true })
  await fireEvent.keyDown(card(), { key: 'ArrowDown', altKey: true })
  gates[0]()
  await waitFor(() => expect(calls.filter(([cmd]) => cmd === 'update_time_entry')).toHaveLength(2))

  // The first write landed, the second is still out: no drag reads the
  // drawn span as what Clockodo holds.
  const grid = document.querySelector<HTMLElement>('.grid')!
  grid.getBoundingClientRect = () => new DOMRect(0, 0, 700, 24 * 60)
  const column = columns(weekDays('2026-12-16'), '2026-12-16')[0]
  const x = ((column.left + column.width * 0.82) / 100) * 700
  await fireEvent.pointerDown(card(), { clientX: x, clientY: 8.75 * 60, button: 0, pointerId: 1 })
  await fireEvent.pointerMove(card(), { clientX: x, clientY: 10 * 60, pointerId: 1 })
  expect(screen.queryByTestId('entry-preview')).toBeNull()
  await fireEvent.pointerUp(card(), { clientX: x, clientY: 10 * 60, pointerId: 1 })
  gates[1]()
  await waitFor(() => expect(screen.getByText(/Updated/)).toBeTruthy())
  expect(calls.filter(([cmd]) => cmd === 'update_time_entry')).toHaveLength(2)
})

/** The ends an entry shows a resize handle for. */
const handles = (entry: Element) =>
  [...entry.querySelectorAll('.grip')].map((strip) =>
    strip.classList.contains('start') ? 'start' : 'end',
  )

test('each editable part of a run shows both resize handles at rest (#622)', async () => {
  serve({ tracker: ada, entries: [mockups, review] })
  render(WeekView, { zone: 'UTC' })
  const parts = await screen.findAllByRole('button', { name: /Acme · Website/ })
  expect(parts.map(handles)).toEqual([
    ['start', 'end'],
    ['start', 'end'],
  ])
  const bar = () => getComputedStyle(parts[0].querySelector('.bar')!)
  expect(bar()).toMatchObject({ width: '100%', height: 'min(3px, 67%)' })
  expect(bar().opacity || '1').toBe('1')
  for (const strip of parts[0].querySelectorAll('.grip')) {
    expect(strip.getAttribute('aria-hidden')).toBe('true')
    expect(getComputedStyle(strip).cursor).toBe('ns-resize')
  }
  // No tab stop of their own.
  expect(parts[0].querySelectorAll('button, [tabindex]')).toHaveLength(0)
})

test('an entry that cannot be resized shows no handles (#622)', async () => {
  // Locked on Monday; across midnight, from Tuesday on.
  const overnight = aTimeEntry({
    id: 7,
    start: '2026-12-16T23:00:00Z',
    end: '2026-12-17T01:00:00Z',
    customer: 'Globex',
  })
  serve({ tracker: { ...ada, editLock: '2026-12-15' }, entries: [mockups, overnight] })
  const { unmount } = render(WeekView, { zone: 'UTC' })
  await screen.findAllByRole('button', { name: /Globex/ })
  expect(document.querySelectorAll('.run').length).toBeGreaterThanOrEqual(3)
  expect(document.querySelectorAll('.run .grip')).toHaveLength(0)
  unmount()

  serve({ tracker: { ...ada, needsLogin: true }, entries: [mockups] })
  render(WeekView, { zone: 'UTC' })
  const stale = await screen.findByRole('button', { name: /Acme · Website/ })
  expect(handles(stale)).toEqual([])
})

test('the end pulled off a Time entry keeps its handle on the preview (#622)', async () => {
  serve({ tracker: ada, entries: [mockups] })
  render(WeekView, { zone: 'UTC' })
  const run = await screen.findByRole('button', { name: /Acme · Website/ })
  const grid = document.querySelector<HTMLElement>('.grid')!
  grid.getBoundingClientRect = () => new DOMRect(0, 0, 700, 24 * 60)
  const monday = columns(weekDays('2026-12-16'), '2026-12-16')[0]
  const clientX = ((monday.left + monday.width / 2) / 100) * 700
  run.getBoundingClientRect = () => new DOMRect(0, 8 * 60, 50, 60)
  await fireEvent.pointerDown(run, { clientX, clientY: 9 * 60, button: 0, pointerId: 1 })
  await fireEvent.pointerMove(grid, { clientX, clientY: 10 * 60, pointerId: 1 })
  expect(handles(await screen.findByTestId('entry-preview'))).toEqual(['end'])
  await fireEvent.pointerCancel(grid, { pointerId: 1 })

  // A move pulls neither end.
  await fireEvent.pointerDown(run, { clientX, clientY: 8.5 * 60, button: 0, pointerId: 1 })
  await fireEvent.pointerMove(grid, { clientX, clientY: 10 * 60, pointerId: 1 })
  expect(handles(await screen.findByTestId('entry-preview'))).toEqual([])
  await fireEvent.pointerCancel(grid, { pointerId: 1 })
})

test('a top-edge drag resizes a Time entry start, keeping its end, even with Ctrl (#550)', async () => {
  const calls = serve({ tracker: ada, entries: [mockups] })
  render(WeekView, { zone: 'UTC' })

  const run = await screen.findByRole('button', { name: /Acme · Website/ })
  const grid = document.querySelector<HTMLElement>('.grid')!
  grid.getBoundingClientRect = () => new DOMRect(0, 0, 700, 24 * 60)
  const monday = columns(weekDays('2026-12-16'), '2026-12-16')[0]
  const x = ((monday.left + monday.width / 2) / 100) * 700
  // The drawn entry is 08:00–09:00; its top strip is the start.
  run.getBoundingClientRect = () => new DOMRect(0, 8 * 60, 50, 60)
  await fireEvent.pointerDown(run, { clientX: x, clientY: 8 * 60, button: 0, pointerId: 1 })
  // Ctrl on an edge stays a resize, never a copy.
  await fireEvent.pointerMove(grid, { clientX: x, clientY: 8.5 * 60, pointerId: 1, ctrlKey: true })
  await fireEvent.pointerUp(grid, { clientX: x, clientY: 8.5 * 60, pointerId: 1, ctrlKey: true })

  await waitFor(() => expect(calls.map(([cmd]) => cmd)).toContain('update_time_entry'))
  const [, args] = calls.find(([cmd]) => cmd === 'update_time_entry')!
  expect(args.edit).toMatchObject({
    start: '2026-12-14T08:30:00Z',
    end: '2026-12-14T09:00:00Z',
  })
  expect(calls.map(([cmd]) => cmd)).not.toContain('create_time_entry')
})

test('a keyboard move may end at the closing midnight (#508, #513 review)', async () => {
  const late = aTimeEntry({
    id: 7,
    start: '2026-12-14T23:30:00Z',
    end: '2026-12-14T23:45:00Z',
  })
  const calls = serve({ tracker: ada, entries: [late] })
  render(WeekView, { zone: 'UTC' })

  const run = await screen.findByRole('button', { name: /Acme · Website/ })
  run.focus()
  await fireEvent.keyDown(run, { key: 'ArrowDown', altKey: true })

  await waitFor(() => expect(calls.map(([cmd]) => cmd)).toContain('update_time_entry'))
  const [, args] = calls.find(([cmd]) => cmd === 'update_time_entry')!
  expect(args.edit).toMatchObject({
    start: '2026-12-14T23:45:00Z',
    end: '2026-12-15T00:00:00Z',
  })
})

test('a day move keeps the wall clock across a DST change (#513 review)', async () => {
  // The week of the spring-forward: Sunday March 29th, 2026, in Berlin.
  vi.setSystemTime(new Date('2026-03-26T10:30:00Z'))
  const entry = aTimeEntry({
    id: 9,
    start: '2026-03-28T09:00:00Z',
    end: '2026-03-28T10:00:00Z',
  })
  const calls = serve({ tracker: ada, entries: [entry] })
  render(WeekView, { zone: 'Europe/Berlin' })

  const run = await screen.findByRole('button', { name: /Acme · Website/ })
  run.focus()
  await fireEvent.keyDown(run, { key: 'ArrowRight', altKey: true })

  await waitFor(() => expect(calls.map(([cmd]) => cmd)).toContain('update_time_entry'))
  const [, args] = calls.find(([cmd]) => cmd === 'update_time_entry')!
  // The day move skips the weekend as an Event's does, Saturday to Monday,
  // and 10:00–11:00 local stays put: an hour earlier in UTC on the CEST day.
  expect(args.edit).toMatchObject({
    start: '2026-03-30T08:00:00Z',
    end: '2026-03-30T09:00:00Z',
  })
})

test('a keyboard move onto a blocking Absence is refused and writes nothing (#513 review)', async () => {
  const calls = serve({
    tracker: ada,
    entries: [mockups],
    absences: [anAbsence({ startDate: '2026-12-15', endDate: '2026-12-15' })],
  })
  render(WeekView, { zone: 'UTC' })

  const run = await screen.findByRole('button', { name: /Acme · Website/ })
  run.focus()
  await fireEvent.keyDown(run, { key: 'ArrowRight', altKey: true })

  expect(await screen.findByText(/Cannot move work onto/)).toBeTruthy()
  expect(calls.map(([cmd]) => cmd)).not.toContain('update_time_entry')
})

test('a focused Time entry shows its keys in the status line (#508)', async () => {
  serve({ tracker: ada, entries: [mockups] })
  render(WeekView, { zone: 'UTC' })

  const run = await screen.findByRole('button', { name: /Acme · Website/ })
  run.focus()
  expect(await screen.findByText('Alt ←↑↓→')).toBeTruthy()
  expect(screen.getByText('Alt ⇧ ↑↓')).toBeTruthy()
  expect(screen.getByText('Mon 14 Dec 08:00–09:00')).toBeTruthy()

  run.blur()
  await waitFor(() => expect(screen.queryByText('Alt ⇧ ↑↓')).toBeNull())
})

test('the status line follows a keyboard move (#516 review)', async () => {
  // The tracker stores a span other than the one it answers with: the
  // optimistic and result patches show 08:15–09:15, so only the reload
  // can produce 08:30–09:30.
  serve({
    tracker: ada,
    entries: [mockups],
    storedSpan: { start: '2026-12-14T08:30:00Z', end: '2026-12-14T09:30:00Z' },
  })
  render(WeekView, { zone: 'UTC' })

  const run = await screen.findByRole('button', { name: /Acme · Website/ })
  run.focus()
  expect(await screen.findByText('Mon 14 Dec 08:00–09:00')).toBeTruthy()
  await fireEvent.keyDown(run, { key: 'ArrowDown', altKey: true })
  // Derived from the reloaded entries, not the object captured at focus.
  expect(await screen.findByText('Mon 14 Dec 08:30–09:30')).toBeTruthy()
})

test('switching views clears the entry status (#516 CodeRabbit)', async () => {
  serve({ tracker: ada, entries: [mockups] })
  render(WeekView, { zone: 'UTC' })

  const run = await screen.findByRole('button', { name: /Acme · Website/ })
  run.focus()
  expect(await screen.findByText('Alt ⇧ ↑↓')).toBeTruthy()
  // WebKit fires no blur for a removed button: leaving the view clears it.
  await fireEvent.keyDown(window, { key: 'w' })
  await waitFor(() => expect(screen.queryByText('Alt ⇧ ↑↓')).toBeNull())
})

test('hiding the weekend clears the status of a focused weekend entry (#516 CodeRabbit)', async () => {
  // Saturday December 19th, drawn by default.
  const saturday = aTimeEntry({
    id: 11,
    start: '2026-12-19T08:00:00Z',
    end: '2026-12-19T09:00:00Z',
  })
  serve({ tracker: ada, entries: [saturday] })
  render(WeekView, { zone: 'UTC' })

  const run = await screen.findByRole('button', { name: /Acme · Website/ })
  run.focus()
  expect(await screen.findByText('Alt ⇧ ↑↓')).toBeTruthy()
  await fireEvent.keyDown(window, { key: 'W', shiftKey: true })
  await waitFor(() => expect(screen.queryByText('Alt ⇧ ↑↓')).toBeNull())
  // The removed button took the focus with it: it is handed back.
  await waitFor(() => expect(document.activeElement?.closest('.viewswitch')).toBeTruthy())
})

test('hiding the weekend clears the status of a focused weekend part (#516 review)', async () => {
  // Friday 23:00 to Saturday 01:00: two drawn parts share the entry's id,
  // and the focused one is Saturday's while the entry starts on Friday.
  const overnight = aTimeEntry({
    id: 12,
    start: '2026-12-18T23:00:00Z',
    end: '2026-12-19T01:00:00Z',
  })
  serve({ tracker: ada, entries: [overnight] })
  render(WeekView, { zone: 'UTC' })

  const parts = await screen.findAllByRole('button', { name: /Acme · Website/ })
  parts.at(-1)!.focus() // Saturday's part, drawn after Friday's
  expect(await screen.findByText(/read-only/)).toBeTruthy()
  // The status names the whole entry, both days.
  expect(screen.getByText('Fri 18 Dec 23:00–Sat 19 Dec 01:00')).toBeTruthy()
  await fireEvent.keyDown(window, { key: 'W', shiftKey: true })
  await waitFor(() => expect(screen.queryByText(/read-only/)).toBeNull())
})

test('closing a Time entry editor gives the keyboard back to the entry', async () => {
  serve({ tracker: ada, entries: [mockups] })
  render(WeekView, { zone: 'UTC' })

  const run = await screen.findByRole('button', { name: /Acme · Website/ })
  run.click()
  // The click itself selects it: neither jsdom nor WebKit focuses a button
  // on click, so only the handler can.
  expect(document.activeElement).toBe(run)
  await screen.findByRole('dialog', { name: 'Edit a Time entry in Clockodo' })
  await fireEvent.keyDown(document.querySelector('.track')!, { key: 'Escape' })
  await waitFor(() => expect(screen.queryByRole('dialog')).toBeNull())
  // A click selected it (WebKit does not focus buttons) and closing the
  // editor hands the keyboard back.
  await waitFor(() => expect(document.activeElement?.getAttribute('data-key')).toBe('lane:1'))
})

test('a save dismissed outside does not steal focus after its editor was reopened (#517 review)', async () => {
  let releaseUpdate!: () => void
  const calls = serve({
    tracker: ada,
    entries: [mockups, review],
    updateGate: new Promise<void>((resolve) => (releaseUpdate = resolve)),
  })
  render(WeekView, { zone: 'UTC' })

  // A opens, saves, and is dismissed by an outside press while saving.
  const a = await screen.findByRole('button', { name: /Mockups/ })
  a.click()
  await screen.findByRole('dialog', { name: 'Edit a Time entry in Clockodo' })
  await fireEvent.click(await screen.findByRole('button', { name: /^Save/ }))
  await fireEvent.pointerDown(document.body)
  await waitFor(() => expect(screen.queryByRole('dialog')).toBeNull())

  // A is reopened before its first answer arrives: the older save must not
  // return focus, nor close the newer editor.
  a.click()
  await screen.findByRole('dialog', { name: 'Edit a Time entry in Clockodo' })
  releaseUpdate()
  await waitFor(() => expect(calls.map(([cmd]) => cmd)).toContain('update_time_entry'))
  await new Promise((resolve) => setTimeout(resolve))
  expect(document.activeElement).not.toBe(a)
  // The reopened editor is still the open one: the old answer left it be.
  expect(screen.getByRole('dialog', { name: 'Edit a Time entry in Clockodo' })).toBeTruthy()
})

test('the Time tracking view keeps Absences beside tracked-only totals (#568)', async () => {
  localStorage.setItem('tca.weekView', 'entries')
  serve({ tracker: ada, entries: [mockups], absences: [holiday], occurrences: plannedWeek })
  render(WeekView, { zone: 'UTC' })

  expect(await screen.findByRole('button', { name: /Holiday from quota, approved/ })).toBeTruthy()
  expect(screen.getByTitle('Cannot book work: Holiday from quota')).toBeTruthy()
  expect(screen.getByTitle('Tracked 1h')).toBeTruthy()
  expectNoPlannedTime()
})

test('a locked day in the Time tracking view still refuses a booking (#568)', async () => {
  localStorage.setItem('tca.weekView', 'entries')
  const calls = serve({
    tracker: { ...ada, editLock: '2026-12-16' },
    entries: [mockups],
    occurrences: plannedWeek,
  })
  render(WeekView, { zone: 'UTC' })
  await screen.findByRole('button', { name: /Acme · Website/ })
  expectNoPlannedTime()

  const grid = document.querySelector<HTMLElement>('.grid')!
  const HOUR = 60
  const WIDTH = 700
  grid.getBoundingClientRect = () => new DOMRect(0, 0, WIDTH, 24 * HOUR)
  const press = async (day: number) => {
    const column = columns(weekDays('2026-12-16'), '2026-12-16')[day]
    const at = { clientX: ((column.left + 2) / 100) * WIDTH, clientY: 12 * HOUR }
    const surface = day < 2 ? document.querySelectorAll('.edit-lock')[day] : grid
    await fireEvent.pointerDown(surface, { ...at, button: 0, pointerId: 1 })
    await fireEvent.pointerUp(grid, { ...at, button: 0, pointerId: 1 })
  }
  await press(1)
  expect(screen.queryByRole('dialog')).toBeNull()
  expect(calls.map(([cmd]) => cmd)).not.toContain('book_time_entry')
  // The same press on an unlocked day books, so the refusal is the lock's.
  await press(2)
  expect(await screen.findByRole('dialog', { name: /Book a Time entry in Clockodo/ })).toBeTruthy()
})

test('an Event revealed over the Time tracking view offers no tracking (#568)', async () => {
  localStorage.setItem('tca.weekView', 'entries')
  serve({ tracker: ada, entries: [mockups], occurrences: plannedWeek })
  render(WeekView, { zone: 'UTC' })
  await screen.findByRole('button', { name: /Acme · Website/ })

  // A Reminder opens its Event in whichever view is showing.
  await core!.emit('openOccurrence', plannedWeek[0].id)
  const popover = await screen.findByRole('dialog')
  expect(popover.textContent).not.toMatch(/Track/)
  await fireEvent.keyDown(within(popover).getByLabelText('Title'), { key: 'Escape' })
  await waitFor(() => expect(screen.queryByRole('dialog')).toBeNull())

  await fireEvent.keyDown(window, { key: 'c' })
  expect(screen.queryByRole('dialog', { name: /Track/ })).toBeNull()
  await fireEvent.keyDown(window, { key: 'k', ctrlKey: true })
  await fireEvent.input(screen.getByRole('combobox'), { target: { value: 'track' } })
  expect(screen.queryByText(/Track “/)).toBeNull()
})

test('a run is still edited from the Time tracking view (#568)', async () => {
  localStorage.setItem('tca.weekView', 'entries')
  const calls = serve({ tracker: ada, entries: [mockups], occurrences: plannedWeek })
  render(WeekView, { zone: 'UTC' })
  const run = await screen.findByRole('button', { name: /Acme · Website/ })
  run.focus()
  await fireEvent.keyDown(run, { key: 'ArrowDown', altKey: true })
  await waitFor(() => expect(calls.map(([cmd]) => cmd)).toContain('update_time_entry'))
  const [, args] = calls.find(([cmd]) => cmd === 'update_time_entry')!
  expect(args.edit).toMatchObject({ entryId: mockups.id, start: '2026-12-14T08:15:00Z' })
})

/** The week header's summary, or `null`: what is seen, and what is heard. */
function weekSummary() {
  const summary = screen.queryByTitle(/^Tracked this week/)
  if (!summary) return null
  const heard = summary.querySelector('.sronly')?.textContent
  expect(summary.title).toBe(heard)
  return { seen: summary.querySelector('[aria-hidden="true"]')?.textContent, heard }
}

test('the week header sums the booked hours against the week’s Target hours (#601)', async () => {
  localStorage.setItem('tca.weekView', 'entries')
  const HOUR = 3_600_000
  serve({
    tracker: ada,
    entries: [
      // Monday 08:00–09:30, the overlapped half hour counted once.
      mockups,
      aTimeEntry({
        id: 2,
        start: '2026-12-14T08:30:00Z',
        end: '2026-12-14T09:30:00Z',
        customer: 'Globex',
      }),
      // Overnight, an hour on each day.
      aTimeEntry({ id: 3, start: '2026-12-15T23:00:00Z', end: '2026-12-16T01:00:00Z' }),
      // On the weekend.
      aTimeEntry({
        id: 4,
        start: '2026-12-19T10:00:00Z',
        end: '2026-12-19T11:00:00Z',
        customer: 'Initech',
      }),
    ],
    targets: [14, 15, 16, 17, 18, 19].map((day) => ({
      date: `2026-12-${day}`,
      ms: day === 19 ? 0 : 7.5 * HOUR,
    })),
  })
  render(WeekView, { zone: 'UTC' })

  const saturday = await screen.findByRole('button', { name: /Initech/ })
  expect(weekSummary()).toEqual({
    seen: '4h 30m of 37h 30m',
    heard: 'Tracked this week: 4h 30m of 37h 30m target',
  })

  saturday.focus()
  await fireEvent.keyDown(saturday, { key: 'ArrowDown', altKey: true, shiftKey: true })
  await waitFor(() => expect(weekSummary()?.seen).toBe('4h 45m of 37h 30m'))

  // Hiding the weekend hides columns, never booked hours.
  await fireEvent.keyDown(window, { key: 'k', ctrlKey: true })
  await fireEvent.input(screen.getByRole('combobox'), { target: { value: 'weekend' } })
  await fireEvent.keyDown(screen.getByRole('combobox'), { key: 'Enter' })
  await waitFor(() => expect(screen.getAllByRole('columnheader')).toHaveLength(5))
  expect(weekSummary()?.seen).toBe('4h 45m of 37h 30m')

  // The Time tracking view's alone.
  await fireEvent.click(screen.getByRole('button', { name: 'Calendar' }))
  expect(weekSummary()).toBeNull()
  await fireEvent.click(screen.getByRole('button', { name: 'Calendar + Time tracking' }))
  expect(weekSummary()).toBeNull()
})

test('the week summary tells no Target hours from a target of zero (#601)', async () => {
  localStorage.setItem('tca.weekView', 'entries')
  const served: Served = { tracker: ada }
  serve(served)
  const { unmount } = render(WeekView, { zone: 'UTC' })
  await waitFor(() => expect(weekSummary()).toEqual({ seen: '0m', heard: 'Tracked this week: 0m' }))
  unmount()

  served.targets = [{ date: '2026-12-14', ms: 0 }]
  render(WeekView, { zone: 'UTC' })
  await waitFor(() => expect(weekSummary()?.seen).toBe('0m of 0m'))
})

test('without a Time tracker the Time tracking view has no week summary (#601)', async () => {
  localStorage.setItem('tca.weekView', 'entries')
  const calls = serve({ tracker: null, targets: [{ date: '2026-12-14', ms: 1 }] })
  render(WeekView, { zone: 'UTC' })
  await waitFor(() => expect(calls.map(([cmd]) => cmd)).toContain('get_time_tracking_range'))
  await waitFor(() => expect(calls.map(([cmd]) => cmd)).toContain('get_clockodo_status'))
  expect(weekSummary()).toBeNull()
})
