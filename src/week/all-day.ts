// Copyright 2026 hrzlgnm
// SPDX-License-Identifier: MIT

// The All-day strip, which draws both domains' bars in shared rows: the week
// view's own composition (ADR 0024).

import type { AbsenceView, OccurrenceView } from '../contract'
import { addDays, packRows, weekSpan, type IsoDate, type StripSpan } from '../shared/layout'

/** An All-day Occurrence's bar. */
export interface AllDayBar extends StripSpan {
  occurrence: OccurrenceView
}

/** An Absence's bar: an Absence covers calendar dates, so it lives in the
 * All-day strip beside All-day Events, never in the timed lane (#128). */
export interface AbsenceBar extends StripSpan {
  absence: AbsenceView
}

/** The All-day strip's bars, clipped to the week, each on the first row
 * free across its days. All-day Occurrences and Absences share the rows;
 * Occurrence ends are exclusive, as the core sends them, while an
 * Absence's end date is its last day, inclusive. */
export function placeAllDay(
  occurrences: OccurrenceView[],
  absences: AbsenceView[],
  days: IsoDate[],
): { events: AllDayBar[]; absences: AbsenceBar[] } {
  const events: AllDayBar[] = []
  for (const occurrence of occurrences) {
    const { start } = occurrence
    if (typeof start !== 'string' || typeof occurrence.end !== 'string') continue
    // A one-day Occurrence may come with its end equal to its start.
    const end = occurrence.end > start ? occurrence.end : addDays(start, 1)
    const span = weekSpan(start, end, days)
    if (span) events.push({ occurrence, row: 0, ...span })
  }
  const absenceBars: AbsenceBar[] = []
  for (const absence of absences) {
    const span = weekSpan(absence.startDate, addDays(absence.endDate, 1), days)
    if (span) absenceBars.push({ absence, row: 0, ...span })
  }
  const strip: (AllDayBar | AbsenceBar)[] = [...events, ...absenceBars]
  packRows(strip)
  return {
    events: strip.filter((bar): bar is AllDayBar => 'occurrence' in bar),
    absences: strip.filter((bar): bar is AbsenceBar => 'absence' in bar),
  }
}
