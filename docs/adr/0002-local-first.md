# Local-first: the local store is what the UI reads

The UI reads and writes a local store; changes made offline are queued and pushed on the next sync, with server ETags used to detect conflicts. We chose this over online-only or a read-only cache so every view and edit is instant and the app works offline; the price is a sync and conflict model we must get right.
