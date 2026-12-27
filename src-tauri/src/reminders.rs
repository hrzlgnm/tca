// Copyright 2026 hrzlgnm
// SPDX-License-Identifier: MIT

//! The tray-resident wall-clock Reminder planner (#40): the shell shows
//! what the core planned and reports each show back.

use std::{
    collections::HashMap,
    path::PathBuf,
    sync::{Arc, Mutex},
    time::Duration,
};

use jiff::Timestamp;
use tauri::{Manager, State};
use tauri_plugin_notification::{Action, ActionPerformed, ActionType, NotificationExt};
use tauri_specta::Event;
use tca_core::{
    contract::{self, ApiError, ErrorKind, OccurrenceId, ReminderView},
    invitation_changes::take_invitation_notices,
    logging::{Category, Field, Level, Operation, Record},
    mutex::lock,
    reminders::{Notification, Planner},
    store::Store,
};

use crate::{
    accounts::Accounts,
    bindings::events::{OpenOccurrenceEvent, OpenRemindersEvent, StartupRemindersReadyEvent},
    language::{self, Language},
    meeting::MeetingAction,
};

pub struct ReminderRuntime {
    /// The Reminder each single notification showed, for its actions.
    identities: Mutex<HashMap<i32, ReminderView>>,
    /// The Reminders each recent summary notification covered, listed
    /// when it is tapped (#370).
    summaries: Mutex<HashMap<i32, Vec<ReminderView>>>,
    ready: Mutex<bool>,
    /// What each notification about a changed Invitation opens (#567), by
    /// ids below zero: the Reminders' own count up from one.
    invitations: Mutex<HashMap<i32, OccurrenceId>>,
}

impl ReminderRuntime {
    pub(crate) fn new() -> Self {
        Self {
            identities: Mutex::new(HashMap::new()),
            summaries: Mutex::new(HashMap::new()),
            ready: Mutex::new(false),
            invitations: Mutex::new(HashMap::new()),
        }
    }

    /// Files what a notification about a changed Invitation opens, under a
    /// new id.
    fn remember_invitation(&self, id: OccurrenceId) -> i32 {
        let mut invitations = lock(&self.invitations);
        let next = invitations.keys().min().map_or(-1, |least| least - 1);
        invitations.insert(next, id);
        next
    }

    fn invitation(&self, id: i32) -> Option<OccurrenceId> {
        lock(&self.invitations).get(&id).cloned()
    }

    fn forget_invitation(&self, id: i32) {
        lock(&self.invitations).remove(&id);
    }

    /// The startup screen's wait: set once the initial catch-up plan has
    /// returned, whatever it did (a missing store, a swallowed error), and
    /// never reset, so the 15-second loop announces nothing again.
    pub(crate) fn mark_ready(&self) {
        *lock(&self.ready) = true;
    }

    /// Whether that initial plan is behind us. Reads only this flag, never
    /// the store, so it can't queue behind the very planning it waits for.
    fn is_ready(&self) -> bool {
        *lock(&self.ready)
    }

    fn remember(&self, id: i32, reminder: ReminderView) {
        lock(&self.identities).insert(id, reminder);
    }

    fn identity(&self, id: i32) -> Option<ReminderView> {
        lock(&self.identities).get(&id).cloned()
    }

    fn forget(&self, id: i32) {
        lock(&self.identities).remove(&id);
    }

    /// Holds a summary about to show, so a tap as soon as it shows lists its
    /// Reminders. Evicts nothing: if it never shows, [`Self::forget_summary`]
    /// leaves the kept ones as they were.
    fn hold_summary(&self, id: i32, reminders: Vec<ReminderView>) {
        lock(&self.summaries).insert(id, reminders);
    }

    /// Keeps a shown summary's settled Reminders, and only the newest
    /// [`SUMMARIES_KEPT`] summaries: an older one has long been replaced in
    /// the notification area.
    fn remember_summary(&self, id: i32, reminders: Vec<ReminderView>) {
        let mut summaries = lock(&self.summaries);
        summaries.insert(id, reminders);
        while summaries.len() > SUMMARIES_KEPT {
            let Some(&oldest) = summaries.keys().min() else {
                break;
            };
            summaries.remove(&oldest);
        }
    }

    fn forget_summary(&self, id: i32) {
        lock(&self.summaries).remove(&id);
    }

    /// Keeps what a notification covers before it shows, so a tap right away
    /// finds it.
    fn showing(&self, notification: &Notification) {
        if notification.summary {
            self.hold_summary(notification.id, notification.reminders.clone());
        } else if let Some(reminder) = notification.reminders.first() {
            self.remember(notification.id, reminder.clone());
        }
    }

