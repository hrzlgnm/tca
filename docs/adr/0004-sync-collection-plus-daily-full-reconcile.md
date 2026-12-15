# sync-collection, backed by a daily full ETag reconcile

Remote changes are found per Calendar with `sync-collection`, but Nextcloud and SOGo accept stale or bogus sync tokens without error and return a partial change list, so deletions can be missed silently (only Radicale rejects them). We therefore also run a full reconcile, a PROPFIND Depth 1 for `getetag` diffed against the store: changed ETags are re-fetched, and missing hrefs are confirmed rather than trusted — forgotten when the sync run reported them deleted or a GET answers 404, kept with a fresh copy when the server still serves them (SOGo's DAV time window hides Events without deleting them). It runs on app start and every 24 h. We chose this over trusting `sync-collection` alone (silent drift) and over full listings on every sync (cost on large Calendars). A server without `sync-collection` falls back to `getctag` plus the full reconcile whenever the ctag changes.

## Consequences

- Sync runs on app start, on window focus, every 5 minutes in the tray, once a local change's undo grace window has passed (its first push waits that long, #110), and right after the user retries a change. A missed deletion lasts at most until the next full reconcile.
- What the server lists is the truth, with one exception: SOGo's optional DAV time window. A stored Event missing from the listing but still answering its GET is windowed out, not deleted, and is kept.
- Radicale (CI) rejects stale tokens, unlike the real targets, so the silent-partial path needs fixtures from Nextcloud/SOGo rather than CI coverage alone.
