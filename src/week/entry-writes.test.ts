// Copyright 2026 hrzlgnm
// SPDX-License-Identifier: MIT

import { describe, expect, it } from 'vitest'
import type { Booked, Booking, TimeEntryView } from '../contract'
import { createEntryWrites } from './entry-writes'
import type { RequestedEntry } from './track'

const entry = (overrides: Partial<TimeEntryView> = {}): TimeEntryView => ({
  id: 1,
  start: '2026-12-14T08:00:00Z',
  end: '2026-12-14T09:00:00Z',
  customer: 'Acme',
  project: 'Website',
  service: 'Design',
  text: 'Mockups',
  billable: true,
  clipped: false,
  customerId: 1,
  projectId: 10,
  subprojectId: null,
  serviceId: 5,
  ...overrides,
})

/** The fields a booking of `entry`'s span and choice asks for. */
const requested = (overrides: Partial<TimeEntryView> = {}): RequestedEntry => {
  const { id: _id, clipped: _clipped, ...fields } = entry(overrides)
  return fields
}

const booking = (fields: RequestedEntry): Booking => ({
  category: null,
  choice: {
    customerId: fields.customerId!,
    projectId: fields.projectId,
    subprojectId: fields.subprojectId,
    serviceId: fields.serviceId!,
    billable: fields.billable,
  },
  start: fields.start,
  end: fields.end,
  text: fields.text ?? '',
  zone: 'UTC',
})

/** A fake `bookTracking` whose answers the test hands out. */
function fakeCore() {
  const books: {
    booking: Booking
    answer: (entry: TimeEntryView) => Promise<void>
    refuse: (error: unknown) => Promise<void>
  }[] = []
  return {
    books,
    bookTracking(booking: Booking) {
      return new Promise<Booked>((resolve, reject) => {
        books.push({
          booking,
          answer: async (entry) => {
            resolve({ entry })
            await Promise.resolve()
          },
          refuse: async (error) => {
            reject(error)
            await Promise.resolve()
          },
        })
      })
    },
  }
}

const ids = (entries: readonly TimeEntryView[]) => entries.map((one) => one.id)

