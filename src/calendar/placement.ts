// Copyright 2026 hrzlgnm
// SPDX-License-Identifier: MIT

// Where Occurrences sit in the drawn week.

import type { OccurrenceView } from '../contract'
import {
  MIN_CARD_HOURS,
  addDays,
  wallClock,
  zonedInstant,
  type Column,
  type IsoDate,
} from '../shared/layout'

/** One day's piece of a timed Occurrence. `start` and `end` are hours
 * from that day's midnight, as drawn; `endLabel` is the wall-clock end to
 * show, which differs from `end` only across a fall-back's repeated hour.
 * `lane` and `lanes` place it among the Occurrences it overlaps. */
export interface TimedCard {
  occurrence: OccurrenceView
  day: number
  start: number
  end: number
  endLabel: number
  lane: number
  lanes: number
}

/** The timed Occurrences' pieces on the week's days, on the Display
 * zone's clock: one piece per day an Occurrence touches. */
export function placeTimed(
  occurrences: OccurrenceView[],
  days: IsoDate[],
  zone: string,
): TimedCard[] {
  const cards: TimedCard[] = []
  for (const occurrence of occurrences) {
    if (typeof occurrence.start === 'string' || typeof occurrence.end === 'string') continue
    const from = wallClock(occurrence.start.instantUtc, zone)
    const to = wallClock(occurrence.end.instantUtc, zone)
    // Across the hour a fall-back repeats, the wall clock shows less time
    // than passes (or runs back): draw the real length, label the real end.
    // A spring-forward's skipped hour is never drawn, so the wall wins there.
    const endLabel = to.hours
    if (to.day === from.day) {
      const hours =
        (Date.parse(occurrence.end.instantUtc) - Date.parse(occurrence.start.instantUtc)) /
        3_600_000
      to.hours = Math.min(24, Math.max(to.hours, from.hours + hours))
    }
    days.forEach((day, index) => {
      if (day < from.day || day > to.day) return
      const start = day === from.day ? from.hours : 0
      const end = day === to.day ? to.hours : 24
      // An Occurrence ending at midnight has no piece on the next day; a
      // zero-length one keeps its single point.
      if (end > start || (from.day === to.day && end === start)) {
        const label = day === to.day ? endLabel : end
        cards.push({ occurrence, day: index, start, end, endLabel: label, lane: 0, lanes: 1 })
      }
    })
  }
  cards.sort((a, b) => a.day - b.day || a.start - b.start || b.end - a.end)
  assignLanes(cards)
  return cards
}

/** The given week's days an Occurrence touches, timed by wall time in
 * the Display zone and All-day by its own dates (end exclusive, with an
 * end no later than the start meaning the one day). */
export function touchesDays(occurrence: OccurrenceView, days: IsoDate[], zone: string): IsoDate[] {
  return days.filter((day) => {
    if (typeof occurrence.start === 'string' || typeof occurrence.end === 'string') {
      if (typeof occurrence.start !== 'string' || typeof occurrence.end !== 'string') return false
      const end = occurrence.end > occurrence.start ? occurrence.end : addDays(occurrence.start, 1)
      return occurrence.start < addDays(day, 1) && end > day
    }
    // Seconds count: compare instants with the day's own bounds in the
    // zone, so a seconds-long Occurrence inside the day still touches
    // it — and a single point touches the day it falls in, as drawn.
    const from = Date.parse(occurrence.start.instantUtc)
    const to = Date.parse(occurrence.end.instantUtc)
    const dayStart = Date.parse(zonedInstant(`${day}T00:00`, zone))
    const dayEnd = Date.parse(zonedInstant(`${addDays(day, 1)}T00:00`, zone))
    return to > from ? from < dayEnd && to > dayStart : from >= dayStart && from < dayEnd
  })
}

/** Gives each card the first lane free when it starts, within its day's
 * cluster of transitively overlapping cards; every card of a cluster
 * learns how many lanes the cluster needed. `cards` is sorted by day,
 * then start. A card counts as long as it is drawn. */
function assignLanes(cards: TimedCard[]) {
  let cluster: TimedCard[] = []
  let laneEnds: number[] = []
  let clusterEnd = -1
  let clusterDay = -1
  const flush = () => {
    for (const card of cluster) card.lanes = laneEnds.length
    cluster = []
    laneEnds = []
  }
  for (const card of cards) {
    if (card.day !== clusterDay || card.start >= clusterEnd) {
      flush()
      clusterDay = card.day
      clusterEnd = -1
    }
    const drawnEnd = Math.max(card.end, card.start + MIN_CARD_HOURS)
    let lane = laneEnds.findIndex((end) => end <= card.start)
    if (lane === -1) lane = laneEnds.push(drawnEnd) - 1
    else laneEnds[lane] = drawnEnd
    card.lane = lane
    cluster.push(card)
    clusterEnd = Math.max(clusterEnd, drawnEnd)
  }
  flush()
}

/** Each stacked card starts this fraction of the day width further right. */
const CASCADE = 0.38

/** A card's horizontal place in percent of the grid: full width alone,
 * stacked as a cascade in a pair (ADR 0008), side by side from three on. */
export function cardBox(card: TimedCard, column: Column): { left: number; width: number } {
  if (card.lanes >= 3) {
    const width = column.width / card.lanes
    return { left: column.left + card.lane * width, width }
  }
  const shift = column.width * CASCADE * card.lane
  return { left: column.left + shift, width: column.width - shift }
}
