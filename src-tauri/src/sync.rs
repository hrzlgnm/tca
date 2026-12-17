// Copyright 2026 hrzlgnm
// SPDX-License-Identifier: MIT

//! Background sync (issue #104, ADR 0004): runs the core's CalDAV sync engine
//! off the UI thread — on app start (with the full ETag reconcile), every
//! five minutes while running, when the window regains focus, once a local
//! mutation queues a Pending change, right after a retried change is put
//! back to pending, right after an
//! Account is added or logs in again, and on demand from the command
//! palette. Each run pushes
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

use tauri::{AppHandle, Emitter, Manager, State, async_runtime::spawn_blocking};
use tca_core::{
    contract::{SyncOutcome, SyncStatusChanged, events},
    store::{AccountId, CalendarId, Store},
    sync::{AccountSyncReport, CalendarChange, CalendarChangeView, Credentials, Sync, SyncError},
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
/// Why a run was asked for. `authorized` marks a run following a just-
/// validated login (`add_account`/`log_in_again`): it may run even when
/// the Account is marked needs-login (a stale mark a concurrent run left
/// behind), clearing that mark on the way in.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Trigger {
    pub(crate) force_reconcile: bool,
    pub(crate) authorized: bool,
}

#[derive(Default)]
struct Schedule {
    running: HashSet<AccountId>,
    queued: HashMap<AccountId, Trigger>,
}

impl Schedule {
    /// Registers a run for `account`. Returns the trigger when the caller
    /// must start the worker, or `None` when a worker is already running
    /// and this trigger folds into it (flags OR together).
    fn begin(&mut self, account: AccountId, trigger: Trigger) -> Option<Trigger> {
        if self.running.contains(&account) {
            let queued = self.queued.entry(account).or_default();
            queued.force_reconcile |= trigger.force_reconcile;
            queued.authorized |= trigger.authorized;
            None
        } else {
            self.running.insert(account);
            Some(trigger)
        }
    }

