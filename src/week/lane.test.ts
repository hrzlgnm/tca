// Copyright 2026 hrzlgnm
// SPDX-License-Identifier: MIT

import { expect, test } from 'vitest'
import type { TimeEntryView } from '../contract'
import {
  dayTotals,
  duration,
  laneBox,
  moveEntry,
  placeRuns,
  resizeEdge,
  resizeEntry,
  squeezed,
} from './lane'

const days = [
  '2026-12-14',
  '2026-12-15',
  '2026-12-16',
  '2026-12-17',
  '2026-12-18',
  '2026-12-19',
  '2026-12-20',
]

let next = 1
function entry(start: string, end: string, more: Partial<TimeEntryView> = {}): TimeEntryView {
  return {
    id: next++,
    start,
    end,
    customer: 'Acme',
    project: 'Website',
    service: 'Design',
    text: null,
    billable: true,
    clipped: false,
    customerId: 1,
    projectId: 10,
    subprojectId: null,
    serviceId: 5,
    ...more,
  }
}

test('back-to-back entries of one project, service and billability merge into one run with their texts', () => {
  const runs = placeRuns(
    [
      entry('2026-12-14T08:00:00Z', '2026-12-14T09:00:00Z', { text: 'Mockups' }),
      entry('2026-12-14T09:00:00Z', '2026-12-14T09:45:00Z', { text: 'Review' }),
      // A gap: a new run.
      entry('2026-12-14T10:00:00Z', '2026-12-14T10:30:00Z'),
      // Back to back, but another service: a new run.
      entry('2026-12-14T10:30:00Z', '2026-12-14T11:00:00Z', { service: 'Support' }),
    ],
    days,
    'UTC',
  )
  expect(runs.map((run) => [run.day, run.start, run.end, run.service, run.texts])).toEqual([
    [0, 8, 9.75, 'Design', ['Mockups', 'Review']],
    [0, 10, 10.5, 'Design', []],
    [0, 10.5, 11, 'Support', []],
  ])
  expect(runs[0].ms).toBe(105 * 60_000)
})

test('back-to-back entries for different customer ids never share a lane run', () => {
  const first = entry('2026-12-14T08:00:00Z', '2026-12-14T09:00:00Z', {
    customerId: 1,
    colorCode: 3,
  })
  const second = entry('2026-12-14T09:00:00Z', '2026-12-14T10:00:00Z', {
    customerId: 2,
    colorCode: 4,
  })
  const runs = placeRuns([first, second], days, 'UTC')

  expect(runs.map((run) => [run.customerId, run.colorCode, run.ids])).toEqual([
    [1, 3, [first.id]],
    [2, 4, [second.id]],
  ])
})

test('back-to-back entries without customer or project ids still merge', () => {
  const first = entry('2026-12-14T08:00:00Z', '2026-12-14T09:00:00Z', {
    customerId: undefined,
    project: undefined,
  })
  const second = entry('2026-12-14T09:00:00Z', '2026-12-14T10:00:00Z', {
    customerId: undefined,
    project: undefined,
  })
  const runs = placeRuns([first, second], days, 'UTC')

  expect(runs.map((run) => run.ids)).toEqual([[first.id, second.id]])
})

test('an entry across midnight is drawn on both days, at exact times in the Display zone', () => {
  const runs = placeRuns(
    [entry('2026-12-15T22:30:00Z', '2026-12-16T01:10:00Z')],
    days,
    'Europe/Berlin',
  )
  expect(runs.map((run) => [run.day, run.start, run.end])).toEqual([
    [1, 23.5, 24],
    [2, 0, 2 + 10 / 60],
  ])
})

test('a day’s total counts its own tracked time, overlaps once', () => {
  const entries = [
    entry('2026-12-14T09:00:00Z', '2026-12-14T10:00:00Z'),
    entry('2026-12-14T09:30:00Z', '2026-12-14T10:30:00Z'),
    // Over midnight: an hour on each day.
    entry('2026-12-15T23:00:00Z', '2026-12-16T01:00:00Z'),
  ]
  expect(dayTotals(entries, days, 'UTC').slice(0, 4)).toEqual([
    1.5 * 3_600_000,
    3_600_000,
    3_600_000,
    0,
  ])
})

test('durations read in hours and minutes', () => {
  expect(duration(2.5 * 3_600_000)).toBe('2h 30m')
  expect(duration(45 * 60_000)).toBe('45m')
  expect(duration(3 * 3_600_000)).toBe('3h')
  expect(duration(0)).toBe('0m')
})

