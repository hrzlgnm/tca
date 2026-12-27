// Copyright 2026 hrzlgnm
// SPDX-License-Identifier: MIT

import { expect, test } from 'vitest'
import {
  columns,
  isoWeek,
  keptOrOnQuarterHour,
  monthGrid,
  onQuarterHour,
  resolveWeekRule,
  shiftWall,
  shownWeekTitle,
  thursdayInWeek,
  wallAt,
  wallExists,
  wallTime,
  weekDays,
  weekRuleOf,
  weekStartChoice,
  zonedInstants,
  zonedInstant,
} from './layout'

const week = weekDays('2026-12-16')

test('a week runs Monday to Sunday around any of its days', () => {
  expect(weekDays('2026-12-16')).toEqual([
    '2026-12-14',
    '2026-12-15',
    '2026-12-16',
    '2026-12-17',
    '2026-12-18',
    '2026-12-19',
    '2026-12-20',
  ])
  // Across a month and a year.
  expect(weekDays('2027-01-03')[0]).toBe('2026-12-28')
  expect(weekDays('2027-01-03')[6]).toBe('2027-01-03')
})

test('a Sunday-first rule starts the week on Sunday, across a month and a year boundary', () => {
  const sundayFirst = { firstDay: 7, weekend: [6, 7] }
  expect(weekDays('2026-12-16', sundayFirst)).toEqual([
    '2026-12-13',
    '2026-12-14',
    '2026-12-15',
    '2026-12-16',
    '2026-12-17',
    '2026-12-18',
    '2026-12-19',
  ])
  // Friday, January 1st, 2027 sits in the week that opens Sunday, December 27th.
  expect(weekDays('2027-01-01', sundayFirst)[0]).toBe('2026-12-27')
  expect(weekDays('2027-01-01', sundayFirst)[6]).toBe('2027-01-02')
  const saturdayFirst = { firstDay: 6, weekend: [5, 6] }
  expect(weekDays('2026-12-16', saturdayFirst)[0]).toBe('2026-12-12')
  expect(weekDays('2026-12-16', saturdayFirst)[6]).toBe('2026-12-18')
  expect(weekDays('2027-01-01', saturdayFirst)[0]).toBe('2026-12-26')
})

test('the ISO week of a Sunday-first week is its Thursday’s, not its Sunday’s', () => {
  const shown = weekDays('2026-12-16', { firstDay: 7, weekend: [6, 7] })
  expect(thursdayInWeek(shown)).toBe('2026-12-17')
  expect(isoWeek(thursdayInWeek(shown))).toBe(51)
  // The Sunday opening the week belongs to the previous ISO week.
  expect(isoWeek(shown[0])).toBe(50)
})

test('the shown week’s ISO year and week are its Thursday’s, for every first day', () => {
  const sundayFirst = { firstDay: 7, weekend: [6, 7] }
  const saturdayFirst = { firstDay: 6, weekend: [5, 6] }
  // Monday-first windows at the year boundary.
  expect(shownWeekTitle(weekDays('2025-12-29'))).toEqual({
    thursday: '2026-01-01',
    year: 2026,
    week: 1,
  })
  expect(shownWeekTitle(weekDays('2026-12-28'))).toEqual({
    thursday: '2026-12-31',
    year: 2026,
    week: 53,
  })
  // Sunday-first windows straddling two ISO weeks: the Sunday itself is in
  // another ISO week than the Thursday inside the shown week.
  const straddling = weekDays('2026-12-27', sundayFirst)
  expect(straddling[0]).toBe('2026-12-27')
  expect(isoWeek(straddling[0]!)).toBe(52)
  expect(shownWeekTitle(straddling)).toEqual({ thursday: '2026-12-31', year: 2026, week: 53 })
  const opening = weekDays('2027-01-03', sundayFirst)
  expect(isoWeek(opening[0]!)).toBe(53)
  expect(shownWeekTitle(opening)).toEqual({ thursday: '2027-01-07', year: 2027, week: 1 })
  // Saturday-first across the same boundary.
  expect(shownWeekTitle(weekDays('2026-12-26', saturdayFirst))).toEqual({
    thursday: '2026-12-31',
    year: 2026,
    week: 53,
  })
})

test('ISO week numbering pins the first-Thursday rule when January 1st is a Friday, Saturday or Sunday', () => {
  // 2021-01-01 is a Friday: the last Monday-start week of 2020 is its week 53.
  expect(shownWeekTitle(weekDays('2020-12-28'))).toEqual({
    thursday: '2020-12-31',
    year: 2020,
    week: 53,
  })
  // 2022-01-01 is a Saturday: 2021 has 52 ISO weeks.
  expect(shownWeekTitle(weekDays('2021-12-27'))).toEqual({
    thursday: '2021-12-30',
    year: 2021,
    week: 52,
  })
  // 2023-01-01 is a Sunday: 2022 has 52 ISO weeks.
  expect(shownWeekTitle(weekDays('2022-12-26'))).toEqual({
    thursday: '2022-12-29',
    year: 2022,
    week: 52,
  })
})

