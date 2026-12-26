// Copyright 2026 hrzlgnm
// SPDX-License-Identifier: MIT

//! Undo and Redo of Time entry writes (ADR 0026), against a small Clockodo
//! that keeps its entries and loses answers on request.

mod support;

use std::{
    collections::BTreeMap,
    sync::{Arc, Mutex},
};

use keyring_core::{CredentialStore, mock};
use serde_json::{Value, json};
use support::http::{Handle, Http, Reply};
use tca_core::{
    contract::{self, EventFields, OccurrenceId, Scope},
    history::{ActionKind, Direction, Domain, Obstacle, Refusal, UndoOutcome},
    mutex::lock,
    store::{NewAccount, Store},
    tracking::{
        self, AbsenceBooking, Booked, Booking, Choice, EntryEdit,
        clockodo::TimeTracker,
        views::{TimeEntrySnapshot, TimeEntryView, TimeTrackingRangeQuery},
    },
    undo,
};
use url::Url;

/// What happens to a write: it lands or not, and is never answered.
#[derive(Clone, Copy, PartialEq)]
enum Fault {
    Lands,
    Vanishes,
}

#[derive(Default)]
struct Clockodo {
    entries: BTreeMap<i64, Value>,
    last_id: i64,
    absences: Vec<Value>,
    edit_lock: Option<&'static str>,
    user: i64,
    /// Which write from now on is not answered, and how.
    fault: Option<(u32, Fault)>,
    /// No answer to anything.
    offline: bool,
    /// Goes offline as the fault strikes, so that the check fails too.
    then_offline: bool,
    /// Leaves the entry an unanswered POST made out of the next list.
    lists_late: bool,
    unlisted: Option<i64>,
    /// An entry outside every span that is listed.
    moved: Option<i64>,
    /// The status for the next write.
    refuse: Option<u16>,
    /// Holds the next DELETE until the server is told to go on.
    hold: bool,
    /// The writes that came in.
    writes: Vec<String>,
}

const NAMES: [(&str, &str); 3] = [
    ("customers_name", "Acme"),
    ("projects_name", "tca"),
    ("services_name", "Meetings"),
];

impl Clockodo {
    fn list(data: &[Value]) -> Value {
        json!({"paging": {"items_per_page": 1000, "current_page": 1, "count_pages": 1,
            "count_items": data.len()}, "data": data, "entries": data})
    }

    fn answer(&mut self, method: &str, path: &str, body: &str) -> Option<(u16, Value)> {
        if self.offline {
            return None;
        }
        let id = path
            .rsplit('/')
            .next()
            .and_then(|id| id.parse::<i64>().ok());
        let write = method != "GET";
        let mut lost = None;
        if write {
            self.writes.push(method.to_owned());
            if let Some(status) = self.refuse.take() {
                return Some((status, json!({"error": {"message": "refused"}})));
            }
            if let Some((count, fault)) = &mut self.fault {
                *count -= 1;
                if *count == 0 {
                    lost = Some(*fault);
                    self.fault = None;
                }
            }
            if lost.is_some() {
                self.offline = self.then_offline;
            }
            if lost == Some(Fault::Vanishes) {
                return None;
            }
        }
        let reply = match (method, id) {
            ("GET", None) if path.contains("/users/me") => {
                let mut me = json!({"id": self.user, "name": "Ada", "email": "ada@example.org"});
                if let Some(day) = self.edit_lock {
                    me["edit_lock"] = day.into();
                }
                (200, json!({"data": me}))
            }
            ("GET", None) if path.contains("/absences") => (
                200,
                json!({"absences": self.absences, "data": self.absences}),
            ),
            ("GET", None) if path.contains("/targethours") => (200, json!({"targethours": []})),
            ("GET", None) if path.contains("/customers") => (
                200,
                Self::list(&[
                    json!({"id": 1, "name": "Acme", "active": true, "billable_default": true, "service_assignments": [5]}),
                ]),
            ),
            ("GET", None) if path.contains("/projects") => (
                200,
                Self::list(&[
                    json!({"id": 10, "customers_id": 1, "name": "tca", "active": true, "completed": false,
                    "billable_default": true, "count_subprojects": 0, "service_assignments": []}),
                ]),
            ),
            ("GET", None) if path.contains("/services") => (
                200,
                Self::list(&[json!({"id": 5, "name": "Meetings", "active": true})]),
            ),
            ("GET", None) if path.contains("/entries") => {
                let late = self.unlisted.take();
                let listed: Vec<Value> = self
                    .entries
                    .iter()
                    .filter(|(id, _)| ![late, self.moved].contains(&Some(**id)))
                    .map(|(_, entry)| entry.clone())
                    .collect();
                (200, Self::list(&listed))
            }
            ("GET", None) => (200, Self::list(&[])),
            ("POST", _) if path.contains("/absences") => {
                let mut made: Value = serde_json::from_str(body).unwrap();
                made["id"] = 70.into();
                made["status"] = 0.into();
                made["count_days"] = 1.into();
                (200, json!({"absence": made, "data": made}))
            }
            ("POST", _) => {
                self.last_id += 1;
                let entry = Self::stored(self.last_id, body);
                self.entries.insert(self.last_id, entry.clone());
                if lost.is_some() && self.lists_late {
                    self.unlisted = Some(self.last_id);
                }
                (200, json!({"entry": entry}))
            }
            (_, Some(id)) if !self.entries.contains_key(&id) => {
                (404, json!({"error": {"message": "entry not found"}}))
            }
            ("PUT", Some(id)) => {
                let entry = Self::stored(id, body);
                self.entries.insert(id, entry.clone());
                (200, json!({"entry": entry}))
            }
            ("DELETE", Some(id)) => {
                self.entries.remove(&id);
                (200, json!({"success": true}))
            }
            (_, Some(id)) => (200, json!({"entry": self.entries[&id]})),
            _ => (404, json!({"error": {"message": "unknown"}})),
        };
        lost.is_none().then_some(reply)
    }

