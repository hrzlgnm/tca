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
    account::AccountSetup,
    contract::{SyncActivity, SyncOutcome},
    logging::{Category, Field, Level, Operation, Record, Sanitized},
    mutex::lock,
    store::{AccountId, CalendarId, NewAccount, Store},
    subscription::Subscriptions,
    sync::{
        AccountSyncReport, CalendarChange, CalendarChangeView, Credentials, Sync,
        SyncActivityObserver, SyncError, SyncReport,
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

pub(crate) type SharedSync<'a, R> = State<'a, Arc<BackgroundSync<R>>>;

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
struct RunActivity<'a, R: tauri::Runtime> {
    sync: &'a BackgroundSync<R>,
    source: Source,
}

impl<R: tauri::Runtime> Drop for RunActivity<'_, R> {
    fn drop(&mut self) {
        self.sync.activity(|activity| activity.end_run(self.source));
    }
}

/// Forwards one run's Calendar work to the shared Sync activity.
struct RunObserver<'a, R: tauri::Runtime> {
    sync: &'a BackgroundSync<R>,
    source: Source,
}

impl<R: tauri::Runtime> SyncActivityObserver for RunObserver<'_, R> {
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
struct CalendarFinished<'a, R: tauri::Runtime> {
    observer: &'a RunObserver<'a, R>,
    calendar: CalendarId,
}

impl<R: tauri::Runtime> Drop for CalendarFinished<'_, R> {
    fn drop(&mut self) {
        self.observer.calendar_finished(self.calendar);
    }
}

/// Keeps a Time entries refresh counted until it drops.
pub(crate) struct TimeTrackingActivity<R: tauri::Runtime>(Arc<BackgroundSync<R>>);

impl<R: tauri::Runtime> Drop for TimeTrackingActivity<R> {
    fn drop(&mut self) {
        self.0.activity(|activity| activity.end_time_tracking());
    }
}