test('a mini-month grid starts on the first day of its rule', () => {
  const grid = monthGrid('2026-12-16', { firstDay: 7, weekend: [6, 7] })
  expect(grid).toHaveLength(42)
  // December 1st, 2026 is a Tuesday; the Sunday on or before it is November 29th.
  expect(grid[0]).toBe('2026-11-29')
  expect(grid[41]).toBe('2027-01-09')
})

test('column weights narrow the rule’s weekend days, and today wins over the weekend', () => {
  // Saturday-first with a Friday–Saturday weekend: days run Sat 12th … Fri 18th.
  const days = weekDays('2026-12-16', { firstDay: 6, weekend: [5, 6] })
  const cols = columns(days, '2026-12-12', { firstDay: 6, weekend: [5, 6] })
  // Today is the Saturday: 1.5×, not the weekend’s 0.72×.
  expect(cols[0].width / cols[1].width).toBeCloseTo(1.5)
  // Friday (last column) is weekend-narrow against an ordinary day.
  expect(cols[6].width / cols[1].width).toBeCloseTo(0.72)
  expect(cols[0].left).toBe(0)
  expect(+(cols[6].left + cols[6].width).toFixed(6)).toBe(100)
})

test('the locale week rule comes from getWeekInfo, from weekInfo alone, or the fallback', () => {
  expect(weekRuleOf({ getWeekInfo: () => ({ firstDay: 'sun', weekend: ['sat', 'sun'] }) })).toEqual(
    { firstDay: 7, weekend: [6, 7] },
  )
  expect(weekRuleOf({ getWeekInfo: () => ({ firstDay: 7, weekend: [6, 7] }) })).toEqual({
    firstDay: 7,
    weekend: [6, 7],
  })
  expect(weekRuleOf({ weekInfo: { firstDay: 'sat', weekend: ['fri', 'sat'] } })).toEqual({
    firstDay: 6,
    weekend: [5, 6],
  })
  // A usable first day survives a missing weekend (and the other way round):
  // only the unreadable part falls back.
  expect(weekRuleOf({ getWeekInfo: () => ({ firstDay: 'sun' }) })).toEqual({
    firstDay: 7,
    weekend: [6, 7],
  })
  const fallback = { firstDay: 1, weekend: [6, 7] }
  expect(weekRuleOf({})).toEqual(fallback)
  expect(weekRuleOf(null)).toEqual(fallback)
  expect(
    weekRuleOf({
      getWeekInfo: () => {
        throw new Error('no week data')
      },
    }),
  ).toEqual(fallback)
})

test('a saved week-start choice overrides only the first day; unknown means automatic', () => {
  const locale = { firstDay: 1, weekend: [5, 6] }
  expect(resolveWeekRule(locale, 'auto')).toEqual(locale)
  expect(resolveWeekRule(locale, 'sunday')).toEqual({ firstDay: 7, weekend: [5, 6] })
  expect(resolveWeekRule(locale, 'saturday')).toEqual({ firstDay: 6, weekend: [5, 6] })
  expect(resolveWeekRule(locale, 'monday')).toEqual({ firstDay: 1, weekend: [5, 6] })
  expect(weekStartChoice('sunday')).toBe('sunday')
  expect(weekStartChoice('tuesday')).toBe('auto')
  expect(weekStartChoice(null)).toBe('auto')
  expect(weekStartChoice('bogus')).toBe('auto')
  // Inherited property names are not choices either.
  expect(weekStartChoice('constructor')).toBe('auto')
  expect(weekStartChoice('toString')).toBe('auto')
  expect(weekStartChoice('__proto__')).toBe('auto')
})

test('today is half again as wide and weekends narrower, filling the width', () => {
  const cols = columns(week, '2026-12-16')
  // Weights 1 1 1.5 1 1 0.72 0.72, of 6.94.
  expect(cols.map((c) => +c.width.toFixed(2))).toEqual([
    14.41, 14.41, 21.61, 14.41, 14.41, 10.37, 10.37,
  ])
  expect(cols[0].left).toBe(0)
  expect(+cols[2].left.toFixed(2)).toBe(28.82)
  expect(+(cols[6].left + cols[6].width).toFixed(6)).toBe(100)
  // A week without today has no wide column.
  expect(columns(week, '2026-12-01')[2].width).toBeCloseTo(cols[0].width * (6.94 / 6.44))
})

test('the mini-month shows six whole weeks from the Monday on or before the 1st', () => {
  const grid = monthGrid('2026-12-16')
  expect(grid).toHaveLength(42)
  // December 1st, 2026 is a Tuesday.
  expect(grid[0]).toBe('2026-11-30')
  expect(grid[41]).toBe('2027-01-10')
  // A month starting on a Monday starts the grid itself.
  expect(monthGrid('2027-03-20')[0]).toBe('2027-03-01')
})