    fn stored(id: i64, body: &str) -> Value {
        let mut entry: Value = serde_json::from_str(body).unwrap();
        entry["id"] = id.into();
        entry["duration"] = 900.into();
        for (field, name) in NAMES {
            entry[field] = name.into();
        }
        entry
    }
}

struct World {
    _dir: tempfile::TempDir,
    server: Handle,
    clockodo: Arc<Mutex<Clockodo>>,
    store: Mutex<Store>,
    tracker: TimeTracker,
}

fn world() -> World {
    let clockodo = Arc::new(Mutex::new(Clockodo {
        user: 42,
        last_id: 899,
        ..Clockodo::default()
    }));
    let on = Arc::clone(&clockodo);
    let server = Http::serve_with(move |exchange| {
        let request = exchange.request();
        let raw = request.raw().to_owned();
        let mut line = raw.split_whitespace();
        let (method, target) = (line.next()?, line.next()?);
        let path = target.split('?').next()?;
        if method == "DELETE" && std::mem::take(&mut lock(&on).hold) {
            exchange.hold();
        }
        let (status, body) = lock(&on).answer(method, path, request.body())?;
        Some(Reply::new(status, body.to_string()).header("Content-Type", "application/json"))
    });
    let dir = tempfile::tempdir().unwrap();
    let store = Mutex::new(Store::open(&dir.path().join("tca.db")).unwrap());
    let keyring: Arc<CredentialStore> = mock::Store::new().unwrap();
    let base = Url::parse(&format!("{}api/", server.url())).unwrap();
    let tracker = TimeTracker::new(Some(keyring), base, "com.github.hrzlgnm.tca");
    tracker
        .connect(&store, "ada@example.org", "secret")
        .unwrap();
    World {
        _dir: dir,
        server,
        clockodo,
        store,
        tracker,
    }
}

fn choice() -> Choice {
    Choice {
        customer_id: 1,
        project_id: Some(10),
        subproject_id: None,
        service_id: 5,
        billable: true,
    }
}

/// `"09:15"` on the 14th.
fn at(time: &str) -> String {
    format!("2026-12-14T{time}:00Z")
}

impl World {
    fn book(&self, text: &str, start: &str, end: &str, covered: Vec<i64>) -> Booked {
        self.try_book(text, start, end, covered).unwrap()
    }

    fn try_book(
        &self,
        text: &str,
        start: &str,
        end: &str,
        covered: Vec<i64>,
    ) -> Result<Booked, contract::ApiError> {
        let booking = Booking {
            category: None,
            choice: choice(),
            start: at(start),
            end: at(end),
            text: text.into(),
            zone: "UTC".into(),
            covered,
        };
        tracking::book(&self.tracker, &self.store, &booking)
    }

    fn edit(&self, entry: &TimeEntryView, text: &str, start: &str, end: &str) -> Booked {
        self.edit_over(entry, text, (start, end), Vec::new())
    }

    fn edit_over(
        &self,
        entry: &TimeEntryView,
        text: &str,
        (start, end): (&str, &str),
        covered: Vec<i64>,
    ) -> Booked {
        let edit = EntryEdit {
            entry_id: entry.id,
            expected: TimeEntrySnapshot {
                id: entry.id,
                start: entry.start.clone(),
                end: entry.end.clone(),
                customer: entry.customer.clone(),
                project: entry.project.clone(),
                service: entry.service.clone(),
                text: entry.text.clone(),
                billable: entry.billable,
                customer_id: entry.customer_id,
                project_id: entry.project_id,
                subproject_id: entry.subproject_id,
                service_id: entry.service_id,
            },
            choice: choice(),
            start: at(start),
            end: at(end),
            text: text.into(),
            zone: "UTC".into(),
            covered,
        };
        tracking::update_time_entry(&self.tracker, &self.store, &edit).unwrap()
    }

    fn delete(&self, id: i64) {
        tracking::delete_time_entry(&self.tracker, &self.store, id, "UTC").unwrap();
    }

