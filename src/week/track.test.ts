// Copyright 2026 hrzlgnm
// SPDX-License-Identifier: MIT

import { describe, expect, it } from 'vitest'
import type { Pickers, TimeEntryView } from '../api'
import { allowedServices, bookedText, overlapText, stepsFor } from './track'

const pickers: Pickers = {
  customers: [
    { id: 1, name: 'Acme', billableDefault: true, serviceAssignments: [5, 6] },
    { id: 2, name: 'Globex', billableDefault: false, serviceAssignments: [] },
  ],
  projects: [
    { id: 10, customerId: 1, name: 'tca', billableDefault: true, serviceAssignments: [5] },
    { id: 11, customerId: 1, name: 'Site', billableDefault: false, serviceAssignments: [] },
    { id: 20, customerId: 2, name: 'Ops', billableDefault: false, serviceAssignments: [] },
  ],
  subprojects: [
    { id: 100, projectId: 11, name: 'Launch', billableDefault: true, serviceAssignments: [6] },
  ],
  services: [
    { id: 5, name: 'Meetings' },
    { id: 6, name: 'Development' },
    { id: 7, name: 'Support' },
  ],
}

const entry = (start: string, end: string, project: string, service: string): TimeEntryView => ({
  id: 1,
  start,
  end,
  customer: 'Acme',
  project,
  service,
  text: null,
  billable: true,
})

describe('the picker', () => {
  it('asks for a subproject only when the project has some', () => {
    expect(stepsFor(pickers, 10)).toEqual(['customer', 'project', 'service'])
    expect(stepsFor(pickers, 11)).toEqual(['customer', 'project', 'subproject', 'service'])
    expect(stepsFor(pickers, null)).toEqual(['customer', 'project', 'service'])
  })

  it('offers the services the most specific level allows', () => {
    const names = (ids: number[]) => ids.join(',')
    // The project narrows its customer's.
    expect(names(allowedServices(pickers, 1, 10, null).map((s) => s.id))).toBe('5')
    // An unrestricted project falls back to its customer's.
    expect(names(allowedServices(pickers, 1, 11, null).map((s) => s.id))).toBe('5,6')
    // The subproject narrows further.
    expect(names(allowedServices(pickers, 1, 11, 100).map((s) => s.id))).toBe('6')
    // Nobody restricts: every service.
    expect(names(allowedServices(pickers, 2, 20, null).map((s) => s.id))).toBe('5,6,7')
  })
})

describe('the overlap warning', () => {
  const lane = [
    entry('2026-12-14T08:00:00Z', '2026-12-14T08:15:00Z', 'tca', 'Meetings'),
    entry('2026-12-14T08:15:00Z', '2026-12-14T09:00:00Z', 'tca', 'Meetings'),
    entry('2026-12-14T10:00:00Z', '2026-12-14T11:00:00Z', 'Site', 'Development'),
  ]

  it('says how much tracked time a booking overlaps, not how many entries', () => {
    expect(overlapText(lane, '2026-12-14T07:30:00Z', '2026-12-14T09:30:00Z')).toBe(
      'Overlaps 1h of tracked time (tca · Meetings)',
    )
    expect(overlapText(lane, '2026-12-14T08:30:00Z', '2026-12-14T10:30:00Z')).toBe(
      'Overlaps 1h of tracked time (tca · Meetings, Site · Development)',
    )
  })

  it('is silent when nothing overlaps, including entries that only touch', () => {
    expect(overlapText(lane, '2026-12-14T09:00:00Z', '2026-12-14T10:00:00Z')).toBeNull()
  })
})

describe('the booked toast', () => {
  it('says what Clockodo stored, billable as it decided', () => {
    const stored = entry('2026-12-14T08:00:00Z', '2026-12-14T09:00:00Z', 'tca', 'Development')
    expect(bookedText({ entry: stored, stoppedClock: false })).toBe(
      'Booked 1h · tca · Development · billable',
    )
    expect(bookedText({ entry: { ...stored, billable: false }, stoppedClock: true })).toBe(
      'Booked 1h · tca · Development · not billable · your running clock was stopped',
    )
  })
})
