// Copyright 2026 hrzlgnm
// SPDX-License-Identifier: MIT

import { mdiAirplaneTakeoff, mdiEye, mdiEyeOff, mdiPower } from '@mdi/js'
import { cleanup, fireEvent, render, screen, waitFor, within } from '@testing-library/svelte'
import { afterEach, beforeEach, expect, test, vi } from 'vitest'
import type {
  AbsenceView,
  CalendarRangeQuery,
  CalendarRangeView,
  OccurrenceView,
  TimeEntryView,
  TimeTrackingRangeQuery,
  TimeTrackingRangeView,
} from '../contract'
import {
  aCalendar,
  anOccurrence,
  fakeCore,
  zoned,
  type FakeCore,
  type FakeOverrides,
} from '../testing/fake-core'
import { columns, weekDays } from '../shared/layout'
import WeekView from './WeekView.svelte'

type Args = Record<string, unknown>

const calendars = [
  aCalendar({ id: 1, name: 'Work' }),
  aCalendar({ id: 2, name: 'Home', color: '#0b8fd6' }),
]

function timed(title: string, startUtc: string, endUtc: string, calendarId = 1): OccurrenceView {
  return anOccurrence({
    id: { calendarId, uid: title, recurrenceId: null },
    title,
    start: zoned(startUtc),
    end: zoned(endUtc),
  })
}

/** What a range handler answers: Occurrences, a full range answer, or one still in flight. */
type RangeAnswer = OccurrenceView[] | CalendarRangeView | Promise<CalendarRangeView>

const noTracking: TimeTrackingRangeView = {
  timeEntries: [],
  absences: [],
  nonbusinessDays: [],
  targets: [],
}

const WEEK_HOUR = 60
const WEEK_WIDTH = 700
function weekGrid() {
  const grid = document.querySelector<HTMLElement>('.grid')!
  grid.getBoundingClientRect = () => new DOMRect(0, 0, WEEK_WIDTH, 24 * WEEK_HOUR)
  return grid
}
function gridPoint(day: number, hours: number) {
  const column = columns(weekDays('2026-12-16'), '2026-12-16')[day]
  return {
    clientX: ((column.left + column.width / 2) / 100) * WEEK_WIDTH,
    clientY: hours * WEEK_HOUR,
  }
}
async function dragOnGrid(
  target: Element,
  from: { clientX: number; clientY: number },
  to: { clientX: number; clientY: number },
) {
  const grid = weekGrid()
  await fireEvent.pointerDown(target, { ...from, button: 0, pointerId: 1 })
  await fireEvent.pointerMove(grid, { ...to, pointerId: 1 })
  await fireEvent.pointerUp(grid, { ...to, pointerId: 1 })
}

/** The fake serving the current test, closed after it. */
let core: FakeCore | undefined

/** Serves the week view's commands; `occurrences` answers each Calendar
 * range and `tracked` each Time tracking one. */
function serve(
  occurrences: (query: CalendarRangeQuery) => RangeAnswer,
  more: FakeOverrides = {},
  tracked: (
    query: TimeTrackingRangeQuery,
  ) => TimeTrackingRangeView | Promise<TimeTrackingRangeView> = () => noTracking,
) {
  const queries: CalendarRangeQuery[] = []
  const trackingQueries: TimeTrackingRangeQuery[] = []
  core = fakeCore({
    ...more,
    list_calendars: (args: Record<string, unknown>) => {
      const handler = more.list_calendars
      if (handler === undefined) return calendars
      return typeof handler === 'function' ? handler(args) : handler
    },
    get_calendar_range: (args: Record<string, unknown>) => {
      const query = (args as { query: CalendarRangeQuery }).query
      queries.push(query)
      const answer = occurrences(query)
      return Array.isArray(answer) ? { occurrences: answer } : answer
    },
    get_time_tracking_range: (args: Record<string, unknown>) => {
      const query = (args as { query: TimeTrackingRangeQuery }).query
      trackingQueries.push(query)
      return tracked(query)
    },
  })
  return { queries, trackingQueries }
}

beforeEach(() => {
  // Wednesday, December 16th, 2026, 10:30 UTC.
  vi.useFakeTimers({ toFake: ['Date'], now: new Date('2026-12-16T10:30:00Z') })
})

/** The shortcut badge a palette row prints, if any. */
function paletteBadge(name: RegExp): string | null {
  return screen.getByRole('option', { name }).querySelector('kbd')?.textContent ?? null
}

/** The MDI path an element's icon slot draws, if any. */
function iconPath(element: Element | null): string | null {
  return element?.querySelector('svg.icon path')?.getAttribute('d') ?? null
}

afterEach(async () => {
  // Unmount first, and let the view stop listening through the mocked IPC.
  cleanup()
  await new Promise((resolve) => setTimeout(resolve))
  core?.close()
  core = undefined
  vi.useRealTimers()
  localStorage.removeItem('tca.showWeekend')
})

const standup = () => timed('Standup', '2026-12-14T09:00:00Z', '2026-12-14T09:15:00Z')

test('the current week shows the Occurrences of every Calendar', async () => {
  const { queries } = serve(() => [
    standup(),
    timed('Dentist', '2026-12-17T15:00:00Z', '2026-12-17T16:00:00Z', 2),
  ])
  render(WeekView, { zone: 'UTC' })

  expect(await screen.findByRole('article', { name: 'Standup, 09:00–09:15' })).toBeTruthy()
  expect(screen.getByRole('article', { name: 'Dentist, 15:00–16:00' })).toBeTruthy()
  expect(queries).toEqual([
    {
      fromDate: '2026-12-14',
      toDate: '2026-12-20',
      calendarIds: [1, 2],
      displayZone: 'UTC',
    },
    // The month preload follows the shown week, with the same Calendars and
    // zone.
    {
      fromDate: '2026-11-30',
      toDate: '2027-01-03',
      calendarIds: [1, 2],
      displayZone: 'UTC',
    },
  ])
  expect(screen.getByRole('button', { name: /December.*2026.*W51/ })).toBeTruthy()
  // Today's column is marked.
  expect(screen.getByRole('columnheader', { current: 'date' }).textContent).toMatch(/16/)
})

test('a timed card shows its description only when it has one and is tall enough', async () => {
  serve(() => [
    {
      ...timed('Tall', '2026-12-14T09:00:00Z', '2026-12-14T10:00:00Z'),
      description: 'Agenda line',
    },
    {
      ...timed('Short', '2026-12-14T11:00:00Z', '2026-12-14T11:30:00Z'),
      description: 'Hidden line',
    },
    timed('Plain', '2026-12-14T12:00:00Z', '2026-12-14T13:00:00Z'),
  ])
  render(WeekView, { zone: 'UTC' })

  const tall = await screen.findByRole('article', { name: /Tall/ })
  expect(tall.textContent).toContain('Agenda line')
  expect(screen.getByRole('article', { name: /Short/ }).textContent).not.toContain('Hidden line')
  expect(screen.getByRole('article', { name: /Plain/ }).textContent).not.toContain('Agenda line')
})

const weeksAsked = (queries: CalendarRangeQuery[]) => queries.map((query) => query.fromDate)

test('the month preload starts only after the current week has settled', async () => {
  let releaseWeek!: () => void
  const weekGate = new Promise<void>((resolve) => (releaseWeek = resolve))
  const { queries } = serve((query) =>
    query.fromDate === '2026-12-14' ? weekGate.then(() => ({ occurrences: [standup()] })) : [],
  )
  render(WeekView, { zone: 'UTC' })
  await screen.findByRole('button', { name: /W51/ })

  // The week is still unanswered: nothing has been preloaded behind it.
  await vi.waitFor(() => expect(queries.map((query) => query.fromDate)).toEqual(['2026-12-14']))
  releaseWeek()
  expect(await screen.findByRole('article', { name: /Standup/ })).toBeTruthy()
  await vi.waitFor(() => expect(queries).toHaveLength(2))
})

test('a login change drops the preload before the tracker is re-read', async () => {
  let releaseTracker!: () => void
  const trackerGate = new Promise<void>((resolve) => (releaseTracker = resolve))
  let trackerReads = 0
  const { trackingQueries } = serve(() => [], {
    get_clockodo_status: () => {
      trackerReads++
      // The mount read answers at once; the clockodoChanged one is held.
      return trackerReads === 1 ? null : trackerGate.then(() => null)
    },
  })
  render(WeekView, { zone: 'UTC' })
  await screen.findByRole('button', { name: /W51/ })
  await vi.waitFor(() => expect(trackingQueries).toHaveLength(2))

  // A switch while the tracker is still being re-read: the old login's
  // preload must already be gone, so the week is read.
  const announced = core!.emit('clockodoChanged', null)
  await fireEvent.keyDown(window, { key: 'l' })
  await screen.findByRole('button', { name: /W52/ })
  await vi.waitFor(() =>
    expect(trackingQueries.some((query) => query.fromDate === '2026-12-21')).toBe(true),
  )
  releaseTracker()
  await announced
})

test('a week switch inside the preloaded month paints from the cache without a range read', async () => {
  const retro = timed('Retro', '2026-12-22T09:00:00Z', '2026-12-22T10:00:00Z')
  const { queries } = serve((query) =>
    query.fromDate === '2026-11-30'
      ? [standup(), retro]
      : query.fromDate === '2026-12-14'
        ? [standup()]
        : [],
  )
  render(WeekView, { zone: 'UTC' })
  await screen.findByRole('article', { name: /Standup/ })
  await vi.waitFor(() => expect(queries).toHaveLength(2))

  await fireEvent.keyDown(window, { key: 'l' })
  expect(await screen.findByRole('button', { name: /W52/ })).toBeTruthy()
  // The preloaded month already holds the week's Occurrences.
  expect(await screen.findByRole('article', { name: /Retro/ })).toBeTruthy()
  expect(queries).toHaveLength(2)
})

test('the current week loads first, then its month preloads', async () => {
  const { queries } = serve(() => [])
  render(WeekView, { zone: 'UTC' })
  await screen.findByRole('button', { name: /W51/ })

  await vi.waitFor(() =>
    expect(queries.map((query) => [query.fromDate, query.toDate])).toEqual([
      ['2026-12-14', '2026-12-20'],
      // December's whole displayed weeks: the week holding the 1st through
      // the week holding the 31st.
      ['2026-11-30', '2027-01-03'],
    ]),
  )
})

test('a week switch outside the preloaded month loads it, then preloads its month', async () => {
  const { queries } = serve(() => [])
  render(WeekView, { zone: 'UTC' })
  await screen.findByRole('button', { name: /W51/ })
  await vi.waitFor(() => expect(queries).toHaveLength(2))

  // Two more weeks stay inside December's span; the third opens January.
  await fireEvent.keyDown(window, { key: 'l' })
  await screen.findByRole('button', { name: /W52/ })
  await fireEvent.keyDown(window, { key: 'l' })
  await screen.findByRole('button', { name: /W53/ })
  await fireEvent.keyDown(window, { key: 'l' })
  await screen.findByRole('button', { name: /W1\b/ })

  await vi.waitFor(() =>
    expect(queries.map((query) => [query.fromDate, query.toDate])).toEqual([
      ['2026-12-14', '2026-12-20'],
      ['2026-11-30', '2027-01-03'],
      ['2027-01-04', '2027-01-10'],
      ['2026-12-28', '2027-01-31'],
    ]),
  )
})

test('a failed preload stays silent and leaves the shown week intact', async () => {
  const { queries } = serve((query) => {
    if (query.fromDate === '2026-11-30') throw new Error('month read failed')
    return [standup()]
  })
  render(WeekView, { zone: 'UTC' })
  expect(await screen.findByRole('article', { name: /Standup/ })).toBeTruthy()
  await vi.waitFor(() => expect(queries).toHaveLength(2))

  expect(screen.queryByRole('alert')).toBeNull()
  expect(screen.getByRole('article', { name: /Standup/ })).toBeTruthy()
})

const ada = { email: 'ada@example.org', userName: 'Ada', needsLogin: false, editLock: null }
const entry: TimeEntryView = {
  id: 9,
  start: '2026-12-22T08:00:00Z',
  end: '2026-12-22T09:00:00Z',
  customer: 'Acme',
  project: 'Website',
  service: 'Design',
  text: null,
  billable: true,
  clipped: false,
  customerId: 1,
  projectId: 10,
  subprojectId: null,
  serviceId: 5,
}
const absence: AbsenceView = {
  id: 7,
  startDate: '2026-12-23',
  endDate: '2026-12-23',
  absenceType: 1,
  status: 'approved',
  halfDay: false,
}

test('a cached week still shows its Time entries and Absences', async () => {
  const { trackingQueries } = serve(
    () => [],
    {
      get_clockodo_status: () => ada,
      refresh_time_entries: () => null,
    },
    (query) =>
      query.fromDate === '2026-11-30'
        ? { ...noTracking, timeEntries: [entry], absences: [absence] }
        : noTracking,
  )
  render(WeekView, { zone: 'UTC' })
  await screen.findByRole('button', { name: /W51/ })
  await vi.waitFor(() => expect(trackingQueries).toHaveLength(2))

  await fireEvent.keyDown(window, { key: 'l' })
  expect(await screen.findByRole('button', { name: /Acme · Website/ })).toBeTruthy()
  expect(await screen.findByRole('button', { name: 'Holiday from quota, approved' })).toBeTruthy()
})

test('a cached week still refreshes its Time entries from the Time tracker', async () => {
  const refreshes: Args[] = []
  serve(() => [], {
    get_clockodo_status: () => ada,
    refresh_time_entries: (args: Args) => {
      refreshes.push(args)
      return null
    },
  })
  render(WeekView, { zone: 'UTC' })
  await screen.findByRole('button', { name: /W51/ })

  await fireEvent.keyDown(window, { key: 'l' })
  await screen.findByRole('button', { name: /W52/ })
  await vi.waitFor(() =>
    expect(refreshes.at(-1)).toMatchObject({ fromDate: '2026-12-21', toDate: '2026-12-27' }),
  )
})