    /// Turns the next action as the app shell does.
    fn turn(&self, direction: Direction) -> UndoOutcome {
        let state = lock(&self.store).history().state();
        let next = match direction {
            Direction::Undo => state.undo,
            Direction::Redo => state.redo,
        }
        .expect("nothing to turn");
        let started = lock(&self.store).history().start(direction, next.id);
        let action = started.ok().unwrap();
        let outcome = match action.domain {
            Domain::Calendar => {
                undo::turn(&mut lock(&self.store), direction, action, "UTC")
                    .unwrap()
                    .outcome
            }
            Domain::Tracking => {
                tracking::undo::turn(&self.tracker, &self.store, direction, action, "UTC").unwrap()
            }
        };
        lock(&self.store).history().finish();
        outcome
    }

    fn undo(&self) {
        let outcome = self.turn(Direction::Undo);
        assert!(matches!(outcome, UndoOutcome::Done { .. }), "{outcome:?}");
    }

    fn redo(&self) {
        let outcome = self.turn(Direction::Redo);
        assert!(matches!(outcome, UndoOutcome::Done { .. }), "{outcome:?}");
    }

    fn refused(&self) -> Refusal {
        match self.turn(Direction::Undo) {
            UndoOutcome::Refused { reason, .. } => reason,
            other => panic!("{other:?}"),
        }
    }

    fn failed(&self, direction: Direction) -> Obstacle {
        match self.turn(direction) {
            UndoOutcome::Failed { obstacle, .. } => obstacle,
            other => panic!("{other:?}"),
        }
    }

    fn undoable(&self) -> Option<ActionKind> {
        let state = lock(&self.store).history().state();
        state.undo.map(|action| action.kind)
    }

    /// What Clockodo holds, by text and start, after checking that the lane
    /// shows the same.
    fn there(&self) -> Vec<String> {
        let mut there: Vec<String> = lock(&self.clockodo)
            .entries
            .values()
            .map(|entry| {
                format!(
                    "{} {}",
                    entry["text"].as_str().unwrap_or_default(),
                    &entry["time_since"].as_str().unwrap()[11..16]
                )
            })
            .collect();
        there.sort();
        assert_eq!(self.lane(), there, "the lane shows what Clockodo has");
        there
    }

    fn lane(&self) -> Vec<String> {
        let query = TimeTrackingRangeQuery {
            from_date: "2026-12-14".into(),
            to_date: "2026-12-20".into(),
            display_zone: "UTC".into(),
        };
        let range = tracking::views::get_time_tracking_range(&lock(&self.store), &query).unwrap();
        let mut lane: Vec<String> = range
            .time_entries
            .iter()
            .map(|entry| {
                format!(
                    "{} {}",
                    entry.text.as_deref().unwrap_or_default(),
                    &entry.start[11..16]
                )
            })
            .collect();
        lane.sort();
        lane
    }

    fn lose(&self, write: u32, fault: Fault, then_offline: bool) {
        let mut clockodo = lock(&self.clockodo);
        clockodo.fault = Some((write, fault));
        clockodo.then_offline = then_offline;
    }

    fn online(&self) {
        let mut clockodo = lock(&self.clockodo);
        clockodo.offline = false;
        clockodo.then_offline = false;
    }
}

#[test]
fn booking_editing_and_deleting_are_undone_and_redone_through_new_ids() {
    let world = world();
    let booked = world.book("Standup", "08:00", "08:15", vec![]);
    let edited = world.edit(&booked.entry, "Notes", "09:00", "09:15");
    world.delete(edited.entry.id);
    assert!(world.there().is_empty());

    // Every older action follows the id the entry comes back under.
    world.undo();
    assert_eq!(world.there(), ["Notes 09:00"]);
    world.undo();
    assert_eq!(world.there(), ["Standup 08:00"]);
    world.undo();
    assert!(world.there().is_empty());
    assert_eq!(world.undoable(), None);
    world.redo();
    assert_eq!(world.there(), ["Standup 08:00"]);
    world.undo();
    assert!(world.there().is_empty());
}

#[test]
fn each_write_is_undone_and_redone_in_turn() {
    let acts: [fn(&World, &TimeEntryView); 2] = [
        |world, entry| {
            world.edit(entry, "Notes", "09:00", "09:15");
        },
        |world, entry| world.delete(entry.id),
    ];
    for act in acts {
        let world = world();
        let booked = world.book("Standup", "08:00", "08:15", vec![]);
        act(&world, &booked.entry);
        let after = world.there();
        for _ in 0..3 {
            world.undo();
            assert_eq!(world.there(), ["Standup 08:00"]);
            world.redo();
            assert_eq!(world.there(), after);
        }
        world.undo();
        world.undo();
        assert!(world.there().is_empty());
    }
}

