-- Undo (ADR 0026). `replaced` is what this change's write replaces on the
-- server, saved before the write is sent: after a lost answer it can no
-- longer be read from there. A change that has one may have landed.
-- `reverses` is the earlier change this one takes back, while that one is
-- still queued: what it really replaced is only known once it settles.
ALTER TABLE pending_changes ADD COLUMN replaced TEXT;
ALTER TABLE pending_changes ADD COLUMN reverses INTEGER;
