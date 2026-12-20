// Copyright 2026 hrzlgnm
// SPDX-License-Identifier: MIT

//! The CalDAV sync engine (issue #32): `sync-collection` per Calendar, backed
//! by a daily full ETag reconcile (ADR 0004).
//!
//! Nextcloud and SOGo accept stale sync tokens without error and return a
//! partial change list, and SOGo's `getctag` ticks in whole seconds, so the
//! reconcile is what catches silently missed deletions. A resource missing
//! from the reconcile listing is only forgotten when the sync run reported
//! it deleted or a GET answers 404: SOGo's DAV time window hides Events
//! without deleting them.
//!
//! The store is locked only to read and write it, never while waiting on the
//! server. Tombstoned resources are left alone: the Pending changes that keep
//! them are replayed by their own slice, which re-checks ETags itself.
//!
//! Runs that overlap on one Calendar take turns (issue #78): each holds the
//! Calendar's sync lock while it pushes and pulls it, so a slower run never
//! stores an older fetched copy over a newer one or sends a change twice.

use std::{
    cell::Cell,
    collections::{HashMap, HashSet},
    fmt,
    sync::{Mutex, MutexGuard},
};

use jiff::Timestamp;
use reqwest::blocking::Client;
use url::Url;

use crate::{
    account::{account_addresses, checked_url},
    dav::{self, DavError, Login},
    ical::{EditError, EventResource, SplitError, is_task_only},
    intent::{Intent, SplitPhase},
    pending,
    store::{
        AccountId, CalendarId, ChangeId, ChangeState, PendingChange, PushClaim, Store, StoreError,
        StoredCalendar, SyncState,
    },
};

/// How often the full ETag reconcile runs even when `sync-collection`
/// reports nothing.
const FULL_RECONCILE_EVERY_SECS: i64 = 24 * 60 * 60;

/// The login one sync run uses: the Account's URL and user name from the
/// store, the password from the keyring, gathered by the caller for every run.
pub struct Credentials {
    pub account: AccountId,
    pub base_url: String,
    pub username: String,
    pub password: String,
}

/// Watches one Account run's Calendar work, so the app can report Sync
/// activity (issue #185) without inferring it from outcomes.
pub trait SyncActivityObserver {
    /// The eligible Calendars this run is working through. Called when the
    /// run's plan first becomes known and again when discovery changes it.
    fn plan(&self, calendars: &[CalendarId]);
    /// The plan is no longer known: a re-list is about to change it.
    fn plan_unknown(&self) {}
    /// Per-Calendar work is about to start.
    fn calendar_started(&self, calendar: CalendarId);
    /// Per-Calendar work ended, however it ended.
    fn calendar_finished(&self, calendar: CalendarId);
}

/// Observes nothing, for callers that only want the reports.
struct NoActivity;

impl SyncActivityObserver for NoActivity {
    fn plan(&self, _calendars: &[CalendarId]) {}
    fn calendar_started(&self, _calendar: CalendarId) {}
    fn calendar_finished(&self, _calendar: CalendarId) {}
}

/// Reports one Calendar's work as active for as long as it lives, then
/// clears it however the work ended (success, failure, skip or panic).
struct CalendarActivity<'a> {
    observer: &'a dyn SyncActivityObserver,
    calendar: CalendarId,
}

impl Drop for CalendarActivity<'_> {
    fn drop(&mut self) {
        self.observer.calendar_finished(self.calendar);
    }
}

/// What one push of the Account's Pending changes did.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PushReport {
    /// Changes that reached the server (a gone Invitation's Reply drops
    /// silently and counts here: it is resolved, not waiting).
    pub pushed: u32,
    /// Changes that became Conflicts this push.
    pub conflicts: u32,
    /// Changes reverted because their Calendar is read-only.
    pub reverted: u32,
    /// Changes not tried yet: still backing off, or failed without a
    /// verdict and waiting for their next attempt.
    pub deferred: u32,
    /// Of those, changes deferred because the server gave the replay
    /// no ETag to write against — the reason a caller surfaces when
    /// sync cannot safely apply a change.
    pub no_validator: u32,
}

/// What a PUT-only write established: a direct 2xx proves the mutation
/// landed; a receipt-chain answer leaves it uncertain until read back.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PutConfirmation {
    Confirmed,
    Uncertain,
}

/// What a DELETE established: a direct 2xx proves the deletion; a
/// receipt-chain answer leaves it uncertain until the target is read,
/// at the effective URL the DELETE actually reached (redirects may
/// have moved it from the href the caller named).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DeleteConfirmation {
    Confirmed,
    Uncertain(Url),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "lowercase")]
pub enum CalendarChange {
    Added,
    Renamed,
    Removed,
    Gone,
    Failed,
}

#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CalendarChangeView {
    pub calendar_id: i64,
    pub name: String,
    pub change: CalendarChange,
    pub message: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AccountSyncReport {
    pub account: i64,
    pub calendars: Vec<CalendarChangeView>,
}

/// What one Calendar's sync did.
pub struct SyncReport {
    pub calendar: CalendarId,
    pub failed: Option<String>,
    pub lifecycle: Vec<CalendarChangeView>,
    pub fetched: u32,
    pub removed: u32,
    /// Whether the full ETag reconcile ran this time.
    pub reconciled: bool,
}

#[derive(Debug)]
pub enum SyncError {
    /// The server refused the login (401). `sync_account` marks the Account
    /// needs login before returning this, on the push and pull paths alike.
    Unauthorized,
    /// An `If-Match` failed (412): fetch the fresh copy and replay onto it.
    PreconditionFailed,
    /// A create found the href taken (412, or SOGo's 405).
    AlreadyExists,
    /// The server forbade the write (403): the Calendar is read-only, or a
    /// trashed href refuses the second delete. The replay decides.
    Forbidden,
    /// The resource is gone (404).
    NotFound,
    /// The server refused the write with another client-error status.
    Rejected(u16),
    /// The Account or Calendar URLs don't join; setup data, not the server.
    Setup(String),
    /// The server failed, or answered something unusable.
    Server(String),
    Store(StoreError),
    /// The Calendar was Disabled, removed or marked gone while its sync
    /// waited on the server: the sync stopped before its next write
    /// (#371). Not a failure; the next run skips the dormant Calendar.
    Dormant,
}

impl fmt::Display for SyncError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Unauthorized => f.write_str("the server refused the login"),
            Self::PreconditionFailed => {
                f.write_str("the server copy changed meanwhile; replay onto the fresh copy")
            }
            Self::AlreadyExists => f.write_str("the server already has a resource there"),
            Self::Forbidden => f.write_str(
                "the server forbade the write: read-only, or a trashed href refusing its second delete",
            ),
            Self::NotFound => f.write_str("the server no longer has the resource"),
            Self::Rejected(status) => write!(f, "the server rejected the write ({status})"),
            Self::Setup(what) => write!(f, "cannot sync: {what}"),
            Self::Server(what) => write!(f, "the server failed: {what}"),
            Self::Store(err) => write!(f, "{err}"),
            Self::Dormant => f.write_str("the Calendar was Disabled or removed during its sync"),
        }
    }
}

impl std::error::Error for SyncError {}

impl From<StoreError> for SyncError {
    fn from(err: StoreError) -> Self {
        Self::Store(err)
    }
}

impl From<DavError> for SyncError {
    fn from(err: DavError) -> Self {
        match err {
            DavError::Unauthorized => Self::Unauthorized,
            DavError::PreconditionFailed => Self::PreconditionFailed,
            DavError::AlreadyExists => Self::AlreadyExists,
            DavError::Forbidden => Self::Forbidden,
            DavError::NotFound => Self::NotFound,
            DavError::Rejected(status) => Self::Rejected(status),
            other => Self::Server(other.to_string()),
        }
    }
}

/// A resource as fetched from the server: its exact stored bytes and the
/// ETag the server sent, if any.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Resource {
    pub raw: Vec<u8>,
    pub etag: Option<String>,
    /// The ETag the PUT that produced this copy answered with, when
    /// directly confirmed — a validator attributable to that write.
    pub put_etag: Option<String>,
    /// Whether that PUT was directly confirmed (see dav::Fetched).
    pub confirmed: bool,
}

impl From<dav::Fetched> for Resource {
    fn from(fetched: dav::Fetched) -> Self {
        Self {
            raw: fetched.raw,
            etag: fetched.etag,
            put_etag: fetched.put_etag,
            confirmed: fetched.confirmed,
        }
    }
}

/// A push's claim on one Pending change. Dropped once `settled` (its
/// outcome recorded — an error after a write still records the attempt),
/// it releases the claim so the next
/// push can retry. Unsettled it stays claimed: a push that stops without
/// recording anything, maybe after its write landed.
struct InFlight<'a> {
    store: &'a Mutex<Store>,
    change: ChangeId,
    settled: bool,
}

impl Drop for InFlight<'_> {
    fn drop(&mut self) {
        if self.settled {
            // A failed clear leaves a leftover claim a later settled
            // push clears; Drop cannot do more.
            let _ = lock(self.store).end_push(self.change);
        }
    }
}

/// The sync engine: one blocking client per instance, reused across runs.
pub struct Sync {
    client: Client,
}

impl Sync {
    pub fn new() -> Self {
        Self {
            client: dav::client(),
        }
    }

    /// Fills in what only discovery knows for an Account stored before it
    /// was asked: the principal's addresses and whether it schedules. Runs
    /// once per Account (the probe is recorded either way); a failed probe
    /// is left for the next sync rather than failing this one.
    fn refresh_discovery(
        &self,
        store: &Mutex<Store>,
        creds: &Credentials,
        base: &Url,
    ) -> Result<(), SyncError> {
        let unprobed = lock(store)
            .accounts()?
            .into_iter()
            .find(|account| account.id == creds.account)
            .is_some_and(|account| !account.scheduling_probed);
        if !unprobed {
            return Ok(());
        }
        let login = Login {
            username: &creds.username,
            password: &creds.password,
        };
        let Ok(found) = dav::calendars(&self.client, base, &login) else {
            return Ok(());
        };
        let store = lock(store);
        store.set_account_user_addresses(creds.account, &found.user_addresses)?;
        store.set_account_scheduling(creds.account, found.scheduling_available)?;
        Ok(())
    }

    /// Syncs every Calendar of the Account: the `sync-collection` delta,
    /// then the full ETag reconcile when it is due or the ctag moved.
    /// `force_reconcile` runs the reconcile regardless: the tray passes it
    /// on app start, when ADR 0004 wants a full listing even with a fresh
    /// checkpoint.
    pub fn sync_account(
        &self,
        store: &Mutex<Store>,
        creds: &Credentials,
        now: Timestamp,
        force_reconcile: bool,
    ) -> Result<Vec<SyncReport>, SyncError> {
        let (reports, error) = self.sync_account_detailed(store, creds, now, force_reconcile);
        match error {
            Some(err) => Err(err),
            None => Ok(reports),
        }
    }

    pub fn sync_account_detailed(
        &self,
        store: &Mutex<Store>,
        creds: &Credentials,
        now: Timestamp,
        force_reconcile: bool,
    ) -> (Vec<SyncReport>, Option<SyncError>) {
        self.sync_account_detailed_observed(store, creds, now, force_reconcile, &NoActivity)
    }

    /// [`Sync::sync_account_detailed`] reporting per-Calendar work to `observer`.
    pub fn sync_account_detailed_observed(
        &self,
        store: &Mutex<Store>,
        creds: &Credentials,
        now: Timestamp,
        force_reconcile: bool,
        observer: &dyn SyncActivityObserver,
    ) -> (Vec<SyncReport>, Option<SyncError>) {
        let base = match checked_url(&creds.base_url) {
            Ok(base) => base,
            Err(err) => return (Vec::new(), Some(SyncError::Setup(err.to_string()))),
        };
        if let Err(err) = self.refresh_discovery(store, creds, &base) {
            return (Vec::new(), Some(err));
        }
        let mut calendars = match lock(store).calendars(creds.account) {
            Ok(calendars) => calendars,
            Err(err) => return (Vec::new(), Some(err.into())),
        };
        observer.plan(&eligible_calendars(&calendars));
        let mut reports = Vec::with_capacity(calendars.len());
        let started = std::time::Instant::now();
        let mut refresh_checked = false;
        let mut done: HashSet<CalendarId> = HashSet::new();
        let mut index = 0;
        while index < calendars.len() {
            let calendar = calendars[index].clone();
            index += 1;
            // Dormant Calendars sync nothing and report nothing. A re-list
            // may repeat one already worked in this run: skip it too.
            if calendar.gone || calendar.disabled || !done.insert(calendar.id) {
                continue;
            }
            // Push first, then pull (issue #7): the pull's fresh copies are
            // what a replay that lost its race lands on, and a landed push
            // leaves nothing for the pull to fetch back.
            let report = {
                // Start first: a panic in the callback must not drop a guard
                // that would report an unmatched finish.
                observer.calendar_started(calendar.id);
                let _activity = CalendarActivity {
                    observer,
                    calendar: calendar.id,
                };
                exclusive(store, calendar.id, elapsed_since(now, started), |now| {
                    // The Account (or this Calendar) may have been removed
                    // after the snapshot above, while an earlier Calendar was
                    // syncing: nothing may be pushed or pulled for it now.
                    if !calendar_exists(store, creds.account, calendar.id)? {
                        return Ok(SyncReport {
                            calendar: calendar.id,
                            failed: None,
                            lifecycle: Vec::new(),
                            fetched: 0,
                            removed: 0,
                            reconciled: false,
                        });
                    }
                    if lock(store)
                        .calendar(calendar.id)?
                        .is_none_or(|current| current.gone || current.disabled)
                    {
                        return Ok(SyncReport {
                            calendar: calendar.id,
                            failed: None,
                            lifecycle: Vec::new(),
                            fetched: 0,
                            removed: 0,
                            reconciled: false,
                        });
                    }
                    let url = calendar_url(&base, &calendar.href)?;
                    let probed = std::time::Instant::now();
                    let probe = dav::calendar_probe(&self.client, &url, Some(&login(creds)))?;
                    // Account for probe time when calculating retry eligibility.
                    let now = elapsed_since(now, probed);
                    // Only the privilege set decides the flag (a 403 can also
                    // be a trashed href). A Read-only Calendar's changes revert
                    // here rather than after a write the server would refuse.
                    // Disabled during the probe: this run must not push or pull
                    // for a Calendar that is now dormant.
                    lock_unless_dormant(store, calendar.id)?
                        .set_calendar_read_only(calendar.id, probe.read_only)?;
                    let mut ctag = probe.ctag;
                    if probe.read_only {
                        revert_calendar(store, calendar.id)?;
                        // Disabled while it reverted: the rest is held.
                        lock_unless_dormant(store, calendar.id).map(drop)?;
                    } else {
                        let pushed = self.push_calendar(store, creds, &calendar, now)?;
                        // Disabled while it pushed: the rest is held, and
                        // nothing more is asked of the server.
                        lock_unless_dormant(store, calendar.id).map(drop)?;
                        // A write that landed (or may have: deferred includes an
                        // uncertain attempt) moved the ctag. The stored one must
                        // include this run's own writes, or the next sync
                        // reconciles for nothing.
                        if pushed.pushed > 0 || pushed.deferred > 0 {
                            ctag =
                                dav::calendar_probe(&self.client, &url, Some(&login(creds)))?.ctag;
                        }
                    }
                    self.sync_calendar(
                        store,
                        Some(&login(creds)),
                        &url,
                        &calendar,
                        ctag,
                        now,
                        force_reconcile,
                    )
                })
            };
            match report {
                Ok(report) => reports.push(report),
                Err(SyncError::NotFound) if !refresh_checked => {
                    refresh_checked = true;
                    // The collection disappeared after discovery. Re-list once;
                    // a contradiction (still listed) is a passing failure. The
                    // re-list is Account-level work: the Calendar plan is
                    // unknown until it answers.
                    observer.plan_unknown();
                    match self.refresh_account(store, creds) {
                        Ok(report) => {
                            let fresh = match lock(store).calendars(creds.account) {
                                Ok(fresh) => fresh,
                                Err(err) => return (reports, Some(err.into())),
                            };
                            let still_listed = fresh
                                .iter()
                                .any(|current| current.id == calendar.id && !current.gone);
                            // Scan the fresh list from the start: newly
                            // discovered Calendars join this run, and dropped
                            // ones no longer run. Already worked ones are
                            // skipped through `done`. Reported after the Store
                            // guard is dropped, like the plan at loop start.
                            calendars = fresh;
                            index = 0;
                            observer.plan(&eligible_calendars(&calendars));
                            reports.push(SyncReport {
                                calendar: calendar.id,
                                failed: still_listed.then(|| {
                                    "Calendar collection 404 contradicted the Calendar list".into()
                                }),
                                lifecycle: report.calendars,
                                fetched: 0,
                                removed: 0,
                                reconciled: false,
                            });
                        }
                        Err(SyncError::Unauthorized) => {
                            if let Err(err) = lock(store).set_needs_login(creds.account, true) {
                                return (reports, Some(err.into()));
                            }
                            return (reports, Some(SyncError::Unauthorized));
                        }
                        Err(SyncError::Store(err)) => {
                            return (reports, Some(SyncError::Store(err)));
                        }
                        Err(SyncError::Setup(err)) => {
                            return (reports, Some(SyncError::Setup(err)));
                        }
                        Err(err) => {
                            // The re-list failed, so the run keeps its old
                            // snapshot: restore that plan instead of leaving
                            // the denominator unknown for the rest of it.
                            observer.plan(&eligible_calendars(&calendars));
                            reports.push(SyncReport {
                                calendar: calendar.id,
                                failed: Some(err.to_string()),
                                lifecycle: Vec::new(),
                                fetched: 0,
                                removed: 0,
                                reconciled: false,
                            });
                        }
                    }
                }
                Err(SyncError::Unauthorized) => {
                    // Marked here, once, whichever path refused the login,
                    // so callers never retry blindly (issue #104).
                    if let Err(err) = lock(store).set_needs_login(creds.account, true) {
                        return (reports, Some(err.into()));
                    }
                    return (reports, Some(SyncError::Unauthorized));
                }
                Err(SyncError::Store(err)) => return (reports, Some(SyncError::Store(err))),
                Err(SyncError::Setup(err)) => return (reports, Some(SyncError::Setup(err))),
                // Dormant while it synced: what landed before stays, and
                // the dormant Calendar reports no failure.
                Err(SyncError::Dormant) => reports.push(SyncReport {
                    calendar: calendar.id,
                    failed: None,
                    lifecycle: Vec::new(),
                    fetched: 0,
                    removed: 0,
                    reconciled: false,
                }),
                Err(err) => {
                    // One broken Calendar must not prevent later Calendars
                    // of this Account from pushing or pulling.
                    eprintln!("tca: sync skipped Calendar {:?}: {err}", calendar.id);
                    reports.push(SyncReport {
                        calendar: calendar.id,
                        failed: Some(err.to_string()),
                        lifecycle: Vec::new(),
                        fetched: 0,
                        removed: 0,
                        reconciled: false,
                    });
                }
            }
        }
        (reports, None)
    }

