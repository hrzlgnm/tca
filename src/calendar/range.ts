// Copyright 2026 hrzlgnm
// SPDX-License-Identifier: MIT

// Calendar's range source: the Occurrences of every listed Calendar. A
// module of its own, plain TS, so the week view only wires it to commands.

import type { CalendarRangeQuery, CalendarRangeView, CalendarView } from '../contract'
import { touchesDays } from './placement'
import type { RangeSource } from '../shared/range-load'

export const calendarRange = (deps: {
  listCalendars: () => Promise<CalendarView[]>
  getCalendarRange: (query: CalendarRangeQuery) => Promise<CalendarRangeView>
}): RangeSource<CalendarRangeView, CalendarView[]> => ({
  list: deps.listCalendars,
  read: (fromDate, toDate, displayZone, calendars) =>
    deps.getCalendarRange({
      fromDate,
      toDate,
      calendarIds: calendars.map((calendar) => calendar.id),
      displayZone,
    }),
  cut: ({ occurrences }, week, zone) => ({
    occurrences: occurrences.filter((occurrence) => touchesDays(occurrence, week, zone).length > 0),
  }),
})
