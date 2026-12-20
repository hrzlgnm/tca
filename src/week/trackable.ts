// Copyright 2026 hrzlgnm
// SPDX-License-Identifier: MIT

// What may be booked into a Time entry. Each kind of entry answers for
// itself, so another kind can become Trackable later without the track
// action, the tracked marker or the lane learning about it.

import type { OccurrenceView } from '../api'

/** Something tca may book into a Time entry. */
export interface Trackable {
  trackable(): boolean
}

/** A calendar entry: Trackable when its class is public, so a Private or
 * Confidential Event never reaches the Time tracker (ADR 0019). */
export const calendarEntry = (occurrence: Pick<OccurrenceView, 'class'>): Trackable => ({
  trackable: () => occurrence.class === 'public',
})
