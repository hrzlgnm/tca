# The webview stays on tca: no external drops, no navigation away

The webview may only ever display tca itself. WebKitGTK can answer a link dropped from another application by loading it, which would replace the calendar with a remote page that sits where the user expects tca and next to its command surface. We deny external drag-and-drop and every other way off the app at each layer that can deny it. The decision that counts is made in Rust, before a load proceeds, so it holds before the frontend has loaded and whatever the engine does with a cancelled drag.

## The layers

1. **Navigation policy (Rust, authoritative).** `may_navigate` in `src-tauri/src/navigation.rs` is the one answer to "where may the webview be": the origin tca is served from (`tauri://localhost`, `http://tauri.localhost` on Windows, the dev server in development builds), with no userinfo. Everything else is denied, with one gap for URLs that can't be parsed (last row below). The main window is created in code (`create: false` in `tauri.conf.json`) because only code can attach the handler.
2. **No new windows (Rust).** Every `window.open` and `target="_blank"` is denied.
3. **Drag guard (frontend).** `src/drag-guard.ts`, installed before the app mounts, cancels external drags over everything but editable text fields, and files everywhere. It can't act before it loads, hence layer 1.
4. **Window drag-and-drop off.** `dragDropEnabled: false`: tca consumes no file drops. On Linux this only stops Tauri from listening for them. It does not stop the engine from taking drops, and it also removes Tauri's own swallowing of dropped URIs, so it protects nothing by itself there. It is what lets a link be dropped into a text field.
5. **Content Security Policy.** Restrictive and spelled out, so foreign content could not load scripts, frames or connections. It is defence in depth and does **not** stop a top-level navigation. `connect-src` names Tauri's IPC origins, which Tauri does not add itself. The policy applies to the bundled app only: in development the Vite server serves the pages, without it.

## Loopholes checked

| Route | Covered by |
| --- | --- |
| Drop before the frontend has loaded | 1 |
| Engine navigating despite a cancelled drag event | 1 |
| File dropped on the window or a field | 1, 3 |
| Link, middle-click paste-and-go, `location`, meta refresh, redirect off tca | 1 |
| Form submitted elsewhere | 1, 5 |
| `window.open`, `target="_blank"` | 2 |
| Frames | 1, 5 |
| Second-instance launch arguments | An `.ics` path is queued for import (issue #359) and the window is raised; nothing navigates, so layer 1 still never sees these arguments |
| Deep links, URL schemes | None registered |
| A URL the engine accepts but Rust's `url` crate can't parse | **Accepted.** Tauri's runtime allows these without asking layer 1 (`tauri-runtime-wry` 2.14). We know of no such URL that loads a page |

## Consequences

- **Meeting links open outside tca, from Rust** (issue #639). Join opens an Event's meeting in the system's default browser and Copy puts its link on the clipboard. The webview only names the Occurrence; Rust looks the link up in the Store, and the core returns only `https://` links it recognizes as meetings. This narrows what a script in the page can have opened but does not rule out an address of its choice: it could create an Event with one that passes for a meeting link (any `meet.` server does), then join it. An error is shown when no launcher works or it fails at once; one that fails later goes unnoticed. The notification's Join and Copy never pass through the webview. The clipboard plugin is registered but the webview has no permission for it; the opener plugin is used as a function and not registered at all.
- **Reopening this is deliberate.** Any other "open in browser" link goes through a reviewed mechanism like that one, never webview navigation. File import by drop, deep links or a second window each need this ADR revisited; opening an `.ics` by argument is handled (it queues an import, never a navigation), and layer 1 stays in every case.
- **Capabilities stay at `core:default`, plus three named exceptions.** `notification:default`, and for the in-app update of `.deb` installs (issue #653) `updater:default` and `process:allow-restart`. These two let a script in the page install an update and restart tca, but not choose what is installed: the endpoint and public key are fixed in `tauri.conf.json`, and only a newer version signed with tca's key passes. Both plugins are registered only on installs that may update themselves, so on AUR and development builds the permissions reach nothing. They are also the one place where the frontend calls plugins rather than generated commands (ADR 0023), all of it in `src/update/updater.ts`. No opener, fs, http or shell permission.
- **The week view's own drags are unaffected.** They use pointer events, which the guard never sees.
- **Observed engine behaviour** (WebKitGTK 2.52.6, X11, bundled build, December 2026). Links, text and files dropped from a GTK application onto the page, including during startup, did not navigate even without these layers, so this version does not show the quirk that prompted the decision. Navigation by `location`, link, form and meta refresh did replace tca before this change and no longer does. A dropped file is listed as `text/uri-list` with its value withheld rather than under `Files`, which is how the guard tells it from a link. Dropping text or a link into a text field inserts it; a file does nothing there either. Checked by hand as well on Wayland with WebKitGTK 2.54.3, dragging from Firefox and the GNOME file manager: tca stayed in place. Whether that version navigates without these layers was not tested.

## Non-goals

- Importing files by dropping them, and opening external links other than meetings: both need their own design.
- Fixing WebKitGTK. We defend against the engine rather than depend on a fix.
- Verifying drops on macOS and Windows, beyond not breaking the build or the app's own gestures.
- Native dialogs and other windows of the system.

Spec: [Block external drag-and-drop and navigation away from tca](https://github.com/hrzlgnm/tca/issues/167).