    pub fn refresh_account(
        &self,
        store: &Mutex<Store>,
        creds: &Credentials,
    ) -> Result<AccountSyncReport, SyncError> {
        let base = checked_url(&creds.base_url).map_err(|err| SyncError::Setup(err.to_string()))?;
        match dav::calendars(
            &self.client,
            &base,
            &dav::Login {
                username: &creds.username,
                password: &creds.password,
            },
        ) {
            Ok(found) => {
                lock(store).set_account_user_addresses(creds.account, &found.user_addresses)?;
                Ok(AccountSyncReport {
                    account: creds.account.raw(),
                    calendars: self.refresh_calendars(store, creds.account, &found.calendars)?,
                })
            }
            Err(DavError::Unauthorized) => {
                lock(store).set_needs_login(creds.account, true)?;
                Err(SyncError::Unauthorized)
            }
            Err(err) => Err(SyncError::Server(err.to_string())),
        }
    }

    fn refresh_calendars(
        &self,
        store: &Mutex<Store>,
        account: AccountId,
        remote: &[dav::RemoteCalendar],
    ) -> Result<Vec<CalendarChangeView>, SyncError> {
        let mut guard = lock(store);
        let local = guard.calendars(account)?;
        let remote_hrefs: HashSet<String> = remote
            .iter()
            .map(|calendar| calendar.href.clone())
            .collect();

        // Gone/Removed are reported here, from the state this function
        // actually changes under the lock — never from a snapshot taken
        // before the discovery request, which a disable/re-enable during
        // that request would make stale in either direction.
        let mut changes = Vec::new();
        for calendar in &local {
            // Dormant Calendars are left entirely alone: no deletion or
            // rename is noticed until re-enable sync reconciles them.
            if calendar.disabled {
                continue;
            }
            if !remote_hrefs.contains(&calendar.href) {
                let unsynced = guard.pending_changes()?.into_iter().any(|change| {
                    change.target.calendar == calendar.id
                        && matches!(
                            change.state,
                            ChangeState::Pending | ChangeState::Conflict(_)
                        )
                });
                if unsynced {
                    guard.mark_calendar_gone(calendar.id)?;
                    if !calendar.gone {
                        changes.push(CalendarChangeView {
                            calendar_id: calendar.id.raw(),
                            name: calendar.effective_name().to_owned(),
                            change: CalendarChange::Gone,
                            message: None,
                        });
                    }
                } else if !calendar.gone {
                    let name = calendar.effective_name().to_owned();
                    guard.remove_calendar(calendar.id)?;
                    changes.push(CalendarChangeView {
                        calendar_id: calendar.id.raw(),
                        name,
                        change: CalendarChange::Removed,
                        message: None,
                    });
                }
            }
        }
        for calendar in remote {
            let existed = local.iter().find(|old| old.href == calendar.href);
            if existed.is_some_and(|old| old.disabled) {
                continue;
            }
            match existed {
                Some(old) if old.display_name != calendar.display_name => {
                    let id = guard.refresh_calendar(
                        account,
                        &calendar.href,
                        &calendar.display_name,
                        calendar.read_only,
                    )?;
                    changes.push(CalendarChangeView {
                        calendar_id: id.raw(),
                        name: calendar.display_name.clone(),
                        change: CalendarChange::Renamed,
                        message: None,
                    });
                }
                Some(_) => {
                    guard.refresh_calendar(
                        account,
                        &calendar.href,
                        &calendar.display_name,
                        calendar.read_only,
                    )?;
                }
                None => {
                    let id = guard.refresh_calendar(
                        account,
                        &calendar.href,
                        &calendar.display_name,
                        calendar.read_only,
                    )?;
                    changes.push(CalendarChangeView {
                        calendar_id: id.raw(),
                        name: calendar.display_name.clone(),
                        change: CalendarChange::Added,
                        message: None,
                    });
                }
            }
        }
        Ok(changes)
    }

    /// [`Sync::sync_account`] at the current time, for app-layer callers
    /// that only ever sync "now" (issue #104); tests pass `now` explicitly.
    pub fn sync_account_now(
        &self,
        store: &Mutex<Store>,
        creds: &Credentials,
        force_reconcile: bool,
    ) -> Result<Vec<SyncReport>, SyncError> {
        self.sync_account(store, creds, Timestamp::now(), force_reconcile)
    }

    pub fn sync_account_now_detailed(
        &self,
        store: &Mutex<Store>,
        creds: &Credentials,
        force_reconcile: bool,
    ) -> (Vec<SyncReport>, Option<SyncError>) {
        self.sync_account_detailed(store, creds, Timestamp::now(), force_reconcile)
    }

    /// [`Sync::sync_account_now_detailed`] reporting per-Calendar work to
    /// `observer`.
    pub fn sync_account_now_detailed_observed(
        &self,
        store: &Mutex<Store>,
        creds: &Credentials,
        force_reconcile: bool,
        observer: &dyn SyncActivityObserver,
    ) -> (Vec<SyncReport>, Option<SyncError>) {
        self.sync_account_detailed_observed(
            store,
            creds,
            Timestamp::now(),
            force_reconcile,
            observer,
        )
    }

    /// Pushes every Pending change of the Account, in the order they were
    /// made. Conflicts stay put for the user; network failures back off
    /// (30 s, doubling, capped at 5 min) and never expire an intent.
    pub fn push_pending(
        &self,
        store: &Mutex<Store>,
        creds: &Credentials,
        now: Timestamp,
    ) -> Result<PushReport, SyncError> {
        let calendars = lock(store).calendars(creds.account)?;
        let mut total = PushReport::default();
        let started = std::time::Instant::now();
        for calendar in &calendars {
            // Their changes can't land: a sync reverts a Read-only one's,
            // and a Disabled one's are held until it is re-enabled.
            if calendar.gone || calendar.read_only || calendar.disabled {
                continue;
            }
            let report = exclusive(store, calendar.id, elapsed_since(now, started), |now| {
                self.push_calendar(store, creds, calendar, now)
            })?;
            total.pushed += report.pushed;
            total.conflicts += report.conflicts;
            total.reverted += report.reverted;
            total.deferred += report.deferred;
            total.no_validator += report.no_validator;
        }
        Ok(total)
    }

    fn push_calendar(
        &self,
        store: &Mutex<Store>,
        creds: &Credentials,
        calendar: &StoredCalendar,
        now: Timestamp,
    ) -> Result<PushReport, SyncError> {
        let mut report = PushReport::default();
        let changes: Vec<PendingChange> = lock(store)
            .pending_changes()?
            .into_iter()
            .filter(|change| change.target.calendar == calendar.id)
            .collect();
        // A later intent never passes an unresolved earlier one on the
        // same resource: retitle A backing off must not let retitle B
        // land first and then be overwritten by A. Unrelated resources
        // proceed; the blocked ones defer until their predecessor
        // resolves (pushes, or the user settling its Conflict).
        let mut blocked: HashSet<String> = HashSet::new();
        for change in &changes {
            let hrefs = affected_hrefs(change);
            if hrefs.iter().any(|href| blocked.contains(href)) {
                report.deferred += 1;
                // The deferral propagates: everything this change acts
                // on (a Split's tail included) is blocked behind it too.
                blocked.extend(hrefs);
                continue;
            }
            if !matches!(change.state, ChangeState::Pending) {
                if matches!(change.state, ChangeState::Conflict(_)) {
                    blocked.extend(hrefs);
                }
                continue;
            }
            if change.next_attempt_at.is_some_and(|next| next > now) {
                report.deferred += 1;
                blocked.extend(hrefs);
                continue;
            }
            // Claimed under the lock, so discard refuses it from here until
            // the outcome is recorded; the guard clears the claim once
            // the match settles it. The Calendar lock keeps a second
            // push of this Store out meanwhile; should one still meet a
            // change another push is sending, it waits behind it like
            // one backing off: nothing later on its resource may pass.
            match lock(store).begin_push(change.id)? {
                PushClaim::Claimed => {}
                // Removed since the push read it, or settled meanwhile by
                // another push — as a Conflict, maybe: nothing later on
                // its resource may pass it this run.
                PushClaim::Gone => {
                    blocked.extend(hrefs);
                    continue;
                }
                PushClaim::Busy => {
                    report.deferred += 1;
                    blocked.extend(hrefs);
                    continue;
                }
            }
            // Removed between the claim and the write: the cascade took
            // the claimed row with it, and the change must not upload
            // after its Account is gone.
            match calendar_exists(store, creds.account, calendar.id) {
                Ok(true) => {}
                Ok(false) => {
                    lock(store).end_push(change.id)?;
                    continue;
                }
                Err(err) => {
                    let _ = lock(store).end_push(change.id);
                    return Err(err);
                }
            }
            // Disabled meanwhile: this change and the rest are held until
            // the Calendar is re-enabled (ADR 0010). A change whose push
            // has begun finishes: stopping between its requests would
            // leave the server half-written. Not an error: what landed
            // is counted, and the other Calendars still push.
            if let Err(err) = lock_unless_dormant(store, calendar.id) {
                let _ = lock(store).end_push(change.id);
                if matches!(err, SyncError::Dormant) {
                    break;
                }
                return Err(err);
            }
            let mut claim = InFlight {
                store,
                change: change.id,
                settled: false,
            };
            // Whether this push sent a write for the change: a 401 after
            // one (on its read-back, say) proves nothing about whether
            // it landed. Per push, so an overlapping push on the same
            // Sync cannot reset it.
            let wrote = Cell::new(false);
            match self.push_one(store, creds, calendar, change, &wrote) {
                Ok((Outcome::Pushed, _)) => report.pushed += 1,
                Ok((Outcome::Discarded, _)) => {}
                Ok((Outcome::Conflict(reason), outcome_rev)) => {
                    // The outcome names the revision it was produced
                    // at: the snapshot revision for intents that never
                    // transition, the revision this push's own last
                    // phase transition produced for a Split. Applying
                    // it anywhere else would let an earlier push's
                    // failure settle a newer revision another push (or
                    // an amendment) owns — so there is no fallback to
                    // the current revision.
                    let marked =
                        lock(store).mark_conflict_at_revision(change.id, outcome_rev, &reason)?;
                    if marked {
                        report.conflicts += 1;
                    }
                    blocked.extend(hrefs);
                }
                Ok((outcome @ (Outcome::RetryLater | Outcome::NoValidator), outcome_rev)) => {
                    if matches!(outcome, Outcome::NoValidator) {
                        report.no_validator += 1;
                    }
                    if wrote.get() {
                        // A write went out but no verdict came back (a
                        // 500 read-back, a missing validator): durable
                        // retry bookkeeping, even if the intent was
                        // amended while its write was in flight. The
                        // amendment reset the attempt count, so the
                        // backoff comes from the row as it stands now,
                        // not from the claimed revision's snapshot
                        // (issue #226).
                        let store = lock(store);
                        let attempts = store.attempts(change.id)?.unwrap_or(change.attempts);
                        let next = now.checked_add(backoff(attempts)).unwrap_or(Timestamp::MAX);
                        store.note_unconfirmed_attempt(change.id, Some(next))?;
                    } else {
                        let next = now
                            .checked_add(backoff(change.attempts))
                            .unwrap_or(Timestamp::MAX);
                        lock(store).note_attempt_at_revision(change.id, outcome_rev, Some(next))?;
                    }
                    report.deferred += 1;
                    blocked.extend(hrefs);
                }
                Ok((Outcome::ReadOnlyCalendar, _)) => {
                    report.reverted += revert_calendar(store, calendar.id)?;
                    claim.settled = true;
                    break;
                }
                Err(SyncError::Unauthorized) => {
                    let _ = lock(store).set_needs_login(creds.account, true);
                    if wrote.get() {
                        // Refused after a write went out (on its
                        // read-back): the write may have landed. Record
                        // the attempt unconditionally, even if the intent
                        // was amended mid-push (a revision-checked record
                        // would miss then) —
                        // then release the claim so a later push can
                        // retry. If recording fails the claim stays to
                        // prevent discarding a possibly landed write.
                        claim.settled = lock(store)
                            .note_unconfirmed_attempt(change.id, None)
                            .is_ok();
                    } else {
                        // Refused before anything was written.
                        claim.settled = true;
                    }
                    return Err(SyncError::Unauthorized);
                }
                Err(err) => {
                    // The push stopped without a verdict, maybe after its
                    // write landed (a store failure saving the read-back,
                    // say). Record the attempt unconditionally, then release the claim
                    // for a retry — unless recording failed, when the
                    // claim stays.
                    claim.settled = lock(store)
                        .note_unconfirmed_attempt(change.id, None)
                        .is_ok();
                    return Err(err);
                }
            }
            claim.settled = true;
        }
        Ok(report)
    }

