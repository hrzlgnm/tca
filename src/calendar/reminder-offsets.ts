// Copyright 2026 hrzlgnm
// SPDX-License-Identifier: MIT

// The Reminder offsets the app offers and how they read, shared by the
// Event editor and the Accounts Calendar Reminder pickers.

/** Presets for a timed Event, in minutes before the start. */
export const TIMED_REMINDER_OFFSETS = [0, 5, 10, 15, 30, 60, 1440]

/** Presets for an All-day Event, relative to its midnight start: on the
 * day, 1 day before and 1 week before, each at 09:00. */
export const ALL_DAY_REMINDER_OFFSETS = [-540, 900, 9540]

/** What a Reminder `minutes` from the start reads as. An All-day Event
 * starts at midnight, so its offsets are offered by day and clock time. */
export function reminderOffsetLabel(minutes: number, allDay: boolean): string {
  const hhmm = (value: number) =>
    `${String(Math.floor(value / 60)).padStart(2, '0')}:${String(value % 60).padStart(2, '0')}`
  if (allDay) {
    const days = Math.ceil(minutes / 1440) || 0
    const at = hhmm(days * 1440 - minutes)
    if (days === 0) return `On the day, ${at}`
    if (days === 7) return `1 week before, ${at}`
    if (days > 0) return `${days} ${days === 1 ? 'day' : 'days'} before, ${at}`
    return `${-days} ${days === -1 ? 'day' : 'days'} after start, ${at}`
  }
  if (minutes === 0) return 'At start'
  if (minutes < 0) return `${-minutes} min after start`
  if (minutes === 60) return '1 h'
  if (minutes === 1440) return '1 day'
  return `${minutes} min`
}
