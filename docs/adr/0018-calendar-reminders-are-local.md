# Calendar Reminders are local, so a Read-only Calendar can still remind

A Read-only Calendar reminds only through the Reminders its source carries. A birthday calendar works because every birthday has a `VALARM`; a holiday feed carries none, so its Events can never remind: a Reminder cannot be added to an Event that cannot be edited, and the Default Reminder is refused for a Subscription because it only seeds new Events. Event details hid Reminders entirely for a Read-only Calendar, so even a birthday's own 09:00 Reminder was invisible. Yet a Reminder is the user's, not the Calendar's: wanting to be told the day before a holiday does not change the holiday.

We therefore add the **Calendar Reminder**: a Reminder kept on this machine that a Read-only Calendar (a Subscription's included) gives every Event lacking its own, plus a switch that silences the source's Reminders. Nothing is written to the source, so this amends ADR 0017's "no Default Reminder on a Subscription" without weakening its read-only invariant: the Calendar Reminder is a local preference, like colour, Hidden, Disabled and Display name.

## Consequences

- **Three local settings on `calendars`.** One offset for timed Events (minutes before the start), one for All-day Events (minutes relative to the Occurrence's midnight, in the event editor's encoding, so `-540` is on the day at 09:00), and whether the source's Reminders are silenced. They are additive columns with no rebuild, no rewritten data and no wiped projection: everything starts off, so an upgrade changes nothing until the user sets something.
- **Only Read-only Calendars apply them.** A writable Calendar keeps the Default Reminder; the two are never shown together. When a Calendar turns writable, the settings stay stored but stop applying, and apply again if it turns read-only. A Subscription is always read-only.
- **Fallback, then silence.** The Calendar Reminder applies only to Events with no `VALARM` of their own. When the source's Reminders are silenced, they neither fire nor show, and the Calendar Reminder (if set) applies to every Event. "Silenced, no Calendar Reminder" is allowed: the Calendar shows but never reminds. Hidden still reminds; Disabled stops, as before.
- **One rule in both Reminder paths.** The stamped projection (`build_reminder_rows`) and the non-projected expansion (`ReminderSource`) apply the same fallback and silence, so they always agree. A per-Calendar invalidation (`reminder_known = 0`, its firings dropped) runs when one of the settings changes and when `read_only` actually flips, as ADR 0015 requires of a derived cache.
- **Details say what will fire.** The contract resolves the plan (the Event's own Reminders, or the Calendar's marked "from Calendar", with silenced ones left out) so the UI never re-derives the rule, and a Read-only Event's Reminders are listed without a save control.
- **Dismiss, Snooze and fired state stay per Occurrence**, recorded exactly like any other Reminder's.

Spec: [Reminders for Events of Read-only Calendars and Subscriptions](https://github.com/hrzlgnm/tca/issues/375).
