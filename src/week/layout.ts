// Copyright 2026 hrzlgnm
// SPDX-License-Identifier: MIT

// The week view's geometry (ADR 0008, variant C): which days a week
// holds, how wide each column is, and where each Occurrence lands. Pure,
// so it is tested without a DOM. Days are plain ISO dates (`YYYY-MM-DD`)
// in the Display zone; date arithmetic runs on UTC midnights, so no
// daylight-saving shift can move a day.

import type { AbsenceView, OccurrenceView, TimeEntryView } from '../contract'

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

/** The WebView locale’s week rule (`navigator.language`, region included).
 * WebKitGTK may expose only the older `weekInfo` accessor; both are tried. */
export function localeWeekRule(): WeekRule {
  try {
    return weekRuleOf(new Intl.Locale(navigator.language) as unknown as WeekInfoSource)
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

/** One day's piece of a timed Occurrence. `start` and `end` are hours
 * from that day's midnight, as drawn; `endLabel` is the wall-clock end to
 * show, which differs from `end` only across a fall-back's repeated hour.
 * `lane` and `lanes` place it among the Occurrences it overlaps. */
export interface TimedCard {
  occurrence: OccurrenceView
  day: number
  start: number
  end: number
  endLabel: number
  lane: number
  lanes: number
}

/** The timed Occurrences' pieces on the week's days, on the Display
 * zone's clock: one piece per day an Occurrence touches. */
export function placeTimed(
  occurrences: OccurrenceView[],
  days: IsoDate[],
  zone: string,
): TimedCard[] {
  const cards: TimedCard[] = []
  for (const occurrence of occurrences) {
    if (typeof occurrence.start === 'string' || typeof occurrence.end === 'string') continue
    const from = wallClock(occurrence.start.instantUtc, zone)
    const to = wallClock(occurrence.end.instantUtc, zone)
    // Across the hour a fall-back repeats, the wall clock shows less time
    // than passes (or runs back): draw the real length, label the real end.
    // A spring-forward's skipped hour is never drawn, so the wall wins there.
    const endLabel = to.hours
    if (to.day === from.day) {
      const hours =
        (Date.parse(occurrence.end.instantUtc) - Date.parse(occurrence.start.instantUtc)) /
        3_600_000
      to.hours = Math.min(24, Math.max(to.hours, from.hours + hours))
    }
    days.forEach((day, index) => {
      if (day < from.day || day > to.day) return
      const start = day === from.day ? from.hours : 0
      const end = day === to.day ? to.hours : 24
      // An Occurrence ending at midnight has no piece on the next day; a
      // zero-length one keeps its single point.
      if (end > start || (from.day === to.day && end === start)) {
        const label = day === to.day ? endLabel : end
        cards.push({ occurrence, day: index, start, end, endLabel: label, lane: 0, lanes: 1 })
      }
    })
  }
  cards.sort((a, b) => a.day - b.day || a.start - b.start || b.end - a.end)
  assignLanes(cards)
  return cards
}

/** The least a card is drawn as, in hours: shorter ones keep this much
 * room so their text shows, and are laid out as that long. */
export const MIN_CARD_HOURS = 0.25

/** Gives each card the first lane free when it starts, within its day's
 * cluster of transitively overlapping cards; every card of a cluster
 * learns how many lanes the cluster needed. `cards` is sorted by day,
 * then start. A card counts as long as it is drawn. */
function assignLanes(cards: TimedCard[]) {
  let cluster: TimedCard[] = []
  let laneEnds: number[] = []
  let clusterEnd = -1
  let clusterDay = -1
  const flush = () => {
    for (const card of cluster) card.lanes = laneEnds.length
    cluster = []
    laneEnds = []
  }
  for (const card of cards) {
    if (card.day !== clusterDay || card.start >= clusterEnd) {
      flush()
      clusterDay = card.day
      clusterEnd = -1
    }
    const drawnEnd = Math.max(card.end, card.start + MIN_CARD_HOURS)
    let lane = laneEnds.findIndex((end) => end <= card.start)
    if (lane === -1) lane = laneEnds.push(drawnEnd) - 1
    else laneEnds[lane] = drawnEnd
    card.lane = lane
    cluster.push(card)
    clusterEnd = Math.max(clusterEnd, drawnEnd)
  }
  flush()
}

/** Each stacked card starts this fraction of the day width further right. */
const CASCADE = 0.38

/** A card's horizontal place in percent of the grid: full width alone,
 * stacked as a cascade in a pair (ADR 0008), side by side from three on. */
export function cardBox(card: TimedCard, column: Column): { left: number; width: number } {
  if (card.lanes >= 3) {
    const width = column.width / card.lanes
    return { left: column.left + card.lane * width, width }
  }
  const shift = column.width * CASCADE * card.lane
  return { left: column.left + shift, width: column.width - shift }
}

/** A bar's place in the All-day strip before its kind is known: from day
 * `first` across `span` days, on `row`, with what it runs past. */
interface StripSpan {
  first: number
  span: number
  row: number
  /** The span starts before the first drawn day it covers. */
  continuesBefore: boolean
  /** The span ends after the last drawn day it covers. */
  continuesAfter: boolean
}

/** An All-day Occurrence's bar. */
export interface AllDayBar extends StripSpan {
  occurrence: OccurrenceView
}

/** An Absence's bar: an Absence covers calendar dates, so it lives in the
 * All-day strip beside All-day Events, never in the timed lane (#128). */
export interface AbsenceBar extends StripSpan {
  absence: AbsenceView
}

/** Where `start..end` (end exclusive) sits in the drawn days, if at all.
 * The drawn days need not be contiguous (a hidden weekend): the span
 * covers those of them it touches. */
function weekSpan(start: IsoDate, end: IsoDate, days: IsoDate[]): Omit<StripSpan, 'row'> | null {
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
function packRows<T extends StripSpan>(entries: T[]): void {
  entries.sort((a, b) => a.first - b.first || b.span - a.span)
  const rowEnds: number[] = []
  for (const entry of entries) {
    let row = rowEnds.findIndex((end) => end <= entry.first)
    if (row === -1) row = rowEnds.push(0) - 1
    rowEnds[row] = entry.first + entry.span
    entry.row = row
  }
}

/** The All-day strip's bars, clipped to the week, each on the first row
 * free across its days. All-day Occurrences and Absences share the rows;
 * Occurrence ends are exclusive, as the core sends them, while an
 * Absence's end date is its last day, inclusive. */
export function placeAllDay(
  occurrences: OccurrenceView[],
  absences: AbsenceView[],
  days: IsoDate[],
): { events: AllDayBar[]; absences: AbsenceBar[] } {
  const events: AllDayBar[] = []
  for (const occurrence of occurrences) {
    const { start } = occurrence
    if (typeof start !== 'string' || typeof occurrence.end !== 'string') continue
    // A one-day Occurrence may come with its end equal to its start.
    const end = occurrence.end > start ? occurrence.end : addDays(start, 1)
    const span = weekSpan(start, end, days)
    if (span) events.push({ occurrence, row: 0, ...span })
  }
  const absenceBars: AbsenceBar[] = []
  for (const absence of absences) {
    const span = weekSpan(absence.startDate, addDays(absence.endDate, 1), days)
    if (span) absenceBars.push({ absence, row: 0, ...span })
  }
  const strip: (AllDayBar | AbsenceBar)[] = [...events, ...absenceBars]
  packRows(strip)
  return {
    events: strip.filter((bar): bar is AllDayBar => 'occurrence' in bar),
    absences: strip.filter((bar): bar is AbsenceBar => 'absence' in bar),
  }
}

/** The given week's days an Occurrence touches, timed by wall time in
 * the Display zone and All-day by its own dates (end exclusive, with an
 * end no later than the start meaning the one day). */
export function touchesDays(occurrence: OccurrenceView, days: IsoDate[], zone: string): IsoDate[] {
  return days.filter((day) => {
    if (typeof occurrence.start === 'string' || typeof occurrence.end === 'string') {
      if (typeof occurrence.start !== 'string' || typeof occurrence.end !== 'string') return false
      const end = occurrence.end > occurrence.start ? occurrence.end : addDays(occurrence.start, 1)
      return occurrence.start < addDays(day, 1) && end > day
    }
    // Seconds count: compare instants with the day's own bounds in the
    // zone, so a seconds-long Occurrence inside the day still touches
    // it — and a single point touches the day it falls in, as drawn.
    const from = Date.parse(occurrence.start.instantUtc)
    const to = Date.parse(occurrence.end.instantUtc)
    const dayStart = Date.parse(zonedInstant(`${day}T00:00`, zone))
    const dayEnd = Date.parse(zonedInstant(`${addDays(day, 1)}T00:00`, zone))
    return to > from ? from < dayEnd && to > dayStart : from >= dayStart && from < dayEnd
  })
}

/** The Time entries overlapping a week, as a week range read returns them:
 * clipped to the week's window in the Display zone, and marked clipped when
 * either the month read or this week cut them. */
export function entriesInWeek(
  entries: TimeEntryView[],
  week: IsoDate[],
  zone: string,
): TimeEntryView[] {
  const from = Date.parse(zonedInstant(`${week[0]}T00:00`, zone))
  const to = Date.parse(zonedInstant(`${addDays(week[6], 1)}T00:00`, zone))
  const at = (ms: number) => new Date(ms).toISOString().replace(/\.000Z$/, 'Z')
  return entries.flatMap((entry) => {
    const start = Date.parse(entry.start)
    const end = Date.parse(entry.end)
    if (start >= to || end <= from) return []
    const keptStart = Math.max(start, from)
    const keptEnd = Math.min(end, to)
    if (keptStart === start && keptEnd === end) return [entry]
    return [{ ...entry, start: at(keptStart), end: at(keptEnd), clipped: true }]
  })
}

/** The Absences overlapping a week, as a week range read returns them. */
export function absencesInWeek(absences: AbsenceView[], week: IsoDate[]): AbsenceView[] {
  return absences.filter((absence) => absence.startDate <= week[6] && absence.endDate >= week[0])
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

/** Clockodo CustomerColor codes, rendered as quiet tints matching its timetable palette. */
export const TIME_CUSTOMER_COLORS = [
  { code: 1, name: 'Blood orange', hex: '#ee9163' },
  { code: 2, name: 'Sunflower', hex: '#f0d758' },
  { code: 3, name: 'Light green', hex: '#9de34a' },
  { code: 4, name: 'Caribbean', hex: '#39e6ca' },
  { code: 5, name: 'Sky', hex: '#56c6f9' },
  { code: 6, name: 'Brand blue', hex: '#32689a' },
  { code: 7, name: 'Blue-purple', hex: '#7b4be7' },
  { code: 8, name: 'Magenta', hex: '#fc71d1' },
  { code: 9, name: 'Chewing gum', hex: '#efa4d5' },
]

// Bit 24 distinguishes local RGB colors from Clockodo's palette codes.
export const timeCustomerColorHex = (code: number | null | undefined) => {
  if (code != null && Number.isInteger(code) && code >= 0x1000000 && code <= 0x1ffffff)
    return `#${(code - 0x1000000).toString(16).padStart(6, '0')}`
  return TIME_CUSTOMER_COLORS.find((color) => color.code === code)?.hex
}

export const timeCustomerColorName = (code: number | null | undefined) =>
  TIME_CUSTOMER_COLORS.find((color) => color.code === code)?.name ?? timeCustomerColorHex(code)

export const customTimeCustomerColorCode = (hex: string) => 0x1000000 + parseInt(hex.slice(1), 16)
