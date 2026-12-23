// Copyright 2026 hrzlgnm
// SPDX-License-Identifier: MIT

// The lane's Time entries and the writes Clockodo is still processing
// (#221): a booking is drawn as a temporary entry under its operation's own
// negative key, a deletion hides the entry. Both settle by identity, exactly
// once. Plain TS, no Svelte: WeekView mirrors `snapshot()` through
// `onChange`.

import { createSubscribers } from '../shared/subscribers'
import type { Booked, Booking, TimeEntryView } from '../contract'
import type { PendingFailure, RequestedEntry } from './track'

export interface EntryWritesSnapshot {
  /** The entries Clockodo listed, patched by the answers since. */
  entries: TimeEntryView[]
  /** What the lane draws: the confirmed entries and pending projections. */
  shown: TimeEntryView[]
  /** Entries for offers and advisories (#241 review): a deletion still in
   * flight keeps covering its span, so replacement work is offered only
   * from confirmed absence. */
  advisory: TimeEntryView[]
  /** The keys of the projections still drawn. */
  projectedIds: ReadonlySet<number>
  /** Entry ids whose deletion Clockodo has not answered yet (#616): an
   * entry already being deleted is never offered again. */
  deletingIds: ReadonlySet<number>
}

export interface EntryWrites {
  /** Replaces the entries with a range read's (or a cached paint's). */
  load(entries: TimeEntryView[]): void
  /** Puts an update's answer in place of entry `id`, if the lane still
   * holds it. It confirms no booking: that is `booked`'s. */
  replace(id: number, entry: TimeEntryView): void
  /** Draws fields on an entry ahead of the write that sets them. */
  patch(id: number, fields: Partial<TimeEntryView>): void
  /** Drops an entry another dialog removed. */
  remove(id: number): void
  /** Projects a booking Clockodo is still processing; returns its key,
   * which `booked`, `settle` or `failed` settles. */
  project(fields: RequestedEntry): number
  /** Drops a projection by its key; nothing for `null` or a settled key. */
  settle(key: number | null): void
  /** A booking's answer: settles its projection and confirms the entry it
   * named, which nothing else may confirm (#241 review). */
  booked(entry: TimeEntryView, key: number | null): void
  /** Hides an entry at once while Clockodo deletes it. */
  deleting(id: number): void
  /** The deletion landed: the entry is gone for good. */
  deleted(id: number): void
  /** A write failed: only its own projection or deletion settles. */
  failed(failure: PendingFailure): void
  /** Books a copy, projected until the core answers; rejects as the core
   * did, with the projection dropped. */
  copy(fields: RequestedEntry, booking: Booking): Promise<Booked>
  snapshot(): EntryWritesSnapshot
  /** Calls `listener` after every change. Returns the unsubscribe. */
  onChange(listener: (snapshot: EntryWritesSnapshot) => void): () => void
}

export function createEntryWrites(deps: {
  bookTracking: (booking: Booking) => Promise<Booked>
}): EntryWrites {
  let entries: TimeEntryView[] = []
  let projections: TimeEntryView[] = []
  /** Entry ids the lane already held when each booking was projected (#241
   * review): an entry from before is not that booking's confirmation, so an
   * allowed overlapping booking keeps its own projection visible. */
  const known = new Map<number, ReadonlySet<number>>()
  const deletions = new Set<number>()
  /** Entry ids settled by their own booking's answer (#241 review): another
   * operation's landing is not this one's confirmation. */
  const settled = new Set<number>()
  let operationKey = 0
  let state = derive()
  const subscribers = createSubscribers<EntryWritesSnapshot>()

  /** Projections no entry confirms yet: Clockodo's range is authoritative,
   * so a booking it already lists is drawn once, as the real entry. A range
   * entry matches a projection only by its exact span and choice; the answer
   * still settles it by key. An entry another operation landed, or one being
   * deleted, never confirms this one (#241 review). Each entry confirms at
   * most one projection (#524), so two identical bookings stay two until
   * both are listed. The newest projections pick first: they knew of the
   * most entries, so they have the fewest that may confirm them. */
  function derive(): EntryWritesSnapshot {
    const claimedEntryIds = new Set<number>()
    const confirmedProjectionIds = new Set<number>()
    for (const projection of [...projections].reverse()) {
      const before = known.get(projection.id)
      const match = entries.find(
        (entry) =>
          !claimedEntryIds.has(entry.id) &&
          !before?.has(entry.id) &&
          !settled.has(entry.id) &&
          !deletions.has(entry.id) &&
          entry.start === projection.start &&
          entry.end === projection.end &&
          entry.customerId === projection.customerId &&
          entry.projectId === projection.projectId &&
          entry.subprojectId === projection.subprojectId &&
          entry.serviceId === projection.serviceId,
      )
      if (match) {
        claimedEntryIds.add(match.id)
        confirmedProjectionIds.add(projection.id)
      }
    }
    const pending = projections.filter((projection) => !confirmedProjectionIds.has(projection.id))
    const confirmed = entries.filter((entry) => !deletions.has(entry.id))
    return {
      entries,
      shown: [...confirmed, ...pending],
      advisory: [...entries, ...pending],
      projectedIds: new Set(pending.map((one) => one.id)),
      deletingIds: new Set(deletions),
    }
  }

  function changed() {
    state = derive()
    subscribers.notify(state)
  }

  function settle(key: number | null) {
    if (key === null || !known.has(key)) return
    projections = projections.filter((one) => one.id !== key)
    known.delete(key)
    changed()
  }

  function project(fields: RequestedEntry) {
    const key = --operationKey
    projections = [...projections, { ...fields, id: key, clipped: false }]
    known.set(key, new Set(entries.map((one) => one.id)))
    changed()
    return key
  }

  function booked(entry: TimeEntryView, key: number | null) {
    if (key !== null) {
      projections = projections.filter((one) => one.id !== key)
      known.delete(key)
    }
    entries = [...entries.filter((one) => one.id !== entry.id), entry]
    settled.add(entry.id)
    changed()
  }

  return {
    load(next) {
      entries = next
      changed()
    },
    replace(id, entry) {
      entries = entries.map((one) => (one.id === id ? entry : one))
      changed()
    },
    patch(id, fields) {
      entries = entries.map((one) => (one.id === id ? { ...one, ...fields } : one))
      changed()
    },
    remove(id) {
      entries = entries.filter((one) => one.id !== id)
      changed()
    },
    project,
    settle,
    booked,
    deleting(id) {
      deletions.add(id)
      changed()
    },
    deleted(id) {
      deletions.delete(id)
      entries = entries.filter((one) => one.id !== id)
      changed()
    },
    failed(failure) {
      if (failure?.kind === 'booking') settle(failure.key)
      else if (failure?.kind === 'deletion' && deletions.delete(failure.entryId)) changed()
    },
    async copy(fields, booking) {
      const key = project(fields)
      try {
        const result = await deps.bookTracking(booking)
        booked(result.entry, key)
        return result
      } catch (err) {
        settle(key)
        throw err
      }
    },
    snapshot: () => state,
    onChange: subscribers.onChange,
  }
}
