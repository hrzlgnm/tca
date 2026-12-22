# No stored Occurrence → Time entry link: the tracked marker is derived from the lane

Booking a Time entry from an Event used to store a link between the Occurrence and the entry it created. The link was local bookkeeping only — Clockodo has no such relation — and it existed for three effects: the ✓ on the Event card, `c` opening the already booked entry, and refusing to book the same Occurrence twice. It also tied Time tracking data to Calendar identity: removing a Calendar deleted the links, changing a Series' recurrence identity broke them, and every calendar range read had to join Time tracking data just to draw the marker.

The link is therefore **not stored**. The tracked marker is derived from what the lane already shows: an Event is tracked when its span is fully covered by the cached Time entries. The ✓ and the booking offer both read that one rule, so they cannot drift apart: a covered Event offers no booking.

**Amended:** `c` no longer opens the covering entry. It is only an aid to create a booking from an Event, such as an invitation shared over the Calendar; a Time entry is opened from the lane. An Event needs no way back to the entries that cover it, so the UI rule only answers whether an Event is covered, and a covered Event is not offered for booking at all, since the booking could only be refused.

> The derived ✓ marker and the booking offer it suppressed are superseded by [ADR 0024](0024-calendar-and-time-tracking-are-separate-domains.md): no Event is judged covered. The decision to store no Occurrence → Time entry link stands.

## Consequences

- **The table is gone, not migrated.** There is no released version, so `tracked_occurrences` is removed from the migration that created it, with no drop migration and no backfill: the relation was local convenience and Clockodo never had it. A development store that already ran the old drop migration no longer opens and is deleted.
- **The store surface shrinks.** `TrackedOccurrence`, the Occurrence parameter of `record_booking`, `tracked_occurrences()` and the `TrackedOccurrence` return of `remove_time_entry` are gone; removing a Time entry is a plain removal of the cached row. Time entries, Absences, Tracking mappings, customer preferences and the last-used choice are kept.
- **The contract shrinks.** `OccurrenceView` no longer carries `trackedEntryId`, and the range context no longer joins links to build it. A range read still returns the overlapping Time entries and Absences (ADR 0007), so the UI has everything it needs.
- **No core guard.** The core books whatever it is sent and cannot tell an Event booking from a manual one, so it refuses no covered span; copying a Time entry onto the time it covers stays possible. Nor does the week view: a covered Event can be booked again, fully or partially covered, with the overlap warning ([ADR 0024](0024-calendar-and-time-tracking-are-separate-domains.md)).
- **One pure UI rule, since removed.** A function in `lane.ts` judged whether the lane's confirmed entries covered an Occurrence's span, and `WeekView` marked the covered ones with a ✓. The marker was a heuristic: a manual Time entry over an Event marked it too. [ADR 0024](0024-calendar-and-time-tracking-are-separate-domains.md) supersedes the rule and its marker. What stands is the privacy gate: only a public Event is offered for tracking, as the calendar entry answers through the `Trackable` interface (`src/calendar/trackable.ts`), so a Private or Confidential Event's title never travels to the Time tracker.
- **The Tracking mapping stays.** Series/title → booking choice is still Calendar-aware by UID and title; that coupling is out of this record's scope.
- **A smaller surface.** No command, event or store column is added, and `doubleBooking` leaves the closed error union.

Spec: [refactor(tracking): derive the tracked marker instead of storing Occurrence links](https://github.com/hrzlgnm/tca/issues/382).
