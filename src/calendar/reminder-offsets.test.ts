// Copyright 2026 hrzlgnm
// SPDX-License-Identifier: MIT

import { expect, test } from 'vitest'
import { allDayReminderMinutes, allDayReminderParts, parseAllDayReminder } from './reminder-offsets'

test.each([
  [0, '09:00', -540],
  [1, '09:00', 900],
  [7, '09:00', 9540],
  [0, '12:00', -720],
  [0, '00:00', 0],
  [0, '23:59', -1439],
  [1, '18:00', 360],
  [1, '12:00', 720],
  [1, '00:00', 1440],
  [2, '18:00', 1800],
  [3, '09:05', 3775],
  // Past the day itself: the old raw-minutes field allowed it.
  [-1, '01:00', -1500],
])('%i days before at %s is %i minutes from midnight, and back', (daysBefore, time, minutes) => {
  expect(allDayReminderMinutes(daysBefore, time)).toBe(minutes)
  expect(allDayReminderParts(minutes)).toEqual({ daysBefore, time })
})

test('typed fields become an offset', () => {
  expect(parseAllDayReminder('0', '12:00')).toBe(-720)
  expect(parseAllDayReminder(' 1 ', ' 18:00 ')).toBe(360)
  expect(parseAllDayReminder('0', '00:00')).toBe(0)
})

test.each([
  ['', '09:00'],
  [' ', '09:00'],
  ['-1', '09:00'],
  ['1.5', '09:00'],
  ['x', '09:00'],
  ['1', ''],
  ['1', '24:00'],
  ['1', '12:60'],
  ['1', '9:00'],
  ['1', '6:00 PM'],
  ['1', '06:00 PM'],
])('days "%s" at "%s" is no Reminder', (days, time) => {
  expect(parseAllDayReminder(days, time)).toBeNull()
})
