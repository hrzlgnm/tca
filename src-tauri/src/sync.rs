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
//!
//! Subscriptions (issue #366) are scheduled beside Accounts: the key is a
//! Calendar source, and a Subscription's run refreshes its one Calendar. A
//! Subscription has no needs-login state; its failure is recorded on it and
//! retried on the next trigger.

use std::{
    collections::{HashMap, HashSet},
    panic::AssertUnwindSafe,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

use tauri::{AppHandle, Manager, State, async_runtime::spawn_blocking};
use tauri_specta::Event;
use tca_core::{
    contract::{SyncActivity, SyncOutcome},
    logging::{Category, Field, Level, Operation, Record},
    mutex::lock,
    store::{AccountId, CalendarId, Store},
    subscription::Subscriptions,
    sync::{
        AccountSyncReport, CalendarChange, CalendarChangeView, Credentials, Sync,
        SyncActivityObserver, SyncError,
    },
};

use crate::{
    accounts::Accounts,
    bindings::events::{SyncOutcomeEvent, SyncStatusChangedEvent},
    calendar::announce,
};

/// How often every Account syncs while tca runs (ADR 0004).
const PERIOD: Duration = Duration::from_secs(5 * 60);
/// Focus-triggered syncs closer than this after the last one are dropped:
/// regaining focus is a freshness hint, not a retry loop.
const FOCUS_QUIET: Duration = Duration::from_secs(60);

pub(crate) type SharedSync<'a> = State<'a, Arc<BackgroundSync>>;

/// Per-source run coalescing: one run at a time per Account or
/// Subscription, and triggers that arrive mid-run collapse into a single follow-up run (a manual sync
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

/// What a sync run works on: an Account's Calendars, or one
/// Subscription's Calendar.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum Source {
    Account(AccountId),
    Subscription(CalendarId),
}

#[derive(Default)]
struct Schedule {
    running: HashSet<Source>,
    queued: HashMap<Source, Trigger>,
}

impl Schedule {
    /// Registers a run for `source`. Returns the trigger when the caller
    /// must start the worker, or `None` when a worker is already running
    /// and this trigger folds into it (flags OR together).
    fn begin(&mut self, source: Source, trigger: Trigger) -> Option<Trigger> {
        if self.running.contains(&source) {
            let queued = self.queued.entry(source).or_default();
            queued.force_reconcile |= trigger.force_reconcile;
            queued.authorized |= trigger.authorized;
            None
        } else {
            self.running.insert(source);
            Some(trigger)
        }
    }

    /// Ends the current run: `Some(trigger)` when a queued trigger asks
    /// for one more run, `None` when the worker should stop.
    fn finish(&mut self, source: Source) -> Option<Trigger> {
        match self.queued.remove(&source) {
            Some(trigger) => Some(trigger),
            None => {
                self.running.remove(&source);
                None
            }
        }
    }
}

/// Live Sync activity (issue #185): Account workers, the Calendars with work
/// in flight, Time tracker refreshes, and each run's Calendar work plan.
/// Counters rather than booleans, so overlapping work cannot clear an
/// indicator early.
#[derive(Default)]
struct Activity {
    workers: usize,
    calendars: HashMap<i64, usize>,
    time_tracking: usize,
    runs: HashMap<Source, RunPlan>,
}

/// One run's Calendar work plan: what it intends to sync and what
/// has finished.
#[derive(Default)]
struct RunPlan {
    planned: HashSet<i64>,
    completed: HashSet<i64>,
    plan_known: bool,
}

impl Activity {
    fn begin_worker(&mut self) {
        self.workers += 1;
    }

    fn end_worker(&mut self) {
        self.workers = self.workers.saturating_sub(1);
    }

    fn active(&self) -> bool {
        self.workers > 0
    }

    fn begin_run(&mut self, source: Source) {
        self.runs.insert(source, RunPlan::default());
    }

    fn end_run(&mut self, source: Source) {
        self.runs.remove(&source);
    }

    fn plan(&mut self, source: Source, calendars: &[CalendarId]) {
        let run = self.runs.entry(source).or_default();
        run.planned = calendars.iter().map(|calendar| calendar.raw()).collect();
        run.completed
            .retain(|calendar| run.planned.contains(calendar));
        run.plan_known = true;
    }

    /// A re-list is in flight: the old total is no longer the plan.
    fn plan_unknown(&mut self, source: Source) {
        if let Some(run) = self.runs.get_mut(&source) {
            run.plan_known = false;
        }
    }