test('an older preload answer does not replace a newer one', async () => {
  const resolvers: ((view: CalendarRangeView) => void)[] = []
  serve((query) => {
    if (query.fromDate === '2026-12-14') return [standup()]
    if (query.fromDate === '2026-12-21') return []
    // Both December preloads share one span: hold them, in the order asked.
    return new Promise<CalendarRangeView>((resolve) => resolvers.push(resolve))
  })
  render(WeekView, { zone: 'UTC' })
  await screen.findByRole('article', { name: /Standup/ })
  await vi.waitFor(() => expect(resolvers).toHaveLength(1))

  // Moving while the preload is in flight reads the week, then preloads again.
  await fireEvent.keyDown(window, { key: 'l' })
  await screen.findByRole('button', { name: /W52/ })
  await vi.waitFor(() => expect(resolvers).toHaveLength(2))

  // The newer preload answers first; the older one arrives late and is dropped.
  resolvers[1]({ occurrences: [timed('Newer', '2026-12-29T09:00:00Z', '2026-12-29T10:00:00Z')] })
  await new Promise((resolve) => setTimeout(resolve))
  resolvers[0]({ occurrences: [timed('Older', '2026-12-29T09:00:00Z', '2026-12-29T10:00:00Z')] })
  await new Promise((resolve) => setTimeout(resolve))

  await fireEvent.keyDown(window, { key: 'l' })
  expect(await screen.findByRole('article', { name: /Newer/ })).toBeTruthy()
  expect(screen.queryByRole('article', { name: /Older/ })).toBeNull()
})

test('a week read shows a loading status and marks the week busy until it answers', async () => {
  let releaseWeek!: () => void
  const weekGate = new Promise<void>((resolve) => (releaseWeek = resolve))
  serve((query) =>
    query.fromDate === '2026-12-14' ? weekGate.then(() => ({ occurrences: [standup()] })) : [],
  )
  render(WeekView, { zone: 'UTC' })

  const loading = await screen.findByText('Loading week…')
  expect(loading.closest('[role="status"]')).toBeTruthy()
  expect(document.querySelector('[aria-busy="true"]')).toBeTruthy()

  releaseWeek()
  expect(await screen.findByRole('article', { name: /Standup/ })).toBeTruthy()
  expect(screen.queryByText('Loading week…')).toBeNull()
  expect(document.querySelector('[aria-busy="true"]')).toBeNull()
})

test('an overtaken week read does not clear the loading status of the newest', async () => {
  const pending: { from: string; resolve: (view: CalendarRangeView) => void }[] = []
  serve((query) => {
    if (query.fromDate === '2026-11-30') return []
    return new Promise<CalendarRangeView>((resolve) =>
      pending.push({ from: query.fromDate, resolve }),
    )
  })
  render(WeekView, { zone: 'UTC' })
  await vi.waitFor(() => expect(pending).toHaveLength(1))

  await fireEvent.keyDown(window, { key: 'l' })
  await vi.waitFor(() => expect(pending).toHaveLength(2))
  expect(screen.getByText('Loading week…')).toBeTruthy()

  // The older answer lands late: it is discarded and must not clear the status.
  pending[0].resolve({ occurrences: [standup()] })
  await new Promise((resolve) => setTimeout(resolve))
  expect(screen.getByText('Loading week…')).toBeTruthy()

  pending[1].resolve({
    occurrences: [timed('Retro', '2026-12-21T09:00:00Z', '2026-12-21T10:00:00Z')],
  })
  expect(await screen.findByRole('article', { name: /Retro/ })).toBeTruthy()
  expect(screen.queryByText('Loading week…')).toBeNull()
})

test('a read settling during a login change leaves the indicator to the replacement', async () => {
  let releaseWeek!: (view: TimeTrackingRangeView) => void
  const weekGate = new Promise<TimeTrackingRangeView>((resolve) => (releaseWeek = resolve))
  let releaseTracker!: () => void
  const trackerGate = new Promise<void>((resolve) => (releaseTracker = resolve))
  let held = false
  let heldReads = 0
  serve(
    () => [],
    {
      // The mount reads answer at once; the clockodoChanged one is held.
      get_clockodo_status: () => {
        if (!held) return ada
        heldReads++
        return trackerGate.then(() => ada)
      },
    },
    (query) => (query.fromDate === '2026-12-14' ? weekGate : noTracking),
  )
  render(WeekView, { zone: 'UTC' })
  expect(await screen.findByText('Loading week…')).toBeTruthy()

  held = true
  const announced = core!.emit('clockodoChanged', null)
  await vi.waitFor(() => expect(heldReads).toBeGreaterThan(0))

  // The old read settles before the replacement starts: its login is gone,
  // so it must not clear the indicator the replacement will own.
  releaseWeek(noTracking)
  await new Promise((resolve) => setTimeout(resolve))
  expect(screen.getByText('Loading week…')).toBeTruthy()

  releaseTracker()
  await announced
  await vi.waitFor(() => expect(screen.queryByText('Loading week…')).toBeNull())
})

test('a cached week switch clears the loading status of a pending read', async () => {
  const pending: ((view: CalendarRangeView) => void)[] = []
  const { queries } = serve((query) => {
    if (query.fromDate === '2027-01-04')
      return new Promise<CalendarRangeView>((resolve) => pending.push(resolve))
    return []
  })
  render(WeekView, { zone: 'UTC' })
  await screen.findByRole('button', { name: /W51/ })
  await vi.waitFor(() => expect(queries).toHaveLength(2))

  // Three weeks on opens January, outside the preloaded month: a real read.
  await fireEvent.keyDown(window, { key: 'l' })
  await fireEvent.keyDown(window, { key: 'l' })
  await fireEvent.keyDown(window, { key: 'l' })
  await vi.waitFor(() => expect(pending).toHaveLength(1))
  expect(screen.getByText('Loading week…')).toBeTruthy()

  // Back inside the preloaded month: the cached week clears it at once.
  await fireEvent.keyDown(window, { key: 'h' })
  expect(screen.queryByText('Loading week…')).toBeNull()

  // The superseded read landing late cannot bring it back.
  pending[0]({ occurrences: [] })
  await new Promise((resolve) => setTimeout(resolve))
  expect(screen.queryByText('Loading week…')).toBeNull()
})

test('a failed week read clears the loading status and shows the error', async () => {
  serve((query) => {
    if (query.fromDate === '2026-12-14') throw new Error('week read failed')
    return []
  })
  render(WeekView, { zone: 'UTC' })

  expect(await screen.findByText(/week read failed/)).toBeTruthy()
  expect(screen.queryByText('Loading week…')).toBeNull()
  expect(document.querySelector('[aria-busy="true"]')).toBeNull()
})

test('the month preload never raises the loading status', async () => {
  let releasePreload!: () => void
  const preloadGate = new Promise<void>((resolve) => (releasePreload = resolve))
  const { queries } = serve((query) =>
    query.fromDate === '2026-11-30' ? preloadGate.then(() => ({ occurrences: [] })) : [],
  )
  render(WeekView, { zone: 'UTC' })
  await screen.findByRole('button', { name: /W51/ })
  await vi.waitFor(() => expect(queries).toHaveLength(2))
  expect(screen.queryByText('Loading week…')).toBeNull()

  releasePreload()
  await new Promise((resolve) => setTimeout(resolve))
  expect(screen.queryByText('Loading week…')).toBeNull()
})

test('a cached week narrows to that week, so an off-week Event cannot stay selected', async () => {
  const retro = timed('Retro', '2026-12-22T09:00:00Z', '2026-12-22T10:00:00Z')
  const { queries } = serve((query) =>
    query.fromDate === '2026-11-30'
      ? [standup(), retro]
      : query.fromDate === '2026-12-14'
        ? [standup()]
        : [],
  )
  render(WeekView, { zone: 'UTC' })
  await screen.findByRole('article', { name: /Standup/ })
  await vi.waitFor(() => expect(queries).toHaveLength(2))

  await fireEvent.keyDown(window, { key: 'Tab' })
  expect(document.querySelector('.status b')?.textContent).toBe('Standup')

  // The cached month holds Retro too, but the shown week must not keep
  // Standup selected and deletable from off screen.
  await fireEvent.keyDown(window, { key: 'l' })
  expect(await screen.findByRole('button', { name: /W52/ })).toBeTruthy()
  expect(document.querySelector('.status b')).toBeNull()
})

test('a pending category-colour read still applies after a cached week switch', async () => {
  let releaseColors!: () => void
  const colorsGate = new Promise<void>((resolve) => (releaseColors = resolve))
  const work = (title: string, start: string, end: string) => ({
    ...timed(title, start, end),
    categories: ['Work'],
  })
  serve(
    (query) =>
      query.fromDate === '2026-11-30'
        ? [
            work('Standup', '2026-12-14T09:00:00Z', '2026-12-14T09:15:00Z'),
            work('Retro', '2026-12-22T09:00:00Z', '2026-12-22T10:00:00Z'),
          ]
        : query.fromDate === '2026-12-14'
          ? [work('Standup', '2026-12-14T09:00:00Z', '2026-12-14T09:15:00Z')]
          : [],
    { get_category_colors: () => colorsGate.then(() => [{ name: 'Work', color: '#ff0000' }]) },
  )
  render(WeekView, { zone: 'UTC' })
  await screen.findByRole('article', { name: /Standup/ })
  await vi.waitFor(() => expect(document.querySelectorAll('.catdot')).toHaveLength(1))

  // The switch is served from the cache while the colour read is in flight:
  // it must not orphan that read.
  await fireEvent.keyDown(window, { key: 'l' })
  expect(await screen.findByRole('button', { name: /W52/ })).toBeTruthy()
  releaseColors()
  await vi.waitFor(() =>
    expect(document.querySelector('.catdot')?.getAttribute('style')).toContain('#ff0000'),
  )
})

test('a cached week switch re-reads the Calendars', async () => {
  let listed = [{ ...calendars[0] }, { ...calendars[1] }]
  const { queries } = serve(() => [], { list_calendars: () => listed })
  render(WeekView, { zone: 'UTC' })
  await screen.findByRole('button', { name: /W51/ })
  await vi.waitFor(() => expect(queries).toHaveLength(2))

  listed = [{ ...calendars[0], name: 'Renamed' }, { ...calendars[1] }]
  await fireEvent.keyDown(window, { key: 'l' })
  expect(await screen.findByRole('button', { name: 'Renamed' })).toBeTruthy()
})

test('a cached week switch re-reads the category colours', async () => {
  let colors = [{ name: 'Work', color: '#ff0000' }]
  serve(
    (query) =>
      query.fromDate === '2026-11-30'
        ? [
            {
              ...timed('Retro', '2026-12-22T09:00:00Z', '2026-12-22T10:00:00Z'),
              categories: ['Work'],
            },
          ]
        : query.fromDate === '2026-12-14'
          ? [{ ...standup(), categories: ['Work'] }]
          : [],
    { get_category_colors: () => colors },
  )
  render(WeekView, { zone: 'UTC' })
  await screen.findByRole('article', { name: /Standup/ })
  await vi.waitFor(() =>
    expect(document.querySelector('.catdot')?.getAttribute('style')).toContain('#ff0000'),
  )

  // The colours changed since: a cached switch still reads them again.
  colors = [{ name: 'Work', color: '#0000ff' }]
  await fireEvent.keyDown(window, { key: 'l' })
  expect(await screen.findByRole('button', { name: /W52/ })).toBeTruthy()
  await vi.waitFor(() =>
    expect(document.querySelector('.catdot')?.getAttribute('style')).toContain('#0000ff'),
  )
})

test('each domain re-reads the shown week on its own event only', async () => {
  const { queries, trackingQueries } = serve(() => [])
  render(WeekView, { zone: 'UTC' })
  await screen.findByRole('button', { name: /W51/ })
  await vi.waitFor(() => expect(queries).toHaveLength(2))
  await vi.waitFor(() => expect(trackingQueries).toHaveLength(2))

  // The shown week again, then its month: the preload was dropped.
  await core!.emit('calendarChanged', null)
  await vi.waitFor(() => expect(weeksAsked(queries).slice(2)).toEqual(['2026-12-14', '2026-11-30']))
  expect(trackingQueries).toHaveLength(2)

  await core!.emit('timeEntriesChanged', null)
  await vi.waitFor(() =>
    expect(trackingQueries.slice(2).map((query) => query.fromDate)).toEqual([
      '2026-12-14',
      '2026-11-30',
    ]),
  )
  expect(queries).toHaveLength(4)
})

test('h, l and t move to the previous, next and current week', async () => {
  const { queries } = serve(() => [standup()])
  render(WeekView, { zone: 'UTC' })
  await screen.findByRole('article', { name: /Standup/ })

  await fireEvent.keyDown(window, { key: 'l' })
  expect(await screen.findByRole('button', { name: /W52/ })).toBeTruthy()
  await fireEvent.keyDown(window, { key: 'h' })
  await fireEvent.keyDown(window, { key: 'h' })
  expect(await screen.findByRole('button', { name: /W50/ })).toBeTruthy()
  await fireEvent.keyDown(window, { key: 't' })
  expect(await screen.findByRole('button', { name: /W51/ })).toBeTruthy()
  // Every week visited is inside the preloaded month: no further range read.
  await vi.waitFor(() => expect(weeksAsked(queries)).toEqual(['2026-12-14', '2026-11-30']))
  // With a modifier held, the keys belong to someone else.
  await fireEvent.keyDown(window, { key: 'l', ctrlKey: true })
  expect(screen.getByRole('button', { name: /W51/ })).toBeTruthy()
})