#[test]
fn a_lost_answer_is_checked_and_nothing_is_sent_twice() {
    let acts: [fn(&World, &TimeEntryView); 3] = [
        |_, _| {},
        |world, entry| {
            world.edit(entry, "Notes", "09:00", "09:15");
        },
        |world, entry| world.delete(entry.id),
    ];
    for (index, act) in acts.iter().enumerate() {
        for fault in [Fault::Lands, Fault::Vanishes] {
            for redo in [false, true] {
                let world = world();
                let booked = world.book("Standup", "08:00", "08:15", vec![]);
                act(&world, &booked.entry);
                let mut wanted = if index == 0 {
                    vec![]
                } else {
                    vec!["Standup 08:00".to_owned()]
                };
                let mut direction = Direction::Undo;
                if redo {
                    wanted = world.there();
                    world.undo();
                    direction = Direction::Redo;
                }
                world.lose(1, fault, true);
                let sent = lock(&world.clockodo).writes.len();
                assert_eq!(world.failed(direction), Obstacle::Unconfirmed);
                // Still out of reach: nothing is known, so nothing is sent.
                world.failed(direction);
                assert_eq!(lock(&world.clockodo).writes.len(), sent + 1);
                world.online();
                let outcome = world.turn(direction);
                assert!(matches!(outcome, UndoOutcome::Done { .. }), "{outcome:?}");
                assert_eq!(world.there(), wanted, "{index} {redo}");
                let again = usize::from(fault == Fault::Vanishes);
                assert_eq!(lock(&world.clockodo).writes.len(), sent + 1 + again);
            }
        }
    }
}

#[test]
fn a_booking_clockodo_lists_late_is_not_made_twice() {
    let world = world();
    let booked = world.book("Standup", "08:00", "08:15", vec![]);
    world.delete(booked.entry.id);
    lock(&world.clockodo).lists_late = true;
    world.lose(1, Fault::Lands, false);
    assert_eq!(world.failed(Direction::Undo), Obstacle::Unconfirmed);
    world.undo();
    assert_eq!(world.there(), ["Standup 08:00"]);
    assert_eq!(lock(&world.clockodo).entries.len(), 1);
}

#[test]
fn an_entry_like_it_on_other_work_is_not_taken_for_the_lost_booking() {
    for (field, other) in [("services_id", 6), ("subprojects_id", 7)] {
        let world = world();
        let booked = world.book("Standup", "08:00", "08:15", vec![]);
        let mut theirs = lock(&world.clockodo).entries[&900].clone();
        world.delete(booked.entry.id);
        world.lose(1, Fault::Vanishes, false);
        world.failed(Direction::Undo);
        let mut clockodo = lock(&world.clockodo);
        theirs["id"] = 990.into();
        theirs[field] = other.into();
        clockodo.entries.insert(990, theirs);
        drop(clockodo);
        world.undo();
        assert_eq!(lock(&world.clockodo).entries.len(), 2, "{field}");
    }
}

/// On a bill all the same, though tca can't show it any more.
#[test]
fn a_billed_entry_that_moved_or_became_a_lump_sum_is_not_booked_again() {
    for moved in [false, true] {
        let world = world();
        let booked = world.book("Standup", "08:00", "08:15", vec![]);
        let mut clockodo = lock(&world.clockodo);
        clockodo.moved = moved.then_some(900);
        let entry = clockodo.entries.get_mut(&900).unwrap();
        entry["billable"] = 2.into();
        if moved {
            entry["time_since"] = "2020-01-01T08:00:00Z".into();
            entry["time_until"] = "2020-01-01T08:15:00Z".into();
        } else {
            entry["duration"] = Value::Null;
        }
        drop(clockodo);
        world.delete(booked.entry.id);
        assert_eq!(world.refused(), Refusal::Billed, "moved: {moved}");
    }
}

/// Booked again it would be billed twice. What was deleted along with it
/// comes back.
#[test]
fn a_deleted_entry_that_was_billed_is_not_booked_again() {
    let world = world();
    let booked = world.book("Standup", "08:00", "08:15", vec![]);
    lock(&world.clockodo).entries.get_mut(&900).unwrap()["billable"] = 2.into();
    world.delete(booked.entry.id);
    assert_eq!(world.refused(), Refusal::Billed);

    let world = self::world();
    world.book("One", "08:15", "08:30", vec![]);
    world.book("Two", "08:30", "08:45", vec![]);
    lock(&world.clockodo).entries.get_mut(&900).unwrap()["billable"] = 2.into();
    world.book("Workshop", "08:00", "09:00", vec![900, 901]);
    let outcome = world.turn(Direction::Undo);
    assert!(
        matches!(
            outcome,
            UndoOutcome::Partly {
                turned: 2,
                kept: 1,
                reason: Some(Refusal::Billed),
                waiting: 0,
                ..
            }
        ),
        "{outcome:?}"
    );
    assert_eq!(world.there(), ["Two 08:30"]);
}

#[test]
fn an_entry_changed_or_deleted_elsewhere_refuses_the_undo() {
    let world = world();
    let booked = world.book("Standup", "08:00", "08:15", vec![]);
    world.edit(&booked.entry, "Notes", "09:00", "09:15");
    lock(&world.clockodo).entries.get_mut(&900).unwrap()["text"] = "Theirs".into();
    assert_eq!(world.refused(), Refusal::Changed);
    assert_eq!(world.undoable(), Some(ActionKind::BookEntry));
    lock(&world.clockodo).entries.clear();
    assert_eq!(world.refused(), Refusal::Gone);
    assert_eq!(world.undoable(), None);
}

