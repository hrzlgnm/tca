// Copyright 2026 hrzlgnm
// SPDX-License-Identifier: MIT

// Absences (#128): what the types are called, and how a booked Absence
// reads back. The type list is Clockodo's fixed enum — every type is
// offered, unfiltered: the tracker alone refuses a type the signed-in
// login may not book, and the core maps that refusal to plain words.

import type { AbsenceStatus, AbsenceView } from '../api'
import { addDays, wallAt, zonedInstant, type IsoDate } from './layout'

/** One Absence type Clockodo offers, with the tracker's meaning kept in
 * its label: the sick-day variants never blur into one another. */
export interface AbsenceTypeInfo {
  type: number
  label: string
  /** The hour-based type (reduction of overtime): booked in hours. */
  hourBased: boolean
  /** A sick note may be recorded for this type (sick day, sick day of a child). */
  sickNote: boolean
}

export const ABSENCE_TYPES: AbsenceTypeInfo[] = [
  { type: 1, label: 'Holiday from quota', hourBased: false, sickNote: false },
  { type: 2, label: 'Special leave', hourBased: false, sickNote: false },
  { type: 3, label: 'Reduction of overtime', hourBased: true, sickNote: false },
  { type: 4, label: 'Sick day', hourBased: false, sickNote: true },
  { type: 5, label: 'Sick day of a child', hourBased: false, sickNote: true },
  { type: 6, label: 'School / further education', hourBased: false, sickNote: false },
  { type: 7, label: 'Maternity protection', hourBased: false, sickNote: false },
  { type: 8, label: 'Home office', hourBased: false, sickNote: false },
  { type: 9, label: 'Work out of office', hourBased: false, sickNote: false },
  { type: 10, label: 'Special leave (unpaid)', hourBased: false, sickNote: false },
  { type: 11, label: 'Sick day (unpaid)', hourBased: false, sickNote: false },
  { type: 12, label: 'Sick day of a child (unpaid)', hourBased: false, sickNote: false },
  { type: 13, label: 'Quarantine', hourBased: false, sickNote: false },
  { type: 14, label: 'Military / alternative service', hourBased: false, sickNote: false },
  { type: 15, label: 'Sick day (sickness benefit)', hourBased: false, sickNote: false },
]

export const absenceTypeInfo = (type: number): AbsenceTypeInfo =>
  ABSENCE_TYPES.find((one) => one.type === type) ?? {
    type,
    label: 'Absence',
    hourBased: false,
    sickNote: false,
  }

export const absenceTypeLabel = (type: number): string => absenceTypeInfo(type).label

/** How an Absence's status reads: an enquired Absence is pending, never
 * settled leave (#128). */
export function absenceStatusText(status: AbsenceStatus): string {
  switch (status) {
    case 'enquired':
      return 'enquired — awaiting approval'
    case 'approved':
      return 'approved'
    case 'declined':
      return 'declined'
    case 'approvalCancelled':
      return 'approval cancelled'
    case 'cancelled':
      return 'cancelled'
  }
}

/** The toast after booking an Absence: its type and the status
 * Clockodo actually assigned it. */
export function bookedAbsenceText(absence: AbsenceView): string {
  return `Booked ${absenceTypeLabel(absence.absenceType)} · ${absenceStatusText(absence.status)}`
}

/** Whether an Absence is the hour-based overtime reduction: its hours
 * cover no part of the day at a known time. */
export const absenceIsHourBased = (absence: AbsenceView): boolean =>
  absenceTypeInfo(absence.absenceType).hourBased || absence.countHours != null

/** Whether this Absence takes its days out of the untracked/planned
 * story (#128): an enquired or approved day Absence does; a declined
 * or cancelled request is no longer an Absence. */
export const absenceCovers = (absence: AbsenceView): boolean =>
  (absence.status === 'enquired' || absence.status === 'approved') && !absenceIsHourBased(absence)

/** The sick-day family (sick day, of a child, unpaid variants, sickness
 * benefit): drawn in the danger tone, so it never passes for leave or for
 * a Calendar Event. */
