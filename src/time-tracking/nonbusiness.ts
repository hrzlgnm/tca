// Copyright 2026 hrzlgnm
// SPDX-License-Identifier: MIT

// Nonbusiness days in the day lane (#600): informational only, so nothing
// here ever refuses a booking.

import type { NonbusinessDayView } from '../contract'
import type { IsoDate } from '../shared/layout'

/** One shown day's mark. `day` is its column. */
export interface NonbusinessMark {
  day: number
  /** Every Nonbusiness day's name on that date, joined. */
  name: string
  /** All of them are half days: Clockodo doesn't say which half is off. */
  halfDay: boolean
}

/** One mark for each shown day that has Nonbusiness days. */
export const nonbusinessMarks = (
  nonbusinessDays: NonbusinessDayView[],
  days: IsoDate[],
): NonbusinessMark[] =>
  days.flatMap((date, day) => {
    const onDate = nonbusinessDays.filter((one) => one.date === date)
    if (!onDate.length) return []
    return [
      {
        day,
        name: onDate.map((one) => one.name).join(' · '),
        halfDay: onDate.every((one) => one.halfDay),
      },
    ]
  })
