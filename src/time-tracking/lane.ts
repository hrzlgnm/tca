// Copyright 2026 hrzlgnm
// SPDX-License-Identifier: MIT

// The Time-entry lane (decision #16, variant L3): Time entries beside each
// day's Events, at their exact times, and the tracked totals of each day and
// of the week. Pure, so the view only draws.

import type { TargetHoursView, TimeEntryView } from '../contract'
import { addDays, wallClock, zonedInstant, type Column, type IsoDate } from '../shared/layout'

/** The lane's share of a day that has Time entries, on its right. */
export const LANE_SHARE = 0.36

/** Where a day's Events go when the lane takes its right side. */
export const squeezed = (column: Column, share = LANE_SHARE): Column => ({
  ...column,
  width: column.width * (1 - share),
})

/** The lane's place in a day, in percent of the grid: `LANE_SHARE` of it
 * beside the Events, or the whole column (a share of 1) in the Time
 * entries view (#134). */
export const laneBox = (column: Column, share = LANE_SHARE) => ({
  left: column.left + column.width * (1 - share),
  width: column.width * share,
})

/** Back-to-back Time entries of one customer, project, service and
 * billability on one day, drawn as one. `start` and `end` are where it is
 * drawn, in hours from that day's midnight, `endLabel` the wall clock at its
 * end; `from` and `to` its instants; `ms` its length. */
export interface LaneRun {
  day: number
  start: number
  end: number
  endLabel: number
  from: number
  to: number
  ms: number
  customer: string
  customerId: number | null
  colorCode: number | null
  project: string | null
  service: string
  billable: boolean
  texts: string[]
  ids: number[]
  /** Each constituent entry's drawn segment, so every entry in a run
   * is its own click and drag target (#126 review). */
  parts: {
    id: number
    /** The entry's booking text, its card's title; null when it has none. */
    text: string | null
    start: number
    end: number
    startLabel: number
    endLabel: number
    from: number
    to: number
  }[]
}

type Span = [number, number]

/** Each day's instants, from its midnight to the next, in `zone`. */
function bounds(days: IsoDate[], zone: string): Span[] {
  const midnight = (day: IsoDate) => Date.parse(zonedInstant(`${day}T00:00`, zone))
  return days.map((day) => [midnight(day), midnight(addDays(day, 1))])
}

/** An instant's hours from its day's midnight, 24 at the day's end. */
const hoursIn = (at: number, [, dayEnd]: Span, zone: string) =>
  at >= dayEnd ? 24 : wallClock(at, zone).hours

/** Where a span of its day, drawn from `start` hours, ends on the grid.
 * Across the hour a fall-back repeats, the wall clock shows less time than
 * passes (or runs back): draw the real length, as `placeTimed` does. A
 * spring-forward's skipped hour is never drawn, so the wall wins there. */
const drawnEnd = (start: number, from: number, to: number, dayBounds: Span, zone: string) =>
  Math.min(24, Math.max(hoursIn(to, dayBounds, zone), start + (to - from) / 3_600_000))

/** Overlapping spans joined, in order. */
function union(spans: Span[]): Span[] {
  const joined: Span[] = []
  for (const [start, end] of [...spans].sort((a, b) => a[0] - b[0])) {
    const last = joined.at(-1)
    if (last && start <= last[1]) last[1] = Math.max(last[1], end)
    else joined.push([start, end])
  }
  return joined
}

const clip = ([start, end]: Span, [dayStart, dayEnd]: Span): Span | null => {
  const from = Math.max(start, dayStart)
  const to = Math.min(end, dayEnd)
  return from < to ? [from, to] : null
}

const length = (spans: Span[]) => spans.reduce((sum, [start, end]) => sum + end - start, 0)

const entrySpan = (entry: TimeEntryView): Span => [Date.parse(entry.start), Date.parse(entry.end)]

