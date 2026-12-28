# Why the check before each Calendar's sync is slow on SOGo

Question: before each Calendar's sync, tca sends a check request that takes 5.5 s or more on one SOGo server and about 40 ms on Nextcloud. What makes it slow, and what can tca do about it?

Terms follow [GLOSSARY.md](../GLOSSARY.md): Account, Calendar, Subscription, Read-only Calendar, Pending change.

**Short answer.** The cost is `getctag`. SOGo computes it by reading and sorting the modification time of every row the Calendar ever had, deleted ones included, and using one. tca doesn't need it on a server with `sync-collection`, and the privileges in the same request were already read by discovery moments earlier, so the check can go. That removes about 6 of the 13 s a run took. The `sync-collection` REPORT repeats the same query inside SOGo, so about 7 s stay for as long as tca sends a token. The same REPORT without a token skips that query and took about 2 s. The query itself took seconds because the database's cache was smaller than the Calendar; with a larger cache an idle sync run takes under 2 s and no further change in tca is needed ([section 6](#6-cause-found-the-database-cache)).

## Sources and versions read

| What | Source | Revision read |
|---|---|---|
| tca | [hrzlgnm/tca](https://github.com/hrzlgnm/tca) | `fbee6aa2da6e254945070718f09116cb09ff23c4` (0.10.1) |
| SOGo | [Alinto/sogo](https://github.com/Alinto/sogo) | `baca6e5936604f40b0e6bc9fc85044d4e573a7c9` (Dec 2026, as in [server-capabilities.md](server-capabilities.md)) |
| SOPE (SOGo's web and database framework) | [Alinto/sope](https://github.com/Alinto/sope) | `d1db59c146cf77b205e98d58d84197f1f44c57e1` (master, Dec 2026) |
| Nextcloud | [nextcloud/server](https://github.com/nextcloud/server) | `905defa66c7f099d2c58a2fbacdaf65b949d9f1b` |
| Radicale | [Kozea/Radicale](https://github.com/Kozea/Radicale) | `0b56864659260b0af3f453ca8fac61b75f615620` |
| Specs | [RFC 6578](https://www.rfc-editor.org/rfc/rfc6578), [RFC 4918](https://www.rfc-editor.org/rfc/rfc4918), [RFC 3744](https://www.rfc-editor.org/rfc/rfc3744), [caldav-ctag-03](https://github.com/apple/ccs-calendarserver/blob/13c706b985fb728b9aab42dc0fef85aae21921c3/doc/Extensions/caldav-ctag.txt) | as published |

The only server contacted was the slow one, by its user, with the script in section 5. Each claim is marked where it isn't read from source: **measured** (that script, tca's development log, or a local database container) or **inferred**. "Needs probing" marks what only a live request can settle. The version of SOGo, SOPE and the database on the slow server is unknown.

## What the log shows

Measured, from the development log. tca doesn't log single requests, so the check's time is a gap between records.

| On the SOGo server | Runs | Time |
|---|---|---|
| Discovery, 3 requests | 7 | 0.95–1.53 s in total |
| End of discovery to the `sync_push` record | 7 | 5.5–6.9 s |
| Whole run minus its pull | 3 | 5.5–6.4 s |
| Pull with a saved token, nothing fetched, no full reconcile | 2 | 7.2 s and 7.7 s |
| Whole run (without discovery) with such a pull | 2 | 13.2 s each |

- Between discovery and the `sync_push` record tca sends one request, the check, then replays Pending changes ([sync.rs#L426-L454](https://github.com/hrzlgnm/tca/blob/fbee6aa2da6e254945070718f09116cb09ff23c4/core/src/sync.rs#L426-L454)). The replay logged 0 ms with nothing pushed. The gap is therefore the check plus local store work.
- Local work is usually small: the same gap on Nextcloud had a median of about 40 ms. It isn't always: a quarter of those gaps were 0.3 s or longer, and in the last runs of 2026-12-28 it was about 2 s or more on Nextcloud too. Those runs fell inside the long first SOGo pull, so waiting for the shared Store is the likely reason (inferred). The gap is an upper bound, not a request time.
- The idle SOGo runs of 2026-12-23 don't have that problem: no other pull was running, a Nextcloud run just before one of them took 166 ms in total, and the SOGo gap was still 6.0–6.4 s.
- The three runs with a complete `sync_run` record, and so both pull times, are from 2026-12-23. On 2026-12-28 no SOGo run had finished its first sync when these were compared. The first idle run after it did, at 17:47 UTC and with batched fetching (#782), fits: discovery 0.9 s, 7.0 s up to `sync_push`, and a 9.6 s pull that included a full reconcile. The Account was removed and added again in between; that both are the same server and Calendar is inferred from matching discovery results and timings.
- The Calendar is larger than a thousand Events: 5,274 were stored once its first sync finished, on 2026-12-28 at 17:47 UTC. Deleted rows come on top of that and can't be counted from here.

## 1. What tca sends, and what it uses

| When | Request | Asked for |
|---|---|---|
| Start of every Account run | Discovery: 2 × PROPFIND, then PROPFIND Depth 1 on the calendar home | Principal, home, addresses; then type, name, components and `current-user-privilege-set` of every Calendar ([dav.rs#L120-L127](https://github.com/hrzlgnm/tca/blob/fbee6aa2da6e254945070718f09116cb09ff23c4/core/src/dav.rs#L120-L127)) |
| Before each Calendar | **The check**: PROPFIND Depth 0 | `getctag`, `current-user-privilege-set` ([dav.rs#L398-L420](https://github.com/hrzlgnm/tca/blob/fbee6aa2da6e254945070718f09116cb09ff23c4/core/src/dav.rs#L398-L420)) |
| After a push that landed or may have | The check again | Only the ctag is used ([sync.rs#L458-L465](https://github.com/hrzlgnm/tca/blob/fbee6aa2da6e254945070718f09116cb09ff23c4/core/src/sync.rs#L458-L465)) |
| Pull | REPORT `sync-collection` with the saved token | `getetag` ([dav.rs#L608-L641](https://github.com/hrzlgnm/tca/blob/fbee6aa2da6e254945070718f09116cb09ff23c4/core/src/dav.rs#L608-L641)) |
| Full reconcile | PROPFIND Depth 1 | `getetag` |

The app runs discovery before every Account sync ([src-tauri/src/sync.rs#L581-L606](https://github.com/hrzlgnm/tca/blob/fbee6aa2da6e254945070718f09116cb09ff23c4/src-tauri/src/sync.rs#L581-L606)). If it fails for a reason other than a refused login or a broken store, the known Calendars still sync.

**ctag.** Stored in `calendar_sync.ctag` with the token and compared for equality. It has two uses:

1. On a server without `sync-collection`, a changed ctag starts a full reconcile. This is the only change detection there ([sync.rs#L960-L972](https://github.com/hrzlgnm/tca/blob/fbee6aa2da6e254945070718f09116cb09ff23c4/core/src/sync.rs#L960-L972)), and the use ADR 0004 describes.
2. On a server **with** `sync-collection`, a changed ctag also starts a full reconcile, right after the REPORT was applied ([sync.rs#L934-L940](https://github.com/hrzlgnm/tca/blob/fbee6aa2da6e254945070718f09116cb09ff23c4/core/src/sync.rs#L934-L940)). ADR 0004 doesn't mention this. Every remote change thus costs an extra full listing, on every server.

**Privileges.** The check sets the Calendar's read-only flag. For a Read-only Calendar, tca reverts its Pending changes instead of pushing them ([sync.rs#L431-L443](https://github.com/hrzlgnm/tca/blob/fbee6aa2da6e254945070718f09116cb09ff23c4/core/src/sync.rs#L431-L443)). Discovery reads the same property with the same rule and stores the same flag moments before. A write refused with 403 also reverts the Calendar's Pending changes ([push.rs#L178-L188](https://github.com/hrzlgnm/tca/blob/fbee6aa2da6e254945070718f09116cb09ff23c4/core/src/sync/push.rs#L178-L188)).

**Status.** A 401, 403 or 404 on the check stops the Calendar before anything is pushed. The REPORT gives the same 401 and 404, but tca reads its 403 as a stale token ([dav.rs#L661-L666](https://github.com/hrzlgnm/tca/blob/fbee6aa2da6e254945070718f09116cb09ff23c4/core/src/dav.rs#L661-L666)).

**Subscriptions.** A public CalDAV collection gets the check, then a second Depth 0 PROPFIND for its name that also asks for `getctag` and ignores it ([subscription.rs#L389-L411](https://github.com/hrzlgnm/tca/blob/fbee6aa2da6e254945070718f09116cb09ff23c4/core/src/subscription.rs#L389-L411), [dav.rs#L537-L538](https://github.com/hrzlgnm/tca/blob/fbee6aa2da6e254945070718f09116cb09ff23c4/core/src/dav.rs#L537-L538)), then the same pull. The privileges are ignored, since a Subscription's Calendar is always read-only. There is no discovery.

## 2. What SOGo executes

### The check

- **Depth 0** maps to the scope `self`, which reads the requested properties of the folder and nothing else ([dispatcher#L359-L363](https://github.com/Alinto/sope/blob/d1db59c146cf77b205e98d58d84197f1f44c57e1/sope-appserver/NGObjWeb/WebDAV/SoObjectWebDAVDispatcher.m#L359-L363), [SoDAVQuery#L300-L301](https://github.com/Alinto/sope/blob/d1db59c146cf77b205e98d58d84197f1f44c57e1/sope-appserver/NGObjWeb/WebDAV/SoObject+SoDAVQuery.m#L300-L301)). No Event is visited and no quick table is read.
- **`getctag`** calls `davCollectionTag`, which calls `lastModificationDate` ([DAVPropMap#L180](https://github.com/Alinto/sope/blob/d1db59c146cf77b205e98d58d84197f1f44c57e1/sope-appserver/NGObjWeb/DAVPropMap.plist#L180), [SOGoGCSFolder.m#L909-L918](https://github.com/Alinto/sogo/blob/baca6e5936604f40b0e6bc9fc85044d4e573a7c9/SoObjects/SOGo/SOGoGCSFolder.m#L909-L918)). That method selects one column with a descending sort, no filter and `ignoreDeleted: NO`, then uses the first row ([GCSFolder.m#L1825-L1853](https://github.com/Alinto/sogo/blob/baca6e5936604f40b0e6bc9fc85044d4e573a7c9/SOPE/GDLContentStore/GCSFolder.m#L1825-L1853)). The code that would add a `LIMIT` is compiled out ([#L548-L552](https://github.com/Alinto/sogo/blob/baca6e5936604f40b0e6bc9fc85044d4e573a7c9/SOPE/GDLContentStore/GCSFolder.m#L548-L552)), and every row is copied into an array ([#L590-L593](https://github.com/Alinto/sogo/blob/baca6e5936604f40b0e6bc9fc85044d4e573a7c9/SOPE/GDLContentStore/GCSFolder.m#L590-L593)). With combined tables the SQL is:

  ```sql
  SELECT c_lastmodified FROM sogo_store WHERE c_folder_id = <id> ORDER BY c_lastmodified DESC
  ```

  With one table per folder, the `WHERE` is missing and the table holds only that folder.
- **`current-user-privilege-set`** turns the user's roles into privileges ([SOGoObject.m#L447-L457](https://github.com/Alinto/sogo/blob/baca6e5936604f40b0e6bc9fc85044d4e573a7c9/SoObjects/SOGo/SOGoObject.m#L447-L457)). The owner gets the owner role without a lookup ([SOGoUser.m#L1258-L1260](https://github.com/Alinto/sogo/blob/baca6e5936604f40b0e6bc9fc85044d4e573a7c9/SoObjects/SOGo/SOGoUser.m#L1258-L1260)). For anyone else SOGo reads the folder's ACL rows and caches them ([SOGoGCSFolder.m#L1737-L1759](https://github.com/Alinto/sogo/blob/baca6e5936604f40b0e6bc9fc85044d4e573a7c9/SoObjects/SOGo/SOGoGCSFolder.m#L1737-L1759)). Neither depends on the number of Events.

### The REPORT that follows

`davSyncCollection` ([SOGoGCSFolder.m#L1547-L1586](https://github.com/Alinto/sogo/blob/baca6e5936604f40b0e6bc9fc85044d4e573a7c9/SoObjects/SOGo/SOGoGCSFolder.m#L1547-L1586)) runs three queries when a token is sent:

1. **The same `lastModificationDate` query**, in `_isValidSyncToken` ([#L1498-L1536](https://github.com/Alinto/sogo/blob/baca6e5936604f40b0e6bc9fc85044d4e573a7c9/SoObjects/SOGo/SOGoGCSFolder.m#L1498-L1536)). An empty token skips it.
2. The quick table joined with the store, for rows with `c_lastmodified > <token>` that aren't deleted ([#L1262-L1283](https://github.com/Alinto/sogo/blob/baca6e5936604f40b0e6bc9fc85044d4e573a7c9/SoObjects/SOGo/SOGoGCSFolder.m#L1262-L1283)).
3. The store again, for `c_lastmodified > <token> AND c_deleted = 1` ([#L1284-L1293](https://github.com/Alinto/sogo/blob/baca6e5936604f40b0e6bc9fc85044d4e573a7c9/SoObjects/SOGo/SOGoGCSFolder.m#L1284-L1293)).

### What grows with the Calendar

The store's only key is `(c_folder_id, c_name)` ([table template](https://github.com/Alinto/sogo/blob/baca6e5936604f40b0e6bc9fc85044d4e573a7c9/UI/MainUI/OCSStore-mysql.sql#L6-L15), [upgrade script](https://github.com/Alinto/sogo/blob/baca6e5936604f40b0e6bc9fc85044d4e573a7c9/Scripts/sql-update-3.0.0-to-combined-mysql.sh#L82-L91)), so all of these read every store row of the Calendar. Only the ctag query also sorts them and hands them all to SOGo. Deleting an Event keeps its row, marked deleted ([GCSFolder.m#L1278-L1289](https://github.com/Alinto/sogo/blob/baca6e5936604f40b0e6bc9fc85044d4e573a7c9/SOPE/GDLContentStore/GCSFolder.m#L1278-L1289)), until an admin runs `sogo-tool cleanup` ([guide, line 3841](https://github.com/Alinto/sogo/blob/baca6e5936604f40b0e6bc9fc85044d4e573a7c9/Documentation/SOGoInstallationGuide.asciidoc)). The row count therefore only grows, and tca can't see it.

### Is it really the ctag?

Inferred, from two independent comparisons:

- Discovery reads the privileges of the same Calendar and goes through the same login and folder lookup, and its three requests together take about 1 s. The only thing the check adds is `getctag`.
- The idle REPORT takes 7.2–7.7 s. The source predicts the check's query plus two smaller ones, and the numbers fit.

Login, ACL lookups, folder loading, work per Event and the Depth header are thereby ruled out as the main cost.

### Why seconds?

Settled later: a database cache too small for the Calendar, see [section 6](#6-cause-found-the-database-cache). Measured before that in a local MariaDB 11.8 container with SOGo's table, 2 KB of content per row, everything in memory, connection time subtracted:

| Rows in the Calendar | ctag query | With an index on `(c_folder_id, c_lastmodified)` |
|---|---|---|
| 3,000 | under 10 ms | about 0 ms |
| 30,000 | about 70 ms | about 5 ms |
| 200,000 | about 650 ms | about 25 ms |

A missing index and a few thousand rows do **not** explain 5 s on a healthy database. This was a warm cache on one machine; the container leaves out SOGo's own cost per row, network time to the database and slow disks. The slow disk turned out to be the answer, although it seemed a poor fit at first: the REPORT re-reads the same rows two more times and costs only 1–2 s more.

## 3. What the specs say

- **ctag.** The current draft deprecates it in favour of RFC 6578: "Clients MUST NOT rely on this feature to detect changes to collections, instead they MUST support the WebDAV Sync REPORT" ([abstract](https://github.com/apple/ccs-calendarserver/blob/13c706b985fb728b9aab42dc0fef85aae21921c3/doc/Extensions/caldav-ctag.txt)). It isn't needed next to `sync-collection`.
- **`sync-collection`** returns a new token with every report ([RFC 6578 §3.1, §3.2](https://www.rfc-editor.org/rfc/rfc6578#section-3.1)), so no property has to be read first. A server that can't serve an old token must refuse it (`DAV:valid-sync-token`). SOGo and Nextcloud don't, which is why ADR 0004 has the daily full reconcile.
- **`DAV:sync-token`** as a property must exist wherever the report does ([§4](https://www.rfc-editor.org/rfc/rfc6578#section-4)). It is **no cheaper on SOGo**: it maps to the same `davCollectionTag` ([DAVPropMap#L147](https://github.com/Alinto/sope/blob/d1db59c146cf77b205e98d58d84197f1f44c57e1/sope-appserver/NGObjWeb/DAVPropMap.plist#L147)).
- **`current-user-privilege-set`** is a property like any other ([RFC 3744 §5.4](https://www.rfc-editor.org/rfc/rfc3744#section-5.4)). Reading it in discovery's Depth 1 listing is as valid as reading it per Calendar.
- **Depth.** 0 is the cheapest a PROPFIND can ask for ([RFC 4918 §9.1](https://www.rfc-editor.org/rfc/rfc4918#section-9.1)); tca already uses it. The REPORT is defined for Depth 0 only and defaults to it when the header is missing (RFC 6578 §3.2), as tca sends it.

## 4. Options

Requests are for one Calendar after discovery, on a run without changes. "Full reads" counts how often SOGo runs the ctag query. Times are for a whole run on the measured server, about 1.1 s of discovery included, put together from the request times measured in section 5.

| Option | Requests | Full reads on SOGo | SOGo time | Size |
|---|---|---|---|---|
| Today | 2 | 2 (3 after a push) | about 14 s | |
| A. Drop `getctag`, keep asking for privileges | 2 | 1 | about 8.5 s | Small |
| **B. Drop the check, use discovery's privileges** | 1 | 1 | about 8 s | Small to medium |
| C. ctag first, REPORT only when it changed | 1 | 1 | about 7.5 s | Small |
| D. REPORT without a token every time | 1 | 0 | about 3 s | Medium |
| E. Fix the query in SOGo | 2 | 2, but cheap | Probably about 1 s | Outside tca |

On **Nextcloud**, A changes nothing noticeable and B saves one request of about 40 ms per Calendar. `getctag` there is a stored counter ([CalDavBackend.php#L369](https://github.com/nextcloud/server/blob/905defa66c7f099d2c58a2fbacdaf65b949d9f1b/apps/dav/lib/CalDAV/CalDavBackend.php#L369)). On **Radicale**, `getctag` and the REPORT both compute the state of the whole collection ([propfind.py#L567-L576](https://github.com/Kozea/Radicale/blob/0b56864659260b0af3f453ca8fac61b75f615620/radicale/app/propfind.py#L567-L576), [sync.py#L56-L69](https://github.com/Kozea/Radicale/blob/0b56864659260b0af3f453ca8fac61b75f615620/radicale/storage/multifilesystem/sync.py#L56-L69)), so A and B halve that work. On all three, A and B also save the full listing that follows every remote change today.

**A and B: is it safe to lose the ctag?** Yes, as far as the source shows. The ctag-triggered reconcile would only matter where the REPORT misses a change:

- *SOGo, deleted rows purged.* tca misses such a deletion only if it didn't sync between the deletion and the purge. `sogo-tool cleanup` counts in days, so from one day up the 24-hour reconcile is due anyway. `cleanup 0` is the exception; a deletion purged at once would wait for the daily reconcile.
- *Nextcloud, old changes pruned.* Changes are kept for at least 7 days ([server-capabilities.md](server-capabilities.md), N5), so again the daily reconcile is due.
- *SOGo, two changes in one second.* The ctag can't show the second one. The REPORT can: SOGo hands out "now − 1" while the newest change is from the current second ([SOGoGCSFolder.m#L1482-L1486](https://github.com/Alinto/sogo/blob/baca6e5936604f40b0e6bc9fc85044d4e573a7c9/SoObjects/SOGo/SOGoGCSFolder.m#L1482-L1486)).
- *SOGo with `SOGoDAVCalendarStartTimeLimit`.* The REPORT leaves out Events older than the limit. A change to one shows up today through the ctag; without it, at the next daily reconcile. This is the one real loss, and small.

The daily and app-start reconciles of ADR 0004 stay as they are. Servers without `sync-collection` still need the ctag: tca would ask for it only after the REPORT was refused.

**B: is it safe to use discovery's privileges?** They are seconds older, or a few minutes for the last Calendar of a slow run. If a Calendar turns read-only in between, the write is refused with 403 and reverted, as can happen today between check and push. Three details need care: when discovery failed in this run, ask for the privileges alone; and a 403 on the REPORT would no longer be caught by the check, so tca would take it for a stale token and send a second REPORT before failing.

The third is a Calendar the user may no longer *read*. Today the check's 403 stops it before anything is pushed, so its Pending changes stay queued. Without the check the push goes first, and a 403 on a write counts as "this Calendar is read-only": every Pending change of the Calendar is reverted, and an Event created here and not sent yet is hidden. So before reverting on a refused write, tca should ask for the privileges: revert when they say read-only, and keep the changes when that request is refused too.

**C is not safe on SOGo.** A second change within the same second leaves the ctag as it was, and tca would skip the REPORT until another change or the daily reconcile. It also relies on what the ctag draft tells clients not to rely on. It saves little over B on an idle Calendar and is slower than B when something changed.

**D** avoids the ctag query, because SOGo skips the token check when the token is empty, and it returns a complete ETag listing. It is the fastest option for tca on this server, about 2 s against 6.7 s for the REPORT with a token. What it costs:

- One entry per Event on every run, 5,274 here, so it is wrong for servers whose token works well. tca would need a way to tell when to use it.
- The answer names no deletions. tca has to compare it with the Store and confirm each missing Event with a GET, as the reconcile does. In return, no deletion can be missed because of an old token.
- With `SOGoDAVCalendarStartTimeLimit` set, every stored Event older than the limit is missing from the answer. Confirming each with a GET on every run would be far slower than today, so those GETs would have to stay with the daily reconcile.

**What a server admin can do:**

- Give the database enough cache for the Calendars. This was the fix on the measured server ([section 6](#6-cause-found-the-database-cache)).
- Run `sogo-tool cleanup <days> ALL` regularly. This is the supported way and helps if deleted rows are the cause. Clients offline for longer than `<days>` can miss deletions; tca's daily reconcile covers that.
- Add an index on `(c_folder_id, c_lastmodified)`. It cut the ctag query at every size in the container, but SOGo doesn't ship it, so it is the admin's own change to maintain.
- Ask upstream to replace the query with `SELECT MAX(c_lastmodified)`. It would fix the check and the REPORT for every client.

## 5. Recommendation

**Do B.** Send the REPORT without a check, take the read-only flag from the discovery that just ran, and fetch the ctag only when a server refuses `sync-collection`. Before a refused write reverts anything, ask for the privileges (section 4). Drop `getctag` from the Subscription requests too; there it saves two full reads out of three. This follows the ctag draft and RFC 6578, saves a request on every server and gives up nothing ADR 0004 relies on. ADR 0004 should then say that a changed ctag no longer starts a reconcile where `sync-collection` works. Many tests in `core/tests/sync.rs` answer the check with a ctag and will need changing.

Expect about 8 s instead of 14 s for an idle Calendar on this server.

B is done (#783). **D is not needed** (#784, closed): it was estimated at about 3 s, and the larger database cache brought it below 2 s. It stays an option for a slow server whose database can't be changed, but it needs a rule for when to use it and an answer to the time-limit problem above.

**What would change this:** a server whose REPORT misses changes that its ctag shows within a day.

**Measured.** [sogo-sync-check.sh](sogo-sync-check.sh) times four requests against the slow Calendar, each twice: the privileges, `getctag`, the REPORT with a token and the REPORT without one. It asks for the password:

```sh
research/sogo-sync-check.sh <server> <user> [calendar]
```

Result on the slow server, 2026-12-28, run by its user:

| Request | Round 1 | Round 2 |
|---|---|---|
| Privileges only | 0.48 s | 0.39 s |
| `getctag` only | 6.41 s | 6.59 s |
| `sync-collection` with a token | 6.56 s | 6.92 s |
| `sync-collection` without a token | 1.74 s | 2.39 s |

This confirms that `getctag` is the slow property and the privileges are not. The REPORT with a token costs about as much as `getctag` alone, and the one without a token, which returns far more, costs a third. That fits the source: the token check repeats the ctag query, and an empty token skips it.

In tca, a debug record per request with method, status and duration, and no URL, would replace the gaps used above.

On the server, an admin with combined tables can count the rows:

```sql
SELECT c_folder_id, COUNT(*) AS all_rows, SUM(c_deleted = 1) AS deleted_rows
FROM sogo_store GROUP BY c_folder_id ORDER BY all_rows DESC LIMIT 10; -- MySQL/MariaDB
```

## 6. Cause found: the database cache

Measured on 2026-12-28 by the server's admin. The server runs [mailcow](https://github.com/mailcow/mailcow-dockerized), which sets `innodb_buffer_pool_size = 24M` for its MariaDB ([my.cnf](https://github.com/mailcow/mailcow-dockerized/blob/4ac541f67143888b16f70154af9b2b9b5ead9977/data/conf/mysql/my.cnf)).

- The Calendar has 6,331 rows, 1,057 of them deleted, with 28 MB of Event content. Deleted rows are not the cause.
- The content is stored in the same rows the ctag query reads, and no index covers the query. The Calendar doesn't fit in 24 MB, so the database read it from disk again on every run (inferred from the sizes and from the effect of the change).

| | 24 MB cache | 256 MB cache |
|---|---|---|
| ctag query, twice, including about 0.16 s to start the client | 5.47 s, 5.53 s | 0.19 s, 0.19 s |
| Idle sync run in tca, with #783, without discovery | mostly 7.4–9.5 s | 1.8 s, then 0.8 s |

To check a server, compare the cache with the size of the table, and time the query from section 2:

```sql
SELECT @@innodb_buffer_pool_size / 1024 / 1024 AS cache_mb;
SELECT ROUND((data_length + index_length) / 1024 / 1024) AS table_mb
FROM information_schema.tables WHERE table_name = 'sogo_store';
```

On mailcow, a file of its own keeps the change apart from the shipped configuration. It needs a restart of `mysql-mailcow`:

```ini
# data/conf/mysql/zz-buffer-pool.cnf
[mysqld]
innodb_buffer_pool_size = 256M
```

## Needs probing

- Whether waiting for the Store explains the 2 s and longer gaps on Nextcloud during the SOGo pull of 2026-12-28.