    /// Replays one intent onto the server's freshest copy. A 412 means
    /// fetch again and replay again (ADR 0005), a bounded number of times;
    /// a Conflict comes back only when the intent no longer applies.
    fn push_one(
        &self,
        store: &Mutex<Store>,
        creds: &Credentials,
        calendar: &StoredCalendar,
        change: &PendingChange,
        wrote: &Cell<bool>,
    ) -> Result<(Outcome, u32), SyncError> {
        let intent = match Intent::from_stored(&change.kind, &change.intent) {
            Some(intent) => intent,
            None => {
                return Ok((
                    Outcome::Conflict(pending::UNREADABLE_INTENT.into()),
                    change.revision,
                ));
            }
        };
        // A change to a Move's destination waits for the Move itself:
        // the destination copy does not exist on the server until the
        // Move creates it (under its source Calendar's push), and
        // pushing the change first would read as the Event being gone.
        if !matches!(intent, Intent::Move { .. }) {
            let destination_pending = {
                let store = lock(store);
                let move_pending = store.pending_changes()?.iter().any(|other| {
                    other.id != change.id
                        && matches!(
                            Intent::from_stored(&other.kind, &other.intent),
                            Some(Intent::Move {
                                calendar_id,
                                ref href,
                                ..
                            }) if calendar_id == change.target.calendar.raw()
                                && href == &change.target.href
                        )
                });
                // A destination Delete waits for the whole Move to
                // settle, not just its create leg: deleting the copy
                // the Move still needs would strand the source delete.
                let delete_behind_move = matches!(intent, Intent::Delete { .. }) && move_pending;
                delete_behind_move
                    || (move_pending
                        && !store
                            .server_copy(change.target.calendar, &change.target.href)?
                            .is_some_and(|row| !row.local))
            };
            if destination_pending {
                return Ok((Outcome::RetryLater, change.revision));
            }
        }
        // The revision the returned outcome applies at: the snapshot
        // revision, unless this push's own Split phase transitions (each
        // bumps the revision) produced a newer token — tracked in the
        // cell so every return path in `push_split` names the revision
        // its outcome was produced at, never whatever is current by the
        // time the caller applies it.
        match intent {
            Intent::Create { uid, .. } => Ok((
                self.push_create(store, creds, calendar, change, &uid, wrote)?,
                change.revision,
            )),
            Intent::Edit(_) | Intent::Exclude { .. } | Intent::Truncate { .. } => Ok((
                self.push_edit(store, creds, calendar, change, &intent, wrote)?,
                change.revision,
            )),
            Intent::Move { .. } => {
                let outcome_rev = Cell::new(change.revision);
                let outcome =
                    self.push_move(store, creds, calendar, change, &intent, &outcome_rev, wrote)?;
                Ok((outcome, outcome_rev.get()))
            }
            Intent::Delete { .. } => Ok((
                self.push_delete(store, creds, calendar, change, &intent, wrote)?,
                change.revision,
            )),
            Intent::Split { .. } => {
                let outcome_rev = Cell::new(change.revision);
                let outcome =
                    self.push_split(store, creds, calendar, change, &intent, &outcome_rev, wrote)?;
                Ok((outcome, outcome_rev.get()))
            }
        }
    }

    /// Fetches a resource for replay and parses it: what stands there now,
    /// gone (absent, or a task took its href), or present but unreadable.
    fn fetch_fresh(&self, creds: &Credentials, url: &Url) -> Result<Fresh, SyncError> {
        match self.read_resource(creds, url) {
            Ok(Some(fresh)) => Ok(match parse_fresh(&fresh.raw) {
                Ok(event) => Fresh::Present(Box::new(FetchedEvent { fresh, event })),
                Err(()) if is_task_only(&fresh.raw) => Fresh::Gone,
                Err(()) => Fresh::Unreadable,
            }),
            Ok(None) => Ok(Fresh::Gone),
            // A failed fetch is no verdict on the intent — the server
            // answered nothing usable — so it backs off like any other
            // failed push. Only fatal kinds propagate.
            Err(err) => match classify(err) {
                Ok(_) => Ok(Fresh::Unavailable),
                Err(fatal) => Err(fatal),
            },
        }
    }

    /// Persists a verified Create ETag into a waiting Delete's intent:
    /// only a validator attributable to the Create write itself (its
    /// PUT answered with the same ETag the read-back then carried)
    /// qualifies — an adopted collision's ETag may already be another
    /// client's edit, and never becomes the baseline.
    /// A create collided at its href: an earlier attempt may have landed
    /// and lost its answer. What stands there with this UID is this Event,
    /// so it is adopted; anything else is the user's Conflict to decide.
    #[allow(clippy::too_many_arguments)]
    fn adopt_if_landed(
        &self,
        store: &Mutex<Store>,
        creds: &Credentials,
        url: &Url,
        href: &str,
        uid: &str,
        change: &PendingChange,
        revision: u32,
    ) -> Result<Outcome, SyncError> {
        match self.read_resource(creds, url) {
            Ok(Some(found)) if parse_fresh(&found.raw).is_ok_and(|event| event.uid() == uid) => {
                lock(store).record_server_copy_keeping_delete(
                    change.target.calendar,
                    href,
                    found.etag.as_deref(),
                    &found.raw,
                    None,
                )?;
                lock(store).remove_change_at_revision(change.id, revision)?;
                Ok(Outcome::Pushed)
            }
            Ok(_) => {
                // Whatever stands there is not this Event (or is
                // unreadable): for a Create intent the collision is
                // definitive proof the PUT never landed, so release
                // the claim before conflicting — a claimed Conflict
                // could neither be discarded nor resolved without
                // deleting the foreign Event. A Split's tail create
                // has no claim to release.
                if change.kind == "create" {
                    let unclaimed = Intent::Create {
                        uid: uid.to_owned(),
                        claimed: false,
                    };
                    lock(store).set_intent_checked(change.id, &unclaimed.to_stored().1)?;
                }
                Ok(Outcome::Conflict(pending::rejected(412)))
            }
            Err(err) => classify(err),
        }
    }

    fn push_edit(
        &self,
        store: &Mutex<Store>,
        creds: &Credentials,
        calendar: &StoredCalendar,
        change: &PendingChange,
        intent: &Intent,
        wrote: &Cell<bool>,
    ) -> Result<Outcome, SyncError> {
        let url = resource_url_for(creds, calendar, &change.target.href)?;
        for _ in 0..REPLAYS {
            let before = lock(store).server_copy(calendar.id, &change.target.href)?;
            let before_etag = before.as_ref().and_then(|row| row.etag.clone());
            let before_version = before.as_ref().map(|row| row.version);
            let before_raw = before.map(|row| row.raw);
            let (fresh, mut event) = match self.fetch_fresh(creds, &url)? {
                Fresh::Present(fetched) => {
                    let FetchedEvent { fresh, event } = *fetched;
                    (fresh, event)
                }
                Fresh::Gone => {
                    // Settled atomically: only when the row still carries
                    // the ETag this fetch started from and the change
                    // still stands at this revision — a delayed 404
                    // landing after a concurrent push stored a newer
                    // copy stands down instead of recording anything.
                    let settled = lock(store).settle_gone(
                        change.id,
                        change.revision,
                        calendar.id,
                        &change.target.href,
                        before_etag.as_deref(),
                        before_raw.as_deref(),
                        before_version,
                        None,
                        intent.is_reply(),
                    )?;
                    if !settled {
                        return Ok(Outcome::Discarded);
                    }
                    return Ok(if intent.is_reply() {
                        // A cancelled or deleted Invitation needs no
                        // answer: the Reply drops silently, its deletion
                        // already recorded by the settlement above.
                        Outcome::Pushed
                    } else {
                        Outcome::Conflict(pending::EVENT_GONE.into())
                    });
                }
                Fresh::Unreadable => {
                    return Ok(Outcome::Conflict(pending::UNREADABLE_COPY.into()));
                }
                Fresh::Unavailable => return Ok(Outcome::RetryLater),
            };
            // The fresh copy stands in the store whatever happens next:
            // the local view replays this intent over it until it lands.
            lock(store).record_server_copy_keeping_delete(
                calendar.id,
                &change.target.href,
                fresh.etag.as_deref(),
                &fresh.raw,
                None,
            )?;
            if !intent.is_reply() && event.organizer_with_attendees() {
                return Ok(Outcome::Conflict(pending::READ_ONLY.into()));
            }
            // An edit that can't apply over the fresh copy must not PUT
            // that copy unchanged: it is the user's Conflict to settle.
            if let Err(err) = intent.replay_over(&mut event) {
                // A Reply whose attendee left the Invitation has nothing to
                // answer, and one whose href now holds another Invitation
                // (a reused resource path) must not answer a stranger:
                // both drop silently, as a deleted Invitation's Reply is
                // dropped (decision #9).
                if intent.is_reply()
                    && matches!(
                        &err,
                        crate::intent::ReplayError::Replaced
                            | crate::intent::ReplayError::Edit(EditError::AttendeeGone)
                    )
                {
                    lock(store).remove_change_at_revision(change.id, change.revision)?;
                    return Ok(Outcome::Pushed);
                }
                use crate::ical::SplitError;
                let reason: String = match &err {
                    crate::intent::ReplayError::Replaced => pending::EVENT_GONE.into(),
                    crate::intent::ReplayError::Split(split) => match split {
                        SplitError::CutGone | SplitError::NotSeries => {
                            pending::OCCURRENCE_GONE.into()
                        }
                        SplitError::BadCut => pending::UNREADABLE_INTENT.into(),
                        SplitError::UnresolvedZone => pending::UNREADABLE_COPY.into(),
                    },
                    crate::intent::ReplayError::Edit(edit_err) => match edit_err {
                        EditError::AttendeeGone | EditError::OccurrenceGone => {
                            pending::OCCURRENCE_GONE.into()
                        }
                        EditError::NotTimed
                        | EditError::NotSeries
                        | EditError::UnrepresentableSeriesStart
                        | EditError::SeriesKindChange
                        | EditError::BadRecurrence
                        | EditError::RecurrenceBeforeStart
                        | EditError::RecurrenceOnOccurrence
                        | EditError::UnsupportedRuleShift => pending::EDIT_NO_LONGER_APPLIES.into(),
                    },
                };
                return Ok(Outcome::Conflict(reason));
            }
            if fresh.etag.is_none() {
                // No validator, no safe PUT: without If-Match a server
                // edit between this fetch and the write would be
                // overwritten blind. Keep the intent for a later sync.
                return Ok(Outcome::NoValidator);
            }
            wrote.set(true);
            // A resend asks the server to send the REPLY again even though
            // the answer is unchanged: the parameter rides on the wire copy
            // only, never on the Event itself (RFC 6638 §3.2.7, §7.2).
            let resend = intent.is_resend();
            let body = if resend {
                let mut wire = event.clone();
                if !wire.force_send_reply(&change.target.recurrence_id) {
                    return Ok(Outcome::Conflict(pending::REPLY_NOT_RESENT.into()));
                }
                wire.to_bytes()
            } else {
                event.to_bytes()
            };
            match self.write_resource(creds, &url, &body, fresh.etag.as_deref()) {
                Ok(stored) => {
                    // SCHEDULE-FORCE-SEND is a delivery instruction, never part
                    // of the canonical copy: a server that echoes it back does
                    // not get it stored (RFC 6638 §7.2).
                    let mut raw = stored.raw;
                    if resend
                        && let Ok(mut copy) = parse_fresh(&raw)
                        && copy.strip_schedule_force_send()
                    {
                        raw = copy.to_bytes();
                    }
                    lock(store).record_server_copy_keeping_delete(
                        calendar.id,
                        &change.target.href,
                        stored.etag.as_deref(),
                        &raw,
                        None,
                    )?;
                    // An unconfirmed (receipt-chain) write settles only
                    // when the read-back actually carries the edit;
                    // otherwise it may be the pre-write copy and the
                    // intent stays queued for a later sync.
                    if intent.is_reply() {
                        let persisted = reply_persisted(&raw, intent, &change.target.recurrence_id);
                        // The learned flag (decision #22) reads parsed
                        // parameters, and only from a body that tells us
                        // something: a verified answer, or one carrying a
                        // status. Never from an unverified body that lacks it.
                        let status_written =
                            parse_fresh(&raw).is_ok_and(|copy| copy.has_schedule_status());
                        if persisted || status_written {
                            lock(store).set_account_schedule_status_written(
                                creds.account,
                                status_written,
                            )?;
                        }
                        // A 2xx alone is not enough for a Reply: the answer
                        // must show in the read-back, or it failed (Retry),
                        // never a silent "sent". A receipt-chain answer may
                        // just be the pre-write copy, so it stays queued.
                        if !persisted {
                            if !stored.confirmed {
                                return Ok(Outcome::RetryLater);
                            }
                            return Ok(Outcome::Conflict(pending::REPLY_NOT_STORED.into()));
                        }
                        // A stored answer settles a resend only when the
                        // server left a new delivery attempt: the same
                        // failure back means SCHEDULE-FORCE-SEND was not
                        // honoured, and pretending it was sent would be the
                        // silent settle this Retry exists to avoid.
                        if resend {
                            let status = parse_fresh(&raw).ok().and_then(|copy| {
                                let written = copy.written_recurrence(&change.target.recurrence_id);
                                copy.people(&written)
                                    .organizer
                                    .and_then(|organizer| organizer.schedule_status)
                            });
                            if !resend_delivered(status.as_deref()) {
                                // An unconfirmed write's read-back may be the
                                // pre-write copy: no verdict yet, try later.
                                if !stored.confirmed {
                                    return Ok(Outcome::RetryLater);
                                }
                                return Ok(Outcome::Conflict(pending::REPLY_NOT_RESENT.into()));
                            }
                        }
                        lock(store).remove_change_at_revision(change.id, change.revision)?;
                        return Ok(Outcome::Pushed);
                    }
                    // Settle only on what we actually wrote: the
                    // read-back, canonicalized by a parse round-trip
                    // on both sides, must equal the bytes sent. Field
                    // inference (`holds_in`) cannot tell a rightly
                    // applied edit from a coincidentally matching
                    // Primary with stale components.
                    let settled = stored.confirmed
                        || parse_fresh(&raw).is_ok_and(|read_back| {
                            parse_fresh(&event.to_bytes())
                                .is_ok_and(|written| written.to_bytes() == read_back.to_bytes())
                        });
                    if !settled {
                        return Ok(Outcome::RetryLater);
                    }
                    lock(store).remove_change_at_revision(change.id, change.revision)?;
                    return Ok(Outcome::Pushed);
                }
                Err(SyncError::PreconditionFailed) | Err(SyncError::NotFound) => continue,
                // A resource-specific refusal of a Reply (RFC 6638 §3.2.4.4)
                // is that Reply's failure, not the Calendar losing write
                // access: reverting every other change there would be wrong.
                Err(SyncError::Forbidden) if intent.is_reply() => {
                    return Ok(Outcome::Conflict(pending::REPLY_REFUSED.into()));
                }
                Err(err) => return classify(err),
            }
        }
        Ok(Outcome::RetryLater)
    }

