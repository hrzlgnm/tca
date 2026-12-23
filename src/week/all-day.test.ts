// Copyright 2026 hrzlgnm
// SPDX-License-Identifier: MIT

import { expect, test } from 'vitest'
import type { AbsenceView, OccurrenceView } from '../contract'
import { weekDays } from '../shared/layout'
import { placeAllDay } from './all-day'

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