describe('entry writes', () => {
  it('draws a booking at once under a negative key, and its answer replaces it', () => {
    const writes = createEntryWrites(fakeCore())
    const key = writes.project(requested({ start: '2026-12-14T10:00:00Z' }))
    expect(key).toBeLessThan(0)
    expect(ids(writes.snapshot().shown)).toEqual([key])
    expect(writes.snapshot().projectedIds.has(key)).toBe(true)
    writes.booked(entry({ id: 7, start: '2026-12-14T10:00:00Z' }), key)
    expect(ids(writes.snapshot().shown)).toEqual([7])
    expect(writes.snapshot().projectedIds.size).toBe(0)
  })

  it('settles a projection exactly once', () => {
    const writes = createEntryWrites(fakeCore())
    const first = writes.project(requested())
    const second = writes.project(requested())
    writes.settle(first)
    writes.settle(first)
    expect(ids(writes.snapshot().shown)).toEqual([second])
  })

  describe('confirmation race', () => {
    it('draws a booking once when a range read lists it before its answer', () => {
      const writes = createEntryWrites(fakeCore())
      const key = writes.project(requested())
      writes.load([entry({ id: 7 })])
      expect(ids(writes.snapshot().shown)).toEqual([7])
      // The answer still settles it by its key.
      writes.booked(entry({ id: 7 }), key)
      expect(ids(writes.snapshot().shown)).toEqual([7])
    })

    it('does not take another booking’s answer as this one’s confirmation', () => {
      const writes = createEntryWrites(fakeCore())
      const mine = writes.project(requested())
      const theirs = writes.project(requested())
      writes.booked(entry({ id: 7 }), theirs)
      // Same span and choice, but entry 7 is the other booking's.
      expect(ids(writes.snapshot().shown)).toEqual([7, mine])
    })

    it('lets one range entry confirm only one of two identical bookings', () => {
      const writes = createEntryWrites(fakeCore())
      writes.project(requested())
      writes.project(requested())
      writes.load([entry({ id: 7 })])
      const { shown, projectedIds } = writes.snapshot()
      expect(projectedIds.size).toBe(1)
      expect(ids(shown)).toEqual([7, ...projectedIds])
    })

    it('lets two range entries confirm both identical bookings', () => {
      const writes = createEntryWrites(fakeCore())
      writes.project(requested())
      writes.project(requested())
      writes.load([entry({ id: 7 }), entry({ id: 8 })])
      expect(ids(writes.snapshot().shown)).toEqual([7, 8])
      expect(writes.snapshot().projectedIds.size).toBe(0)
    })

    it('lets an entry confirm only a booking that did not know of it', () => {
      const writes = createEntryWrites(fakeCore())
      writes.project(requested())
      writes.load([entry({ id: 7 })])
      // Entry 7 can confirm only the older booking: the newer knew of it.
      writes.project(requested())
      writes.load([entry({ id: 8 }), entry({ id: 7 })])
      expect(ids(writes.snapshot().shown)).toEqual([8, 7])
      expect(writes.snapshot().projectedIds.size).toBe(0)
    })
  })

  describe('overlap race', () => {
    it('keeps an allowed overlapping booking visible beside the entry it repeats', () => {
      const writes = createEntryWrites(fakeCore())
      writes.load([entry({ id: 3 })])
      const key = writes.project(requested())
      // A reload still lists only the entry from before the booking.
      writes.load([entry({ id: 3 })])
      expect(ids(writes.snapshot().shown)).toEqual([3, key])
      expect(ids(writes.snapshot().advisory)).toEqual([3, key])
    })
  })

  describe('deletion race', () => {
    it('hides an entry being deleted from the lane, but keeps it covering its span', () => {
      const writes = createEntryWrites(fakeCore())
      writes.load([entry({ id: 3 })])
      writes.deleting(3)
      expect(ids(writes.snapshot().shown)).toEqual([])
      expect(ids(writes.snapshot().confirmed)).toEqual([])
      expect(ids(writes.snapshot().advisory)).toEqual([3])
    })

    it('does not take an entry being deleted as a booking’s confirmation', () => {
      const writes = createEntryWrites(fakeCore())
      const key = writes.project(requested())
      writes.load([entry({ id: 3 })])
      writes.deleting(3)
      expect(ids(writes.snapshot().shown)).toEqual([key])
    })

    it('drops the entry once its deletion lands, and shows it again when it fails', () => {
      const writes = createEntryWrites(fakeCore())
      writes.load([entry({ id: 3 }), entry({ id: 4, start: '2026-12-14T10:00:00Z' })])
      writes.deleting(3)
      writes.deleting(4)
      writes.deleted(3)
      writes.failed({ kind: 'deletion', entryId: 4 })
      expect(ids(writes.snapshot().entries)).toEqual([4])
      expect(ids(writes.snapshot().shown)).toEqual([4])
    })
  })

  it('settles only the failed booking', () => {
    const writes = createEntryWrites(fakeCore())
    const failed = writes.project(requested())
    const other = writes.project(requested({ start: '2026-12-14T10:00:00Z' }))
    writes.failed({ kind: 'booking', key: failed })
    writes.failed(null)
    expect(ids(writes.snapshot().shown)).toEqual([other])
  })

  describe('copy', () => {
    it('projects the copy while the core books it, then shows the answer', async () => {
      const core = fakeCore()
      const writes = createEntryWrites(core)
      writes.load([entry({ id: 3 })])
      const fields = requested({ start: '2026-12-15T08:00:00Z', end: '2026-12-15T09:00:00Z' })
      const copying = writes.copy(fields, booking(fields))
      expect(core.books[0].booking.start).toBe('2026-12-15T08:00:00Z')
      expect(writes.snapshot().projectedIds.size).toBe(1)
      await core.books[0].answer(entry({ id: 8, start: fields.start, end: fields.end }))
      await expect(copying).resolves.toMatchObject({ entry: { id: 8 } })
      expect(ids(writes.snapshot().shown)).toEqual([3, 8])
      expect(writes.snapshot().projectedIds.size).toBe(0)
    })

    it('drops the projection when the core refuses, and passes the refusal on', async () => {
      const core = fakeCore()
      const writes = createEntryWrites(core)
      const fields = requested()
      const copying = writes.copy(fields, booking(fields))
      const refused = expect(copying).rejects.toThrow('locked')
      await core.books[0].refuse(new Error('locked'))
      await refused
      expect(writes.snapshot().shown).toEqual([])
    })
  })

  it('patches, replaces and removes entries without confirming any projection', () => {
    const writes = createEntryWrites(fakeCore())
    writes.load([entry({ id: 3 })])
    writes.patch(3, { start: '2026-12-14T07:00:00Z' })
    expect(writes.snapshot().entries[0].start).toBe('2026-12-14T07:00:00Z')
    writes.replace(3, entry({ id: 3, text: 'Answered' }))
    expect(writes.snapshot().entries[0]).toMatchObject({ start: entry().start, text: 'Answered' })
    writes.remove(3)
    expect(writes.snapshot().entries).toEqual([])
  })

  it('replaces an answered entry in its place, never bringing back one a reload dropped', () => {
    const writes = createEntryWrites(fakeCore())
    writes.load([entry({ id: 3 }), entry({ id: 4 })])
    writes.replace(3, entry({ id: 5, text: 'Answered' }))
    expect(writes.snapshot().entries.map((one) => one.id)).toEqual([5, 4])
    writes.load([entry({ id: 4 })])
    writes.replace(5, entry({ id: 5 }))
    expect(writes.snapshot().entries.map((one) => one.id)).toEqual([4])
  })

  it('tells listeners of every change until unsubscribed', () => {
    const writes = createEntryWrites(fakeCore())
    const seen: number[] = []
    const stop = writes.onChange((snapshot) => seen.push(snapshot.shown.length))
    writes.project(requested())
    stop()
    writes.load([])
    expect(seen).toEqual([1])
  })
})
