// Copyright 2026 hrzlgnm
// SPDX-License-Identifier: MIT

// The week view's geometry (ADR 0008, variant C): which days a week
// holds, how wide each column is, and where each Occurrence lands. Pure,
// so it is tested without a DOM. Days are plain ISO dates (`YYYY-MM-DD`)
// in the Display zone; date arithmetic runs on UTC midnights, so no
// daylight-saving shift can move a day.

/** An ISO date, `YYYY-MM-DD`. */
export type IsoDate = string

const DAY_MS = 86_400_000

const utc = (day: IsoDate) => Date.parse(`${day}T00:00:00Z`)
const iso = (ms: number): IsoDate => new Date(ms).toISOString().slice(0, 10)

export const addDays = (day: IsoDate, days: number): IsoDate => iso(utc(day) + days * DAY_MS)

/** 0 for Monday through 6 for Sunday. */
export const weekday = (day: IsoDate) => (new Date(utc(day)).getUTCDay() + 6) % 7

/**
 * How a week is laid out, in ISO day numbers (1 = Monday … 7 = Sunday):
 * which day opens it and which days make its weekend. The weekend always
 * comes from the locale; only the first day can be overridden.
 */
export interface WeekRule {
  firstDay: number
  weekend: number[]
}

/** Monday first, Saturday–Sunday weekend: the rule when no locale data answers. */
export const FALLBACK_WEEK_RULE: WeekRule = { firstDay: 1, weekend: [6, 7] }

/** The seven days of the week holding `day`, opening on the rule’s first day. */
export function weekDays(day: IsoDate, rule: WeekRule = FALLBACK_WEEK_RULE): IsoDate[] {
  const back = (weekday(day) - (rule.firstDay - 1) + 7) % 7
  const first = addDays(day, -back)
  return Array.from({ length: 7 }, (_, i) => addDays(first, i))
}

/** The Thursday inside a shown week; every seven days hold exactly one. */
export function thursdayInWeek(days: IsoDate[]): IsoDate {
  return days.find((day) => weekday(day) === 3) ?? days[3]
}

/** What week data a locale may answer with, by accessor, in either spelling:
 * ECMA-402 weekday names (`'sun'`) or ISO numbers (`7`). */
export interface WeekInfoSource {
  getWeekInfo?: () => { firstDay?: unknown; weekend?: unknown } | undefined
  weekInfo?: { firstDay?: unknown; weekend?: unknown } | undefined
}

const WEEKDAY_NUMBERS: Record<string, number> = {
  mon: 1,
  tue: 2,
  wed: 3,
  thu: 4,
  fri: 5,
  sat: 6,
  sun: 7,
}

const dayNumber = (value: unknown): number | null => {
  if (typeof value === 'number')
    return Number.isInteger(value) && value >= 1 && value <= 7 ? value : null
  if (typeof value === 'string') return WEEKDAY_NUMBERS[value.toLowerCase().slice(0, 3)] ?? null
  return null
}

/** The week rule a locale source reports. Each part falls back on its own
 * when the source cannot read it: no accessor at all, a throw, or a
 * missing or unreadable field. */
export function weekRuleOf(source: WeekInfoSource | null | undefined): WeekRule {
  try {
    const info = source?.getWeekInfo?.() ?? source?.weekInfo
    const firstDay = info ? dayNumber(info.firstDay) : null
    const weekend = Array.isArray(info?.weekend)
      ? info.weekend.map(dayNumber).filter((day): day is number => day !== null)
      : []
    return {
      firstDay: firstDay ?? FALLBACK_WEEK_RULE.firstDay,
      weekend: weekend.length > 0 ? weekend : FALLBACK_WEEK_RULE.weekend,
    }
  } catch {
    // No usable locale week data: the fallback.
    return FALLBACK_WEEK_RULE
  }
}

/** The active locale’s week rule (region included).
 * WebKitGTK may expose only the older `weekInfo` accessor; both are tried. */
export function localeWeekRule(): WeekRule {
  try {
    return weekRuleOf(new Intl.Locale(locale()) as unknown as WeekInfoSource)
  } catch {
    return FALLBACK_WEEK_RULE
  }
}

/** The week-start choices the palette offers; `auto` follows the locale. */
export type WeekStartChoice = 'auto' | 'monday' | 'sunday' | 'saturday'

const WEEK_START_DAYS: Partial<Record<WeekStartChoice, number>> = {
  monday: 1,
  saturday: 6,
  sunday: 7,
}

/** A stored week-start value, or `auto` for anything unrecognized.
 * Own properties only: `in` would also accept inherited names such as
 * `"constructor"`, which are not choices. */
export function weekStartChoice(stored: string | null): WeekStartChoice {
  return stored !== null && Object.hasOwn(WEEK_START_DAYS, stored)
    ? (stored as WeekStartChoice)
    : 'auto'
}

/** The locale rule with the chosen first day put in its place, if any. */
export function resolveWeekRule(localeRule: WeekRule, choice: WeekStartChoice): WeekRule {
  const firstDay = WEEK_START_DAYS[choice]
  return firstDay === undefined ? localeRule : { firstDay, weekend: localeRule.weekend }
}