    fn calendar_started(&mut self, calendar: CalendarId) {
        *self.calendars.entry(calendar.raw()).or_default() += 1;
    }

    fn calendar_finished(&mut self, calendar: CalendarId) {
        let Some(count) = self.calendars.get_mut(&calendar.raw()) else {
            return;
        };
        *count = count.saturating_sub(1);
        if *count > 0 {
            // An overlapping run still has this Calendar in flight.
            return;
        }
        self.calendars.remove(&calendar.raw());
        for run in self.runs.values_mut() {
            if run.planned.contains(&calendar.raw()) {
                run.completed.insert(calendar.raw());
            }
        }
    }

    fn begin_time_tracking(&mut self) {
        self.time_tracking += 1;
    }

    fn end_time_tracking(&mut self) {
        self.time_tracking = self.time_tracking.saturating_sub(1);
    }

    fn snapshot(&self) -> SyncActivity {
        let mut calendar_ids: Vec<i64> = self.calendars.keys().copied().collect();
        calendar_ids.sort_unstable();
        // The plan is known only when every running worker has reported one:
        // a worker in discovery (or between runs) has no denominator yet.
        let plan_known = self.workers > 0
            && self.runs.len() == self.workers
            && self.runs.values().all(|run| run.plan_known);
        let planned =
            plan_known.then(|| self.runs.values().map(|run| run.planned.len() as u32).sum());
        // No denominator means no meaningful numerator: never pair an
        // unknown plan with the superseded plan's completions.
        let completed = if plan_known {
            self.runs
                .values()
                .map(|run| run.completed.len() as u32)
                .sum()
        } else {
            0
        };
        SyncActivity {
            active: self.active(),
            calendar_ids,
            time_tracking: self.time_tracking > 0,
            planned,
            completed,
        }
    }
}

/// Ends a run's plan when the run returns, however it returns.
struct RunActivity<'a> {
    sync: &'a BackgroundSync,
    source: Source,
}

impl Drop for RunActivity<'_> {
    fn drop(&mut self) {
        self.sync.activity(|activity| activity.end_run(self.source));
    }
}

/// Forwards one run's Calendar work to the shared Sync activity.
struct RunObserver<'a> {
    sync: &'a BackgroundSync,
    source: Source,
}

impl SyncActivityObserver for RunObserver<'_> {
    fn plan(&self, calendars: &[CalendarId]) {
        self.sync
            .activity(|activity| activity.plan(self.source, calendars));
    }

    fn plan_unknown(&self) {
        self.sync
            .activity(|activity| activity.plan_unknown(self.source));
    }

    fn calendar_started(&self, calendar: CalendarId) {
        self.sync
            .activity(|activity| activity.calendar_started(calendar));
    }

    fn calendar_finished(&self, calendar: CalendarId) {
        self.sync
            .activity(|activity| activity.calendar_finished(calendar));
    }
}

/// Reports a Subscription's Calendar finished when dropped, so a panic
/// mid-refresh cannot leave it shown as active.
struct CalendarFinished<'a> {
    observer: &'a RunObserver<'a>,
    calendar: CalendarId,
}

impl Drop for CalendarFinished<'_> {
    fn drop(&mut self) {
        self.observer.calendar_finished(self.calendar);
    }
}

/// Keeps a Time entries refresh counted until it drops.
pub(crate) struct TimeTrackingActivity(Arc<BackgroundSync>);

impl Drop for TimeTrackingActivity {
    fn drop(&mut self) {
        self.0.activity(|activity| activity.end_time_tracking());
    }
}

pub struct BackgroundSync {
    accounts: Arc<Accounts>,
    app: AppHandle,
    engine: Sync,
    /// Previews, adds, removes and refreshes Subscriptions.
    pub(crate) subscriptions: Subscriptions,
    schedule: Mutex<Schedule>,
    activity: Mutex<Activity>,
    outcomes: Mutex<PendingOutcomes>,
    last_focus: Mutex<Option<Instant>>,
    /// Serialises tray status updates: each one re-reads the activity flag
    /// under this lock, so a slow update can't land after a newer one.
    tray_updates: Mutex<()>,
}

/// Outcomes not yet shown by a Week view, each with its emission's id.
#[derive(Default)]
struct PendingOutcomes {
    next_id: u64,
    outcomes: Vec<SyncOutcome>,
}