    /// Reports to the planner whether a notification showed. One that didn't
    /// can't be tapped, so what it covers is forgotten.
    fn report_shown(
        &self,
        planner: &mut Planner,
        store: &Mutex<Store>,
        notification: &Notification,
        shown: bool,
    ) {
        let id = notification.id;
        if shown {
            planner.shown(id);
            if notification.summary {
                self.remember_summary(id, notification.reminders.clone());
            }
            return;
        }
        if notification.summary {
            self.forget_summary(id);
        } else {
            self.forget(id);
        }
        planner.failed(store, id);
    }

    fn is_summary(&self, id: i32) -> bool {
        lock(&self.summaries).contains_key(&id)
    }

    fn summary(&self, id: i32) -> Vec<ReminderView> {
        lock(&self.summaries).get(&id).cloned().unwrap_or_default()
    }
}

/// The longest the planner sleeps: 15 s is the safety net that still catches
/// syncs, clock jumps, resumes and zone changes, so no wake-up source beyond
/// the next known trigger is needed.
const REFRESH: Duration = Duration::from_secs(15);

/// How many summary notifications can still list their Reminders.
const SUMMARIES_KEPT: usize = 8;

/// The startup catch-up's reach: it plans the whole span, so a Reminder that
/// came due while tca was not running is not lost.
const CATCH_UP: jiff::SignedDuration = jiff::SignedDuration::from_hours(366 * 24);

/// How long to sleep before the next tick: until `upcoming` when it is
/// within `cap`, and the full `cap` otherwise. A trigger that is not after
/// `now` is already due, so it falls back to the cap rather than spinning.
fn sleep_for(now: Timestamp, upcoming: Option<Timestamp>, cap: Duration) -> Duration {
    let Some(upcoming) = upcoming else {
        return cap;
    };
    let wait = upcoming.as_second() - now.as_second();
    if wait <= 0 {
        return cap;
    }
    Duration::from_secs(wait as u64).min(cap)
}

fn display_zone() -> String {
    zone_named_by(
        std::env::var("TZ").ok().as_deref(),
        || std::fs::read_to_string("/etc/timezone").ok(),
        || std::fs::read_link("/etc/localtime").ok(),
    )
}

/// The first of `TZ`, `/etc/timezone` and the `/etc/localtime` link that
/// names a zone. A file is read only when nothing before it names one.
fn zone_named_by(
    tz: Option<&str>,
    timezone: impl FnOnce() -> Option<String>,
    localtime: impl FnOnce() -> Option<PathBuf>,
) -> String {
    if let Some(zone) = tz
        && !zone.is_empty()
    {
        return zone.trim_start_matches(':').to_owned();
    }
    if let Some(zone) = timezone() {
        let zone = zone.trim();
        if !zone.is_empty() {
            return zone.to_owned();
        }
    }
    if let Some(link) = localtime() {
        let path = link.to_string_lossy();
        if let Some(zone) = path.rsplit_once("/zoneinfo/").map(|(_, zone)| zone)
            && !zone.is_empty()
        {
            return zone.to_owned();
        }
    }
    "UTC".to_owned()
}

fn format_instant(timestamp: Timestamp) -> String {
    timestamp.strftime("%Y-%m-%dT%H:%M:%SZ").to_string()
}

/// The freedesktop sound a Reminder notification asks for, or nothing when
/// the user muted it. The notification server owns playback and theming.
fn sound_name(enabled: bool) -> Option<&'static str> {
    enabled.then_some("alarm-clock-elapsed")
}

/// Whether this tick's notifications should sound, read once: a failed read
/// is logged and sounds, the default, rather than silently muting every
/// Reminder.
fn sound_enabled(store: &Mutex<Store>) -> bool {
    match contract::get_reminder_sound(&lock(store)) {
        Ok(enabled) => enabled,
        Err(err) => {
            Record::new(Level::Warn, Category::Reminder, Operation::REMINDER)
                .with_error(&err)
                .field(Field::Kind("sound_preference"))
                .emit();
            true
        }
    }
}

/// Shows one planned notification and reports its outcome back: on success
/// its settled Reminders stay and can act; on failure the core undoes them so
/// they are retried once.
fn show<R: tauri::Runtime>(
    app: &tauri::AppHandle<R>,
    runtime: &ReminderRuntime,
    planner: &mut Planner,
    store: &Mutex<Store>,
    notification: &Notification,
    sound: Option<&'static str>,
) {
    runtime.showing(notification);
    let mut builder = app
        .notification()
        .builder()
        .id(notification.id)
        .title(notification.title.clone());
    if !notification.body.is_empty() {
        builder = builder.body(notification.body.clone());
    }
    if let Some(name) = sound {
        builder = builder.sound(name);
    }
    if let Some(actions) = actions_of(notification) {
        builder = builder.action_type_id(actions);
    }
    let shown = builder.show().is_ok();
    runtime.report_shown(planner, store, notification, shown);
}

