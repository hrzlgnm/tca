// Copyright 2026 hrzlgnm
// SPDX-License-Identifier: MIT

//! The tray-resident wall-clock Reminder planner (#40).

use std::{
    collections::{HashMap, HashSet},
    sync::{Arc, Mutex},
    time::Duration,
};

use jiff::Timestamp;
use tauri::{Emitter, Manager, State};
use tauri_plugin_notification::{Action, ActionPerformed, ActionType, NotificationExt};
use tca_core::{
    contract::{self, ApiError, ErrorKind, OccurrenceId, ReminderView},
    mutex::lock,
    store::{CalendarId, Store},
};

use crate::accounts::Accounts;

#[derive(Clone)]
struct Identity {
    calendar_id: i64,
    uid: String,
    recurrence_id: Option<String>,
    trigger_at: String,
    meeting_url: Option<String>,
    start_at: Option<String>,
}

pub struct ReminderRuntime {
    next_id: Mutex<i32>,
    identities: Mutex<HashMap<i32, Identity>>,
    /// The Reminders each recent summary notification covered, listed
    /// when it is tapped (#370).
    summaries: Mutex<HashMap<i32, Vec<ReminderView>>>,
    previous: Mutex<Timestamp>,
    retried: Mutex<HashSet<FailedReminder>>,
    ready: Mutex<bool>,
}

impl ReminderRuntime {
    fn new() -> Self {
        Self {
            next_id: Mutex::new(1),
            identities: Mutex::new(HashMap::new()),
            summaries: Mutex::new(HashMap::new()),
            previous: Mutex::new(Timestamp::now()),
            retried: Mutex::new(HashSet::new()),
            ready: Mutex::new(false),
        }
    }

    /// The startup screen's wait: set once the initial catch-up plan has
    /// returned, whatever it did (a missing store, a swallowed error), and
    /// never reset, so the 15-second loop announces nothing again.
    fn mark_ready(&self) {
        *lock(&self.ready) = true;
    }

    /// Whether that initial plan is behind us. Reads only this flag, never
    /// the store, so it can't queue behind the very planning it waits for.
    fn is_ready(&self) -> bool {
        *lock(&self.ready)
    }

    fn id(&self) -> i32 {
        let mut next = lock(&self.next_id);
        let id = *next;
        *next = next.saturating_add(1);
        id
    }

    fn remember(&self, id: i32, identity: Identity) {
        lock(&self.identities).insert(id, identity);
    }