/// Nothing of this Undo was sent, so it was not the Undo that changed it back.
#[test]
fn an_entry_already_changed_back_elsewhere_refuses_the_undo() {
    let world = world();
    let booked = world.book("Standup", "08:00", "08:15", vec![]);
    world.edit(&booked.entry, "Notes", "08:00", "08:15");
    lock(&world.clockodo).entries.get_mut(&900).unwrap()["text"] = "Standup".into();
    assert_eq!(world.refused(), Refusal::Changed);
}

/// Clockodo said no to the first try, so an entry like it that shows up
/// afterwards is somebody else's booking.
#[test]
fn an_entry_like_a_refused_booking_is_not_taken_for_it() {
    let world = world();
    let booked = world.book("Standup", "08:00", "08:15", vec![]);
    let mut theirs = lock(&world.clockodo).entries[&900].clone();
    world.delete(booked.entry.id);
    lock(&world.clockodo).refuse = Some(429);
    assert_eq!(world.failed(Direction::Undo), Obstacle::TrackerBusy);
    theirs["id"] = 990.into();
    lock(&world.clockodo).entries.insert(990, theirs);
    world.undo();
    assert_eq!(lock(&world.clockodo).entries.len(), 2);
}

#[test]
fn an_entry_moved_far_away_elsewhere_refuses_the_undo() {
    let world = world();
    world.book("Standup", "08:00", "08:15", vec![]);
    let mut clockodo = lock(&world.clockodo);
    clockodo.moved = Some(900);
    let entry = clockodo.entries.get_mut(&900).unwrap();
    entry["time_since"] = "2026-11-02T10:00:00Z".into();
    entry["time_until"] = "2026-11-02T10:15:00Z".into();
    drop(clockodo);
    assert_eq!(world.refused(), Refusal::Changed);
    assert!(lock(&world.clockodo).entries.contains_key(&900));
}

/// The lane may show an entry as it was before it moved in Clockodo.
#[test]
fn an_entry_moved_before_the_edit_lock_or_over_midnight_is_not_deleted() {
    for (since, until, seconds, far) in [
        ("2026-12-13T23:00:00Z", "2026-12-13T23:15:00Z", 900, false),
        ("2026-12-14T23:00:00Z", "2026-12-15T01:00:00Z", 7200, false),
        // Too far to be listed around where it was.
        ("2026-11-02T08:00:00Z", "2026-11-02T08:15:00Z", 900, true),
        ("2026-12-28T23:00:00Z", "2026-12-29T01:00:00Z", 7200, true),
    ] {
        let world = world();
        let booked = world.book("Standup", "08:00", "08:15", vec![]);
        let mut clockodo = lock(&world.clockodo);
        clockodo.edit_lock = Some("2026-12-14");
        clockodo.moved = far.then_some(900);
        let entry = clockodo.entries.get_mut(&900).unwrap();
        entry["time_since"] = since.into();
        entry["time_until"] = until.into();
        entry["duration"] = seconds.into();
        drop(clockodo);
        world.tracker.refresh_edit_lock(&world.store).unwrap();
        tracking::delete_time_entry(&world.tracker, &world.store, booked.entry.id, "UTC")
            .unwrap_err();
        assert_eq!(lock(&world.clockodo).entries.len(), 1, "{since}");
    }
}

/// One moved far away comes back where it was in Clockodo, not where the lane
/// had it.
#[test]
fn a_deleted_entry_that_had_moved_far_comes_back_where_it_was() {
    let world = world();
    let booked = world.book("Standup", "08:00", "08:15", vec![]);
    let mut clockodo = lock(&world.clockodo);
    clockodo.moved = Some(900);
    let entry = clockodo.entries.get_mut(&900).unwrap();
    entry["time_since"] = "2026-11-02T10:00:00Z".into();
    entry["time_until"] = "2026-11-02T10:15:00Z".into();
    drop(clockodo);
    world.delete(booked.entry.id);
    world.undo();
    let since = lock(&world.clockodo).entries[&901]["time_since"].clone();
    assert_eq!(since, "2026-11-02T10:00:00Z");
}

/// So does what else was changed there. Without a text it goes by the name of
/// its customer, which the answer for a single entry may leave out.
#[test]
fn a_deleted_entry_that_had_moved_far_comes_back_as_it_was_changed() {
    for text in [Value::from("Retro"), Value::Null] {
        let world = world();
        let booked = world.book("Standup", "08:00", "08:15", vec![]);
        let mut clockodo = lock(&world.clockodo);
        clockodo.moved = Some(900);
        let entry = clockodo.entries.get_mut(&900).unwrap();
        entry["time_since"] = "2026-11-02T10:00:00Z".into();
        entry["time_until"] = "2026-11-02T10:15:00Z".into();
        entry["text"] = text.clone();
        entry["services_id"] = 6.into();
        entry["billable"] = 0.into();
        entry["customers_name"] = Value::Null;
        drop(clockodo);
        world.delete(booked.entry.id);
        let title = lock(&world.store).history().state().undo.unwrap().title;
        assert_eq!(title, text.as_str().unwrap_or("Acme"));
        world.undo();
        let clockodo = lock(&world.clockodo);
        let back = &clockodo.entries[&901];
        assert_eq!(
            back["text"].as_str().unwrap_or_default(),
            text.as_str().unwrap_or_default()
        );
        assert_eq!(
            (&back["services_id"], &back["billable"]),
            (&6.into(), &0.into())
        );
    }
}