/// The buttons a notification gets. A summary's own tap opens the list; only
/// a single Reminder has the Snooze, Dismiss and meeting actions.
fn actions_of(notification: &Notification) -> Option<&'static str> {
    match (notification.summary, notification.meeting) {
        (true, _) => None,
        (false, true) => Some("tca-reminder-meeting"),
        (false, false) => Some("tca-reminder"),
    }
}

/// Tells the organizer's changes to Invitations a sync just brought in
/// (#567). One that fails to show is only logged: its card stays marked.
pub fn show_invitation_changes<R: tauri::Runtime>(app: &tauri::AppHandle<R>, store: &Mutex<Store>) {
    let notices = match take_invitation_notices(&lock(store), &display_zone(), Timestamp::now()) {
        Ok(notices) => notices,
        Err(err) => {
            Record::new(Level::Warn, Category::Reminder, Operation::REMINDER)
                .with_error(&err)
                .emit();
            return;
        }
    };
    let runtime = app.state::<Arc<ReminderRuntime>>();
    for notice in notices {
        let id = runtime.remember_invitation(notice.id);
        let shown = app
            .notification()
            .builder()
            .id(id)
            .title(notice.title)
            .body(notice.body)
            .show();
        if shown.is_err() {
            runtime.forget_invitation(id);
            Record::new(Level::Warn, Category::Reminder, Operation::REMINDER)
                .field(Field::Kind("notification"))
                .emit();
        }
    }
}

/// Brings the window up on one Occurrence's popover.
fn open_occurrence<R: tauri::Runtime>(app: &tauri::AppHandle<R>, id: OccurrenceId) {
    if let Some(window) = app.get_webview_window("main") {
        let _ = window.unminimize();
        let _ = window.show();
        let _ = window.set_focus();
    }
    let _ = OpenOccurrenceEvent(id).emit(app);
}

/// Plans one tick and shows what it planned, returning when to wake next.
fn tick<R: tauri::Runtime>(
    app: &tauri::AppHandle<R>,
    accounts: &Accounts,
    runtime: &ReminderRuntime,
    planner: &mut Planner,
    now: Timestamp,
) -> Option<Timestamp> {
    let zone = display_zone();
    let plan = match accounts.store.as_ref() {
        Ok(store) => {
            let sound = sound_name(sound_enabled(store));
            let plan = planner.plan(Some(store), now, &zone);
            for notification in &plan.notifications {
                show(app, runtime, planner, store, notification, sound);
            }
            plan
        }
        Err(_) => planner.plan(None, now, &zone),
    };
    plan.next_wake
}

/// How many projection reads a startup spends finishing a rebuild backlog
/// (a migration may drop the rows): each read rebuilds the store's own bounded
/// slice, and the lock is released between them.
const CONVERGE_READS: usize = 512;

/// Reads until the projection answers, errors, or the cap runs out: one
/// bounded rebuild per lock, so this never holds the store for the whole
/// projection.
fn converge<T, E>(cap: usize, mut read: impl FnMut() -> Result<Option<T>, E>) {
    for _ in 0..cap {
        match read() {
            Ok(None) => {}
            _ => return,
        }
    }
}

/// Warms the Reminder projection over the startup catch-up window, so the
/// first plan reads its rows instead of expanding every Event. A projection
/// that cannot answer still falls back to the canonical expansion.
fn converge_projection(accounts: &Accounts, now: Timestamp) {
    let Ok(store) = accounts.store.as_ref() else {
        return;
    };
    let Ok(display) = jiff::tz::TimeZone::get(&display_zone()) else {
        return;
    };
    let from = now - CATCH_UP;
    // The same window the first plan reads, look-ahead end included:
    // warming a narrower one could leave the horizon edge for that read.
    let to = now + jiff::SignedDuration::from_secs(REFRESH.as_secs() as i64 + 2);
    converge(CONVERGE_READS, || {
        let store = lock(store);
        store.reminder_projection(from, to, &display)
    });
}

/// Registers the Reminder notifications' buttons in one language. Again with
/// another, it replaces them for the notifications shown from then on.
pub fn register_actions<R: tauri::Runtime>(
    app: &tauri::AppHandle<R>,
    language: Language,
) -> tauri_plugin_notification::Result<()> {
    let snooze = || Action::builder("snooze", language.snooze()).build();
    let dismiss = || Action::builder("dismiss", language.dismiss()).build();
    app.notification().register_action_types(vec![
        ActionType::builder("tca-reminder")
            .actions(vec![snooze(), dismiss()])
            .build(),
        ActionType::builder("tca-reminder-meeting")
            .actions(vec![
                Action::builder("join", language.join()).build(),
                Action::builder("copy", language.copy()).build(),
                snooze(),
                dismiss(),
            ])
            .build(),
    ])
}

