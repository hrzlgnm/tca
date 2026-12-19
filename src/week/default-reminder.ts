// Copyright 2026 hrzlgnm
// SPDX-License-Identifier: MIT

import type { CalendarView } from '../api'

/** The Reminder offsets a new Event in `calendarId` starts with: the
 * Calendar's one Default Reminder, if it has one. Shared by the popover
 * and quick create so both seed the same Event from the same Calendar. */
export function startingReminders(
  calendars: CalendarView[],
  calendarId: number | null | undefined,
): number[] {
  const offset = calendars.find((calendar) => calendar.id === calendarId)?.defaultReminder
  return offset == null ? [] : [offset]
}
