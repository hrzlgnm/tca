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
    account::checked_url,
    dav::{self, DavError, Login},
    ical::{EventResource, is_task_only},
    intent::{Intent, SplitPhase},
    mutex::lock,
    pending,
    store::{
        AccountId, CalendarId, ChangeId, ChangeState, PendingChange, PushClaim, Store, StoreError,
        StoredCalendar, SyncState,
    },
};

mod push;

use push::OutcomeKind;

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

pub use crate::dav::Resource;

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

    /// [`Sync::sync_account_at`] without an observer, as a `Result`: the
    /// reports are dropped when the run ends in an error.
    pub fn sync_account(
        &self,
        store: &Mutex<Store>,
        creds: &Credentials,
        now: Timestamp,
        force_reconcile: bool,
    ) -> Result<Vec<SyncReport>, SyncError> {
        let (reports, error) =
            self.sync_account_at(store, creds, now, force_reconcile, &NoActivity);
        match error {
            Some(err) => Err(err),
            None => Ok(reports),
        }
    }

    /// Syncs every Calendar of the Account: the `sync-collection` delta,
    /// then the full ETag reconcile when it is due or the ctag moved,
    /// reporting per-Calendar work to `observer`.
    /// `force_reconcile` runs the reconcile regardless: the tray passes it
    /// on app start, when ADR 0004 wants a full listing even with a fresh
    /// checkpoint. An Account sync can partly succeed, so the reports come
    /// back even when the run ends in an error.
    pub fn sync_account_at(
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
            match self.push(store, creds, calendar, change, &wrote) {
                Ok(outcome) => match outcome.kind {
                    OutcomeKind::Pushed => report.pushed += 1,
                    OutcomeKind::Discarded => {}
                    OutcomeKind::Conflict(reason) => {
                        // The outcome names the revision it was produced
                        // at: the snapshot revision for intents that never
                        // transition, the revision this push's own last
                        // phase transition produced for a Split. Applying
                        // it anywhere else would let an earlier push's
                        // failure settle a newer revision another push (or
                        // an amendment) owns — so there is no fallback to
                        // the current revision.
                        let marked = lock(store).mark_conflict_at_revision(
                            change.id,
                            outcome.revision,
                            &reason,
                        )?;
                        if marked {
                            report.conflicts += 1;
                        }
                        blocked.extend(hrefs);
                    }
                    kind @ (OutcomeKind::RetryLater | OutcomeKind::NoValidator) => {
                        if matches!(kind, OutcomeKind::NoValidator) {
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
                            lock(store).note_attempt_at_revision(
                                change.id,
                                outcome.revision,
                                Some(next),
                            )?;
                        }
                        report.deferred += 1;
                        blocked.extend(hrefs);
                    }
                    OutcomeKind::ReadOnlyCalendar => {
                        report.reverted += revert_calendar(store, calendar.id)?;
                        claim.settled = true;
                        break;
                    }
                },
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
        Ok(dav::get(&self.client, url, Some(&login(creds)))?)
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
        Ok(dav::put_then_get(
            &self.client,
            url,
            &login(creds),
            body,
            etag,
        )?)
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
        Ok(dav::create_then_get(
            &self.client,
            url,
            &login(creds),
            body,
        )?)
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

/// The wait before a change's next attempt: 30 s, doubling, capped at
/// 5 minutes. `attempts` counts the failures so far.
fn backoff(attempts: u32) -> jiff::SignedDuration {
    let secs = 30i64.saturating_mul(1i64 << attempts.min(10)).min(5 * 60);
    jiff::SignedDuration::from_secs(secs)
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
    let _turn = lock(&calendar_lock);
    let waited =
        jiff::SignedDuration::try_from(waiting.elapsed()).unwrap_or(jiff::SignedDuration::MAX);
    work(now.checked_add(waited).unwrap_or(Timestamp::MAX))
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
    found: &Resource,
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