pub fn start<R: tauri::Runtime>(
    app: tauri::AppHandle<R>,
    accounts: Arc<Accounts>,
) -> Result<(), String> {
    let runtime = Arc::new(ReminderRuntime::new());
    app.manage(Arc::clone(&runtime));

    register_actions(&app, language::current(&app)).map_err(|err| err.to_string())?;

    let action_app = app.clone();
    let action_accounts = Arc::clone(&accounts);
    let action_runtime = Arc::clone(&runtime);
    app.notification()
        .on_action(move |action: &ActionPerformed| {
            let Some(notification) = action.notification() else {
                return;
            };
            if action_runtime.is_summary(notification.id()) {
                if action.action_id() == "tap" {
                    if let Some(window) = action_app.get_webview_window("main") {
                        let _ = window.unminimize();
                        let _ = window.show();
                        let _ = window.set_focus();
                    }
                    // Scope only (ADR 0007): the view asks for the list.
                    let _ = OpenRemindersEvent(notification.id()).emit(&action_app);
                }
                return;
            }
            if let Some(id) = action_runtime.invitation(notification.id()) {
                if action.action_id() == "tap" {
                    open_occurrence(&action_app, id);
                }
                return;
            }
            let Some(identity) = action_runtime.identity(notification.id()) else {
                return;
            };
            match action.action_id() {
                "join" => {
                    if let Some(url) = identity.meeting_url {
                        MeetingAction::Join.run_from_notification(&action_app, url);
                    }
                }
                "copy" => {
                    if let Some(url) = identity.meeting_url {
                        MeetingAction::Copy.run_from_notification(&action_app, url);
                    }
                }
                "tap" => {
                    let id = OccurrenceId {
                        calendar_id: identity.calendar_id,
                        uid: identity.uid,
                        recurrence_id: identity.recurrence_id,
                    };
                    open_occurrence(&action_app, id);
                }
                "snooze" => {
                    if let Ok(store) = action_accounts.store.as_ref() {
                        let store = lock(store);
                        let until = format_instant(contract::snooze_deadline(
                            identity.start_at.as_deref(),
                            Timestamp::now(),
                        ));
                        let _ = contract::snooze_reminder(
                            &store,
                            identity.calendar_id,
                            &identity.uid,
                            identity.recurrence_id.as_deref(),
                            &identity.trigger_at,
                            &until,
                        );
                    }
                }
                "dismiss" => {
                    if let Ok(store) = action_accounts.store.as_ref() {
                        let store = lock(store);
                        let _ = contract::dismiss_reminder(
                            &store,
                            identity.calendar_id,
                            &identity.uid,
                            identity.recurrence_id.as_deref(),
                            &identity.trigger_at,
                        );
                    }
                }
                _ => {}
            }
        })
        .map_err(|err| err.to_string())?;

    let tick_app = app.clone();
    let tick_accounts = Arc::clone(&accounts);
    let tick_runtime = Arc::clone(&runtime);
    tauri::async_runtime::spawn_blocking(move || {
        let now = Timestamp::now();
        // The projection is this plan's fast path: finish a backlog left by
        // a migration up front, in short lock slices, instead of one slice
        // per tick.
        converge_projection(&tick_accounts, now);
        let mut planner = Planner::new(now - CATCH_UP, REFRESH);
        let mut next_trigger = tick(
            &tick_app,
            &tick_accounts,
            &tick_runtime,
            &mut planner,
            // The same instant the projection was warmed for, so the first
            // read stays inside the warmed horizon.
            now,
        );
        // The startup screen waits for this plan: announce it on every exit,
        // even a missing store or an error the plan swallowed, so a failed
        // plan never traps the app on the loading screen. The flag first,
        // then the event, so a listener that reacts by querying reads it.
        tick_runtime.mark_ready();
        let _ = StartupRemindersReadyEvent.emit(&tick_app);
        loop {
            std::thread::sleep(sleep_for(Timestamp::now(), next_trigger, REFRESH));
            next_trigger = tick(
                &tick_app,
                &tick_accounts,
                &tick_runtime,
                &mut planner,
                Timestamp::now(),
            );
        }
    });
    Ok(())
}

#[tauri::command]
pub fn startup_reminders_ready(runtime: State<'_, Arc<ReminderRuntime>>) -> bool {
    runtime.is_ready()
}

#[tauri::command]
pub fn get_due_reminders(
    accounts: State<'_, Arc<Accounts>>,
    from_instant: String,
    to_instant: String,
    zone_name: String,
) -> Result<Vec<ReminderView>, ApiError> {
    let store = accounts
        .store()
        .map_err(|err| ApiError::new(ErrorKind::Internal, err.message))?;
    let store = lock(store);
    contract::get_due_reminders(&store, &from_instant, &to_instant, &zone_name)
}

