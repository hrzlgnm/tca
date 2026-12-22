// Copyright 2026 hrzlgnm
// SPDX-License-Identifier: MIT

import { expect, test } from 'vitest'
import type { AbsenceView, OccurrenceView, TimeEntryView } from '../contract'
import {
  absencesInWeek,
  cardBox,
  columns,
  entriesInWeek,
  isoWeek,
  keptOrOnQuarterHour,
  monthGrid,
  onQuarterHour,
  placeAllDay,
  placeTimed,
  resolveWeekRule,
  shiftWall,
  shownWeekTitle,
  thursdayInWeek,
  wallAt,
  wallTime,
  weekDays,
  weekRuleOf,
  weekStartChoice,
  zonedInstants,
  zonedInstant,
} from './layout'

const week = weekDays('2026-12-16')

function timed(title: string, startUtc: string, endUtc: string): OccurrenceView {
  const at = (instantUtc: string) => ({ local: '', zoneId: 'UTC', instantUtc })
  return {
    id: { calendarId: 1, uid: title, recurrenceId: null },
    title,
    description: null,
    categories: [],
    class: 'public',
    allDay: false,
    start: at(startUtc),
    end: at(endUtc),
    isSeries: false,
    isFirst: false,
    isOverride: false,
    isInvitation: false,
    foreignZone: false,
    readOnly: false,
    calendarReadOnly: false,
    calendarDisabled: false,
    declined: false,
    pending: false,
    cancelled: false,
    unscheduled: false,
    deliveryFailed: false,
    changed: false,
    conflict: false,
  }
}

const brief = (cards: ReturnType<typeof placeTimed>) =>
  cards.map((c) => [c.occurrence.title, c.day, c.start, c.end])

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