    /// Pushes a cross-Calendar Move ("Move to calendar …"): create the
    /// Event in the target Calendar first, then delete the source —
    /// never the other way round, so a crash between the legs leaves a
    /// duplicate to settle, never a lost Event. The create leg is
    /// claimed in the intent before its PUT is sent (split phases,
    /// reused): once attempted, the move cannot be discarded back,
    /// because the target copy may already stand on the server. The
    /// move's edit replays over the freshest source copy, and the
    /// ETag that copy was read at is persisted with the confirmed
    /// phase, so a retried delete leg verifies against the version
    /// actually copied — not the one from queue time.
    #[allow(clippy::too_many_arguments)]
    fn push_move(
        &self,
        store: &Mutex<Store>,
        creds: &Credentials,
        calendar: &StoredCalendar,
        change: &PendingChange,
        intent: &Intent,
        outcome_rev: &Cell<u32>,
        wrote: &Cell<bool>,
    ) -> Result<Outcome, SyncError> {
        let Intent::Move {
            calendar_id,
            href: target_href,
            changes: move_changes,
            uid,
            phase: start_phase,
            base_etag,
            await_create,
        } = intent
        else {
            unreachable!("push_move is only called for a Move intent")
        };
        // A chained Move (A->B->C) waits until the earlier Move has
        // created its source in B: pushing it first would replay over
        // B's stale or absent copy and lose server edits to A.
        {
            let store = lock(store);
            let source_pending = store.pending_changes()?.iter().any(|other| {
                other.id != change.id
                    && matches!(
                        Intent::from_stored(&other.kind, &other.intent),
                        Some(Intent::Move {
                            calendar_id: from,
                            href: to,
                            ..
                        }) if from == calendar.id.raw() && to.as_str() == change.target.href.as_str()
                    )
            });
            // Until the upstream Move settles entirely (not just its
            // create leg): deleting this destination while the
            // upstream source-delete is outstanding would let the
            // upstream retry recreate it afterwards.
            if source_pending {
                return Ok(Outcome::RetryLater);
            }
        }
        let target_calendar = match lock(store).calendar(CalendarId::from_raw(*calendar_id))? {
            Some(target) => target,
            None => return Ok(Outcome::Conflict(pending::EVENT_GONE.into())),
        };
        // A Disabled destination is dormant: hold the move (phase
        // untouched) until it is re-enabled, like a held source Calendar.
        if target_calendar.disabled {
            return Ok(Outcome::RetryLater);
        }
        let mut phase = *start_phase;
        // Persists a phase transition (and the delete leg's baseline
        // ETag) at the tracked revision; `None` means the change was
        // discarded or superseded meanwhile.
        let persist = |store: &Mutex<Store>,
                       expect_rev: u32,
                       phase: SplitPhase,
                       etag: &Option<String>|
         -> Result<Option<u32>, SyncError> {
            let move_intent = Intent::Move {
                calendar_id: *calendar_id,
                href: target_href.clone(),
                uid: uid.clone(),
                phase,
                base_etag: etag.clone(),
                await_create: *await_create,
                changes: move_changes.clone(),
            };
            Ok(lock(store).set_intent_at_revision(
                change.id,
                expect_rev,
                &move_intent.to_stored().1,
            )?)
        };
        // Releases a definitive create-leg outcome's claim, so the move
        // can be discarded again: a rejected target can never land.
        let release = |store: &Mutex<Store>, expect_rev: u32| -> Result<Option<u32>, SyncError> {
            persist(store, expect_rev, SplitPhase::None, base_etag)
        };
        let target_url = resource_url_for(creds, &target_calendar, target_href)?;
        let source_url = resource_url_for(creds, calendar, &change.target.href)?;
        // The source ETag whose bytes the target copy carries, once a
        // create composed them from a fresh read in this push.
        let mut copied_etag: Option<String> = None;
        // Set when the recheck just found the destination gone: the
        // cached server row still in the store is stale, so this pass
        // must not adopt it as landed — it recreates by PUT instead.
        let mut bypass_cached = false;
        // A retry whose earlier pass already found the destination
        // gone (and persisted Attempted) re-derives the bypass from
        // the missing cached row instead of trapping on the guard.
        if *start_phase == SplitPhase::Attempted
            && lock(store)
                .server_copy(target_calendar.id, target_href)?
                .is_none()
        {
            bypass_cached = true;
        }
        // Create leg, re-entered only if a confirmed destination turns
        // out to have been removed by someone else meanwhile.
        // The recheck runs once per push, on a Confirmed retry and on
        // an Attempted entry alike: deriving the bypass from the live
        // destination read (not in-memory state) keeps it correct
        // across retries whose source read failed in between.
        let mut rechecked = false;
        loop {
            if !rechecked
                && (phase == SplitPhase::Confirmed || *start_phase == SplitPhase::Attempted)
            {
                rechecked = true;
                // Recheck the destination before trusting any cached
                // row or deleting the source: a target removed
                // meanwhile must be recreated, or a target that did
                // land must not be adopted blindly.
                match self.read_resource(creds, &target_url) {
                    Ok(Some(stored))
                        if EventResource::parse(&stored.raw)
                            .is_ok_and(|event| event.uid() == uid.as_str()) =>
                    {
                        if phase == SplitPhase::Confirmed {
                            break;
                        }
                    }
                    Ok(_) => {
                        if phase == SplitPhase::Confirmed {
                            match persist(
                                store,
                                outcome_rev.get(),
                                SplitPhase::Attempted,
                                base_etag,
                            )? {
                                Some(rev) => outcome_rev.set(rev),
                                None => return Ok(Outcome::Discarded),
                            }
                            phase = SplitPhase::Attempted;
                        }
                        bypass_cached = true;
                        continue;
                    }
                    Err(err) => return classify(err),
                }
            }
            let row = lock(store).server_copy(target_calendar.id, target_href)?;
            let landed = !bypass_cached
                && row.as_ref().is_some_and(|row| {
                    !row.local
                        && EventResource::parse(&row.raw)
                            .is_ok_and(|event| event.uid() == uid.as_str())
                });
            if landed {
                match persist(store, outcome_rev.get(), SplitPhase::Confirmed, base_etag)? {
                    Some(rev) => {
                        outcome_rev.set(rev);
                        phase = SplitPhase::Confirmed;
                    }
                    None => return Ok(Outcome::Discarded),
                }
                break;
            }
            // On the bypass pass the cached destination row may have
            // been purged by the deletion's sync: there is nothing to
            // require locally — the source read below is the payload,
            // validated before any PUT. Without the bypass, a missing
            // row is simply gone.
            if !bypass_cached {
                let Some(row) = &row else {
                    return Ok(Outcome::Conflict(pending::EVENT_GONE.into()));
                };
                if !row.local {
                    // A foreign Event stands at the target href.
                    return Ok(Outcome::Conflict(pending::MOVE_TARGET_TAKEN.into()));
                }
            }
            // Replay the move's edit over the freshest source copy
            // (ADR 0005): server-side edits since the move was queued
            // ride into the target instead of racing the delete leg. A
            // source that has none on the server (still owing its first
            // PUT, or cancelled away when the move was queued) creates
            // from the stored row. The phase is claimed only now,
            // after the read: an unreadable source (401, outage) must
            // not trap the move in Attempted.
            let put_raw = match self.read_resource(creds, &source_url) {
                Ok(Some(fresh)) => {
                    copied_etag = fresh.etag.clone();
                    match EventResource::parse(&fresh.raw) {
                        Ok(fresh_event) if fresh_event.uid() != uid.as_str() => {
                            // The source href holds another Event now:
                            // reject before any PUT leaves a stray copy.
                            if phase == SplitPhase::Attempted
                                && let Some(rev) = release(store, outcome_rev.get())?
                            {
                                outcome_rev.set(rev);
                            }
                            return Ok(Outcome::Conflict(pending::EDIT_NO_LONGER_APPLIES.into()));
                        }
                        Ok(fresh_event) if fresh_event.organizer_with_attendees() => {
                            // The Event became an Invitation on the
                            // server after queueing: like an ordinary
                            // edit replay, leave it untouched.
                            if phase == SplitPhase::Attempted
                                && let Some(rev) = release(store, outcome_rev.get())?
                            {
                                outcome_rev.set(rev);
                            }
                            return Ok(Outcome::Conflict(pending::READ_ONLY.into()));
                        }
                        Ok(mut fresh_event) => {
                            if let Some(changes) = move_changes
                                && fresh_event
                                    .try_apply(&crate::ical::Edit::Update(changes.clone()))
                                    .is_err()
                            {
                                if phase == SplitPhase::Attempted && bypass_cached {
                                    match release(store, outcome_rev.get())? {
                                        Some(rev) => outcome_rev.set(rev),
                                        None => return Ok(Outcome::Discarded),
                                    }
                                }
                                return Ok(Outcome::Conflict(
                                    pending::EDIT_NO_LONGER_APPLIES.into(),
                                ));
                            }
                            fresh_event.to_bytes()
                        }
                        Err(_) => {
                            if phase == SplitPhase::Attempted
                                && let Some(rev) = release(store, outcome_rev.get())?
                            {
                                outcome_rev.set(rev);
                            }
                            return Ok(Outcome::Conflict(pending::UNREADABLE_COPY.into()));
                        }
                    }
                }
                Ok(None) => match &row {
                    Some(row) => row.raw.clone(),
                    None => {
                        // No cached preview and no live source. A
                        // destination write whose response was lost may
                        // still have landed: check before releasing the
                        // claim, or a discard could orphan that copy.
                        match self.read_resource(creds, &target_url) {
                            Ok(Some(stored))
                                if EventResource::parse(&stored.raw)
                                    .is_ok_and(|event| event.uid() == uid.as_str()) =>
                            {
                                match persist(
                                    store,
                                    outcome_rev.get(),
                                    SplitPhase::Confirmed,
                                    base_etag,
                                )? {
                                    Some(rev) => outcome_rev.set(rev),
                                    None => return Ok(Outcome::Discarded),
                                }
                                phase = SplitPhase::Confirmed;
                                break;
                            }
                            Ok(_) => {
                                if phase == SplitPhase::Attempted
                                    && let Some(rev) = release(store, outcome_rev.get())?
                                {
                                    outcome_rev.set(rev);
                                }
                                return Ok(Outcome::Conflict(pending::EVENT_GONE.into()));
                            }
                            Err(err) => return classify(err),
                        }
                    }
                },
                Err(err) => return classify(err),
            };
            if phase == SplitPhase::None {
                match persist(store, outcome_rev.get(), SplitPhase::Attempted, base_etag)? {
                    Some(rev) => outcome_rev.set(rev),
                    None => return Ok(Outcome::Discarded),
                }
            }
            let confirmed_etag = copied_etag.clone().or_else(|| base_etag.clone());
            wrote.set(true);
            match self.create_resource(creds, &target_url, &put_raw) {
                Ok(stored) => {
                    let landed_uid = EventResource::parse(&stored.raw)
                        .map(|event| event.uid().to_owned())
                        .unwrap_or_default();
                    if landed_uid != *uid {
                        // Release the claim: the PUT definitively did
                        // not land ours at this href.
                        match release(store, outcome_rev.get())? {
                            Some(rev) => outcome_rev.set(rev),
                            None => return Ok(Outcome::Discarded),
                        }
                        return Ok(Outcome::Conflict(pending::MOVE_TARGET_TAKEN.into()));
                    }
                    lock(store).record_server_copy_keeping_delete(
                        target_calendar.id,
                        target_href,
                        stored.etag.as_deref(),
                        &stored.raw,
                        // The PUT's own validator settles a Delete queued
                        // on the destination while the Move was pending.
                        stored.etag.as_deref(),
                    )?;
                    match persist(
                        store,
                        outcome_rev.get(),
                        SplitPhase::Confirmed,
                        &confirmed_etag,
                    )? {
                        Some(rev) => outcome_rev.set(rev),
                        None => return Ok(Outcome::Discarded),
                    }
                    phase = SplitPhase::Confirmed;
                }
                Err(SyncError::AlreadyExists) => {
                    // Maybe a lost response landed it: adopt only the
                    // very bytes this push meant to copy. An older
                    // landed version must not be treated as the source
                    // version about to be deleted.
                    match self.read_resource(creds, &target_url) {
                        Ok(Some(stored))
                            if EventResource::parse(&stored.raw).is_ok_and(|landed| {
                                EventResource::parse(&put_raw)
                                    .is_ok_and(|intended| landed.same_components(&intended))
                            }) =>
                        {
                            lock(store).record_server_copy_keeping_delete(
                                target_calendar.id,
                                target_href,
                                stored.etag.as_deref(),
                                &stored.raw,
                                // The PUT's own validator settles a Delete queued
                                // on the destination while the Move was pending.
                                stored.etag.as_deref(),
                            )?;
                            match persist(
                                store,
                                outcome_rev.get(),
                                SplitPhase::Confirmed,
                                &confirmed_etag,
                            )? {
                                Some(rev) => outcome_rev.set(rev),
                                None => return Ok(Outcome::Discarded),
                            }
                            phase = SplitPhase::Confirmed;
                        }
                        Ok(_other) => {
                            match release(store, outcome_rev.get())? {
                                Some(rev) => outcome_rev.set(rev),
                                None => return Ok(Outcome::Discarded),
                            }
                            return Ok(Outcome::Conflict(pending::EDIT_NO_LONGER_APPLIES.into()));
                        }
                        Err(err) => return classify(err),
                    }
                }
                Err(err) => {
                    // A refusal from the *target* Calendar is this
                    // Move's Conflict, never the source Calendar's
                    // read-only outcome (which would revert the
                    // source's unrelated queued work).
                    let outcome = classify(err)?;
                    let (outcome, definitive) = match outcome {
                        Outcome::ReadOnlyCalendar => {
                            (Outcome::Conflict(pending::READ_ONLY.into()), true)
                        }
                        other => {
                            let definitive =
                                matches!(other, Outcome::Conflict(_) | Outcome::ReadOnlyCalendar);
                            (other, definitive)
                        }
                    };
                    if definitive {
                        match release(store, outcome_rev.get())? {
                            Some(rev) => outcome_rev.set(rev),
                            None => return Ok(Outcome::Discarded),
                        }
                    }
                    return Ok(outcome);
                }
            }
            break;
        }
        let _ = phase;
        // Delete leg: the source copy is deleted only against the ETag
        // the moved bytes were copied at, as for any Delete.
        let source = lock(store).server_copy(calendar.id, &change.target.href)?;
        match source {
            None => {
                // The source was a local-only row cancelled when the
                // move was queued: nothing stands on the server to
                // delete, and the target copy above is the Event now.
                lock(store).remove_change_at_revision(change.id, outcome_rev.get())?;
                Ok(Outcome::Pushed)
            }
            Some(row) if row.local && *await_create => {
                // The source's own Create lands earlier in this push
                // (changes go in queue order); until it does, wait.
                Ok(Outcome::RetryLater)
            }
            Some(row) if row.local => {
                // A local-only source cancelled when the move was
                // queued: nothing of it stands on the server, and the
                // target copy above is the Event now. (Its tombstone
                // row stays as the Move's anchor until settlement
                // purges it.)
                lock(store).remove_change_at_revision(change.id, outcome_rev.get())?;
                Ok(Outcome::Pushed)
            }
            Some(row) => match self.read_resource(creds, &source_url) {
                Ok(Some(fresh)) => {
                    // A source that owed its first PUT when the move was
                    // queued is verified against the copy that PUT
                    // recorded, not a baseline from queue time.
                    // The persisted baseline is the copied version's
                    // ETag; the cached Create ETag is only a fallback
                    // before confirmation, never a substitute after it.
                    let cached_fallback = (*await_create && *start_phase != SplitPhase::Confirmed)
                        .then_some(row.etag.as_ref())
                        .flatten();
                    let baseline = copied_etag
                        .as_ref()
                        .or(base_etag.as_ref())
                        .or(cached_fallback);
                    let verified = matches!((baseline, &fresh.etag), (Some(a), Some(b)) if a == b);
                    if !verified {
                        return Ok(Outcome::Conflict(pending::DELETE_RACES_EDIT.into()));
                    }
                    wrote.set(true);
                    match self.delete_resource(creds, &source_url, fresh.etag.as_deref()) {
                        Ok(DeleteConfirmation::Uncertain(effective)) => {
                            match self.read_resource(creds, &effective) {
                                Ok(None) => {
                                    let _ = lock(store).record_server_deletion_if_server(
                                        calendar.id,
                                        &change.target.href,
                                    )?;
                                    lock(store)
                                        .remove_change_at_revision(change.id, outcome_rev.get())?;
                                    Ok(Outcome::Pushed)
                                }
                                Ok(Some(_)) => Ok(Outcome::RetryLater),
                                Err(err) => classify(err),
                            }
                        }
                        Ok(DeleteConfirmation::Confirmed) => {
                            lock(store).record_server_deletion(calendar.id, &change.target.href)?;
                            lock(store).remove_change_at_revision(change.id, outcome_rev.get())?;
                            Ok(Outcome::Pushed)
                        }
                        Err(SyncError::NotFound) => {
                            lock(store).record_server_deletion(calendar.id, &change.target.href)?;
                            lock(store).remove_change_at_revision(change.id, outcome_rev.get())?;
                            Ok(Outcome::Pushed)
                        }
                        Err(err) => classify(err),
                    }
                }
                Ok(None) => {
                    let _ = lock(store)
                        .record_server_deletion_if_server(calendar.id, &change.target.href)?;
                    lock(store).remove_change_at_revision(change.id, outcome_rev.get())?;
                    Ok(Outcome::Pushed)
                }
                Err(err) => classify(err),
            },
        }
    }

