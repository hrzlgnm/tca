# Clockodo API for a read-only Time entry lane

Research for issue #15. Researched 2026-12-13.

**Sources.** Clockodo's official OpenAPI document is the main source:

- It is published at <https://docs.clockodo.com/openapi.yaml>, with `info.version: '2026-12-09'`. The Redoc page <https://docs.clockodo.com/> renders it.
- Clockodo moved its API docs there in August 2025. The old pages under `clockodo.com/en/api/...` now redirect (301) to docs.clockodo.com ([blog post](https://www.clockodo.com/en/blog/new-api-documentation-for-clockodo/)).

Below, "spec" means that OpenAPI file. Its top-level description is shown on <https://docs.clockodo.com/> under "Clockodo REST API".

Other sources:

- the public OAuth metadata at <https://my.clockodo.com/.well-known/oauth-authorization-server>
- the terms at <https://www.clockodo.com/en/terms-and-conditions/>
- crates.io

No Clockodo account was logged in to, and no authenticated request was made.

**Scope.** The user's own Time entries are 15-minute blocks that start on quarter-hour boundaries. They do not use Clockodo's running clock, so the clock endpoint and faster polling while a timer runs are out of scope for v1. What the spec says about rounding and alignment is covered under [Rounding and quarter-hour alignment](#rounding-and-quarter-hour-alignment).

## Short answer

- **Endpoint.** `GET https://my.clockodo.com/api/v2/entries?time_since=…&time_until=…&filter[users_id]=<own id>&enhanced_list=1&items_per_page=1000`.
  - `v2` is the only version of the entries resource in the current spec.
  - Get your own user id once from `GET /api/v4/users/me`.
- **Auth headers.** There are two ways to authenticate:
  - API key: `X-ClockodoApiUser: <email>` with `X-ClockodoApiKey: <key>`, or HTTP Basic with the same two values. Both must be sent with `X-Clockodo-External-Application: <app name>;<contact email>`.
  - OAuth 2.0: Authorization Code with mandatory S256 PKCE, then `Authorization: Bearer …`. Public clients (`none`) and dynamic client registration are supported, and the `X-Clockodo-External-Application` header is then not needed.
- **Labels.** The display fields are only returned when `enhanced_list=1` is set:
  - `text`
  - `customers_name`
  - `projects_name`
  - `services_name`

  `billable` is always returned. With `enhanced_list=1` the endpoint has its own limit of 300 requests per 15 minutes per user.
- **No change feed.** The spec has no ETag, no `If-Modified-Since`, and no filter on `time_last_change`. Webhooks exist (`entry.created`, `entry.updated` and `entry.deleted`), but they POST to a public HTTPS URL, which a desktop app does not have. So refetch the visible window by polling.
- **Rounding.** Clockodo neither enforces nor exposes quarter-hour alignment on stored entries. Rounding exists only as report parameters on `GET /v2/entrygroups`. Entries come back with whatever start and end the user saved, so tca must not assume alignment.
- **Rust.** There is no Rust client library. Use `reqwest` and `serde` in the Rust core, with types written by hand (or generated) from `openapi.yaml`.

## Authentication

### API key

- Each user has personal API access, limited by that user's access rights. **The key is under the menu item "Personal data"** in the Clockodo account (spec → Authentication → API key authentication; also the `BasicAuth` security scheme).
- **Changing the Clockodo password invalidates the API key.** Integrations must then be updated with the new key (spec → API key authentication).
- The credentials can be sent in either of two ways (spec → HTTP Basic authentication; Clockodo API headers; `securitySchemes.User`/`Key`):
  - HTTP Basic: `Authorization: Basic base64(<email>:<API key>)`
  - Clockodo headers: `X-ClockodoApiUser: <email>` together with `X-ClockodoApiKey: <API key>`
- **Client identification.** Every request authenticated by API key must also send `X-Clockodo-External-Application: [name of application or company];[email address]`. The email is "a technical contact person" (spec → Client identification; `securitySchemes.ExternalApp`).
  - The global `security` requirement in the spec lists two options for API-key access: `BasicAuth` + `ExternalApp`, or `User` + `Key` + `ExternalApp`. `ExternalApp` is part of both.
  - Example from the spec: `X-Clockodo-External-Application: Clockodo;admin@clockodo.com`.
- Error messages and formatted dates can be localised with `Accept-Language: en|de|fr` (spec → Localization).

### OAuth 2.0

From the spec (Authentication → OAuth 2.0):

- Only the Authorization Code flow with refresh tokens is supported. PKCE with `code_challenge_method=S256` is mandatory, and `client_credentials` is not supported.
- Tokens are sent as `Authorization: Bearer …`, and requests made with them do not need `X-Clockodo-External-Application`.
- An OAuth authorization **survives password changes** and stays valid until it is revoked.
- Scopes follow the pattern `[resource]:read|write`. For this lane the likely ones are `entries:read` and, presumably for `/v4/users/me`, `users:read`. `full_access` also exists.
  - The spec does not say which scope each endpoint needs. Its scope list is at `components.securitySchemes.OAuth2`.
- Clients are provisioned either by Dynamic Client Registration (`POST /oauth/register`) or by a Client ID Metadata Document (the `client_id` is an HTTPS URL).

The [metadata document](https://my.clockodo.com/.well-known/oauth-authorization-server) lists these endpoints:

- `authorization_endpoint` <https://my.clockodo.com/oauth/authorize>
- `token_endpoint` <https://my.clockodo.com/token>
- `registration_endpoint` `/oauth/register`
- `revocation_endpoint` `/revoke`

It also gives:

- `grant_types_supported: ["authorization_code","refresh_token"]`
- `code_challenge_methods_supported: ["S256"]`
- `token_endpoint_auth_methods_supported` including `"none"`, which means public clients such as a desktop app without a secret are possible
- `client_id_metadata_document_supported: true`

Users can revoke connections under *Add-ons* in their Clockodo account (spec → Clockodo MCP Server → Security Recommendations).

**Not documented:** which redirect URIs a dynamically registered client may use. Neither source says whether loopback (`http://127.0.0.1:<port>`) or private-scheme redirects (RFC 8252) are accepted.

## Fetching Time entries

### `GET /api/v2/entries`

Spec: `paths./v2/entries.get` (operationId `getEntriesV2`). The base URL is `https://my.clockodo.com/api` (spec `servers`).

| Parameter | Notes (spec) |
| --- | --- |
| `time_since` (required) | "Start of the period (ISO 8601, UTC)", e.g. `2026-11-01T00:00:00Z` |
| `time_until` (required) | "End of the period (ISO 8601, UTC)" |
| `filter[...]` | `deepObject` style. The keys are `users_id`, `customers_id`, `projects_id`, `subprojects_id`, `services_id`, `lumpsum_services_id`, `billable` (`0`/`1`/`2`/`12`), `budget_type`, `text` and `texts_id`. **If `users_id` is omitted, "entries of all users visible to the current user are returned"** |
| `enhanced_list` | boolean, adds the display fields listed below |
| `items_per_page` | 1–1000 |
| `page` | ≥ 1 |
| `calc_also_revenues_for_projects_with_hard_budget` | not needed for this lane |

**Pagination** (spec → Page-by-page output, and the response schema). The response has `paging { items_per_page, current_page, count_pages, count_items }` and `entries: EntryV2[]`. Fetch further pages with `page=` until `current_page == count_pages`.

**Response, `EntryV2`.** This is a union discriminated by `type`. The subtypes are:

- time entries: `EntryV2TimeManual`, `EntryV2TimeStopped` and `EntryV2TimeRunning`
- lump-sum entries: `EntryV2LumpsumValue` and `EntryV2LumpsumService`

Fields on time entries (`EntryV2TimeBase` plus the subtypes):

| Field | Type | Notes |
| --- | --- | --- |
| `id` | int | |
| `users_id` | int | |
| `customers_id` | int | always set |
| `projects_id` | int \| null | |
| `subprojects_id` | int \| null | |
| `services_id` | int | |
| `texts_id` | int \| null | |
| `text` | string \| null | **only with `enhanced_list=true`** |
| `customers_name` | string | only with `enhanced_list=true` |
| `projects_name` | string \| null | only with `enhanced_list=true` |
| `subprojects_name` | string \| null | only with `enhanced_list=true` |
| `services_name` | string | only with `enhanced_list=true` |
| `billable` | int | `-1` NotAvailable, `0` NotBillable, `1` Billable, `2` Billed (`ApiEntriesV2_Billability`) |
| `time_since` | date-time (UTC) | |
| `time_until` | date-time | null only for a running entry |
| `duration` | int (seconds) | null only for a running entry |
| `clocked` | bool | |
| `time_clocked_since` | date-time \| null | |
| `clocked_offline` | bool | |
| `time_insert` | date-time | |
| `time_last_change` | date-time | |
| `time_last_change_work_time` | date-time | |
| `test_data` | bool | |
| `revenue`, `hourly_rate` | number | only with `enhanced_list` and enough access rights |

Lump-sum entries (`EntryV2LumpsumValue`/`EntryV2LumpsumService`) have a `time_since` and a nullable `time_until`, but no duration. They are amounts, not spans of work. The lane should skip them and keep only the `EntryV2Time*` types.

**Lookups without `enhanced_list`.** The names can be resolved from cached lists:

- `GET /v3/customers` (≤ 5000 per page)
- `GET /v4/projects`
- `GET /v3/subprojects`
- `GET /v4/services`

`text` is a different matter. The only other text source is `GET /v3/entriesTexts`, which is a search endpoint (`mode` = `add|edit|reports`, `term`, `items` ≤ 800). It is not a lookup by id. So **`enhanced_list=1` is the practical way to get the text.**

### Range semantics and entries that cross midnight

- The spec describes `time_since`/`time_until` only as "Start/End of the period". **It does not say whether an entry that only overlaps the period is returned, or only entries that start inside it.**
- Every Time entry is a single record with one `time_since` and one `time_until`, all in UTC. The schema has no per-day split and no day field, so an entry that crosses midnight comes back as one record.
- To place entries on days in the user's display zone, tca must convert to local time and clip them itself.
- To be safe whichever semantics the server uses, query a window one day wider on each side than the visible range, then filter on the client by overlap.

### Own user id

`GET /api/v4/users/me` returns `{ data: UserV3 }` (spec `paths./v4/users/me.get`). Store its `id` and send it as `filter[users_id]`. Without that filter, a user with team-wide rights would see colleagues' Time entries in the lane.

## Rounding and quarter-hour alignment

- **Writes are not aligned.** `POST /v2/entries` accepts any ISO 8601 `time_since`/`time_until` and an integer `duration` ≥ 0 (seconds). The request schema has no granularity or alignment constraint.
- **Reads are not aligned.** Entry times are `date-time` values and `duration` is in seconds. No entry or company field in the spec describes a rounding interval.
- **The only rounding parameters are on the grouped report endpoint.** These are `round_to_minutes` (integer) and `round_per_entry` (boolean) on `GET /v2/entrygroups` (spec `paths./v2/entrygroups.get`). That endpoint is limited to 10 requests per minute and returns grouped totals, not individual Time entries.
- **Consequence for tca.** Quarter-hour alignment is the user's habit, not something Clockodo guarantees. The lane must render arbitrary start and end times correctly. If tca snaps entries to a 15-minute grid, that is a display choice of tca's own. Because whole-hour and half-hour UTC offsets keep quarter-hour boundaries intact, an entry aligned in UTC is also aligned in the display zone (except in the rare zones with 45-minute offsets).

## Limits and change detection

Rate limits (spec → Rate Limits), per authenticated user, with HTTP 429 when exceeded:

| Window | Limit |
| --- | --- |
| 1 min | 900 |
| 15 min | 2,250 |
| 1 h | 4,500 |
| 1 day | 20,000 |

- **Endpoint-specific limits** count on top of the global ones, and they apply to every version of an endpoint:
  - `GET /api/entries` **with `enhanced_list=1`**: 300 requests per 15 minutes
  - `GET`/`PUT`/`DELETE /api/entrygroups`: 10 requests per minute
- **After a 429:** respect `Retry-After` if it is present, and back off exponentially.
- **No conditional requests.** The spec contains no `ETag`, `Last-Modified` or `If-None-Match`/`If-Modified-Since` (searched: no matches).
- **No incremental filter.** `time_last_change` is returned on every entry, but `GET /v2/entries` has no filter on it, so every poll refetches the whole window.
- **Webhooks need a public receiver.** They are set up per company in the Clockodo UI (*Webhooks* menu), and Clockodo POSTs to a target URL that must first be validated (spec → Clockodo Webhooks).
  - The payload carries only the entity id, with no data and no deltas.
  - The entry events are `entry.created`, `entry.updated`, `entry.deleted`, `entry.started` and `entry.stopped` (spec `webhooks`).
  - A local-first desktop app has no publicly reachable HTTPS endpoint, so webhooks do not fit tca.

## Terms for third-party apps

- The [General Terms and Conditions](https://www.clockodo.com/en/terms-and-conditions/) have no clause about the API, third-party applications or automated access.
  - The closest is §2(2): "The customer shall not let any third party use these services" unless agreed otherwise. That concerns customers sharing access, not client software.
  - The terms carry no version date.
- The API's only stated obligations on a third-party client are technical:
  - identify yourself with `X-Clockodo-External-Application` and a technical contact email (API-key auth only)
  - respect the rate limits
- The spec's `info.termsOfService` points to the same T&C page.

## Rust ecosystem

- A crates.io search for "clockodo" ([API](https://crates.io/api/v1/crates?q=clockodo)) returns only [`clockodo-cli`](https://crates.io/crates/clockodo-cli) 0.1.0. It is a CLI that controls the stopwatch, was last updated 2024-01-28, and is not a library.
- So **no maintained Rust client exists.**
- The API is small for our needs: three GETs plus OAuth. Plain `reqwest` with `serde` structs for `EntryV2Time*`, `paging` and `UserV3` is enough.
- The structs can be written by hand from the spec, or generated from `openapi.yaml` and then trimmed.

## Recommendation

1. **Endpoints.** Use these three:
   - `GET /api/v4/users/me`, once after connecting, for the own `users_id`
   - `GET /api/v2/entries` with `time_since`/`time_until` (UTC, the visible range widened by a day on each side), `filter[users_id]=<own id>`, `enhanced_list=1` and `items_per_page=1000`, looping over `page`
   - nothing else
   - Keep only the `EntryV2Time*` types and drop lump-sum entries. Show `customers_name`, `projects_name`, `services_name`, `text` and `billable` as the Time entry's label.
2. **Auth.** For v1, take an API key: the user enters their email and the key from *Personal data*.
   - Send `X-ClockodoApiUser`, `X-ClockodoApiKey` and `X-Clockodo-External-Application: <app-id>;<user-email>`: tca's configured application identifier, then the login email.
   - Superseded by #130: this deliberately deviates from Clockodo's documented `<project>;<project contact email>`. Only the shape follows it; the email half is the connected user's login email, not a project contact.
   - Keep the key in the OS keyring, never in the local store.
   - Expect a 401 after the user changes their Clockodo password, and prompt them to re-enter the key.
   - OAuth with PKCE as a public client is the better long-term choice (scoped `entries:read`, survives password changes, revocable). Adopt it only once redirect-URI support for desktop apps is confirmed.
3. **Polling.** Refetch the visible window when:
   - the view opens or changes range
   - the window gains focus
   - otherwise, every 5 minutes while the app is in the foreground

   One poll costs one request per 1000 entries. At 5-minute intervals that is about 3 requests per 15 minutes, well below the 300-per-15-minutes `enhanced_list` limit. Even at a 1-minute interval it is 15 per 15 minutes. Use `time_last_change` only to skip re-rendering entries that have not changed. Back off on 429 and honour `Retry-After`.
4. **Design constraints.**
   - Time entries are a read-only, refetch-whole-window cache. There is no incremental sync, unlike CalDAV `sync-collection`.
   - Entries are returned in UTC and are never split at day boundaries, so the lane converts and clips per display day.
   - Alignment to quarter hours is not guaranteed by Clockodo, so render arbitrary spans.
   - Without `filter[users_id]` the lane would leak colleagues' entries.
   - The `X-Clockodo-External-Application` header carries the user's login email, not a project contact email (a deliberate deviation, #130).