/// Whether Reminder notifications ask the desktop for a sound.
#[tauri::command]
pub fn get_reminder_sound(accounts: State<'_, Arc<Accounts>>) -> Result<bool, ApiError> {
    let store = accounts.store()?;
    contract::get_reminder_sound(&lock(store))
}

/// Turns Reminder sounds on or off: a local preference of this installation,
/// never written to a Calendar server.
#[tauri::command]
pub fn set_reminder_sound(
    accounts: State<'_, Arc<Accounts>>,
    enabled: bool,
) -> Result<(), ApiError> {
    let store = accounts.store()?;
    contract::set_reminder_sound(&lock(store), enabled)
}

/// The Reminders a tapped summary notification covered, to list; none
/// once it is no longer kept.
#[tauri::command]
pub fn summary_reminders(runtime: State<'_, Arc<ReminderRuntime>>, id: i32) -> Vec<ReminderView> {
    runtime.summary(id)
}

/// The Reminders shown in the last day and not acted on since, so one
/// shown only through a notification is still reachable after a restart.
#[tauri::command]
pub fn recent_reminders(
    accounts: State<'_, Arc<Accounts>>,
    zone_name: String,
) -> Result<Vec<ReminderView>, ApiError> {
    let store = accounts
        .store()
        .map_err(|err| ApiError::new(ErrorKind::Internal, err.message))?;
    let store = lock(store);
    contract::recent_reminders(&store, Timestamp::now(), &zone_name)
}

#[tauri::command]
pub fn snooze_reminder(
    accounts: State<'_, Arc<Accounts>>,
    calendar_id: i64,
    uid: String,
    recurrence_id: Option<String>,
    trigger_at: String,
    start_at: Option<String>,
) -> Result<(), ApiError> {
    let store = accounts
        .store()
        .map_err(|err| ApiError::new(ErrorKind::Internal, err.message))?;
    let store = lock(store);
    // The notification's Snooze rule, so a listed Reminder snoozes alike.
    let until = format_instant(contract::snooze_deadline(
        start_at.as_deref(),
        Timestamp::now(),
    ));
    contract::snooze_reminder(
        &store,
        calendar_id,
        &uid,
        recurrence_id.as_deref(),
        &trigger_at,
        &until,
    )
}

