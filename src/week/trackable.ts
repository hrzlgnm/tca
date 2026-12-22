// Copyright 2026 hrzlgnm
// SPDX-License-Identifier: MIT

// Which Occurrences may be booked into a Time entry, and the Category that
// goes along: all that leaves Calendar for Time tracking (ADR 0024). Each
// kind of entry answers for itself whether it is Trackable. The rule lives
// here alone: the core books whatever the dialog sends (ADR 0020).

import type { OccurrenceView } from '../contract'

/** Something tca may book into a Time entry. */
export interface Trackable {
  trackable(): boolean
}

/** A calendar entry: Trackable when its class is public, so a Private or
 * Confidential Event never reaches the Time tracker (ADR 0019). */
export const calendarEntry = (occurrence: Pick<OccurrenceView, 'class'>): Trackable => ({
  trackable: () => occurrence.class === 'public',
})

/** An Occurrence's Leading Category, which its Tracking mapping is kept
 * under: the first in written order (the read already trimmed them and
 * dropped duplicates), or null, when a booking from it keeps no mapping. */
export const leadingCategory = (occurrence: Pick<OccurrenceView, 'categories'>): string | null =>
  occurrence.categories[0] ?? null
