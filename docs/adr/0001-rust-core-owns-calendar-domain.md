# Rust core owns CalDAV, iCalendar and the local store

All server talk (discovery, HTTP/WebDAV, XML), iCalendar parsing, recurrence expansion, credentials and the local store live in the Tauri Rust process; the Svelte webview only renders what the core hands it and sends user intents back. We chose this over a JS-side client (tsdav, ical.js) to avoid CORS, keep credentials out of the webview, and have one source of truth for sync.
