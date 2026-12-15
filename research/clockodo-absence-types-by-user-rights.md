# Clockodo absence types by user rights — can a client filter AbsenceType 1–15 per user?

**Question (tca issue #128).** tca books absences for the signed-in user only. Can it
learn, before creating an absence, which `AbsenceType` values (enum `1`–`15`) the
current user may book — i.e. filter/limit the offered types by the user's rights?

**Sources (primary only).** Clockodo's OpenAPI document
<https://docs.clockodo.com/openapi.yaml> (`info.version: '2026-12-15'` when fetched;
rendered at <https://docs.clockodo.com/>) — below "spec" means that file, cited as
`paths.…` / `components.schemas.…` — and official help pages at
<https://support.clockodo.com/en/help-center/…>. No blogs or secondary write-ups were
used; the older first-party page <https://clockodo.com/en/api/absences> surfaced in
search was not relied on for any load-bearing claim.

**Answer in one line.** No — no endpoint or field in the public API lists the absence
types a user may book. The type list is a fixed global enum (spec
`components.schemas.AbsenceType`); the only per-user absence fields are coarse
booleans about *other* co-workers' absences (spec `components.schemas.UserV3`). A
client must offer all types and surface the tracker's rejection on create.

## 1. The `/v4/absences` endpoints

### 1.1 `GET /v4/absences` (`getAbsencesV4`, spec `paths./v4/absences.get`)

- **Response:** `{ data: AbsenceV4[] }` (200); generic errors `GeneralErrors`
  (400/401/403/404). `AbsenceV4` is a `oneOf` of `AbsenceHourAbsenceV4` /
  `AbsenceDayAbsenceV4` (spec `components.schemas.AbsenceV4`).
- **`scope` query param** (`components.schemas.AbsenceScope`: `viewableAbsences` |
  `manageableAbsences`): "If omitted, all absences visible to the current user are
  returned (`viewableAbsences`). `manageableAbsences` returns only absences the
  current user can manage." This scopes *which users' absences* come back — it is not
  a per-type entitlement.
- **`filter[users_id]`**: "IDs of users, see `GET /v3/users`. If omitted, absences of
  all users visible to the current user are returned." (`filter` is a `deepObject`
  param, spec `paths./v4/absences.get`.)
- **`filter[type]`** (`AbsenceType`, single, CSV string, or array ≤500): "If omitted,
  absences of all types are returned. Without the right to see absence details, types
  other than home office and work out of office only match absences of the current
  user, of users whose boss the current user is and of users whose absences the
  current user manages." Filtering by type is a *query* filter over existing
  absences; it does not report which types the user may create.
- Other filters (spec `paths./v4/absences.get`): `filter[status]` (`AbsenceStatus`,
  "If omitted, absences of all statuses are returned"), `filter[teams_id]` (team ids,
  `0` = users without team), `filter[users_active]` (active/inactive users),
  `filter[year]` (years the absence starts in, e.g. `2026`).

### 1.2 `POST /v4/absences` (`createAbsenceV4`, spec `paths./v4/absences.post`)

Request body properties (spec `paths./v4/absences.post.requestBody`): `date_since`
(required, date), `date_until` (required, date), `type` (required, `AbsenceType`),
`users_id` (integer ≥1 — whose absence this is), `half_day` (boolean), `count_hours`
(number, hours of overtime reduction), `allow_override` (ids of absences that may be
shortened/deleted to avoid conflicts), `status` (`AbsenceStatus`), `sick_note`
(boolean), `note` / `public_note` (≤512 chars). Response: 200 `{ data: AbsenceV4 }`.

**Documented errors on create** (spec `paths./v4/absences.post.responses`): 400/401/409
`GeneralErrors`; 403 `GeneralErrors` (Forbidden); 404 `GeneralErrors`; and **422**
`{ errors: ApiAbsencesV4Errors[] }` (Unprocessable Entity). The eight absence-specific
422 errors (spec `components.schemas.ApiAbsencesV4Errors`, each with `x-error-category`,
`type` = error `code`, `message`, `path`, `details`):

| `code` (`type`) | `x-error-category` | Example `message` in spec |
| --- | --- | --- |
| `AbsenceCollision` | BadRequest | details carry `colliding_absences` (`AbsenceCollision` schema: `colliding_absences`) |
| `HalfDayAbsenceTooLong` | BadRequest | "Absences of half a day may not extend over several days." |
| `StatusIsForbidden` | Forbidden | (status constellation not permitted for this caller) |
| `FieldsShouldBeEmpty` | BadRequest | details are `FieldsErrorDetails` ("The names of invalid input fields") |
| `CannotManageAbsencesOfUser` | Forbidden | generic example message; i.e. caller may not manage `users_id`'s absences |
| `UntilMustBeInSameYear` | BadRequest | "The \"until\" date must be in the same year as the \"since\" date." |
| `UntilBeforeSinceIsForbidden` | Forbidden | "Until date must be after or equal to the since date." |
| `AbsenceHasToBeDeclined` | Forbidden | "The absence has to be declined first." |