pub struct BackgroundSync<R: tauri::Runtime = tauri::Wry> {
    accounts: Arc<Accounts>,
    app: AppHandle<R>,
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

impl<R: tauri::Runtime> BackgroundSync<R> {
    pub fn new(app: AppHandle<R>, accounts: Arc<Accounts>) -> Arc<Self> {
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

    /// Drains queued triggers for one source on a blocking thread.
    fn run(&self, source: Source, trigger: Trigger) {
        self.activity(|activity| activity.begin_worker());
        drain(&self.schedule, source, trigger, |trigger| match source {
            Source::Account(account) => self.run_once(account, trigger),
            Source::Subscription(calendar) => {
                self.refresh_subscription(calendar, trigger.force_reconcile)
            }
        });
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
        match login_for_run(&self.accounts.setup, store, account, trigger) {
            RunLogin::Ready(stored, credentials) => {
                self.sync_account(store, &stored, &credentials, trigger);
            }
            RunLogin::Missing => self.announce(account_calendar_ids(store, account)),
            RunLogin::Skip => {}
        }
    }

    fn sync_account(
        &self,
        store: &Mutex<Store>,
        stored: &NewAccount,
        credentials: &Credentials,
        trigger: Trigger,
    ) {
        let account = credentials.account;
        let setup = &self.accounts.setup;
        let Some(mut calendars) =
            refresh_calendar_list(&self.engine, setup, store, stored, credentials)
        else {
            self.announce(account_calendar_ids(store, account));
            return;
        };
        let observer = RunObserver {
            sync: self,
            source: Source::Account(account),
        };
        let (reports, sync_error) = self.engine.sync_account_at(
            store,
            credentials,
            jiff::Timestamp::now(),
            trigger.force_reconcile,
            &observer,
        );
        calendars.extend(changes_in(store, account, &reports));
        self.emit_outcome(vec![AccountSyncReport {
            account: account.raw(),
            calendars,
        }]);
        // Whatever else failed, what did arrive is told.
        crate::reminders::show_invitation_changes(&self.app, store);
        self.announce(match sync_error {
            None => reports.iter().map(|report| report.calendar.raw()).collect(),
            Some(err) => {
                handle_failure(setup, store, stored, credentials, &err);
                account_calendar_ids(store, account)
            }
        });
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

    fn run_activity(&self, source: Source) -> RunActivity<'_, R> {
        self.activity(|activity| activity.begin_run(source));
        RunActivity { sync: self, source }
    }

    /// Counts a Time entries refresh in; the returned guard counts it out.
    pub(crate) fn track_time_refresh(self: &Arc<Self>) -> TimeTrackingActivity<R> {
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

/// Runs one source until no trigger is queued for it any more. A panic in a
/// run is caught so it cannot strand the source in `running`.
fn drain(schedule: &Mutex<Schedule>, source: Source, mut trigger: Trigger, run: impl Fn(Trigger)) {
    loop {
        if std::panic::catch_unwind(AssertUnwindSafe(|| run(trigger))).is_err() {
            let record = Record::new(Level::Error, Category::Sync, Operation::SYNC_RUN)
                .field(Field::Kind("panic"));
            match source {
                Source::Account(account) => record.field(Field::Id("account", account.raw())),
                Source::Subscription(calendar) => {
                    record.field(Field::Id("calendar", calendar.raw()))
                }
            }
            .emit();
        }
        match lock(schedule).finish(source) {
            Some(next) => trigger = next,
            None => break,
        }
    }
}

/// What one run of an Account has to log in with.
enum RunLogin {
    Ready(NewAccount, Credentials),
    /// No password to sync with: the Account is marked needs-login.
    Missing,
    /// Nothing to do: the Account is gone, or waits for `log_in_again`.
    Skip,
}

fn login_for_run(
    setup: &AccountSetup,
    store: &Mutex<Store>,
    account: AccountId,
    trigger: Trigger,
) -> RunLogin {
    let stored = match lock(store).accounts() {
        Ok(accounts) => accounts.into_iter().find(|a| a.id == account),
        Err(err) => {
            warn(Category::Sync, account, &err);
            return RunLogin::Skip;
        }
    };
    let Some(stored) = stored else {
        return RunLogin::Skip;
    };
    if stored.needs_login {
        // An authorized run follows a login the core just validated,
        // so a needs-login mark here can only be stale (left by a
        // concurrent run's 401): clear it and run. A genuinely bad
        // password re-marks via this run's own 401.
        if !trigger.authorized {
            return RunLogin::Skip;
        }
        set_needs_login(store, account, false);
    }
    let stored = stored.account;
    // None stored, or the keyring itself is unavailable (the core reads both
    // as needs-login too): mark it, and wait for `log_in_again`.
    let Ok(Some(password)) = setup.password(&stored) else {
        set_needs_login(store, account, true);
        return RunLogin::Missing;
    };
    // Removed while the password was fetched: do not sync (and upload
    // claimed Pending changes) for an Account that is gone.
    let still_there = lock(store)
        .accounts()
        .is_ok_and(|accounts| accounts.iter().any(|a| a.id == account));
    if !still_there {
        return RunLogin::Skip;
    }
    let credentials = Credentials {
        account,
        base_url: stored.base_url.clone(),
        username: stored.username.clone(),
        password,
    };
    RunLogin::Ready(stored, credentials)
}

/// Reads the Account's Calendar list from the server and returns what changed
/// in it, or `None` when the run has to end there. After any failure but a
/// refused login or a broken store, the known Calendars are still synced.
fn refresh_calendar_list(
    engine: &Sync,
    setup: &AccountSetup,
    store: &Mutex<Store>,
    stored: &NewAccount,
    credentials: &Credentials,
) -> Option<Vec<CalendarChangeView>> {
    let err = match engine.refresh_account(store, credentials) {
        Ok(report) => return Some(report.calendars),
        Err(err) => err,
    };
    if let SyncError::Store(err) = err {
        // The store's own error: its kind says more than the sync's.
        warn(Category::Sync, credentials.account, &err);
        return None;
    }
    handle_failure(setup, store, stored, credentials, &err);
    (!matches!(err, SyncError::Unauthorized)).then(Vec::new)
}

/// Logs what went wrong in a run. A refused login needs no record: the core marked
/// the Account needs-login. But `log_in_again` may have succeeded with a new
/// password while this run was in flight; clear the stale mark so the
/// follow-up runs. (An authorized follow-up clears a stale mark on its own
/// even for the same password, see [`login_for_run`].)
fn handle_failure(
    setup: &AccountSetup,
    store: &Mutex<Store>,
    stored: &NewAccount,
    used: &Credentials,
    err: &SyncError,
) {
    if !matches!(err, SyncError::Unauthorized) {
        warn(Category::Sync, used.account, err);
        return;
    }
    let password_changed =
        matches!(setup.password(stored), Ok(Some(current)) if current != used.password);
    if password_changed {
        set_needs_login(store, used.account, false);
    }
}

/// What a run changed about the Account's Calendars, and which failed.
fn changes_in(
    store: &Mutex<Store>,
    account: AccountId,
    reports: &[SyncReport],
) -> Vec<CalendarChangeView> {
    let mut changes = Vec::new();
    for report in reports {
        changes.extend(report.lifecycle.iter().cloned());
        if let Some(message) = &report.failed {
            changes.push(CalendarChangeView {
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
    changes
}

/// Marks or clears needs-login and says so when even that fails; the store
/// marking itself is the core's (`Store::set_needs_login`).
fn set_needs_login(store: &Mutex<Store>, account: AccountId, needs_login: bool) {
    if let Err(err) = lock(store).set_needs_login(account, needs_login) {
        warn(Category::Account, account, &err);
    }
}

fn warn(category: Category, account: AccountId, err: &impl Sanitized) {
    Record::new(Level::Warn, category, Operation::SYNC_RUN)
        .with_error(err)
        .field(Field::Id("account", account.raw()))
        .emit();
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
pub fn sync_now<R: tauri::Runtime>(_app: AppHandle<R>, background: SharedSync<'_, R>) {
    background.queue_all(false);
}

/// The live Sync activity snapshot, for a view that mounts mid-sync and so
/// missed the `syncStatusChanged` edge that turned it on.
#[tauri::command]
pub fn sync_activity<R: tauri::Runtime>(
    _app: AppHandle<R>,
    background: SharedSync<'_, R>,
) -> SyncActivity {
    background.snapshot()
}

/// Outcomes missed while no Week view was listening. Each view mount drains
/// the queue once, after its listener is registered.
#[tauri::command]
pub fn sync_outcomes<R: tauri::Runtime>(
    _app: AppHandle<R>,
    background: SharedSync<'_, R>,
) -> Vec<SyncOutcome> {
    background.take_outcomes()
}

/// Marks a live `syncOutcome` event as displayed, removing its queued copy.
#[tauri::command]
pub fn acknowledge_sync_outcome<R: tauri::Runtime>(
    _app: AppHandle<R>,
    background: SharedSync<'_, R>,
    id: u64,
) {
    background.acknowledge_outcome(id);
}

#[cfg(test)]
mod tests {
    use std::{
        cell::RefCell,
        collections::HashMap,
        io::{Read, Write},
        net::TcpListener,
        path::PathBuf,
        sync::{Arc, Mutex},
    };

    use keyring_core::{CredentialStore, Entry, api::CredentialStoreApi, mock};
    use tca_core::{
        account::AccountSetup,
        logging::{self, Category, Field, Level},
        mutex::lock,
        store::{AccountId, CalendarId, NewAccount, Store},
        sync::{
            AccountSyncReport, CalendarChange, CalendarChangeView, Credentials, Sync, SyncError,
            SyncReport,
        },
    };

    use super::{
        Activity, PendingOutcomes, RunLogin, Schedule, Source, Trigger, changes_in, drain,
        handle_failure, login_for_run, owning_sources, refresh_calendar_list,
    };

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

    #[test]
    fn a_run_that_panics_is_logged_and_does_not_keep_the_source_from_syncing_again() {
        for (source, id) in [
            (account(9), Field::Id("account", 9)),
            (Source::Subscription(calendar(5)), Field::Id("calendar", 5)),
        ] {
            let schedule = Mutex::new(Schedule::default());
            let first = lock(&schedule).begin(source, Trigger::default()).unwrap();
            // Queued while the first run is still going.
            let queued = Trigger {
                force_reconcile: true,
                ..Trigger::default()
            };
            assert_eq!(lock(&schedule).begin(source, queued), None);

            let runs = RefCell::new(Vec::new());
            let ((), records) = logging::capture(|| {
                drain(&schedule, source, first, |trigger| {
                    runs.borrow_mut().push(trigger);
                    assert!(trigger.force_reconcile, "the first run fails");
                });
            });
            assert_eq!(*runs.borrow(), [first, queued]);
            assert_eq!(records.len(), 1);
            assert_eq!(records[0].fields, [Field::Kind("panic"), id]);
            assert!(lock(&schedule).begin(source, first).is_some());
        }
    }

    const PLAIN: Trigger = Trigger {
        force_reconcile: false,
        authorized: false,
    };
    const AFTER_LOGIN: Trigger = Trigger {
        force_reconcile: false,
        authorized: true,
    };

    /// One stored Account with the password "current" in its keyring.
    struct World {
        _dir: tempfile::TempDir,
        keyring: Arc<CredentialStore>,
        setup: AccountSetup,
        store: Mutex<Store>,
        account: AccountId,
        stored: NewAccount,
    }

    fn world() -> World {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(&dir.path().join("tca.db")).unwrap();
        let stored = NewAccount {
            base_url: "https://dav.example.org/".into(),
            username: "me".into(),
            email_address: "me@example.org".into(),
        };
        let account = store.add_account(&stored).unwrap();
        let keyring: Arc<CredentialStore> = mock::Store::new().unwrap();
        let world = World {
            _dir: dir,
            setup: AccountSetup::new(Some(Arc::clone(&keyring)), "tca-test"),
            keyring,
            store: Mutex::new(store),
            account,
            stored,
        };
        world.entry().set_password("current").unwrap();
        world
    }

    impl World {
        fn entry(&self) -> Entry {
            self.keyring
                .build("tca-test", "me@https://dav.example.org/", None)
                .unwrap()
        }

        fn login(&self, trigger: Trigger) -> RunLogin {
            login_for_run(&self.setup, &self.store, self.account, trigger)
        }

        fn needs_login(&self) -> bool {
            lock(&self.store).accounts().unwrap()[0].needs_login
        }

        fn mark(&self) {
            lock(&self.store)
                .set_needs_login(self.account, true)
                .unwrap();
        }

        /// Settles `err` for a run that logged in with `password`.
        fn settle(&self, password: &str, err: &SyncError) -> Vec<logging::Record> {
            let used = Credentials {
                account: self.account,
                base_url: self.stored.base_url.clone(),
                username: self.stored.username.clone(),
                password: password.into(),
            };
            let settle = || handle_failure(&self.setup, &self.store, &self.stored, &used, err);
            logging::capture(settle).1
        }
    }

    #[test]
    fn a_run_logs_in_with_the_accounts_stored_password() {
        let world = world();
        let RunLogin::Ready(stored, credentials) = world.login(PLAIN) else {
            panic!("the run has all it needs");
        };
        assert_eq!(stored, world.stored);
        assert_eq!(credentials.account, world.account);
        assert_eq!(credentials.base_url, "https://dav.example.org/");
        assert_eq!(credentials.username, "me");
        assert_eq!(credentials.password, "current");
        assert!(!world.needs_login());
    }

    #[test]
    fn an_account_that_needs_login_runs_only_after_a_login() {
        let world = world();
        world.mark();
        assert!(matches!(world.login(PLAIN), RunLogin::Skip));
        assert!(world.needs_login());

        assert!(matches!(world.login(AFTER_LOGIN), RunLogin::Ready(..)));
        assert!(!world.needs_login());
    }

    #[test]
    fn an_account_without_a_readable_password_is_marked_needs_login() {
        let mut world = world();
        world.entry().delete_credential().unwrap();
        assert!(matches!(world.login(PLAIN), RunLogin::Missing));
        assert!(world.needs_login());

        // Without a keyring, even a fresh login leaves nothing to sync with.
        world.setup = AccountSetup::new(None, "tca-test");
        assert!(matches!(world.login(AFTER_LOGIN), RunLogin::Missing));
        assert!(world.needs_login());
    }

    #[test]
    fn a_removed_account_is_not_synced() {
        let world = world();
        lock(&world.store).remove_account(world.account).unwrap();
        assert!(matches!(world.login(AFTER_LOGIN), RunLogin::Skip));
    }

    /// A keyring that takes long enough for the user to remove the Account.
    struct SlowKeyring {
        inner: Arc<CredentialStore>,
        db: PathBuf,
        account: AccountId,
    }

    impl CredentialStoreApi for SlowKeyring {
        fn vendor(&self) -> String {
            self.inner.vendor()
        }

        fn id(&self) -> String {
            self.inner.id()
        }

        fn build(
            &self,
            service: &str,
            user: &str,
            modifiers: Option<&HashMap<&str, &str>>,
        ) -> keyring_core::Result<Entry> {
            let mut store = Store::open(&self.db).unwrap();
            store.remove_account(self.account).unwrap();
            self.inner.build(service, user, modifiers)
        }

        fn as_any(&self) -> &dyn std::any::Any {
            self
        }
    }

    #[test]
    fn an_account_removed_while_its_password_is_read_is_not_synced() {
        let world = world();
        let keyring: Arc<CredentialStore> = Arc::new(SlowKeyring {
            inner: Arc::clone(&world.keyring),
            db: world._dir.path().join("tca.db"),
            account: world.account,
        });
        let setup = AccountSetup::new(Some(keyring), "tca-test");
        let login = login_for_run(&setup, &world.store, world.account, PLAIN);
        assert!(matches!(login, RunLogin::Skip));
    }

    /// A run's 401 is about the password it used. Once the user has logged
    /// in with another one, the mark it left must not stop the next run.
    #[test]
    fn a_refused_login_stays_marked_unless_the_password_changed_meanwhile() {
        let world = world();
        world.mark();
        assert!(world.settle("current", &SyncError::Unauthorized).is_empty());
        assert!(world.needs_login());

        assert!(world.settle("old", &SyncError::Unauthorized).is_empty());
        assert!(!world.needs_login());
    }

    #[test]
    fn any_other_failure_is_logged_for_its_account_and_asks_for_no_login() {
        let world = world();
        let records = world.settle("old", &SyncError::Rejected(409));
        assert_eq!(records.len(), 1);
        assert_eq!(
            (records[0].level, records[0].category),
            (Level::Warn, Category::Sync)
        );
        assert_eq!(
            records[0].fields,
            [
                Field::Kind("rejected"),
                Field::Status(409),
                Field::Id("account", world.account.raw()),
            ]
        );
        assert!(!world.needs_login());
    }

    /// Answers one request with `status`, then stops.
    fn server_answering(status: &'static str) -> String {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/", listener.local_addr().unwrap());
        std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut seen = Vec::new();
            let mut chunk = [0; 1024];
            while !seen.ends_with(b"</d:propfind>") {
                match stream.read(&mut chunk) {
                    Ok(read) if read > 0 => seen.extend_from_slice(&chunk[..read]),
                    _ => break,
                }
            }
            let _ = write!(
                stream,
                "HTTP/1.1 {status}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
            );
        });
        url
    }

    #[test]
    fn known_calendars_still_sync_when_their_list_cannot_be_read_but_not_after_a_401() {
        let world = world();
        let refreshed = |status| {
            let credentials = Credentials {
                account: world.account,
                base_url: server_answering(status),
                username: "me".into(),
                password: "current".into(),
            };
            refresh_calendar_list(
                &Sync::new(),
                &world.setup,
                &world.store,
                &world.stored,
                &credentials,
            )
        };
        assert_eq!(refreshed("503 Service Unavailable"), Some(Vec::new()));
        assert!(!world.needs_login());
        assert_eq!(refreshed("401 Unauthorized"), None);
        assert!(world.needs_login());
    }

    /// The store refuses the needs-login mark a 401 leaves.
    #[test]
    fn a_broken_store_ends_the_run_and_the_log_says_what_broke() {
        let world = world();
        rusqlite::Connection::open(world._dir.path().join("tca.db"))
            .unwrap()
            .execute_batch(
                "CREATE TRIGGER broken BEFORE UPDATE ON accounts
                 BEGIN SELECT RAISE(ABORT, 'broken'); END",
            )
            .unwrap();
        let credentials = Credentials {
            account: world.account,
            base_url: server_answering("401 Unauthorized"),
            username: "me".into(),
            password: "current".into(),
        };
        let (changes, records) = logging::capture(|| {
            refresh_calendar_list(
                &Sync::new(),
                &world.setup,
                &world.store,
                &world.stored,
                &credentials,
            )
        });
        assert_eq!(changes, None);
        let warned: Vec<_> = records
            .iter()
            .filter(|record| record.level == Level::Warn && record.category == Category::Sync)
            .collect();
        assert_eq!(warned.len(), 1, "{records:?}");
        assert_eq!(
            warned[0].fields,
            [
                Field::Kind("store_sqlite"),
                Field::Id("account", world.account.raw()),
            ]
        );
    }

    #[test]
    fn a_failed_calendar_is_told_by_name_after_what_else_its_sync_changed() {
        let world = world();
        let team = lock(&world.store)
            .add_calendar(world.account, "/cal/team/", "Team")
            .unwrap();
        let report = |calendar, failed: Option<&str>, lifecycle| SyncReport {
            calendar,
            failed: failed.map(Into::into),
            lifecycle,
            fetched: 0,
            removed: 0,
            reconciled: false,
        };
        let change =
            |id: CalendarId, name: &str, change, message: Option<&str>| CalendarChangeView {
                calendar_id: id.raw(),
                name: name.into(),
                change,
                message: message.map(Into::into),
            };
        let added = change(calendar(70), "New", CalendarChange::Added, None);
        let reports = [
            report(team, Some("busy"), vec![added.clone()]),
            report(calendar(70), None, Vec::new()),
            // Removed since: its name is gone with it.
            report(calendar(71), Some("gone"), Vec::new()),
        ];
        assert_eq!(
            changes_in(&world.store, world.account, &reports),
            [
                added,
                change(team, "Team", CalendarChange::Failed, Some("busy")),
                change(
                    calendar(71),
                    "Calendar",
                    CalendarChange::Failed,
                    Some("gone")
                ),
            ]
        );
    }
}

#[cfg(test)]
mod command_tests {
    use super::*;
    use crate::test_support::Shell;
    use tca_core::sync::CalendarChangeView;

    #[test]
    fn background_worker_runs_outcomes_and_activity_on_a_mock_runtime() {
        let shell = Shell::new();
        let app = shell.handle();
        shell.take_events();

        shell
            .background
            .refresh_subscription(CalendarId::from_raw(77), false);
        assert!(shell.has_event("calendarChanged"));
        assert!(shell.has_event("syncStatusChanged"));
        shell.take_events();

        shell
            .background
            .run(Source::Account(AccountId::from_raw(42)), Trigger::default());
        assert!(shell.has_event("syncStatusChanged"));
        assert!(!shell.background.snapshot().active);
        shell.take_events();

        shell.background.run(
            Source::Subscription(CalendarId::from_raw(78)),
            Trigger::default(),
        );
        assert!(shell.has_event("calendarChanged"));
        assert!(shell.has_event("syncStatusChanged"));
        shell.take_events();

        let report = AccountSyncReport {
            account: 42,
            calendars: vec![CalendarChangeView {
                calendar_id: 77,
                name: "Work".into(),
                change: CalendarChange::Failed,
                message: Some("boom".into()),
            }],
        };
        shell.background.emit_outcome(vec![report]);
        assert!(shell.has_event("syncOutcome"));
        let outcomes = crate::sync::sync_outcomes(app.clone(), shell.background_state());
        assert_eq!(outcomes.len(), 1);
        let id = outcomes[0].id;
        crate::sync::acknowledge_sync_outcome(app.clone(), shell.background_state(), id);
        assert!(crate::sync::sync_outcomes(app.clone(), shell.background_state()).is_empty());

        let refreshing = shell.background.track_time_refresh();
        assert!(shell.background.snapshot().time_tracking);
        drop(refreshing);
        assert!(!shell.background.snapshot().time_tracking);

        shell.take_events();
        shell
            .background
            .queue_calendars(std::iter::empty::<CalendarId>());
        assert!(shell.take_events().is_empty());
    }

    #[test]
    fn queueing_a_calendar_runs_its_account_worker_and_reports_activity() {
        use std::sync::mpsc;
        use std::time::Duration;
        use tauri::Listener;

        let shell = Shell::new();
        let account = shell.seed_account();
        // A needs-login Account is queued and its worker reports activity, but
        // it is not sent to any server.
        shell.with_store(|store| store.set_needs_login(account, true).unwrap());
        let calendar = shell.seed_calendar(account);
        let (tx, rx) = mpsc::channel();
        shell.app.listen_any("syncStatusChanged", move |_| {
            let _ = tx.send(());
        });
        shell.background.queue_calendar(calendar);
        while shell.background.snapshot().active {
            rx.recv_timeout(Duration::from_secs(5))
                .expect("the queued calendar reports its activity");
        }

        shell.background.queue_on_focus();
        assert!(lock(&shell.background.last_focus).is_some());
        shell.background.queue_on_focus();
        assert!(!shell.background.snapshot().active);
    }

    #[test]
    fn queueing_all_accounts_skips_needs_login_and_reports_activity() {
        use std::sync::mpsc;
        use std::time::Duration;
        use tauri::Listener;

        let shell = Shell::new();
        let account = shell.seed_account();
        let (tx, rx) = mpsc::channel();
        shell.app.listen_any("syncStatusChanged", move |_| {
            let _ = tx.send(());
        });
        shell.background.queue_all(false);
        while shell.background.snapshot().active {
            rx.recv_timeout(Duration::from_secs(5))
                .expect("the account worker reports activity");
        }
        let _ = account;
    }

    #[test]
    fn an_account_without_its_password_announces_its_calendars() {
        let shell = Shell::new();
        let account = shell.seed_account();
        let calendar = shell.seed_calendar(account);
        shell
            .keyring
            .build(
                crate::test_support::APP_ID,
                "me@example.org@http://127.0.0.1:9/",
                None,
            )
            .unwrap()
            .delete_credential()
            .unwrap();
        shell.take_events();
        shell
            .background
            .run(Source::Account(account), Trigger::default());
        let announced = shell
            .take_events()
            .into_iter()
            .find(|event| event.name == "calendarChanged")
            .expect("the missing-login account announces its calendars");
        assert!(
            announced.payload.contains(&calendar.raw().to_string()),
            "{}",
            announced.payload
        );
        assert!(!shell.background.snapshot().active);
    }

    #[test]
    fn queueing_all_refreshes_enabled_subscriptions() {
        use std::sync::mpsc;
        use std::time::Duration;
        use tauri::Listener;
        use tca_core::store::SubscriptionKind;

        let shell = Shell::new();
        shell.with_store(|store| {
            store
                .add_subscription(
                    "http://127.0.0.1:9/feed.ics",
                    SubscriptionKind::Feed,
                    "Unreachable feed",
                    None,
                )
                .unwrap()
                .unwrap()
        });
        let (tx, rx) = mpsc::channel();
        shell.app.listen_any("syncStatusChanged", move |_| {
            let _ = tx.send(());
        });
        shell.background.queue_all(false);
        loop {
            rx.recv_timeout(Duration::from_secs(5))
                .expect("the subscription worker reports activity");
            if !shell.background.snapshot().active && shell.has_event("calendarChanged") {
                break;
            }
        }
    }

    #[test]
    fn run_observer_reports_plan_and_calendar_progress() {
        let shell = Shell::new();
        let source = Source::Account(AccountId::from_raw(1));
        let calendar = CalendarId::from_raw(2);
        let observer = RunObserver {
            sync: &shell.background,
            source,
        };
        observer.plan(&[calendar]);
        observer.calendar_started(calendar);
        {
            let _finished = CalendarFinished {
                observer: &observer,
                calendar,
            };
        }
        observer.plan_unknown();
        assert!(shell.has_event("syncStatusChanged"));
    }

    #[test]
    fn starting_the_background_scheduler_queues_work() {
        let shell = Shell::new();
        shell.background.start();
        assert!(!shell.background.snapshot().active);
    }

    #[test]
    fn a_broken_store_is_logged_by_the_background_worker_and_not_fatal() {
        let broken = Shell::broken_store();
        let (_, records) = tca_core::logging::capture(|| {
            broken
                .background
                .run(Source::Account(AccountId::from_raw(1)), Trigger::default());
        });
        assert!(
            records
                .iter()
                .any(|record| record.category == Category::Store)
        );
        assert!(!broken.background.snapshot().active);
    }
}