    fn push_create(
        &self,
        store: &Mutex<Store>,
        creds: &Credentials,
        calendar: &StoredCalendar,
        change: &PendingChange,
        intended_uid: &str,
        wrote: &Cell<bool>,
    ) -> Result<Outcome, SyncError> {
        let row = lock(store).server_copy(calendar.id, &change.target.href)?;
        let Some(row) = row else {
            return Ok(Outcome::Conflict(pending::EVENT_GONE.into()));
        };
        if !row.local {
            // A server copy stands at this href: proof of landing only
            // when it is the Event this intent meant to create — any
            // stored copy, ETag or not, is never proof by itself.
            let landed_uid = EventResource::parse(&row.raw)
                .map(|event| event.uid().to_owned())
                .unwrap_or_default();
            if landed_uid == intended_uid && !intended_uid.is_empty() {
                lock(store).remove_change_at_revision(change.id, change.revision)?;
                return Ok(Outcome::Pushed);
            }
            return Ok(Outcome::Conflict(pending::rejected(412)));
        }
        let url = resource_url_for(creds, calendar, &change.target.href)?;
        // Claim before sending: `claimed` is persisted in the intent
        // itself (retry bookkeeping like attempts can be reset later),
        // so a delete racing this push sees a claimed Create whose PUT
        // is already on the wire instead of cancelling its row. The
        // claim is checked: a discard that removed the intent meanwhile
        // stops the push here, before anything is sent. Attempts stay
        // counted once, by the failure path in push_calendar.
        let claimed = Intent::Create {
            uid: intended_uid.to_string(),
            claimed: true,
        };
        if !lock(store).set_intent_checked(change.id, &claimed.to_stored().1)? {
            return Ok(Outcome::Discarded);
        }
        wrote.set(true);
        match self.create_resource(creds, &url, &row.raw) {
            Ok(stored) => {
                // Verify the read-back is still this Event before its
                // bytes replace the local row or the intent settles:
                // a foreign UID there is a collision, not a landing.
                let landed_uid = EventResource::parse(&stored.raw)
                    .map(|event| event.uid().to_owned())
                    .unwrap_or_default();
                if landed_uid != intended_uid || intended_uid.is_empty() {
                    // A foreign Event stands at this href: this PUT
                    // definitively did not land ours, so the claim
                    // that protected the in-flight write is released
                    // — otherwise the Conflicted Create could neither
                    // be discarded nor safely queued a Delete (that
                    // would delete the foreign Event). The local row
                    // stays put for the user to discard or restore.
                    let unclaimed = Intent::Create {
                        uid: intended_uid.to_string(),
                        claimed: false,
                    };
                    lock(store).set_intent_checked(change.id, &unclaimed.to_stored().1)?;
                    return Ok(Outcome::Conflict(pending::rejected(412)));
                }
                // Attributable only when the PUT's own ETag matches the
                // read-back's: no intervening write changed it.
                let verified = match (&stored.put_etag, &stored.etag) {
                    (Some(put), Some(get)) if put == get => Some(put.as_str()),
                    _ => None,
                };
                lock(store).record_server_copy_keeping_delete(
                    calendar.id,
                    &change.target.href,
                    stored.etag.as_deref(),
                    &stored.raw,
                    verified,
                )?;
                lock(store).remove_change_at_revision(change.id, change.revision)?;
                Ok(Outcome::Pushed)
            }
            Err(SyncError::AlreadyExists) => self.adopt_if_landed(
                store,
                creds,
                &url,
                &change.target.href,
                intended_uid,
                change,
                change.revision,
            ),
            Err(err) => classify(err),
        }
    }

    fn push_delete(
        &self,
        store: &Mutex<Store>,
        creds: &Credentials,
        calendar: &StoredCalendar,
        change: &PendingChange,
        intent: &Intent,
        wrote: &Cell<bool>,
    ) -> Result<Outcome, SyncError> {
        let Intent::Delete {
            force,
            base_etag,
            await_create: _,
            invitation,
        } = intent
        else {
            unreachable!("push_delete is only called for a Delete intent")
        };
        let force = *force;
        let invitation = *invitation;
        // Re-read the intent as it stands now: a Create that landed
        // earlier in this same push persisted its verified ETag into
        // this Delete (await_create resolved), which the snapshot
        // taken at push start cannot see yet.
        let (current_revision, base_etag) = {
            let current = lock(store);
            let found = current
                .pending_changes()?
                .into_iter()
                .find(|pending| pending.id == change.id);
            match found {
                Some(found) => {
                    let base = match Intent::from_stored(&found.kind, &found.intent) {
                        Some(Intent::Delete { base_etag, .. }) => base_etag,
                        _ => base_etag.clone(),
                    };
                    (found.revision, base)
                }
                None => return Ok(Outcome::Discarded),
            }
        };
        // The baseline is whatever the intent carries and nothing else:
        // for an awaited Create it was persisted at landing time from
        // the Create's own verified validator. Without one (collision
        // adoption, lost response) the delete simply cannot verify —
        // it conflicts for the user to force, never borrowing an ETag
        // the mutable row happens to hold now.
        let known_etag = base_etag;
        let url = resource_url_for(creds, calendar, &change.target.href)?;
        for _ in 0..REPLAYS {
            let fresh = match self.read_resource(creds, &url) {
                Ok(Some(fresh)) => fresh,
                Ok(None) => {
                    // Already gone on the server: the delete has landed,
                    // whoever did it. Record the deletion first, so a
                    // row an earlier replay made live does not linger.
                    let _ = lock(store)
                        .record_server_deletion_if_server(calendar.id, &change.target.href)?;
                    lock(store).remove_change_at_revision(change.id, current_revision)?;
                    return Ok(Outcome::Pushed);
                }
                Err(err) => return classify(err),
            };
            // A delete queued on an Invitation replays only onto one: a
            // copy that is no longer an Invitation, or one the user now
            // organizes with attendees, must not be deleted by the stale
            // action. An unreadable copy can't be told, so it is not
            // deleted either.
            if invitation {
                let me = {
                    let store = lock(store);
                    store
                        .accounts()?
                        .into_iter()
                        .find(|account| Some(account.id) == calendar.account)
                        .map(|account| account_addresses(&account))
                        .unwrap_or_default()
                };
                // No address to tell the user by: never guess the Event is
                // theirs to delete.
                if me.is_empty() {
                    return Ok(Outcome::Conflict(pending::READ_ONLY.into()));
                }
                match EventResource::parse(&fresh.raw) {
                    Ok(event) if event.is_invitation(&me) => {}
                    Ok(_) => return Ok(Outcome::Conflict(pending::READ_ONLY.into())),
                    Err(_) => return Ok(Outcome::Conflict(pending::UNREADABLE_COPY.into())),
                }
            }
            // Deletes never win silently: the ETag is re-checked here
            // because SOGo ignores If-Match on DELETE. An unchanged
            // delete is verified only when both validators are present
            // and equal — a missing ETag on either side proves nothing
            // (Nextcloud drops it whenever it rewrites a body), so the
            // user decides instead of the delete winning by default.
            let verified = matches!((&known_etag, &fresh.etag), (Some(a), Some(b)) if a == b);
            let raced = !verified;
            if raced && !force {
                return Ok(Outcome::Conflict(pending::DELETE_RACES_EDIT.into()));
            }
            wrote.set(true);
            match self.delete_resource(creds, &url, fresh.etag.as_deref()) {
                Ok(DeleteConfirmation::Uncertain(effective)) => {
                    // A receipt answered, not the target: read the
                    // target to decide — gone settles the delete,
                    // still-present keeps the intent for a later sync.
                    // The read-back asks the effective URL: redirects
                    // may have moved the resource, and a 404 at the
                    // original href proves nothing about it there.
                    match self.read_resource(creds, &effective) {
                        Ok(None) => {
                            let _ = lock(store).record_server_deletion_if_server(
                                calendar.id,
                                &change.target.href,
                            )?;
                            lock(store).remove_change_at_revision(change.id, current_revision)?;
                            return Ok(Outcome::Pushed);
                        }
                        Ok(Some(_)) => return Ok(Outcome::RetryLater),
                        Err(err) => return classify(err),
                    }
                }
                Ok(DeleteConfirmation::Confirmed) => {
                    lock(store).record_server_deletion(calendar.id, &change.target.href)?;
                    lock(store).remove_change_at_revision(change.id, current_revision)?;
                    return Ok(Outcome::Pushed);
                }
                Err(SyncError::NotFound) => {
                    lock(store).record_server_deletion(calendar.id, &change.target.href)?;
                    lock(store).remove_change_at_revision(change.id, current_revision)?;
                    return Ok(Outcome::Pushed);
                }
                Err(SyncError::PreconditionFailed) => {
                    if force {
                        continue;
                    }
                    return Ok(Outcome::Conflict(pending::DELETE_RACES_EDIT.into()));
                }
                Err(err) => return classify(err),
            }
        }
        Ok(Outcome::RetryLater)
    }

