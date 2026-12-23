// Copyright 2026 hrzlgnm
// SPDX-License-Identifier: MIT

import { describe, expect, it } from 'vitest'
import type { CalendarView, TimeEntryView, TimeTrackingRangeView } from '../contract'
import { createRangeLoader, type RangeLoad, type RangeSource } from './range-load'
import { timeTrackingRange } from '../time-tracking/range'

/** A promise the test settles by hand. */
function deferred<T>() {
  let resolve!: (value: T) => void
  let reject!: (error: unknown) => void
  const promise = new Promise<T>((yes, no) => {
    resolve = yes
    reject = no
  })
  return { promise, resolve, reject }
}

const calendar = (id: number) => ({ id }) as CalendarView
const entryOn = (id: number, day: string) =>
  ({ id, start: `${day}T08:00:00Z`, end: `${day}T09:00:00Z` }) as TimeEntryView
const rangeOf = (...timeEntries: TimeEntryView[]): TimeTrackingRangeView => ({
  timeEntries,
  absences: [],
  nonbusinessDays: [],
  targets: [],
})

/** Which range a fake read was asked for. */
interface Query {
  from: string
  to: string
  zone: string
  calendarIds: number[]
}

/** A source of Time entries behind a Calendar list, answered by the test in
 * any order: it exercises what both domains' sources use. */
function fakeCore() {
  const lists: ReturnType<typeof deferred<CalendarView[]>>[] = []
  const ranges: { query: Query; answer: ReturnType<typeof deferred<TimeTrackingRangeView>> }[] = []
  const source: RangeSource<TimeTrackingRangeView, CalendarView[]> = {
    list() {
      const answer = deferred<CalendarView[]>()
      lists.push(answer)
      return answer.promise
    },
    read(from, to, zone, calendars) {
      const answer = deferred<TimeTrackingRangeView>()
      ranges.push({ query: { from, to, zone, calendarIds: calendars.map((c) => c.id) }, answer })
      return answer.promise
    },
    cut: timeTrackingRange({ getTimeTrackingRange: () => Promise.reject() }).cut,
  }
  return { lists, ranges, ...source }
}

const settle = () => new Promise((resolve) => setTimeout(resolve))

const DECEMBER = { from: '2026-11-30', to: '2027-01-03' }
const week = (monday: string): string[] =>
  Array.from({ length: 7 }, (_, i) => {
    const day = new Date(`${monday}T00:00:00Z`)
    day.setUTCDate(day.getUTCDate() + i)
    return day.toISOString().slice(0, 10)
  })
const request = (monday: string, overrides: Partial<RangeLoad> = {}): RangeLoad => ({
  week: week(monday),
  zone: 'UTC',
  month: DECEMBER,
  ...overrides,
})

/** Loads the week of 14 December, answering its reads, and lets the month
 * preload that follows land with `month`. */
async function loadWithPreload(core: ReturnType<typeof fakeCore>, month: TimeTrackingRangeView) {
  const loader = createRangeLoader(core)
  const loading = loader.load(request('2026-12-14'))
  core.lists[0].resolve([calendar(1)])
  await settle()
  core.ranges[0].answer.resolve(rangeOf(entryOn(1, '2026-12-14')))
  await loading
  core.ranges[1].answer.resolve(month)
  await settle()
  return loader
}

