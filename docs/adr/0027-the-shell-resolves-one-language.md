# The shell resolves one language for the window and the tray

The interface is available in English and German ([#750](https://github.com/hrzlgnm/tca/issues/750)). The choice (System, English or Deutsch) is a local preference in the Store, not in browser storage: the tray and the notification actions need it before any window exists.

- **One resolver.** The shell turns the preference and the operating system's preferred languages into one locale, which the window and the tray both use, so they cannot disagree. System keeps the region of the first supported language; without one it is `en-GB`.
- **Typed catalogs, no framework.** `src/i18n/` holds the window's messages and `src-tauri/src/language.rs` (with `src-tauri/src/language/`) the shell's. English gives the shape and German is typed by it, so a missing message or parameter fails the build. Messages with parameters are functions.
- **The core stays English.** Its errors pass through as they are. Nothing translates them by matching their text; that needs structured messages at the IPC boundary.
- **Repeat summaries are structured.** The core sends how an Event repeats as data (`RepeatSummary`) and the window words it (`src/calendar/repeat-summary.ts`). The core keeps English words for the same data, which the shell's notifications use.
- **The shell words the notifications.** The core plans Reminder notifications and finds an organizer's changes to Invitations, and hands both over as data. `src-tauri/src/language/notifications.rs` words them.

## Consequences

- With German active, errors the core writes are still English.
- The German words for a repeat exist twice, in the window's catalog and the shell's: a notification has to be worded without a window.
- A changed operating system language is noticed at the next start.
- `sys-locale` is a new dependency of the shell: it reads the preferred languages on every platform tca builds for.