#[tauri::command]
pub fn dismiss_reminder(
    accounts: State<'_, Arc<Accounts>>,
    calendar_id: i64,
    uid: String,
    recurrence_id: Option<String>,
    trigger_at: String,
) -> Result<(), ApiError> {
    let store = accounts
        .store()
        .map_err(|err| ApiError::new(ErrorKind::Internal, err.message))?;
    let store = lock(store);
    contract::dismiss_reminder(
        &store,
        calendar_id,
        &uid,
        recurrence_id.as_deref(),
        &trigger_at,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn listed(uid: &str) -> ReminderView {
        ReminderView {
            calendar_id: 1,
            uid: uid.into(),
            recurrence_id: None,
            trigger_at: "2026-12-14T09:50:00Z".into(),
            title: uid.into(),
            location: None,
            meeting_url: None,
            start_at: None,
            end_at: None,
        }
    }

    #[test]
    fn a_summary_lists_its_reminders_until_newer_summaries_replace_it() {
        let runtime = ReminderRuntime::new();
        let first = 1;
        runtime.remember_summary(first, vec![listed("a"), listed("b")]);
        assert!(runtime.is_summary(first));
        assert_eq!(runtime.summary(first), vec![listed("a"), listed("b")]);

        for id in 2..2 + SUMMARIES_KEPT as i32 {
            runtime.remember_summary(id, vec![listed("later")]);
        }
        assert!(!runtime.is_summary(first));
        assert!(runtime.summary(first).is_empty());
        assert_eq!(lock(&runtime.summaries).len(), SUMMARIES_KEPT);

        // One held while it shows, that then fails to show, is dropped and
        // evicts none of the kept ones.
        let kept: std::collections::HashSet<i32> =
            lock(&runtime.summaries).keys().copied().collect();
        let unshown = 100;
        runtime.hold_summary(unshown, vec![listed("lost")]);
        assert_eq!(runtime.summary(unshown), vec![listed("lost")]);
        runtime.forget_summary(unshown);
        assert!(!runtime.is_summary(unshown));
        assert!(kept.iter().all(|id| runtime.is_summary(*id)));
        assert_eq!(lock(&runtime.summaries).len(), SUMMARIES_KEPT);
    }

    #[test]
    fn convergence_is_bounded_and_stops_on_an_answer_or_an_error() {
        // Unanswered reads run to the cap, never forever.
        let mut reads = 0;
        converge(5, || {
            reads += 1;
            Ok::<Option<()>, ()>(None)
        });
        assert_eq!(reads, 5);
        // The first answer ends it.
        let mut reads = 0;
        converge(5, || {
            reads += 1;
            Ok::<Option<()>, ()>(if reads < 3 { None } else { Some(()) })
        });
        assert_eq!(reads, 3);
        // So does an error: the canonical expansion stays the fallback.
        let mut reads = 0;
        converge(5, || {
            reads += 1;
            Err::<Option<()>, _>(())
        });
        assert_eq!(reads, 1);
    }

    #[test]
    fn readiness_starts_false_and_stays_true_once_the_initial_plan_is_done() {
        let runtime = ReminderRuntime::new();
        assert!(!runtime.is_ready());
        runtime.mark_ready();
        assert!(runtime.is_ready());
        // One-way: later ticks never reset it, so the event fires only once.
        runtime.mark_ready();
        assert!(runtime.is_ready());
    }

    #[test]
    fn a_reminder_asks_for_the_xdg_alarm_sound_unless_muted() {
        assert_eq!(sound_name(true), Some("alarm-clock-elapsed"));
        assert_eq!(sound_name(false), None);
    }

    #[test]
    fn sleeping_targets_the_next_trigger_within_the_cap() {
        let now: Timestamp = "2026-12-16T18:00:00Z".parse().unwrap();
        let cap = Duration::from_secs(15);
        let at = |text: &str| Some(text.parse::<Timestamp>().unwrap());
        assert_eq!(
            sleep_for(now, at("2026-12-16T18:00:05Z"), cap),
            Duration::from_secs(5)
        );
        assert_eq!(sleep_for(now, at("2026-12-16T18:00:15Z"), cap), cap);
        assert_eq!(sleep_for(now, at("2026-12-16T18:00:20Z"), cap), cap);
        // A trigger that is not after `now` keeps the retry cadence.
        assert_eq!(sleep_for(now, at("2026-12-16T18:00:00Z"), cap), cap);
        assert_eq!(sleep_for(now, at("2026-12-16T17:59:59Z"), cap), cap);
        assert_eq!(sleep_for(now, None, cap), cap);
    }

    #[test]
    fn the_zone_comes_from_tz_then_etc_timezone_then_the_localtime_link() {
        let berlin = || Some(PathBuf::from("/usr/share/zoneinfo/Europe/Berlin"));
        let paris = || Some("Europe/Paris\n".to_owned());
        let blank = || Some("\n".to_owned());
        assert_eq!(zone_named_by(Some(""), paris, berlin), "Europe/Paris");
        assert_eq!(zone_named_by(None, paris, berlin), "Europe/Paris");
        assert_eq!(zone_named_by(None, blank, berlin), "Europe/Berlin");
        assert_eq!(zone_named_by(None, || None, berlin), "Europe/Berlin");
        // A copied file or a link elsewhere names no zone.
        let elsewhere = || Some(PathBuf::from("/etc/my-zone"));
        assert_eq!(zone_named_by(None, || None, elsewhere), "UTC");
        assert_eq!(zone_named_by(None, || None, || None), "UTC");
    }

    /// A read that stalls must not hold up a zone that is known without it.
    #[test]
    fn no_file_is_read_once_the_zone_is_known() {
        let timezone = || -> Option<String> { panic!("/etc/timezone was read") };
        let localtime = || -> Option<PathBuf> { panic!("/etc/localtime was read") };
        for tz in ["Asia/Tokyo", ":Asia/Tokyo"] {
            assert_eq!(zone_named_by(Some(tz), timezone, localtime), "Asia/Tokyo");
        }
        let paris = || Some("Europe/Paris\n".to_owned());
        assert_eq!(zone_named_by(None, paris, localtime), "Europe/Paris");
    }

    /// A store with an Event for each of `uids` whose Reminder is due at
    /// 09:50, and a planner that has yet to plan it.
    fn due(uids: &[&str]) -> (tempfile::TempDir, Mutex<Store>, Planner) {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(&dir.path().join("tca.db")).unwrap();
        let account = store
            .add_account(&tca_core::store::NewAccount {
                base_url: "https://dav.example.org/".into(),
                username: "me".into(),
                email_address: "me@example.org".into(),
            })
            .unwrap();
        let calendar = store.add_calendar(account, "/work/", "Work").unwrap();
        for uid in uids {
            let raw = format!(
                "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//tca//tests//EN\r\n\
                 BEGIN:VEVENT\r\nUID:{uid}\r\nDTSTAMP:20261201T000000Z\r\n\
                 DTSTART:20261214T100000Z\r\nDTEND:20261214T110000Z\r\nSUMMARY:{uid}\r\n\
                 BEGIN:VALARM\r\nACTION:DISPLAY\r\nTRIGGER:-PT10M\r\nEND:VALARM\r\n\
                 END:VEVENT\r\nEND:VCALENDAR\r\n"
            );
            store
                .record_server_copy(
                    calendar,
                    &format!("/work/{uid}.ics"),
                    Some("\"1\""),
                    raw.as_bytes(),
                )
                .unwrap();
        }
        let planner = Planner::new("2026-12-14T09:49:00Z".parse().unwrap(), REFRESH);
        (dir, Mutex::new(store), planner)
    }

    fn planned(planner: &mut Planner, store: &Mutex<Store>, now: &str) -> Vec<Notification> {
        planner
            .plan(Some(store), now.parse().unwrap(), "UTC")
            .notifications
    }

    #[test]
    fn a_reminder_that_fails_to_show_is_forgotten_and_shown_once_more() {
        let runtime = ReminderRuntime::new();
        let (_dir, store, mut planner) = due(&["a@tca"]);
        let first = planned(&mut planner, &store, "2026-12-14T09:51:00Z");
        assert_eq!(first.len(), 1);

        runtime.showing(&first[0]);
        assert_eq!(runtime.identity(first[0].id).unwrap().uid, "a@tca");
        runtime.report_shown(&mut planner, &store, &first[0], false);
        assert_eq!(runtime.identity(first[0].id), None);

        let again = planned(&mut planner, &store, "2026-12-14T09:51:15Z");
        assert_eq!(again.len(), 1);
        runtime.showing(&again[0]);
        runtime.report_shown(&mut planner, &store, &again[0], true);
        // Kept, so Snooze and Dismiss know their Reminder.
        assert_eq!(runtime.identity(again[0].id).unwrap().uid, "a@tca");
        assert!(planned(&mut planner, &store, "2026-12-14T09:51:30Z").is_empty());
    }

    #[test]
    fn a_shown_summary_replaces_the_oldest_and_a_failed_one_is_shown_once_more() {
        for shown in [true, false] {
            let runtime = ReminderRuntime::new();
            let older = -(SUMMARIES_KEPT as i32)..0;
            for id in older.clone() {
                runtime.remember_summary(id, vec![listed("older")]);
            }
            let (_dir, store, mut planner) = due(&["a@tca", "b@tca", "c@tca", "d@tca"]);
            let plan = planned(&mut planner, &store, "2026-12-14T09:51:00Z");
            assert_eq!(plan.len(), 1);
            let summary = &plan[0];

            runtime.showing(summary);
            assert_eq!(runtime.summary(summary.id).len(), 4, "a tap finds them");
            runtime.report_shown(&mut planner, &store, summary, shown);

            let kept = older.filter(|id| !runtime.summary(*id).is_empty()).count();
            let again = planned(&mut planner, &store, "2026-12-14T09:51:15Z");
            if shown {
                assert_eq!(runtime.summary(summary.id).len(), 4);
                assert_eq!(kept, SUMMARIES_KEPT - 1);
                assert!(again.is_empty());
            } else {
                assert!(runtime.summary(summary.id).is_empty());
                assert_eq!(kept, SUMMARIES_KEPT);
                assert_eq!(again.len(), 1);
            }
        }
    }

    #[test]
    fn only_a_single_reminder_has_buttons_and_joining_needs_a_meeting() {
        let notification = |summary, meeting| Notification {
            id: 1,
            title: "Standup".into(),
            body: String::new(),
            meeting,
            summary,
            reminders: vec![listed("a")],
        };
        assert_eq!(
            actions_of(&notification(false, false)),
            Some("tca-reminder")
        );
        assert_eq!(
            actions_of(&notification(false, true)),
            Some("tca-reminder-meeting")
        );
        assert_eq!(actions_of(&notification(true, true)), None);
        assert_eq!(actions_of(&notification(true, false)), None);
    }
}

#[cfg(test)]
mod command_tests {
    use super::*;
    use crate::{language::Language, test_support::Shell};
    use tca_core::contract::OccurrenceId;

    #[test]
    fn invitations_get_decreasing_ids_and_are_forgotten() {
        let runtime = ReminderRuntime::new();
        let first = OccurrenceId {
            calendar_id: 1,
            uid: "a@tca".into(),
            recurrence_id: None,
        };
        let second = OccurrenceId {
            calendar_id: 1,
            uid: "b@tca".into(),
            recurrence_id: None,
        };
        let first_id = runtime.remember_invitation(first.clone());
        let second_id = runtime.remember_invitation(second.clone());
        assert_eq!(first_id, -1);
        assert_eq!(second_id, -2);
        assert_eq!(runtime.invitation(first_id), Some(first));
        assert_eq!(runtime.invitation(second_id), Some(second.clone()));
        runtime.forget_invitation(second_id);
        assert_eq!(runtime.invitation(second_id), None);
    }

    #[test]
    fn reminder_actions_register_for_both_languages_on_a_mock_runtime() {
        let shell = Shell::new();
        register_actions(&shell.handle(), Language::English).unwrap();
        register_actions(&shell.handle(), Language::German).unwrap();
    }

    #[test]
    fn invitation_changes_are_quiet_without_any() {
        let shell = Shell::new();
        show_invitation_changes(&shell.handle(), shell.store());
        assert!(
            shell
                .take_events()
                .iter()
                .all(|event| event.name != "openOccurrence")
        );
    }

    #[test]
    fn a_tick_with_nothing_due_is_quiet_and_a_missing_store_still_plans() {
        let shell = Shell::new();
        let now: Timestamp = "2026-12-14T09:00:00Z".parse().unwrap();
        let mut planner = Planner::new(now, REFRESH);
        assert_eq!(
            tick(
                &shell.handle(),
                &shell.accounts,
                &shell.reminder_runtime,
                &mut planner,
                now
            ),
            None
        );

        let broken = Shell::broken_store();
        let mut planner = Planner::new(now, REFRESH);
        assert_eq!(
            tick(
                &broken.handle(),
                &broken.accounts,
                &broken.reminder_runtime,
                &mut planner,
                now
            ),
            None
        );
    }

    #[test]
    fn a_broken_sound_preference_still_allows_sound() {
        let shell = Shell::new();
        rusqlite::Connection::open(shell.db_path())
            .unwrap()
            .execute_batch("DROP TABLE reminder_sound;")
            .unwrap();
        let (enabled, records) = tca_core::logging::capture(|| sound_enabled(shell.store()));
        assert!(enabled);
        assert!(records.iter().any(|record| record.level == Level::Warn));
    }

    #[test]
    fn opening_an_occurrence_announces_it() {
        let shell = Shell::new();
        let id = OccurrenceId {
            calendar_id: 1,
            uid: "a@tca".into(),
            recurrence_id: None,
        };
        shell.take_events();
        open_occurrence(&shell.handle(), id);
        assert!(shell.has_event("openOccurrence"));
        let event = shell
            .take_events()
            .into_iter()
            .find(|event| event.name == "openOccurrence")
            .unwrap();
        assert!(event.payload.contains("a@tca"), "{}", event.payload);
    }

    #[test]
    fn starting_reminders_plans_announces_ready_and_registers_actions() {
        use std::sync::mpsc;
        use std::time::Duration;
        use tauri::{Listener, Manager};

        let shell = Shell::new();
        let app = crate::test_support::bare_reminder_app(Arc::clone(&shell.accounts));
        let (ready_tx, ready_rx) = mpsc::channel();
        app.listen_any(StartupRemindersReadyEvent::NAME, move |_| {
            let _ = ready_tx.send(());
        });
        start(app.handle().clone(), Arc::clone(&shell.accounts)).unwrap();
        ready_rx
            .recv_timeout(Duration::from_secs(10))
            .expect("the initial plan announces readiness");
        assert!(startup_reminders_ready(app.state::<Arc<ReminderRuntime>>()));
    }

    #[test]
    fn converging_the_projection_warms_a_store_and_ignores_a_missing_one() {
        let shell = Shell::new();
        let now = Timestamp::now();
        converge_projection(&shell.accounts, now);

        let broken = Shell::broken_store();
        converge_projection(&broken.accounts, now);
    }

    #[test]
    fn opening_an_occurrence_raises_an_existing_main_window() {
        let shell = Shell::new();
        let _window = tauri::WebviewWindowBuilder::new(
            &shell.app,
            "main",
            tauri::WebviewUrl::App("index.html".into()),
        )
        .build()
        .unwrap();
        let id = OccurrenceId {
            calendar_id: 1,
            uid: "window@tca".into(),
            recurrence_id: None,
        };
        shell.take_events();
        open_occurrence(&shell.handle(), id);
        assert!(shell.has_event("openOccurrence"));
    }

    #[test]
    fn summary_reminders_returns_what_a_tapped_summary_kept() {
        let shell = Shell::new();
        let reminder = ReminderView {
            calendar_id: 1,
            uid: "a@tca".into(),
            recurrence_id: None,
            trigger_at: "2026-12-14T09:50:00Z".into(),
            title: "Standup".into(),
            location: None,
            meeting_url: None,
            start_at: None,
            end_at: None,
        };
        shell
            .reminder_runtime
            .remember_summary(7, vec![reminder.clone()]);
        assert_eq!(summary_reminders(shell.reminder_state(), 7), vec![reminder]);
        assert!(summary_reminders(shell.reminder_state(), 8).is_empty());
    }
}