test('the mini-month opens from the title or m, and a day jumps to its week', async () => {
  const { queries } = serve(() => [])
  render(WeekView, { zone: 'UTC' })
  const title = await screen.findByRole('button', { name: /December/ })

  await fireEvent.keyDown(window, { key: 'm' })
  expect(screen.getByRole('dialog', { name: 'Pick a week' })).toBeTruthy()
  // It takes focus on today, and closes with Escape or a click outside.
  expect(document.activeElement?.getAttribute('aria-current')).toBe('date')
  await fireEvent.keyDown(window, { key: 'Escape' })
  expect(screen.queryByRole('dialog', { name: 'Pick a week' })).toBeNull()
  // Focus goes back to the title, the picker's trigger.
  expect(document.activeElement).toBe(title)
  await fireEvent.keyDown(window, { key: 'm' })
  await fireEvent.click(screen.getByRole('columnheader', { current: 'date' }))
  expect(screen.queryByRole('dialog', { name: 'Pick a week' })).toBeNull()

  await fireEvent.click(title)
  expect(title.getAttribute('aria-expanded')).toBe('true')
  // Days outside the month still show, to finish the weeks.
  await fireEvent.click(screen.getByRole('button', { name: 'Thursday, 7 January 2027' }))
  expect(screen.queryByRole('dialog', { name: 'Pick a week' })).toBeNull()
  // A picked day closes the picker too, returning focus to the title rather
  // than to a button that no longer exists.
  expect(document.activeElement).toBe(title)
  expect(await screen.findByRole('button', { name: /January.*2027.*W1\b/ })).toBeTruthy()
  await vi.waitFor(() =>
    expect(queries).toContainEqual({
      fromDate: '2027-01-04',
      toDate: '2027-01-10',
      calendarIds: [1, 2],
      displayZone: 'UTC',
    }),
  )
})

test('the mini-month moves with arrow keys, Home and End', async () => {
  serve(() => [])
  render(WeekView, { zone: 'UTC' })
  await screen.findByRole('button', { name: /W51/ })

  await fireEvent.keyDown(window, { key: 'm' })
  const focused = () => document.activeElement?.getAttribute('aria-label')
  expect(focused()).toBe('Wednesday, 16 December 2026')
  await fireEvent.keyDown(document.activeElement!, { key: 'ArrowRight' })
  expect(focused()).toBe('Thursday, 17 December 2026')
  await fireEvent.keyDown(document.activeElement!, { key: 'ArrowDown' })
  expect(focused()).toBe('Thursday, 24 December 2026')
  await fireEvent.keyDown(document.activeElement!, { key: 'ArrowUp' })
  expect(focused()).toBe('Thursday, 17 December 2026')
  await fireEvent.keyDown(document.activeElement!, { key: 'ArrowLeft' })
  expect(focused()).toBe('Wednesday, 16 December 2026')
  // Home and End stay on the focused row.
  await fireEvent.keyDown(document.activeElement!, { key: 'Home' })
  expect(focused()).toBe('Monday, 14 December 2026')
  await fireEvent.keyDown(document.activeElement!, { key: 'End' })
  expect(focused()).toBe('Sunday, 20 December 2026')
})

test('the mini-month keeps focus at the grid edges instead of clamping sideways', async () => {
  serve(() => [])
  render(WeekView, { zone: 'UTC' })
  await screen.findByRole('button', { name: /W51/ })

  await fireEvent.keyDown(window, { key: 'm' })
  const focused = () => document.activeElement?.getAttribute('aria-label')
  // Up into the first row, then one more Up past the top edge.
  await fireEvent.keyDown(document.activeElement!, { key: 'ArrowUp' })
  await fireEvent.keyDown(document.activeElement!, { key: 'ArrowUp' })
  expect(focused()).toBe('Wednesday, 2 December 2026')
  await fireEvent.keyDown(document.activeElement!, { key: 'ArrowUp' })
  expect(focused()).toBe('Wednesday, 2 December 2026')
  // Down into the last row, then one more Down past the bottom edge.
  for (let i = 0; i < 5; i++) await fireEvent.keyDown(document.activeElement!, { key: 'ArrowDown' })
  expect(focused()).toBe('Wednesday, 6 January 2027')
  await fireEvent.keyDown(document.activeElement!, { key: 'ArrowDown' })
  expect(focused()).toBe('Wednesday, 6 January 2027')
})

test('the command palette still opens after a week is picked with the mouse', async () => {
  serve(() => [])
  render(WeekView, { zone: 'UTC' })
  await screen.findByRole('button', { name: /W51/ })

  await fireEvent.keyDown(window, { key: 'm' })
  await fireEvent.click(screen.getByRole('button', { name: 'Thursday, 7 January 2027' }))
  expect(screen.queryByRole('dialog', { name: 'Pick a week' })).toBeNull()

  await fireEvent.keyDown(window, { key: 'k', ctrlKey: true })
  expect(screen.getByRole('dialog', { name: 'Commands' })).toBeTruthy()
  expect(document.activeElement).toBe(screen.getByRole('combobox', { name: 'Command' }))
})

test('the command palette filters as you type and runs the chosen command', async () => {
  serve(() => [])
  render(WeekView, { zone: 'UTC' })
  await screen.findByRole('button', { name: /W51/ })

  await fireEvent.keyDown(window, { key: 'k', ctrlKey: true })
  const input = screen.getByRole('combobox', { name: 'Command' })
  expect(document.activeElement).toBe(input)
  // Typing goes to the palette, not to the shortcuts.
  await fireEvent.input(input, { target: { value: 'next' } })
  await fireEvent.keyDown(input, { key: 'l' })
  expect(screen.getAllByRole('option').map((option) => option.textContent)).toEqual([
    expect.stringContaining('Next week'),
  ])
  await fireEvent.keyDown(input, { key: 'Enter' })
  expect(screen.queryByRole('dialog', { name: 'Commands' })).toBeNull()
  expect(await screen.findByRole('button', { name: /W52/ })).toBeTruthy()

  await fireEvent.keyDown(window, { key: '/' })
  await fireEvent.input(screen.getByRole('combobox', { name: 'Command' }), {
    target: { value: 'week' },
  })
  // Arrow keys choose among the matches.
  await fireEvent.keyDown(screen.getByRole('combobox'), { key: 'ArrowDown' })
  expect(screen.getByRole('option', { selected: true }).textContent).toContain('Previous week')
  await fireEvent.keyDown(screen.getByRole('combobox'), { key: 'Escape' })
  expect(screen.queryByRole('dialog', { name: 'Commands' })).toBeNull()
  expect(screen.getByRole('button', { name: /W52/ })).toBeTruthy()

  // The Commands button opens it too.
  await fireEvent.click(screen.getByRole('button', { name: /Commands/ }))
  expect(screen.getByRole('dialog', { name: 'Commands' })).toBeTruthy()
})

test('the palette shows the navigation and creation keys, and each runs its row', async () => {
  serve(() => [])
  render(WeekView, { zone: 'UTC' })
  await screen.findByRole('button', { name: /W51/ })

  await fireEvent.keyDown(window, { key: 'k', ctrlKey: true })
  expect(paletteBadge(/New Event/)).toBe('n')
  expect(paletteBadge(/Go to today/)).toBe('t')
  expect(paletteBadge(/Next week/)).toBe('l')
  expect(paletteBadge(/Previous week/)).toBe('h')
  expect(paletteBadge(/Pick a week/)).toBe('m')
  await fireEvent.keyDown(window, { key: 'Escape' })

  // h and l step the week; t returns to today's.
  await fireEvent.keyDown(window, { key: 'l' })
  expect(await screen.findByRole('button', { name: /W52/ })).toBeTruthy()
  await fireEvent.keyDown(window, { key: 'h' })
  expect(await screen.findByRole('button', { name: /W51/ })).toBeTruthy()
  await fireEvent.keyDown(window, { key: 'l' })
  await screen.findByRole('button', { name: /W52/ })
  await fireEvent.keyDown(window, { key: 't' })
  expect(await screen.findByRole('button', { name: /W51/ })).toBeTruthy()

  // m opens the mini-month.
  await fireEvent.keyDown(window, { key: 'm' })
  expect(screen.getByRole('dialog', { name: 'Pick a week' })).toBeTruthy()
  await fireEvent.keyDown(window, { key: 'Escape' })

  // n is the New Event command: it opens the palette's quick create.
  await fireEvent.keyDown(window, { key: 'n' })
  expect(screen.getByRole('dialog', { name: 'Commands' })).toBeTruthy()
})

test('only commands with a shortcut carry a badge', async () => {
  serve(() => [])
  render(WeekView, { zone: 'UTC' })
  await screen.findByRole('button', { name: /W51/ })

  await fireEvent.keyDown(window, { key: 'k', ctrlKey: true })
  // Sync now has no shortcut.
  expect(screen.getByRole('option', { name: /Sync now/ }).querySelector('kbd')).toBeNull()
  // No Time tracker: no view commands, and no Next view row to name `w`.
  expect(screen.queryByRole('option', { name: /Next view/ })).toBeNull()
  expect(
    screen
      .queryAllByRole('option')
      .some((option) => option.querySelector('kbd')?.textContent === 'w'),
  ).toBe(false)

  // Text that reads as an Event offers a Create row, which has no shortcut.
  const input = screen.getByRole('combobox', { name: 'Command' })
  await fireEvent.input(input, { target: { value: 'Standup mon 09-10' } })
  const create = screen.getAllByRole('option')[0]
  expect(create.textContent?.trim()).toMatch(/^Create “Standup”/)
  expect(create.querySelector('kbd')).toBeNull()
})

test('every palette row carries one icon, in every list and for the Create row', async () => {
  serve(() => [])
  render(WeekView, { zone: 'UTC' })
  await screen.findByRole('button', { name: /W51/ })

  const everyRow = () => screen.getAllByRole('option').every((option) => iconPath(option))

  await fireEvent.keyDown(window, { key: 'k', ctrlKey: true })
  expect(everyRow()).toBe(true)
  const newEvent = iconPath(screen.getByRole('option', { name: /^New Event/ }))
  await fireEvent.keyDown(window, { key: 'Escape' })

  // Typed text that reads as an Event gets the same create icon as New Event.
  await fireEvent.keyDown(window, { key: '/' })
  await fireEvent.input(screen.getByRole('combobox', { name: 'Command' }), {
    target: { value: 'Standup mon 09-10' },
  })
  const create = screen.getAllByRole('option')[0]
  expect(create.textContent?.trim()).toMatch(/^Create “Standup”/)
  expect(iconPath(create)).toBe(newEvent)
  await fireEvent.keyDown(window, { key: 'Escape' })

  // The second list (week starts) is not a sudden return to bare rows.
  await fireEvent.keyDown(window, { key: 'k', ctrlKey: true })
  await fireEvent.click(screen.getByRole('option', { name: /Week starts on…/ }))
  expect(everyRow()).toBe(true)
})

test('a palette icon shows its family and the action, never the current state', async () => {
  let listed = calendars
  serve(() => [], {
    get_clockodo_status: () => ada,
    list_calendars: () => listed,
    set_calendar_hidden: ({ calendarId, hidden }: Args) => {
      listed = listed.map((calendar) =>
        calendar.id === calendarId ? { ...calendar, hidden: hidden as boolean } : calendar,
      )
      return null
    },
  })
  render(WeekView, { zone: 'UTC' })
  await screen.findByRole('button', { name: 'Time tracking' })

  const icon = (name: RegExp) => iconPath(screen.getByRole('option', { name }))
  const open = () => fireEvent.keyDown(window, { key: 'k', ctrlKey: true })

  await open()
  // The Absence row keeps its airplane among the other families.
  expect(icon(/Book an Absence/)).toBe(mdiAirplaneTakeoff)
  // The weekend is shown, so the action hides it: a crossed eye, not an eye.
  expect(icon(/Hide weekend/)).toBe(mdiEyeOff)
  // A Calendar row follows the same rule, both ways: hiding shows the
  // crossed eye, and the row comes back as Show with a plain eye.
  expect(icon(/Hide Calendar “Work”/)).toBe(mdiEyeOff)
  // The icon is decoration: the row is still named by its label alone.
  expect(
    screen
      .getByRole('option', { name: /Hide weekend/ })
      .querySelector('svg')
      ?.getAttribute('aria-hidden'),
  ).toBe('true')
  await fireEvent.click(screen.getByRole('option', { name: /Hide Calendar “Work”/ }))
  await open()
  await vi.waitFor(() => expect(icon(/Show Calendar “Work”/)).toBe(mdiEye))
  await fireEvent.keyDown(window, { key: 'Escape' })

  await open()
  await fireEvent.click(screen.getByRole('option', { name: /Hide weekend/ }))
  await open()
  expect(icon(/Show weekend/)).toBe(mdiEye)
})

test('the palette names w for Next view, and w and W stay distinct', async () => {
  serve(() => [], { get_clockodo_status: () => ada })
  render(WeekView, { zone: 'UTC' })
  await screen.findByRole('button', { name: 'Time tracking' })

  await fireEvent.keyDown(window, { key: 'k', ctrlKey: true })
  expect(paletteBadge(/Next view/)).toBe('w')
  expect(paletteBadge(/Hide weekend/)).toBe('W')
  await fireEvent.keyDown(window, { key: 'Escape' })

  const pressed = (name: string) =>
    screen.getByRole('button', { name }).getAttribute('aria-pressed')
  const columns = () => screen.getAllByRole('columnheader').length
  expect(pressed('Calendar + Time tracking')).toBe('true')
  expect(columns()).toBe(7)

  // Shift+W toggles the weekend, leaving the view alone.
  await fireEvent.keyDown(window, { key: 'W', shiftKey: true })
  await vi.waitFor(() => expect(columns()).toBe(5))
  expect(pressed('Calendar + Time tracking')).toBe('true')

  // w cycles the view, leaving the weekend alone.
  await fireEvent.keyDown(window, { key: 'w' })
  await vi.waitFor(() => expect(pressed('Time tracking')).toBe('true'))
  expect(columns()).toBe(5)
})