test('All-day bars clip to a Sunday-first week', () => {
  const allDay = (title: string, start: string, end: string): OccurrenceView => ({
    ...timed(title, '', ''),
    allDay: true,
    start,
    end,
  })
  const shown = weekDays('2026-12-16', { firstDay: 7, weekend: [6, 7] })
  const bars = placeAllDay(
    [
      // Starts last week: clipped to the Sunday.
      allDay('Trip', '2026-12-12', '2026-12-16'),
      // Runs into next week: clipped to the Saturday.
      allDay('Conference', '2026-12-15', '2026-12-22'),
    ],
    [],
    shown,
  ).events
  expect(bars.map((b) => [b.occurrence.title, b.first, b.span])).toEqual([
    ['Trip', 0, 3],
    ['Conference', 2, 5],
  ])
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

test('timed Occurrences land on the Display zone clock, split at midnight', () => {
  const cards = placeTimed(
    [
      timed('Standup', '2026-12-14T08:00:00Z', '2026-12-14T08:15:00Z'),
      // 22:00 Tuesday to 02:00 Wednesday in Berlin.
      timed('Night', '2026-12-15T21:00:00Z', '2026-12-16T01:00:00Z'),
      timed('Last week', '2026-12-10T08:00:00Z', '2026-12-10T09:00:00Z'),
      // Sunday 23:00 to Monday 01:00 Berlin: only its Sunday part is this week.
      timed('Late', '2026-12-20T22:00:00Z', '2026-12-21T00:00:00Z'),
    ],
    week,
    'Europe/Berlin',
  )
  expect(brief(cards)).toEqual([
    ['Standup', 0, 9, 9.25],
    ['Night', 1, 22, 24],
    ['Night', 2, 0, 2],
    ['Late', 6, 23, 24],
  ])
  expect(
    brief(
      placeTimed(
        [timed('Standup', '2026-12-14T08:00:00Z', '2026-12-14T08:15:00Z')],
        week,
        'America/New_York',
      ),
    ),
  ).toEqual([['Standup', 0, 3, 3.25]])
})

test('two overlapping Occurrences stack; three or more sit side by side', () => {
  const at = (h: number) => `2026-12-14T${String(h).padStart(2, '0')}:00:00Z`
  const cards = placeTimed(
    [
      timed('A', at(9), at(11)),
      timed('B', at(10), at(12)),
      // After the pair: alone again.
      timed('Solo', at(13), at(14)),
      timed('C', at(15), at(17)),
      timed('D', at(15), at(16)),
      timed('E', at(16), at(17)),
      timed('F', at(16), at(18)),
    ],
    week,
    'UTC',
  )
  const lanes = Object.fromEntries(cards.map((c) => [c.occurrence.title, [c.lane, c.lanes]]))
  expect(lanes).toEqual({
    A: [0, 2],
    B: [1, 2],
    Solo: [0, 1],
    // F, the longer of the two starting at 16:00, takes the lane D freed.
    C: [0, 3],
    D: [1, 3],
    E: [2, 3],
    F: [1, 3],
  })

  const column = { day: week[0], left: 10, width: 20 }
  const box = (title: string) =>
    cardBox(
      cards.find((c) => c.occurrence.title === title)!,
      column,
    )
  expect(box('Solo')).toEqual({ left: 10, width: 20 })
  // Stacked: the second card starts 38% of the day further right.
  expect(box('A')).toEqual({ left: 10, width: 20 })
  expect(box('B').left).toBeCloseTo(17.6)
  expect(box('B').width).toBeCloseTo(12.4)
  // Side by side: equal thirds.
  expect(box('E').left).toBeCloseTo(10 + (2 * 20) / 3)
  expect(box('E').width).toBeCloseTo(20 / 3)
})

test('All-day Occurrences span their days within the week, in as few rows as fit', () => {
  const allDay = (title: string, start: string, end: string): OccurrenceView => ({
    ...timed(title, '', ''),
    allDay: true,
    start,
    end,
  })
  const bars = placeAllDay(
    [
      allDay('Offsite', '2026-12-17', '2026-12-18'),
      // Starts last week: clipped to Monday.
      allDay('Trip', '2026-12-12', '2026-12-16'),
      // Runs into next week: clipped to Sunday.
      allDay('Conference', '2026-12-15', '2026-12-22'),
      allDay('Next week', '2026-12-21', '2026-12-22'),
      allDay('Weekend', '2026-12-19', '2026-12-21'),
    ],
    [],
    week,
  ).events
  expect(bars.map((b) => [b.occurrence.title, b.first, b.span, b.row])).toEqual([
    ['Trip', 0, 2, 0],
    ['Conference', 1, 6, 1],
    ['Offsite', 3, 1, 0],
    ['Weekend', 5, 2, 0],
  ])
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

test('a one-day All-day Occurrence sent with its end on its start shows on Monday too', () => {
  const monday: OccurrenceView = {
    ...timed('Monday', '', ''),
    allDay: true,
    start: '2026-12-14',
    end: '2026-12-14',
  }
  expect(placeAllDay([monday], [], week).events.map((b) => [b.first, b.span])).toEqual([[0, 1]])
})

test('Absences share the All-day strip with All-day Occurrences, end date included', () => {
  const allDay: OccurrenceView = {
    ...timed('Offsite', '', ''),
    allDay: true,
    start: '2026-12-14',
    end: '2026-12-15',
  }
  const absence = (id: number, startDate: string, endDate: string): AbsenceView => ({
    id,
    startDate,
    endDate,
    absenceType: 1,
    status: 'approved',
    halfDay: false,
  })
  const strip = placeAllDay(
    [allDay],
    [
      // Starts last week: clipped to Monday, and its last day counts.
      absence(1, '2026-12-10', '2026-12-14'),
      absence(2, '2026-12-14', '2026-12-14'),
      absence(3, '2026-12-20', '2026-12-22'),
      absence(4, '2027-01-04', '2027-01-05'),
    ],
    week,
  )
  expect(strip.events.map((b) => [b.occurrence.title, b.first, b.span, b.row])).toEqual([
    ['Offsite', 0, 1, 0],
  ])
  expect(strip.absences.map((b) => [b.absence.id, b.first, b.span, b.row])).toEqual([
    [1, 0, 1, 1],
    [2, 0, 1, 2],
    [3, 6, 1, 0],
  ])
  expect(strip.absences[0]).toMatchObject({ continuesBefore: true, continuesAfter: false })
  expect(strip.absences[2]).toMatchObject({ continuesBefore: false, continuesAfter: true })
})

test('an Occurrence across the repeated hour of a fall-back keeps its length', () => {
  // October 25th, 2026, Berlin: 02:30 summer time to 02:15 winter time, 45 minutes.
  const cards = placeTimed(
    [timed('Overnight', '2026-10-25T00:30:00Z', '2026-10-25T01:15:00Z')],
    weekDays('2026-10-25'),
    'Europe/Berlin',
  )
  expect(brief(cards)).toEqual([['Overnight', 6, 2.5, 3.25]])
})

test('cards too short to show apart share no lane', () => {
  const cards = placeTimed(
    [
      timed('Quick', '2026-12-14T09:00:00Z', '2026-12-14T09:05:00Z'),
      timed('Next', '2026-12-14T09:05:00Z', '2026-12-14T09:30:00Z'),
    ],
    week,
    'UTC',
  )
  expect(cards.map((c) => [c.lane, c.lanes])).toEqual([
    [0, 2],
    [1, 2],
  ])
})

test('across the repeated hour, an Occurrence is drawn as long as it lasts, labelled with its real end', () => {
  const fallBack = weekDays('2026-10-25')
  const cards = placeTimed(
    [
      // 02:30 summer time to 02:30 winter time: one hour on the same wall time.
      timed('Same', '2026-10-25T00:30:00Z', '2026-10-25T01:30:00Z'),
      // 02:15 summer time to 02:45 winter time: 90 minutes, 30 on the wall.
      timed('Later', '2026-10-25T00:15:00Z', '2026-10-25T01:45:00Z'),
      // 02:30 summer time to 02:15 winter time.
      timed('Earlier', '2026-10-25T00:30:00Z', '2026-10-25T01:15:00Z'),
      // A real zero-length Occurrence stays a point.
      timed('Point', '2026-10-25T10:00:00Z', '2026-10-25T10:00:00Z'),
    ],
    fallBack,
    'Europe/Berlin',
  )
  const shown = Object.fromEntries(
    cards.map((c) => [c.occurrence.title, [c.start, c.end, c.endLabel]]),
  )
  expect(shown).toEqual({
    Same: [2.5, 3.5, 2.5],
    Later: [2.25, 3.75, 2.75],
    Earlier: [2.5, 3.25, 2.25],
    Point: [11, 11, 11],
  })
})

test('a repeated hour returns both exact instants', () => {
  expect(zonedInstants('2026-10-25T02:30', 'Europe/Berlin')).toEqual([
    '2026-10-25T00:30:00Z',
    '2026-10-25T01:30:00Z',
  ])
  expect(zonedInstants('2026-10-25T03:30', 'Europe/Berlin')).toEqual(['2026-10-25T02:30:00Z'])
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

test('a week keeps only the Time entries and Absences that overlap it', () => {
  const week = [
    '2026-12-14',
    '2026-12-15',
    '2026-12-16',
    '2026-12-17',
    '2026-12-18',
    '2026-12-19',
    '2026-12-20',
  ]
  const entry = (id: number, start: string, end: string): TimeEntryView => ({
    id,
    start,
    end,
    customer: 'Acme',
    project: null,
    service: 'Design',
    text: null,
    billable: true,
    clipped: false,
    customerId: 1,
    projectId: null,
    subprojectId: null,
    serviceId: 1,
  })
  const absence = (id: number, startDate: string, endDate: string): AbsenceView => ({
    id,
    startDate,
    endDate,
    absenceType: 1,
    status: 'approved',
    halfDay: false,
  })

  const kept = entriesInWeek(
    [
      entry(1, '2026-12-13T23:00:00Z', '2026-12-14T01:00:00Z'),
      entry(2, '2026-12-20T23:00:00Z', '2026-12-20T23:30:00Z'),
      entry(3, '2026-12-21T00:00:00Z', '2026-12-21T01:00:00Z'),
      // Ends exactly at the week's first midnight: no overlap.
      entry(5, '2026-12-13T23:00:00Z', '2026-12-14T00:00:00Z'),
    ],
    week,
    'UTC',
  )
  expect(kept.map((one) => one.id)).toEqual([1, 2])
  // The entry crossing the week's start is clipped to it and marked.
  expect(kept[0]).toMatchObject({
    start: '2026-12-14T00:00:00Z',
    end: '2026-12-14T01:00:00Z',
    clipped: true,
  })
  // An entry inside keeps its own span and its month-read flag.
  expect(kept[1]).toMatchObject({ start: '2026-12-20T23:00:00Z', clipped: false })
  expect(
    entriesInWeek(
      [{ ...entry(6, '2026-12-15T08:00:00Z', '2026-12-15T09:00:00Z'), clipped: true }],
      week,
      'UTC',
    )[0].clipped,
  ).toBe(true)
  // Sunday 23:30 UTC is already Monday in Berlin: that entry is next week's.
  expect(
    entriesInWeek(
      [entry(4, '2026-12-20T23:30:00Z', '2026-12-20T23:45:00Z')],
      week,
      'Europe/Berlin',
    ),
  ).toEqual([])

  expect(
    absencesInWeek(
      [
        absence(1, '2026-12-10', '2026-12-14'),
        absence(2, '2026-12-20', '2026-12-22'),
        absence(3, '2027-01-04', '2027-01-05'),
      ],
      week,
    ).map((one) => one.id),
  ).toEqual([1, 2])
})
