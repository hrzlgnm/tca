// Copyright 2026 hrzlgnm
// SPDX-License-Identifier: MIT

import { describe, expect, it } from 'vitest'
import type { Choice, Pickers, TimeEntryView } from '../contract'
import {
  allowedServices,
  bookedText,
  coveredEntries,
  createChoiceCache,
  entryReadOnlyReason,
  entryReadOnlyText,
  overlapText,
  singletonService,
  stepsFor,
  usableChoice,
} from './track'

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
  clipped: false,
  customerId: 1,
  projectId: 10,
  subprojectId: null,
  serviceId: 5,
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

describe('the singleton service (#127)', () => {
  const choice = (partial: Partial<Choice>): Choice => ({
    customerId: 1,
    projectId: 10,
    subprojectId: null,
    serviceId: 5,
    billable: true,
    ...partial,
  })

  it('preselects the only service a project-level assignment leaves', () => {
    expect(singletonService(pickers, 1, 10, null)?.id).toBe(5)
  })

  it('preselects the only service a subproject assignment leaves over a customer with several', () => {
    expect(singletonService(pickers, 1, 11, 100)?.id).toBe(6)
  })

  it('preselects nothing while several services are available', () => {
    expect(singletonService(pickers, 1, 11, null)).toBeNull()
    expect(singletonService(pickers, 2, 20, null)).toBeNull()
  })

  it('preselects nothing when the winning assignment leaves no available service', () => {
    const narrowed: Pickers = {
      ...pickers,
      customers: pickers.customers.map((one) => ({ ...one, serviceAssignments: [99] })),
    }
    expect(allowedServices(narrowed, 1, 11, null)).toEqual([])
    expect(singletonService(narrowed, 1, 11, null)).toBeNull()
  })

  it('preselects a service a project assignment names although its customer does not list it', () => {
    // Override, not intersection: project 20's customer assigns nothing, so
    // give the project an assignment outside any customer list.
    const widened: Pickers = {
      ...pickers,
      projects: pickers.projects.map((one) =>
        one.id === 20 ? { ...one, serviceAssignments: [7] } : one,
      ),
    }
    expect(singletonService(widened, 2, 20, null)?.id).toBe(7)
  })

  it('preselects the only active service when no level restricts anything', () => {
    const oneService: Pickers = { ...pickers, services: [{ id: 7, name: 'Support' }] }
    expect(singletonService(oneService, 2, 20, null)?.id).toBe(7)
  })

  it('does not count a service the pickers no longer list towards the one', () => {
    // Inactive/inaccessible services are absent from the picker lists, so an
    // assignment naming one plus a real service still leaves a singleton.
    const stale: Pickers = {
      ...pickers,
      projects: pickers.projects.map((one) =>
        one.id === 10 ? { ...one, serviceAssignments: [99, 5] } : one,
      ),
    }
    expect(singletonService(stale, 1, 10, null)?.id).toBe(5)
  })

  it('keeps a remembered service while it is still available', () => {
    expect(usableChoice(pickers, choice({}))).toEqual({
      customerId: 1,
      projectId: 10,
      subprojectId: null,
      serviceId: 5,
    })
  })

  it('drops a remembered service deselected since, keeping the levels above it', () => {
    // Project 10 now only allows service 6; the mapping booked 5.
    const narrowed: Pickers = {
      ...pickers,
      projects: pickers.projects.map((one) =>
        one.id === 10 ? { ...one, serviceAssignments: [6] } : one,
      ),
    }
    expect(usableChoice(narrowed, choice({}))).toEqual({
      customerId: 1,
      projectId: 10,
      subprojectId: null,
    })
    // …and the one remaining service is then the singleton to preselect.
    expect(singletonService(narrowed, 1, 10, null)?.id).toBe(6)
  })

  it('drops everything below a customer or project the pickers no longer list', () => {
    expect(usableChoice(pickers, choice({ customerId: 99 }))).toEqual({})
    expect(usableChoice(pickers, choice({ projectId: 20 }))).toEqual({ customerId: 1 })
    expect(
      usableChoice(pickers, choice({ projectId: 11, subprojectId: 100, serviceId: 6 })),
    ).toEqual({
      customerId: 1,
      projectId: 11,
      subprojectId: 100,
      serviceId: 6,
    })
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

describe('covered entries (#616)', () => {
  const at = (id: number, start: string, end: string, service = 'Meetings'): TimeEntryView => ({
    ...entry(start, end, 'tca', service),
    id,
  })
  const lane = [
    at(3, '2026-12-14T08:30:00Z', '2026-12-14T08:45:00Z'),
    at(1, '2026-12-14T08:00:00Z', '2026-12-14T08:15:00Z'),
    at(2, '2026-12-14T08:00:00Z', '2026-12-14T08:10:00Z', 'Development'),
    at(4, '2026-12-14T09:30:00Z', '2026-12-14T10:30:00Z'),
    at(5, '2026-12-14T07:00:00Z', '2026-12-14T08:00:00Z'),
    at(6, '2026-12-14T10:00:00Z', '2026-12-14T11:00:00Z'),
    at(-1, '2026-12-14T08:15:00Z', '2026-12-14T08:30:00Z'),
  ]

  it('takes every strictly smaller entry fully inside the span, in lane order', () => {
    const covered = coveredEntries(lane, '2026-12-14T08:00:00Z', '2026-12-14T10:00:00Z')
    expect(covered.map((one) => one.id)).toEqual([1, 2, 3])
  })

  it('ignores partial overlaps, touching edges, equal spans and larger entries', () => {
    // id 4 starts inside but ends outside; id 5 only touches the start edge;
    // id 6 only touches the end edge.
    expect(
      coveredEntries(lane, '2026-12-14T08:00:00Z', '2026-12-14T09:00:00Z').map((one) => one.id),
    ).toEqual([1, 2, 3])
    // An equal span is a duplicate, not eaten.
    expect(
      coveredEntries(lane, '2026-12-14T08:00:00Z', '2026-12-14T08:15:00Z').map((one) => one.id),
    ).toEqual([2])
    // A larger existing entry containing the span covers nothing.
    expect(coveredEntries(lane, '2026-12-14T09:45:00Z', '2026-12-14T10:15:00Z')).toEqual([])
  })

  it('never offers the excluded entry or a pending projection', () => {
    const covered = coveredEntries(lane, '2026-12-14T08:00:00Z', '2026-12-14T10:00:00Z', 1)
    expect(covered.map((one) => one.id)).toEqual([2, 3])
  })

  it('says why a lane entry is read-only, so the dialog never offers it (#616)', () => {
    const plain = at(1, '2026-12-14T08:00:00Z', '2026-12-14T08:15:00Z')
    const ctx = { zone: 'UTC', needsLogin: false, editLock: null }
    const why = (...args: Parameters<typeof entryReadOnlyReason>) => {
      const reason = entryReadOnlyReason(...args)
      return reason && entryReadOnlyText(reason)
    }
    expect(entryReadOnlyReason(plain, ctx)).toBeNull()
    expect(why(plain, { ...ctx, projectedIds: new Set([1]) })).toContain('still being booked')
    expect(why({ ...plain, clipped: true }, ctx)).toContain('extends beyond')
    expect(why({ ...plain, end: '2026-12-15T08:15:00Z' }, ctx)).toContain('Multi-day')
    expect(why(plain, { ...ctx, needsLogin: true })).toContain('needs login')
    expect(why(plain, { ...ctx, editLock: '2026-12-15' })).toContain('edit lock')
  })

  it('reports deleted covered entries in the booked toast', () => {
    const stored = entry('2026-12-14T08:00:00Z', '2026-12-14T10:00:00Z', 'tca', 'Development')
    expect(bookedText(stored, 'Booked', 1)).toBe(
      'Booked 2h · tca · Development · billable · Deleted 1 covered entry',
    )
    expect(bookedText(stored, 'Updated', 2)).toBe(
      'Updated 2h · tca · Development · billable · Deleted 2 covered entries',
    )
    expect(bookedText(stored, 'Booked', 0)).toBe('Booked 2h · tca · Development · billable')
  })
})

describe('the booked toast', () => {
  it('says what Clockodo stored, billable as it decided', () => {
    const stored = entry('2026-12-14T08:00:00Z', '2026-12-14T09:00:00Z', 'tca', 'Development')
    expect(bookedText(stored)).toBe('Booked 1h · tca · Development · billable')
    expect(bookedText({ ...stored, billable: false })).toBe(
      'Booked 1h · tca · Development · not billable',
    )
  })

  it('says "Updated" after an edit or a move, never "Booked"', () => {
    const stored = entry('2026-12-14T08:00:00Z', '2026-12-14T09:00:00Z', 'tca', 'Development')
    expect(bookedText(stored, 'Updated')).toBe('Updated 1h · tca · Development · billable')
  })
})

describe('the choice cache (#243)', () => {
  it('shares one read per list and reuses its answer', async () => {
    let reads = 0
    let resolve!: (value: Pickers) => void
    const cache = createChoiceCache({
      pickers: () => {
        reads++
        return new Promise<Pickers>((done) => (resolve = done))
      },
      preferences: () => Promise.resolve([]),
    })
    const first = cache.readPickers('booking')
    const second = cache.readPickers('booking')
    expect(reads).toBe(1)
    resolve(pickers)
    await expect(first).resolves.toBe(pickers)
    await expect(second).resolves.toBe(pickers)
    // A warm answer reads nothing more.
    await expect(cache.readPickers('booking')).resolves.toBe(pickers)
    expect(reads).toBe(1)
    // Editing and booking cache separately.
    void cache.readPickers('full')
    expect(reads).toBe(2)
  })

  it('re-reads after a rejection from a replaced generation', async () => {
    const reads: { resolve: (value: Pickers) => void; reject: (err: unknown) => void }[] = []
    const cache = createChoiceCache({
      pickers: () => new Promise<Pickers>((resolve, reject) => reads.push({ resolve, reject })),
      preferences: () => Promise.resolve([]),
    })
    const read = cache.readPickers('booking')
    cache.invalidate()
    reads[0].reject(new Error('old login'))
    // The discarded failure starts a current read instead of resolving null.
    await new Promise((resolve) => setTimeout(resolve))
    expect(reads).toHaveLength(2)
    reads[1].resolve(pickers)
    await expect(read).resolves.toBe(pickers)
  })

  it('reports the replacement read’s failure', async () => {
    const reads: { resolve: (value: Pickers) => void; reject: (err: unknown) => void }[] = []
    const cache = createChoiceCache({
      pickers: () => new Promise<Pickers>((resolve, reject) => reads.push({ resolve, reject })),
      preferences: () => Promise.resolve([]),
    })
    const read = cache.readPickers('booking')
    cache.invalidate()
    reads[0].resolve(pickers)
    await new Promise((resolve) => setTimeout(resolve))
    expect(reads).toHaveLength(2)
    reads[1].reject(new Error('current boom'))
    await expect(read).rejects.toThrow('current boom')
  })

  it('re-reads instead of returning an answer from a replaced generation', async () => {
    const answers: ((value: Pickers) => void)[] = []
    const cache = createChoiceCache({
      pickers: () => new Promise<Pickers>((resolve) => answers.push(resolve)),
      preferences: () => Promise.resolve([]),
    })
    const first = cache.readPickers('booking')
    cache.invalidate()
    const second = cache.readPickers('booking')
    expect(answers).toHaveLength(2)
    answers[1](pickers)
    await expect(second).resolves.toBe(pickers)
    // The old answer is dropped and joins the current one, reading no more.
    answers[0](pickers)
    await expect(first).resolves.toBe(pickers)
    expect(answers).toHaveLength(2)
  })

  it('still reports the current generation’s failure', async () => {
    const cache = createChoiceCache({
      pickers: () => Promise.reject(new Error('boom')),
      preferences: () => Promise.resolve([]),
    })
    await expect(cache.readPickers('booking')).rejects.toThrow('boom')
  })
})
