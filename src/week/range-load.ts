// Copyright 2026 hrzlgnm
// SPDX-License-Identifier: MIT

// The shown week's range load and the month preload behind it (#278).
// Three generations keep their answers apart: a newer load overtakes an
// older one, a login change discards whatever began under the previous
// connection, and an invalidation discards a preload still in flight.
// Plain TS, no Svelte: WeekView mirrors `snapshot()` through `onChange`.

import { createSubscribers } from './subscribers'
import type { CalendarView, RangeQuery, RangeView } from '../contract'
import { absencesInWeek, entriesInWeek, touchesDays, type IsoDate } from './layout'

export interface RangeLoad {
  /** The seven days of the shown week. */
  week: IsoDate[]
  zone: string
  /** The displayed weeks around the week's month, preloaded after it. */
  month: { from: IsoDate; to: IsoDate }
  /** A mutation, a failed write or a core announcement: authoritative, so
   * the preload is dropped before reading again. */
  explicit?: boolean
}

export interface RangeSnapshot {
  /** The newest week painted, live or from the preload; a new object on
   * every paint. */
  painted: RangeView | null
  /** The newest authoritative Calendar list. `retire` is set when it came
   * without a paint of its own (behind a cached paint, or beside a failed
   * read): rows of Calendars no longer listed must go then. */
  listed: { calendars: CalendarView[]; retire: boolean } | null
  /** True while the newest read of the shown week is in flight: never for
   * a cached paint or the preload. */
  loading: boolean
  /** The newest load's failure; a new object for each. A failed preload
   * stays silent. */
  failure: { error: unknown } | null
  /** Bumped on every login change: a write begun under an older one is not
   * this view's to show either. */
  loginEpoch: number
}

export interface RangeLoader {
  /** Paints `request.week`, from the preload when it covers it, else from a
   * read that then preloads the month. Resolves once settled. */
  load(request: RangeLoad): Promise<void>
  /** Drops the preload and any preload in flight: the data may have changed. */
  invalidate(): void
  /** The connection may have changed: drops the preload and discards every
   * answer begun under the previous one. */
  loginChanged(): void
  snapshot(): RangeSnapshot
  /** Calls `listener` after every change. Returns the unsubscribe. */
  onChange(listener: (snapshot: RangeSnapshot) => void): () => void
}

/** A month's range answer: one slot, replaced wholesale. */
interface PreloadedMonth {
  from: IsoDate
  to: IsoDate
  zone: string
  range: RangeView
}

export function createRangeLoader(deps: {
  listCalendars: () => Promise<CalendarView[]>
  getRange: (query: RangeQuery) => Promise<RangeView>
}): RangeLoader {
  let state: RangeSnapshot = {
    painted: null,
    listed: null,
    loading: false,
    failure: null,
    loginEpoch: 0,
  }
  // Loads can finish out of order; only the newest may show.
  let loads = 0
  /** Bumped by every invalidation and every preload: an answer from an
   * older one is discarded. */
  let preloadGeneration = 0
  let preloaded: PreloadedMonth | null = null
  const subscribers = createSubscribers<RangeSnapshot>()

  /** Reads the days `from`..`to` of every listed Calendar, with Time entries. */
  const read = (from: IsoDate, to: IsoDate, zone: string, calendars: CalendarView[]) =>
    deps.getRange({
      fromDate: from,
      toDate: to,
      calendarIds: calendars.map((calendar) => calendar.id),
      displayZone: zone,
      includeTimeEntries: true,
    })

  const change = (next: Partial<RangeSnapshot>) => {
    state = { ...state, ...next }
    subscribers.notify(state)
  }

  function invalidate() {
    preloaded = null
    preloadGeneration += 1
  }

  /** Reads a month into the cache. It only fills the cache, never the
   * shown week, and its failure stays silent. */
  async function preload(month: RangeLoad['month'], zone: string, calendars: CalendarView[]) {
    const generation = ++preloadGeneration
    const epoch = state.loginEpoch
    try {
      // The zone the answer is read in is kept with it: a zone change
      // while the read is in flight must not relabel old-zone data.
      const range = await read(month.from, month.to, zone, calendars)
      if (generation !== preloadGeneration || epoch !== state.loginEpoch) return
      preloaded = { ...month, zone, range }
    } catch {
      // An optimisation's failure stays silent: the week is unaffected.
    }
  }

  async function load({ week, zone, month, explicit = false }: RangeLoad) {
    if (explicit) invalidate()
    const current = ++loads
    const epoch = state.loginEpoch
    const owns = () => current === loads && epoch === state.loginEpoch
    const cached = preloaded
    if (cached && cached.zone === zone && cached.from <= week[0] && cached.to >= week[6]) {
      // The cached paint supersedes any read still in flight: it is newest,
      // so the indicator goes with it and never shows for this switch. Only
      // what touches the week is painted, so a cached month never widens
      // what can be selected or acted on.
      change({
        loading: false,
        failure: null,
        painted: {
          ...cached.range,
          occurrences: cached.range.occurrences.filter(
            (occurrence) => touchesDays(occurrence, week, zone).length > 0,
          ),
          timeEntries: entriesInWeek(cached.range.timeEntries ?? [], week, zone),
          absences: absencesInWeek(cached.range.absences ?? [], week),
        },
      })
      // The paint needs no round trip, but the Calendars may have changed
      // since the preload: read them behind it, without disturbing the week.
      try {
        const calendars = await deps.listCalendars()
        if (owns()) change({ listed: { calendars, retire: true } })
      } catch {
        // The Calendars shown stay until the next read.
      }
      return
    }
    change({ loading: true })
    let calendars: CalendarView[] | null = null
    try {
      calendars = await deps.listCalendars()
      const range = await read(week[0], week[6], zone, calendars)
      if (!owns()) return
      // A copy: every paint is a new object, even for an answer the core
      // handed back before.
      change({
        listed: { calendars, retire: false },
        painted: { ...range },
        loading: false,
        failure: null,
      })
      void preload(month, zone, calendars)
    } catch (error) {
      // The Calendars still land when the range read fails: a preference
      // saved in Accounts must reach the next new Event, not wait for a
      // successful week query.
      const next: Partial<RangeSnapshot> = {}
      if (calendars && owns()) next.listed = { calendars, retire: true }
      // A failure under the previous login is not this one's to show.
      if (owns()) next.failure = { error }
      // Only the newest read owns the indicator: an overtaken answer must
      // not clear it. Neither may a read discarded by a login change: the
      // replacement read (started by that change) owns it from then on.
      if (owns()) next.loading = false
      if (Object.keys(next).length) change(next)
    }
  }

  return {
    load,
    invalidate,
    loginChanged() {
      invalidate()
      change({ loginEpoch: state.loginEpoch + 1 })
    },
    snapshot: () => state,
    onChange: subscribers.onChange,
  }
}
