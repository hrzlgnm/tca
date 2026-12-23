// Copyright 2026 hrzlgnm
// SPDX-License-Identifier: MIT

import { expect, test } from 'vitest'
import type { AbsenceView, TimeEntryView } from '../contract'
import { absencesInWeek, datedInWeek, entriesInWeek, timeTrackingRange } from './range'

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

test('a week keeps only its own Nonbusiness days, both ends included', () => {
  const week = [14, 15, 16, 17, 18, 19, 20].map((day) => `2026-12-${day}`)
  const days = ['2026-12-13', '2026-12-14', '2026-12-20', '2026-12-21'].map((date) => ({
    date,
    name: date,
    halfDay: false,
  }))
  expect(datedInWeek(days, week).map((one) => one.date)).toEqual(['2026-12-14', '2026-12-20'])
})

test('a week cut from the month keeps only its own dates’ Target hours', () => {
  const week = [14, 15, 16, 17, 18, 19, 20].map((day) => `2026-12-${day}`)
  const targets = ['2026-12-13', '2026-12-14', '2026-12-20', '2026-12-21'].map((date) => ({
    date,
    ms: 0,
  }))
  const month = { timeEntries: [], absences: [], nonbusinessDays: [], targets }
  const { cut } = timeTrackingRange({ getTimeTrackingRange: async () => month })
  expect(cut(month, week, 'UTC').targets.map((one) => one.date)).toEqual([
    '2026-12-14',
    '2026-12-20',
  ])
})