    /// A Split, in ADR 0005's order: truncate the old Series first
    /// (`If-Match`), then create the new one — that order never duplicates
    /// an Occurrence. A 412 on the truncate sends neither; the create is
    /// retried until confirmed, and a collision there is checked for
    /// whether an earlier attempt already landed it.
    #[allow(clippy::too_many_arguments)]
    fn push_split(
        &self,
        store: &Mutex<Store>,
        creds: &Credentials,
        calendar: &StoredCalendar,
        change: &PendingChange,
        intent: &Intent,
        outcome_rev: &Cell<u32>,
        wrote: &Cell<bool>,
    ) -> Result<Outcome, SyncError> {
        let Intent::Split {
            at,
            uid,
            href: tail_href,
            phase: start_phase,
            changes: split_changes,
        } = intent
        else {
            unreachable!("push_split is only called for a Split intent")
        };
        let url = resource_url_for(creds, calendar, &change.target.href)?;
        let tail_url = resource_url_for(creds, calendar, tail_href)?;
        let mut tail_bytes: Option<Vec<u8>> = None;
        let mut truncate_done = false;
        let mut phase = *start_phase;
        // An Attempted phase carried into this push is an earlier
        // attempt whose outcome was never answered: a 412 on *this*
        // attempt definitively rejects only this attempt, and must not
        // clear the earlier uncertainty along with it.
        let uncertain_outstanding = phase == SplitPhase::Attempted;
        // Persists this Split's phase evidence, reporting whether the
        // row was there to mark: a change discarded while its fetch was
        // in flight has no row left, and the push must stop before any
        // PUT goes out for it. Attempted is written before the PUT, so
        // an uncertain outcome (PUT landed, answer lost) still protects
        // the tail; Confirmed only ever follows a direct 2xx; a
        // definitively rejected attempt clears back to None at once, so
        // neither a later fetch nor the user can mistake it for landed.
        // Compare-and-swap on (phase, revision): transitions only
        // apply from the exact state this push believes current, so a
        // concurrent push's Confirmed can never be cleared by this
        // push's stale snapshot, nor a discarding user's removal
        // mistaken for one. `attempt_rev` is the revision token of
        // this push's own Attempted mark.
        let mut attempt_rev: Option<u32> = None;
        let phase_text = |phase: SplitPhase| -> &'static str {
            match phase {
                SplitPhase::None => "none",
                SplitPhase::Attempted => "attempted",
                SplitPhase::Confirmed => "confirmed",
            }
        };
        let persist_phase = |store: &Mutex<Store>,
                             expect_rev: u32,
                             phase: SplitPhase|
         -> Result<Option<u32>, SyncError> {
            let split = Intent::Split {
                at: (*at).clone(),
                uid: (*uid).clone(),
                href: (*tail_href).clone(),
                phase,
                changes: split_changes.clone(),
            };
            Ok(lock(store).set_intent_at_revision(change.id, expect_rev, &split.to_stored().1)?)
        };
        for _ in 0..REPLAYS {
            let before = lock(store).server_copy(calendar.id, &change.target.href)?;
            let before_etag = before.as_ref().and_then(|row| row.etag.clone());
            let before_version = before.as_ref().map(|row| row.version);
            let before_raw = before.map(|row| row.raw);
            let (fresh, mut event) = match self.fetch_fresh(creds, &url)? {
                Fresh::Present(fetched) => {
                    let FetchedEvent { fresh, event } = *fetched;
                    (fresh, event)
                }
                Fresh::Gone => {
                    // An Attempted phase standing at exactly this push's
                    // snapshot revision with no recorded attempt outcome
                    // may still be in flight in a concurrent push (its
                    // PUT has not answered): a 404 read meanwhile proves
                    // nothing about that PUT, so the phase and the saved
                    // tail stay protected and this push simply defers.
                    // Once a deferral is recorded (attempts > 0) no PUT
                    // is still outstanding for this revision and the
                    // settlement below may proceed.
                    if phase == SplitPhase::Attempted
                        && attempt_rev.is_none()
                        && change.attempts == 0
                    {
                        return Ok(Outcome::RetryLater);
                    }
                    // A Confirmed truncate whose head was deleted since:
                    // the confirmation itself is proof, so finish the
                    // Split from the saved tail instead of clearing the
                    // phase and stranding its Occurrences. The head's
                    // deletion is recorded first, under the same ETag,
                    // bytes, and revision checks as an ordinary 404
                    // settlement (the intent itself stands: Confirmed
                    // is not cleared, and its revision does not move) —
                    // otherwise the cached untruncated head would
                    // outlive the Split intent and resurrect beside
                    // the tail in the view.
                    if phase == SplitPhase::Confirmed && attempt_rev.is_none() {
                        let recorded = lock(store).settle_gone(
                            change.id,
                            change.revision,
                            calendar.id,
                            &change.target.href,
                            before_etag.as_deref(),
                            before_raw.as_deref(),
                            before_version,
                            None,
                            false,
                        )?;
                        if !recorded {
                            return Ok(Outcome::Discarded);
                        }
                        truncate_done = true;
                        break;
                    }
                    // Settled atomically: ETag comparison, the
                    // revision-checked phase clear, and the tombstone
                    // commit in one transaction. A delayed 404 landing
                    // after a concurrent push confirmed the truncate
                    // (whose revision moved even when its read-back
                    // failed and the ETag stayed put) stands down here
                    // instead of clearing that phase or tombstoning the
                    // fresh head.
                    let clear_rev = attempt_rev.unwrap_or(change.revision);
                    let cleared = Intent::Split {
                        at: (*at).clone(),
                        uid: (*uid).clone(),
                        href: (*tail_href).clone(),
                        phase: SplitPhase::None,
                        changes: split_changes.clone(),
                    };
                    let settled = lock(store).settle_gone(
                        change.id,
                        clear_rev,
                        calendar.id,
                        &change.target.href,
                        before_etag.as_deref(),
                        before_raw.as_deref(),
                        before_version,
                        Some(&cleared.to_stored().1),
                        false,
                    )?;
                    if !settled {
                        return Ok(Outcome::Discarded);
                    }
                    outcome_rev.set(clear_rev + 1);
                    return Ok(Outcome::Conflict(pending::EVENT_GONE.into()));
                }
                Fresh::Unreadable => {
                    return Ok(Outcome::Conflict(pending::UNREADABLE_COPY.into()));
                }
                Fresh::Unavailable => return Ok(Outcome::RetryLater),
            };
            if event.organizer_with_attendees() {
                return Ok(Outcome::Conflict(pending::READ_ONLY.into()));
            }
            // Compose the tail from this fresh copy before truncating: once
            // the truncate lands, the cut Occurrence is gone to compose from.
            match event.split_tail(at, uid) {
                Ok(tail) => {
                    let mut tail = tail;
                    if let Some(changes) = split_changes {
                        let mut parsed = match EventResource::parse(&tail) {
                            Ok(parsed) => parsed,
                            Err(_) => {
                                return Ok(Outcome::Conflict(pending::UNREADABLE_COPY.into()));
                            }
                        };
                        if event.retime_tail(&mut parsed, at, changes).is_err() {
                            return Ok(Outcome::Conflict(pending::EDIT_NO_LONGER_APPLIES.into()));
                        }
                        tail = parsed.to_bytes();
                    }
                    tail_bytes = Some(tail);
                }
                Err(SplitError::CutGone) => {
                    // The cut is gone from this copy. Only a confirmed
                    // truncate of *this* Split proves we removed it: an
                    // attempt — even one whose bound the standing copy
                    // happens to match — is not proof, because another
                    // client truncating to the same bound looks exactly
                    // the same, RDATEs and all. Unconfirmed stays a
                    // Conflict with the tail preserved locally.
                    if phase != SplitPhase::Confirmed || !event.ends_before(at).unwrap_or(false) {
                        return Ok(Outcome::Conflict(pending::OCCURRENCE_GONE.into()));
                    }
                    truncate_done = true;
                }
                Err(SplitError::NotSeries) => {
                    // A confirmed truncate can leave a one-off head
                    // (DTSTART plus partitioned RDATEs, no rule left):
                    // recognized by the persisted confirmation agreeing
                    // with a head that ends before the cut — unconfirmed
                    // one-off heads stay on the conflict path.
                    if phase == SplitPhase::Confirmed && event.ends_before(at).unwrap_or(false) {
                        truncate_done = true;
                    } else {
                        return Ok(Outcome::Conflict(pending::EVENT_GONE.into()));
                    }
                }
                Err(SplitError::BadCut) => {
                    return Ok(Outcome::Conflict(pending::UNREADABLE_INTENT.into()));
                }
                Err(SplitError::UnresolvedZone) => {
                    return Ok(Outcome::Conflict(pending::UNREADABLE_COPY.into()));
                }
            }
            if truncate_done {
                if let Some(tail) = &tail_bytes {
                    lock(store).record_local_copy(calendar.id, tail_href, tail)?;
                }
                lock(store).record_server_copy_keeping_delete(
                    calendar.id,
                    &change.target.href,
                    fresh.etag.as_deref(),
                    &fresh.raw,
                    None,
                )?;
                break;
            }
            if let Err(err) = event.truncate_at(at) {
                return Ok(Outcome::Conflict(match err {
                    SplitError::CutGone | SplitError::NotSeries => pending::OCCURRENCE_GONE.into(),
                    SplitError::BadCut => pending::UNREADABLE_INTENT.into(),
                    SplitError::UnresolvedZone => pending::UNREADABLE_COPY.into(),
                }));
            }
            if fresh.etag.is_none() {
                // No validator, no safe truncate (same rule as edits):
                // keep the intent for a sync that can prove its write.
                return Ok(Outcome::NoValidator);
            }
            // Attempted and the recomposed tail are persisted in ONE
            // store transaction, checked against this push's expected
            // phase+revision, BEFORE the PUT goes out: if the user
            // discarded this Split while the fetch was in flight, no
            // row remains to mark and neither tail nor PUT may follow;
            // a concurrent push's transition likewise aborts this one.
            let Some(tail) = &tail_bytes else {
                return Ok(Outcome::RetryLater);
            };
            let attempted = Intent::Split {
                at: (*at).clone(),
                uid: (*uid).clone(),
                href: (*tail_href).clone(),
                phase: SplitPhase::Attempted,
                changes: split_changes.clone(),
            };
            let saved = lock(store).save_split_tail_attempt(
                change.id,
                phase_text(phase),
                attempt_rev.unwrap_or(change.revision),
                &attempted.to_stored().1,
                calendar.id,
                tail_href,
                tail,
            )?;
            let Some(rev) = saved else {
                return Ok(Outcome::Discarded);
            };
            attempt_rev = Some(rev);
            outcome_rev.set(rev);
            phase = SplitPhase::Attempted;
            lock(store).record_server_copy_keeping_delete(
                calendar.id,
                &change.target.href,
                fresh.etag.as_deref(),
                &fresh.raw,
                None,
            )?;
            wrote.set(true);
            match self.put_resource(creds, &url, &event.to_bytes(), fresh.etag.as_deref()) {
                Ok((effective, PutConfirmation::Confirmed)) => {
                    // The PUT answered 2xx directly: confirmed, whatever
                    // the read-back says. Only now does a missing cut
                    // prove this Split truncated the head. Read back
                    // from the URL that accepted the write.
                    let confirmed = match attempt_rev {
                        Some(rev) => persist_phase(store, rev, SplitPhase::Confirmed)?,
                        None => None,
                    };
                    if let Some(new_rev) = confirmed {
                        attempt_rev = Some(new_rev);
                        outcome_rev.set(new_rev);
                    } else {
                        // A concurrent push transitioned first (cleared
                        // or confirmed): our own PUT just answered 2xx
                        // directly, which is proof regardless — record
                        // Confirmed unconditionally while the row
                        // lives, advancing the revision in the same
                        // operation so the returned token invalidates
                        // the concurrent attempt's outcome (adopting
                        // its standing revision would share a token
                        // with its Attempted outcome instead).
                        let forced = Intent::Split {
                            at: (*at).clone(),
                            uid: (*uid).clone(),
                            href: (*tail_href).clone(),
                            phase: SplitPhase::Confirmed,
                            changes: split_changes.clone(),
                        };
                        let Some(forced_rev) = lock(store)
                            .set_intent_bumping_revision(change.id, &forced.to_stored().1)?
                        else {
                            return Ok(Outcome::Discarded);
                        };
                        attempt_rev = Some(forced_rev);
                        outcome_rev.set(forced_rev);
                    }
                    match self.read_resource(creds, &effective) {
                        Ok(Some(stored)) => {
                            lock(store).record_server_copy_keeping_delete(
                                calendar.id,
                                &change.target.href,
                                stored.etag.as_deref(),
                                &stored.raw,
                                None,
                            )?;
                        }
                        Ok(None) => return Ok(Outcome::RetryLater),
                        Err(err) => return classify(err),
                    }
                    truncate_done = true;
                    break;
                }
                // A receipt-chain answer does not establish the
                // mutation: stay Attempted (tail protected) and let a
                // later sync verify the head before creating anything.
                Ok((_, PutConfirmation::Uncertain)) => return Ok(Outcome::RetryLater),
                Err(SyncError::PreconditionFailed) | Err(SyncError::NotFound) => {
                    // Definitively rejected: this attempt landed nothing.
                    // Clear it at once — before the retry's fetch — so a
                    // later missing cut can never be attributed to it.
                    // Unless an earlier attempt is still uncertain: its
                    // PUT may yet land, and clearing would let a later
                    // discard strand the tail it truncated.
                    if !uncertain_outstanding
                        && let Some(rev) = attempt_rev
                        && let Some(new_rev) = persist_phase(store, rev, SplitPhase::None)?
                    {
                        attempt_rev = Some(new_rev);
                        outcome_rev.set(new_rev);
                        phase = SplitPhase::None;
                    }
                    continue;
                }
                Err(err) => {
                    // A definitive rejection (4xx/403) proves nothing
                    // landed: clear the attempt so discard works again.
                    // Anything else (network, 5xx) stays uncertain and
                    // keeps the Attempted protection.
                    if !uncertain_outstanding
                        && matches!(err, SyncError::Rejected(_) | SyncError::Forbidden)
                        && let Some(rev) = attempt_rev
                        && let Some(new_rev) = persist_phase(store, rev, SplitPhase::None)?
                    {
                        outcome_rev.set(new_rev);
                    }
                    return classify(err);
                }
            }
        }
        if !truncate_done {
            // Every replay lost its race on the truncate: each PUT was
            // definitively rejected, so nothing landed and the phase
            // clears — discard is available again. A 412 here goes
            // through the Conflict path (issue #7): the Series moved
            // under the cut three times, and the user decides whether
            // the Split still applies.
            if !uncertain_outstanding
                && let Some(rev) = attempt_rev
                && let Some(new_rev) = persist_phase(store, rev, SplitPhase::None)?
            {
                outcome_rev.set(new_rev);
            }
            return Ok(Outcome::Conflict(pending::SPLIT_RACED.into()));
        }
        // The truncate stands (or stood already); the create is what may
        // still owe. Without composed tail bytes there is nothing to land.
        let Some(tail) = tail_bytes.or_else(|| {
            lock(store)
                .server_copy(calendar.id, tail_href)
                .ok()
                .flatten()
                .map(|row| row.raw)
        }) else {
            return Ok(Outcome::RetryLater);
        };
        wrote.set(true);
        match self.create_resource(creds, &tail_url, &tail) {
            Ok(stored) => {
                let landed_uid = EventResource::parse(&stored.raw)
                    .map(|event| event.uid().to_owned())
                    .unwrap_or_default();
                if landed_uid != *uid {
                    return Ok(Outcome::Conflict(pending::rejected(412)));
                }
                let verified = match (&stored.put_etag, &stored.etag) {
                    (Some(put), Some(get)) if put == get => Some(put.as_str()),
                    _ => None,
                };
                lock(store).record_server_copy_keeping_delete(
                    calendar.id,
                    tail_href,
                    stored.etag.as_deref(),
                    &stored.raw,
                    verified,
                )?;
                lock(store)
                    .remove_change_at_revision(change.id, attempt_rev.unwrap_or(change.revision))?;
                Ok(Outcome::Pushed)
            }
            Err(SyncError::AlreadyExists) => self.adopt_if_landed(
                store,
                creds,
                &tail_url,
                tail_href,
                uid,
                change,
                attempt_rev.unwrap_or(change.revision),
            ),
            Err(err) => classify(err),
        }
    }

    /// Pulls one Calendar: applies the server's changes and saves the new
    /// sync position. Each change is stored as it arrives, so a pull that
    /// fails partway keeps what it already applied; the position is not
    /// advanced, and the next pull applies the same changes again. A
    /// Calendar Disabled meanwhile stops the pull before its next write
    /// with [`SyncError::Dormant`].
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn sync_calendar(
        &self,
        store: &Mutex<Store>,
        login: Option<&Login<'_>>,
        url: &Url,
        calendar: &StoredCalendar,
        ctag: Option<String>,
        now: Timestamp,
        force_reconcile: bool,
    ) -> Result<SyncReport, SyncError> {
        let state = lock(store).sync_state(calendar.id)?;
        let full_due = state.last_reconcile.is_none_or(|last| {
            // A checkpoint in the future means the clock moved backward:
            // reconcile rather than postponing a day past the interval.
            now < last || now.as_second() - last.as_second() >= FULL_RECONCILE_EVERY_SECS
        });

        let mut fetched = 0;
        let mut removed = 0;
        let mut reconciled = false;
        let (token, ctag) =
            match dav::sync_collection(&self.client, url, login, state.sync_token.as_deref()) {
                Ok((url, report)) => {
                    // The answering URL: after a redirect, relative hrefs
                    // resolve against the collection that answered, not the
                    // one that was asked.
                    let deleted = deleted_hrefs(&url, &report.changes);
                    let (f, r) = self.apply(store, &url, login, calendar.id, &report.changes)?;
                    fetched += f;
                    removed += r;
                    if force_reconcile || full_due || ctag != state.ctag {
                        let (f, r) = self.reconcile(store, &url, login, calendar.id, &deleted)?;
                        fetched += f;
                        removed += r;
                        reconciled = true;
                    }
                    (Some(report.token), ctag)
                }
                Err(DavError::StaleSyncToken) => {
                    // Only Radicale says so; the others silently return a partial
                    // list. A tokenless report lists everything present, but a
                    // stored href it omits is only confirmed by the reconcile.
                    let (url, report) = dav::sync_collection(&self.client, url, login, None)?;
                    let deleted = deleted_hrefs(&url, &report.changes);
                    let (f, r) = self.apply(store, &url, login, calendar.id, &report.changes)?;
                    fetched += f;
                    removed += r;
                    let (f, r) = self.reconcile(store, &url, login, calendar.id, &deleted)?;
                    fetched += f;
                    removed += r;
                    reconciled = true;
                    let ctag = dav::calendar_probe(&self.client, &url, login)?.ctag;
                    (Some(report.token), ctag)
                }
                Err(DavError::SyncUnsupported) => {
                    // No `sync-collection` on this server: the ctag gates a full
                    // reconcile, which is all the change detection there is.
                    if force_reconcile || full_due || ctag != state.ctag {
                        let (f, r) =
                            self.reconcile(store, url, login, calendar.id, &HashSet::new())?;
                        fetched += f;
                        removed += r;
                        reconciled = true;
                    }
                    (None, ctag)
                }
                Err(other) => return Err(other.into()),
            };
        // Another run may have completed while this one waited on the
        // server: save only when the checkpoint is still the one this run
        // started from, compared and written under one lock, so a slower
        // run never rolls back a newer token. The copies this run fetched
        // stay stored either way.
        lock_unless_dormant(store, calendar.id)?.set_sync_state_if(
            calendar.id,
            &state,
            &SyncState {
                sync_token: token,
                ctag,
                last_reconcile: if reconciled {
                    Some(now)
                } else {
                    state.last_reconcile
                },
            },
        )?;
        Ok(SyncReport {
            calendar: calendar.id,
            failed: None,
            lifecycle: Vec::new(),
            fetched,
            removed,
            reconciled,
        })
    }

    /// Applies one `sync-collection` answer: changed resources are GETs and
    /// stored, deleted ones forgotten. Tombstoned resources are skipped when
    /// listed as changed; their Pending changes own them until replay.
    fn apply(
        &self,
        store: &Mutex<Store>,
        url: &Url,
        login: Option<&Login<'_>>,
        calendar: CalendarId,
        changes: &[dav::SyncChange],
    ) -> Result<(u32, u32), SyncError> {
        let mut fetched = 0;
        let mut removed = 0;
        for change in changes {
            match change {
                dav::SyncChange::Changed { href, etag } => {
                    let path = resource_path(url, href)?;
                    let stored = lock(store).server_copy(calendar, &path)?;
                    match stored {
                        // A stored ETag that matches a reported one is
                        // current. A missing ETag on either side proves
                        // nothing — Nextcloud drops ETags whenever it
                        // rewrites the body — so it is fetched, never
                        // skipped.
                        Some(known)
                            if !known.deleted && known.etag.is_some() && known.etag == *etag =>
                        {
                            continue;
                        }
                        Some(known) if known.deleted => continue,
                        // A locally composed row is never overwritten by a
                        // pull: its intent owns it until its own push
                        // lands, whatever the server lists at its href.
                        Some(known) if known.local => continue,
                        _ => {}
                    }
                    match dav::get(&self.client, &resource_url(url, &path)?, login)? {
                        Some(found) => match store_fetched(store, calendar, &path, &found)? {
                            Stored::Fetched => fetched += 1,
                            Stored::SkippedTask => {}
                            // The task retired an Event that lived at this
                            // href: the Occurrence views lose one.
                            Stored::RetiredEvent => removed += 1,
                        },
                        None => {
                            // Rechecked under the applying lock: a Create
                            // queued during the GET owns the row now.
                            if lock_unless_dormant(store, calendar)?
                                .record_server_deletion_if_server(calendar, &path)?
                            {
                                removed += 1;
                            }
                        }
                    }
                }
                dav::SyncChange::Deleted { href } => {
                    let path = resource_path(url, href)?;
                    // A tombstone is already gone: re-reporting it rewrites
                    // nothing and counts nothing.
                    let was_live = {
                        let mut guard = lock_unless_dormant(store, calendar)?;
                        if guard
                            .server_copy(calendar, &path)?
                            .is_some_and(|known| !known.deleted && !known.local)
                        {
                            guard.record_server_deletion(calendar, &path)?;
                            true
                        } else {
                            false
                        }
                    };
                    if was_live {
                        removed += 1;
                    }
                }
            }
        }
        Ok((fetched, removed))
    }

    /// The full reconcile: diff a Depth-1 ETag listing against the store,
    /// fetch what moved, and forget what the server confirms gone. A stored
    /// href missing from the listing but answering its GET is windowed out,
    /// not deleted: its fresh copy is stored.
    fn reconcile(
        &self,
        store: &Mutex<Store>,
        url: &Url,
        login: Option<&Login<'_>>,
        calendar: CalendarId,
        reported_deleted: &HashSet<String>,
    ) -> Result<(u32, u32), SyncError> {
        // Members are fetched where the listing answered, which a redirect
        // may have moved from `url`.
        let (answering, listed) = dav::etags(&self.client, url, login)?;
        let url = &answering;
        let listing: HashMap<String, Option<String>> = listed
            .into_iter()
            .map(|(href, etag)| resource_path(url, &href).map(|path| (path, etag)))
            .collect::<Result<_, _>>()?;
        let stored: HashMap<String, Option<String>> =
            lock(store).resource_etags(calendar)?.into_iter().collect();
        let mut fetched = 0;
        let mut removed = 0;
        for (path, etag) in &listing {
            // Equal ETags mean current; a missing ETag on either side
            // proves nothing, so it is fetched, never skipped.
            let current = match (stored.get(path), etag) {
                (Some(Some(known)), Some(listed)) => known == listed,
                _ => false,
            };
            if current {
                continue;
            }
            // A tombstoned resource stays dead: its Pending change owns it
            // until replay, even when the server still lists it. A
            // locally composed row is likewise the push's to settle:
            // fetched or 404'd here it would lose the very bytes its
            // intent still owes the server.
            if lock(store)
                .server_copy(calendar, path)?
                .is_some_and(|known| known.deleted || known.local)
            {
                continue;
            }
            match dav::get(&self.client, &resource_url(url, path)?, login)? {
                Some(found) => match store_fetched(store, calendar, path, &found)? {
                    Stored::Fetched => fetched += 1,
                    Stored::SkippedTask => {}
                    Stored::RetiredEvent => removed += 1,
                },
                None => {
                    if lock_unless_dormant(store, calendar)?
                        .record_server_deletion_if_server(calendar, path)?
                    {
                        removed += 1;
                    }
                }
            }
        }
        for path in stored.keys() {
            if listing.contains_key(path) {
                continue;
            }
            if reported_deleted.contains(path) {
                if lock_unless_dormant(store, calendar)?
                    .record_server_deletion_if_server(calendar, path)?
                {
                    removed += 1;
                }
            } else {
                match dav::get(&self.client, &resource_url(url, path)?, login)? {
                    None => {
                        if lock_unless_dormant(store, calendar)?
                            .record_server_deletion_if_server(calendar, path)?
                        {
                            removed += 1;
                        }
                    }
                    Some(found) => match store_fetched(store, calendar, path, &found)? {
                        Stored::Fetched => fetched += 1,
                        Stored::SkippedTask => {}
                        Stored::RetiredEvent => removed += 1,
                    },
                }
            }
        }
        Ok((fetched, removed))
    }
}