import type { WallTime } from '../contract'
import { locale } from '../i18n/i18n.svelte'
export type { WallTime }

/** The wall time `minutes` after `day`'s midnight; past 24 hours it runs
 * into the following days. */
export function wallTime(day: IsoDate, minutes: number): WallTime {
  const whole = Math.round(minutes)
  const days = Math.floor(whole / 1440)
  const rest = whole - days * 1440
  const pad = (n: number) => String(n).padStart(2, '0')
  return `${addDays(day, days)}T${pad(Math.floor(rest / 60))}:${pad(rest % 60)}`
}

/** A wall time's day and its minutes since that day's midnight. */
export function splitWall(wall: WallTime): { day: IsoDate; minutes: number } {
  return { day: wall.slice(0, 10), minutes: +wall.slice(11, 13) * 60 + +wall.slice(14, 16) }
}

/** Minutes from `from` to `to` on the wall clock, days included. */
export const wallMinutes = (from: WallTime, to: WallTime) =>
  (Date.parse(`${to}:00Z`) - Date.parse(`${from}:00Z`)) / 60_000

/** Whole days from `from` to `to` on the wall calendar; 0 when either
 * is not a day (#207). */
export function dayShift(from: string, to: string): number {
  const day = /^\d{4}-\d{2}-\d{2}$/
  if (!day.test(from) || !day.test(to)) return 0
  return (Date.parse(`${to}T00:00:00Z`) - Date.parse(`${from}T00:00:00Z`)) / 86_400_000
}

/** The first quarter-hour strictly after a clock time, wrapping past
 * midnight (#207). */
export function quarterHourAfter(clock: string): string {
  const at = Number(clock.slice(0, 2)) * 60 + Number(clock.slice(3, 5))
  return wallTime('2000-01-01', (Math.floor(at / 15) + 1) * 15).slice(11, 16)
}

/** Whether a time input's `HH:MM` value sits on the quarter-hour grid (#207). */
export function onQuarterHour(value: string): boolean {
  if (value === '') return false
  return (Number(value.slice(0, 2)) * 3600 + Number(value.slice(3, 5)) * 60) % 900 === 0
}

/** Whether a time input may be committed: a value kept from `seeded` is
 * carried as it is, a changed one must sit on the quarter-hour grid. */
export const keptOrOnQuarterHour = (value: string, seeded: string) =>
  value === seeded || onQuarterHour(value)

/** `wall` moved by `minutes`, on the wall clock. */
export function shiftWall(wall: WallTime, minutes: number): WallTime {
  const { day, minutes: at } = splitWall(wall)
  return wallTime(day, at + minutes)
}

/** A column's place across the grid, in percent of its width. */
export interface Column {
  day: IsoDate
  left: number
  width: number
}

const TODAY_WEIGHT = 1.5
const WEEKEND_WEIGHT = 0.72

/** Whether `day` is one of the rule's weekend days. */
export const isWeekendDay = (rule: WeekRule, day: IsoDate) =>
  rule.weekend.includes(weekday(day) + 1)

/** Each day's column: today 1.5× wide, the rule's weekend days 0.72×. */
export function columns(
  days: IsoDate[],
  today: IsoDate,
  rule: WeekRule = FALLBACK_WEEK_RULE,
): Column[] {
  const weights = days.map((day) =>
    day === today ? TODAY_WEIGHT : isWeekendDay(rule, day) ? WEEKEND_WEIGHT : 1,
  )
  const total = weights.reduce((sum, weight) => sum + weight, 0)
  let left = 0
  return days.map((day, i) => {
    const width = (weights[i] / total) * 100
    const column = { day, left, width }
    left += width
    return column
  })
}

/** Where an instant falls on a zone's wall clock: its day, and the hours
 * since that day's midnight. */
export interface WallClock {
  day: IsoDate
  hours: number
}

const clocks = new Map<string, Intl.DateTimeFormat>()

export function wallClock(instant: string | number | Date, zone: string): WallClock {
  let format = clocks.get(zone)
  if (!format) {
    format = new Intl.DateTimeFormat('en-CA', {
      timeZone: zone,
      year: 'numeric',
      month: '2-digit',
      day: '2-digit',
      hour: '2-digit',
      minute: '2-digit',
      second: '2-digit',
      hourCycle: 'h23',
    })
    clocks.set(zone, format)
  }
  const parts: Record<string, string> = {}
  for (const part of format.formatToParts(new Date(instant))) parts[part.type] = part.value
  return {
    day: `${parts.year}-${parts.month}-${parts.day}`,
    hours: +parts.hour + +parts.minute / 60 + +parts.second / 3600,
  }
}

/** Where an instant falls on a zone's wall clock, to the minute. */
export function wallAt(instant: string | number, zone: string): WallTime {
  const { day, hours } = wallClock(instant, zone)
  return wallTime(day, Math.floor(hours * 60 + 1e-6))
}

