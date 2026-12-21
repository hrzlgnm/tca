# The TypeScript IPC contract is generated from Rust

ADR 0007 chose a hand-mirrored `api.ts` "at this surface size". The surface grew: 69 `invoke` wrappers and a 900-line file, and the mirror drifted from the Rust it described. `joinMeeting` and `copyMeeting` were emitted by the app but missing from the event constants, `displayZoneChanged` and `reminderFired` were listed on both sides but emitted by neither, `Failure.tried` existed only in TypeScript, and `PendingChangeView.kind` was a string in Rust but a narrow union in TypeScript. Every such difference is a contract bug the compiler could not see.

The contract is now generated from the Rust that implements it, with `tauri-specta` and `specta`:

- **One list.** `src-tauri/src/bindings.rs` holds the commands and events once. The Tauri invoke handler and the generated file come from that list, so a command cannot be registered without being exported, or exported without being registered.
- **DTOs are described where they live.** The contract types in `tca-core` derive `specta::Type`, next to the serde attributes that define their wire shape. Serde phases are disabled: one TypeScript type per DTO, with a field optional exactly where serde accepts it missing.
- **Events are typed.** Each event is a Rust type whose name is the Tauri event name and whose payload is the contract type. The app emits those types, not string constants, so the emitted name and the generated listener cannot disagree.
- **The output is committed.** `src/bindings.ts` is checked in, so the frontend builds and type-checks without a Rust toolchain. CI regenerates it and fails on a diff: a Rust DTO rename now breaks the build instead of silently changing the IPC shape.
- **The hand-written part is thin.** `src/contract.ts` re-exports the generated bindings and keeps only what Rust does not own: the error parser, `displayZone`, `WallTime`, the Subscription labels and the Calendar colour presets.

## Consequences

- No hand-written `invoke` wrapper or event-name list remains; the generated command accessors keep Tauri's argument names.
- Ids and counts cross as JSON numbers, as the previous mirror typed them. The generator's bigint guard is explicitly relaxed because these values stay far below 2^53.
- `src/bindings.ts` is generated, so it is excluded from Prettier; CI checks it by regenerating, not by formatting.
- This supersedes the hand-mirror clause and the named-event list of [ADR 0007](0007-core-ui-contract.md); the rest of that ADR stands. The event names now live in `src-tauri/src/bindings.rs` and `src/bindings.ts`, not in a constant list.
- Decision: [#388](https://github.com/hrzlgnm/tca/issues/388), in slices [#435](https://github.com/hrzlgnm/tca/issues/435), [#436](https://github.com/hrzlgnm/tca/issues/436) and [#437](https://github.com/hrzlgnm/tca/issues/437).