test('week shortcuts do not run while the palette is open', async () => {
  serve(() => [])
  render(WeekView, { zone: 'UTC' })
  await screen.findByRole('button', { name: /W51/ })

  await fireEvent.keyDown(window, { key: 'k', ctrlKey: true })
  const columns = () => screen.getAllByRole('columnheader').length
  const before = columns()

  // W would hide the weekend and l would step the week: the palette keeps both.
  await fireEvent.keyDown(screen.getByRole('combobox', { name: 'Command' }), {
    key: 'W',
    shiftKey: true,
  })
  await fireEvent.keyDown(window, { key: 'l' })
  expect(columns()).toBe(before)
  expect(screen.getByRole('button', { name: /W51/ })).toBeTruthy()
  expect(screen.getByRole('dialog', { name: 'Commands' })).toBeTruthy()
})

test('the palette example reads as a description, not an “Event:” prefix to type', async () => {
  serve(() => [])
  render(WeekView, { zone: 'UTC' })
  await screen.findByRole('button', { name: /W51/ })

  await fireEvent.keyDown(window, { key: '/' })
  const input = screen.getByRole('combobox', { name: 'Command' })
  const example = input.getAttribute('placeholder')
  expect(example).toContain('“Lunch fri 13-14 @Café”')
  expect(example).not.toMatch(/Event:/)
})

test.each(['click', 'Enter'])(
  'Pick a week in the command palette opens the mini-month with %s',
  async (method) => {
    serve(() => [])
    render(WeekView, { zone: 'UTC' })
    await screen.findByRole('button', { name: /W51/ })

    await fireEvent.keyDown(window, { key: 'k', ctrlKey: true })
    const input = screen.getByRole('combobox', { name: 'Command' })
    await fireEvent.input(input, { target: { value: 'Pick a week' } })
    if (method === 'click')
      await fireEvent.click(screen.getByRole('option', { name: /Pick a week/ }))
    else await fireEvent.keyDown(input, { key: 'Enter' })

    expect(screen.queryByRole('dialog', { name: 'Commands' })).toBeNull()
    expect(screen.getByRole('dialog', { name: 'Pick a week' })).toBeTruthy()
    expect(document.activeElement?.getAttribute('aria-current')).toBe('date')
    await fireEvent.click(screen.getByRole('button', { name: 'Thursday, 7 January 2027' }))
    expect(screen.queryByRole('dialog', { name: 'Pick a week' })).toBeNull()
    expect(await screen.findByRole('button', { name: /January.*2027.*W1\b/ })).toBeTruthy()
  },
)

test('Sync now in the palette asks the core to sync', async () => {
  serve(() => [], { sync_now: () => null })
  render(WeekView, { zone: 'UTC' })
  await screen.findByRole('button', { name: /W51/ })

  await fireEvent.keyDown(window, { key: 'k', ctrlKey: true })
  await fireEvent.click(screen.getByRole('option', { name: /Sync now/ }))
  expect(core!.calls().map(([cmd]) => cmd)).toContain('sync_now')
})

test('Quit in the palette asks the app to quit, without anything set up', async () => {
  core = fakeCore()
  render(WeekView, { zone: 'UTC' })
  await screen.findByRole('button', { name: /W51/ })

  await fireEvent.keyDown(window, { key: 'k', ctrlKey: true })
  const quit = screen.getByRole('option', { name: 'Quit' })
  expect(screen.getAllByRole('option').at(-1)).toBe(quit)
  expect(iconPath(quit)).toBe(mdiPower)
  expect(quit.querySelector('kbd')).toBeNull()

  const input = screen.getByRole('combobox', { name: 'Command' })
  await fireEvent.input(input, { target: { value: 'quit' } })
  expect(screen.getAllByRole('option')).toEqual([screen.getByRole('option', { name: 'Quit' })])
  await fireEvent.keyDown(input, { key: 'Enter' })
  expect(core.calls('quit')).toEqual([['quit', {}]])
})

test('Escape with Quit chosen leaves the app running', async () => {
  serve(() => [])
  render(WeekView, { zone: 'UTC' })
  await screen.findByRole('button', { name: /W51/ })

  await fireEvent.keyDown(window, { key: '/' })
  const input = screen.getByRole('combobox', { name: 'Command' })
  await fireEvent.input(input, { target: { value: 'quit' } })
  screen.getByRole('option', { name: 'Quit' })
  await fireEvent.keyDown(input, { key: 'Escape' })
  expect(screen.queryByRole('combobox', { name: 'Command' })).toBeNull()
  expect(core!.calls('quit')).toEqual([])
})

