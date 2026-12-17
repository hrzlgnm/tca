// Copyright 2026 hrzlgnm
// SPDX-License-Identifier: MIT

// Absences (#128): what the types are called, and how a booked Absence
// reads back. The type list is Clockodo's fixed enum — every type is
// offered, unfiltered: the tracker alone refuses a type the signed-in
// login may not book, and the core maps that refusal to plain words.

import type { AbsenceStatus, AbsenceView } from '../api'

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