    fn identity(&self, id: i32) -> Option<Identity> {
        lock(&self.identities).get(&id).cloned()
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

    fn is_summary(&self, id: i32) -> bool {
        lock(&self.summaries).contains_key(&id)
    }

    fn summary(&self, id: i32) -> Vec<ReminderView> {
        lock(&self.summaries).get(&id).cloned().unwrap_or_default()
    }

    /// The window to plan next: from the end of the last plan, clamped to
    /// `now`, up to `now` or the end of the trigger second it woke for.
    /// Stores the window's end for the next tick, less one second: the end
    /// second is planned again, so a Reminder whose delivery failed is
    /// retried once, while a settled one stays filtered by its stored action.
    /// The start never moves back, so a jumped-back clock keeps planning
    /// empty windows until it catches up.
    fn next_window(
        &self,
        now: Timestamp,
        next_trigger: Option<Timestamp>,
    ) -> (Timestamp, Timestamp) {
        let mut previous = lock(&self.previous);
        let window = window(*previous, now, next_trigger);
        *previous = (*previous).max(window.1 - jiff::SignedDuration::from_secs(1));
        window
    }

    /// Pulls the next window back to each newly failed Reminder, once: a
    /// recorded failure is not retried again, so the window cannot grow while
    /// the notification server is down, but a later failure still gets its
    /// own retry. Records older than the next window start are dropped, and a
    /// completed plan that shows everything clears the record. A plan that did
    /// not run (`None`) keeps the record and plans its earliest trigger again.
    fn retry_once(&self, unsettled: Option<Vec<FailedReminder>>) {
        let mut retried = lock(&self.retried);
        let Some(unsettled) = unsettled else {
            if let Some(trigger) = retried.iter().map(|failure| failure.trigger).min() {
                let mut previous = lock(&self.previous);
                *previous = (*previous).min(trigger);
            }
            return;
        };
        if unsettled.is_empty() {
            retried.clear();
            return;
        }
        let mut previous = lock(&self.previous);
        for failure in unsettled {
            let trigger = failure.trigger;
            if retried.insert(failure) {
                *previous = (*previous).min(trigger);
            }
        }
        retried.retain(|failure| failure.trigger >= *previous);
    }
}

/// The delivery window for a tick that woke at `now` for `next_trigger`.
/// The start never runs past `now`, so the range never inverts (a backward
/// clock jump leaves it empty until the clock catches up). The end reaches
/// the whole trigger second, since a hidden half-open window ending at `T`
/// would skip the very Reminder at `T`; a trigger ahead of `now` (a
/// backward jump) extends nothing, so no future Reminder is delivered early.
fn window(
    previous: Timestamp,
    now: Timestamp,
    next_trigger: Option<Timestamp>,
) -> (Timestamp, Timestamp) {
    let from = previous.min(now);
    let to = match next_trigger {
        Some(trigger) if trigger <= now => (trigger + jiff::SignedDuration::from_secs(1)).max(now),
        _ => now,
    };
    (from, to)
}

/// The longest the planner sleeps: 15 s is the safety net that still catches
/// syncs, clock jumps, resumes and zone changes, so no wake-up source beyond
/// the next known trigger is needed.
const REFRESH: Duration = Duration::from_secs(15);

/// How many summary notifications can still list their Reminders.
const SUMMARIES_KEPT: usize = 8;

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
    if let Ok(zone) = std::env::var("TZ")
        && !zone.is_empty()
    {
        return zone.trim_start_matches(':').to_owned();
    }
    if let Ok(zone) = std::fs::read_to_string("/etc/timezone") {
        let zone = zone.trim();
        if !zone.is_empty() {
            return zone.to_owned();
        }
    }
    if let Ok(link) = std::fs::read_link("/etc/localtime") {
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

fn display_time(text: &str, zone_name: &str) -> String {
    let Ok(timestamp) = text.parse::<Timestamp>() else {
        return text.get(11..16).unwrap_or(text).to_owned();
    };
    jiff::tz::TimeZone::get(zone_name)
        .ok()
        .map(|zone| timestamp.to_zoned_datetime(zone))
        .map(|zoned| zoned.strftime("%H:%M").to_string())
        .unwrap_or_else(|| text.get(11..16).unwrap_or(text).to_owned())
}

fn relative_start(start: Timestamp, now: Timestamp) -> String {
    let seconds = start.as_second() - now.as_second();
    if seconds > 0 {
        format!("in {} min", (seconds + 59) / 60)
    } else if seconds == 0 {
        "starting now".to_owned()
    } else if seconds > -60 {
        "started just now".to_owned()
    } else {
        format!("started {} min ago", -seconds / 60)
    }
}

/// What makes a failed Reminder distinct: a trigger time alone is not an
/// identity, since different Reminders can share one.
#[derive(Clone, PartialEq, Eq, Hash)]
struct FailedReminder {
    calendar_id: i64,
    uid: String,
    recurrence_id: Option<String>,
    trigger: Timestamp,
}

fn failed(reminder: &ReminderView, source: &contract::ReminderSource) -> Option<FailedReminder> {
    Some(FailedReminder {
        calendar_id: reminder.calendar_id,
        uid: reminder.uid.clone(),
        recurrence_id: reminder.recurrence_id.clone(),
        trigger: source.delivered_at(reminder)?,
    })
}

/// Undoes the record of a Reminder whose notification failed to show, so
/// the retry plans it again. If even that fails, the Reminder stays held
/// back as shown, so say so.
fn undo_settle(store: &Store, reminder: &ReminderView, settled: &contract::Settled) {
    if let Err(err) = settled.undo(store) {
        eprintln!(
            "tca: Reminder {} at {} stays recorded as shown though it never showed: {}",
            reminder.uid, reminder.trigger_at, err.message
        );
    }
}

/// Whether a Reminder's Calendar may still surface it: one gone, disabled
/// or removed since the snapshot must not. Hidden is view-only and still
/// reminds (ADR 0007).
fn still_eligible(store: &Store, calendar_id: i64) -> bool {
    store
        .calendar(CalendarId::from_raw(calendar_id))
        .ok()
        .flatten()
        .is_some_and(|calendar| !calendar.gone && !calendar.disabled)
}

/// Whether the Event's current policy still plans `reminder`: a silence or
/// a changed Calendar Reminder saved after the snapshot withdraws it.
fn still_planned(store: &Store, reminder: &ReminderView) -> bool {
    contract::reminder_still_planned(store, reminder, &display_zone()).unwrap_or(false)
}

/// What one plan leaves for the next tick: the upcoming trigger to sleep
/// until, and the Reminders that could not be shown and are retried once.
/// `unsettled` is `None` when the plan did not run, so an error is not
/// mistaken for a tick that showed everything.
struct Tick {
    next: Option<Timestamp>,
    unsettled: Option<Vec<FailedReminder>>,
}

fn plan(
    app: &tauri::AppHandle,
    accounts: &Arc<Accounts>,
    runtime: &ReminderRuntime,
    from: Timestamp,
    to: Timestamp,
) -> Tick {
    // The look-ahead is one refresh interval wide, plus the one second the
    // half-open, second-granular windows need to still see a trigger sitting
    // exactly on the interval's end: enough to reach any trigger the next
    // tick's cap could cover, and no wider, so the same snapshot serves both
    // passes.
    let ahead = to + jiff::SignedDuration::from_secs(REFRESH.as_secs() as i64 + 1);
    // Taken before the store read: that read can outlast the trigger second,
    // and the instant the tick woke, not the read's end, decides which
    // Events count as over.
    let ended_by = to.min(Timestamp::now());
    // The startup catch-up spans a year, and expanding every Event over it
    // takes seconds: take the store's data once and plan after releasing it,
    // so the week view's reads are never stuck behind Reminder planning.
    let source = {
        let Ok(store) = accounts.store.as_ref() else {
            return Tick {
                next: None,
                unsettled: None,
            };
        };
        let store = lock(store);
        let from = format_instant(from);
        // The store takes whole seconds: reach the end of the second that
        // holds `ahead`, so a trigger or Snooze deadline there is in the
        // snapshot `upcoming(to, ahead)` is planned from.
        let to = format_instant(ahead + jiff::SignedDuration::from_secs(1));
        contract::ReminderSource::read(&store, &from, &to, &display_zone())
    };
    let Ok(source) = source else {
        return Tick {
            next: None,
            unsettled: None,
        };
    };
    let Ok(reminders) = source.due_in_ending_by(from, to, ended_by) else {
        return Tick {
            next: None,
            unsettled: None,
        };
    };
    // A Calendar disabled or removed since the snapshot drops out before
    // the summary counts it; its trigger stays for a later plan. Both paths
    // check again under the lock they settle with.
    let reminders: Vec<ReminderView> = match accounts.store.as_ref() {
        Ok(store) => {
            let store = lock(store);
            reminders
                .into_iter()
                .filter(|reminder| {
                    still_eligible(&store, reminder.calendar_id) && still_planned(&store, reminder)
                })
                .collect()
        }
        Err(_) => reminders,
    };

    // Each Reminder is recorded as shown before its notification goes up,
    // so one shown right before tca exits is still recorded and listed
    // after the restart (#378); a show that fails undoes the record, so the
    // retry plans it again. The Snooze this plan delivered, if any, is
    // settled, in every Calendar holding the Event; a Snooze or Dismiss
    // recorded since the snapshot is newer and stays. A settle that failed
    // is retried like a failed delivery and is not shown.
    if reminders.len() > 3 {
        let mut listed = Vec::new();
        let mut settled = Vec::new();
        let mut unsettled = Vec::new();
        let Ok(store) = accounts.store.as_ref() else {
            return Tick {
                next: source.upcoming(to, ahead).ok().flatten(),
                unsettled: Some(
                    reminders
                        .iter()
                        .filter_map(|reminder| failed(reminder, &source))
                        .collect(),
                ),
            };
        };
        // Held across the checks, the settles and the dispatch, as for a
        // single Reminder: a Calendar disabled or removed meanwhile must not
        // still be counted in the summary.
        let store = lock(store);
        for reminder in &reminders {
            if !still_eligible(&store, reminder.calendar_id) || !still_planned(&store, reminder) {
                continue;
            }
            match source.settle(&store, reminder) {
                Ok(receipt) => {
                    listed.push(reminder.clone());
                    settled.push(receipt);
                }
                Err(_) => unsettled.extend(failed(reminder, &source)),
            }
        }
        if !listed.is_empty() {
            let id = runtime.id();
            // Known before it shows, so a tap right away lists them.
            runtime.hold_summary(id, listed.clone());
            let shown = app
                .notification()
                .builder()
                .id(id)
                .title(format!("{} Reminders", listed.len()))
                .body("Open to list them")
                .show()
                .is_ok();
            if shown {
                // Tapping the summary lists exactly the Reminders it
                // settled, so each can still be opened or snoozed (#370).
                runtime.remember_summary(id, listed);
            } else {
                // Never shown: nothing can tap it, and none was shown.
                runtime.forget_summary(id);
                for (reminder, receipt) in listed.iter().zip(&settled) {
                    undo_settle(&store, reminder, receipt);
                }
                unsettled.extend(
                    listed
                        .iter()
                        .filter_map(|reminder| failed(reminder, &source)),
                );
            }
        }
        return Tick {
            next: source.upcoming(to, ahead).ok().flatten(),
            unsettled: Some(unsettled),
        };
    }

    let mut unsettled = Vec::new();
    for (index, reminder) in reminders.iter().enumerate() {
        let mut parts = Vec::new();
        if let (Some(start), Some(end)) = (&reminder.start_at, &reminder.end_at) {
            let zone_name = display_zone();
            let start_time = display_time(start, &zone_name);
            let end_time = display_time(end, &zone_name);
            let relative = start
                .parse::<Timestamp>()
                .ok()
                .map(|start| relative_start(start, Timestamp::now()));
            if let Some(relative) = relative {
                parts.push(relative);
            }
            parts.push(format!("{start_time}–{end_time}"));
        }
        if let Some(location) = &reminder.location {
            parts.push(location.clone());
        }
        let body = parts.join(" · ");
        let Ok(store) = accounts.store.as_ref() else {
            unsettled.extend(
                reminders[index..]
                    .iter()
                    .filter_map(|reminder| failed(reminder, &source)),
            );
            break;
        };
        // Held across the check, the settle and the dispatch: a Calendar
        // disabled or removed meanwhile must not still surface its Event
        // (hidden is view-only and still reminds, ADR 0007), and settling
        // must see no newer Snooze or Dismiss.
        let store = lock(store);
        if !still_eligible(&store, reminder.calendar_id) || !still_planned(&store, reminder) {
            continue;
        }
        let Ok(settled) = source.settle(&store, reminder) else {
            unsettled.extend(failed(reminder, &source));
            continue;
        };
        let id = runtime.id();
        runtime.remember(
            id,
            Identity {
                calendar_id: reminder.calendar_id,
                uid: reminder.uid.clone(),
                recurrence_id: reminder.recurrence_id.clone(),
                trigger_at: reminder.trigger_at.clone(),
                meeting_url: reminder.meeting_url.clone(),
                start_at: reminder.start_at.clone(),
            },
        );
        let mut builder = app
            .notification()
            .builder()
            .id(id)
            .title(reminder.title.clone())
            .action_type_id(if reminder.meeting_url.is_some() {
                "tca-reminder-meeting"
            } else {
                "tca-reminder"
            });
        if !body.is_empty() {
            builder = builder.body(body);
        }
        if builder.show().is_err() {
            undo_settle(&store, reminder, &settled);
            unsettled.extend(failed(reminder, &source));
        }
    }
    Tick {
        next: source.upcoming(to, ahead).ok().flatten(),
        unsettled: Some(unsettled),
    }
}

/// How many projection reads a startup spends finishing a rebuild backlog
/// (a migration drops the rows): each read rebuilds the store's own bounded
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
    let from = now - jiff::SignedDuration::from_secs(366 * 24 * 60 * 60);
    // The same window the first plan reads, look-ahead end included:
    // warming a narrower one could leave the horizon edge for that read.
    let to = now + jiff::SignedDuration::from_secs(REFRESH.as_secs() as i64 + 2);
    converge(CONVERGE_READS, || {
        let store = lock(store);
        store.reminder_projection(from, to, &display)
    });
}

pub fn start(app: tauri::AppHandle, accounts: Arc<Accounts>) -> Result<(), String> {
    let runtime = Arc::new(ReminderRuntime::new());
    app.manage(Arc::clone(&runtime));

    app.notification()
        .register_action_types(vec![
            ActionType::builder("tca-reminder")
                .actions(vec![
                    Action::builder("snooze", "Snooze").build(),
                    Action::builder("dismiss", "Dismiss").build(),
                ])
                .build(),
            ActionType::builder("tca-reminder-meeting")
                .actions(vec![
                    Action::builder("join", "Join").build(),
                    Action::builder("copy", "Copy").build(),
                    Action::builder("snooze", "Snooze").build(),
                    Action::builder("dismiss", "Dismiss").build(),
                ])
                .build(),
        ])
        .map_err(|err| err.to_string())?;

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
                    let _ = action_app.emit(contract::events::OPEN_REMINDERS, notification.id());
                }
                return;
            }
            let Some(identity) = action_runtime.identity(notification.id()) else {
                return;
            };
            match action.action_id() {
                "join" => {
                    if let Some(url) = identity.meeting_url.as_deref() {
                        let _ = action_app.emit("joinMeeting", url);
                    }
                }
                "copy" => {
                    if let Some(url) = identity.meeting_url.as_deref() {
                        let _ = action_app.emit("copyMeeting", url);
                    }
                }
                "tap" => {
                    let id = OccurrenceId {
                        calendar_id: identity.calendar_id,
                        uid: identity.uid,
                        recurrence_id: identity.recurrence_id,
                    };
                    if let Some(window) = action_app.get_webview_window("main") {
                        let _ = window.unminimize();
                        let _ = window.show();
                        let _ = window.set_focus();
                    }
                    let _ = action_app.emit("openOccurrence", id);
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
        let tick = plan(
            &tick_app,
            &tick_accounts,
            &tick_runtime,
            now - jiff::SignedDuration::from_secs(366 * 24 * 60 * 60),
            now,
        );
        tick_runtime.retry_once(tick.unsettled);
        // The startup screen waits for this plan: announce it on every exit,
        // even a missing store or an error the plan swallowed, so a failed
        // plan never traps the app on the loading screen. The flag first,
        // then the event, so a listener that reacts by querying reads it.
        tick_runtime.mark_ready();
        let _ = tick_app.emit(contract::events::STARTUP_REMINDERS_READY, ());
        let mut next_trigger = tick.next;
        loop {
            std::thread::sleep(sleep_for(Timestamp::now(), next_trigger, REFRESH));
            let now = Timestamp::now();
            let (from, to) = tick_runtime.next_window(now, next_trigger);
            let tick = plan(&tick_app, &tick_accounts, &tick_runtime, from, to);
            tick_runtime.retry_once(tick.unsettled);
            next_trigger = tick.next;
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
    use tca_core::store::NewAccount;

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
        let first = runtime.id();
        runtime.remember_summary(first, vec![listed("a"), listed("b")]);
        assert!(runtime.is_summary(first));
        assert_eq!(runtime.summary(first), vec![listed("a"), listed("b")]);

        for _ in 0..SUMMARIES_KEPT {
            let id = runtime.id();
            runtime.remember_summary(id, vec![listed("later")]);
        }
        assert!(!runtime.is_summary(first));
        assert!(runtime.summary(first).is_empty());
        assert_eq!(lock(&runtime.summaries).len(), SUMMARIES_KEPT);

        // One held while it shows, that then fails to show, is dropped and
        // evicts none of the kept ones.
        let kept: HashSet<i32> = lock(&runtime.summaries).keys().copied().collect();
        let unshown = runtime.id();
        runtime.hold_summary(unshown, vec![listed("lost")]);
        assert_eq!(runtime.summary(unshown), vec![listed("lost")]);
        runtime.forget_summary(unshown);
        assert!(!runtime.is_summary(unshown));
        assert!(kept.iter().all(|id| runtime.is_summary(*id)));
        assert_eq!(lock(&runtime.summaries).len(), SUMMARIES_KEPT);
    }

    #[test]
    fn only_a_gone_disabled_or_removed_calendar_stops_its_reminders() {
        let dir = tempfile::tempdir().unwrap();
        let mut store = Store::open(&dir.path().join("tca.db")).unwrap();
        let account = store
            .add_account(&NewAccount {
                base_url: "https://dav.example.org/".into(),
                username: "me".into(),
                email_address: "me@example.org".into(),
            })
            .unwrap();
        let calendar = store.add_calendar(account, "/cal/work/", "Work").unwrap();
        assert!(still_eligible(&store, calendar.raw()));
        // Hidden is view-only: it still reminds.
        store.set_calendar_hidden(calendar, true).unwrap();
        assert!(still_eligible(&store, calendar.raw()));
        store.set_calendar_disabled(calendar, true).unwrap();
        assert!(!still_eligible(&store, calendar.raw()));
        store.set_calendar_disabled(calendar, false).unwrap();
        store.mark_calendar_gone(calendar).unwrap();
        assert!(!still_eligible(&store, calendar.raw()));
        assert!(!still_eligible(&store, 9999));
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
    fn reminder_describes_time_relative_to_event_start() {
        let start = "2026-12-16T18:00:00Z".parse::<Timestamp>().unwrap();
        let cases = [
            ("2026-12-16T17:50:00Z", "in 10 min"),
            ("2026-12-16T18:00:00Z", "starting now"),
            ("2026-12-16T18:00:15Z", "started just now"),
            ("2026-12-16T18:00:59Z", "started just now"),
            ("2026-12-16T18:01:00Z", "started 1 min ago"),
            ("2026-12-16T18:01:59Z", "started 1 min ago"),
        ];
        for (now, expected) in cases {
            assert_eq!(relative_start(start, now.parse().unwrap()), expected);
        }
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
    fn a_trigger_wake_keeps_the_trigger_second_for_one_retry() {
        let at = |text: &str| text.parse::<Timestamp>().unwrap();
        let runtime = ReminderRuntime::new();
        *lock(&runtime.previous) = at("2026-12-16T17:59:40Z");
        let t = at("2026-12-16T18:00:00Z");
        assert_eq!(
            runtime.next_window(t, Some(t)),
            (at("2026-12-16T17:59:40Z"), at("2026-12-16T18:00:01Z"))
        );
        // The next window starts at the trigger second, so a Reminder whose
        // delivery failed is planned again instead of being skipped.
        assert_eq!(
            runtime.next_window(at("2026-12-16T18:00:15Z"), None),
            (t, at("2026-12-16T18:00:15Z"))
        );
    }

    fn failed_at(uid: &str, trigger: &str) -> FailedReminder {
        FailedReminder {
            calendar_id: 1,
            uid: uid.into(),
            recurrence_id: None,
            trigger: trigger.parse().unwrap(),
        }
    }

    #[test]
    fn a_failed_trigger_is_retried_once_even_after_a_late_wake() {
        let at = |text: &str| text.parse::<Timestamp>().unwrap();
        let runtime = ReminderRuntime::new();
        let a = failed_at("a@tca", "2026-12-16T18:00:00Z");
        let b = failed_at("b@tca", "2026-12-16T18:00:03Z");
        // A late wake stored a next start after A...
        *lock(&runtime.previous) = at("2026-12-16T18:00:04Z");
        runtime.retry_once(Some(vec![a.clone()]));
        // ...so it is pulled back to A for one retry.
        assert_eq!(*lock(&runtime.previous), at("2026-12-16T18:00:00Z"));
        // An error tick keeps the record and plans A again: the retry is not
        // consumed by a plan that did not run.
        *lock(&runtime.previous) = at("2026-12-16T18:00:14Z");
        runtime.retry_once(None);
        assert_eq!(*lock(&runtime.previous), at("2026-12-16T18:00:00Z"));
        // A fails again together with a new B: A is not retried twice, but B
        // still gets its retry.
        *lock(&runtime.previous) = at("2026-12-16T18:00:14Z");
        runtime.retry_once(Some(vec![a.clone(), b.clone()]));
        assert_eq!(*lock(&runtime.previous), at("2026-12-16T18:00:03Z"));
        // A tick that shows everything clears the record for the next failure.
        runtime.retry_once(Some(Vec::new()));
        *lock(&runtime.previous) = at("2026-12-16T18:00:44Z");
        runtime.retry_once(Some(vec![b]));
        assert_eq!(*lock(&runtime.previous), at("2026-12-16T18:00:03Z"));
    }

    #[test]
    fn a_reminder_sharing_a_trigger_with_an_earlier_failure_still_gets_its_retry() {
        let at = |text: &str| text.parse::<Timestamp>().unwrap();
        let runtime = ReminderRuntime::new();
        let a = failed_at("a@tca", "2026-12-16T18:00:00Z");
        // A new Reminder with A's trigger appears in a later snapshot.
        let b = failed_at("b@tca", "2026-12-16T18:00:00Z");
        *lock(&runtime.previous) = at("2026-12-16T18:00:04Z");
        runtime.retry_once(Some(vec![a.clone()]));
        assert_eq!(*lock(&runtime.previous), at("2026-12-16T18:00:00Z"));
        // B fails on A's retry tick after a late wake: the trigger alone is
        // already recorded, but B has not been retried.
        *lock(&runtime.previous) = at("2026-12-16T18:00:14Z");
        runtime.retry_once(Some(vec![a, b]));
        assert_eq!(*lock(&runtime.previous), at("2026-12-16T18:00:00Z"));
    }

    #[test]
    fn a_backward_clock_jump_keeps_the_window_ahead() {
        let at = |text: &str| text.parse::<Timestamp>().unwrap();
        let runtime = ReminderRuntime::new();
        *lock(&runtime.previous) = at("2026-12-16T18:00:10Z");
        // The clock jumped back: the empty window must not pull the stored
        // start back, or the already-planned interval is planned again.
        assert_eq!(
            runtime.next_window(at("2026-12-16T18:00:00Z"), None),
            (at("2026-12-16T18:00:00Z"), at("2026-12-16T18:00:00Z"))
        );
        assert_eq!(*lock(&runtime.previous), at("2026-12-16T18:00:10Z"));
        // Still empty until the clock catches up.
        assert_eq!(
            runtime.next_window(at("2026-12-16T18:00:05Z"), None),
            (at("2026-12-16T18:00:05Z"), at("2026-12-16T18:00:05Z"))
        );
    }

    #[test]
    fn a_woken_window_covers_the_trigger_second_and_never_the_future() {
        let at = |text: &str| text.parse::<Timestamp>().unwrap();
        let t = at("2026-12-16T18:00:00Z");
        // Woken for T: the window must include second T.
        assert_eq!(
            window(at("2026-12-16T17:59:40Z"), t, Some(t)),
            (at("2026-12-16T17:59:40Z"), at("2026-12-16T18:00:01Z"))
        );
        // Woken late: nothing beyond now.
        assert_eq!(
            window(
                at("2026-12-16T17:59:40Z"),
                at("2026-12-16T18:00:05Z"),
                Some(t)
            ),
            (at("2026-12-16T17:59:40Z"), at("2026-12-16T18:00:05Z"))
        );
        // A backward clock jump: the trigger is ahead again, so the window
        // stays empty instead of delivering it early.
        assert_eq!(
            window(
                at("2026-12-16T18:01:40Z"),
                t,
                Some(at("2026-12-16T18:01:40Z"))
            ),
            (t, t)
        );
        // No trigger: plan up to now.
        assert_eq!(
            window(at("2026-12-16T17:59:40Z"), t, None),
            (at("2026-12-16T17:59:40Z"), t)
        );
    }
}
