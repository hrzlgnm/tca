// Copyright 2026 hrzlgnm
// SPDX-License-Identifier: MIT

import { createSubscribers } from '../shared/subscribers'
import type { OccurrenceDetail, OccurrenceId } from '../contract'

/** Why the newest detail read failed, and whether it was the read an open
 * started or a later refresh. */
export interface DetailFailure {
  error: unknown
  during: 'open' | 'refresh'
}

export interface DetailSnapshot {
  /** Bumped by every open and close: the popover generation. A caller that
   * awaits something compares it to tell whether its popover is still the
   * one shown. */
  session: number
  /** The Occurrence open, or null when none is (closed, or a new Event). */
  id: OccurrenceId | null
  /** The newest detail applied for it, and the zone that read used: a
   * later read in another zone does not relabel it until it lands. */
  detail: OccurrenceDetail | null
  zone: string | null
  /** Set when the newest read failed and nothing newer is applied. */
  failure: DetailFailure | null
}

export interface DetailReader {
  /** Opens an Occurrence and reads its detail. Resolves once the read has
   * settled, whether or not its answer was applied. */
  open(id: OccurrenceId, zone: string): Promise<void>
  /** Re-reads the open Occurrence's detail; nothing when none is open. */
  refresh(zone: string): Promise<void>
  /** Holds the next open for a caller that must look its Occurrence up
   * first: the check it returns turns false once another `reserve` or
   * `open` came after it. A close leaves it standing. */
  reserve(): () => boolean
  /** Leaves the open Occurrence: every pending read is dropped. */
  close(): void
  snapshot(): DetailSnapshot
  /** Calls `listener` after every change of the snapshot. Returns the
   * unsubscribe. */
  onChange(listener: (snapshot: DetailSnapshot) => void): () => void
}

/**
 * The open popover's detail reads. Each open and close is a new session: a
 * read answering an older one, even of the same Occurrence, is dropped.
 * Within a session every read takes a token: a slow read overtaken by a
 * newer *applied* one is dropped, but a newer read that failed does not
 * throw away an older success, and only the newest read reports a failure.
 */
export function createDetailReader(deps: {
  getOccurrence: (id: OccurrenceId, zone: string) => Promise<OccurrenceDetail>
}): DetailReader {
  let state: DetailSnapshot = { session: 0, id: null, detail: null, zone: null, failure: null }
  let reads = 0
  let applied = 0
  /** Bumped by every open and reservation: a lookup a newer one overtook
   * stops instead of replacing it. */
  let openRequests = 0
  const subscribers = createSubscribers<DetailSnapshot>()

  const change = (next: Partial<DetailSnapshot>) => {
    state = { ...state, ...next }
    subscribers.notify(state)
  }

  async function read(zone: string, during: DetailFailure['during']) {
    const { session, id } = state
    if (!id) return
    const token = ++reads
    let detail: OccurrenceDetail
    try {
      detail = await deps.getOccurrence(id, zone)
    } catch (error) {
      if (session !== state.session || token !== reads) return
      change({ failure: { error, during } })
      return
    }
    // Outside the try: a listener's error is its own, not a failed read.
    if (session !== state.session || token <= applied) return
    applied = token
    change({ detail, zone, failure: null })
  }

  return {
    open(id, zone) {
      openRequests++
      change({ session: state.session + 1, id, detail: null, zone: null, failure: null })
      return read(zone, 'open')
    },
    refresh: (zone) => read(zone, 'refresh'),
    reserve() {
      const mine = ++openRequests
      return () => mine === openRequests
    },
    close() {
      change({ session: state.session + 1, id: null, detail: null, zone: null, failure: null })
    },
    snapshot: () => state,
    onChange: subscribers.onChange,
  }
}