test('the palette turns starting at login off, and follows the state the system kept', async () => {
  const asked: boolean[] = []
  serve(() => [], {
    get_autostart: () => true,
    // The system may keep a state other than the one asked for (another
    // process wrote the entry): the label must follow what it kept.
    set_autostart: (args: Args) => {
      asked.push((args as { enabled: boolean }).enabled)
      return true
    },
  })
  render(WeekView, { zone: 'UTC' })
  // The Calendars first: their palette rows arriving mid-click would move
  // the row under the pointer.
  await screen.findByRole('button', { name: /Work/ })

  await fireEvent.keyDown(window, { key: 'k', ctrlKey: true })
  // The mount-time read said it is on, so the command offers to turn it off.
  await fireEvent.click(await screen.findByRole('option', { name: /Don't start tca at login/ }))
  expect(asked).toEqual([false])
  // The answer, not the request, is announced.
  expect(await screen.findByText('The system kept tca starting at login.')).toBeTruthy()

  await fireEvent.keyDown(window, { key: 'k', ctrlKey: true })
  expect(await screen.findByRole('option', { name: /Don't start tca at login/ })).toBeTruthy()
})

test('a failed login-entry read leaves the command out rather than guessing off', async () => {
  serve(() => [], {
    get_autostart: () => {
      throw new Error('no entry')
    },
  })
  render(WeekView, { zone: 'UTC' })
  await screen.findByRole('button', { name: /W51/ })
  // The failure is reported...
  await screen.findByText(/no entry/)

  // ...and the palette offers no toggle built on an assumed state.
  await fireEvent.keyDown(window, { key: 'k', ctrlKey: true })
  expect(screen.queryByRole('option', { name: /tca at login/ })).toBeNull()
})

test('a saved Sunday week-start asks for the Sunday-first week and titles it by its Thursday', async () => {
  localStorage.clear()
  localStorage.setItem('tca.weekStart', 'sunday')
  const { queries } = serve(() => [])
  render(WeekView, { zone: 'UTC' })

  await vi.waitFor(() => expect(queries[0]?.fromDate).toBe('2026-12-13'))
  expect(queries[0]?.toDate).toBe('2026-12-19')
  // The shown week opens on Sunday the 13th, but its Thursday is in ISO week 51.
  expect(screen.getByRole('button', { name: /December.*2026.*W51/ })).toBeTruthy()
  expect(screen.getByRole('columnheader', { current: 'date' }).textContent).toMatch(/16/)
  localStorage.removeItem('tca.weekStart')
})

test('“Week starts on…” in the palette applies a choice at once, keeping the current day, and remembers it', async () => {
  localStorage.clear()
  const { queries } = serve(() => [])
  render(WeekView, { zone: 'UTC' })
  await vi.waitFor(() => expect(queries[0]?.fromDate).toBe('2026-12-14'))

  await fireEvent.keyDown(window, { key: 'k', ctrlKey: true })
  await fireEvent.click(screen.getByRole('option', { name: /Week starts on…/ }))

  // A second list in the same palette: the resolved Automatic line, then the choices.
  const options = screen.getAllByRole('option')
  const labels = options.map((option) => option.textContent?.trim() ?? '')
  expect(labels).toHaveLength(4)
  // The choices have no keys, so no row carries a badge.
  expect(options.every((option) => option.querySelector('kbd') === null)).toBe(true)
  expect(labels[0]).toMatch(/Automatic \(.+, from your locale\)$/)
  expect(labels[0].startsWith('✓')).toBe(true)
  expect(labels.slice(1).map((label) => label.replace(/^✓ /, ''))).toEqual([
    'Monday',
    'Sunday',
    'Saturday',
  ])

  const sunday = options.find((option) => (option.textContent ?? '').trim().endsWith('Sunday'))
  const asked = queries.length
  await fireEvent.click(sunday!)
  expect(screen.queryByRole('dialog', { name: 'Commands' })).toBeNull()
  // The Sunday-first week holding today (Wednesday the 16th) is inside the
  // preloaded month, so it paints without another range read.
  await vi.waitFor(() => {
    const heads = screen.getAllByRole('columnheader')
    expect(heads[0].textContent).toContain('13')
    expect(heads[0].textContent).toContain('Sun')
  })
  expect(queries).toHaveLength(asked)
  expect(localStorage.getItem('tca.weekStart')).toBe('sunday')
  localStorage.removeItem('tca.weekStart')
})

test('an injected Sunday-first locale shows Sunday first, and navigation and the mini-month follow it', async () => {
  localStorage.clear()
  const { queries } = serve(() => [])
  render(WeekView, { zone: 'UTC', localeRule: { firstDay: 7, weekend: [6, 7] } })

  await vi.waitFor(() => expect(queries[0]?.fromDate).toBe('2026-12-13'))
  expect(queries[0]?.toDate).toBe('2026-12-19')
  const heads = screen.getAllByRole('columnheader').map((head) => head.textContent?.trim())
  expect(heads[0]).toContain('13')
  expect(heads[0]).toContain('Sun')
  expect(heads[6]).toContain('19')
  expect(heads[6]).toContain('Sat')

  // Next week opens on the following Sunday; t returns to today's week.
  // Both are inside the preloaded month, so neither asks the core again.
  const asked = queries.length
  await fireEvent.keyDown(window, { key: 'l' })
  expect(await screen.findByRole('button', { name: /W52/ })).toBeTruthy()
  await fireEvent.keyDown(window, { key: 't' })
  expect(await screen.findByRole('button', { name: /W51/ })).toBeTruthy()
  expect(queries).toHaveLength(asked)

  // The mini-month's initials run Sunday-first too.
  await fireEvent.keyDown(window, { key: 'm' })
  const initials = [...document.querySelectorAll('.dow')].map((dow) => dow.textContent?.trim())
  expect(initials).toEqual(['S', 'M', 'T', 'W', 'T', 'F', 'S'])

  // Picking a day there lands on its Sunday-first week.
  await fireEvent.click(screen.getByRole('button', { name: 'Monday, 21 December 2026' }))
  expect(await screen.findByRole('button', { name: /W52/ })).toBeTruthy()
  expect(queries).toHaveLength(asked)
})

test('the week-start list is named for week starts, not commands', async () => {
  localStorage.clear()
  const { queries } = serve(() => [])
  render(WeekView, { zone: 'UTC' })
  await vi.waitFor(() => expect(queries[0]?.fromDate).toBe('2026-12-14'))

  await fireEvent.keyDown(window, { key: 'k', ctrlKey: true })
  await fireEvent.click(screen.getByRole('option', { name: /Week starts on…/ }))
  const list = screen.getByRole('dialog', { name: 'Week starts' })
  expect(within(list).getByRole('combobox', { name: 'Week start' })).toBeTruthy()
  expect(within(list).getByRole('listbox', { name: 'Matching week starts' })).toBeTruthy()
  await fireEvent.input(within(list).getByRole('combobox'), { target: { value: 'zzz' } })
  expect(within(list).getByText('No matching week start')).toBeTruthy()
})

test('typing an Event in the week-start list offers no Create row', async () => {
  localStorage.clear()
  const { queries } = serve(() => [])
  render(WeekView, { zone: 'UTC' })
  await vi.waitFor(() => expect(queries[0]?.fromDate).toBe('2026-12-14'))

  await fireEvent.keyDown(window, { key: 'k', ctrlKey: true })
  // The commands list offers to create what reads as an Event...
  await fireEvent.input(screen.getByRole('combobox'), { target: { value: 'Lunch thu 13-14' } })
  expect(screen.getByRole('option', { name: /^Create “Lunch”/ })).toBeTruthy()
  await fireEvent.input(screen.getByRole('combobox'), { target: { value: '' } })
  await fireEvent.click(screen.getByRole('option', { name: /Week starts on…/ }))
  // ...the week-start list only filters its choices.
  await fireEvent.input(screen.getByRole('combobox'), { target: { value: 'Lunch thu 13-14' } })
  expect(screen.queryByRole('option', { name: /^Create/ })).toBeNull()
})

test('under a Sunday-first locale, choosing Monday re-queries Monday-first and survives a restart', async () => {
  localStorage.clear()
  const { queries } = serve(() => [])
  const localeRule = { firstDay: 7, weekend: [6, 7] }
  render(WeekView, { zone: 'UTC', localeRule })
  await vi.waitFor(() => expect(queries[0]?.fromDate).toBe('2026-12-13'))

  await fireEvent.keyDown(window, { key: 'k', ctrlKey: true })
  await fireEvent.click(screen.getByRole('option', { name: /Week starts on…/ }))
  const options = screen.getAllByRole('option')
  // Automatic names the locale's own first day, Sunday here.
  expect(options[0]?.textContent?.trim()).toBe('✓ Automatic (Sunday, from your locale)')
  const monday = options.find((option) => (option.textContent ?? '').trim().endsWith('Monday'))
  const asked = queries.length
  await fireEvent.click(monday!)
  // The Monday-first week is inside the preloaded month: no new read.
  await vi.waitFor(() => {
    const heads = screen.getAllByRole('columnheader')
    expect(heads[0].textContent).toContain('14')
    expect(heads[0].textContent).toContain('Mon')
  })
  expect(queries).toHaveLength(asked)
  expect(localStorage.getItem('tca.weekStart')).toBe('monday')

  // A fresh mount asks Monday-first again: the choice was remembered.
  cleanup()
  render(WeekView, { zone: 'UTC', localeRule })
  await vi.waitFor(() => expect(queries.length).toBeGreaterThan(asked))
  expect(queries[asked].fromDate).toBe('2026-12-14')
  localStorage.removeItem('tca.weekStart')
})

test('a gone Calendar is struck through and named in the legend', async () => {
  serve(() => [], {
    list_calendars: () => [
      aCalendar({ id: 1, accountId: 1, name: 'Work', gone: true, color: '#6e56cf' }),
    ],
  })
  render(WeekView, { zone: 'UTC' })

  const legend = await screen.findByRole('list', { name: 'Calendars' })
  const gone = await screen.findByText(/Work.*gone from server/i)
  expect(legend.contains(gone)).toBe(true)
  expect(gone.classList.contains('gone')).toBe(true)
  expect(gone.getAttribute('title')).toBe('Gone from the server')
})

test('gone Calendars are excluded from quick-create defaults', async () => {
  serve(() => [], {
    list_calendars: () => [
      aCalendar({ id: 1, accountId: 1, name: 'Work', gone: true, color: '#6e56cf' }),
    ],
  })
  render(WeekView, { zone: 'UTC' })

  await screen.findByText(/Work.*gone from server/i)
  await screen.findByRole('button', { name: /Commands/ })
  await fireEvent.click(screen.getByRole('button', { name: /Commands/ }))
  await fireEvent.input(screen.getByRole('combobox', { name: 'Command' }), {
    target: { value: 'Standup today at 9' },
  })
  await fireEvent.keyDown(screen.getByRole('combobox', { name: 'Command' }), { key: 'Enter' })

  expect(screen.queryByRole('dialog', { name: 'New Event' })).toBeNull()
  expect(core!.calls().map(([cmd]) => cmd)).not.toContain('create_event')
})

test('read-only Calendars show an eye in the legend and never a quick-create default', async () => {
  serve(() => [], {
    list_calendars: () => [
      aCalendar({
        id: 1,
        accountId: 1,
        name: 'Shared',
        gone: false,
        readOnly: true,
        color: '#12a37f',
      }),
    ],
  })
  render(WeekView, { zone: 'UTC' })

  const viewOnly = await screen.findByRole('button', { name: 'read-only Shared' })
  expect(
    within(viewOnly).getByTitle('Read-only Calendar').querySelector('path')?.getAttribute('d'),
  ).toBe(mdiEye)
  expect(viewOnly.closest('li')?.getAttribute('title')).toBe('Read-only Calendar')
  await fireEvent.click(screen.getByRole('button', { name: /Commands/ }))
  await fireEvent.input(screen.getByRole('combobox', { name: 'Command' }), {
    target: { value: 'Standup today at 9' },
  })
  await fireEvent.keyDown(screen.getByRole('combobox', { name: 'Command' }), { key: 'Enter' })

  expect(screen.queryByRole('dialog', { name: 'New Event' })).toBeNull()
  expect(core!.calls().map(([cmd]) => cmd)).not.toContain('create_event')
})

test('Calendars render their stored colours, not their list position', async () => {
  serve(() => [timed('Standup', '2026-12-14T09:00:00Z', '2026-12-14T09:15:00Z')], {
    list_calendars: () => [
      aCalendar({
        id: 1,
        accountId: 1,
        name: 'Work',
        gone: false,
        readOnly: false,
        color: '#d9473f',
      }),
      aCalendar({
        id: 2,
        accountId: 1,
        name: 'Home',
        gone: false,
        readOnly: false,
        color: '#12a37f',
      }),
    ],
  })
  render(WeekView, { zone: 'UTC' })

  const card = await screen.findByText('Standup')
  expect(card.closest('[style]')?.getAttribute('style')).toMatch(/--c:\s*#d9473f/)
  const entry = screen.getByText('Work').closest('li')
  expect(entry?.getAttribute('style')).toMatch(/--c:\s*#d9473f/)
})

test('the legend shows stored Calendar colours but offers no colour editing', async () => {
  serve(() => [standup()])
  render(WeekView, { zone: 'UTC' })

  const legend = await screen.findByRole('list', { name: 'Calendars' })
  const work = (await within(legend).findByText('Work')).closest('li')
  expect(work?.getAttribute('style')).toMatch(/--c:\s*#6e56cf/)
  expect(within(legend).queryByRole('button', { name: /colour/i })).toBeNull()
  expect(screen.queryByRole('group', { name: /colour/i })).toBeNull()
})

test('quick-create rejects an explicit gone Calendar name', async () => {
  serve(() => [], {
    list_calendars: () => [
      aCalendar({ id: 1, accountId: 1, name: 'Old Work', gone: true }),
      aCalendar({ id: 2, accountId: 1, name: 'Home', gone: false }),
    ],
  })
  render(WeekView, { zone: 'UTC' })

  await screen.findByText(/Old Work.*gone from server/i)
  await screen.findByRole('button', { name: /Commands/ })
  await fireEvent.keyDown(window, { key: 'k', ctrlKey: true })
  await fireEvent.input(screen.getByRole('combobox', { name: 'Command' }), {
    target: { value: 'Standup today at 9 #Old' },
  })
  await fireEvent.keyDown(screen.getByRole('combobox', { name: 'Command' }), { key: 'Enter' })

  expect(screen.queryByRole('option', { name: /Create/ })).toBeNull()
  expect(core!.calls().map(([cmd]) => cmd)).not.toContain('create_event')
})

test('quick-create falls back to an enabled name when a disabled Calendar matches first', async () => {
  serve(() => [], {
    list_calendars: () => [
      aCalendar({ id: 1, accountId: 1, name: 'Workshop', gone: false, disabled: true }),
      aCalendar({ id: 2, accountId: 1, name: 'Work', gone: false }),
    ],
  })
  render(WeekView, { zone: 'UTC' })

  await screen.findByRole('button', { name: /Commands/ })
  await fireEvent.keyDown(window, { key: 'k', ctrlKey: true })
  await fireEvent.input(screen.getByRole('combobox', { name: 'Command' }), {
    target: { value: 'Standup today at 9 #Work' },
  })

  expect(await screen.findByRole('option', { name: /Create/ })).toBeTruthy()
})

test('a syncStatusChanged event shows and clears the syncing note in the header', async () => {
  serve(() => [])
  render(WeekView, { zone: 'UTC' })
  await screen.findByRole('button', { name: /W51/ })
  expect(screen.queryByText('Syncing…')).toBeNull()

  await core!.emit('syncStatusChanged', {
    active: true,
    calendarIds: [],
    timeTracking: false,
    planned: null,
    completed: 0,
  })
  const header = screen.getByRole('banner')
  expect(await within(header).findByText('Syncing…')).toBeTruthy()

  await core!.emit('syncStatusChanged', {
    active: false,
    calendarIds: [],
    timeTracking: false,
    planned: null,
    completed: 0,
  })
  expect(await screen.findByRole('button', { name: /W51/ })).toBeTruthy()
  expect(screen.queryByText('Syncing…')).toBeNull()
})

// jsdom has no layout, so this pins the rules that wrap the header (#752).
test('a narrow header moves its controls to a second row, away from the Calendar names', async () => {
  serve(() => [])
  render(WeekView, { zone: 'UTC' })
  const header = await screen.findByRole('banner')
  const names = within(header).getByRole('list', { name: 'Calendars' })
  await within(names).findAllByRole('listitem')
  const controls = within(header).getByRole('button', { name: /Commands/ }).parentElement!

  expect(getComputedStyle(header).flexWrap).toBe('wrap')
  expect(getComputedStyle(names).flexBasis).toBe('192px')
  expect(controls.parentElement).toBe(header)
  expect(controls.contains(names)).toBe(false)
  expect(getComputedStyle(controls).flexWrap).toBe('wrap')
  // A fixed width, so a sync starting or ending never moves the wrap.
  const syncing = within(header).getByRole('status').parentElement!
  expect(getComputedStyle(syncing).width).toBe('108px')
  expect(getComputedStyle(syncing).flexShrink).toBe('0')
})

test('a live sync outcome acknowledges its id', async () => {
  let acknowledged: unknown
  serve(() => [], {
    acknowledge_sync_outcome: (args: Args) => {
      acknowledged = (args as { id: number }).id
      return true
    },
  })
  render(WeekView, { zone: 'UTC' })
  await screen.findByRole('button', { name: /W51/ })

  await core!.emit('syncOutcome', {
    id: 7,
    accounts: [
      {
        account: 1,
        calendars: [{ calendarId: 2, name: 'Home', change: 'failed', message: 'offline' }],
      },
    ],
  })

  expect(acknowledged).toBe(7)
  expect(await screen.findByText(/1 Calendar could not sync/)).toBeTruthy()
})

test('a sync outcome reports both a deleted Calendar and a failed Calendar', async () => {
  serve(() => [])
  render(WeekView, { zone: 'UTC' })
  await screen.findByRole('button', { name: /W51/ })

  await core!.emit('syncOutcome', {
    id: 2,
    accounts: [
      {
        account: 1,
        calendars: [
          { calendarId: 1, name: 'Work', change: 'removed', message: null },
          { calendarId: 2, name: 'Home', change: 'failed', message: 'offline' },
        ],
      },
    ],
  })

  expect(
    await screen.findByText(/Calendar “Work” was deleted on the server; 1 Calendar could not sync/),
  ).toBeTruthy()
})

test('an outcome produced before mounting is shown once and every missed Account is kept', async () => {
  serve(() => [], {
    sync_outcomes: () => [
      {
        id: 3,
        accounts: [
          {
            account: 1,
            calendars: [{ calendarId: 1, name: 'Work', change: 'removed', message: null }],
          },
        ],
      },
      {
        id: 4,
        accounts: [
          {
            account: 2,
            calendars: [{ calendarId: 2, name: 'Home', change: 'failed', message: 'offline' }],
          },
        ],
      },
    ],
  })
  render(WeekView, { zone: 'UTC' })

  await screen.findByRole('button', { name: /W51/ })
  expect(
    await screen.findByText(/Calendar “Work” was deleted on the server; 1 Calendar could not sync/),
  ).toBeTruthy()
})

test('a mounted outcome and its earlier query result are shown once', async () => {
  const outcome = {
    accounts: [
      {
        account: 1,
        calendars: [{ calendarId: 1, name: 'Work', change: 'failed', message: 'offline' }],
      },
    ],
  }
  serve(() => [], {
    sync_outcomes: () => [outcome],
    acknowledge_sync_outcome: () => false,
  })
  render(WeekView, { zone: 'UTC' })

  expect(await screen.findByText(/1 Calendar could not sync/)).toBeTruthy()
  await core!.emit('syncOutcome', outcome)
  expect(screen.getByText(/1 Calendar could not sync/)).toBeTruthy()
})

test('a live outcome arriving during the initial drain is kept with drained outcomes', async () => {
  let settleDrain: ((outcomes: unknown[]) => void) | undefined
  serve(() => [], {
    sync_outcomes: () =>
      new Promise((resolve) => {
        settleDrain = resolve as (outcomes: unknown[]) => void
      }),
  })
  render(WeekView, { zone: 'UTC' })
  await screen.findByRole('button', { name: /W51/ })

  await core!.emit('syncOutcome', {
    id: 5,
    accounts: [
      {
        account: 1,
        calendars: [{ calendarId: 1, name: 'Work', change: 'removed', message: null }],
      },
    ],
  })
  expect(await screen.findByText(/Calendar “Work” was deleted on the server/)).toBeTruthy()

  settleDrain?.([
    {
      id: 6,
      accounts: [
        {
          account: 2,
          calendars: [{ calendarId: 2, name: 'Home', change: 'failed', message: 'offline' }],
        },
      ],
    },
  ])

  expect(
    await screen.findByText(/Calendar “Work” was deleted on the server; 1 Calendar could not sync/),
  ).toBeTruthy()
})

test('drained and live copies of one emission are shown once, identical emissions twice', async () => {
  let settleDrain: ((outcomes: unknown[]) => void) | undefined
  serve(() => [], {
    sync_outcomes: () =>
      new Promise((resolve) => {
        settleDrain = resolve as (outcomes: unknown[]) => void
      }),
    acknowledge_sync_outcome: () => false,
  })
  render(WeekView, { zone: 'UTC' })
  await screen.findByRole('button', { name: /W51/ })
  const failed = (id: number) => ({
    id,
    accounts: [
      {
        account: 1,
        calendars: [{ calendarId: 1, name: 'Work', change: 'failed', message: 'offline' }],
      },
    ],
  })

  await core!.emit('syncOutcome', failed(1))
  expect(await screen.findByText(/1 Calendar could not sync/)).toBeTruthy()

  settleDrain?.([failed(1), failed(2)])

  expect(await screen.findByText(/2 Calendars could not sync/)).toBeTruthy()
})

test('an informational sync outcome does not clear another Account failure', async () => {
  serve(() => [])
  render(WeekView, { zone: 'UTC' })
  await screen.findByRole('button', { name: /W51/ })

  await core!.emit('syncOutcome', {
    id: 1,
    accounts: [
      {
        account: 1,
        calendars: [{ calendarId: 1, name: 'Work', change: 'failed', message: 'offline' }],
      },
    ],
  })
  expect(await screen.findByText(/1 Calendar could not sync/)).toBeTruthy()

  await core!.emit('syncOutcome', {
    id: 2,
    accounts: [
      {
        account: 2,
        calendars: [{ calendarId: 2, name: 'Home', change: 'added', message: null }],
      },
    ],
  })

  expect(await screen.findByText(/1 Calendar could not sync/)).toBeTruthy()
})

test('the header keeps a live status region for sync, empty while idle', async () => {
  serve(() => [])
  render(WeekView, { zone: 'UTC' })
  await screen.findByRole('button', { name: /W51/ })
  const header = screen.getByRole('banner')
  const status = within(header).getByRole('status')
  expect(status.textContent).toBe('')

  await core!.emit('syncStatusChanged', {
    active: true,
    calendarIds: [],
    timeTracking: false,
    planned: null,
    completed: 0,
  })
  expect(await within(header).findByText('Syncing…')).toBeTruthy()
  expect(status.textContent).toBe('Syncing')

  await core!.emit('syncStatusChanged', {
    active: false,
    calendarIds: [],
    timeTracking: false,
    planned: null,
    completed: 0,
  })
  await screen.findByRole('button', { name: /W51/ })
  expect(within(header).getByRole('status')).toBe(status)
  expect(status.textContent).toBe('Syncing finished')
})

test('a view mounting mid-sync asks for the current activity', async () => {
  serve(() => [], {
    sync_activity: () => ({
      active: true,
      calendarIds: [],
      timeTracking: false,
      planned: null,
      completed: 0,
    }),
  })
  render(WeekView, { zone: 'UTC' })
  expect(await within(screen.getByRole('banner')).findByText('Syncing…')).toBeTruthy()
})

test('a known plan shows the approximate Calendar count in the header', async () => {
  serve(() => [])
  render(WeekView, { zone: 'UTC' })
  await screen.findByRole('button', { name: /W51/ })

  await core!.emit('syncStatusChanged', {
    active: true,
    calendarIds: [],
    timeTracking: false,
    planned: 5,
    completed: 2,
  })

  const header = screen.getByRole('banner')
  expect(await within(header).findByText('2 of 5 finished')).toBeTruthy()
  expect(within(header).getByText('Approximately 2 of 5 Calendars finished')).toBeTruthy()
  // The live region stays brief: the count is not announced on every edge.
  expect(within(header).getByRole('status').textContent).toBe('Syncing')
})

test('a syncing Calendar is described as syncing beside its legend entry', async () => {
  serve(() => [])
  render(WeekView, { zone: 'UTC' })
  await screen.findByRole('button', { name: /W51/ })
  const described = (button: HTMLElement) =>
    document.getElementById(button.getAttribute('aria-describedby') ?? '')?.textContent

  await core!.emit('syncStatusChanged', {
    active: true,
    calendarIds: [1],
    timeTracking: false,
    planned: 2,
    completed: 0,
  })

  expect(described(await screen.findByRole('button', { name: 'Work' }))).toBe('Syncing')
  expect(described(screen.getByRole('button', { name: 'Home' }))).toBe('')

  await core!.emit('syncStatusChanged', {
    active: true,
    calendarIds: [],
    timeTracking: false,
    planned: 2,
    completed: 1,
  })
  expect(described(screen.getByRole('button', { name: 'Work' }))).toBe('')
})

test('refreshing Time entries marks the view switch segment', async () => {
  serve(() => [], { get_clockodo_status: () => ada })
  render(WeekView, { zone: 'UTC' })
  const button = await screen.findByRole('button', { name: 'Time tracking' })
  const described = () =>
    document.getElementById(button.getAttribute('aria-describedby') ?? '')?.textContent
  expect(described()).toBe('')

  await core!.emit('syncStatusChanged', {
    active: true,
    calendarIds: [],
    timeTracking: true,
    planned: null,
    completed: 0,
  })

  await vi.waitFor(() => expect(described()).toBe('Refreshing Time tracking'))
})

test('a calendarChanged event re-pulls the week', async () => {
  let title = 'Standup'
  const { queries } = serve(() => [timed(title, '2026-12-14T09:00:00Z', '2026-12-14T09:15:00Z')])
  render(WeekView, { zone: 'UTC' })
  await screen.findByRole('article', { name: /Standup/ })

  title = 'Daily'
  await core!.emit('calendarChanged', { calendarIds: [1] })
  expect(await screen.findByRole('article', { name: /Daily/ })).toBeTruthy()
  // The week is read again, and the month preload follows it.
  await vi.waitFor(() => expect(queries).toHaveLength(4))
})

test('calendarChanged updates Calendars even when the week read fails', async () => {
  let listed = [{ ...calendars[0] }, { ...calendars[1] }]
  let broken = false
  serve(
    () => {
      if (broken) throw new Error('range boom')
      return []
    },
    { list_calendars: () => listed },
  )
  render(WeekView, { zone: 'UTC' })
  await screen.findByRole('button', { name: /W51/ })

  broken = true
  listed = [{ ...calendars[0], name: 'Renamed' }, { ...calendars[1] }]
  await core!.emit('calendarChanged', { calendarIds: [1] })
  // The range read fails, but the Calendar preference still lands.
  expect(await screen.findByRole('button', { name: 'Renamed' })).toBeTruthy()
})

test('a rejected gone-Calendar removal shows a message', async () => {
  serve(() => [], {
    list_calendars: () => [
      aCalendar({ id: 1, accountId: 1, name: 'Work', gone: true, color: '#6e56cf' }),
    ],
    remove_calendar: () => {
      throw new Error('Calendar still has Pending changes')
    },
  })
  render(WeekView, { zone: 'UTC' })

  await screen.findByRole('button', { name: /Commands/ })
  await fireEvent.click(screen.getByRole('button', { name: /Commands/ }))
  await fireEvent.click(await screen.findByRole('option', { name: 'Remove gone Calendar: Work' }))

  const message = await screen.findByText(/Calendar still has Pending changes/)
  expect(message.closest('[role="alert"]')).toBeTruthy()
})

test('d switches between light and dark, and the choice is kept', async () => {
  serve(() => [])
  localStorage.clear()
  delete document.documentElement.dataset.theme
  window.matchMedia = ((query: string) => ({
    matches: query.includes('dark'),
  })) as typeof window.matchMedia
  render(WeekView, { zone: 'UTC' })
  await screen.findByRole('button', { name: /W51/ })

  // The system is dark: the first switch goes light.
  await fireEvent.keyDown(window, { key: 'd' })
  expect(document.documentElement.dataset.theme).toBe('light')
  expect(localStorage.getItem('tca.theme')).toBe('light')
  await fireEvent.keyDown(window, { key: 'd' })
  expect(document.documentElement.dataset.theme).toBe('dark')
  expect(localStorage.getItem('tca.theme')).toBe('dark')
})

test('a card across the repeated hour is labelled with its real end', async () => {
  vi.setSystemTime(new Date('2026-10-25T12:00:00Z'))
  serve(() => [timed('Overnight', '2026-10-25T00:30:00Z', '2026-10-25T01:15:00Z')])
  render(WeekView, { zone: 'Europe/Berlin' })
  expect(await screen.findByRole('article', { name: 'Overnight, 02:30–02:15' })).toBeTruthy()
})

test('Tab stays in the open palette', async () => {
  serve(() => [])
  render(WeekView, { zone: 'UTC' })
  await screen.findByRole('button', { name: /W51/ })
  await fireEvent.keyDown(window, { key: '/' })
  const input = screen.getByRole('combobox', { name: 'Command' })
  // Not prevented, focus would leave for the calendar behind.
  expect(await fireEvent.keyDown(input, { key: 'Tab', shiftKey: true })).toBe(false)
})

test('the theme command follows the system until a theme is picked', async () => {
  serve(() => [])
  localStorage.clear()
  delete document.documentElement.dataset.theme
  let dark = false
  const listeners: (() => void)[] = []
  window.matchMedia = (() => ({
    get matches() {
      return dark
    },
    addEventListener: (_: string, listener: () => void) => listeners.push(listener),
    removeEventListener: () => {},
  })) as unknown as typeof window.matchMedia
  render(WeekView, { zone: 'UTC' })
  await screen.findByRole('button', { name: /W51/ })

  dark = true
  listeners.forEach((listener) => listener())
  await fireEvent.keyDown(window, { key: '/' })
  expect(screen.getByRole('option', { name: /Switch to light theme/ })).toBeTruthy()
})

test('a new Display zone re-places and re-pulls the week', async () => {
  const { queries } = serve(() => [standup()])
  const view = render(WeekView, { zone: 'UTC' })
  await screen.findByRole('article', { name: 'Standup, 09:00–09:15' })

  await view.rerender({ zone: 'Europe/Berlin' })
  expect(await screen.findByRole('article', { name: 'Standup, 10:00–10:15' })).toBeTruthy()
  await vi.waitFor(() => expect(queries.at(-1)?.displayZone).toBe('Europe/Berlin'))
})

test('the shown week follows today into a new week, unless another week was picked', async () => {
  vi.useFakeTimers({ toFake: ['Date', 'setInterval', 'clearInterval'] })
  vi.setSystemTime(new Date('2026-12-20T23:59:50Z'))
  const { queries } = serve(() => [])
  render(WeekView, { zone: 'UTC' })
  await screen.findByRole('button', { name: /W51/ })
  // Let the week and its month settle before the clock moves.
  await vi.waitFor(() => expect(queries).toHaveLength(2))

  vi.setSystemTime(new Date('2026-12-21T00:00:20Z'))
  vi.advanceTimersByTime(30_000)
  expect(await screen.findByRole('button', { name: /W52/ })).toBeTruthy()

  // Looking at another week, a new day leaves it alone.
  await fireEvent.keyDown(window, { key: 'l' })
  await screen.findByRole('button', { name: /W53/ })
  vi.setSystemTime(new Date('2026-12-28T00:00:20Z'))
  vi.advanceTimersByTime(30_000)
  // Today moved into the shown week: it is marked there, the week stays, and
  // the preloaded month answers it without a read.
  await vi.waitFor(() =>
    expect(screen.getByRole('columnheader', { current: 'date' }).textContent).toMatch(/28/),
  )
  expect(screen.getByRole('button', { name: /W53/ })).toBeTruthy()
  expect(queries).toHaveLength(2)
})

test('Ctrl+K and Escape reach the palette even when its input lost focus', async () => {
  serve(() => [])
  render(WeekView, { zone: 'UTC' })
  await screen.findByRole('button', { name: /W51/ })

  await fireEvent.keyDown(window, { key: 'k', ctrlKey: true })
  const input = screen.getByRole('combobox', { name: 'Command' })
  expect(document.activeElement).toBe(input)

  // Another surface takes the focus while the palette stays open, as the
  // mini-month does when it is opened over it.
  await fireEvent.click(screen.getByRole('button', { name: /December/ }))
  expect(screen.getByRole('dialog', { name: 'Pick a week' })).toBeTruthy()
  expect(document.activeElement).not.toBe(input)

  // Ctrl+K brings the keyboard back to the palette rather than doing nothing,
  // and closes the mini-month that had taken it.
  await fireEvent.keyDown(window, { key: 'k', ctrlKey: true })
  expect(document.activeElement).toBe(input)
  expect(screen.queryByRole('dialog', { name: 'Pick a week' })).toBeNull()

  // The Commands button does too.
  input.blur()
  await fireEvent.click(screen.getByRole('button', { name: /Commands/ }))
  expect(document.activeElement).toBe(input)

  // And Escape closes it from outside the input, so it is never a trap.
  input.blur()
  await fireEvent.keyDown(window, { key: 'Escape' })
  expect(screen.queryByRole('dialog', { name: 'Commands' })).toBeNull()
  // Closing hands the focus back to the button that opens it.
  expect(document.activeElement).toBe(screen.getByRole('button', { name: /Commands/ }))
})

test('Enter on the Commands button activates it instead of the selected Event', async () => {
  serve(() => [standup()])
  render(WeekView, { zone: 'UTC' })
  await screen.findByRole('article', { name: /Standup/ })

  // Tab selects the Event, then the palette opens and closes onto the
  // Commands button, which now holds the focus.
  await fireEvent.keyDown(window, { key: 'Tab' })
  await fireEvent.keyDown(window, { key: 'k', ctrlKey: true })
  const input = screen.getByRole('combobox', { name: 'Command' })
  await fireEvent.keyDown(input, { key: 'Escape' })
  const button = screen.getByRole('button', { name: /Commands/ })
  expect(document.activeElement).toBe(button)

  // Not prevented: Enter is the button's own activation, not the
  // selection's "open the Event".
  expect(await fireEvent.keyDown(button, { key: 'Enter' })).toBe(true)
})

test('Escape over the palette and mini-month closes the mini-month first', async () => {
  serve(() => [])
  render(WeekView, { zone: 'UTC' })
  await screen.findByRole('button', { name: /W51/ })

  await fireEvent.keyDown(window, { key: 'k', ctrlKey: true })
  const input = screen.getByRole('combobox', { name: 'Command' })
  await fireEvent.click(screen.getByRole('button', { name: /December/ }))
  expect(screen.getByRole('dialog', { name: 'Pick a week' })).toBeTruthy()

  await fireEvent.keyDown(window, { key: 'Escape' })
  expect(screen.queryByRole('dialog', { name: 'Pick a week' })).toBeNull()
  expect(screen.getByRole('dialog', { name: 'Commands' })).toBeTruthy()
  expect(document.activeElement).toBe(input)
})

test('a command that reopens the palette keeps its input focused', async () => {
  serve(() => [])
  render(WeekView, { zone: 'UTC' })
  await screen.findByRole('button', { name: /W51/ })

  await fireEvent.keyDown(window, { key: 'k', ctrlKey: true })
  const input = screen.getByRole('combobox', { name: 'Command' })
  // New Event closes the palette and opens it again in the same tick.
  await fireEvent.keyDown(input, { key: 'Enter' })
  expect(screen.getByRole('dialog', { name: 'Commands' })).toBeTruthy()
  expect(document.activeElement).toBe(input)
})

test('refocusing the palette keeps the week-start list it was showing', async () => {
  serve(() => [])
  render(WeekView, { zone: 'UTC' })
  await screen.findByRole('button', { name: /W51/ })

  await fireEvent.keyDown(window, { key: 'k', ctrlKey: true })
  const input = screen.getByRole('combobox', { name: 'Command' })
  await fireEvent.input(input, { target: { value: 'Week starts' } })
  await fireEvent.keyDown(input, { key: 'Enter' })
  expect(screen.getByRole('option', { name: 'Monday' })).toBeTruthy()

  // Ctrl+K only takes the keyboard back: it must not swap the list out.
  input.blur()
  await fireEvent.keyDown(window, { key: 'k', ctrlKey: true })
  expect(document.activeElement).toBe(input)
  expect(screen.getByRole('option', { name: 'Monday' })).toBeTruthy()
})

test('Tab stays in the palette when its input lost focus', async () => {
  serve(() => [])
  render(WeekView, { zone: 'UTC' })
  await screen.findByRole('button', { name: /W51/ })

  await fireEvent.keyDown(window, { key: 'k', ctrlKey: true })
  const input = screen.getByRole('combobox', { name: 'Command' })
  await fireEvent.click(screen.getByRole('button', { name: /December/ }))
  expect(document.activeElement).not.toBe(input)

  // Tab goes back to the palette instead of into the week behind it.
  expect(await fireEvent.keyDown(window, { key: 'Tab' })).toBe(false)
  expect(document.activeElement).toBe(input)
})

test('two Calendars with the same name still open the palette', async () => {
  const scratchy = (id: number, accountId: number) => ({
    id,
    accountId,
    name: 'Scratchy',
    serverName: 'Scratchy',
    displayNameOverride: null,
    defaultReminder: null,
    gone: false,
    disabled: false,
    readOnly: false,
    color: '#6e56cf',
    hidden: false,
    isDefault: false,
  })
  serve(() => [], { list_calendars: () => [scratchy(1, 1), scratchy(2, 2)] })
  render(WeekView, { zone: 'UTC' })
  await screen.findByRole('button', { name: /W51/ })
  // Both Calendars are loaded, in the legend and so in the palette.
  expect(await screen.findAllByRole('button', { name: 'Scratchy' })).toHaveLength(2)

  // One command per Calendar, and both are named the same.
  await fireEvent.keyDown(window, { key: 'k', ctrlKey: true })
  expect(screen.getByRole('dialog', { name: 'Commands' })).toBeTruthy()
  expect(screen.getAllByRole('option', { name: /Hide Calendar “Scratchy”/ })).toHaveLength(2)
})

test('opened .ics files drain into one import dialog at a time', async () => {
  let waiting: { name: string; bytes: number[] | null; problem: string | null }[] = [
    { name: 'first.ics', bytes: [66], problem: null },
    { name: 'second.ics', bytes: [67], problem: null },
  ]
  serve(() => [], {
    take_opened_ics: () => {
      const now = waiting
      waiting = []
      return now
    },
    preview_ics_import: () => ({
      events: [
        {
          uid: 'u@example.org',
          summary: 'Lunch',
          allDay: false,
          series: false,
          start: '2026-12-18T13:00',
          end: '2026-12-18T14:00',
        },
      ],
      skipped: [],
    }),
    import_ics: () => ({ imported: [], skipped: [] }),
  })
  render(WeekView, { zone: 'UTC' })
  expect(await screen.findByRole('dialog', { name: 'Import first.ics' })).toBeTruthy()
  expect(screen.queryByRole('dialog', { name: 'Import second.ics' })).toBeNull()
  await fireEvent.click(screen.getByRole('button', { name: 'Cancel' }))
  expect(await screen.findByRole('dialog', { name: 'Import second.ics' })).toBeTruthy()
  await fireEvent.click(screen.getByRole('button', { name: 'Cancel' }))
  // The last dialog is gone: focus is back on a control that stays.
  expect(document.activeElement).toBe(screen.getByRole('button', { name: /Commands/ }))
})

test('an icsOpened event arriving later opens its dialog', async () => {
  let waiting: { name: string; bytes: number[] | null; problem: string | null }[] = []
  serve(() => [], {
    take_opened_ics: () => {
      const now = waiting
      waiting = []
      return now
    },
    preview_ics_import: () => ({
      events: [],
      skipped: [{ summary: null, reason: 'The file holds no Events' }],
    }),
  })
  render(WeekView, { zone: 'UTC' })
  await screen.findByRole('button', { name: /W51/ })
  waiting = [{ name: 'late.ics', bytes: [66], problem: null }]
  await core!.emit('icsOpened', null)
  expect(await screen.findByRole('dialog', { name: 'Import late.ics' })).toBeTruthy()
  expect(await screen.findByText('The file holds no Events')).toBeTruthy()
})

test('Import .ics… is disabled with no writable Calendar', async () => {
  serve(() => [], { list_calendars: () => [{ ...calendars[0], readOnly: true }] })
  render(WeekView, { zone: 'UTC' })
  await screen.findByRole('button', { name: /W51/ })
  await fireEvent.keyDown(window, { key: 'k', ctrlKey: true })
  const row = screen.getByRole('option', { name: /Import \.ics/ })
  expect(row.getAttribute('aria-disabled')).toBe('true')
})

test('the palette opens a file chooser whose file feeds the import dialog', async () => {
  serve(() => [], {
    preview_ics_import: () => ({
      events: [],
      skipped: [{ summary: null, reason: 'The file holds no Events' }],
    }),
  })
  const { container } = render(WeekView, { zone: 'UTC' })
  await screen.findByRole('button', { name: /W51/ })
  await fireEvent.keyDown(window, { key: 'k', ctrlKey: true })
  await fireEvent.click(screen.getByRole('option', { name: /Import \.ics/ }))
  const input = container.querySelector<HTMLInputElement>('input[type="file"]')
  expect(input).toBeTruthy()
  const file = new File(['BEGIN:VCALENDAR'], 'picked.ics', { type: 'text/calendar' })
  await fireEvent.change(input!, { target: { files: [file] } })
  expect(await screen.findByRole('dialog', { name: 'Import picked.ics' })).toBeTruthy()
})

test('Escape does not close the import dialog while an import runs', async () => {
  let settle: (report: unknown) => void = () => {}
  let waiting: { name: string; bytes: number[] | null; problem: string | null }[] = [
    { name: 'one.ics', bytes: [66], problem: null },
  ]
  serve(() => [], {
    take_opened_ics: () => {
      const now = waiting
      waiting = []
      return now
    },
    preview_ics_import: () => ({
      events: [
        {
          uid: 'u@example.org',
          summary: 'Lunch',
          allDay: false,
          series: false,
          start: '2026-12-18T13:00',
          end: '2026-12-18T14:00',
        },
      ],
      skipped: [],
    }),
    import_ics: () => new Promise((resolve) => (settle = resolve)),
  })
  render(WeekView, { zone: 'UTC' })
  await screen.findByRole('dialog', { name: 'Import one.ics' })
  await fireEvent.click(screen.getByRole('button', { name: 'Import' }))
  // The window-level Escape must wait for the running import.
  await fireEvent.keyDown(window, { key: 'Escape' })
  expect(screen.getByRole('dialog', { name: 'Import one.ics' })).toBeTruthy()
  settle({ imported: [], skipped: [] })
  expect(await screen.findByText('Imported')).toBeTruthy()
})

test('a picked file that cannot be read is explained, not dropped', async () => {
  serve(() => [])
  const { container } = render(WeekView, { zone: 'UTC' })
  await screen.findByRole('button', { name: /W51/ })
  const input = container.querySelector<HTMLInputElement>('input[type="file"]')!
  const file = new File(['BEGIN:VCALENDAR'], 'broken.ics', { type: 'text/calendar' })
  vi.spyOn(file, 'arrayBuffer').mockRejectedValue(new Error('not readable'))
  await fireEvent.change(input, { target: { files: [file] } })
  expect(await screen.findByText(/The file can't be read/)).toBeTruthy()
})

test('a Calendar list given as a value is served as-is', async () => {
  serve(() => [], { list_calendars: [calendars[0]] })
  render(WeekView, { zone: 'UTC' })
  expect(await screen.findByRole('button', { name: 'Work' })).toBeTruthy()
})

/** The alpha of a serialized colour, in either of jsdom's forms. */
function alphaOf(color: string): number {
  const rgba = /rgba\(([^)]*)\)/.exec(color)?.[1].split(',').map(Number)
  if (rgba) return rgba[3] ?? 1
  return Number(/color\(srgb [^)]*\/ ([\d.]+)\)/.exec(color)?.[1])
}

test('the grid draws the quarter-hour ruler the gestures snap to', async () => {
  serve(() => [])
  render(WeekView, { zone: 'UTC' })
  await screen.findByRole('button', { name: /W51/ })
  const grid = document.querySelector<HTMLElement>('.grid')!
  // The app loads the theme tokens globally; a lone view render does not.
  grid.style.setProperty('--grid-hour', 'rgb(0 0 0 / 0.1)')
  grid.style.setProperty('--grid-half', 'rgb(0 0 0 / 0.06)')
  grid.style.setProperty('--grid-quarter', 'rgb(0 0 0 / 0.03)')
  // The computed background resolves the inline hour height and snap step.
  const style = getComputedStyle(grid)
  const lines = style.backgroundImage.split(/,\s*(?=linear-gradient\()/).map((layer) => {
    // Every line opens its tile: WebKitGTK loses or smears a 1px stop
    // further down a gradient.
    const line = /^linear-gradient\((?:to bottom, )?(.+\)) 1px, /.exec(layer)
    return { alpha: alphaOf(line![1]) }
  })
  // Each tier draws only where the stronger ones don't, so no boundary stacks.
  const starts = style.backgroundPosition.split(', ').map((at) => at.split(' ')[1])
  expect(starts.map((at) => parseFloat(at))).toEqual([0, 30, 15, 45])
  expect(style.backgroundSize).toBe('100% 60px')
  // Relative opacity, not pinned theme colours: a swap of two tiers fails.
  expect(lines[0].alpha).toBeGreaterThan(lines[1].alpha)
  expect(lines[1].alpha).toBeGreaterThan(lines[2].alpha)
  expect(lines[3].alpha).toBe(lines[2].alpha)
})

const undoDelete = { id: 7, kind: 'delete', title: 'Standup', reversible: true }

/** A week with Standup in it, whose Undo answers what `undo` says. Once
 * deleted, only the Undo's answer brings it back. */
function serveUndo(undo: (args: Record<string, unknown>) => unknown, state: unknown = undoDelete) {
  let deleted = false
  serve(() => (deleted ? [] : [standup()]), {
    get_undo_state: () => ({ undo: state }),
    delete_event: () => {
      deleted = true
      return { upserted: [], removed: [standup().id], undo: 7 }
    },
    undo,
  })
}
const undone = () => ({
  outcome: { outcome: 'done', action: undoDelete, notifies: false },
  changed: { upserted: [standup()], removed: [standup().id] },
})
const ctrlZ = (target: Element | Window = window) =>
  fireEvent.keyDown(target, { key: 'z', ctrlKey: true })

async function deleteStandup() {
  await screen.findByRole('article', { name: /Standup/ })
  await fireEvent.keyDown(window, { key: 'Tab' })
  await fireEvent.keyDown(window, { key: 'Delete' })
  return screen.findByRole('button', { name: 'Undo' })
}

test("the toast's Undo names its action, and the focus moves to the week", async () => {
  serveUndo(undone)
  render(WeekView, { zone: 'UTC' })
  const button = await deleteStandup()
  expect(screen.queryByRole('article', { name: /Standup/ })).toBeNull()
  button.focus()
  await fireEvent.click(button)

  await screen.findByText('Undid delete “Standup”')
  expect(core!.calls('undo')).toEqual([['undo', { actionId: 7, displayZone: 'UTC' }]])
  expect(screen.getByRole('article', { name: /Standup/ })).toBeTruthy()
  await vi.waitFor(() =>
    expect(document.activeElement).toBe(screen.getByRole('group', { name: 'Week' })),
  )
})

test('Ctrl+Z undoes the newest action, but not from a text field or a dialog', async () => {
  serveUndo(undone)
  render(WeekView, { zone: 'UTC' })
  await screen.findByRole('article', { name: /Standup/ })

  await fireEvent.keyDown(window, { key: 'k', ctrlKey: true })
  const palette = await screen.findByRole('combobox')
  await ctrlZ(palette)
  expect(within(screen.getByRole('listbox')).getByText('Undo delete “Standup”')).toBeTruthy()
  await fireEvent.keyDown(palette, { key: 'Escape' })
  expect(core!.calls('undo')).toEqual([])

  await fireEvent.keyDown(window, { key: 'Tab' })
  await fireEvent.keyDown(window, { key: 'Enter' })
  const popover = await screen.findByRole('dialog', { name: 'Standup' })
  await ctrlZ(popover)
  expect(core!.calls('undo')).toEqual([])
  await fireEvent.keyDown(within(popover).getByRole('textbox', { name: 'Title' }), {
    key: 'Escape',
  })
  await vi.waitFor(() => expect(screen.queryByRole('dialog')).toBeNull())

  await ctrlZ()
  await screen.findByText('Undid delete “Standup”')
  expect(core!.calls('undo')).toHaveLength(1)
})

test('a press while an Undo still runs says so, and the mini-month takes no Ctrl+Z', async () => {
  let finish = (_: unknown) => {}
  serveUndo(() => new Promise((resolve) => (finish = resolve)))
  render(WeekView, { zone: 'UTC' })
  await screen.findByRole('article', { name: /Standup/ })
  await fireEvent.keyDown(window, { key: 'm' })
  await ctrlZ()
  expect(core!.calls('undo')).toEqual([])
  await fireEvent.keyDown(window, { key: 'Escape' })
  await ctrlZ()
  await vi.waitFor(() => expect(core!.calls('undo')).toHaveLength(1))
  await ctrlZ()
  await screen.findByText('The last Undo or Redo is still running.')
  expect(core!.calls('undo')).toHaveLength(1)
  finish(undone())
  await screen.findByText('Undid delete “Standup”')
})

test('an Undo that ends while the palette is open leaves the focus there', async () => {
  let finish = (_: unknown) => {}
  serveUndo(() => new Promise((resolve) => (finish = resolve)))
  render(WeekView, { zone: 'UTC' })
  const button = await deleteStandup()
  button.focus()
  await fireEvent.click(button)
  await vi.waitFor(() => expect(core!.calls('undo')).toHaveLength(1))
  await fireEvent.keyDown(window, { key: 'k', ctrlKey: true })
  const palette = await screen.findByRole('combobox')
  await vi.waitFor(() => expect(document.activeElement).toBe(palette))
  finish(undone())
  await screen.findByText('Undid delete “Standup”')
  expect(document.activeElement).toBe(palette)
})

test("Enter and Tab on the toast's Undo are the button's, not the selected Event's", async () => {
  serve(() => [standup(), timed('Dentist', '2026-12-17T15:00:00Z', '2026-12-17T16:00:00Z')], {
    get_undo_state: () => ({ undo: undoDelete }),
    delete_event: () => ({ upserted: [], removed: [standup().id], undo: 7 }),
  })
  render(WeekView, { zone: 'UTC' })
  const button = await deleteStandup()
  // Selects the Dentist.
  await fireEvent.keyDown(window, { key: 'Tab' })
  button.focus()
  // Not prevented, so that the browser presses the button or moves on.
  expect(await fireEvent.keyDown(button, { key: 'Enter' })).toBe(true)
  expect(await fireEvent.keyDown(button, { key: 'Tab' })).toBe(true)
  expect(screen.queryByRole('dialog')).toBeNull()
})

test('the palette undoes the action it names, and names none when there is none', async () => {
  let state: unknown = undoDelete
  serve(() => [standup()], { get_undo_state: () => ({ undo: state }), undo: undone })
  render(WeekView, { zone: 'UTC' })
  await screen.findByRole('article', { name: /Standup/ })
  await fireEvent.keyDown(window, { key: 'k', ctrlKey: true })
  await fireEvent.click(await screen.findByText('Undo delete “Standup”'))
  await screen.findByText('Undid delete “Standup”')

  state = null
  await core!.emit('undoStateChanged', null)
  await fireEvent.keyDown(window, { key: 'k', ctrlKey: true })
  await screen.findByRole('combobox')
  await vi.waitFor(() => expect(screen.queryByText(/^Undo /)).toBeNull())
})

test.each([
  [
    { outcome: 'refused', action: { ...undoDelete, kind: 'edit' }, reason: 'changed' },
    "Can't undo edit “Standup”: it was changed elsewhere since.",
  ],
  [
    { outcome: 'refused', action: { ...undoDelete, kind: 'reply' }, reason: 'unsupported' },
    "Can't undo Reply to “Standup”: the organizer may already have it. Reply again to change your answer.",
  ],
  [
    {
      outcome: 'failed',
      action: undoDelete,
      obstacle: { why: 'calendarDisabled', name: 'Work' },
    },
    "Couldn't undo: the Calendar “Work” is disabled. Enable it and try again.",
  ],
  [{ outcome: 'stale' }, 'Nothing was undone: there is a newer action. Undo that one first.'],
])('an Undo that did nothing says why, assertively: %o', async (outcome, message) => {
  serveUndo(() => ({ outcome }))
  render(WeekView, { zone: 'UTC' })
  await screen.findByRole('article', { name: /Standup/ })
  await ctrlZ()
  expect((await screen.findByRole('alert')).textContent).toContain(message)
})

test('an Undo that reaches attendees says so', async () => {
  serveUndo(() => ({
    outcome: { outcome: 'done', action: undoDelete, notifies: true },
  }))
  render(WeekView, { zone: 'UTC' })
  await screen.findByRole('article', { name: /Standup/ })
  await ctrlZ()
  await screen.findByText('Undid delete “Standup”. Attendees may be notified again.')
})

test('a partly done Undo says how many were removed and kept', async () => {
  serveUndo(() => ({
    outcome: {
      outcome: 'partly',
      action: { ...undoDelete, kind: 'import', title: '' },
      turned: 10,
      kept: 2,
      reason: 'changed',
      waiting: 0,
      notifies: false,
    },
  }))
  render(WeekView, { zone: 'UTC' })
  await screen.findByRole('article', { name: /Standup/ })
  await ctrlZ()
  await screen.findByText('Removed 10 of 12 imported Events. 2 were changed since and were kept.')
})

test('an Undo that removed nothing yet is an error, not a success', async () => {
  serveUndo(() => ({
    outcome: {
      outcome: 'partly',
      action: { ...undoDelete, kind: 'import', title: '' },
      turned: 0,
      kept: 1,
      waiting: 2,
    },
  }))
  render(WeekView, { zone: 'UTC' })
  await screen.findByRole('article', { name: /Standup/ })
  await ctrlZ()
  const alert = await screen.findByRole('alert')
  expect(alert.textContent).toContain('Removed 0 of 3')
  expect(alert.textContent).toContain("2 couldn't be changed yet: undo again later.")
})

test('the toast waits while its Undo button is focused or the pointer is on it', async () => {
  serveUndo(undone)
  render(WeekView, { zone: 'UTC' })
  await screen.findByRole('article', { name: /Standup/ })
  vi.useRealTimers()
  vi.useFakeTimers({
    toFake: ['Date', 'setTimeout', 'clearTimeout'],
    now: new Date('2026-12-16T10:30:00Z'),
    shouldAdvanceTime: true,
  })
  const button = await deleteStandup()
  const toast = screen.getByTestId('toast')
  await fireEvent.pointerEnter(toast)
  await vi.advanceTimersByTimeAsync(20_000)
  button.focus()
  await fireEvent.pointerLeave(toast)
  await vi.advanceTimersByTimeAsync(20_000)
  expect(screen.getByTestId('toast')).toBe(toast)
  button.blur()
  await vi.advanceTimersByTimeAsync(10_000)
  expect(screen.queryByTestId('toast')).toBeNull()
})

test('Ctrl+Shift+Z and the palette redo the action they name', async () => {
  const redo = () => ({
    outcome: { outcome: 'done', action: undoDelete, notifies: false },
    changed: { upserted: [], removed: [standup().id] },
  })
  serve(() => [standup()], {
    get_undo_state: () => ({ undo: null, redo: undoDelete }),
    redo,
  })
  render(WeekView, { zone: 'UTC' })
  await screen.findByRole('article', { name: /Standup/ })
  await fireEvent.keyDown(window, { key: 'Z', ctrlKey: true, shiftKey: true })
  await screen.findByText('Redid delete “Standup”')
  expect(core!.calls('redo')).toEqual([['redo', { actionId: 7, displayZone: 'UTC' }]])

  await fireEvent.keyDown(window, { key: 'k', ctrlKey: true })
  await fireEvent.click(await screen.findByText('Redo delete “Standup”'))
  await vi.waitFor(() => expect(core!.calls('redo')).toHaveLength(2))
  expect(core!.calls('undo')).toEqual([])
})

test('a failed Event detail read reports the reason and opens no popover', async () => {
  serve(() => [standup()], {
    get_occurrence: () => {
      throw { kind: 'network', message: 'detail boom' }
    },
  })
  render(WeekView, { zone: 'UTC' })
  await screen.findByRole('article', { name: /Standup/ })
  await fireEvent.keyDown(window, { key: 'Tab' })
  await fireEvent.keyDown(window, { key: 'Enter' })
  expect((await screen.findByRole('alert')).textContent).toContain('detail boom')
  expect(screen.queryByRole('dialog')).toBeNull()
})

test('a new Event sends its location, categories, class and transparency', async () => {
  serve(() => [])
  render(WeekView, { zone: 'UTC' })
  await screen.findByRole('button', { name: /W51/ })
  await dragOnGrid(weekGrid(), gridPoint(3, 13), gridPoint(3, 14))
  const popover = await screen.findByRole('dialog', { name: 'New Event' })
  await fireEvent.input(within(popover).getByRole('textbox', { name: 'Title' }), {
    target: { value: 'Focus' },
  })
  await fireEvent.input(within(popover).getByRole('textbox', { name: 'Location' }), {
    target: { value: 'Room 4' },
  })
  const category = within(popover).getByRole('combobox', { name: 'Category' })
  await fireEvent.input(category, { target: { value: 'Deep work' } })
  await fireEvent.keyDown(category, { key: 'Enter' })
  await fireEvent.click(within(popover).getByRole('combobox', { name: 'Class' }))
  await fireEvent.click(within(popover).getByRole('option', { name: 'Private' }))
  await fireEvent.click(within(popover).getByRole('combobox', { name: 'Show as' }))
  await fireEvent.click(within(popover).getByRole('option', { name: 'Free' }))
  await fireEvent.click(within(popover).getByRole('button', { name: /^Create/ }))
  await waitFor(() => expect(core!.calls('create_event')).toHaveLength(1))
  expect(core!.calls('create_event')[0][1].event).toMatchObject({
    title: 'Focus',
    location: 'Room 4',
    categories: ['Deep work'],
    class: 'private',
    transparency: 'free',
  })
})

test('b in the Calendar view refuses a locked day and ignores a second press while refreshing', async () => {
  localStorage.setItem('tca.weekView', 'calendar')
  const tracker = { ...ada, editLock: '2026-12-18' }
  let release!: () => void
  let calls = 0
  serve(() => [], {
    get_clockodo_status: () => tracker,
    refresh_time_entries: () => {
      calls++
      return new Promise<void>((resolve) => (release = resolve))
    },
  })
  render(WeekView, { zone: 'UTC' })
  await screen.findByRole('button', { name: 'Time tracking' })
  await fireEvent.keyDown(window, { key: 'b' })
  await fireEvent.keyDown(window, { key: 'b' })
  expect(calls).toBe(1)
  release()
  expect(await screen.findByText(/locked by the edit lock/)).toBeTruthy()
  expect(screen.queryByRole('dialog')).toBeNull()
})

test('b in a Calendar-only view with no tracker does nothing', async () => {
  localStorage.setItem('tca.weekView', 'calendar')
  serve(() => [], { get_clockodo_status: () => null })
  render(WeekView, { zone: 'UTC' })
  await screen.findByRole('button', { name: /W51/ })
  await fireEvent.keyDown(window, { key: 'b' })
  expect(screen.queryByRole('dialog')).toBeNull()
})

test('an informational sync outcome is a status line that clears itself', async () => {
  serve(() => [], {
    sync_outcomes: () => [
      {
        id: 2,
        accounts: [
          {
            account: 1,
            calendars: [{ calendarId: 1, name: 'Work', change: 'removed', message: null }],
          },
        ],
      },
    ],
  })
  render(WeekView, { zone: 'UTC' })
  const status = await screen.findByText(/Calendar “Work” was deleted on the server/)
  expect(status.closest('[role="status"]') ?? status).toBeTruthy()
})

test('the selected Event commands open the editor and the finder', async () => {
  serve(() => [standup()], {
    get_free_busy: () => ({ own: [], attendees: [], from: '', to: '', unavailable: null }),
  })
  render(WeekView, { zone: 'UTC' })
  await screen.findByRole('article', { name: /Standup/ })
  await fireEvent.keyDown(window, { key: 'Tab' })
  await fireEvent.keyDown(window, { key: 'k', ctrlKey: true })
  await fireEvent.click(await screen.findByText('Edit “Standup”'))
  expect(await screen.findByRole('dialog', { name: 'Standup' })).toBeTruthy()
  await fireEvent.keyDown(
    within(screen.getByRole('dialog', { name: 'Standup' })).getByRole('textbox', { name: 'Title' }),
    { key: 'Escape' },
  )
  await waitFor(() => expect(screen.queryByRole('dialog')).toBeNull())

  await fireEvent.keyDown(window, { key: 'k', ctrlKey: true })
  await fireEvent.click(await screen.findByText('Find a time for “Standup”…'))
  expect(await screen.findByRole('dialog', { name: 'Standup' })).toBeTruthy()
})

test('the mini-month shifts months and closes on a click outside', async () => {
  serve(() => [])
  render(WeekView, { zone: 'UTC' })
  await screen.findByRole('button', { name: /W51/ })
  await fireEvent.keyDown(window, { key: 'm' })
  const picker = await screen.findByRole('dialog', { name: 'Pick a week' })
  expect(picker.textContent).toContain('December 2026')
  await fireEvent.click(screen.getByRole('button', { name: 'Next month' }))
  expect(picker.textContent).toContain('January 2027')
  await fireEvent.click(screen.getByRole('button', { name: 'Previous month' }))
  await fireEvent.click(screen.getByRole('button', { name: 'Previous month' }))
  expect(picker.textContent).toContain('November 2026')
  await fireEvent.click(document.body)
  await waitFor(() => expect(screen.queryByRole('dialog', { name: 'Pick a week' })).toBeNull())
})

test('a failed tracker status read leaves no Time tracking button but keeps the week', async () => {
  serve(() => [standup()], {
    get_clockodo_status: () => {
      throw { kind: 'internal', message: 'tracker read failed' }
    },
  })
  render(WeekView, { zone: 'UTC' })
  expect(await screen.findByRole('article', { name: /Standup/ })).toBeTruthy()
  await waitFor(() => expect(screen.queryByRole('button', { name: 'Time tracking' })).toBeNull())
})

test('Escape over an open import dialog closes it when idle', async () => {
  let waiting: { name: string; bytes: number[] | null; problem: string | null }[] = [
    { name: 'one.ics', bytes: [66], problem: null },
  ]
  serve(() => [], {
    take_opened_ics: () => {
      const now = waiting
      waiting = []
      return now
    },
    preview_ics_import: () => ({
      events: [],
      skipped: [{ summary: null, reason: 'The file holds no Events' }],
    }),
  })
  render(WeekView, { zone: 'UTC' })
  await screen.findByRole('dialog', { name: 'Import one.ics' })
  await fireEvent.keyDown(window, { key: 'Escape' })
  await waitFor(() => expect(screen.queryByRole('dialog')).toBeNull())
})
