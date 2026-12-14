# sync-collection, backed by a daily full ETag reconcile

Remote changes are found per Calendar with `sync-collection`, but Nextcloud and SOGo accept stale or bogus sync tokens without error and return a partial change list, so deletions can be missed silently (only Radicale rejects them). We therefore also run a full reconcile, a PROPFIND Depth 1 for `getetag` diffed against the store: missing hrefs are deletions and changed ETags are re-fetched. It runs on app start and every 24 h. We chose this over trusting `sync-collection` alone (silent drift) and over full listings on every sync (cost on large Calendars). A server without `sync-collection` falls back to `getctag` plus the full reconcile whenever the ctag changes.

## Consequences

- Sync runs on app start, on window focus, every 5 minutes in the tray, and right after a local push. A missed deletion lasts at most until the next full reconcile.
- What the server lists is the truth, including SOGo's optional DAV time window: Events it stops exposing disappear locally.
+ - What the server lists is the truth, including SOGo's optional DAV time window: Events it stops exposing disappear locally. Amended after probing (#5): a stored Event missing from the listing is only forgotten when the sync run reported it deleted or a GET answers 404. A missing Event that still answers its GET is windowed out, not deleted: its fresh copy is kept.
- Radicale (CI) rejects stale tokens, unlike the real targets, so the silent-partial path needs fixtures from Nextcloud/SOGo rather than CI coverage alone.