describe('range loader', () => {
  it('paints a read week with its Calendars, then preloads its month', async () => {
    const core = fakeCore()
    const loader = createRangeLoader(core)
    const loading = loader.load(request('2026-12-14'))
    expect(loader.snapshot().loading).toBe(true)
    core.lists[0].resolve([calendar(1), calendar(2)])
    await settle()
    expect(core.ranges[0].query).toMatchObject({
      from: '2026-12-14',
      to: '2026-12-20',
      calendarIds: [1, 2],
      zone: 'UTC',
    })
    const range = rangeOf(entryOn(1, '2026-12-14'))
    core.ranges[0].answer.resolve(range)
    await loading
    expect(loader.snapshot()).toMatchObject({
      painted: { timeEntries: range.timeEntries },
      listed: { value: [calendar(1), calendar(2)], retire: false },
      loading: false,
    })
    expect(core.ranges[1].query).toMatchObject({
      from: DECEMBER.from,
      to: DECEMBER.to,
      calendarIds: [1, 2],
    })
  })

  it('drops an older load’s answer that lands after a newer one', async () => {
    const core = fakeCore()
    const loader = createRangeLoader(core)
    const older = loader.load(request('2026-12-14'))
    const newer = loader.load(request('2026-12-21'))
    core.lists[1].resolve([calendar(1)])
    await settle()
    const fresh = rangeOf(entryOn(2, '2026-12-21'))
    core.ranges[0].answer.resolve(fresh)
    await newer
    core.lists[0].resolve([calendar(1)])
    await settle()
    // ranges[1] is the newer load's month preload: the older read is last.
    core.ranges.at(-1)!.answer.resolve(rangeOf(entryOn(1, '2026-12-14')))
    await older
    expect(loader.snapshot().painted?.timeEntries).toBe(fresh.timeEntries)
    expect(loader.snapshot().loading).toBe(false)
  })

  it('paints a new object even for an answer the core handed back before', async () => {
    const core = fakeCore()
    const loader = createRangeLoader(core)
    const range = rangeOf()
    const paints: unknown[] = []
    loader.onChange((snapshot) => paints.push(snapshot.painted))
    for (const day of ['2026-12-14', '2026-11-02']) {
      const loading = loader.load(request(day, { month: { from: day, to: day } }))
      core.lists.at(-1)!.resolve([calendar(1)])
      await settle()
      core.ranges.at(-1)!.answer.resolve(range)
      await loading
    }
    const painted = paints.filter((one, i) => one && one !== paints[i - 1])
    expect(painted).toHaveLength(2)
  })

  it('reports only the newest load failing, keeping its Calendars', async () => {
    const core = fakeCore()
    const loader = createRangeLoader(core)
    const loading = loader.load(request('2026-12-14'))
    core.lists[0].resolve([calendar(1)])
    await settle()
    core.ranges[0].answer.reject({ kind: 'network', message: 'offline' })
    await loading
    expect(loader.snapshot()).toMatchObject({
      failure: { error: { message: 'offline' } },
      listed: { value: [calendar(1)], retire: true },
      loading: false,
      painted: null,
    })
  })

  it('clears the failure when a later load paints, read or cached', async () => {
    const core = fakeCore()
    const loader = await loadWithPreload(core, rangeOf())
    const failing = loader.load(request('2026-11-02'))
    core.lists.at(-1)!.reject({ kind: 'network', message: 'offline' })
    await failing
    expect(loader.snapshot().failure).not.toBeNull()
    // The preloaded December paints from the cache.
    void loader.load(request('2026-12-21'))
    expect(loader.snapshot().failure).toBeNull()

    const failingAgain = loader.load(request('2026-11-02'))
    core.lists.at(-1)!.reject({ kind: 'network', message: 'offline' })
    await failingAgain
    const reading = loader.load(request('2026-11-09'))
    core.lists.at(-1)!.resolve([calendar(1)])
    await settle()
    core.ranges.at(-1)!.answer.resolve(rangeOf())
    await reading
    expect(loader.snapshot().failure).toBeNull()
  })

  describe('cached paint', () => {
    it('paints a week the preloaded month covers with no range read, cut to the week', async () => {
      const core = fakeCore()
      const loader = await loadWithPreload(
        core,
        rangeOf(entryOn(1, '2026-12-14'), entryOn(2, '2026-12-22')),
      )
      const reads = core.ranges.length
      void loader.load(request('2026-12-21'))
      expect(core.ranges).toHaveLength(reads)
      expect(loader.snapshot().loading).toBe(false)
      expect(loader.snapshot().painted?.timeEntries?.map((one) => one.id)).toEqual([2])
      // The Calendars are read behind it, and land without a repaint.
      const painted = loader.snapshot().painted
      core.lists.at(-1)!.resolve([calendar(1)])
      await settle()
      expect(loader.snapshot()).toMatchObject({
        listed: { value: [calendar(1)], retire: true },
      })
      expect(loader.snapshot().painted).toBe(painted)
    })

    it('reads again for a week in another zone than the preload', async () => {
      const core = fakeCore()
      const loader = await loadWithPreload(core, rangeOf())
      const reads = core.ranges.length
      void loader.load(request('2026-12-21', { zone: 'Europe/Berlin' }))
      expect(loader.snapshot().loading).toBe(true)
      core.lists.at(-1)!.resolve([calendar(1)])
      await settle()
      expect(core.ranges).toHaveLength(reads + 1)
    })

    it('supersedes a read still in flight', async () => {
      const core = fakeCore()
      const loader = await loadWithPreload(core, rangeOf())
      const slow = loader.load(request('2026-12-14', { zone: 'Europe/Berlin' }))
      void loader.load(request('2026-12-21'))
      const cached = loader.snapshot().painted
      core.lists.at(-2)!.resolve([calendar(1)])
      await settle()
      core.ranges.at(-1)!.answer.resolve(rangeOf())
      await slow
      expect(loader.snapshot().painted).toBe(cached)
      expect(loader.snapshot().loading).toBe(false)
    })
  })

  describe('reset', () => {
    it('drops a load begun before a reset, leaving the indicator to the next', async () => {
      const core = fakeCore()
      const loader = createRangeLoader(core)
      const epoch = loader.snapshot().epoch
      const loading = loader.load(request('2026-12-14'))
      loader.reset()
      expect(loader.snapshot().epoch).not.toBe(epoch)
      core.lists[0].resolve([calendar(1)])
      await settle()
      core.ranges[0].answer.resolve(rangeOf(entryOn(1, '2026-12-14')))
      await loading
      expect(loader.snapshot()).toMatchObject({ painted: null, listed: null, loading: true })
    })

    it('does not report a failure of a load begun before a reset', async () => {
      const core = fakeCore()
      const loader = createRangeLoader(core)
      const loading = loader.load(request('2026-12-14'))
      loader.reset()
      core.lists[0].reject({ kind: 'network', message: 'offline' })
      await loading
      expect(loader.snapshot().failure).toBeNull()
    })

    it('drops a preload begun before a reset', async () => {
      const core = fakeCore()
      const loader = createRangeLoader(core)
      const loading = loader.load(request('2026-12-14'))
      core.lists[0].resolve([calendar(1)])
      await settle()
      core.ranges[0].answer.resolve(rangeOf())
      await loading
      loader.reset()
      core.ranges[1].answer.resolve(rangeOf())
      await settle()
      void loader.load(request('2026-12-21'))
      expect(loader.snapshot().loading).toBe(true)
    })
  })

  describe('preload invalidation', () => {
    it('drops the preloaded month, so the next week is read', async () => {
      const core = fakeCore()
      const loader = await loadWithPreload(core, rangeOf())
      loader.invalidate()
      void loader.load(request('2026-12-21'))
      expect(loader.snapshot().loading).toBe(true)
    })

    it('drops a preload answer that lands after the invalidation', async () => {
      const core = fakeCore()
      const loader = createRangeLoader(core)
      const loading = loader.load(request('2026-12-14'))
      core.lists[0].resolve([calendar(1)])
      await settle()
      core.ranges[0].answer.resolve(rangeOf())
      await loading
      loader.invalidate()
      core.ranges[1].answer.resolve(rangeOf())
      await settle()
      void loader.load(request('2026-12-21'))
      expect(loader.snapshot().loading).toBe(true)
    })

    it('drops the preload on an explicit reload before reading', async () => {
      const core = fakeCore()
      const loader = await loadWithPreload(core, rangeOf())
      void loader.load(request('2026-12-21', { explicit: true }))
      expect(loader.snapshot().loading).toBe(true)
    })

    it('stays silent when the preload fails', async () => {
      const core = fakeCore()
      const loader = createRangeLoader(core)
      const loading = loader.load(request('2026-12-14'))
      core.lists[0].resolve([calendar(1)])
      await settle()
      core.ranges[0].answer.resolve(rangeOf())
      await loading
      core.ranges[1].answer.reject(new Error('offline'))
      await settle()
      expect(loader.snapshot().failure).toBeNull()
    })
  })
})
