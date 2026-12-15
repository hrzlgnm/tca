# Disabled Calendars and Display names: a dormant state stronger than hidden

ADR 0007 made Calendar visibility view-only: sync, Reminders, search and explicit pickers ignore `hidden`. Users also need to take a Calendar entirely out of play — and to call it something other than the server does — without deleting it or touching the server. We therefore add two per-Calendar local states, managed in Accounts beside `color`/`hidden`: a **Disabled Calendar** flag and a **Display name** override. This supersedes the visibility sentence in ADR 0007 in part; `hidden` keeps its view-only meaning.

## Consequences

- **Disabled is dormant, hidden stays view-only.** A Disabled Calendar is excluded from sync, display, Reminders, search, Calendar pickers/defaults and editing; `hidden` is untouched and independent, so re-enabling restores prior visibility. Disabling never purges local Events.
- **Pending intents are held, not dropped or failed.** Unsynced changes on a Disabled Calendar replay on re-enable (ADR 0005), are excluded from sync-failure/status reporting, but count in the Account-removal "will be lost" warning. Re-enabling kicks off that Calendar's sync immediately, which also reconciles server-side renames or deletions noticed only then.
- **Display name is a local override.** Stored beside `color`/`hidden`, shown everywhere the Calendar is named, with the server name as fallback when unset; sync rediscovery never clobbers it and it is never written to the server. Like colour/visibility it is allowed on Read-only and Disabled Calendars, but not on `gone` ones.
- **Accounts is the management surface.** Per-Calendar rows under each Account carry the Display name editor, the disable toggle and status badges (Read-only, Hidden, Disabled); a differing server name shows secondarily there. Disabled Calendars do not appear in the Week legend, and *Show all* only un-hides enabled Calendars — when none is enabled, Week shows a distinct "All Calendars disabled" empty state pointing at Accounts.

Spec: [Disabled Calendars and Display names](https://github.com/hrzlgnm/tca/issues/155), a child of the [v1 map](https://github.com/hrzlgnm/tca/issues/1).