    /// Ends the current run: `Some(trigger)` when a queued trigger asks
    /// for one more run, `None` when the worker should stop.
    fn finish(&mut self, account: AccountId) -> Option<Trigger> {
        match self.queued.remove(&account) {
            Some(trigger) => Some(trigger),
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
    outcomes: Mutex<PendingOutcomes>,
    last_focus: Mutex<Option<Instant>>,
    /// Serialises tray status updates: each one re-reads the activity flag
    /// under this lock, so a slow update can't land after a newer one.
    tray_updates: Mutex<()>,
}

#[derive(Default)]
struct PendingOutcomes {
    outcomes: Vec<SyncOutcome>,
}

impl PendingOutcomes {
    fn push(&mut self, outcome: SyncOutcome) {
        self.outcomes.push(outcome)
    }

    fn take_all(&mut self) -> Vec<SyncOutcome> {
        std::mem::take(&mut self.outcomes)
    }

    fn acknowledge(&mut self, key: &str) -> bool {
        if let Some(index) = self
            .outcomes
            .iter()
            .position(|outcome| outcome_key(outcome) == key)
        {
            self.outcomes.remove(index);
            true
        } else {
            false
        }
    }
}

fn outcome_key(outcome: &SyncOutcome) -> String {
    outcome
        .accounts
        .iter()
        .map(|account| {
            let calendars = account
                .calendars
                .iter()
                .map(|change| {
                    let change_name = match change.change {
                        CalendarChange::Added => "added",
                        CalendarChange::Renamed => "renamed",
                        CalendarChange::Removed => "removed",
                        CalendarChange::Gone => "gone",
                        CalendarChange::Failed => "failed",
                    };
                    format!(
                        "{}:{}:{}:{}",
                        change.calendar_id,
                        change.name,
                        change_name,
                        change.message.as_deref().unwrap_or("")
                    )
                })
                .collect::<Vec<_>>()
                .join(";");
            format!("{}:{}", account.account, calendars)
        })
        .collect::<Vec<_>>()
        .join("~")
}

/// The distinct Accounts owning one of `targets`, in the order `owners`
/// lists them: one mutation touching several Calendars of an Account queues
/// it once.
fn owning_accounts(
    targets: &[CalendarId],
    owners: impl Iterator<Item = (CalendarId, AccountId)>,
) -> Vec<AccountId> {
    let mut accounts = Vec::new();
    for (calendar, account) in owners {
        if targets.contains(&calendar) && !accounts.contains(&account) {
            accounts.push(account);
        }
    }
    accounts
}

impl BackgroundSync {
    pub fn new(app: AppHandle, accounts: Arc<Accounts>) -> Arc<Self> {
        Arc::new(Self {
            accounts,
            app,
            engine: Sync::new(),
            schedule: Mutex::new(Schedule::default()),
            activity: Mutex::new(Activity::default()),
            outcomes: Mutex::new(PendingOutcomes::default()),
            last_focus: Mutex::new(None),
            tray_updates: Mutex::new(()),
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
    pub fn queue_account(self: &Arc<Self>, account: AccountId, trigger: Trigger) {
        let Some(trigger) = lock(&self.schedule).begin(account, trigger) else {
            return;
        };
        let this = Arc::clone(self);
        spawn_detached(move || this.run(account, trigger));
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
                            this.queue_account(
                                account.id,
                                Trigger {
                                    force_reconcile,
                                    authorized: false,
                                },
                            );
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

    /// Queues a sync of each Account owning one of `calendars` (which just
    /// queued Pending changes locally, so their pushes go out soon), once per
    /// Account however many of its Calendars are involved.
    pub fn queue_calendars(self: &Arc<Self>, calendars: impl IntoIterator<Item = CalendarId>) {
        let mut targets: Vec<CalendarId> = Vec::new();
        for calendar in calendars {
            if !targets.contains(&calendar) {
                targets.push(calendar);
            }
        }
        if targets.is_empty() {
            return;
        }
        let this = Arc::clone(self);
        spawn_detached(move || {
            let Some(store) = this.store() else { return };
            match lock(store).all_calendars() {
                Ok(calendars) => {
                    let owners = calendars
                        .iter()
                        .map(|calendar| (calendar.id, calendar.account));
                    for account in owning_accounts(&targets, owners) {
                        this.queue_account(account, Trigger::default());
                    }
                }
                Err(err) => eprintln!("tca: sync could not resolve Calendars {targets:?}: {err}"),
            }
        });
    }

    /// Queues a sync of the Account owning `calendar`.
    pub fn queue_calendar(self: &Arc<Self>, calendar: CalendarId) {
        self.queue_calendars([calendar]);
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
    fn run(&self, account: AccountId, mut trigger: Trigger) {
        if lock(&self.activity).begin() {
            self.emit_activity();
        }
        loop {
            if std::panic::catch_unwind(AssertUnwindSafe(|| self.run_once(account, trigger)))
                .is_err()
            {
                eprintln!("tca: sync of Account {account:?} panicked and was stopped");
            }
            match lock(&self.schedule).finish(account) {
                Some(next) => trigger = next,
                None => break,
            }
        }
        if lock(&self.activity).end() {
            self.emit_activity();
        }
    }

    fn run_once(&self, account: AccountId, trigger: Trigger) {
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
            // An authorized run follows a login the core just validated,
            // so a needs-login mark here can only be stale (left by a
            // concurrent run's 401): clear it and run. A genuinely bad
            // password re-marks via this run's own 401.
            if !trigger.authorized {
                return;
            }
            self.clear_needs_login(store, account);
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
        let mut outcome_accounts = Vec::new();
        match self.engine.refresh_account(store, &credentials) {
            Ok(report) => outcome_accounts.push(report),
            Err(SyncError::Unauthorized) => {
                let password_changed = matches!(
                    self.accounts.setup.password(&stored.account),
                    Ok(Some(current)) if current != credentials.password
                );
                if password_changed {
                    self.clear_needs_login(store, account);
                }
                self.announce(account_calendar_ids(store, account));
                return;
            }
            Err(SyncError::Store(err)) => {
                eprintln!("tca: Calendar refresh of Account {account:?} failed: {err}");
                self.announce(account_calendar_ids(store, account));
                return;
            }
            Err(err) => {
                eprintln!("tca: Calendar refresh of Account {account:?} failed: {err}");
            }
        }
        let (reports, sync_error) =
            self.engine
                .sync_account_now_detailed(store, &credentials, trigger.force_reconcile);
        let ids = reports.iter().map(|report| report.calendar.raw()).collect();
        let mut calendars = outcome_accounts
            .first()
            .map(|report| report.calendars.clone())
            .unwrap_or_default();
        for report in &reports {
            calendars.extend(report.lifecycle.iter().cloned());
            if let Some(message) = &report.failed {
                calendars.push(CalendarChangeView {
                    calendar_id: report.calendar.raw(),
                    name: lock(store)
                        .calendars(account)
                        .ok()
                        .and_then(|found| {
                            found
                                .into_iter()
                                .find(|calendar| calendar.id == report.calendar)
                                .map(|calendar| calendar.display_name)
                        })
                        .unwrap_or_else(|| "Calendar".into()),
                    change: CalendarChange::Failed,
                    message: Some(message.clone()),
                });
            }
        }
        self.emit_outcome(vec![AccountSyncReport {
            account: account.raw(),
            calendars,
        }]);
        match sync_error {
            None => self.announce(ids),
            Some(SyncError::Unauthorized) => {
                // `sync_account` already marked the Account needs login.
                // But `log_in_again` may have succeeded with a new password
                // while this run was in flight; clear the stale mark so the
                // follow-up runs. (An authorized follow-up clears a stale
                // mark on its own even for the same password — see the
                // needs-login gate above.)
                let password_changed = matches!(
                    self.accounts.setup.password(&stored.account),
                    Ok(Some(current)) if current != credentials.password
                );
                if password_changed {
                    self.clear_needs_login(store, account);
                }
                self.announce(account_calendar_ids(store, account));
            }
            Some(err) => {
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

    fn clear_needs_login(&self, store: &Mutex<Store>, account: AccountId) {
        if let Err(err) = lock(store).set_needs_login(account, false) {
            eprintln!("tca: clearing Account {account:?} needs-login failed: {err}");
        }
    }

    /// `calendarChanged` + `pendingChanged` for these Calendars, then
    /// `syncStatusChanged` with the current activity, so the UI re-pulls
    /// and its syncing note stays true (ADR 0007).
    fn announce(&self, calendar_ids: Vec<i64>) {
        announce(&self.app, calendar_ids);
        self.emit_activity();
    }

    fn emit_outcome(&self, accounts: Vec<AccountSyncReport>) {
        if accounts.iter().any(|account| !account.calendars.is_empty()) {
            let outcome = SyncOutcome { accounts };
            lock(&self.outcomes).push(outcome.clone());
            let _ = self.app.emit(events::SYNC_OUTCOME, outcome);
        }
    }

    fn take_outcomes(&self) -> Vec<SyncOutcome> {
        lock(&self.outcomes).take_all()
    }

    fn acknowledge_outcome(&self, key: &str) -> bool {
        lock(&self.outcomes).acknowledge(key)
    }

    /// Emits the activity flag while holding the lock, so read and emit are
    /// atomic against other workers' emits: a worker ending cannot emit
    /// `false` after a new worker already emitted `true`. The tray shows the
    /// same flag, for when the window is hidden.
    fn emit_activity(&self) {
        {
            let activity = lock(&self.activity);
            let _ = self.app.emit(
                events::SYNC_STATUS_CHANGED,
                SyncStatusChanged {
                    active: activity.active(),
                },
            );
        }
        // The tray update is outside that atomic read+emit, so serialise it
        // and re-read the flag: whichever update runs last shows the truth,
        // not the edge it started from.
        let _updating = lock(&self.tray_updates);
        if let Some(tray) = self.app.try_state::<crate::tray::TrayStatus>() {
            tray.set_syncing(self.is_active());
        }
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

/// Outcomes missed while no Week view was listening. Each view mount drains
/// the queue once, after its listener is registered.
#[tauri::command]
pub fn sync_outcomes(background: SharedSync<'_>) -> Vec<SyncOutcome> {
    background.take_outcomes()
}

/// Marks a live `syncOutcome` event as displayed, removing its queued copy.
#[tauri::command]
pub fn acknowledge_sync_outcome(background: SharedSync<'_>, key: String) {
    background.acknowledge_outcome(&key);
}

#[cfg(test)]
mod tests {
    use tca_core::{
        contract::SyncOutcome,
        store::{AccountId, CalendarId},
        sync::{AccountSyncReport, CalendarChange, CalendarChangeView},
    };

    use super::{Activity, PendingOutcomes, Schedule, Trigger, owning_accounts};

    fn account(raw: i64) -> AccountId {
        AccountId::from_raw(raw)
    }

    fn calendar(raw: i64) -> CalendarId {
        CalendarId::from_raw(raw)
    }

    #[test]
    fn calendars_of_one_account_queue_it_once() {
        let targets = [calendar(1), calendar(2), calendar(3)];
        let owners = [
            (calendar(1), account(9)),
            (calendar(2), account(9)),
            (calendar(3), account(4)),
            (calendar(4), account(4)),
        ];
        assert_eq!(
            owning_accounts(&targets, owners.into_iter()),
            vec![account(9), account(4)]
        );
    }

    #[test]
    fn a_trigger_during_a_run_folds_into_one_follow_up() {
        let mut schedule = Schedule::default();
        let plain = Trigger::default();
        assert_eq!(schedule.begin(account(1), plain), Some(plain));
        // A second trigger starts no worker; it queues one follow-up run.
        assert_eq!(schedule.begin(account(1), plain), None);
        assert_eq!(
            schedule.begin(
                account(1),
                Trigger {
                    force_reconcile: true,
                    authorized: true,
                }
            ),
            None
        );
        // The follow-up keeps every flag either trigger asked for.
        assert_eq!(
            schedule.finish(account(1)),
            Some(Trigger {
                force_reconcile: true,
                authorized: true,
            })
        );
        assert_eq!(schedule.finish(account(1)), None);
        // After the worker stopped, the next trigger starts one again.
        assert_eq!(schedule.begin(account(1), plain), Some(plain));
    }

    #[test]
    fn accounts_run_independently() {
        let mut schedule = Schedule::default();
        assert_eq!(
            schedule.begin(account(1), Trigger::default()),
            Some(Trigger::default())
        );
        let forced = Trigger {
            force_reconcile: true,
            authorized: false,
        };
        assert_eq!(schedule.begin(account(2), forced), Some(forced));
        assert_eq!(schedule.finish(account(2)), None);
        assert_eq!(schedule.finish(account(1)), None);
    }

    #[test]
    fn pending_outcomes_keep_every_account_and_drain_once() {
        let mut pending = PendingOutcomes::default();
        for account_id in [1, 2] {
            pending.push(SyncOutcome {
                accounts: vec![AccountSyncReport {
                    account: account_id,
                    calendars: vec![CalendarChangeView {
                        calendar_id: account_id,
                        name: format!("Calendar {account_id}"),
                        change: if account_id == 1 {
                            CalendarChange::Removed
                        } else {
                            CalendarChange::Failed
                        },
                        message: None,
                    }],
                }],
            });
        }

        let drained = pending.take_all();
        assert_eq!(drained.len(), 2);
        assert_eq!(drained[0].accounts[0].account, 1);
        assert_eq!(drained[1].accounts[0].account, 2);
        assert!(pending.take_all().is_empty());
    }

    #[test]
    fn acknowledging_a_live_outcome_removes_its_queue_copy() {
        let mut pending = PendingOutcomes::default();
        let outcome = SyncOutcome {
            accounts: vec![AccountSyncReport {
                account: 1,
                calendars: vec![CalendarChangeView {
                    calendar_id: 1,
                    name: "Work".into(),
                    change: CalendarChange::Removed,
                    message: None,
                }],
            }],
        };
        pending.push(outcome.clone());

        assert!(pending.acknowledge("1:1:Work:removed:"));
        assert!(pending.take_all().is_empty());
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
