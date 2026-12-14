// Copyright 2026 hrzlgnm
// SPDX-License-Identifier: MIT

//! Background sync (issue #104, ADR 0004): runs the core's CalDAV sync engine
//! off the UI thread — on app start (with the full ETag reconcile), every
//! five minutes while running, when the window regains focus, right after a
//! local mutation queues a Pending change, right after an Account is added
//! or logs in again, and on demand from the command palette. Each run pushes
//! Pending changes first, then pulls (the engine's `sync_account` order).
//! Outcomes are announced with `calendarChanged`, `pendingChanged` and
//! `syncStatusChanged` (ADR 0007) so the UI re-pulls and can show whether
//! anything is syncing right now; a run the server refuses for login leaves
//! the Account marked "needs login" in the core and it is not retried until
//! `log_in_again` succeeds.

use std::{
    collections::{HashMap, HashSet},
    panic::AssertUnwindSafe,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

use tauri::{AppHandle, Emitter, State, async_runtime::spawn_blocking};
use tca_core::{
    contract::{SyncStatusChanged, events},
    store::{AccountId, CalendarId, Store},
    sync::{Credentials, Sync, SyncError},
};

use crate::{
    accounts::{Accounts, lock},
    calendar::announce,
};

/// How often every Account syncs while tca runs (ADR 0004).
const PERIOD: Duration = Duration::from_secs(5 * 60);
/// Focus-triggered syncs closer than this after the last one are dropped:
/// regaining focus is a freshness hint, not a retry loop.
const FOCUS_QUIET: Duration = Duration::from_secs(60);

pub(crate) type SharedSync<'a> = State<'a, Arc<BackgroundSync>>;

/// Per-Account run coalescing: one run at a time per Account, and triggers
/// that arrive mid-run collapse into a single follow-up run (a manual sync
/// or an app-start reconcile queued during a run still forces its own).
#[derive(Default)]
struct Schedule {
    running: HashSet<AccountId>,
    queued: HashMap<AccountId, bool>,
}

impl Schedule {
    /// Registers a run for `account` with the given reconcile flag.
    /// Returns the flag when the caller must start the worker, or `None`
    /// when a worker is already running and this trigger folds into it.
    fn begin(&mut self, account: AccountId, force_reconcile: bool) -> Option<bool> {
        if self.running.contains(&account) {
            let queued = self.queued.entry(account).or_insert(false);
            *queued |= force_reconcile;
            None
        } else {
            self.running.insert(account);
            Some(force_reconcile)
        }
    }

    fn has_queued(&self, account: AccountId) -> bool {
        self.queued.contains_key(&account)
    }

    /// Ends the current run: `Some(force)` when a queued trigger asks for
    /// one more run, `None` when the worker should stop.
    fn finish(&mut self, account: AccountId) -> Option<bool> {
        match self.queued.remove(&account) {
            Some(force_reconcile) => Some(force_reconcile),
            None => {
                self.running.remove(&account);
                None
            }
        }
    }
}

/// How many Account workers are running, so the UI hears only the edges:
/// the first worker starting and the last one stopping.
#[derive(Default)]
struct Activity {
    workers: usize,
}

impl Activity {
    /// Counts a worker in; `true` when it is the first (syncing switched on).
    fn begin(&mut self) -> bool {
        self.workers += 1;
        self.workers == 1
    }

    /// Counts a worker out; `true` when it was the last (syncing switched off).
    fn end(&mut self) -> bool {
        self.workers = self.workers.saturating_sub(1);
        self.workers == 0
    }

    fn active(&self) -> bool {
        self.workers > 0
    }
}

pub struct BackgroundSync {
    accounts: Arc<Accounts>,
    app: AppHandle,
    engine: Sync,
    schedule: Mutex<Schedule>,
    activity: Mutex<Activity>,
    last_focus: Mutex<Option<Instant>>,
}

impl BackgroundSync {
    pub fn new(app: AppHandle, accounts: Arc<Accounts>) -> Arc<Self> {
        Arc::new(Self {
            accounts,
            app,
            engine: Sync::new(),
            schedule: Mutex::new(Schedule::default()),
            activity: Mutex::new(Activity::default()),
            last_focus: Mutex::new(None),
        })
    }

    /// Starts the periodic timer: a full reconcile now (ADR 0004: on app
    /// start and every 24 h), then a plain sync every [`PERIOD`]; the
    /// engine itself decides when the 24 h reconcile is due.
    pub fn start(self: &Arc<Self>) {
        self.queue_all(true);
        let this = Arc::clone(self);
        match std::thread::Builder::new()
            .name("tca-sync-schedule".into())
            .spawn(move || {
                loop {
                    std::thread::sleep(PERIOD);
                    this.queue_all(false);
                }
            }) {
            Ok(_) => {}
            Err(err) => eprintln!("tca: the sync schedule thread could not start: {err}"),
        }
    }

    /// Queues a sync of one Account, spawned off the UI thread. Called
    /// right after the Account was added or logged in again.
    pub fn queue_account(self: &Arc<Self>, account: AccountId, force_reconcile: bool) {
        let Some(force_reconcile) = lock(&self.schedule).begin(account, force_reconcile) else {
            return;
        };
        let this = Arc::clone(self);
        spawn_detached(move || this.run(account, force_reconcile));
    }

    /// Queues a sync of every Account that does not need a login.
    pub fn queue_all(self: &Arc<Self>, force_reconcile: bool) {
        let this = Arc::clone(self);
        spawn_detached(move || {
            let Some(store) = this.store() else { return };
            match lock(store).accounts() {
                Ok(accounts) => {
                    for account in accounts {
                        if !account.needs_login {
                            this.queue_account(account.id, force_reconcile);
                        }
                    }
                }
                Err(err) => eprintln!("tca: sync schedule could not list Accounts: {err}"),
            }
        });
    }

    /// Queues a window-focus sync, unless one ran within [`FOCUS_QUIET`].
    pub fn queue_on_focus(self: &Arc<Self>) {
        let mut last = lock(&self.last_focus);
        if last.is_some_and(|at| at.elapsed() < FOCUS_QUIET) {
            return;
        }
        *last = Some(Instant::now());
        drop(last);
        self.queue_all(false);
    }

    /// Queues a sync of the Account owning `calendar` (which just queued a
    /// Pending change locally, so the push goes out soon).
    pub fn queue_calendar(self: &Arc<Self>, calendar: CalendarId) {
        let this = Arc::clone(self);
        spawn_detached(move || {
            let Some(store) = this.store() else { return };
            match lock(store).all_calendars() {
                Ok(calendars) => {
                    if let Some(owner) = calendars.iter().find(|c| c.id == calendar) {
                        this.queue_account(owner.account, false);
                    }
                }
                Err(err) => eprintln!("tca: sync could not resolve Calendar {calendar:?}: {err}"),
            }
        });
    }

    fn store(&self) -> Option<&Mutex<Store>> {
        match self.accounts.store() {
            Ok(store) => Some(store),
            Err(failure) => {
                eprintln!(
                    "tca: sync skipped, the store is unavailable: {}",
                    failure.message
                );
                None
            }
        }
    }

    /// Drains queued triggers for one Account on a blocking thread. A panic
    /// in a run is caught so it cannot strand the Account in `running`.
    fn run(&self, account: AccountId, mut force_reconcile: bool) {
        if lock(&self.activity).begin() {
            self.emit_activity();
        }
        loop {
            if std::panic::catch_unwind(AssertUnwindSafe(|| {
                self.run_once(account, force_reconcile)
            }))
            .is_err()
            {
                eprintln!("tca: sync of Account {account:?} panicked and was stopped");
            }
            match lock(&self.schedule).finish(account) {
                Some(next) => force_reconcile = next,
                None => break,
            }
        }
        if lock(&self.activity).end() {
            self.emit_activity();
        }
    }

    fn run_once(&self, account: AccountId, force_reconcile: bool) {
        let Some(store) = self.store() else { return };
        let stored = match lock(store).accounts() {
            Ok(accounts) => accounts.into_iter().find(|a| a.id == account),
            Err(err) => {
                eprintln!("tca: sync could not list Accounts: {err}");
                return;
            }
        };
        let Some(stored) = stored else { return };
        if stored.needs_login {
            return;
        }
        let credentials = match self.accounts.setup.password(&stored.account) {
            Ok(Some(password)) => Credentials {
                account,
                base_url: stored.account.base_url.clone(),
                username: stored.account.username.clone(),
                password,
            },
            // No password to sync with — none stored, or the keyring itself
            // is unavailable (the core reads both as needs-login too).
            // Mark it, announce it, and wait for `log_in_again`.
            Ok(None) | Err(_) => {
                self.mark_needs_login(store, account);
                self.announce(account_calendar_ids(store, account));
                return;
            }
        };
        // Removed while the password was fetched: do not sync (and upload
        // claimed Pending changes) for an Account that is gone.
        let still_there = lock(store)
            .accounts()
            .map(|accounts| accounts.iter().any(|a| a.id == account))
            .unwrap_or(false);
        if !still_there {
            return;
        }
        match self
            .engine
            .sync_account_now(store, &credentials, force_reconcile)
        {
            Ok(reports) => {
                let ids = reports.iter().map(|report| report.calendar.raw()).collect();
                self.announce(ids);
            }
            Err(SyncError::Unauthorized) => {
                // `sync_account` already marked the Account needs login.
                // But `log_in_again` may have succeeded while this run was
                // in flight (clearing the mark and queueing a follow-up
                // behind us — with a new password, or even the same one);
                // undo the stale mark so that follow-up runs instead of
                // seeing needs-login and skipping. If the credentials
                // really are bad the follow-up's own 401 re-marks it.
                let password_changed = matches!(
                    self.accounts.setup.password(&stored.account),
                    Ok(Some(current)) if current != credentials.password
                );
                if (password_changed || lock(&self.schedule).has_queued(account))
                    && let Err(err) = lock(store).set_needs_login(account, false)
                {
                    eprintln!("tca: clearing Account {account:?} needs-login failed: {err}");
                }
                self.announce(account_calendar_ids(store, account));
            }
            Err(err) => {
                eprintln!("tca: sync of Account {account:?} failed: {err}");
                self.announce(account_calendar_ids(store, account));
            }
        }
    }

    /// Marks the Account needs-login and says so when even that fails; the
    /// store marking itself is the core's (`Store::set_needs_login`).
    fn mark_needs_login(&self, store: &Mutex<Store>, account: AccountId) {
        if let Err(err) = lock(store).set_needs_login(account, true) {
            eprintln!("tca: marking Account {account:?} needs-login failed: {err}");
        }
    }

    /// `calendarChanged` + `pendingChanged` for these Calendars, then
    /// `syncStatusChanged` with the current activity, so the UI re-pulls
    /// and its syncing note stays true (ADR 0007).
    fn announce(&self, calendar_ids: Vec<i64>) {
        announce(&self.app, calendar_ids);
        self.emit_activity();
    }

    /// Emits the activity flag while holding the lock, so read and emit are
    /// atomic against other workers' emits: a worker ending cannot emit
    /// `false` after a new worker already emitted `true`.
    fn emit_activity(&self) {
        let activity = lock(&self.activity);
        let _ = self.app.emit(
            events::SYNC_STATUS_CHANGED,
            SyncStatusChanged {
                active: activity.active(),
            },
        );
    }

    fn is_active(&self) -> bool {
        lock(&self.activity).active()
    }
}

/// Runs `work` on a blocking thread nobody awaits; sync results travel
/// back as events, not return values.
fn spawn_detached(work: impl FnOnce() + Send + 'static) {
    let _handle = tauri::async_runtime::spawn(async move {
        let _ = spawn_blocking(work).await;
    });
}

fn account_calendar_ids(store: &Mutex<Store>, account: AccountId) -> Vec<i64> {
    lock(store)
        .calendars(account)
        .map(|calendars| calendars.iter().map(|c| c.id.raw()).collect())
        .unwrap_or_default()
}

/// "Sync now" from the command palette: queues a sync of every Account in
/// the background. Infallible (ADR 0007): outcomes arrive as events.
#[tauri::command]
pub fn sync_now(background: SharedSync<'_>) {
    background.queue_all(false);
}

/// Whether any Account is syncing right now, for a view that mounts
/// mid-sync and so missed the `syncStatusChanged` edge that turned it on.
#[tauri::command]
pub fn sync_activity(background: SharedSync<'_>) -> bool {
    background.is_active()
}

#[cfg(test)]
mod tests {
    use tca_core::store::AccountId;

    use super::{Activity, Schedule};

    fn account(raw: i64) -> AccountId {
        AccountId::from_raw(raw)
    }

    #[test]
    fn a_trigger_during_a_run_folds_into_one_follow_up() {
        let mut schedule = Schedule::default();
        assert_eq!(schedule.begin(account(1), false), Some(false));
        // A second trigger starts no worker; it queues one follow-up run.
        assert_eq!(schedule.begin(account(1), false), None);
        assert_eq!(schedule.begin(account(1), true), None);
        // The follow-up keeps the forced reconcile either trigger asked for.
        assert_eq!(schedule.finish(account(1)), Some(true));
        assert_eq!(schedule.finish(account(1)), None);
        // After the worker stopped, the next trigger starts one again.
        assert_eq!(schedule.begin(account(1), false), Some(false));
    }

    #[test]
    fn accounts_run_independently() {
        let mut schedule = Schedule::default();
        assert_eq!(schedule.begin(account(1), false), Some(false));
        assert_eq!(schedule.begin(account(2), true), Some(true));
        assert_eq!(schedule.finish(account(2)), None);
        assert_eq!(schedule.finish(account(1)), None);
    }

    #[test]
    fn a_queued_follow_up_is_visible_during_a_run() {
        let mut schedule = Schedule::default();
        assert_eq!(schedule.begin(account(1), false), Some(false));
        assert!(!schedule.has_queued(account(1)));
        assert_eq!(schedule.begin(account(1), false), None);
        assert!(schedule.has_queued(account(1)));
        assert_eq!(schedule.finish(account(1)), Some(false));
        assert!(!schedule.has_queued(account(1)));
    }

    #[test]
    fn activity_reports_only_the_edges() {
        let mut activity = Activity::default();
        assert!(!activity.active());
        assert!(activity.begin(), "first worker switches syncing on");
        assert!(!activity.begin(), "a second worker changes nothing");
        assert!(activity.active());
        assert!(!activity.end(), "one worker still running");
        assert!(activity.end(), "last worker switches syncing off");
        assert!(!activity.active());
    }
}