impl Default for Sync {
    fn default() -> Self {
        Self::new()
    }
}

/// One login for direct resource calls; borrowed from [`Credentials`].
fn login(creds: &Credentials) -> Login<'_> {
    Login {
        username: &creds.username,
        password: &creds.password,
    }
}

/// The URL must belong to the Account: the password goes only to the origin
/// it was typed in for. The sync's own URLs are built origin-checked, but
/// these methods take any URL from their caller.
fn check_origin(creds: &Credentials, url: &Url) -> Result<(), SyncError> {
    let base = checked_url(&creds.base_url).map_err(|err| SyncError::Setup(err.to_string()))?;
    if url.origin() != base.origin() {
        return Err(SyncError::Setup(
            "the resource URL is on another server".into(),
        ));
    }
    Ok(())
}

impl Sync {
    /// GETs a resource; `None` means the server no longer has it. The replay
    /// re-checks ETags through this before every write and delete.
    pub fn read_resource(
        &self,
        creds: &Credentials,
        url: &Url,
    ) -> Result<Option<Resource>, SyncError> {
        check_origin(creds, url)?;
        Ok(dav::get(&self.client, url, Some(&login(creds)))?.map(Resource::from))
    }

    /// PUTs a resource and returns what the server stored: the body is
    /// always GET back, because servers rewrite it. `etag` is the `If-Match`
    /// precondition; `None` overwrites unconditionally.
    pub fn write_resource(
        &self,
        creds: &Credentials,
        url: &Url,
        body: &[u8],
        etag: Option<&str>,
    ) -> Result<Resource, SyncError> {
        check_origin(creds, url)?;
        Ok(dav::put_then_get(&self.client, url, &login(creds), body, etag)?.into())
    }

    /// PUTs a resource without reading it back and reports what the
    /// answer proves, plus the URL that accepted the write (a redirect
    /// may have moved it). The Split truncate confirms its phase only
    /// on a direct 2xx; a receipt-chain answer stays uncertain until
    /// the read-back verifies the head.
    pub fn put_resource(
        &self,
        creds: &Credentials,
        url: &Url,
        body: &[u8],
        etag: Option<&str>,
    ) -> Result<(Url, PutConfirmation), SyncError> {
        check_origin(creds, url)?;
        let outcome = dav::put_only(&self.client, url, &login(creds), body, etag)?;
        Ok((
            outcome.url,
            if outcome.confirmed {
                PutConfirmation::Confirmed
            } else {
                PutConfirmation::Uncertain
            },
        ))
    }

    /// PUTs a resource that must not exist yet (`If-None-Match: *`) and
    /// returns what the server stored. A collision is [`SyncError::AlreadyExists`].
    /// Hrefs are never reused: Nextcloud's trashbin makes a second delete of
    /// the same href fail, so every created resource gets a fresh href.
    pub fn create_resource(
        &self,
        creds: &Credentials,
        url: &Url,
        body: &[u8],
    ) -> Result<Resource, SyncError> {
        check_origin(creds, url)?;
        Ok(dav::create_then_get(&self.client, url, &login(creds), body)?.into())
    }

    /// Deletes a resource and reports what the answer proved: a direct
    /// 2xx confirms; a receipt-chain answer is uncertain until the
    /// target is read back. `etag` is the `If-Match` precondition, but
    /// SOGo ignores it and deletes anyway, so the replay re-checks the
    /// ETag through [`Sync::read_resource`] first.
    pub fn delete_resource(
        &self,
        creds: &Credentials,
        url: &Url,
        etag: Option<&str>,
    ) -> Result<DeleteConfirmation, SyncError> {
        check_origin(creds, url)?;
        let outcome = dav::delete(&self.client, url, &login(creds), etag)?;
        Ok(if outcome.confirmed {
            DeleteConfirmation::Confirmed
        } else {
            DeleteConfirmation::Uncertain(outcome.resource)
        })
    }
}

/// How many times one push re-fetches and replays after a 412 before it
/// backs off and tries again on a later sync.
const REPLAYS: usize = 3;

/// One resource fetched for replay. A task that took the href counts as
/// gone: the Event the intent aimed at is no longer there.
enum Fresh {
    Present(Box<FetchedEvent>),
    Gone,
    Unreadable,
    Unavailable,
}

/// A fetched resource and its parsed Event, boxed inside [`Fresh`] so the
/// enum stays small next to its unit variants.
struct FetchedEvent {
    fresh: Resource,
    event: EventResource,
}

/// What replaying one intent came to.
enum Outcome {
    /// Landed on the server (or, for a Reply to a gone Invitation,
    /// silently done).
    Pushed,
    /// Cannot apply; the string is the Conflict's reason code.
    Conflict(String),
    /// No verdict: back off and try on a later sync. Intents never expire.
    RetryLater,
    /// No verdict either, but the reason is known: the fetched copy
    /// carried no ETag, so no safe `If-Match` write exists. Counted
    /// apart in [`PushReport::no_validator`] so callers can say why.
    NoValidator,
    /// The user discarded this change while its push was in flight:
    /// nothing more is sent for it, this round or any other.
    Discarded,
    /// The server forbade the write: the Calendar is read-only, so every
    /// Pending change of it reverts to the server copy.
    ReadOnlyCalendar,
}

/// Maps a write's failure to what the push does with it. Fatal kinds
/// (login refused, unusable setup, a broken store) propagate; a forbidden
/// write reverts the Calendar; another client error is the user's
/// `Rejected by server` Conflict to decide.
fn classify(err: SyncError) -> Result<Outcome, SyncError> {
    Ok(match err {
        SyncError::Unauthorized
        | SyncError::Setup(_)
        | SyncError::Store(_)
        | SyncError::Dormant => {
            return Err(err);
        }
        SyncError::Forbidden => Outcome::ReadOnlyCalendar,
        // A timeout or throttling answer is no verdict on the intent:
        // back off and try again, never a permanent Conflict.
        SyncError::Rejected(408 | 429) => Outcome::RetryLater,
        SyncError::Rejected(status) => Outcome::Conflict(pending::rejected(status)),
        SyncError::AlreadyExists => Outcome::Conflict(pending::rejected(412)),
        SyncError::PreconditionFailed | SyncError::NotFound => Outcome::RetryLater,
        SyncError::Server(_) => Outcome::RetryLater,
    })
}

/// The wait before a change's next attempt: 30 s, doubling, capped at
/// 5 minutes. `attempts` counts the failures so far.
fn backoff(attempts: u32) -> jiff::SignedDuration {
    let secs = 30i64.saturating_mul(1i64 << attempts.min(10)).min(5 * 60);
    jiff::SignedDuration::from_secs(secs)
}

fn parse_fresh(raw: &[u8]) -> Result<EventResource, ()> {
    EventResource::parse(raw).map_err(|_| ())
}

/// Whether a Reply's answer shows on the very attendee line the intent named
/// of the read-back: a 2xx PUT that did not store it is a failed Reply, not a
/// sent one (#22 rule 3). The returned resource may spell the Override's
/// RECURRENCE-ID differently than the copy the intent was queued against, so
/// the queued identity is resolved against it first.
fn reply_persisted(raw: &[u8], intent: &Intent, recurrence_id: &str) -> bool {
    let Intent::Edit(crate::ical::Edit::SetPartstat {
        attendee, partstat, ..
    }) = intent
    else {
        return false;
    };
    parse_fresh(raw).is_ok_and(|event| event.carries_answer(attendee, partstat, recurrence_id))
}

