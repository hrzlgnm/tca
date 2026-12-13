# Local store: SQLite, canonical raw, Occurrences expanded on demand

The store holds the CalDAV design's shapes — per-resource sync state, ordered Pending change intents, Conflicts, Tracking mappings and links, cached Time entries, fired Reminders and snoozes — and every query we need is relational, so the engine is SQLite via `rusqlite` (bundled, WAL), not a key-value store with hand-rolled indexes or `sqlx`'s compile-time async machinery. Each server resource's raw bytes are canonical (ADR 0003), etag beside them; local edits never overwrite `raw`. Occurrences are expanded on demand from `raw` for each query rather than materialized, because a materialized table is a second copy to invalidate on every edit, sync and Display-zone change, and personal-scale Calendars make bounded expansion cheap.

## Consequences

- The local view of an Event is computed: reads replay that Event's Pending change intents over `raw` in memory (the same seam edit-logic the push path uses), so a successful PUT + GET replaces `raw` and drops the intent, and discarding a Conflict intent restores the server copy for free. Locally created Events and a Split's new Series are rows with locally composed bytes and no etag until their PUT lands.
- `pending_changes` is one table — global sequence preserving per-Event order, a versioned serde-JSON intent payload, `pending`/`conflict`/`reverted` state — and a Split is one row. Conflicts are a state of the row, not a second table.
- Deletions tombstone a resource row (`deleted_at`) only while Pending changes, entry links, fired Reminders or snoozes still reference it; otherwise the row hard-deletes at once.
- Numbered migrations run at startup under `PRAGMA user_version`, with a timestamped pre-migration backup (last 3 kept); a newer-than-binary or corrupt database is left untouched and refused, never silently replaced with an empty store.