/** The lane's runs: each entry cut at midnight, back-to-back pieces of
 * one kind on one day merged. */
export function placeRuns(entries: TimeEntryView[], days: IsoDate[], zone: string): LaneRun[] {
  const sorted = [...entries].sort((a, b) => Date.parse(a.start) - Date.parse(b.start))
  const runs: LaneRun[] = []
  bounds(days, zone).forEach((dayBounds, day) => {
    let last: LaneRun | undefined
    for (const entry of sorted) {
      const piece = clip(entrySpan(entry), dayBounds)
      if (!piece) continue
      const [from, to] = piece
      const sameCustomer =
        last &&
        (last.customerId === (entry.customerId ?? null)
          ? last.customerId !== null || last.customer === entry.customer
          : false)
      const same =
        last &&
        last.to === from &&
        sameCustomer &&
        last.colorCode === (entry.colorCode ?? null) &&
        last.project === (entry.project ?? null) &&
        last.service === entry.service &&
        last.billable === entry.billable
      if (last && same) {
        last.to = to
        last.end = drawnEnd(last.start, last.from, to, dayBounds, zone)
        last.endLabel = hoursIn(to, dayBounds, zone)
        last.ms += to - from
        last.ids.push(entry.id)
        if (entry.text) last.texts.push(entry.text)
        // Adjacent parts continue the run's drawn coordinates: across
        // a DST fold the next entry's wall hour can go backwards, its
        // segment still starts where the previous one ended (#126 review).
        const partStart = last.parts[last.parts.length - 1].end
        last.parts.push({
          id: entry.id,
          text: entry.text ?? null,
          start: partStart,
          end: drawnEnd(partStart, from, to, dayBounds, zone),
          startLabel: wallClock(from, zone).hours,
          endLabel: wallClock(to, zone).hours,
          from,
          to,
        })
        continue
      }
      const start = wallClock(from, zone).hours
      last = {
        day,
        start,
        end: drawnEnd(start, from, to, dayBounds, zone),
        endLabel: hoursIn(to, dayBounds, zone),
        from,
        to,
        ms: to - from,
        customer: entry.customer,
        customerId: entry.customerId ?? null,
        colorCode: entry.colorCode ?? null,
        project: entry.project ?? null,
        service: entry.service,
        billable: entry.billable,
        texts: entry.text ? [entry.text] : [],
        ids: [entry.id],
        parts: [
          {
            id: entry.id,
            text: entry.text ?? null,
            start,
            end: drawnEnd(start, from, to, dayBounds, zone),
            startLabel: wallClock(from, zone).hours,
            endLabel: wallClock(to, zone).hours,
            from,
            to,
          },
        ],
      }
      runs.push(last)
    }
  })
  return runs
}

/** Each day's tracked milliseconds, overlaps counted once. */
export const dayTotals = (entries: TimeEntryView[], days: IsoDate[], zone: string): number[] =>
  bounds(days, zone).map((dayBounds) =>
    length(
      union(
        entries
          .map((entry) => clip(entrySpan(entry), dayBounds))
          .filter((span): span is Span => span !== null),
      ),
    ),
  )

/** A length of time as `2h 30m`, `45m` or `3h`. */
export function duration(ms: number): string {
  const minutes = Math.round(ms / 60_000)
  const hours = Math.floor(minutes / 60)
  const rest = minutes % 60
  if (!hours) return `${rest}m`
  return rest ? `${hours}h ${rest}m` : `${hours}h`
}

/** What `week` has booked, of its Target hours when any of its dates has
 * some (#601): `text` to show and `label` to say. The booked side is the
 * day totals' sum, so it never disagrees with what the lane draws. */
