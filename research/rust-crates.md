# Rust crates for CalDAV, iCalendar and recurrence

Research for issue #2. Researched 2026-12-13. Everything here was checked against primary sources: crates.io API metadata, the published `.crate` sources, the upstream git repositories, the RFCs, and a small probe program (described under [Probe](#probe)) built with `rustc 1.100.1`.

## Short answer

- **CalDAV/WebDAV client:** [`libdav`](https://docs.rs/libdav) 0.12. It is async (tokio and hyper), ISC-licensed, funded by NLnet, and has been in active use since 2023. It covers discovery, `sync-collection`, `calendar-multiget` and `calendar-query`, and conditional PUT and DELETE.
- **iCalendar, recurrence, VTIMEZONE and Reminders:** [`ical-rs`](https://docs.rs/ical-rs) 0.7 (library name `ical`, from pimalaya), with the `tzdb` feature on. It is the only candidate that does all of the following:
  - keeps the original bytes intact on a round trip
  - expands a whole Series (RRULE, RDATE and EXDATE plus RECURRENCE-ID Overrides) into instants through the calendar's own VTIMEZONE
  - computes VALARM firing times per Occurrence

  The risk is that it is four months old, has one maintainer and is written with AI assistance. Our fallback is to pin `calcard` 0.3.14 or fork it.
- **Time zones:** `jiff`, which `ical-rs` already pulls in with `tzdb`. No separate `chrono-tz` or `rrule` dependency.
- **Do not use:**
  - `icalendar` (hoodie): on a round trip it writes fresh `UID`/`DTSTAMP` into VTIMEZONE and VALARM.
  - `rrule`: no release since 2025-04-20, and no VTIMEZONE or RECURRENCE-ID support.
  - `ical` (Peltoche): archived.
  - `calcard` beyond 0.3.14: development moved into Stalwart under AGPL-3.0, with `publish = false`.
  - `fast-dav-rs`: LGPL-3.0.

## What the core needs

These requirements come from ADR 0001 (the Rust core owns CalDAV, iCalendar and the local store) and from GLOSSARY.md:

1. **Talk to CalDAV.** We need:
   - discovery from a bare host (RFC 6764)
   - the calendar home set and the list of Calendars per Account
   - incremental sync with `DAV:sync-collection` (RFC 6578 §3.2), falling back to ETag listing
   - bulk fetch with `CALDAV:calendar-multiget` (RFC 4791 §7.9)
   - writes guarded by `If-Match`/`If-None-Match`, so that a concurrent server change is never silently overwritten

   RFC 4791 §3.2 stores a Series and all its Overrides as one calendar object resource, so every fetch and write happens per Event.
2. **Round-trip iCalendar losslessly.** RFC 5545 §3.2.20 says "Applications MUST preserve the value data for x-name and iana-token values that they don't recognize". Nextcloud, Apple and Thunderbird all put `X-` properties and parameters on Events, ATTENDEEs and VALARMs, and we PUT the whole resource back after an edit.
3. **Expand a Series into Occurrences.** That means RRULE (§3.8.5.3), RDATE (§3.8.5.2) and EXDATE (§3.8.5.1), with the RECURRENCE-ID Overrides (§3.8.4.4) replacing their slots. Expansion has to be done in the Event's own time zone, which comes from the VTIMEZONE the calendar carries (§3.6.5) or from IANA when that is missing.
4. **Reminders.** Every Occurrence needs the instant at which its VALARM fires (RFC 5545 §3.6.6), and the alarm set of an Override has to replace the series' alarm set.
5. **Invitations and Replies.** Under CalDAV scheduling, an attendee replies by changing their own `PARTSTAT` and PUTting the resource back, and the server does the iTIP work (RFC 6638 §3.2.2 and §3.2.2.1). So the core needs read and write access to ATTENDEE, ORGANIZER and PARTSTAT. It does not need an iTIP or iMIP engine.

## CalDAV / WebDAV clients

| Crate | Latest (date) | First release | Licence | Model | Verdict |
|---|---|---|---|---|---|
| `libdav` | 0.12.0 (2026-12-07) | 2023-03-27 | ISC | async, hyper 1 + tokio, tower `Service` | **Recommended** |
| `io-webdav` (pimalaya) | 0.14.0 (2026-11-24) | 2026-07-17 | MIT OR Apache-2.0 | I/O-free coroutines + blocking client | Alternative |
| `fast-dav-rs` | 0.19.0 (2026-10-04) | 2025-10-19 | LGPL-3.0 | async | Licence unsuitable for a statically linked app |

Sources: the crates.io API (`/api/v1/crates/<name>`) for versions, dates and licences, and the `Cargo.toml` and `src/` of each published crate.

### libdav

- **Scope**, from [`src/lib.rs`](https://git.sr.ht/~whynothugo/libdav/tree/main/item/src/lib.rs) and the module list in 0.12.0:
  - `CalDavClient` wraps a `WebDavClient`.
  - `caldav/` has `find_calendar_home_set`, `find_calendars`, `get_calendar_resources`, `list_calendar_resources` (which takes a `TimeRange`), `get_user_address_set`, `create_calendar` and `get_supported_components`.
  - `dav/` has `sync_collection`, `put_resource`, `delete`, `get_etag`, `propfind`, `get_properties` and `set_property`.
- **Discovery:** `sd.rs` implements RFC 6764 (SRV and TXT records, then the well-known URI) and provides `CalDavClient::bootstrap_via_service_discovery`.
- **Sync:** `dav/sync_collection.rs` implements RFC 6578. It surfaces an invalid `DAV:valid-sync-token` as `WebDavError::PreconditionFailed`, which tells the caller to do a full resync.
- **Fetch:** `get_calendar_resources` "uses `calendar-multiget`. When no hrefs are specified, uses `calendar-query`" (source comment in `src/caldav/get_calendar_resources.rs`).
- **Conditional writes:** `put_resource.rs` sends `If-Match: <etag>` on update and `If-None-Match: *` on create, and `delete.rs` sends `If-Match`.
- **Auth and transport:**
  - The client is generic over a tower `Service`. Basic auth is a `tower_http::auth::AddAuthorization` layer, as shown in the docs in `src/dav/mod.rs`.
  - It depends on hyper 1, hyper-rustls, tokio and roxmltree (`Cargo.toml`). Tauri already runs a tokio runtime.
- **Not covered:** `getctag`. It is non-standard, but any property can be read with `GetProperty`. Scheduling is covered only as far as `calendar-user-address-set` (`get_user_address_set`). There is no schedule inbox or outbox handling, which we don't need for Replies (see requirement 5).
- **Maintenance:**
  - 30 releases between 2023-03-27 and 2026-12-07.
  - 38 commits in the last 90 days and 4 committers in the last year, measured with `git log` on the upstream clone. The last commit is dated 2026-12-08.
  - It is part of the NLnet/NGI0-funded pimsync project (README).
  - Reverse dependencies on crates.io: `vstorage`, `cfait`, `caldir-provider-caldav`, `ibridge-dav` and `vespetrel-dav`.
- **Caveats:**
  - The API is still 0.x and breaks between minors (0.11 to 0.12 in Dec 2026).
  - The edition is 2024 and the MSRV is 1.86 (`Cargo.toml`).

### io-webdav

- **Scope:** CalDAV and CardDAV, plus current-user-principal and home-set discovery that surfaces redirects instead of following them. It also has sync-collection with multiget, Basic and Bearer auth, and a blocking client over rustls (README "Features"). Its modules are `rfc4791`, `rfc4918`, `rfc5397`, `rfc6352` and `rfc6578`, with no RFC 6764 module.
- **Maintenance:**
  - It was created on 2026-07-17 and has had 18 releases since.
  - It has 1 author, 52 commits in 90 days and 2 GitHub stars.
  - pimalaya's [AI policy](https://github.com/pimalaya/.github/blob/master/AI_POLICY.md) says its projects are developed with Claude Code, and each change is verified against the RFC by the maintainer.
- **Why it is not the pick:** it is blocking or sans-I/O rather than async, and it is much younger. It is the natural fallback if libdav's API churn becomes a problem.

## iCalendar parse and serialize

| Crate | Latest (date) | Licence | Lossless round trip | Series expansion with Overrides | VTIMEZONE | VALARM firing | Status |
|---|---|---|---|---|---|---|---|
| `ical-rs` (pimalaya) | 0.7.3 (2026-11-20) | MIT OR Apache-2.0 | **Byte-identical** (verified) | Yes, to instants (verified) | Yes; IANA fallback via `jiff` with `tzdb` | Yes (verified) | Active, young |
| `calcard` | 0.3.14 (2026-09-15) | Apache-2.0 OR MIT | Semantic: keeps X-props and params, but re-folds lines and reorders RRULE parts (verified) | Yes, via `expand_dates` (verified) | Yes, plus a Windows zone-name map, via `chrono-tz` | No helper | **Standalone repo archived** |
| `icalendar` (hoodie) | 0.17.17 (2026-10-26) | MIT/Apache-2.0 | **No:** adds `UID` and `DTSTAMP` to VTIMEZONE, STANDARD, DAYLIGHT and VALARM, and reorders properties (verified) | Only through the `rrule` crate | No VTIMEZONE model (`src/lib.rs:75` TODO) | No | Active |
| `caldata` | 0.19.1 (2026-11-24) | Apache-2.0 | Strict parser by design | Yes (vendored rust-rrule) | Via `chrono-tz` and `vtimezones-rs` | No | Active, young |
| `ical` (Peltoche) | 0.11.0 (2024-03-13) | Apache-2.0 | n/a | No | No | No | Archived (GitHub `archived=true`) |

### ical-rs

- **Design** (crate docs in `src/lib.rs`):
  - It has two layers. `IcalCst` is a "byte-faithful syntax tree … reproducing the wire bytes exactly", and `Ical` is a decoded model.
  - Its parameter and value enums have an `Unknown` arm "so anything outside the model survives".
  - It covers RFC 5545, 6638, 7529, 7953, 7986, 9073, 9074 and 9253.
  - `parse_recovering` keeps components it cannot structure as opaque bytes instead of dropping the whole calendar.
- **Recurrence:**
  - `IcalRecurSet` walks DTSTART plus RRULE and RDATE, minus EXDATE and EXRULE, with RECURRENCE-ID Overrides applied.
  - `IcalRecurTimeline::of_uid(components, uid, zones).expand(from, until)` places each Occurrence on instants, start and end, inside a window (`examples/recurrence.rs`). Expansion works in local wall-clock time, as RFC 5545 expects.
- **Time zones:**
  - `IcalTz::of_components` / `of_calendar` resolve offsets from the calendar's own VTIMEZONE, and report gaps and folds explicitly (`examples/time_zones.rs`).
  - The `tzdb` feature adds a bundled IANA database through `jiff/tzdb-bundle-always` for TZIDs that have no VTIMEZONE, and a Windows zone-name table (`src/tzdb.rs`, `src/tzdb/windows.rs`).
- **Reminders:** `IcalAlarms::of_uid(...).firings(from, until, floating)` lists VALARM firing instants per Occurrence, with Overrides honoured and `acknowledged` exposed (`src/alarm.rs`).
- **Invitations:** there are typed `ATTENDEE`, `METHOD` and `PARTSTAT` properties and parameters (`src/prop/attendee.rs`, `src/tree/param/partstat.rs`).
- **Maintenance and risk:**
  - The first release was 0.1.0 on 2026-08-08. There have been 14 releases since, the latest being 0.7.3 on 2026-11-20.
  - It has 1 author and 40 commits in the last 90 days.
  - It has 10 reverse dependencies, all but `tcal`, `carillon` and `sorane-mark` from pimalaya itself.
  - It is developed with Claude Code under the AI policy linked above.
  - The source is about 31.5k lines of Rust with a corpus test suite (`tests/corpus`).
  - The MSRV is 1.89 and the edition is 2024.

### calcard

- **Status:**
  - The GitHub repo is archived (`archived=true`). Its last commit is ["Development moved to Stalwart repository"](https://github.com/stalwartlabs/calcard/commit/ef896a8) (2026-10-26), and the README says "`calcard` 0.3.14 is the last version published from here."
  - The in-tree copy in `stalwartlabs/stalwart/crates/calcard/Cargo.toml` is at version 1.2.4 with `license = "AGPL-3.0-only OR LicenseRef-SEL"` and `publish = false`.
  - So the MIT/Apache line is frozen at 0.3.14. Fixes after that point are AGPL-only, which we cannot pull into tca.
- **Function:** functionally strong. It was proven in production inside the Stalwart server, and the probe expanded our Series with its Override and EXDATE correctly. It has no VALARM-firing helper, though, and depends on `chrono` and `chrono-tz`.

### icalendar (hoodie)

It is a builder-first crate. Parsing it and re-serializing an unmodified Nextcloud-style calendar produced the following (see the probe):

- a new random `UID` and the current `DTSTAMP` in each of VTIMEZONE, DAYLIGHT, STANDARD and VALARM (RFC 5545 §3.6.5 defines no UID on VTIMEZONE)
- reordered properties, because properties are stored in a `BTreeMap` (`src/components.rs:31`)

That breaks requirement 2. The crate has no VTIMEZONE model (`// TODO Calendar TimeZone VTIMEZONE STANDARD DAYLIGHT` at `src/lib.rs:75`), and its recurrence comes from the `rrule` crate behind a feature.

## Recurrence and time zones

| Crate | Latest (date) | Licence | Notes |
|---|---|---|---|
| `rrule` | 0.14.0 (2025-04-20) | MIT OR Apache-2.0 | No commits since 2025-04-20, 36 open issues. `RRuleSet` has rrule, exrule, rdate and exdate (`src/core/rruleset.rs`) but nothing for RECURRENCE-ID. Its `Tz` is only `Local` or `chrono_tz::Tz` (`src/core/timezone.rs`), so there is no VTIMEZONE. `caldata` and `calcard` both vendor a fork of it rather than depend on it. |
| `recurrence` | 0.15.0 (2026-06-23) | MIT OR Apache-2.0 | A single release from the libdav author with no commits since, so it is dormant. |
| `occur` | 0.2.1 (2026-12-10) | Apache-2.0 | First published 2026-12-02. Too new to judge. |
| `jiff` | 1.1.1 (2026-12-09) | Unlicense OR MIT | A 1.x stable date-time library with IANA zones (system or bundled). `ical-rs` uses it with `tzdb`. It cannot read VTIMEZONE itself, which is `ical-rs`'s job. |
| `chrono-tz` | 0.10.4 (2025-07-11) | MIT OR Apache-2.0 | A compiled-in IANA database for `chrono`. It is only needed if we pick `calcard`. |

## Probe

The probe was a scratch binary that depended on `ical-rs =0.7.3` (with `tzdb`), `calcard =0.3.14` and `icalendar =0.17.17` (with `recurrence`). It fed each crate one Nextcloud-style calendar containing:

- a `Europe/Berlin` VTIMEZONE
- a weekly Series of `COUNT=4` starting 2026-10-20 09:00, with an EXDATE on 2026-11-03 and an Override that moves 2026-10-27 to 14:00
- an ATTENDEE with `CN="Doe, Jane"` and the parameter `X-NC-GROUP-ID`
- `X-MOZ-LASTACK` and `X-CUSTOM;X-FOO=bar`
- a 15-minute VALARM carrying `X-APPLE-DEFAULT-ALARM`

Results:

- **ical-rs:**
  - `IcalCst::parse(raw).to_string() == raw` was true.
  - The decode-and-encode cycle kept all X-params and X-props.
  - The timeline gave 2026-10-20 07:00Z, 2026-10-27 13:00Z (the Override) and 2026-11-10 08:00Z. That is correct across the end of daylight saving time on 2026-10-25, and the EXDATE is dropped.
  - Alarms fired at 06:45Z on 10-20 and 07:45Z on 11-10. The Override has no VALARM, so no alarm fired for it, which is correct.
  - Setting SUMMARY through `prop_mut::<SUMMARY>().set_text` changed exactly that one line.
- **calcard:** it kept all X-data, re-folded long lines at 75 octets (valid under RFC 5545 §3.1) and reordered `BYMONTH`/`BYDAY`. `expand_dates` gave the same three Occurrences, with the Override's own DTEND.
- **icalendar:** it kept X-data but injected `UID` and `DTSTAMP` into 4 sub-components and reordered properties.

## Recommendation

Use **`libdav`** for the CalDAV transport and **`ical-rs` (with `tzdb`)** for the iCalendar model, Series expansion, VTIMEZONE resolution and Reminder times. Both are permissively licensed and actively maintained, and between them they cover requirements 1 to 5 without `rrule` or `chrono-tz`.

Hide the iCalendar layer behind our own module seam: the core's Event, Series, Occurrence and Reminder types are built from the parsed resource. That keeps `ical-rs`'s youth contained. If it stalls, `calcard` 0.3.14 can be pinned or forked behind the same seam, since it is MIT/Apache and does the same expansion. Keep the raw resource bytes, or the `IcalCst`, in the local store next to the ETag, and write edits back through the CST so that untouched bytes survive.

## What we would have to write ourselves

- **Sync engine.** This covers:
  - the per-Calendar sync-token and ETag bookkeeping
  - a full resync on an invalid sync token
  - mapping `href` to `UID` to resource
  - the conflict policy when `If-Match` fails (412)
  - the offline outbox of pending writes

  libdav supplies only the individual requests.
- **Account bootstrap UX on top of discovery.** That means trying RFC 6764 first, then falling back to server-specific paths for Nextcloud (`/remote.php/dav`), SOGo and Posteo when SRV and the well-known URI are missing. It also covers credentials stored in the OS keychain, which needs a separate crate (for example `keyring`) and is outside this ticket.
- **Domain mapping.** This turns the `ical` model into Event, Series, Occurrence and Override, and back:
  - Editing "this Occurrence" means creating or updating a RECURRENCE-ID Override.
  - Editing "this and following" means splitting the Series: setting UNTIL on the old RRULE and creating a new UID, or using `RANGE=THISANDFUTURE`, which servers support unevenly.
  - Deleting "this Occurrence" means adding an EXDATE.

  None of the crates offers these edit operations.
- **Occurrence index and cache.** We need to expand each Series for the visible window and for the Reminder look-ahead, and store or invalidate the results in the local store.
- **Reminder scheduler.** It turns firing instants into OS notifications, handles snooze and dismiss, and decides whether to write `ACKNOWLEDGED` or `X-MOZ-LASTACK` back.
- **Reply flow.** We need to find the user's own ATTENDEE through `calendar-user-address-set` (libdav `get_user_address_set`), set its PARTSTAT, and PUT the resource with `If-Match`, leaving iTIP to the server (RFC 6638 §3.2.2.1).
- **VTIMEZONE emission for new Events.** When we create an Event in an IANA zone, we have to write a VTIMEZONE for it. `ical-rs` `tzdb` describes itself as covering "the VTIMEZONE a document naming a zone owes" (`src/tzdb.rs`), but we should confirm the exact API during implementation.

## Open questions raised

- **Posteo and RFC 6638.** Does Posteo's CalDAV server support server-side scheduling (RFC 6638)? Nextcloud and SOGo are known to, but we did not verify either against a live server. If Posteo does not, a Reply would need iMIP (sending email), which is outside the core as designed.
- **Accepting ical-rs as a dependency.** Are we OK depending on a 0.x, single-maintainer, AI-assisted crate for the iCalendar core, on the condition that it sits behind our own seam? Or would we rather fork `calcard` 0.3.14 from the start?
