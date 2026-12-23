# Diagnostic logging is structural

tca had no logging subsystem: a handful of `eprintln!` lines and nothing retained. But tca handles almost nothing but user data — Event titles, attendees, Calendar and Account names, URLs, hrefs, UIDs, ETags, sync tokens, Clockodo names and notes, passwords and API keys — so "turn on verbose logging" would produce a concentrated copy of the user's private data, one paste away from disclosure.

The log is therefore built so that leaking is impossible by construction, not by remembering to redact:

- **One sink, owned by the shell.** The Tauri shell installs the single sink at startup and owns its destination (a size-bounded rotating file in the platform log directory) and its filter (`TCA_LOG`, `info` in release, `debug` in debug builds, per-category directives supported). The core only emits into the facade and never installs a subscriber of its own, keeping it testable (ADR 0001).
- **Allowlisted records.** A record carries a timestamp, a level and category from closed sets, an operation name, an operation id and fields drawn only from a closed set: error kind, HTTP status, counts, sizes, durations, flags, local numeric ids and compile-time constants (app version, OS, panic thread kind). There is no field that can hold a runtime value: even the text field only takes `&'static str`. Raw `Display` of HTTP, store or DAV errors is never logged; the sanitised kind and status are.
- **The frontend is untrusted.** The UI forwards through one command with a closed payload (level, category, operation, error kind, diagnostic reference). The Rust side validates every field against its closed set, drops what it does not know and truncates the rest. A reference is kept only when this launch minted it, so the webview cannot put a number of its own into the log. A forwarded reference becomes the same operation id as the Rust record it names, so the two halves of one failure line up. No command arguments, results or UI state are forwarded.
- **Diagnostic references.** An `internal` failure (ADR 0007, ADR 0022) mints a short reference, emits one redacted record carrying it, and returns it on the error beside the generic message. The UI shows the generic message plus the reference, so a report resolves to the exact event.
- **Panics are scrubbed.** The panic hook records the line and column, a closed thread kind and the payload's length; never the payload text.
- **Retention is bounded.** The file rotates by size with a fixed number of kept files, so running at maximum verbosity for weeks cannot fill the disk. Logging is best-effort and never blocks or fails the operation it describes; only a panic waits, for at most a second, so its record is written before the process can exit.

Deviating from the parent spec: the panic record does not include the payload text at all, scrubbed or not. Any text could carry a user value, and the allowlist admits none; the length is enough to tell a message panic from an empty one.

## Consequences

- A bug report can attach the log as is: it is safe because of how it was written, not because the user edited it.
- Adding a record field requires arguing that it holds no user-related data. A field that cannot make that argument does not ship.
- `tracking` is still a separate domain from the calendar (ADR 0024); `logging` is a shared module both emit into. Every error type owns its `Sanitized` implementation beside its `Display`, in its own module.
- `ApiError` gains an optional `diagnosticId`, present only on `internal`; one frontend-to-core logging command is added. That amends ADR 0007's error bullet, and the rest of ADR 0007 and ADR 0022 stand.
- The log location, the `TCA_LOG` filter and the no-user-data guarantee are documented in the README.
- Decision: [#165](https://github.com/hrzlgnm/tca/issues/165), in slices [#415](https://github.com/hrzlgnm/tca/issues/415), [#416](https://github.com/hrzlgnm/tca/issues/416), [#417](https://github.com/hrzlgnm/tca/issues/417), [#418](https://github.com/hrzlgnm/tca/issues/418), [#419](https://github.com/hrzlgnm/tca/issues/419), [#420](https://github.com/hrzlgnm/tca/issues/420) and [#421](https://github.com/hrzlgnm/tca/issues/421).