export function weekSummary(
  entries: TimeEntryView[],
  targets: TargetHoursView[],
  week: IsoDate[],
  zone: string,
): { text: string; label: string } {
  const sum = (lengths: number[]) => lengths.reduce((total, ms) => total + ms, 0)
  const booked = duration(sum(dayTotals(entries, week, zone)))
  if (!targets.length) return { text: booked, label: `Tracked this week: ${booked}` }
  const text = `${booked} of ${duration(sum(targets.map(({ ms }) => ms)))}`
  return { text, label: `Tracked this week: ${text} target` }
}

/** `ms` as the ISO instant the lane and Clockodo use. */
const instant = (ms: number) => new Date(ms).toISOString().replace(/\.000Z$/, 'Z')

/** The shortest a Time entry can be resized to, in minutes: one snap step. */
export const MIN_ENTRY_MINUTES = 15

/** The bottom strip of a drawn entry that resizes it, in pixels: the same
 * strip an Event card uses (#508). */
export const RESIZE_STRIP = 6

/** An end of a drawn box: the one a resize grabs (#550). */
export type ResizeEdge = 'start' | 'end'

/** Which end of a drawn box a press at `y` grabs, if any (#508, #550).
 * Both ends have a strip; when the box is too short for two, the nearer
 * edge wins and an exact tie stays the end, as the bottom-only strip did.
 * Outside the box is no part of it. */
export const resizeEdge = (box: { top: number; bottom: number }, y: number): ResizeEdge | null => {
  if (y < box.top || y > box.bottom) return null
  const fromTop = y - box.top
  const fromBottom = box.bottom - y
  const nearStart = fromTop < RESIZE_STRIP
  const nearEnd = fromBottom < RESIZE_STRIP
  if (nearStart && nearEnd) return fromTop < fromBottom ? 'start' : 'end'
  if (nearStart) return 'start'
  if (nearEnd) return 'end'
  return null
}

/** A Time entry moved by `minutes`, keeping its elapsed length. Null when
 * the move would cross midnight: tca treats a multi-day entry as read-only,
 * so a move never creates one (#508). */
export function moveEntry(
  entry: TimeEntryView,
  minutes: number,
  zone: string,
): { start: string; end: string } | null {
  const start = Date.parse(entry.start) + minutes * 60_000
  const end = Date.parse(entry.end) + minutes * 60_000
  // The day's closing midnight is an allowed end, as it is when resizing.
  const day = wallClock(start, zone).day
  if (end > Date.parse(zonedInstant(`${addDays(day, 1)}T00:00`, zone))) return null
  return { start: instant(start), end: instant(end) }
}

/** A Time entry resized at one end by `minutes`, the other fixed: the end
 * by default (#508), or the start (#550). An end stops at the day's closing
 * midnight, which is allowed; a start stops at its day's opening midnight.
 * Either way the entry keeps at least `minimum` minutes; null when nothing
 * changes. */
export function resizeEntry(
  entry: TimeEntryView,
  minutes: number,
  zone: string,
  edge: ResizeEdge = 'end',
  minimum = MIN_ENTRY_MINUTES,
): { start: string; end: string } | null {
  const start = Date.parse(entry.start)
  const was = Date.parse(entry.end)
  const day = wallClock(start, zone).day
  if (edge === 'start') {
    const dayStart = Date.parse(zonedInstant(`${day}T00:00`, zone))
    // The ceiling is never below the current start: a shrink of an entry
    // already shorter than the minimum must not lengthen it.
    const ceiling = Math.max(start, was - minimum * 60_000)
    const moved = Math.min(ceiling, Math.max(dayStart, start + minutes * 60_000))
    if (moved === start) return null
    return { start: instant(moved), end: entry.end }
  }
  const dayEnd = Date.parse(zonedInstant(`${addDays(day, 1)}T00:00`, zone))
  // The floor is never above the current end: a shrink of an entry already
  // shorter than the minimum must not lengthen it.
  const floor = Math.min(was, start + minimum * 60_000)
  const end = Math.min(dayEnd, Math.max(floor, was + minutes * 60_000))
  if (end === was) return null
  return { start: entry.start, end: instant(end) }
}