test('the lane takes the right 36% of a day, and its Events squeeze into the rest', () => {
  const column = { day: days[0], left: 10, width: 20 }
  expect(laneBox(column)).toEqual({ left: 10 + 20 * 0.64, width: 20 * 0.36 })
  expect(squeezed(column)).toEqual({ day: days[0], left: 10, width: 20 * 0.64 })
  // The Time entries view's lane is the whole column (#134).
  expect(laneBox(column, 1)).toEqual({ left: 10, width: 20 })
})

test('across the hour a fall-back repeats, a run is drawn its real length and labelled with its real end', () => {
  // 02:30 CEST to 02:15 CET: 45 minutes, ending "before" it starts.
  const fallBack = ['2026-10-25']
  const [run] = placeRuns(
    [entry('2026-10-25T00:30:00Z', '2026-10-25T01:15:00Z')],
    fallBack,
    'Europe/Berlin',
  )
  expect(run).toMatchObject({ start: 2.5, end: 3.25, endLabel: 2.25 })

  // Merging a back-to-back piece keeps both right.
  const [merged] = placeRuns(
    [
      entry('2026-10-25T00:30:00Z', '2026-10-25T01:00:00Z'),
      entry('2026-10-25T01:00:00Z', '2026-10-25T01:15:00Z'),
    ],
    fallBack,
    'Europe/Berlin',
  )
  expect(merged).toMatchObject({ start: 2.5, end: 3.25, endLabel: 2.25 })
})

test('a move keeps the entry length and may land on another day (#508)', () => {
  const one = entry('2026-12-14T10:00:00Z', '2026-12-14T11:00:00Z')
  expect(moveEntry(one, 15, 'UTC')).toEqual({
    start: '2026-12-14T10:15:00Z',
    end: '2026-12-14T11:15:00Z',
  })
  // Whole days are fine while the entry stays within one day.
  const late = entry('2026-12-14T23:00:00Z', '2026-12-14T23:30:00Z')
  expect(moveEntry(late, 60, 'UTC')).toEqual({
    start: '2026-12-15T00:00:00Z',
    end: '2026-12-15T00:30:00Z',
  })
})

test('a move may end at the closing midnight and land on the next day (#508)', () => {
  const one = entry('2026-12-14T23:30:00Z', '2026-12-14T23:45:00Z')
  // Exactly the day's end is still one day's entry.
  expect(moveEntry(one, 15, 'UTC')).toEqual({
    start: '2026-12-14T23:45:00Z',
    end: '2026-12-15T00:00:00Z',
  })
  // Wholly into the next day: one day still, just a later one.
  expect(moveEntry(one, 30, 'UTC')).toEqual({
    start: '2026-12-15T00:00:00Z',
    end: '2026-12-15T00:15:00Z',
  })
  expect(moveEntry(one, -15, 'UTC')).toEqual({
    start: '2026-12-14T23:15:00Z',
    end: '2026-12-14T23:30:00Z',
  })
})

test('a resize moves only the end, keeps a minimum and stops at midnight (#508)', () => {
  const one = entry('2026-12-14T10:00:00Z', '2026-12-14T11:00:00Z')
  expect(resizeEntry(one, 15, 'UTC')).toEqual({
    start: '2026-12-14T10:00:00Z',
    end: '2026-12-14T11:15:00Z',
  })
  // Shorter than the minimum clamps to one snap step.
  expect(resizeEntry(one, -120, 'UTC')).toEqual({
    start: '2026-12-14T10:00:00Z',
    end: '2026-12-14T10:15:00Z',
  })
  // Nothing to do at the minimum, or with a zero delta.
  expect(resizeEntry(entry('2026-12-14T10:00:00Z', '2026-12-14T10:15:00Z'), -15, 'UTC')).toBeNull()
  expect(resizeEntry(one, 0, 'UTC')).toBeNull()
  // The day's closing midnight is an allowed end.
  const late = entry('2026-12-14T23:30:00Z', '2026-12-14T23:45:00Z')
  expect(resizeEntry(late, 60, 'UTC')).toEqual({
    start: '2026-12-14T23:30:00Z',
    end: '2026-12-15T00:00:00Z',
  })
  expect(resizeEntry(late, 120, 'UTC')).toEqual(resizeEntry(late, 60, 'UTC'))
})

