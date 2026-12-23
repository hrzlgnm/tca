# Calendar and Time tracking are separate domains joined only by Category mappings

The week view mixed Calendar and Time tracking concerns everywhere: Event time became planned hatching and the planned half of the day header, cached Time entries became a ✓ on Event cards and suppressed their booking offer, Absences subtracted from planned time and blocked booking an Event, an Event's title, description and span seeded the Track dialog, and one `get_range` answer carried Occurrences, Time entries and Absences together. Neither domain could change alone, and no reader could tell which module owned which rule.

They are therefore **separate domains**. Calendar owns Calendars, Events, Series, Occurrences, Calendar editing, Reminders and Calendar presentation; Time tracking owns Time entries, Absences, Nonbusiness days, Target hours, Customers, Projects, Services, picker lists, Tracking mappings, the Time tracker client, its tables and its commands. Neither imports the other, in Rust or in the frontend, and an automated boundary check enforces it. The week view is a composition layer: it may place the two domains side by side, but it performs no calculation that reads both. The shared SQLite store, the Display zone and the week grid are infrastructure, not coupling.

The **only bridge** is the Tracking mapping, keyed by Time tracker login and Leading Category. The Time tracking domain exposes the Category lookup, only the composition layer calls it, and the Track dialog receives a plain time span, the Category and the user's booking fields - never an Occurrence. Entry text starts empty. Only a timed, public Event opens Track, and that privacy gate stays Calendar-side: a private title never reaches the Time tracker. The day header shows tracked time only. The combined view still draws Events and runs side by side, and Absences still appear wherever the lane appears, with a booking over one refused by the Track dialog. The general overlap warning stays; no covering marker or refusal does.

Keeping a presentation-only join, a stored Occurrence → Time entry link, or separate crates were all considered. A presentation join would keep the two domains reading each other's data; a stored link was already rejected in ADR 0019; separate crates would split the store and contract that are deliberately shared.

## Consequences

- **No planned-time composition.** The untracked hatch, the planned total and the tracked/planned comparison leave both the combined and the Time tracking views. Absence subtraction from planned time goes with them. ADR 0008's lane description is superseded on this point.
- **No coverage.** The Time-entry-derived ✓, the suppressed booking offer and any full-coverage refusal are removed. ADR 0019's decision to store no Occurrence → Time entry link still stands, as does its privacy rule; its coverage-derived marker does not.
- **Trackable is only the privacy gate.** It no longer decides the tracked marker, the hatch or the day totals. ADR 0020's Category-and-login mapping key and its no-repeat-of-the-rule-in-core decision stand; its Trackable contract and its Summary/Description text seeding do not.
- **The range read splits.** ADR 0007's one `get_range` becomes a Calendar range read (Occurrences, filtered by Calendar ids) and a Time tracking range read (Time entries plus Absences), each invalidated by its own event.
- **Track entry points stay.** The Event card, the palette and the Event popover still open the dialog; the hatched-span entry point goes with the hatching.
- **Absences move their refusal.** They remain visible wherever the lane is visible, never in Calendar, and the Track dialog enforces the non-working refusal because the Time tracking domain owns them.
- **Layout is composition.** The combined view's side-by-side placement, lane share, shared Display zone and grid stay.
- **No migration.** There is no released version, so no store migration or backfill is needed.

Spec: [Decouple the Calendar and Time tracking domains](https://github.com/hrzlgnm/tca/issues/569).
