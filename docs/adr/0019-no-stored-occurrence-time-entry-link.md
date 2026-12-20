# No stored Occurrence → Time entry link: the tracked marker is derived from the lane

Booking a Time entry from an Event used to store a link between the Occurrence and the entry it created. The link was local bookkeeping only — Clockodo has no such relation — and it existed for three effects: the ✓ on the Event card, `c` opening the already booked entry, and refusing to book the same Occurrence twice. It also tied Time tracking data to Calendar identity: removing a Calendar deleted the links, changing a Series' recurrence identity broke them, and every calendar range read had to join Time tracking data just to draw the marker.

The link is therefore **not stored**. The tracked marker is derived from what the lane already shows: an Event is tracked when its span is fully covered by the cached Time entries. The ✓, `c` opening the covering entry, and the double-booking refusal all read that one rule, so they cannot drift apart.

## Consequences

- **A one-way table drop, backed up first.** `tracked_occurrences` is removed by an appended store migration (`DROP TABLE tracked_occurrences;`), with no backfill: the relation was local convenience and Clockodo never had it. The store's usual pre-upgrade backup keeps the dropped rows recoverable. The baseline migrations that created the table stay untouched.
- **The store surface shrinks.** `TrackedOccurrence`, the Occurrence parameter of `record_booking`, `tracked_occurrences()` and the `TrackedOccurrence` return of `remove_time_entry` are gone; removing a Time entry is a plain removal of the cached row. Time entries, Absences, Tracking mappings, customer preferences and the last-used choice are kept.
- **The contract shrinks.** `OccurrenceView` no longer carries `trackedEntryId`, and the range context no longer joins links to build it. `get_range` still returns the overlapping Time entries and Absences (ADR 0007), so the UI has everything it needs.
- **The guard is time-based, not identity-based.** For an Event-linked booking, `tracking::book` refuses with `doubleBooking` when the requested span is already fully covered by cached Time entries of the connected login. The message names the time, not the Event, and the check reads no Calendar data. A partially covered span still books, with the existing overlap warning.
- **One pure UI rule.** A function in `lane.ts` answers the covering Time entry id for an Occurrence from its span and the lane's entries, and `WeekView` derives a map keyed like its cards from it. The marker is a heuristic: a manual Time entry covering an Event marks it tracked, the coverage idea the lane already uses to hatch untracked time (though the marker checks the whole span, without the lane's per-day clipping or Absence handling). A wrong ✓ is preferable to a stored relation that goes stale, and if the rule ever needs to be stricter it lives in one function.
- **The Tracking mapping stays.** Series/title → booking choice is still Calendar-aware by UID and title; that coupling is out of this record's scope.
- **No new surface.** No command, event, error kind or store column is added. `doubleBooking` stays in the closed error union, now raised by coverage.

Spec: [refactor(tracking): derive the tracked marker instead of storing Occurrence links](https://github.com/hrzlgnm/tca/issues/382).