/** Whether `wall` exists in `zone`: a spring-forward gap skips an hour. */
export function wallExists(wall: WallTime, zone: string): boolean {
  return zonedInstants(wall, zone).some((instant) => wallAt(Date.parse(instant), zone) === wall)
}

/** The instant (RFC 3339, UTC) a wall time names in `zone`. In a
 * spring-forward's gap it lands after the gap; across a fall-back's
 * repeated hour, on the first pass. */
export function zonedInstant(wall: WallTime, zone: string): string {
  return zonedInstants(wall, zone)[0]
}

/** Every instant an ambiguous wall time names in `zone`. Repeated-hour
 * times return both passes in chronological order; gap times return the
 * instant after the gap, and ordinary times return one instant. */
export function zonedInstants(wall: WallTime, zone: string): string[] {
  const target = Date.parse(`${wall}:00Z`)
  const offsetAt = (at: number) => {
    const { day, hours } = wallClock(at, zone)
    return Date.parse(`${day}T00:00:00Z`) + Math.round(hours * 3_600_000) - at
  }
  // The answer on each side's offset (zones change at most once a day).
  const DAY = 86_400_000
  const candidates = [target - offsetAt(target - DAY), target - offsetAt(target + DAY)]
  const fits = candidates.filter((at) => at + offsetAt(at) === target)
  const instants = [...new Set(fits.length ? fits : [Math.max(...candidates)])]
  return instants
    .sort((a, b) => a - b)
    .map((at) => new Date(at).toISOString().replace('.000Z', 'Z'))
}

/** The least a card is drawn as, in hours: shorter ones keep this much
 * room so their text shows, and are laid out as that long. */
export const MIN_CARD_HOURS = 0.25

/** A bar's place in the All-day strip before its kind is known: from day
 * `first` across `span` days, on `row`, with what it runs past. */
export interface StripSpan {
  first: number
  span: number
  row: number
  /** The span starts before the first drawn day it covers. */
  continuesBefore: boolean
  /** The span ends after the last drawn day it covers. */
  continuesAfter: boolean
}

/** Where `start..end` (end exclusive) sits in the drawn days, if at all.
 * The drawn days need not be contiguous (a hidden weekend): the span
 * covers those of them it touches. */
export function weekSpan(
  start: IsoDate,
  end: IsoDate,
  days: IsoDate[],
): Omit<StripSpan, 'row'> | null {
  const weekEnd = addDays(days[days.length - 1], 1)
  if (end <= days[0] || start >= weekEnd) return null
  const first = days.findIndex((day) => day >= start && day < end)
  if (first < 0) return null
  const after = days.findIndex((day) => day >= end)
  const last = after < 0 ? days.length : after
  return {
    first,
    span: last - first,
    continuesBefore: start < days[first],
    continuesAfter: end > addDays(days[last - 1], 1),
  }
}

/** Gives each span the first row free across its days, earliest first. */
export function packRows<T extends StripSpan>(entries: T[]): void {
  entries.sort((a, b) => a.first - b.first || b.span - a.span)
  const rowEnds: number[] = []
  for (const entry of entries) {
    let row = rowEnds.findIndex((end) => end <= entry.first)
    if (row === -1) row = rowEnds.push(0) - 1
    rowEnds[row] = entry.first + entry.span
    entry.row = row
  }
}

/** The mini-month's 42 days: six weeks from the rule's first day on or
 * before the 1st of `day`'s month. */
export function monthGrid(day: IsoDate, rule: WeekRule = FALLBACK_WEEK_RULE): IsoDate[] {
  const first = `${day.slice(0, 7)}-01`
  const back = (weekday(first) - (rule.firstDay - 1) + 7) % 7
  const start = addDays(first, -back)
  return Array.from({ length: 42 }, (_, i) => addDays(start, i))
}

/** The ISO 8601 week number: weeks start on Monday, and week 1 holds the
 * year's first Thursday. */
export function isoWeek(day: IsoDate): number {
  const thursday = addDays(day, 3 - weekday(day))
  const january1 = `${thursday.slice(0, 4)}-01-01`
  return Math.floor((utc(thursday) - utc(january1)) / DAY_MS / 7) + 1
}

/** What the title shows for a shown week: its Thursday, and that
 * Thursday's calendar year and ISO week number. The Thursday's year is
 * the ISO week-year, whatever day the shown week opens on — a Sunday- or
 * Saturday-first window straddles two ISO weeks, and the Thursday inside
 * it decides which one is shown. */
export interface ShownWeekTitle {
  thursday: IsoDate
  year: number
  week: number
}

export function shownWeekTitle(days: IsoDate[]): ShownWeekTitle {
  const thursday = thursdayInWeek(days)
  return { thursday, year: Number(thursday.slice(0, 4)), week: isoWeek(thursday) }
}

/** Hours since midnight as a 24-hour clock, `09:05`. */
export function clockText(hours: number): string {
  const minutes = Math.round(hours * 60)
  const h = Math.floor(minutes / 60)
  return `${String(h).padStart(2, '0')}:${String(minutes % 60).padStart(2, '0')}`
}
