// Copyright 2026 hrzlgnm
// SPDX-License-Identifier: MIT

// The Trackable rule (ADR 0020) and the booking text an Event seeds. One
// predicate serves the track action, the tracked marker, the untracked
// hatch and the day totals, so they cannot drift apart. The rule lives
// here alone: the core books whatever Category the dialog sends.

import type { OccurrenceView } from '../api'

type TrackingFacts = Pick<OccurrenceView, 'class' | 'categories'>

/** An Occurrence's Leading Category: the first in written order (the
 * read already trimmed them and dropped duplicates), or null. */
export const leadingCategory = (occurrence: TrackingFacts): string | null =>
  occurrence.categories[0] ?? null

/** Whether an Occurrence may be booked from: public, with a leading
 * Category. A Private or Confidential Event never reaches the Time
 * tracker, and an uncategorised one has no mapping to book by. */
export const trackable = (occurrence: TrackingFacts): boolean =>
  occurrence.class === 'public' && leadingCategory(occurrence) !== null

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
