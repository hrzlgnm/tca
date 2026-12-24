// Copyright 2026 hrzlgnm
// SPDX-License-Identifier: MIT

// The Reminder offsets the app offers and how they read, shared by the
// Event editor and the Accounts Calendar Reminder pickers.

/** Presets for a timed Event, in minutes before the start. */
export const TIMED_REMINDER_OFFSETS = [0, 5, 10, 15, 30, 60, 1440]

/** Presets for an All-day Event, relative to its midnight start: on the
 * day, 1 day before and 1 week before, each at 09:00. */
export const ALL_DAY_REMINDER_OFFSETS = [-540, 900, 9540]

/** `HH:MM` on the 24-hour clock, for minutes since midnight. */
const hhmm = (value: number) =>
  `${String(Math.floor(value / 60)).padStart(2, '0')}:${String(value % 60).padStart(2, '0')}`

/** The stored offset of an All-day Reminder: minutes before the Event's
 * midnight start, so negative is on the day at that clock time. */
export function allDayReminderMinutes(daysBefore: number, time: string): number {
  const [hours, minutes] = time.split(':').map(Number)
  return daysBefore * 1440 - (hours * 60 + minutes)
}

/** The days before and clock time a stored offset stands for, the inverse
 * of `allDayReminderMinutes`. Days are negative past the first day. */
export function allDayReminderParts(minutes: number): { daysBefore: number; time: string } {
  const daysBefore = Math.ceil(minutes / 1440) || 0
  return { daysBefore, time: hhmm(daysBefore * 1440 - minutes) }
}

/** What the custom All-day fields take, for a refusal to say. */
export const ALL_DAY_REMINDER_REFUSAL =
  'Enter a whole number of days before (0 or more) and a 24-hour time like 18:00'

/** The offset the custom All-day fields hold, or `null` unless they are a
 * whole number of days before, 0 or more, and a 24-hour `HH:MM` time. */
export function parseAllDayReminder(days: string, time: string): number | null {
  const daysBefore = days.trim() === '' ? NaN : Number(days)
  const at = time.trim()
  if (!Number.isInteger(daysBefore) || daysBefore < 0) return null
  if (!/^([01]\d|2[0-3]):[0-5]\d$/.test(at)) return null
  return allDayReminderMinutes(daysBefore, at)
}

/** What a Reminder `minutes` from the start reads as. An All-day Event
 * starts at midnight, so its offsets are offered by day and clock time. */
export function reminderOffsetLabel(minutes: number, allDay: boolean): string {
  if (allDay) {
    const { daysBefore: days, time: at } = allDayReminderParts(minutes)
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