export const absenceIsSick = (type: number): boolean => [4, 5, 11, 12, 15].includes(type)

/** Types that mean the day is not worked: every Absence but home office
 * and work out of office, which are recorded on days the user does work. */
export const absenceBlocksWork = (absence: AbsenceView): boolean =>
  absence.absenceType !== 8 && absence.absenceType !== 9

/** The Absence statuses that still count as an Absence: a declined or
 * cancelled request is not one. */
const standing = (absence: AbsenceView): boolean =>
  absence.status === 'enquired' || absence.status === 'approved'

/** The Absences that stand in the way of working: the non-working ones,
 * except the hour-based overtime reduction, whose hours cover no part of
 * the day at a known time. */
const workBlocking = (absences: AbsenceView[]): AbsenceView[] =>
  absences.filter(
    (absence) => standing(absence) && absenceBlocksWork(absence) && !absenceIsHourBased(absence),
  )

/** The Absence blocking a work booking `start..end` (RFC 3339 instants),
 * if any: an enquired or approved non-working Absence overlapping it.
 * A half day covers its day's first half, as it already does for
 * untracked time; a declined or cancelled request blocks nothing. */
export function blockingAbsence(
  absences: AbsenceView[],
  start: string,
  end: string,
  zone: string,
): AbsenceView | null {
  const from = Date.parse(start)
  const to = Date.parse(end)
  if (!(to > from)) return null
  const covering = workBlocking(absences)
  if (!covering.length) return null
  const at = (ms: number) => new Date(ms).toISOString().replace(/\.000Z$/, 'Z')
  const firstDay = wallAt(at(from), zone).slice(0, 10)
  const lastDay = wallAt(at(to - 1), zone).slice(0, 10)
  for (let day = firstDay; day <= lastDay; day = addDays(day, 1)) {
    const dayStart = Date.parse(zonedInstant(`${day}T00:00`, zone))
    const dayEnd = Date.parse(zonedInstant(`${addDays(day, 1)}T00:00`, zone))
    const hit = covering.find((absence) => {
      if (absence.startDate > day || day > absence.endDate) return false
      // A half day ends at wall noon, not at half the elapsed day: on a
      // DST change those differ by an hour.
      const blockedEnd = absence.halfDay ? Date.parse(zonedInstant(`${day}T12:00`, zone)) : dayEnd
      return from < blockedEnd && to > dayStart
    })
    if (hit) return hit
  }
  return null
}

/** One shown day a non-working Absence blocks for work booking, in hours
 * of that day: the whole day, or the first half of a half day. */
export interface BlockedSpan {
  day: number
  start: number
  end: number
  absence: AbsenceView
}

/** Each shown day blocked by an enquired or approved non-working Absence
 * (#128): the lane refuses booking there and shows a not-allowed cursor. */
export function blockedSpans(absences: AbsenceView[], days: IsoDate[]): BlockedSpan[] {
  const blocking = workBlocking(absences)
  const spans: BlockedSpan[] = []
  days.forEach((day, index) => {
    for (const absence of blocking) {
      if (absence.startDate <= day && day <= absence.endDate) {
        spans.push({ day: index, start: 0, end: absence.halfDay ? 12 : 24, absence })
      }
    }
  })
  return spans
}

/** A plain calendar date as shown (`21 Dec 2026`): read at UTC noon so
 * the Display zone can never shift it by a day (#128). */
export const absenceDateText = (iso: string): string =>
  new Intl.DateTimeFormat(undefined, {
    day: 'numeric',
    month: 'short',
    year: 'numeric',
    timeZone: 'UTC',
  }).format(new Date(`${iso}T12:00:00Z`))

/** An Absence's span as shown: one date, or the two it runs between. */
export const absenceSpanText = (absence: AbsenceView): string =>
  absence.startDate === absence.endDate
    ? absenceDateText(absence.startDate)
    : `${absenceDateText(absence.startDate)} to ${absenceDateText(absence.endDate)}`
