# Clockodo API for creating and undoing Time entries

Research for issue #17. Researched 2026-12-13. Builds on the read-only findings in
`research/clockodo-api.md` (branch `research/clockodo-api`, issue #15): base URL, authentication,
the `X-Clockodo-External-Application` header, global rate limits and the `GET /v2/entries` shape
are covered there and not repeated here.

**Sources.**

- "Spec" means Clockodo's OpenAPI document <https://docs.clockodo.com/openapi.yaml>
  (`info.version: '2026-12-09'`), rendered at <https://docs.clockodo.com/>. References like
  `paths./v2/entries.post` point into it; "spec intro" means its `info.description`.
- Official Clockodo help center (support.clockodo.com) and Clockodo blog pages, linked inline.

No Clockodo account was logged in to and no authenticated request was made.

## Short answer

- **Create:** `POST /api/v2/entries` with JSON `{customers_id, projects_id, subprojects_id?, services_id, billable?, time_since, time_until, text?}`. The response is `{entry: EntryV2, stopped?}`; the new id is `entry.id`.
- **Undo:** `DELETE /api/v2/entries/{id}`, answering `{"success": true}`.
- **Pickers:** `GET /api/v3/customers`, `GET /api/v4/projects?filter[customers_id]=…`, `GET /api/v3/subprojects?filter[projects_id]=…` and `GET /api/v4/services`, each with `filter[active]=true`. By default each list holds only the items the current user has access to.
- **Overlaps:** the API documents no overlap check for `POST /v2/entries`. Overlap handling in Clockodo is a UI dialog, and the API's `clear_overlaps` exists only on the clock.
- **Locks:** per-user edit locks (`edit_lock*` on `GET /v4/users/me`) and completed projects block changes. Archived (inactive) customers and projects cannot take new time.
- **Error detail:** the spec gives no entry-specific error codes, only `{error: {code, message, fields}}`.

## Creating a Time entry

### Endpoint and version

`POST /v2/entries` (operationId `createEntryV2`, spec `paths./v2/entries.post`). It is the only
create endpoint for entries in the spec. v2 is the same version as the read endpoint used by the
read-only lane. With OAuth, the scope is `entries:write` (spec
`components.securitySchemes.OAuth2`, "Write time entry data"). A scope covers its resource across
all API versions (spec intro → Scopes).

### Request body

The body is a `oneOf` of three shapes: a time entry, a lump-sum value entry and a lump-sum
service entry. tca needs only the first:

| Field | Required | Type / notes (spec) |
| --- | --- | --- |
| `customers_id` | yes | integer |
| `services_id` | yes | integer |
| `time_since` | yes | date-time, e.g. `2023-02-28T12:00:00Z` |
| `time_until` | yes | date-time |
| `projects_id` | no | integer or null |
| `subprojects_id` | no | integer or null |
| `billable` | no | `BillableWithoutBilled`: `0` not billable, `1` billable |
| `users_id` | no | integer or null. Omit it to book for yourself (see below) |
| `text` | no | string or null, the description |
| `clocked_offline` | no | boolean |
| `duration` | no | integer seconds |
| `hourly_rate` | no | float |
| `time_clocked_since` | no | string |

Notes:

- **`billable` may be silently ignored.** The spec says the value is "Ignored for users without the right 'Set billability of time entries', unless they may edit the entries of the customer or project of the new entry." Without a value, or for such users, "the billability is derived from the default of the subproject, the project or, without a project, the customer." So the billable flag in a Tracking mapping is a *request*, and tca must read back `entry.billable` from the response.
- **`users_id`.** The spec does not describe `users_id` on create. The clock endpoint says "If omitted, the clock of the current user is returned" (spec `paths./v2/clock.get`). By analogy, omitting it should book for the authenticated user, but this is an inference. tca should send nothing, or its own id from `GET /v4/users/me`.
- **Projects.** `projects_id` is optional in the schema. Whether a company allows entries without a project is a company setting: the entry-group error list has `customer_entries_not_allowed` ("Entries without project are not allowed"; spec `components.schemas.EntryGroupUpdateErrorCode`), and the help article ["Do I have to create a project for every customer?"](https://support.clockodo.com/en/help-center/do-i-have-to-create-a-project-for-every-customer) covers this: with the "Track for customers" option in the account settings, entries can be posted to a customer without a project.

### Response

HTTP 200 with `{ "entry": EntryV2, "stopped"?: … }` (spec `paths./v2/entries.post.responses.200`):

- `entry.id` (int64) is the new entry's id. This is what Undo needs. `EntryV2TimeBase` also carries `customers_id`, `projects_id`, `subprojects_id`, `services_id`, `users_id`, `text`, `time_since`, `time_insert`, `time_last_change` and others (spec `components.schemas.EntryV2TimeBase`). A manual entry adds `billable`, `time_until`, `duration` and `clocked: false` (`EntryV2TimeManual`).
- `stopped` is titled "Running clock that has been stopped by adding this clocked-offline entry; classified as a manual entry when it was stopped at zero duration". **Creating an entry can stop the user's running clock.** The spec ties this to "clocked-offline" entries but does not say exactly when an entry counts as one. tca should surface `stopped` to the user, and must not treat it as something Undo can reverse.

### Validation errors

The documented responses for create are 400 (`SimpleErrorResponses`), 401, 403, 404 and 409
(`GeneralErrors`) (spec `paths./v2/entries.post.responses`).

- `SimpleErrors` is `{code: <HTTP status>, message: string, fields?: string[]}` ("Affected fields"). `ApiErrors` is `{type, message, details, path}` (spec `components.schemas`).
- The intro gives the meanings: 400 bad request, 403 insufficient access rights, 404 not found, 409 "A resource with the data already exists" (spec intro → Response codes).
- **No machine-readable reason codes are documented for entries.** Messages can be localised with `Accept-Language` (see the earlier research).
- The bulk endpoint `PUT /v2/entrygroups` does enumerate its rejection codes (`EntryGroupUpdateErrorCode`). These show which rules the server enforces on entry assignments, and the same rules very likely apply to single creates, though the spec does not say so for `POST /v2/entries`:
  - `invalid_customer_project_combination`: "The project does not belong to the customer."
  - `subproject_not_in_project`, `project_has_subprojects` ("so a subproject is required"), `interval_project_requires_subproject`
  - `service_not_allowed`: "The service is not allowed for the customer, project or subproject."
  - `project_completed`, `subproject_completed`, `outside_project_period` ("The entries lie outside the period of the project")
  - `project_access_denied`, `customer_access_denied`, `service_access_denied`: "Missing access rights for adding entries to …"
  - `customer_entries_not_allowed`, `future_coworker`

So tca should show `error.message` (localised) and highlight `error.fields`, and not try to map
codes.

## Deleting a Time entry (Undo)

`DELETE /v2/entries/{id}` (operationId `deleteEntryByIdV2`) takes the int64 path `id` and returns
200 `{ "success": true }`. Its only documented error is 400 `SimpleErrorResponses` (spec
`paths./v2/entries/{id}.delete`). OAuth scope: `entries:write`.

Permissions and limits on delete:

- The spec states no rule for delete beyond the user's rights. API keys are "limited by that user's access rights" (earlier research; spec intro → API key authentication).
- **Edit locks.** The co-worker schema has `edit_lock` ("Defined editing lock for the co-worker. If `edit_lock_period` is set, this is the date calculated from the period for today"), `edit_lock_dyn` (a relative lock of 1, 2, 3, 5, 8, 15, 31, 46 or 91 days, `EditLockDay`) and `edit_lock_period` (`current_month`: "entries before the start of the given period cannot be edited anymore") (spec `components.schemas.UserV3`; `paths./v3/users.post` and `/v3/users/{id}.put` request bodies). Locks are set per co-worker, with `edit_lock_sync` linking them to a company-wide lock. The help page says such locks control "which employees can make changes to already tracked times", that "As an administrator, you can still make all adjustments", and that with a request-based setting a supervisor must approve late changes ([Can I restrict editing of time entries?](https://support.clockodo.com/en/help-center/can-i-restrict-editing-of-time-entries)). Neither source says explicitly whether the lock blocks *creating* or *deleting*. It is safest to assume it blocks both for dates before `edit_lock`.
- **Completed projects.** "Clockodo now blocks completed projects completely for time tracking … a lock applies to all types of time entries on completed projects" and "Users can still edit existing entries, but not their duration or start and end times" ([blog: No time tracking on completed projects](https://www.clockodo.com/en/blog/no-time-tracking-on-completed-projects/)). An Undo right after creation will rarely hit this, but a late undo might.
- Billed entries can no longer be changed freely (`entries_already_billed`, `EntryGroupUpdateErrorCode`), which is again a late-undo risk.
- Deletions show up in the Time journal, which logs when a user created or deleted an entry and when an entry was moved, extended or shortened ([What does the Time journal do?](https://support.clockodo.com/en/help-center/what-does-the-time-journal-do)). So an Undo leaves a trace there: a create followed by a delete.

## Picker lists

All of these are paged lists returning `{paging: {items_per_page, current_page, count_pages, count_items}, data: [...]}`, with `page ≥ 1` and `items_per_page` from 1 to 5000 (spec intro → Page-by-page output, and each endpoint's parameters).

| List | Endpoint | Useful filters (spec) | Item fields |
| --- | --- | --- | --- |
| Customers | `GET /v3/customers` | `filter[active]` ("If omitted, both active and inactive customers are returned"), `filter[fulltext]` | `CustomerV3`: `id`, `name`, `number`, `active`, `billable_default`, `service_assignments: int[]` |
| Projects | `GET /v4/projects` | `filter[customers_id]`, `filter[active]`, `filter[completed]`, `filter[fulltext]` | `ProjectV4`: `id`, `customers_id`, `name`, `active`, `completed`, `billable_default`, `start_date` ("Date when the project becomes available for time tracking"), `deadline`, `count_subprojects`, `service_assignments` |
| Subprojects | `GET /v3/subprojects` | `filter[projects_id]`, `filter[active]` ("only counts as active if its project is active too"), `filter[completed]` ("if it or its project is completed") | `SubprojectV3`: `id`, `projects_id`, `name`, `active`, `completed`, `start_date`, `deadline`, `billable_default`, `service_assignments` |
| Services | `GET /v4/services` | `filter[active]`, `filter[fulltext]` | `ServiceV4`: `id`, `name`, `number`, `active` |

- **Which items a user may book on.** For customers, projects and services, "If omitted [`scope`], only customers/projects/services the current user has access to are returned" (spec, `scope` parameter). The only other scope value, `manageAccess`, is for administrators. The default lists are therefore already access-filtered. The spec does not say whether "access" means the *add* right or any right (report, edit).
  - The precise per-user rights are available from `GET /v2/users/{id}/access/customers-projects` (`CustomerProjectsAccessV2`: `add`, `report` and `edit`, each either general `true` or a map of customer id → `true` or `{projects: {id: true}}`) and `GET /v2/users/{id}/access/services` (`ServicesAccessV2.add`: general, or a map of service id → `true`).
  - `add` is the right that matters for booking.
- **Allowed services.** Customers, projects and subprojects carry `service_assignments` (service ids). The help center says "Services defined at the customer level automatically apply to all associated projects", the same goes from project to subproject, and lower levels may "allow more or fewer services" ([How can I assign services to a project?](https://support.clockodo.com/en/help-center/how-can-i-assign-services-to-a-project)). The server rejects a disallowed service (`service_not_allowed`, above).
  - The spec does not say whether an empty `service_assignments` means "all services allowed". Treat an empty list as unrestricted, and rely on the server's rejection as the backstop.
- **Active and archived.** "Once the customer/project has been archived, no more time can be recorded for it." Archived records keep their entries, and deletion "is irrevocable: All time entries for the customer or project will be permanently removed" ([How do I delete a client or a project?](https://support.clockodo.com/en/help-center/how-do-i-delete-a-client-or-a-project)). Pickers should request `filter[active]=true`, plus `filter[completed]=false` for projects and subprojects.
- **Id stability.** Ids are integer primary keys (`int64`), and the docs say nothing about them being reused or renumbered. Archiving keeps the record and its id. Deleting removes it for good. A stored id can therefore turn **inactive** (archived), **completed**, lose access, or become **404**, but it should not silently point at a different record. Names and numbers are freely editable, so they are labels, not keys.

## Overlaps, future times, locked periods

- **Overlaps are not rejected by default.** Overlap handling in Clockodo is a UI dialog. When a new or edited entry overlaps others, it offers "Resolve overlaps" (shortening or removing the other entries), "Save with overlaps" or "Cancel", and companies can turn on "Allow overlapping entries" so the dialog never appears ([blog, 2026-05-26: Resolve overlapping time entries automatically](https://www.clockodo.com/en/blog/resolve-overlapping-time-entries-automatically/)). The article talks only about the interface.
  - In the API, `POST /v2/entries` has no overlap parameter and documents no overlap error.
  - The only overlap control in the API is `clear_overlaps` on the clock start (`paths./v2/clock.post`: "existing time entries within the resulting period are deleted, entries crossing the clock start are shortened").
  - Conclusion: the API most likely accepts overlapping entries, and tca must detect overlaps itself. It already has the user's Time entries from the read lane.
- **Overlaps and work time.** Overlapping entries are no longer double-counted in work-time accounts (retroactive to 2023-01-01), but project time reports still count each entry ([blog: Correct accounting of overlapping times](https://www.clockodo.com/en/blog/correct-accounting-of-overlapping-times/)). An accidental duplicate created by tca would inflate project hours and billing.
- **Future times.** Neither the spec nor the help pages state any rule against entries in the future. Project and subproject `start_date` ("becomes available for time tracking") and `outside_project_period` imply a project period check, and `future_coworker` rejects entries for co-workers who have not started yet. No limit on future times is documented beyond these.
- **Locked periods.** Edit locks are per co-worker: a date (`edit_lock`), a relative number of days (`edit_lock_dyn`) or `current_month` (`edit_lock_period`). All are readable from `GET /v4/users/me`. Completed projects take no new entries (see above). Neither source names a "closed month" feature for project time other than `edit_lock_period: current_month`.

## Limits

- The global per-user limits apply to writes too: 900/min, 2,250/15 min, 4,500/h and 20,000/day, with HTTP 429 when exceeded (spec intro → Rate Limits).
- The only endpoint-specific limits are `GET /api/entries` with `enhanced_list=1` and `/api/entrygroups`. **There is no extra limit for `POST` or `DELETE /v2/entries`**.
- Clockodo advises: "Design idempotent operations so safe retries are possible after 429" (spec intro). `POST /v2/entries` is not idempotent: it has no idempotency key, and the documented 409 is about existing resources, not request replay. A blind retry after a timeout can therefore create a duplicate.

## Recommendation

1. **Create:** `POST https://my.clockodo.com/api/v2/entries` with `Content-Type: application/json`:

   ```json
   {
     "customers_id": 123,
     "projects_id": 456,
     "subprojects_id": null,
     "services_id": 789,
     "billable": 1,
     "time_since": "2026-12-13T09:00:00Z",
     "time_until": "2026-12-13T10:00:00Z",
     "text": "<Event title>"
   }
   ```

   - Omit `users_id`, `duration`, `hourly_rate` and `clocked_offline`.
   - Store `entry.id` from the response, and reconcile the stored entry with the response's `billable`, which may differ from the request.
   - If `stopped` is present, tell the user their running clock was stopped.
   - On 400/403/404, show `error.message` and mark `error.fields`.
2. **Undo:** `DELETE https://my.clockodo.com/api/v2/entries/{entry.id}`, and expect `{"success": true}`.
   - Offer Undo only for entries tca created in this session, and only while the entry is unchanged: check `time_last_change` with `GET /v2/entries/{id}` first, or just accept the delete.
   - Treat a failure (edit lock, billed, completed project) as "can't undo", and show the server message.
3. **Pickers**, each paged with `items_per_page` up to 5000:
   - `GET /v3/customers?filter[active]=true`
   - `GET /v4/projects?filter[customers_id]=<id>&filter[active]=true&filter[completed]=false`
   - `GET /v3/subprojects?filter[projects_id]=<id>&filter[active]=true&filter[completed]=false`, only when the project's `count_subprojects > 0`
   - `GET /v4/services?filter[active]=true`, narrowed client-side by the most specific non-empty `service_assignments` (subproject, then project, then customer)
   - Optionally, `GET /v2/users/{me}/access/customers-projects` and `/access/services` for the exact `add` rights.
   - Cache the lists, and refresh them when a picker opens. They are cheap and have no special rate limit.
4. **What a Tracking mapping stores:**
   - `customers_id`, `projects_id` (nullable), `subprojects_id` (nullable), `services_id` and the requested `billable` (`0`/`1`, or "use default" = omit)
   - the display names as of the time it was saved, so it can still be labelled after the item is archived or deleted
   - Before booking, re-validate the mapping against the current picker lists. If an id is gone, inactive or completed, mark the mapping stale and ask the user, rather than letting the POST fail.
5. **Design constraints:**
   - **Overlaps:** check overlaps client-side against the already-fetched Time entries, and warn before posting, because the server will not stop duplicates or overlaps.
   - **Edit locks:** read `edit_lock` from `GET /v4/users/me`, and disable tracking of Events that start before that date.
   - **Project period:** respect project and subproject `start_date` and `completed`.
   - **Retries:** never auto-retry a `POST` blindly. After a timeout or 5xx, re-fetch `GET /v2/entries` for the Event's span to check whether the entry was created.
   - **OAuth scopes:** use `entries:write` plus `customers:read`, `projects:read`, `subprojects:read`, `services:read` and `users:read`.

## Open questions

- Does the API (as opposed to the UI dialog) ever reject overlapping entries, for example in companies where "Allow overlapping entries" is off? This is undocumented, and can only be settled by a test against a trial account.
- When does a created entry count as "clocked offline" and stop a running clock (`stopped`)? Is it only with `clocked_offline: true`, or also when the entry overlaps the running clock?
- Do edit locks block create and delete through the API for non-admins, and with which error?
- Does the default access-filtered customer, project and service list mean the *add* right, or any right?
- Does an empty `service_assignments` mean that all services are allowed?