/// Whether a forced resend reached a delivery attempt: the ORGANIZER's
/// `SCHEDULE-STATUS` now reports one of RFC 6638 §3.2.9's delivery codes
/// (1.0 in progress, 1.1 sent, 1.2 delivered). A failure code, 2.3
/// ("invalid parameter ignored", §7.2), an unknown code or no status at
/// all proves nothing was sent. The value is a statcode or a quoted list
/// of them (§7.3): the first one speaks for this Reply.
fn resend_delivered(after: Option<&str>) -> bool {
    after.is_some_and(|after| {
        matches!(
            after
                .split(',')
                .next()
                .unwrap_or_default()
                .trim()
                .trim_matches('"'),
            "1.0" | "1.1" | "1.2"
        )
    })
}

/// The URL of one stored resource path on this Account's server.
fn resource_url_for(
    creds: &Credentials,
    calendar: &StoredCalendar,
    path: &str,
) -> Result<Url, SyncError> {
    let base = checked_url(&creds.base_url).map_err(|err| SyncError::Setup(err.to_string()))?;
    let cal_url = calendar_url(&base, &calendar.href)?;
    resource_url(&cal_url, path)
}

/// Reverts every live Pending change of a read-only Calendar to the server
/// copy, keeping the rows as the dismissible notice of how many there
/// were. Returns how many reverted. A Calendar Disabled meanwhile keeps
/// its remaining changes for replay on re-enable (ADR 0010).
fn revert_calendar(store: &Mutex<Store>, calendar: CalendarId) -> Result<u32, SyncError> {
    let changes: Vec<PendingChange> = lock(store)
        .pending_changes()?
        .into_iter()
        .filter(|change| {
            change.target.calendar == calendar && !matches!(change.state, ChangeState::Reverted)
        })
        .collect();
    let mut reverted = 0;
    for change in &changes {
        match lock_unless_dormant(store, calendar) {
            Ok(_) => {}
            Err(SyncError::Dormant) => break,
            Err(err) => return Err(err),
        }
        match Intent::from_stored(&change.kind, &change.intent) {
            Some(Intent::Create { uid, .. }) => {
                // A server copy of this very Event already stands (the
                // app stopped after storing it but before settling): it
                // landed, so it settles instead of being hidden.
                let landed = lock(store)
                    .server_copy(calendar, &change.target.href)?
                    .is_some_and(|row| {
                        !row.local
                            && !row.deleted
                            && !uid.is_empty()
                            && EventResource::parse(&row.raw).is_ok_and(|event| event.uid() == uid)
                    });
                if landed {
                    lock(store).remove_change_at_revision(change.id, change.revision)?;
                    continue;
                }
                let _ = lock(store).tombstone(calendar, &change.target.href);
            }
            Some(Intent::Split {
                phase: SplitPhase::Attempted | SplitPhase::Confirmed,
                ..
            }) => {
                // This Split's truncate is attempted-or-confirmed on the
                // server: reverting cannot untruncate it, and tombstoning
                // the tail would strand its Occurrences. It stays pending
                // for a later push instead of counting in the notice. A
                // definitively rejected attempt clears its phase first,
                // so only genuinely uncertain Splits are skipped here.
                continue;
            }
            Some(Intent::Split { href, .. }) => {
                let _ = lock(store).tombstone(calendar, &href);
            }
            Some(Intent::Move {
                phase: SplitPhase::Attempted | SplitPhase::Confirmed,
                ..
            }) => {
                // The create in the target may already stand on the
                // server: reverting cannot uncreate it. Like an
                // attempted Split, the Move stays pending for a later
                // push instead of counting in the notice.
                continue;
            }
            Some(Intent::Move { .. }) => {
                // Unsent: discard it whole — the source stands again
                // (restored as its cancelled Create when it was one)
                // and the destination preview goes with it. The
                // discard removes the change, so no Reverted mark.
                // Whether the discard lands or fails, never fall
                // through to the Reverted mark: a failed discard
                // leaves the Move pending (and retryable), not
                // silently dropped with the source still hidden.
                let _ = crate::pending::discard_change(&mut lock(store), change.id);
                continue;
            }
            Some(Intent::Delete { .. }) => {
                let _ = lock(store).untombstone(calendar, &change.target.href);
            }
            _ => {}
        }
        lock(store).mark_reverted_with_reason(change.id, pending::READ_ONLY_CALENDAR)?;
        reverted += 1;
    }
    Ok(reverted)
}

/// The hrefs a change acts on: its target, plus a Split's new Series —
/// the resources whose later intents must wait for this one to resolve.
fn affected_hrefs(change: &PendingChange) -> Vec<String> {
    let mut hrefs = vec![change.target.href.clone()];
    if let Some(tail) = Intent::split_tail_href(&change.kind, &change.intent) {
        hrefs.push(tail.to_owned());
    }
    hrefs
}

/// Runs `work` holding the Calendar's sync lock: an overlapping run on
/// the same Calendar (the tray timer against a user-triggered sync)
/// waits for this one instead of interleaving its fetches and pushes.
/// `work` gets `now` moved on by the wait, so a retry that came due
/// meanwhile is not deferred against the time the run was started.
/// Whether `calendar` still belongs to `account` in the store right now.
fn calendar_exists(
    store: &Mutex<Store>,
    account: AccountId,
    calendar: CalendarId,
) -> Result<bool, SyncError> {
    Ok(lock(store)
        .calendars(account)?
        .iter()
        .any(|c| c.id == calendar))
}

/// `now` moved on by the time since `started`: a run that began at
/// `now` gives each Calendar the time it reaches it, not the run's start.
/// A retry's `next_attempt_at` must be compared with the time this
/// Calendar actually starts.
fn elapsed_since(now: Timestamp, started: std::time::Instant) -> Timestamp {
    let elapsed =
        jiff::SignedDuration::try_from(started.elapsed()).unwrap_or(jiff::SignedDuration::MAX);
    now.checked_add(elapsed).unwrap_or(Timestamp::MAX)
}

/// The Calendars a sync run works: everything not dormant.
fn eligible_calendars(calendars: &[StoredCalendar]) -> Vec<CalendarId> {
    calendars
        .iter()
        .filter(|calendar| !calendar.gone && !calendar.disabled)
        .map(|calendar| calendar.id)
        .collect()
}

pub(crate) fn exclusive<T>(
    store: &Mutex<Store>,
    calendar: CalendarId,
    now: Timestamp,
    work: impl FnOnce(Timestamp) -> T,
) -> T {
    let calendar_lock = lock(store).calendar_sync_lock(calendar);
    let waiting = std::time::Instant::now();
    let _turn = calendar_lock
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let waited =
        jiff::SignedDuration::try_from(waiting.elapsed()).unwrap_or(jiff::SignedDuration::MAX);
    work(now.checked_add(waited).unwrap_or(Timestamp::MAX))
}

fn lock(store: &Mutex<Store>) -> MutexGuard<'_, Store> {
    store
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// The Store, locked for one of a sync's writes, unless the Calendar was
/// Disabled, removed or marked gone while the sync waited on the server.
/// The check and a Store write share the lock, so a Disable stops a
/// running sync before its next write without waiting for the server to
/// answer (#371).
fn lock_unless_dormant(
    store: &Mutex<Store>,
    calendar: CalendarId,
) -> Result<MutexGuard<'_, Store>, SyncError> {
    let guard = lock(store);
    if guard
        .calendar(calendar)?
        .is_none_or(|current| current.gone || current.disabled)
    {
        return Err(SyncError::Dormant);
    }
    Ok(guard)
}

/// What became of a fetched copy.
enum Stored {
    Fetched,
    SkippedTask,
    RetiredEvent,
}

/// Stores a fetched copy. A recognized non-Event resource — a VTODO in a
/// mixed Calendar — is skipped: not stored, not counted, never fatal, so
/// one task can never wedge the Calendar's sync. Anything else that does
/// not parse stays a failure. Classification uses the parser, never
/// substring search. A task that takes over an Event's href retires the
/// cached Event: the Occurrence views must not keep showing what the
/// href no longer serves.
fn store_fetched(
    store: &Mutex<Store>,
    calendar: CalendarId,
    path: &str,
    found: &dav::Fetched,
) -> Result<Stored, SyncError> {
    // Ownership is rechecked under the same lock that applies the
    // response: a Create queued at this href while the GET was in
    // flight owns the row now, and the fetched bytes must not replace
    // its local compose (or flip its origin to the server's).
    let stored = {
        let mut guard = lock_unless_dormant(store, calendar)?;
        if guard
            .server_copy(calendar, path)?
            .is_some_and(|known| known.local)
        {
            return Ok(Stored::SkippedTask);
        }
        guard.record_server_copy_keeping_delete(
            calendar,
            path,
            found.etag.as_deref(),
            &found.raw,
            None,
        )
    };
    match stored {
        Ok(()) => Ok(Stored::Fetched),
        Err(StoreError::Parse(_)) if is_task_only(&found.raw) => {
            let retired = {
                let mut guard = lock_unless_dormant(store, calendar)?;
                if guard
                    .server_copy(calendar, path)?
                    .is_some_and(|known| !known.deleted && !known.local)
                {
                    guard.record_server_deletion(calendar, path)?;
                    true
                } else {
                    false
                }
            };
            if retired {
                return Ok(Stored::RetiredEvent);
            }
            Ok(Stored::SkippedTask)
        }
        Err(other) => Err(other.into()),
    }
}

/// The store spelling of every href a report lists as deleted. Hrefs that do
/// not resolve stay out: the reconcile confirms them by GET instead.
fn deleted_hrefs(url: &Url, changes: &[dav::SyncChange]) -> HashSet<String> {
    changes
        .iter()
        .filter_map(|change| match change {
            dav::SyncChange::Deleted { href } => resource_path(url, href).ok(),
            _ => None,
        })
        .collect()
}

/// The Calendar's URL: the stored href resolved against the Account's URL,
/// staying on the same server.
fn calendar_url(base: &Url, href: &str) -> Result<Url, SyncError> {
    let url = base
        .join(href)
        .map_err(|_| SyncError::Setup(format!("the Calendar href {href:?} does not resolve")))?;
    if url.origin() != base.origin() {
        return Err(SyncError::Setup(format!(
            "the Calendar href {href:?} is on another server"
        )));
    }
    Ok(url)
}

/// The store's spelling of a resource href: its path on this server. A path
/// starting with `//` is refused: joining it back would read it as a
/// network-path reference and swap the host under the account's password.
fn resource_path(calendar: &Url, href: &str) -> Result<String, SyncError> {
    let url = calendar
        .join(href)
        .map_err(|_| SyncError::Setup(format!("the resource href {href:?} does not resolve")))?;
    if url.origin() != calendar.origin() {
        return Err(SyncError::Setup(format!(
            "the resource href {href:?} is on another server"
        )));
    }
    let path = url.path().to_owned();
    if path.starts_with("//") {
        return Err(SyncError::Setup(format!(
            "the resource href {href:?} is not a path on this server"
        )));
    }
    Ok(path)
}

fn resource_url(calendar: &Url, path: &str) -> Result<Url, SyncError> {
    calendar
        .join(path)
        .map_err(|_| SyncError::Setup(format!("the resource path {path:?} does not resolve")))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_schedule_status_is_read_from_parameters_not_text() {
        let with = parse_fresh(
            b"BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//tca//tests//EN\r\n\
              BEGIN:VEVENT\r\nUID:x@tca\r\nDTSTAMP:20261201T000000Z\r\n\
              DTSTART:20261214T090000Z\r\n\
              ORGANIZER;SCHEDULE-STATUS=1.1:mailto:chair@example.org\r\n\
              END:VEVENT\r\nEND:VCALENDAR\r\n",
        )
        .unwrap();
        assert!(with.has_schedule_status());
        // Text that merely says it is not the parameter.
        let text = parse_fresh(
            b"BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//tca//tests//EN\r\n\
              BEGIN:VEVENT\r\nUID:x@tca\r\nDTSTAMP:20261201T000000Z\r\n\
              DTSTART:20261214T090000Z\r\nSUMMARY:SCHEDULE-STATUS\r\n\
              END:VEVENT\r\nEND:VCALENDAR\r\n",
        )
        .unwrap();
        assert!(!text.has_schedule_status());
    }

    #[test]
    fn a_resend_counts_only_documented_delivery_codes() {
        for delivered in ["1.0", "1.1", "1.2", "\"1.1\"", "1.1,5.1"] {
            assert!(resend_delivered(Some(delivered)), "{delivered}");
        }
        // Undefined 1.x codes, a malformed prefix match, failures: no proof.
        for not in ["1.3", "10", "1", "2.3", "5.1", ""] {
            assert!(!resend_delivered(Some(not)), "{not}");
        }
        assert!(!resend_delivered(None));
    }

    #[test]
    fn a_reply_is_persisted_only_when_the_intents_line_carries_the_answer() {
        let raw = b"BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//tca//tests//EN\r\n\
            BEGIN:VEVENT\r\nUID:x@tca\r\nDTSTAMP:20261201T000000Z\r\n\
            DTSTART:20261214T090000Z\r\nORGANIZER:mailto:chair@example.org\r\n\
            ATTENDEE;PARTSTAT=ACCEPTED:mailto:me@example.org\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n";
        let answer = |attendee: &str, partstat: &str| {
            Intent::Edit(crate::ical::Edit::SetPartstat {
                attendee: attendee.into(),
                partstat: partstat.into(),
                recurrence_id: String::new(),
                resend: false,
                uid: "x@tca".into(),
            })
        };
        assert!(reply_persisted(
            raw,
            &answer("mailto:me@example.org", "ACCEPTED"),
            ""
        ));
        assert!(!reply_persisted(
            raw,
            &answer("mailto:me@example.org", "DECLINED"),
            ""
        ));
        // The line the intent names is the one checked, not any of the user's.
        assert!(!reply_persisted(
            raw,
            &answer("mailto:other@example.org", "ACCEPTED"),
            ""
        ));

        // A scoped answer must be on an actual Override: the Primary's own
        // matching answer is not read as the Occurrence's.
        let series = b"BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//tca//tests//EN\r\n\
            BEGIN:VEVENT\r\nUID:s@tca\r\nDTSTAMP:20261201T000000Z\r\n\
            DTSTART:20261214T090000Z\r\nRRULE:FREQ=DAILY;COUNT=3\r\n\
            ORGANIZER:mailto:chair@example.org\r\n\
            ATTENDEE;PARTSTAT=ACCEPTED:mailto:me@example.org\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n";
        assert!(!reply_persisted(
            series,
            &answer("mailto:me@example.org", "ACCEPTED"),
            "20261215T090000Z"
        ));
        let with_override = String::from_utf8(series.to_vec()).unwrap().replace(
            "END:VCALENDAR\r\n",
            "BEGIN:VEVENT\r\nUID:s@tca\r\nDTSTAMP:20261201T000000Z\r\n\
             RECURRENCE-ID:20261215T090000Z\r\nDTSTART:20261215T090000Z\r\n\
             ORGANIZER:mailto:chair@example.org\r\n\
             ATTENDEE;PARTSTAT=TENTATIVE:mailto:me@example.org\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n",
        );
        assert!(reply_persisted(
            with_override.as_bytes(),
            &answer("mailto:me@example.org", "TENTATIVE"),
            "20261215T090000Z"
        ));
    }
}
