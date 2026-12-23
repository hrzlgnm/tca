# One error vocabulary across the IPC seam

ADR 0007's error clause described one closed tagged union `{kind, message}`, but the app had two: `ApiError` for the core commands and `Failure` for setup, subscription and spell commands, with its own shell-only kinds plus `tried`. The split was not by layer: some `time_tracker` commands answered with each. `TrackerError` was mapped twice, to different vocabularies (in the core and in the shell), and the UI carried two parsers. The repeat form then had to guess which of its fields a refusal was about by lowercasing the message and matching prose, so rewording a core message silently changed UI behaviour.

The contract now owns one closed semantic union, `ApiError`:

- **Kinds**: `validation`, `notFound`, `readOnly`, `needsLogin`, `network`, `doubleBooking`, `staleMapping`, `alreadySynced`, `bookingUncertain`, `internal`. The shell-only distinctions collapse into these; the specific stays in the message. `doubleBooking` is what a booking onto a blocking Absence answers.
- **Wire shape**: `{kind, message, field?, tried?}`, flat optional fields that are omitted when absent.
- **`field`** is a closed enum with `interval`, `weekdays`, `count` and `until`: only the repeat-form fields a refusal marks today. A repeat rule's refusal names its field where the rule is validated, in one mapping from the rule's problem to the error.
- **`tried`** carries what discovery attempted, one line per URL. Advanced URL opens when `tried` is non-empty, not from kind matching.
- The domain refusals are translated into this union in the core, next to the type that owns them (`TrackerError`, `SetupError`, `SubscriptionError`); the shell only reports what has no domain type of its own (a failed runtime task, a local settings parse) as `internal` or `validation`.

The frontend mirrors it as one TS union and one parser; an unknown kind passes through as the core sent it, and the optional specifics only survive when present.

Amended by [ADR 0025](0025-diagnostic-logging-is-structural.md): `ApiError` gains an optional `diagnosticId`, present only on `internal` failures, and one frontend-to-core logging command accepts a closed structural payload.

## Consequences

- One Rust error type on every command, and one mapping per underlying error type, all in the core.
- One TS union and one parser; the two-parser (`failure`, `apiError`) split is gone.
- `EventPopover` marks the invalid repeat control from `field`, never from prose; a core refusal's field reaches it with the error object.
- `Accounts` opens Advanced from a non-empty `tried`.
- This supersedes the error clause of [ADR 0007](0007-core-ui-contract.md); the rest of that ADR stands.
- Decision: [#384](https://github.com/hrzlgnm/tca/issues/384), in slices [#426](https://github.com/hrzlgnm/tca/issues/426), [#427](https://github.com/hrzlgnm/tca/issues/427), [#428](https://github.com/hrzlgnm/tca/issues/428), [#429](https://github.com/hrzlgnm/tca/issues/429) and [#430](https://github.com/hrzlgnm/tca/issues/430).