test('both strips of an entry resize, the nearer edge wins when they overlap (#508, #550)', () => {
  const box = { top: 0, bottom: 100 }
  expect(resizeEdge(box, 0)).toBe('start')
  expect(resizeEdge(box, 5)).toBe('start')
  expect(resizeEdge(box, 6)).toBeNull()
  expect(resizeEdge(box, 50)).toBeNull()
  expect(resizeEdge(box, 94)).toBeNull()
  expect(resizeEdge(box, 95)).toBe('end')
  expect(resizeEdge(box, 100)).toBe('end')
  // Outside the entry is not part of it (an unstyled box is all zero).
  expect(resizeEdge(box, -1)).toBeNull()
  expect(resizeEdge(box, 101)).toBeNull()
})

test('overlapping strips pick the nearer edge, an exact tie the end (#550)', () => {
  const short = { top: 0, bottom: 8 }
  expect(resizeEdge(short, 0)).toBe('start')
  expect(resizeEdge(short, 3)).toBe('start')
  expect(resizeEdge(short, 4)).toBe('end')
  expect(resizeEdge(short, 8)).toBe('end')
})

test('a start resize moves only the start, keeps a minimum and stops at the day opening (#550)', () => {
  const one = entry('2026-12-14T10:00:00Z', '2026-12-14T11:00:00Z')
  expect(resizeEntry(one, 15, 'UTC', 'start')).toEqual({
    start: '2026-12-14T10:15:00Z',
    end: '2026-12-14T11:00:00Z',
  })
  // The start stops one snap step before the end.
  expect(resizeEntry(one, 120, 'UTC', 'start')).toEqual({
    start: '2026-12-14T10:45:00Z',
    end: '2026-12-14T11:00:00Z',
  })
  // Nothing to do at the minimum, or with a zero delta.
  expect(
    resizeEntry(entry('2026-12-14T10:00:00Z', '2026-12-14T10:15:00Z'), 15, 'UTC', 'start'),
  ).toBeNull()
  expect(resizeEntry(one, 0, 'UTC', 'start')).toBeNull()
  // The start never crosses back to the previous day: the day's opening
  // midnight is the floor, which is already there.
  const opens = entry('2026-12-14T00:00:00Z', '2026-12-14T01:00:00Z')
  expect(resizeEntry(opens, -60, 'UTC', 'start')).toBeNull()
  // A mid-day start dragged back stops at that midnight too.
  const midday = entry('2026-12-14T10:00:00Z', '2026-12-14T11:00:00Z')
  expect(resizeEntry(midday, -600, 'UTC', 'start')).toEqual({
    start: '2026-12-14T00:00:00Z',
    end: '2026-12-14T11:00:00Z',
  })
})

test('a start resize of an entry below the minimum never lengthens it (#550)', () => {
  const tiny = entry('2026-12-14T10:00:00Z', '2026-12-14T10:10:00Z')
  expect(resizeEntry(tiny, 15, 'UTC', 'start')).toBeNull()
  // Extending it still works, from its own length.
  expect(resizeEntry(tiny, -15, 'UTC', 'start')).toEqual({
    start: '2026-12-14T09:45:00Z',
    end: '2026-12-14T10:10:00Z',
  })
})

test('a start resize follows elapsed time and the real day opening across a clock change (#550)', () => {
  // Berlin springs forward on Sunday March 29th, 2026: that day opens at
  // 23:00Z the evening before, not at a naive midnight.
  const one = entry('2026-03-29T01:00:00Z', '2026-03-29T03:00:00Z')
  expect(resizeEntry(one, -120, 'Europe/Berlin', 'start')).toEqual({
    start: '2026-03-28T23:00:00Z',
    end: '2026-03-29T03:00:00Z',
  })
  // An hour later, the elapsed span moves by exactly an hour.
  expect(resizeEntry(one, 60, 'Europe/Berlin', 'start')).toEqual({
    start: '2026-03-29T02:00:00Z',
    end: '2026-03-29T03:00:00Z',
  })
})

test('shrinking an entry already below the minimum never lengthens it (#513 review)', () => {
  const tiny = entry('2026-12-14T10:00:00Z', '2026-12-14T10:10:00Z')
  expect(resizeEntry(tiny, -15, 'UTC')).toBeNull()
  // Extending it still works, from its own length.
  expect(resizeEntry(tiny, 15, 'UTC')).toEqual({
    start: '2026-12-14T10:00:00Z',
    end: '2026-12-14T10:25:00Z',
  })
})
