// Copyright 2026 hrzlgnm
// SPDX-License-Identifier: MIT

// Time tracking's range source: the cached Time entries, Absences and
// Nonbusiness days. A module of its own, plain TS, so the week view only wires it to commands.

import type {
  AbsenceView,
  NonbusinessDayView,
  TimeEntryView,
  TimeTrackingRangeQuery,
  TimeTrackingRangeView,
} from '../contract'
import { addDays, zonedInstant, type IsoDate } from '../shared/layout'
import type { RangeSource } from '../shared/range-load'

export const timeTrackingRange = (deps: {
  getTimeTrackingRange: (query: TimeTrackingRangeQuery) => Promise<TimeTrackingRangeView>
}): RangeSource<TimeTrackingRangeView, null> => ({
  // A login's entries need no list first: the core knows whose they are.
  list: async () => null,
  read: (fromDate, toDate, displayZone) =>
    deps.getTimeTrackingRange({ fromDate, toDate, displayZone }),
  cut: ({ timeEntries, absences, nonbusinessDays }, week, zone) => ({
    timeEntries: entriesInWeek(timeEntries, week, zone),
    absences: absencesInWeek(absences, week),
    nonbusinessDays: nonbusinessDaysInWeek(nonbusinessDays, week),
  }),
})

/** The Time entries overlapping a week, as a week range read returns them:
 * clipped to the week's window in the Display zone, and marked clipped when
 * either the month read or this week cut them. */
export function entriesInWeek(
  entries: TimeEntryView[],
  week: IsoDate[],
  zone: string,
): TimeEntryView[] {
  const from = Date.parse(zonedInstant(`${week[0]}T00:00`, zone))
  const to = Date.parse(zonedInstant(`${addDays(week[6], 1)}T00:00`, zone))
  const at = (ms: number) => new Date(ms).toISOString().replace(/\.000Z$/, 'Z')
  return entries.flatMap((entry) => {
    const start = Date.parse(entry.start)
    const end = Date.parse(entry.end)
    if (start >= to || end <= from) return []
    const keptStart = Math.max(start, from)
    const keptEnd = Math.min(end, to)
    if (keptStart === start && keptEnd === end) return [entry]
    return [{ ...entry, start: at(keptStart), end: at(keptEnd), clipped: true }]
  })
}

/** The Absences overlapping a week, as a week range read returns them. */
export function absencesInWeek(absences: AbsenceView[], week: IsoDate[]): AbsenceView[] {
  return absences.filter((absence) => absence.startDate <= week[6] && absence.endDate >= week[0])
}

/** The Nonbusiness days in a week, as a week range read returns them. */
export function nonbusinessDaysInWeek(
  days: NonbusinessDayView[],
  week: IsoDate[],
): NonbusinessDayView[] {
  return days.filter(({ date }) => date >= week[0] && date <= week[6])
}
