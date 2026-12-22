// Copyright 2026 hrzlgnm
// SPDX-License-Identifier: MIT

// Time tracking's range source: the cached Time entries and Absences. A
// module of its own, plain TS, so the week view only wires it to commands.

import type { TimeTrackingRangeQuery, TimeTrackingRangeView } from '../contract'
import { absencesInWeek, entriesInWeek } from './layout'
import type { RangeSource } from './range-load'

export const timeTrackingRange = (deps: {
  getTimeTrackingRange: (query: TimeTrackingRangeQuery) => Promise<TimeTrackingRangeView>
}): RangeSource<TimeTrackingRangeView, null> => ({
  // A login's entries need no list first: the core knows whose they are.
  list: async () => null,
  read: (fromDate, toDate, displayZone) =>
    deps.getTimeTrackingRange({ fromDate, toDate, displayZone }),
  cut: ({ timeEntries, absences }, week, zone) => ({
    timeEntries: entriesInWeek(timeEntries, week, zone),
    absences: absencesInWeek(absences, week),
  }),
})
