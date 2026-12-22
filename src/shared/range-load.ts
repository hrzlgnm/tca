// Copyright 2026 hrzlgnm
// SPDX-License-Identifier: MIT

// A domain's range load for the shown week and the month preload behind it
// (#278). Calendar and Time tracking each run their own (ADR 0024), so one's
// change never re-reads the other.
// Three generations keep their answers apart: a newer load overtakes an
// older one, a reset discards whatever began before it (another login's
// answers), and an invalidation discards a preload still in flight.
// Plain TS, no Svelte: WeekView mirrors `snapshot()` through `onChange`.

import { createSubscribers } from './subscribers'
import type { IsoDate } from './layout'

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

export interface RangeSnapshot<Range, Listed> {
  /** The newest week painted, live or from the preload; a new object on
   * every paint. */
  painted: Range | null
  /** The newest answer of `list`. `retire` is set when it came without a
   * paint of its own (behind a cached paint, or beside a failed read): rows
   * of what is no longer listed must go then. */
  listed: { value: Listed; retire: boolean } | null
  /** True while the newest read of the shown week is in flight: never for
   * a cached paint or the preload. */
  loading: boolean
  /** The newest load's failure; a new object for each. A failed preload
   * stays silent. */
  failure: { error: unknown } | null
  /** Bumped on every reset: a write begun under an older one is not this
   * view's to show either. */
  epoch: number
}

export interface RangeLoader<Range, Listed> {
  /** Paints `request.week`, from the preload when it covers it, else from a
   * read that then preloads the month. Resolves once settled. */
  load(request: RangeLoad): Promise<void>
  /** Drops the preload and any preload in flight: the data may have changed. */
  invalidate(): void
  /** The source may have changed (another login): drops the preload and
   * discards every answer begun before. */
  reset(): void
  snapshot(): RangeSnapshot<Range, Listed>
  /** Calls `listener` after every change. Returns the unsubscribe. */
  onChange(listener: (snapshot: RangeSnapshot<Range, Listed>) => void): () => void
}

/** A month's range answer: one slot, replaced wholesale. */
interface PreloadedMonth<Range> {
  from: IsoDate
  to: IsoDate
  zone: string
  range: Range
}

/** Where a loader's ranges come from. */
export interface RangeSource<Range, Listed> {
  /** What a range read needs to know first, re-read behind a cached paint. */
  list: () => Promise<Listed>
  /** Reads the days `from`..`to`, both included. */
  read: (from: IsoDate, to: IsoDate, zone: string, listed: Listed) => Promise<Range>
  /** Cuts a preloaded range to what touches `week`. */
  cut: (range: Range, week: IsoDate[], zone: string) => Range
}

export function createRangeLoader<Range extends object, Listed>(
  source: RangeSource<Range, Listed>,
): RangeLoader<Range, Listed> {
  let state: RangeSnapshot<Range, Listed> = {
    painted: null,
    listed: null,
    loading: false,
    failure: null,
    epoch: 0,
  }
  // Loads can finish out of order; only the newest may show.
  let loads = 0
  /** Bumped by every invalidation and every preload: an answer from an
   * older one is discarded. */
  let preloadGeneration = 0
  let preloaded: PreloadedMonth<Range> | null = null
  const subscribers = createSubscribers<RangeSnapshot<Range, Listed>>()

  const change = (next: Partial<RangeSnapshot<Range, Listed>>) => {
    state = { ...state, ...next }
    subscribers.notify(state)
  }

  function invalidate() {
    preloaded = null
    preloadGeneration += 1
  }

  /** Reads a month into the cache. It only fills the cache, never the
   * shown week, and its failure stays silent. */
  async function preload(month: RangeLoad['month'], zone: string, listed: Listed) {
    const generation = ++preloadGeneration
    const epoch = state.epoch
    try {
      // The zone the answer is read in is kept with it: a zone change
      // while the read is in flight must not relabel old-zone data.
      const range = await source.read(month.from, month.to, zone, listed)
      if (generation !== preloadGeneration || epoch !== state.epoch) return
      preloaded = { ...month, zone, range }
    } catch {
      // An optimisation's failure stays silent: the week is unaffected.
    }
  }

  async function load({ week, zone, month, explicit = false }: RangeLoad) {
    if (explicit) invalidate()
    const current = ++loads
    const epoch = state.epoch
    const owns = () => current === loads && epoch === state.epoch
    const cached = preloaded
    if (cached && cached.zone === zone && cached.from <= week[0] && cached.to >= week[6]) {
      // The cached paint supersedes any read still in flight: it is newest,
      // so the indicator goes with it and never shows for this switch. Only
      // what touches the week is painted, so a cached month never widens
      // what can be selected or acted on.
      change({
        loading: false,
        failure: null,
        painted: { ...source.cut(cached.range, week, zone) },
      })
      // The paint needs no round trip, but the list may have changed since
      // the preload: read it behind the paint, without disturbing the week.
      try {
        const value = await source.list()
        if (owns()) change({ listed: { value, retire: true } })
      } catch {
        // The list shown stays until the next read.
      }
      return
    }
    change({ loading: true })
    let listed: { value: Listed } | null = null
    try {
      const value = await source.list()
      listed = { value }
      const range = await source.read(week[0], week[6], zone, value)
      if (!owns()) return
      // A copy: every paint is a new object, even for an answer the core
      // handed back before.
      change({
        listed: { value, retire: false },
        painted: { ...range },
        loading: false,
        failure: null,
      })
      void preload(month, zone, value)
    } catch (error) {
      // The list still lands when the range read fails: a Calendar
      // preference saved in Accounts must reach the next new Event, not
      // wait for a successful week query.
      const next: Partial<RangeSnapshot<Range, Listed>> = {}
      if (listed && owns()) next.listed = { ...listed, retire: true }
      // A failure from before a reset is not this source's to show.
      if (owns()) next.failure = { error }
      // Only the newest read owns the indicator: an overtaken answer must
      // not clear it. Neither may a read discarded by a reset: the
      // replacement read (started after it) owns it from then on.
      if (owns()) next.loading = false
      if (Object.keys(next).length) change(next)
    }
  }

  return {
    load,
    invalidate,
    reset() {
      invalidate()
      change({ epoch: state.epoch + 1 })
    },
    snapshot: () => state,
    onChange: subscribers.onChange,
  }
}
