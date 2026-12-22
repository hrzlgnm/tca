// Copyright 2026 hrzlgnm
// SPDX-License-Identifier: MIT

import { expect, test } from 'vitest'
import type { CalendarView } from '../contract'
import { startingReminders } from './default-reminder'

const calendar = (id: number, defaultReminder: number | null): CalendarView => ({
  id,
  accountId: 1,
  name: `Calendar ${id}`,
  serverName: `Calendar ${id}`,
  displayNameOverride: null,
  defaultReminder,
  calendarReminderTimed: null,
  calendarReminderAllDay: null,
  sourceRemindersSilenced: false,
  gone: false,
  disabled: false,
  readOnly: false,
  schedules: true,
  color: '#6e56cf',
  hidden: false,
  isDefault: false,
})

test('a Calendar seeds its one Default Reminder, or none', () => {
  const calendars = [calendar(1, 15), calendar(2, null), calendar(3, -30)]
  expect(startingReminders(calendars, 1)).toEqual([15])
  expect(startingReminders(calendars, 2)).toEqual([])
  expect(startingReminders(calendars, 3)).toEqual([-30])
  // A Calendar that is not loaded (or no choice at all) seeds nothing.
  expect(startingReminders(calendars, 9)).toEqual([])
  expect(startingReminders(calendars, undefined)).toEqual([])
})