/// What became a lump sum, or a clock that runs, has no end: it goes unless
/// the edit lock holds it, and is never booked again as a span of work.
#[test]
fn a_lump_sum_is_deleted_for_good_but_not_before_the_edit_lock() {
    for (far, since, locked) in [
        (false, "2026-12-13T20:00:00Z", true),
        (true, "2026-11-02T08:00:00Z", true),
        (false, "2026-12-14T00:00:00Z", false),
        (true, "2026-12-28T00:00:00Z", false),
    ] {
        let world = world();
        let booked = world.book("Standup", "08:00", "08:15", vec![]);
        let mut clockodo = lock(&world.clockodo);
        clockodo.edit_lock = Some("2026-12-14");
        clockodo.moved = far.then_some(900);
        let entry = clockodo.entries.get_mut(&900).unwrap();
        entry["time_since"] = since.into();
        entry["time_until"] = Value::Null;
        entry["duration"] = Value::Null;
        drop(clockodo);
        world.tracker.refresh_edit_lock(&world.store).unwrap();
        let deleted =
            tracking::delete_time_entry(&world.tracker, &world.store, booked.entry.id, "UTC");
        if locked {
            deleted.unwrap_err();
            assert_eq!(lock(&world.clockodo).entries.len(), 1, "{since}");
        } else {
            assert_eq!(deleted.unwrap(), None, "{since}");
            assert_eq!(world.refused(), Refusal::Unsupported);
            assert!(lock(&world.clockodo).entries.is_empty());
        }
    }
}

#[test]
fn clockodos_rules_refuse_the_undo_for_good() {
    // On a bill.
    let world = world();
    world.book("Standup", "08:00", "08:15", vec![]);
    lock(&world.clockodo).entries.get_mut(&900).unwrap()["billable"] = 2.into();
    assert_eq!(world.refused(), Refusal::Billed);

    // Before the edit lock.
    let world = self::world();
    world.book("Standup", "08:00", "08:15", vec![]);
    lock(&world.clockodo).edit_lock = Some("2026-12-15");
    world.tracker.refresh_edit_lock(&world.store).unwrap();
    assert_eq!(world.refused(), Refusal::EditLocked);

    // Over more than a day.
    let world = self::world();
    let overnight = Booking {
        category: None,
        choice: choice(),
        start: at("22:00"),
        end: "2026-12-15T02:00:00Z".into(),
        text: "Release".into(),
        zone: "UTC".into(),
        covered: vec![],
    };
    tracking::book(&world.tracker, &world.store, &overnight).unwrap();
    assert_eq!(world.refused(), Refusal::MultiDay);

    // On an Absence made since.
    let world = self::world();
    let booked = world.book("Standup", "08:00", "08:15", vec![]);
    world.delete(booked.entry.id);
    lock(&world.clockodo).absences = vec![json!({
        "id": 60, "users_id": 42, "date_since": "2026-12-14", "date_until": "2026-12-14",
        "type": 1, "status": 1, "count_days": 1, "count_hours": null, "note": null,
        "sick_note": null, "public_note": null
    })];
    assert_eq!(world.refused(), Refusal::AbsenceBlocks);

    // Clockodo itself says no.
    let world = self::world();
    world.book("Standup", "08:00", "08:15", vec![]);
    lock(&world.clockodo).refuse = Some(403);
    assert_eq!(world.refused(), Refusal::TrackerRefused);
}

#[test]
fn no_network_or_another_login_is_told_apart() {
    let world = world();
    world.book("Standup", "08:00", "08:15", vec![]);
    lock(&world.clockodo).offline = true;
    assert_eq!(world.failed(Direction::Undo), Obstacle::TrackerUnreachable);
    assert_eq!(world.undoable(), Some(ActionKind::BookEntry));
    world.online();
    lock(&world.clockodo).refuse = Some(429);
    assert_eq!(world.failed(Direction::Undo), Obstacle::TrackerBusy);

    lock(&world.clockodo).user = 43;
    world
        .tracker
        .connect(&world.store, "bob@example.org", "other")
        .unwrap();
    assert_eq!(world.refused(), Refusal::OtherLogin);

    let world = self::world();
    world.book("Standup", "08:00", "08:15", vec![]);
    world.tracker.disconnect(&world.store).unwrap();
    assert_eq!(world.failed(Direction::Undo), Obstacle::TrackerNeedsLogin);
}

