// Copyright 2026 hrzlgnm
// SPDX-License-Identifier: MIT

// Booking Time entries from Events (#44, decision #18): what the stepper
// offers at each step, and how the overlap warning and the booked toast
// read.

import type { Booked, PickService, Pickers, TimeEntryView } from '../api'
import { duration } from './lane'

export type Step = 'customer' | 'project' | 'subproject' | 'service'

/** The stepper's steps; a subproject only for a project that has some. */
export function stepsFor(pickers: Pickers, projectId: number | null): Step[] {
  const sub = projectId !== null && pickers.subprojects.some((one) => one.projectId === projectId)
  return sub ? ['customer', 'project', 'subproject', 'service'] : ['customer', 'project', 'service']
}

/** The services bookable on a choice: the most specific level that names
 * any decides; when none does, every service. Clockodo still has the last
 * word. */
export function allowedServices(
  pickers: Pickers,
  customerId: number,
  projectId: number | null,
  subprojectId: number | null,
): PickService[] {
  const levels = [
    pickers.subprojects.find((one) => one.id === subprojectId),
    pickers.projects.find((one) => one.id === projectId),
    pickers.customers.find((one) => one.id === customerId),
  ]
  const allowed = levels.find((level) => level?.serviceAssignments.length)?.serviceAssignments
  return allowed ? pickers.services.filter((one) => allowed.includes(one.id)) : pickers.services
}

const label = (entry: TimeEntryView) =>
  [entry.project ?? entry.customer, entry.service].filter(Boolean).join(' · ')

/** The amber warning for a booking over already tracked time, phrased as
 * time, not entry count (decision #18); `null` when nothing overlaps. */
export function overlapText(entries: TimeEntryView[], start: string, end: string): string | null {
  const [from, to] = [Date.parse(start), Date.parse(end)]
  const spans: [number, number][] = []
  const labels: string[] = []
  for (const entry of entries) {
    const span: [number, number] = [
      Math.max(from, Date.parse(entry.start)),
      Math.min(to, Date.parse(entry.end)),
    ]
    if (span[0] >= span[1]) continue
    spans.push(span)
    if (!labels.includes(label(entry))) labels.push(label(entry))
  }
  if (!spans.length) return null
  // Overlapping entries count once.
  spans.sort((a, b) => a[0] - b[0])
  let ms = 0
  let reach = -Infinity
  for (const [start, end] of spans) {
    ms += Math.max(0, end - Math.max(start, reach))
    reach = Math.max(reach, end)
  }
  return `Overlaps ${duration(ms)} of tracked time (${labels.join(', ')})`
}

/** The toast after a booking: what Clockodo actually stored. */
export function bookedText(booked: Pick<Booked, 'entry' | 'stoppedClock'>): string {
  const { entry } = booked
  const ms = Date.parse(entry.end) - Date.parse(entry.start)
  return [
    `Booked ${duration(ms)}`,
    label(entry),
    entry.billable ? 'billable' : 'not billable',
    ...(booked.stoppedClock ? ['your running clock was stopped'] : []),
  ].join(' · ')
}