impl PendingOutcomes {
    /// Queues the outcome under a fresh id and returns the copy to emit.
    fn push(&mut self, accounts: Vec<AccountSyncReport>) -> SyncOutcome {
        let outcome = SyncOutcome {
            id: self.next_id,
            accounts,
        };
        self.next_id += 1;
        self.outcomes.push(outcome.clone());
        outcome
    }

    fn take_all(&mut self) -> Vec<SyncOutcome> {
        std::mem::take(&mut self.outcomes)
    }

    fn acknowledge(&mut self, id: u64) -> bool {
        let before = self.outcomes.len();
        self.outcomes.retain(|outcome| outcome.id != id);
        self.outcomes.len() != before
    }
}

/// The distinct sources owning one of `targets`, in the order `owners`
/// lists them: one mutation touching several Calendars of an Account queues
/// it once.
fn owning_sources(
    targets: &[CalendarId],
    owners: impl Iterator<Item = (CalendarId, Source)>,
) -> Vec<Source> {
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
            subscriptions: Subscriptions::new(),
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
            Err(err) => Record::new(Level::Warn, Category::Sync, Operation::SYNC_RUN)
                .with_error(&err)
                .emit(),
        }
    }

    /// Queues a sync of one Account, spawned off the UI thread. Called
    /// right after the Account was added or logged in again.
    pub fn queue_account(self: &Arc<Self>, account: AccountId, trigger: Trigger) {
        self.queue(Source::Account(account), trigger);
    }

    /// Queues a refresh of one Subscription: after it was added or
    /// re-enabled, and from Retry.
    pub fn queue_subscription(self: &Arc<Self>, calendar: CalendarId) {
        self.queue(Source::Subscription(calendar), Trigger::default());
    }

    fn queue(self: &Arc<Self>, source: Source, trigger: Trigger) {
        let Some(trigger) = lock(&self.schedule).begin(source, trigger) else {
            return;
        };
        let this = Arc::clone(self);
        spawn_detached(move || this.run(source, trigger));
    }

    /// Queues a sync of every Account that does not need a login, and a
    /// refresh of every enabled Subscription (hidden ones too).
    pub fn queue_all(self: &Arc<Self>, force_reconcile: bool) {
        let this = Arc::clone(self);
        spawn_detached(move || {
            let Some(store) = this.store() else { return };
            match lock(store).all_calendars() {
                Ok(calendars) => {
                    for calendar in calendars {
                        if calendar.subscription.is_some() && !calendar.disabled {
                            // App start lists a CalDAV collection in full,
                            // as it does an Account's Calendars.
                            this.queue(
                                Source::Subscription(calendar.id),
                                Trigger {
                                    force_reconcile,
                                    authorized: false,
                                },
                            );
                        }
                    }
                }
                Err(err) => Record::new(Level::Warn, Category::Sync, Operation::SYNC_RUN)
                    .with_error(&err)
                    .field(Field::Text("listing", "subscriptions"))
                    .emit(),
            }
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
                Err(err) => Record::new(Level::Warn, Category::Sync, Operation::SYNC_RUN)
                    .with_error(&err)
                    .field(Field::Text("listing", "accounts"))
                    .emit(),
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
    /// Account however many of its Calendars are involved; a Subscription's
    /// Calendar (re-enabled, say) queues its own refresh.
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
                    let owners = calendars.iter().map(|calendar| {
                        let source = match calendar.account {
                            Some(account) => Source::Account(account),
                            None => Source::Subscription(calendar.id),
                        };
                        (calendar.id, source)
                    });
                    for source in owning_sources(&targets, owners) {
                        this.queue(source, Trigger::default());
                    }
                }
                Err(err) => Record::new(Level::Warn, Category::Sync, Operation::SYNC_RUN)
                    .with_error(&err)
                    .field(Field::Count("targets", targets.len() as u64))
                    .emit(),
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
                Record::new(Level::Error, Category::Store, Operation::STORE_OPEN)
                    .with_error(&failure)
                    .emit();
                None
            }
        }
    }

    /// Drains queued triggers for one source on a blocking thread. A panic
    /// in a run is caught so it cannot strand the source in `running`.
    fn run(&self, source: Source, mut trigger: Trigger) {
        self.activity(|activity| activity.begin_worker());
        loop {
            let once = AssertUnwindSafe(|| match source {
                Source::Account(account) => self.run_once(account, trigger),
                Source::Subscription(calendar) => {
                    self.refresh_subscription(calendar, trigger.force_reconcile)
                }
            });
            if std::panic::catch_unwind(once).is_err() {
                let mut record = Record::new(Level::Error, Category::Sync, Operation::SYNC_RUN)
                    .field(Field::Kind("panic"));
                record = match source {
                    Source::Account(account) => record.field(Field::Id("account", account.raw())),
                    Source::Subscription(calendar) => {
                        record.field(Field::Id("calendar", calendar.raw()))
                    }
                };
                record.emit();
            }
            match lock(&self.schedule).finish(source) {
                Some(next) => trigger = next,
                None => break,
            }
        }
        self.activity(|activity| activity.end_worker());
    }

    /// Refreshes one Subscription's Calendar, a one-Calendar plan in the
    /// Sync activity. A failure is recorded on the Subscription by the
    /// core; either way the Calendar is announced, so Accounts shows it.
    fn refresh_subscription(&self, calendar: CalendarId, force_reconcile: bool) {
        let source = Source::Subscription(calendar);
        let _run = self.run_activity(source);
        let Some(store) = self.store() else { return };
        let observer = RunObserver { sync: self, source };
        observer.plan(&[calendar]);
        let outcome = {
            // Started first, finished by the guard however the refresh ends.
            observer.calendar_started(calendar);
            let _finished = CalendarFinished {
                observer: &observer,
                calendar,
            };
            self.subscriptions.refresh_with(
                store,
                calendar,
                jiff::Timestamp::now(),
                force_reconcile,
            )
        };
        if let Err(err) = outcome {
            Record::new(Level::Warn, Category::Sync, Operation::SYNC_PULL)
                .with_error(&err)
                .field(Field::Id("calendar", calendar.raw()))
                .emit();
        }
        self.announce(vec![calendar.raw()]);
    }

    fn run_once(&self, account: AccountId, trigger: Trigger) {
        let _run = self.run_activity(Source::Account(account));
        let Some(store) = self.store() else { return };
        let stored = match lock(store).accounts() {
            Ok(accounts) => accounts.into_iter().find(|a| a.id == account),
            Err(err) => {
                Record::new(Level::Warn, Category::Sync, Operation::SYNC_RUN)
                    .with_error(&err)
                    .field(Field::Id("account", account.raw()))
                    .emit();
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
                Record::new(Level::Warn, Category::Sync, Operation::SYNC_RUN)
                    .with_error(&err)
                    .field(Field::Id("account", account.raw()))
                    .emit();
                self.announce(account_calendar_ids(store, account));
                return;
            }
            Err(err) => {
                Record::new(Level::Warn, Category::Sync, Operation::SYNC_RUN)
                    .with_error(&err)
                    .field(Field::Id("account", account.raw()))
                    .emit();
            }
        }
        let observer = RunObserver {
            sync: self,
            source: Source::Account(account),
        };
        let (reports, sync_error) = self.engine.sync_account_at(
            store,
            &credentials,
            jiff::Timestamp::now(),
            trigger.force_reconcile,
            &observer,
        );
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
        // Whatever else failed, what did arrive is told.
        crate::reminders::show_invitation_changes(&self.app, store);
        match sync_error {
            None => self.announce(ids),
            Some(SyncError::Unauthorized) => {
                // The sync already marked the Account needs login.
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
                Record::new(Level::Warn, Category::Sync, Operation::SYNC_RUN)
                    .with_error(&err)
                    .field(Field::Id("account", account.raw()))
                    .emit();
                self.announce(account_calendar_ids(store, account));
            }
        }
    }

    /// Marks the Account needs-login and says so when even that fails; the
    /// store marking itself is the core's (`Store::set_needs_login`).
    fn mark_needs_login(&self, store: &Mutex<Store>, account: AccountId) {
        if let Err(err) = lock(store).set_needs_login(account, true) {
            Record::new(Level::Warn, Category::Account, Operation::SYNC_RUN)
                .with_error(&err)
                .field(Field::Id("account", account.raw()))
                .emit();
        }
    }

    fn clear_needs_login(&self, store: &Mutex<Store>, account: AccountId) {
        if let Err(err) = lock(store).set_needs_login(account, false) {
            Record::new(Level::Warn, Category::Account, Operation::SYNC_RUN)
                .with_error(&err)
                .field(Field::Id("account", account.raw()))
                .emit();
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
            let outcome = lock(&self.outcomes).push(accounts);
            let _ = SyncOutcomeEvent(outcome).emit(&self.app);
        }
    }

    fn take_outcomes(&self) -> Vec<SyncOutcome> {
        lock(&self.outcomes).take_all()
    }

    fn acknowledge_outcome(&self, id: u64) -> bool {
        lock(&self.outcomes).acknowledge(id)
    }

    /// Applies `change` to the activity, emits the whole snapshot while
    /// holding the lock (so read and emit stay atomic against other workers),
    /// and moves the tray when the Account-worker flag flips. The tray shows
    /// the same flag, for when the window is hidden.
    fn activity(&self, change: impl FnOnce(&mut Activity)) {
        let active_changed = {
            let mut activity = lock(&self.activity);
            let was_active = activity.active();
            change(&mut activity);
            let snapshot = activity.snapshot();
            let _ = SyncStatusChangedEvent(snapshot).emit(&self.app);
            was_active != activity.active()
        };
        // The tray update is outside that atomic read+emit, so serialise it
        // and re-read the flag: whichever update runs last shows the truth,
        // not the edge it started from.
        if active_changed {
            let _updating = lock(&self.tray_updates);
            if let Some(tray) = self.app.try_state::<crate::tray::TrayStatus>() {
                tray.set_syncing(self.is_active());
            }
        }
    }

    /// Emits the current snapshot without changing it.
    fn emit_activity(&self) {
        self.activity(|_| {});
    }

    fn run_activity(&self, source: Source) -> RunActivity<'_> {
        self.activity(|activity| activity.begin_run(source));
        RunActivity { sync: self, source }
    }

    /// Counts a Time entries refresh in; the returned guard counts it out.
    pub(crate) fn track_time_refresh(self: &Arc<Self>) -> TimeTrackingActivity {
        self.activity(|activity| activity.begin_time_tracking());
        TimeTrackingActivity(Arc::clone(self))
    }

    fn is_active(&self) -> bool {
        lock(&self.activity).active()
    }

    fn snapshot(&self) -> SyncActivity {
        lock(&self.activity).snapshot()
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

/// "Sync now" from the command palette: queues a sync of every Account and
/// a refresh of every enabled Subscription in the background. Infallible
/// (ADR 0007): outcomes arrive as events.
#[tauri::command]
pub fn sync_now(background: SharedSync<'_>) {
    background.queue_all(false);
}

/// The live Sync activity snapshot, for a view that mounts mid-sync and so
/// missed the `syncStatusChanged` edge that turned it on.
#[tauri::command]
pub fn sync_activity(background: SharedSync<'_>) -> SyncActivity {
    background.snapshot()
}

/// Outcomes missed while no Week view was listening. Each view mount drains
/// the queue once, after its listener is registered.
#[tauri::command]
pub fn sync_outcomes(background: SharedSync<'_>) -> Vec<SyncOutcome> {
    background.take_outcomes()
}

/// Marks a live `syncOutcome` event as displayed, removing its queued copy.
#[tauri::command]
pub fn acknowledge_sync_outcome(background: SharedSync<'_>, id: u64) {
    background.acknowledge_outcome(id);
}

#[cfg(test)]
mod tests {
    use tca_core::{
        store::{AccountId, CalendarId},
        sync::{AccountSyncReport, CalendarChange, CalendarChangeView},
    };

    use super::{Activity, PendingOutcomes, Schedule, Source, Trigger, owning_sources};

    fn account(raw: i64) -> Source {
        Source::Account(AccountId::from_raw(raw))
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
            owning_sources(&targets, owners.into_iter()),
            vec![account(9), account(4)]
        );
    }

    #[test]
    fn a_subscription_is_its_own_source_beside_its_accounts() {
        let targets = [calendar(1), calendar(5)];
        let subscription = Source::Subscription(calendar(5));
        let owners = [(calendar(1), account(9)), (calendar(5), subscription)];
        assert_eq!(
            owning_sources(&targets, owners.into_iter()),
            vec![account(9), subscription]
        );
        // A Subscription's run never folds into its neighbour's.
        let mut schedule = Schedule::default();
        assert!(schedule.begin(account(9), Trigger::default()).is_some());
        assert!(schedule.begin(subscription, Trigger::default()).is_some());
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

    fn work_removed() -> Vec<AccountSyncReport> {
        vec![AccountSyncReport {
            account: 1,
            calendars: vec![CalendarChangeView {
                calendar_id: 1,
                name: "Work".into(),
                change: CalendarChange::Removed,
                message: None,
            }],
        }]
    }

    #[test]
    fn pending_outcomes_keep_every_account_and_drain_once() {
        let mut pending = PendingOutcomes::default();
        for account_id in [1, 2] {
            pending.push(vec![AccountSyncReport {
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
            }]);
        }

        let drained = pending.take_all();
        assert_eq!(drained.len(), 2);
        assert_eq!(drained[0].accounts[0].account, 1);
        assert_eq!(drained[1].accounts[0].account, 2);
        assert!(pending.take_all().is_empty());
    }

    #[test]
    fn pushing_returns_the_queued_copy() {
        let mut pending = PendingOutcomes::default();
        let emitted = pending.push(work_removed());

        assert_eq!(emitted.accounts, work_removed());
        assert_eq!(pending.take_all(), vec![emitted]);
    }

    #[test]
    fn acknowledging_a_live_outcome_removes_its_queue_copy() {
        let mut pending = PendingOutcomes::default();
        let outcome = pending.push(work_removed());

        assert!(pending.acknowledge(outcome.id));
        assert!(pending.take_all().is_empty());
    }

    #[test]
    fn identical_syncs_are_acknowledged_separately() {
        let mut pending = PendingOutcomes::default();
        let first = pending.push(work_removed());
        let second = pending.push(work_removed());

        assert_ne!(first.id, second.id);
        assert!(pending.acknowledge(second.id));
        assert!(!pending.acknowledge(second.id));
        assert_eq!(pending.take_all(), vec![first]);
    }

    #[test]
    fn ids_stay_unique_after_a_drain() {
        let mut pending = PendingOutcomes::default();
        let drained = pending.push(work_removed());
        pending.take_all();
        let later = pending.push(work_removed());

        assert_ne!(drained.id, later.id);
        assert!(!pending.acknowledge(drained.id));
        assert!(pending.acknowledge(later.id));
    }

    #[test]
    fn activity_counts_workers_so_the_last_one_keeps_syncing_on() {
        let mut activity = Activity::default();
        assert!(!activity.active());
        activity.begin_worker();
        activity.begin_worker();
        assert!(activity.active());
        activity.end_worker();
        assert!(activity.active(), "one worker still running");
        activity.end_worker();
        assert!(!activity.active());
    }

    #[test]
    fn activity_snapshot_reports_planned_and_completed_calendar_units() {
        let account = Source::Account(AccountId::from_raw(1));
        let first = CalendarId::from_raw(10);
        let second = CalendarId::from_raw(11);
        let mut activity = Activity::default();
        activity.begin_worker();
        activity.begin_run(account);
        assert_eq!(activity.snapshot().planned, None, "no plan reported yet");
        activity.plan(account, &[first, second]);

        activity.calendar_started(first);
        let snapshot = activity.snapshot();
        assert_eq!(snapshot.planned, Some(2));
        assert_eq!(snapshot.completed, 0, "in progress is not complete");
        assert_eq!(snapshot.calendar_ids, vec![10]);

        activity.calendar_started(first);
        activity.calendar_finished(first);
        assert_eq!(
            activity.snapshot().calendar_ids,
            vec![10],
            "an overlapping run keeps the Calendar active"
        );
        activity.calendar_finished(first);
        assert_eq!(activity.snapshot().completed, 1);
        assert!(activity.snapshot().calendar_ids.is_empty());

        // A re-list that drops a Calendar also drops its completion.
        activity.plan_unknown(account);
        assert_eq!(
            activity.snapshot().planned,
            None,
            "a re-list has no denominator"
        );
        activity.plan(account, &[second]);
        let snapshot = activity.snapshot();
        assert_eq!(snapshot.planned, Some(1));
        assert_eq!(snapshot.completed, 0);

        activity.end_run(account);
        assert_eq!(
            activity.snapshot().planned,
            None,
            "a worker between runs has no denominator"
        );
        activity.end_worker();
    }

    #[test]
    fn activity_counts_overlapping_time_tracker_refreshes() {
        let mut activity = Activity::default();
        activity.begin_time_tracking();
        activity.begin_time_tracking();
        activity.end_time_tracking();
        assert!(
            activity.snapshot().time_tracking,
            "the last refresh keeps the indicator on"
        );
        activity.end_time_tracking();
        assert!(!activity.snapshot().time_tracking);
    }
}
