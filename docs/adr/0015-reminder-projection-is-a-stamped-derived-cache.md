# The Reminder projection is a stamped, derived cache

The Reminder projection (ADR 0006, #265, finished by #328) materialises Due-Reminder firings because Reminder resolution is a timed whole-store query, unlike bounded range reads. It stays a pure cache over the canonical raw bytes:

- A resource's stamp is a fingerprint of the Pending changes its local view replayed, not just its raw version. Every write to `pending_changes` changes the fingerprint, so queue, amend, discard, revert and remove are all invalidated without a per-write-path hook; a mismatch on read rebuilds that one resource. The dirty set is indexed, so a query reads only the unbuilt or Pending-stamped rows, never every resource.
- Floating and All-day firings and spans are stored as wall-clock components and resolved in the current Display zone at query time, searched widened by the maximum zone offset. A Display-zone change rebuilds nothing. Timed firings keep an absolute instant.
- One shared window (`built_at`) bounds the materialised horizon: a query past it advances the window and marks the Events that can fire for rebuild. The projection returns no partial answer while any remain; the caller expands Events correctly in the meantime.

## Consequences

- A missing, stale or aged projection degrades to the correct expansion, never to a wrong or partial answer.
- Raw bytes, Pending changes and Reminder actions are the durable state. The projection can be dropped and rebuilt at any time; the migration that changed its row layout did exactly that and kept the rest intact.
- This amends ADR 0006's consequence that Pending changes fall back to expansion and that a Display-zone change rebuilds: a Pending change now rebuilds only the Events it touches (bounded per read), and a Display-zone change rebuilds nothing.
