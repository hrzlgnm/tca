// Copyright 2026 hrzlgnm
// SPDX-License-Identifier: MIT

import { dePlural, enPlural } from '../grammar'

/** Reminder offsets in words, for Events and Calendars alike. */
export const en = {
  atStart: 'At start',
  onTheDay: (at: string) => `On the day, ${at}`,
  weekBefore: (at: string) => `1 week before, ${at}`,
  daysBefore: (days: number, at: string) =>
    `${days} ${enPlural(days, 'day', 'days')} before, ${at}`,
  daysAfter: (days: number, at: string) =>
    `${days} ${enPlural(days, 'day', 'days')} after start, ${at}`,
  minutesAfter: (minutes: number) => `${minutes} min after start`,
  minutes: (minutes: number) => `${minutes} min`,
  hours: (hours: number) => `${hours} h`,
  days: (days: number) => `${days} ${enPlural(days, 'day', 'days')}`,
  beforeStart: (duration: string) => `${duration} before start`,
  afterStart: (duration: string) => `${duration} after start`,
  /** Between the fields for days and time: “2 | days before, at | 09:00”. */
  daysBeforeAt: (days: number) => `${enPlural(days, 'day', 'days')} before, at`,
  clockFormat: 'HH:MM',
  clockHint: '24-hour time, HH:MM',
  allDayRefused: 'Enter a whole number of days before (0 or more) and a 24-hour time like 18:00',
}

// typos: German from here
export const de: typeof en = {
  atStart: 'Zu Beginn',
  onTheDay: (at) => `Am selben Tag, ${at}`,
  weekBefore: (at) => `1 Woche vorher, ${at}`,
  daysBefore: (days, at) => `${days} ${dePlural(days, 'Tag', 'Tage')} vorher, ${at}`,
  daysAfter: (days, at) => `${days} ${dePlural(days, 'Tag', 'Tage')} nach Beginn, ${at}`,
  minutesAfter: (minutes) => `${minutes} Min. nach Beginn`,
  minutes: (minutes) => `${minutes} Min.`,
  hours: (hours) => `${hours} Std.`,
  days: (days) => `${days} ${dePlural(days, 'Tag', 'Tage')}`,
  beforeStart: (duration) => `${duration} vor Beginn`,
  afterStart: (duration) => `${duration} nach Beginn`,
  daysBeforeAt: (days) => `${dePlural(days, 'Tag', 'Tage')} vorher, um`,
  clockFormat: 'HH:MM',
  clockHint: '24-Stunden-Zeit, HH:MM',
  allDayRefused:
    'Gib eine ganze Zahl von Tagen vorher (0 oder mehr) und eine 24-Stunden-Zeit wie 18:00 ein',
}
