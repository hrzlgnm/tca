// Copyright 2026 hrzlgnm
// SPDX-License-Identifier: MIT

// What may be booked into a Time entry, and the booking text an Event
// seeds. Each kind of entry answers for itself whether it is Trackable, so
// another kind can become Trackable later without the track action, the
// tracked marker or the lane learning about it. The rule lives here alone:
// the core books whatever the dialog sends (ADR 0020).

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

/** Clockodo's entry-text limit (`maxLength` of an entry's `text` in its
 * OpenAPI document). */
export const ENTRY_TEXT_LIMIT = 1000

const oneLine = (text: string | null): string => (text ?? '').replace(/\s+/g, ' ').trim()

/** The booking text an Event seeds: Summary and Description on one line,
 * joined by ". " (one space after a Summary that already ends in `.`,
 * `!` or `?`), an empty part skipped, cut to the entry-text limit with an
 * ellipsis. Only a seed: the field stays editable. */
export function seedText(summary: string | null, description: string | null): string {
  const title = oneLine(summary)
  const details = oneLine(description)
  const joined =
    title && details ? `${title}${/[.!?]$/.test(title) ? ' ' : '. '}${details}` : title || details
  const chars = [...joined]
  return chars.length > ENTRY_TEXT_LIMIT
    ? `${chars.slice(0, ENTRY_TEXT_LIMIT - 1).join('')}…`
    : joined
}