test('weeks are numbered the ISO way', () => {
  expect(isoWeek('2026-12-16')).toBe(51)
  // 2026 starts on a Thursday, so it has a week 53.
  expect(isoWeek('2027-01-03')).toBe(53)
  expect(isoWeek('2027-01-04')).toBe(1)
  expect(isoWeek('2026-01-01')).toBe(1)
})

test('a repeated hour returns both exact instants', () => {
  expect(zonedInstants('2026-10-25T02:30', 'Europe/Berlin')).toEqual([
    '2026-10-25T00:30:00Z',
    '2026-10-25T01:30:00Z',
  ])
  expect(zonedInstants('2026-10-25T03:30', 'Europe/Berlin')).toEqual(['2026-10-25T02:30:00Z'])
})

test('a wall time in a spring-forward gap does not exist', () => {
  expect(wallExists('2026-03-29T02:30', 'Europe/Berlin')).toBe(false)
  expect(wallExists('2026-03-29T01:30', 'Europe/Berlin')).toBe(true)
  expect(wallExists('2026-03-29T03:30', 'Europe/Berlin')).toBe(true)
  // A repeated hour exists on both passes.
  expect(wallExists('2026-10-25T02:30', 'Europe/Berlin')).toBe(true)
})

test('a time sits on the quarter-hour grid unless its minutes are off it', () => {
  expect(onQuarterHour('09:15')).toBe(true)
  expect(onQuarterHour('23:45')).toBe(true)
  expect(onQuarterHour('00:00')).toBe(true)
  expect(onQuarterHour('09:07')).toBe(false)
  expect(onQuarterHour('')).toBe(false)
})

test('a kept time may be off the grid; a changed one must be on it', () => {
  expect(keptOrOnQuarterHour('09:07', '09:07')).toBe(true)
  expect(keptOrOnQuarterHour('09:07', '09:00')).toBe(false)
  expect(keptOrOnQuarterHour('09:15', '09:00')).toBe(true)
})

test('wall times count on across midnight and back to instants in a zone', () => {
  expect(wallTime('2026-12-31', 23 * 60 + 90)).toBe('2027-01-01T00:30')
  expect(shiftWall('2026-12-14T00:10', -15)).toBe('2026-12-13T23:55')
  expect(wallAt('2026-12-14T08:00:00Z', 'Europe/Berlin')).toBe('2026-12-14T09:00')
  expect(zonedInstant('2026-12-14T09:00', 'Europe/Berlin')).toBe('2026-12-14T08:00:00Z')
  expect(zonedInstant('2026-07-14T09:00', 'Europe/Berlin')).toBe('2026-07-14T07:00:00Z')
  // The repeated hour of a fall-back reads as its first pass; the
  // skipped hour of a spring-forward as after it.
  expect(zonedInstant('2026-10-25T02:30', 'Europe/Berlin')).toBe('2026-10-25T00:30:00Z')
  expect(zonedInstant('2026-03-29T02:30', 'Europe/Berlin')).toBe('2026-03-29T01:30:00Z')
  // West of UTC too: 02:30 in New York's gap reads 03:30, and its
  // repeated 01:30 the first (daylight) pass.
  expect(zonedInstant('2026-03-08T02:30', 'America/New_York')).toBe('2026-03-08T07:30:00Z')
  expect(zonedInstant('2026-11-01T01:30', 'America/New_York')).toBe('2026-11-01T05:30:00Z')
})

test('week rule sources with unusable parts fall back one part at a time', () => {
  expect(weekRuleOf({ getWeekInfo: () => ({ firstDay: 0, weekend: ['bogus', 8, 6] }) })).toEqual({
    firstDay: 1,
    weekend: [6],
  })
  expect(weekRuleOf({ getWeekInfo: () => ({ firstDay: 2.5, weekend: 'sat' }) })).toEqual({
    firstDay: 1,
    weekend: [6, 7],
  })
  expect(weekRuleOf({ getWeekInfo: () => ({ firstDay: null, weekend: [undefined] }) })).toEqual({
    firstDay: 1,
    weekend: [6, 7],
  })
})

test('a list without a Thursday falls back to the middle day', () => {
  expect(thursdayInWeek(['2026-12-14', '2026-12-15', '2026-12-16', '2026-12-18'])).toBe(
    '2026-12-18',
  )
})

test('zonedInstant returns null for unrepresentable instants', () => {
  expect(zonedInstants('2026-03-29T02:30', 'Europe/Berlin')).toEqual(['2026-03-29T01:30:00Z'])
  expect(zonedInstant('2026-12-16T10:00', 'UTC')).toBe('2026-12-16T10:00:00Z')
})
