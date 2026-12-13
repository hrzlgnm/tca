# Byte-faithful iCalendar via ical-rs, behind our own seam

Events tca did not edit must round-trip byte for byte, and edits must change only the lines they touch, so other clients' data is never disturbed. `ical-rs` (pinned exactly, with `tzdb`) is the only candidate that met that bar in the probe; we chose it over a fork of the proven but frozen `calcard` 0.3.14, which refolds lines and reorders RRULE parts. The raw resource stays canonical in the local store, and one module of ours is the only code that sees the crate. It exposes our Event/Series/Override types, Occurrence expansion, Reminder times and "apply edit → new bytes". `jiff` is the core's only time library.

## Consequences

- A fixture corpus of real `.ics` files (round-trip bytes, Occurrences, Reminder times, minimal edit diffs) runs behind the seam on every build; any upgrade or replacement must pass it.
- Bugs go upstream first; a `[patch]` fork is used only until upstream releases. If upstream goes quiet, the fallback is forking `ical-rs` itself, not `calcard`.
- Research: [research/rust-crates.md](https://github.com/hrzlgnm/tca/blob/research/rust-crates/research/rust-crates.md).
