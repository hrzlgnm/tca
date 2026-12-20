# Tracking mappings follow the Leading Category and the Clockodo login; only Trackable Events are booked

A Tracking mapping used to be filed under an Event's identity: its Series UID first, then its exact title. That helped no other Event in the same kind of work, went stale when a Series was split or its UID changed, broke on a rename, and was not tied to the Clockodo login, so after switching logins the dialog could pre-fill another login's Customer, Project or Service ids.

A mapping therefore belongs to **one Clockodo login and one Leading Category**: the first Category the Event carries, in written order. Categories are one label everywhere, so the same Category books the same way across Events, Calendars and Accounts, and a Split, a new UID or a title change no longer matters. An Occurrence is **Trackable** when its effective class is public and it has a Leading Category; nothing else is ever booked from an Event.

## Consequences

- **Keyed by `(user_id, category)`.** `tracking_mappings` stores the whole Choice (Customer, Project, Subproject, Service, billable) with the names as of the booking, under the connected login's user id and the Leading Category. The Category column is `COLLATE NOCASE`, so `Work` and `work` share one mapping, as Category colour does. The Series and title kinds and `MappingKey` are gone.
- **The store resolves the login.** `tracking_mapping` reads under the connected login and answers none while nothing is connected; `record_booking` writes under it, and writes no mapping for a manual booking. Another login sees none of the first one's mappings, and reconnecting the first brings them back.
- **No upgrade work.** There is no released version, so the table is redefined in place in the migration that created it, unlike ADR 0019's appended drop: no row is preserved or backfilled, and a development store that no longer opens is dropped.
- **One Trackable rule, enforced twice.** The core answers no suggestion for an untrackable Occurrence and refuses an Event-linked booking of one with a `validation` error. The UI shares one pure predicate (`src/week/trackable.ts`) for the track action, the tracked marker, the untracked hatch and the day totals, and hides the affordance rather than disabling it. This widens ADR 0019's public-only rule to also need a Category.
- **Untrackable time is not planned.** Only Trackable Occurrences enter the lane's planned spans, so an untrackable Event's time reads as free, bookable lane time: no untracked hatch and no planned total. Tracked Time entry spans and Absence subtraction are unchanged.
- **Booking text is seeded from Summary and Description.** An Event booking starts from the Summary and Description on one line, joined by ". " (one space after a Summary ending in `.`, `!` or `?`), cut to Clockodo's 1000-character entry-text limit with an ellipsis. It stays editable; an entry edit keeps the entry's text and a manual booking starts empty.
- **A smaller contract.** `Suggestion.via` and the "this series" / "same title" copy are gone; the dialog names the Leading Category from the Occurrence it already holds. No command, event or error kind is added.
- **Not covered.** No UI lists, edits or clears Category mappings, and a mapping is not pruned when its Category leaves every Event.

Spec: [feat(tracking): key Tracking mappings by Category and login](https://github.com/hrzlgnm/tca/issues/404).
