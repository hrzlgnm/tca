// Copyright 2026 hrzlgnm
// SPDX-License-Identifier: MIT

import { expect, test } from 'vitest'
import type { OccurrenceView } from '../contract'
import { weekDays } from '../shared/layout'
import { cardBox, placeTimed, touchesDays } from './placement'

const week = weekDays('2026-12-16')

function timed(title: string, startUtc: string, endUtc: string): OccurrenceView {
  const at = (instantUtc: string) => ({ local: '', zoneId: 'UTC', instantUtc })
  return {
    id: { calendarId: 1, uid: title, recurrenceId: null },
    title,
    description: null,
    categories: [],
    class: 'public',
    transparency: 'busy',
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

test('touchesDays covers all-day, mixed and zero-length Occurrences', () => {
  const allDay = {
    ...timed('All day', '2026-12-14T00:00:00Z', '2026-12-15T00:00:00Z'),
    allDay: true,
    start: '2026-12-14',
    end: '2026-12-15',
  }
  expect(touchesDays(allDay, week, 'UTC')).toEqual(['2026-12-14'])
  const badAllDay = { ...allDay, start: '2026-12-14', end: '2026-12-14' }
  expect(touchesDays(badAllDay, week, 'UTC')).toEqual(['2026-12-14'])
  const mixed = {
    ...timed('Mixed', '2026-12-14T09:00:00Z', '2026-12-14T10:00:00Z'),
    start: '2026-12-14',
    end: timed('x', '2026-12-14T10:00:00Z', '2026-12-14T11:00:00Z').end,
  }
  expect(touchesDays(mixed as OccurrenceView, week, 'UTC')).toEqual([])
  const point = timed('Point', '2026-12-16T10:00:00Z', '2026-12-16T10:00:00Z')
  expect(touchesDays(point, week, 'UTC')).toEqual(['2026-12-16'])
})