/// Two small entries and a booking over both.
fn covering(world: &World) -> Vec<String> {
    world.book("One", "08:15", "08:30", vec![]);
    world.book("Two", "08:30", "08:45", vec![]);
    let before = world.there();
    let booked = world.book("Workshop", "08:00", "09:00", vec![900, 901]);
    assert_eq!(booked.covered.unwrap().deleted, [900, 901]);
    assert_eq!(world.there(), ["Workshop 08:00"]);
    before
}

#[test]
fn a_save_with_covered_entries_is_one_action() {
    let world = world();
    let before = covering(&world);
    for _ in 0..2 {
        world.undo();
        assert_eq!(world.there(), before);
        world.redo();
        assert_eq!(world.there(), ["Workshop 08:00"]);
    }
    world.undo();
    // The covered ones have new ids by now.
    world.undo();
    world.undo();
    assert!(world.there().is_empty());

    let world = self::world();
    world.book("Small", "08:15", "08:30", vec![]);
    let long = world.book("Long", "09:00", "09:15", vec![]);
    world.edit_over(&long.entry, "Long", ("08:00", "09:15"), vec![900]);
    assert_eq!(world.there(), ["Long 08:00"]);
    world.undo();
    assert_eq!(world.there(), ["Long 09:00", "Small 08:15"]);
}

#[test]
fn only_what_did_not_come_back_is_tried_again() {
    for fault in [Fault::Lands, Fault::Vanishes] {
        for write in 2..=3 {
            let world = world();
            let before = covering(&world);
            world.lose(write, fault, true);
            let outcome = world.turn(Direction::Undo);
            assert!(
                matches!(outcome, UndoOutcome::Partly { kept: 0, waiting, .. } if waiting == 4 - write),
                "{outcome:?}"
            );
            world.online();
            world.undo();
            assert_eq!(world.there(), before);
            world.redo();
            assert_eq!(world.there(), ["Workshop 08:00"]);
        }
    }
}

#[test]
fn a_changed_booking_stays_and_the_covered_entries_come_back() {
    let world = world();
    covering(&world);
    lock(&world.clockodo).entries.get_mut(&902).unwrap()["billable"] = 0.into();
    let outcome = world.turn(Direction::Undo);
    assert!(
        matches!(
            outcome,
            UndoOutcome::Partly {
                turned: 2,
                kept: 1,
                reason: Some(Refusal::Changed),
                waiting: 0,
                ..
            }
        ),
        "{outcome:?}"
    );
    assert_eq!(world.there().len(), 3);
}

/// The booking is there again, so whatever else it covers has to go.
#[test]
fn redo_keeps_only_the_covered_entry_that_changed() {
    let world = world();
    covering(&world);
    world.undo();
    let mut clockodo = lock(&world.clockodo);
    let one = clockodo
        .entries
        .values_mut()
        .find(|entry| entry["text"] == "One")
        .unwrap();
    one["billable"] = 0.into();
    drop(clockodo);
    let outcome = world.turn(Direction::Redo);
    assert!(
        matches!(
            outcome,
            UndoOutcome::Partly {
                turned: 2,
                kept: 1,
                reason: Some(Refusal::Changed),
                waiting: 0,
                ..
            }
        ),
        "{outcome:?}"
    );
    assert_eq!(world.there(), ["One 08:15", "Workshop 08:00"]);
}

#[test]
fn redo_deletes_no_covered_entry_unless_the_booking_is_there_again() {
    let world = world();
    let before = covering(&world);
    world.undo();
    lock(&world.clockodo).refuse = Some(403);
    let outcome = world.turn(Direction::Redo);
    assert!(
        matches!(
            outcome,
            UndoOutcome::Refused {
                reason: Refusal::TrackerRefused,
                ..
            }
        ),
        "{outcome:?}"
    );
    assert_eq!(world.there(), before);
}

#[test]
fn a_covered_entry_that_could_not_be_deleted_stops_the_save_there() {
    let world = world();
    world.book("One", "08:15", "08:30", vec![]);
    world.book("Two", "08:30", "08:45", vec![]);
    // The second covered entry's DELETE: its fate stays unknown.
    world.lose(3, Fault::Lands, true);
    let booked = world.book("Workshop", "08:00", "09:00", vec![900, 901]);
    let covered = booked.covered.unwrap();
    assert_eq!(covered.deleted, [900]);
    assert_eq!(covered.failure.unwrap().entry_id, 901);
    // The toast offers no Undo: it would name the older action.
    assert_eq!(booked.undo, None);
    world.online();
    // That one is explained, and then the rest is undone.
    assert_eq!(world.undoable(), Some(ActionKind::DeleteEntry));
    assert_eq!(world.refused(), Refusal::Unsupported);
    world.undo();
    let texts: Vec<Value> = lock(&world.clockodo)
        .entries
        .values()
        .map(|entry| entry["text"].clone())
        .collect();
    assert_eq!(texts, ["One"]);
}

