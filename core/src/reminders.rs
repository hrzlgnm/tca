// Copyright 2026 hrzlgnm
// SPDX-License-Identifier: MIT

//! Reminder planning and delivery policy (#387): the delivery window, the
//! retry-once record, and the plan that settles before it asks for a show.

use std::{
    collections::{HashMap, HashSet},
    sync::Mutex,
    time::Duration,
};

use jiff::{SignedDuration, Timestamp, tz::TimeZone};

use crate::{
    contract::{self, ReminderSource, ReminderView, Settled},
    logging::{Category, Field, Level, Operation, Record},
    mutex::lock,
    store::Store,
};

/// The delivery window for a tick that woke at `now` for `next_trigger`.
/// The start never runs past `now`, so the range never inverts (a backward
/// clock jump leaves it empty until the clock catches up). The end reaches
/// the whole trigger second, since a hidden half-open window ending at `T`
/// would skip the very Reminder at `T`; a trigger ahead of `now` (a
/// backward jump) extends nothing, so no future Reminder is delivered early.
pub fn window(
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

/// One notification a plan settled for, for the shell to show.
#[derive(Clone, Debug)]
pub struct Notification {
    /// The notification id, and the handle `shown`/`failed` report back on.
    pub id: i32,
    pub title: String,
    pub body: String,
    /// Whether its Reminder has a meeting URL: the shell picks the actions.
    pub meeting: bool,
    /// Whether it summarizes several Reminders.
    pub summary: bool,
    /// The Reminders it covers: exactly one for a single notification.
    pub reminders: Vec<ReminderView>,
}

/// What one plan asks the shell to show, and when to plan again.
#[derive(Debug, Default)]
pub struct Plan {
    pub notifications: Vec<Notification>,
    /// The earliest trigger ahead, to sleep until; `None` when nothing is.
    pub next_wake: Option<Timestamp>,
}

/// A notification's settled Reminders, kept until the shell reports
/// whether it showed: a failed show undoes their records.
struct Held {
    entries: Vec<HeldEntry>,
}

struct HeldEntry {
    reminder: ReminderView,
    settled: Settled,
    /// The instant this delivery was for: its Snooze deadline when the plan
    /// delivered a Snooze, else its trigger. A failed delivery retries it.
    delivered: Option<Timestamp>,
}

/// What makes a failed Reminder distinct: the logical Reminder (its Event,
/// Occurrence and delivery instant), whichever Calendar copy planned it.
/// Settling already treats the copies as one.
#[derive(Clone, PartialEq, Eq, Hash)]
struct FailedReminder {
    uid: String,
    recurrence_id: Option<String>,
    trigger: Timestamp,
}

/// The reminder planner: owns the delivery window, the retry-once record and
/// the notifications settled but not yet reported shown or failed.
pub struct Planner {
    /// How far past the window's end a snapshot reaches, so the next tick is
    /// covered: the shell's wake cap.
    refresh: Duration,
    /// The end of the last planned window.
    previous: Timestamp,
    /// The next trigger the last plan found, which the next window wakes for.
    upcoming: Option<Timestamp>,
    /// Failures already retried, so each is retried once.
    retried: HashSet<FailedReminder>,
    next_id: i32,
    held: HashMap<i32, Held>,
    /// Notifications planned but not yet reported shown or failed.
    outstanding: usize,
    /// Whether this round had a failure, which keeps the retry record.
    round_failed: bool,
}

impl Planner {
    /// A planner whose first plan starts at `previous` (the startup catch-up
    /// passes the start of its span). `refresh` is the shell's wake cap.
    pub fn new(previous: Timestamp, refresh: Duration) -> Self {
        Self {
            refresh,
            previous,
            upcoming: None,
            retried: HashSet::new(),
            next_id: 1,
            held: HashMap::new(),
            outstanding: 0,
            round_failed: false,
        }
    }

    /// Plans the reminders due from the last window's end to `now`: settles
    /// each before asking for it to be shown, and returns the notifications
    /// plus the next trigger to wake for. A store that is missing or a read
    /// that fails plans nothing and keeps the retries. The store is taken
    /// only for the short reads and settles, never across a whole plan.
    pub fn plan(&mut self, store: Option<&Mutex<Store>>, now: Timestamp, zone: &str) -> Plan {
        let resumed_from = self.previous;
        let resumed_failed = self.round_failed;
        // Anything still held from an earlier round needs its report before
        // this round can end: counting only the new notifications would let a
        // late report end it early and clear the retry record.
        self.outstanding = self.held.len();
        self.round_failed = false;
        let (from, to) = self.next_window(now);
        // The look-ahead is one refresh interval wide, plus the one second
        // the half-open, second-granular windows need to still see a trigger
        // sitting exactly on the interval's end: enough to reach any trigger
        // the next tick's cap could cover, and no wider, so the same snapshot
        // serves both passes.
        let ahead = to + SignedDuration::from_secs(self.refresh.as_secs() as i64 + 1);
        // Taken before the store read: that read can outlast the trigger
        // second, and the instant the tick woke, not the read's end, decides
        // which Events count as over.
        let ended_by = to.min(now);
        let Some(store) = store else {
            return self.did_not_run(resumed_from, resumed_failed);
        };
        // The store takes whole seconds: reach the end of the second that
        // holds `ahead`, so a trigger or Snooze deadline there is in the
        // snapshot the look-ahead is planned from. The read takes the store,
        // then lets it go: expanding a long window must not hold it.
        let read = {
            let store = lock(store);
            ReminderSource::read(
                &store,
                &instant(from),
                &instant(ahead + SignedDuration::from_secs(1)),
                zone,
            )
        };
        let Ok(source) = read else {
            return self.did_not_run(resumed_from, resumed_failed);
        };
        let Ok(reminders) = source.due_in_ending_by(from, to, ended_by) else {
            return self.did_not_run(resumed_from, resumed_failed);
        };
        let mut notifications = Vec::new();
        let mut failures = Vec::new();
        if reminders.len() > 3 {
            self.plan_summary(
                store,
                &source,
                zone,
                now,
                &reminders,
                &mut notifications,
                &mut failures,
            );
        } else {
            self.plan_singles(
                store,
                &source,
                zone,
                now,
                &reminders,
                &mut notifications,
                &mut failures,
            );
        }
        self.outstanding = self.held.len();
        let failed = failures.len();
        self.record_failures(failures);
        Record::new(Level::Debug, Category::Reminder, Operation::REMINDER)
            .field(Field::Count("planned", notifications.len() as u64))
            .field(Field::Count("failed", failed as u64))
            .field(Field::Count("held", self.held.len() as u64))
            .emit();
        if self.outstanding == 0 {
            self.finish_round();
        }
        let next_wake = source.upcoming(to, ahead).ok().flatten();
        self.upcoming = next_wake;
        Plan {
            notifications,
            next_wake,
        }
    }

    /// Batches several due Reminders into one summary, settling each. A
    /// batch the recheck or a settle failure shrinks to three or fewer is
    /// shown as single notifications instead, which carry their own title,
    /// meeting actions and body.
    #[allow(clippy::too_many_arguments)]
    fn plan_summary(
        &mut self,
        store: &Mutex<Store>,
        source: &ReminderSource,
        zone: &str,
        now: Timestamp,
        reminders: &[ReminderView],
        notifications: &mut Vec<Notification>,
        failures: &mut Vec<FailedReminder>,
    ) {
        let mut listed = Vec::new();
        let mut entries = Vec::new();
        for reminder in reminders {
            // One Reminder's check and settle per lock hold, so a long batch
            // never blocks another store reader for its whole pass.
            let settled = {
                let store = lock(store);
                match still_planned(&store, reminder, zone) {
                    Ok(true) => source.settle(&store, reminder),
                    Ok(false) => continue,
                    Err(err) => {
                        log_recheck_error(reminder, &err);
                        failures.extend(failed(reminder, source));
                        continue;
                    }
                }
            };
            match settled {
                Ok(settled) => {
                    listed.push(reminder.clone());
                    entries.push(HeldEntry {
                        reminder: reminder.clone(),
                        settled,
                        delivered: source.delivered_at(reminder),
                    });
                }
                Err(_) => failures.extend(failed(reminder, source)),
            }
        }
        if listed.is_empty() {
            return;
        }
        if listed.len() <= 3 {
            for entry in entries {
                let title = entry.reminder.title.clone();
                let body = reminder_body(&entry.reminder, zone, now);
                let meeting = entry.reminder.meeting_url.is_some();
                let reminders = vec![entry.reminder.clone()];
                let id = self.id();
                notifications.push(Notification {
                    id,
                    title,
                    body,
                    meeting,
                    summary: false,
                    reminders,
                });
                self.held.insert(
                    id,
                    Held {
                        entries: vec![entry],
                    },
                );
            }
            return;
        }
        let id = self.id();
        notifications.push(Notification {
            id,
            title: format!("{} Reminders", listed.len()),
            body: "Open to list them".to_owned(),
            meeting: false,
            summary: true,
            reminders: listed,
        });
        self.held.insert(id, Held { entries });
    }

    /// Plans one notification per due Reminder, settling each.
    #[allow(clippy::too_many_arguments)]
    fn plan_singles(
        &mut self,
        store: &Mutex<Store>,
        source: &ReminderSource,
        zone: &str,
        now: Timestamp,
        reminders: &[ReminderView],
        notifications: &mut Vec<Notification>,
        failures: &mut Vec<FailedReminder>,
    ) {
        for reminder in reminders {
            // One Reminder's check and settle per lock hold.
            let settled = {
                let store = lock(store);
                match still_planned(&store, reminder, zone) {
                    Ok(true) => source.settle(&store, reminder),
                    Ok(false) => continue,
                    Err(err) => {
                        log_recheck_error(reminder, &err);
                        failures.extend(failed(reminder, source));
                        continue;
                    }
                }
            };
            let Ok(settled) = settled else {
                failures.extend(failed(reminder, source));
                continue;
            };
            let id = self.id();
            notifications.push(Notification {
                id,
                title: reminder.title.clone(),
                body: reminder_body(reminder, zone, now),
                meeting: reminder.meeting_url.is_some(),
                summary: false,
                reminders: vec![reminder.clone()],
            });
            self.held.insert(
                id,
                Held {
                    entries: vec![HeldEntry {
                        reminder: reminder.clone(),
                        settled,
                        delivered: source.delivered_at(reminder),
                    }],
                },
            );
        }
    }

    /// Reports a planned notification as shown: its settled records stay.
    pub fn shown(&mut self, id: i32) {
        // A duplicate or stale report must not count a notification down
        // twice: it could end the round early and clear the retry record.
        if self.held.remove(&id).is_none() {
            return;
        }
        Record::new(Level::Debug, Category::Reminder, Operation::REMINDER)
            .field(Field::Id("notification", id.into()))
            .field(Field::Kind("shown"))
            .emit();
        self.finish_one(false);
    }

    /// Reports a planned notification as not shown: its settled records are
    /// undone, so the retry plans it again.
    pub fn failed(&mut self, store: &Mutex<Store>, id: i32) {
        let Some(held) = self.held.remove(&id) else {
            return;
        };
        Record::new(Level::Debug, Category::Reminder, Operation::REMINDER)
            .field(Field::Id("notification", id.into()))
            .field(Field::Kind("failed"))
            .emit();
        let mut failures = Vec::new();
        for entry in held.entries {
            // One entry per lock hold: a large summary's undo must not block
            // other store readers for its whole batch.
            {
                let store = lock(store);
                undo_settle(&store, &entry.reminder, &entry.settled);
            }
            if let Some(failure) = failed_identity(&entry) {
                failures.push(failure);
            }
        }
        self.record_failures(failures);
        self.finish_one(true);
    }

    /// The window to plan next: from the end of the last plan, clamped to
    /// `now`, up to `now` or the end of the trigger second it woke for.
    /// Stores the window's end for the next tick, less one second: the end
    /// second is planned again, so a Reminder whose delivery failed is
    /// retried once, while a settled one stays filtered by its stored action.
    /// The start never moves back, so a jumped-back clock keeps planning
    /// empty windows until it catches up.
    fn next_window(&mut self, now: Timestamp) -> (Timestamp, Timestamp) {
        let window = window(self.previous, now, self.upcoming);
        self.previous = self
            .previous
            .max(window.1 - jiff::SignedDuration::from_secs(1));
        window
    }

    /// A plan that did not run: keep its window for the next tick instead of
    /// skipping whatever came due inside it, and plan its earliest retry
    /// trigger again, so an error is not mistaken for a tick that showed
    /// everything.
    fn did_not_run(&mut self, resumed_from: Timestamp, resumed_failed: bool) -> Plan {
        self.previous = resumed_from;
        // The round holding these notifications has not ended: keep its
        // failure state, or a late report could clear the retry record.
        self.round_failed = resumed_failed;
        if let Some(trigger) = self.retried.iter().map(|failure| failure.trigger).min() {
            self.previous = self.previous.min(trigger);
        }
        self.upcoming = None;
        Plan::default()
    }

    /// Records new failures for one retry: a failure already retried is not
    /// retried again, so the window cannot grow while the notification
    /// server is down, but a later failure still gets its own retry.
    fn record_failures(&mut self, failures: Vec<FailedReminder>) {
        if failures.is_empty() {
            return;
        }
        self.round_failed = true;
        let mut previous = self.previous;
        for failure in failures {
            let trigger = failure.trigger;
            if self.retried.insert(failure) {
                previous = previous.min(trigger);
            }
        }
        self.previous = previous;
    }

    /// Counts one reported notification.
    fn finish_one(&mut self, failed: bool) {
        self.outstanding = self.outstanding.saturating_sub(1);
        if failed {
            self.round_failed = true;
        }
        if self.outstanding == 0 {
            self.finish_round();
        }
    }

    /// Ends a round: a clean one clears the retry record, a failed one keeps
    /// only the records still ahead of the window. Pruning here, not on each
    /// failure, is what keeps a later report from pulling the window back
    /// before a record already dropped.
    fn finish_round(&mut self) {
        if self.round_failed {
            let previous = self.previous;
            self.retried.retain(|failure| failure.trigger >= previous);
        } else {
            self.retried.clear();
        }
    }

    fn id(&mut self) -> i32 {
        let id = self.next_id;
        self.next_id = self.next_id.saturating_add(1);
        id
    }
}

fn instant(at: Timestamp) -> String {
    at.strftime("%Y-%m-%dT%H:%M:%SZ").to_string()
}

fn display_time(text: &str, zone_name: &str) -> String {
    let Ok(timestamp) = text.parse::<Timestamp>() else {
        return text.get(11..16).unwrap_or(text).to_owned();
    };
    TimeZone::get(zone_name)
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

fn reminder_body(reminder: &ReminderView, zone: &str, now: Timestamp) -> String {
    let mut parts = Vec::new();
    if let (Some(start), Some(end)) = (&reminder.start_at, &reminder.end_at) {
        let start_time = display_time(start, zone);
        let end_time = display_time(end, zone);
        if let Some(relative) = start
            .parse::<Timestamp>()
            .ok()
            .map(|start| relative_start(start, now))
        {
            parts.push(relative);
        }
        parts.push(format!("{start_time}–{end_time}"));
    }
    if let Some(location) = &reminder.location {
        parts.push(location.clone());
    }
    parts.join(" · ")
}

/// Whether the Event's current policy still plans `reminder`: a Calendar
/// gone, disabled or removed since the snapshot (hidden is view-only and
/// still reminds, ADR 0007), a silence, or a changed Calendar Reminder
/// saved after it withdraws the trigger.
fn still_planned(
    store: &Store,
    reminder: &ReminderView,
    zone: &str,
) -> Result<bool, contract::ApiError> {
    contract::reminder_still_planned(store, reminder, zone)
}

fn log_recheck_error(reminder: &ReminderView, err: &contract::ApiError) {
    Record::new(Level::Warn, Category::Reminder, Operation::REMINDER)
        .with_error(err)
        .field(Field::Flag("has_trigger", !reminder.trigger_at.is_empty()))
        .emit();
}

fn failed(reminder: &ReminderView, source: &ReminderSource) -> Option<FailedReminder> {
    Some(FailedReminder {
        uid: reminder.uid.clone(),
        recurrence_id: reminder.recurrence_id.clone(),
        trigger: source.delivered_at(reminder)?,
    })
}

fn failed_identity(entry: &HeldEntry) -> Option<FailedReminder> {
    Some(FailedReminder {
        uid: entry.reminder.uid.clone(),
        recurrence_id: entry.reminder.recurrence_id.clone(),
        trigger: entry.delivered?,
    })
}

/// Undoes the record of a Reminder whose notification failed to show, so
/// the retry plans it again. If even that fails, the Reminder stays held
/// back as shown, so say so.
fn undo_settle(store: &Store, reminder: &ReminderView, settled: &Settled) {
    if let Err(err) = settled.undo(store) {
        Record::new(Level::Warn, Category::Reminder, Operation::REMINDER)
            .with_error(&err)
            .field(Field::Flag("has_trigger", !reminder.trigger_at.is_empty()))
            .emit();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
}

#[cfg(test)]
mod coverage_tests {
    use super::*;
    use crate::store::{CalendarId, NewAccount, Store};

    fn reminder(uid: &str) -> ReminderView {
        ReminderView {
            calendar_id: 1,
            uid: uid.into(),
            recurrence_id: None,
            trigger_at: "2026-12-14T09:50:00Z".into(),
            title: uid.into(),
            location: None,
            meeting_url: None,
            start_at: Some("2026-12-14T10:00:00Z".into()),
            end_at: Some("2026-12-14T11:00:00Z".into()),
        }
    }

    fn event(uid: &str) -> String {
        format!(
            "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//tca//tests//EN\r\n\
             BEGIN:VEVENT\r\nUID:{uid}\r\nDTSTAMP:20261201T000000Z\r\n\
             DTSTART:20261214T100000Z\r\nDTEND:20261214T110000Z\r\nSUMMARY:{uid}\r\n\
             BEGIN:VALARM\r\nACTION:DISPLAY\r\nTRIGGER:-PT10M\r\nEND:VALARM\r\n\
             END:VEVENT\r\nEND:VCALENDAR\r\n"
        )
    }

    fn seeded_store() -> (tempfile::TempDir, Mutex<Store>, CalendarId) {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(&dir.path().join("tca.db")).unwrap();
        let account = store
            .add_account(&NewAccount {
                base_url: "https://dav.example.org/".into(),
                username: "me@example.org".into(),
                email_address: "me@example.org".into(),
            })
            .unwrap();
        let calendar = store.add_calendar(account, "/cal/", "Work").unwrap();
        for uid in ["a@tca", "b@tca", "c@tca"] {
            store
                .record_server_copy(
                    calendar,
                    &format!("/cal/{uid}.ics"),
                    Some("\"1\""),
                    event(uid).as_bytes(),
                )
                .unwrap();
        }
        (dir, Mutex::new(store), calendar)
    }

    #[test]
    fn reminder_bodies_format_times_locations_and_fallbacks() {
        let now: Timestamp = "2026-12-14T09:50:00Z".parse().unwrap();
        let mut one = reminder("a@tca");
        one.location = Some("Room 1".into());
        let body = reminder_body(&one, "UTC", now);
        assert!(body.contains("in 10 min"), "{body}");
        assert!(body.contains("10:00–11:00"), "{body}");
        assert!(body.contains("Room 1"), "{body}");

        one.start_at = Some("garbage".into());
        one.end_at = Some("also-garbage".into());
        let body = reminder_body(&one, "Not/AZone", now);
        assert!(body.contains("garbage–also-garbage"), "{body}");

        let mut located = reminder("b@tca");
        located.start_at = None;
        located.end_at = None;
        located.location = Some("Room 2".into());
        assert_eq!(reminder_body(&located, "UTC", now), "Room 2");

        assert_eq!(display_time("2026-12-14T10:00:00Z", "Not/AZone"), "10:00");
        assert_eq!(display_time("nonsense", "UTC"), "nonsense");
    }

    #[test]
    fn a_summary_that_shrinks_to_three_reminders_falls_back_to_singles() {
        let (_dir, store, _calendar) = seeded_store();
        let source = ReminderSource::read(
            &store.lock().unwrap(),
            "2026-12-14T09:49:00Z",
            "2026-12-14T09:52:00Z",
            "UTC",
        )
        .unwrap();
        let mut due = source.due().unwrap();
        assert_eq!(due.len(), 3);
        let mut stale = reminder("stale@tca");
        stale.calendar_id = 999;
        due.push(stale);
        assert!(due.len() > 3);

        let now: Timestamp = "2026-12-14T09:51:00Z".parse().unwrap();
        let mut planner = Planner::new(
            "2026-12-14T09:49:00Z".parse().unwrap(),
            Duration::from_secs(15),
        );
        let mut notifications = Vec::new();
        let mut failures = Vec::new();
        planner.plan_summary(
            &store,
            &source,
            "UTC",
            now,
            &due,
            &mut notifications,
            &mut failures,
        );
        assert_eq!(notifications.len(), 3);
        assert!(notifications.iter().all(|one| !one.summary));
        assert!(failures.is_empty());
    }

    #[test]
    fn a_single_recheck_error_is_logged_and_planned_for_retry() {
        let (_dir, store, _calendar) = seeded_store();
        let source = ReminderSource::read(
            &store.lock().unwrap(),
            "2026-12-14T09:49:00Z",
            "2026-12-14T09:52:00Z",
            "UTC",
        )
        .unwrap();
        let due = source.due().unwrap();
        rusqlite::Connection::open(_dir.path().join("tca.db"))
            .unwrap()
            .execute_batch("DROP TABLE calendars;")
            .unwrap();
        let now: Timestamp = "2026-12-14T09:51:00Z".parse().unwrap();
        let mut planner = Planner::new(
            "2026-12-14T09:49:00Z".parse().unwrap(),
            Duration::from_secs(15),
        );
        let mut notifications = Vec::new();
        let mut failures = Vec::new();
        planner.plan_singles(
            &store,
            &source,
            "UTC",
            now,
            &due[..1],
            &mut notifications,
            &mut failures,
        );
        assert!(notifications.is_empty());
        assert_eq!(failures.len(), 1);
    }

    #[test]
    fn recheck_logging_and_failed_undo_errors_are_recorded() {
        let one = reminder("a@tca");
        let err = contract::ApiError::new(contract::ErrorKind::Internal, "boom");
        log_recheck_error(&one, &err);
        let failure = failed(&one, &unusable_source()).expect("a failed reminder identity");
        assert_eq!(failure.uid, "a@tca");
        assert_eq!(failure.recurrence_id, None);
        assert_eq!(
            failure.trigger,
            "2026-12-14T09:50:00Z".parse::<Timestamp>().unwrap()
        );
    }

    fn unusable_source() -> ReminderSource {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(&dir.path().join("tca.db")).unwrap();
        ReminderSource::read(
            &store,
            "2026-12-14T09:49:00Z",
            "2026-12-14T09:52:00Z",
            "UTC",
        )
        .unwrap()
    }
}