`x-error-category` is a category label in the spec, not the HTTP status; the only HTTP
status the spec attaches to these eight is **422** (`paths./v4/absences.post.responses`
`422`). **No documented error codes a per-type entitlement refusal** — there is no
`type`-not-allowed / `AbsenceTypeIsForbidden`-style entry in `ApiAbsencesV4Errors`.
(The actual wire `code` field for `GeneralErrors` is `errors[].type`, "Unique
identifier of the error", spec `components.schemas.ApiErrors`.)

### 1.3 `/v4/absences/{id}` (spec `paths./v4/absences/{id}`)

`getAbsenceByIdV4` (GET), `updateAbsenceByIdV4` (PUT: same fields as create minus
`users_id`, plus optional `mail_approval_token` — "If given, the update is rejected
unless the token belongs to this absence in its current state and to the current
user"), `deleteAbsenceByIdV4` (DELETE). Update/delete share the same `ApiAbsencesV4Errors`
422 set as create — so `AbsenceHasToBeDeclined` ("The absence has to be declined
first") is the documented guard a client hits when touching an absence that must be
declined first. None of the three returns entitlement information.

### 1.4 What `users_id` / `scope` mean here — and what they don't

- `users_id` on create names the *owner* of the absence. For tca's own-user booking
  it is the signed-in user's id (from `GET /v4/users/me`, §2). Booking *for another
  user* is what `CannotManageAbsencesOfUser` guards.
- `AbsenceV4.{sick_note,count_hours}` visibility (spec
  `components.schemas.AbsenceDayAbsenceV4` / `AbsenceHourAbsenceV4`): "Only with
  access rights for absence administration or in case of own absences." — own
  absences are explicitly a permitted category for these fields; nothing analogous
  restricts `type`.

## 2. `GET /v4/users/me` and `UserV3` (spec `paths./v4/users/me.get` → `{ data: UserV3 }`)

| Field (spec `components.schemas.UserV3`) | Spec description / title | What it permits re absences |
| --- | --- | --- |
| `absence_managers_id` | title "Absence managers IDs", **no description** | IDs of the user's absence managers. The vacation help page lists who may approve: "bosses or team leaders, absence managers, administrators and co-workers with the elevated access right 'Manage absences of co-workers'" ([How do I request vacation days?](https://support.clockodo.com/en/help-center/how-do-i-request-vacation-days)). Direction (managers *of this user* vs users *managed by this user*) is not stated in the spec — see "Unverified" below. |
| `can_generally_see_absences` | "Can see other co-workers' absences?" — "Only editable for co-workers with the role 'worker'" | Visibility of **others'** absences. The Employee access group is granted "an overview of absences, but without details regarding the type of absence" ([What access rights do my employees receive…](https://support.clockodo.com/en/help-center/what-access-rights-do-my-employees-receive-when-they-join-the-company)); help: "Users with advanced permissions—such as admins, absence managers, or team leaders—can always view their employees' absence types", others see a masked "absence" ([What does "absence" mean in the absence planner?](https://support.clockodo.com/en/help-center/what-does-absence-mean-in-the-absence-planner)). This is privacy masking on *reading*, not a bookable-types list. |
| `can_generally_manage_absences` | "Can edit other co-workers' absences?" — "Only editable for co-workers with the role 'worker'" | Editing **others'** absences. Says nothing about booking one's own; a plain worker (false here) still books own absences (below). |
| `role` | `Role`: `worker` \| `owner` ("Administrator") | `worker` vs administrator. No per-type scope; the two `can_generally_*` flags are only editable for `worker`. |
| `access_groups_ids` | array of access-group ids (no absence description) | Membership pointers; resolved via `/v2/accessGroups` (§3), which carries no absence-type field. |
| `nonbusiness_groups_id` | "ID of the nonbusiness group", **deprecated; use v2/usersNonbusinessGroups instead** | Holiday/nonbusiness-day group assignment (§3) — calendar days, not absence types. |

Negative result: **no field on `UserV3` enumerates, allows, or forbids individual
absence types** — searched every property of `components.schemas.UserV3`; the only
absence-related properties are the six above (plus `boss_id`, `teams_id`, edit locks,
which don't concern types). The help center likewise describes own booking
unconditionally: "you can request a new absences by selecting the blue '+ Absence'
button… select the appropriate absence type" and "For standard employees, absences are
initially submitted as requests and then approved by a supervisor"
([How do I request my absences?](https://support.clockodo.com/en/help-center/how-do-i-request-my-absences)).

## 3. Other endpoints/schemas searched for per-user/per-company absence-type entitlements

Searched the full path list of the spec (all of `/v2/…`, `/v3/…`, `/v4/…` plus
`/register`, `/targethours`, `/userreports`) and every schema mentioning "absence".
**No endpoint or field found in any of the following carries bookable absence types:**

- **Work-time regulations / work times:** there is no work-time-regulation *endpoint*
  in the spec at all (searched paths for `regulation` — none; `UserV3.work_time_regulations_id`
  is only an id reference). `/v2/workTimes` + change-requests and `/targethours`
  (target hours) carry hours/intervals only (spec `components.schemas.WorkTimeV2`,
  `TargetHourV1Weekly`-family) — no absence-type field. The help center describes
  work-time regulations as legal-requirement/day-length configuration
  ([Clockodo einrichten: Zeitregeln, Teams und Reporting](https://support.clockodo.com/en/help-center/setting-up-clockodo-time-rules-teams-and-reporting)) — not absence entitlements.
- **Nonbusiness groups/days:** `/v2/nonbusinessGroups`, `/v2/nonbusinessDays/{id}`,
  `/v3/usersNonbusinessGroups` — schemas `NonbusinessGroupV2`, `NonbusinessDayV2`
  (holiday calendar: `nonbusiness_group_id`, `half_day`, day `type`), `UsersNonbusinessGroupV3`
  (`id`, `date_since`, `date_until`, `nonbusiness_groups_id`, `users_id`). Holiday
  *days*, not absence *types*; no per-user bookable-type list.
- **Teams:** `/v3/teams`, `/v3/teams/{id}` (`TeamV3`) — only referenced by
  `filter[teams_id]`; no absence-type or entitlement property.
- **Access groups:** `/v2/accessGroups` (schema `AccessGroupV2`) — properties are
  customer/project/service assignment access (`has_elevated_access`,
  `has_master_data_access`, member ids, etc.); **no absence-type field**. Elevated
  access names appear in spec descriptions (e.g. `manage_users_access`,
  `manage_customers_and_projects`) but the spec exposes no schema enumerating a
  `manage_absences`-style right with per-type scope — searched `elevated` across the
  spec: only those description strings.
- **Company/account settings:** **no `/company`-style GET path exists in the spec**
  (full path list searched) — despite the OAuth scope list mentioning `company`
  (spec top-level description, "Authentication → OAuth 2.0 → Scopes": "`company` and
  `subscription`" are read-only resources). There is no company schema with absence
  configuration, and no `automatic approval` field anywhere in the spec (searched
  `automatic approval` / `company setting` — only the info description matched,
  not a schema). The help center confirms an "Automatic approval" company setting
  exists in the product ("In the company settings under 'Automatic approval', you can
  define which types of absences don't require approval; this applies to all
  co-workers", [How do I request vacation days?](https://support.clockodo.com/en/help-center/how-do-i-request-vacation-days);
  also [Clockodo einrichten…](https://support.clockodo.com/en/help-center/setting-up-clockodo-time-rules-teams-and-reporting), "You can deactivate the release/approval of absence
  types") — but it affects *approval workflow for all co-workers*, is company-wide
  (not per-user), and **is not exposed by any API endpoint found**.
- **Holidays quota/carry:** `/v2/holidaysQuota`, `/v3/holidaysCarry` (schemas
  `HolidaysQuotaV2`, `HolidaysCarryV3`) — vacation-day *balances* per user/year, no
  bookable-type entitlement.
- **Overtime reductions:** `/v3/overtimeReductions` (`OvertimeReductionV3`) — the
  hour-based reduction records behind type `3`; a data endpoint, not an entitlement.

## 4. Fixed global enum vs account-configurable; day vs hour types; `sick_note`

- **Fixed, global, not account-configurable.** `AbsenceType` (spec
  `components.schemas.AbsenceType`) is a static integer enum `1`–`15`:
  1 Holiday from the quota, 2 Special leaves, 3 Reduction of overtime, 4 Sick day,
  5 Sick day of a child, 6 School / further education, 7 Maternity protection,
  8 Home office, 9 Work out of office, 10 Special leaves (unpaid), 11 Sick day
  (unpaid), 12 Sick day of a child (unpaid), 13 Quarantine, 14 Military / alternative
  service, 15 Sick day (sickness benefit). Help: "Currently, you cannot define or save
  your own absence types" ([Can you define your own absence types?](https://support.clockodo.com/en/help-center/can-you-define-your-own-absence-types)).
  Per-company differences exist only in *approval* behaviour (automatic approval, §3),
  for which the API exposes nothing.
- **Day vs hour.** `DayAbsenceType` = `[1,2,4,5,6,7,8,9,10,11,12,13,14,15]`;
  `HourAbsenceType` = `[3]` (spec `components.schemas.DayAbsenceType` /
  `HourAbsenceType`). Type `3` (overtime reduction) is the sole hour-based type:
  in `AbsenceHourAbsenceV4`, `count_hours` is a float ("Amount of hours of overtime
  reduction"), while in `AbsenceDayAbsenceV4` it is `null` (spec
  `components.schemas.AbsenceDayAbsenceV4` / `AbsenceHourAbsenceV4`). Day types carry
  `count_days` ("Working days the absence covers; for overtime reduction 0.5 for a
  single day below the day's target hours, otherwise 1.0") and `half_day`.
- **`sick_note` restriction.** On both `AbsenceDayAbsenceV4` and `AbsenceHourAbsenceV4`:
  "Only with access rights for absence administration or in case of own absences.
  Only for types 4 (SickSelf) and 5 (SickChild). Null in case of other absences."
  (Spec-described `sick_note` is a boolean on create, spec `paths./v4/absences.post`;
  the type-4/5 restriction is stated on the *response* schemas.) Sending `sick_note`
  with a non-4/5 type is the kind of invalid-field constellation the
  `FieldsShouldBeEmpty` error exists for — but the spec does not explicitly map
  `FieldsShouldBeEmpty` to `sick_note`; see "Unverified".

## 5. Conclusion for tca (#128, own-user booking only)

**(a) Per-type filtering by user rights — not implementable from the public API.**
There is no endpoint, schema, or field anywhere in the spec that lists which
`AbsenceType` values the signed-in user may book (§2, §3 negative results). The type
picker must be built from the fixed enum `AbsenceType` 1–15, split day/hour per
`DayAbsenceType`/`HourAbsenceType` (§4). Caveat on top: the spec nowhere states that
some types are *unbookable* by some users for their *own* absences, and no
type-entitlement error exists in `ApiAbsencesV4Errors` (§1.2) — so it is possible
every type is in fact bookable for one's own absences and only approval routing
differs (automatic approval, not API-exposed, §3). Unverified either way; see below.

**(b) Coarse filters that ARE available — and why none gates own booking.**
`can_generally_manage_absences` and `can_generally_see_absences` concern *other*
co-workers' absences ("Can edit/see other co-workers' absences?", spec `UserV3`);
`false` (a standard worker) does not block own booking — the help center has standard
employees requesting their own absences as a matter of course
([How do I request my absences?](https://support.clockodo.com/en/help-center/how-do-i-request-my-absences)).
`role: owner` vs `worker` changes who may *edit* those flags, not bookable types.
`GET /v4/absences?scope=manageableAbsences` scopes listed absences, not creatable
types. So there is no usable coarse on/off switch for own-user booking in the API;
the only documented hard gate is per-request: `users_id` ≠ caller without manage
rights → `CannotManageAbsencesOfUser` (403-category, carried in the 422
`ApiAbsencesV4Errors` set, spec §1.2).

**(c) What the client must do instead.** Offer all 15 types (day types 1,2,4–15 minus
3; hour type 3 with `count_hours`), book with `users_id` = own id from
`GET /v4/users/me`, and surface the tracker's rejection verbatim. The documented
create-time rejections to handle are the 422 `ApiAbsencesV4Errors` codes in §1.2 —
notably `AbsenceCollision` (with `details.colliding_absences`), `HalfDayAbsenceTooLong`,
`UntilMustBeInSameYear`, `UntilBeforeSinceIsForbidden`, `FieldsShouldBeEmpty`
(invalid field combinations, e.g. wrong fields for the chosen day/hour type),
`StatusIsForbidden` (requested `status` constellation not permitted), and — only when
booking for someone else — `CannotManageAbsencesOfUser`. `AbsenceHasToBeDeclined`
applies to update/delete of an absence that must be declined first. If the tracker
ever refuses a *type* for the signed-in user, no primary source documents which code
that produces — the client should display `errors[].type`/`message` generically
(spec `components.schemas.ApiErrors`) rather than invent a type-specific mapping.

## Unverified claims (could not confirm from a primary source)

- **Direction of `absence_managers_id`** (spec gives only the title "Absence managers
  IDs", no description): whether it lists managers *of* the user or users *managed by*
  the user. The help center's approver list (§2) is consistent with the former but does
  not name the API field.
- **Which invalid field combinations produce `FieldsShouldBeEmpty`** (spec gives only
  `FieldsErrorDetails` = "The names of invalid input fields"): e.g. `sick_note` on a
  non-4/5 type, or `count_hours` on a day type, are plausible but not explicitly mapped
  in the spec.
- **Whether any `AbsenceType` is actually unbookable by a given user for their own
  absences**, and if so which error code the create returns. The spec/help center
  document no per-type entitlement and no such error; absence of evidence is not proof
  the server never rejects by type.
- **Whether "automatic approval" per type is reachable via any undocumented endpoint:**
  searched the complete published path list — no company/settings path — but only the
  published OpenAPI document was in scope.