#[test]
fn an_absence_and_an_unknown_result_cannot_be_undone() {
    let world = world();
    world.book("Standup", "08:00", "08:15", vec![]);
    world.lose(1, Fault::Lands, true);
    let err = world
        .try_book("Review", "09:00", "09:15", vec![])
        .unwrap_err();
    assert_eq!(err.kind, contract::ErrorKind::BookingUncertain);
    world.online();
    assert_eq!(world.undoable(), Some(ActionKind::BookEntry));
    assert_eq!(world.refused(), Refusal::Unsupported);
    // A booking that was refused is no action.
    lock(&world.clockodo).refuse = Some(403);
    world
        .try_book("Review", "09:00", "09:15", vec![])
        .unwrap_err();
    world.undo();
    assert_eq!(world.undoable(), None);
    assert_eq!(lock(&world.clockodo).entries.len(), 1);
}

#[test]
fn an_event_edit_and_a_time_entry_edit_are_undone_in_reverse_order() {
    let world = world();
    let cal = {
        let store = lock(&world.store);
        let account = store
            .add_account(&NewAccount {
                base_url: "https://dav.example.org/".into(),
                username: "me@example.org".into(),
                email_address: "Work".into(),
            })
            .unwrap();
        let cal = store.add_calendar(account, "/cal/", "Work").unwrap();
        store
            .record_server_copy(
                cal,
                "/cal/a.ics",
                Some("\"1\""),
                b"BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//tca//tests//EN\r\n\
                  BEGIN:VEVENT\r\nUID:a@tca\r\nDTSTAMP:20261201T000000Z\r\n\
                  DTSTART:20261214T080000Z\r\nDTEND:20261214T081500Z\r\n\
                  SUMMARY:Standup\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n",
            )
            .unwrap();
        cal
    };
    let booked = world.book("Standup", "08:00", "08:15", vec![]);
    let id = OccurrenceId {
        calendar_id: cal.raw(),
        uid: "a@tca".into(),
        recurrence_id: None,
    };
    let fields = EventFields {
        title: Some("Retro".into()),
        ..EventFields::default()
    };
    contract::update_event(&mut lock(&world.store), &id, &fields, Scope::All, "UTC").unwrap();
    world.edit(&booked.entry, "Notes", "08:00", "08:15");
    let title = || {
        let store = lock(&world.store);
        let local = store.local_event(cal, "a@tca").unwrap().unwrap();
        local.event.summary().unwrap_or_default().to_owned()
    };
    world.undo();
    assert_eq!(
        (world.there(), title()),
        (vec!["Standup 08:00".into()], "Retro".into())
    );
    world.undo();
    assert_eq!(title(), "Standup");
    world.undo();
    assert!(world.there().is_empty());
}

#[test]
fn undo_books_a_deleted_entry_again_as_clockodo_last_had_it() {
    let world = world();
    let booked = world.book("Standup", "08:00", "08:15", vec![]);
    lock(&world.clockodo).entries.get_mut(&900).unwrap()["text"] = "Theirs".into();
    world.delete(booked.entry.id);
    world.undo();
    assert_eq!(world.there(), ["Theirs 08:00"]);
}

#[test]
fn booking_an_absence_is_explained() {
    let world = world();
    world.book("Standup", "08:00", "08:15", vec![]);
    let absence: AbsenceBooking = serde_json::from_value(json!({
        "startDate": "2026-12-28", "absenceType": 1, "halfDay": false, "sickNote": false,
        "note": "", "publicNote": ""
    }))
    .unwrap();
    tracking::book_absence(&world.tracker, &world.store, &absence).unwrap();
    assert_eq!(world.undoable(), Some(ActionKind::BookAbsence));
    assert_eq!(world.refused(), Refusal::Unsupported);
    world.undo();
}

#[test]
fn a_booking_that_stays_is_told_even_if_clockodo_drops_out() {
    let world = world();
    covering(&world);
    lock(&world.clockodo).entries.get_mut(&902).unwrap()["text"] = "Theirs".into();
    world.lose(1, Fault::Vanishes, true);
    let outcome = world.turn(Direction::Undo);
    assert!(
        matches!(
            outcome,
            UndoOutcome::Partly {
                turned: 0,
                kept: 1,
                reason: Some(Refusal::Changed),
                waiting: 2,
                ..
            }
        ),
        "{outcome:?}"
    );
}

#[test]
fn an_unconfirmed_delete_is_no_action_of_the_login_connected_since() {
    let world = world();
    let booked = world.book("Standup", "08:00", "08:15", vec![]);
    lock(&world.clockodo).hold = true;
    world.lose(1, Fault::Lands, true);
    std::thread::scope(|scope| {
        let delete = scope.spawn(|| {
            tracking::delete_time_entry(&world.tracker, &world.store, booked.entry.id, "UTC")
        });
        world.server.arrival();
        lock(&world.clockodo).user = 43;
        world.tracker.disconnect(&world.store).unwrap();
        world
            .tracker
            .connect(&world.store, "bob@example.org", "other")
            .unwrap();
        world.server.release();
        let err = delete.join().unwrap().unwrap_err();
        assert_eq!(err.kind, contract::ErrorKind::BookingUncertain);
    });
    assert_ne!(world.undoable(), Some(ActionKind::DeleteEntry));
}
