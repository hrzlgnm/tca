// Copyright 2026 hrzlgnm
// SPDX-License-Identifier: MIT

//! Undo of Event actions (#677, ADR 0026), through the contract and the
//! push: what the user sees, and what the server ends up with. The server
//! is an in-memory CalDAV fake that can lose its answers.

use std::{
    collections::BTreeMap,
    path::PathBuf,
    sync::{
        Arc, Mutex,
        atomic::{AtomicU32, Ordering},
    },
};

use jiff::{Timestamp, tz::TimeZone};
use tca_core::{
    contract::{self, EventFields, NewEvent, OccurrenceId, Scope},
    history::{ActionKind, Direction, Obstacle, Refusal, UndoOutcome},
    mutex::lock,
    store::{AccountId, CalendarId, ChangeState, NewAccount, Store},
    sync::{Credentials, PushReport, Sync},
    undo::{self, UndoResult},
};

mod support;

use support::{Handle, Http, Reply, dav, radicale};

const HOME: &str = "/cal/";

/// What becomes of the next write.
#[derive(Clone, Copy, PartialEq)]
enum Fault {
    /// Done, but the answer never arrives, nor any answer after it until
    /// the server is back.
    LostAfter,
    /// Never done, and no answer.
    LostBefore,
}

#[derive(Default)]
struct Shelf {
    events: Mutex<BTreeMap<String, (u32, String)>>,
    fault: Mutex<Option<Fault>>,
    down: Mutex<bool>,
    hold_writes: Mutex<bool>,
    /// Another client's edit, from and to, right behind the next PUT.
    behind_put: Mutex<Option<(String, String)>>,
    /// Whether a GET names no ETag.
    no_etags: Mutex<bool>,
    /// Whether a PUT finds its UID taken, by nothing a search shows.
    uid_taken: Mutex<bool>,
    /// Whether every PUT is answered with 412.
    always_stale: Mutex<bool>,
    version: AtomicU32,
}

impl Shelf {
    fn put(&self, path: &str, raw: &str) -> u32 {
        let version = self.version.fetch_add(1, Ordering::SeqCst) + 1;
        lock(&self.events).insert(path.into(), (version, raw.into()));
        version
    }

    fn holder_of(&self, raw: &str) -> Option<String> {
        let uid = raw.lines().find(|line| line.starts_with("UID:"))?;
        lock(&self.events)
            .iter()
            .find(|(_, (_, held))| held.lines().any(|line| line == uid))
            .map(|(path, _)| path.clone())
    }
}

struct World {
    sync: Sync,
    server: Handle,
    shelf: Arc<Shelf>,
    dir: tempfile::TempDir,
    store: Mutex<Store>,
    account: AccountId,
    cal: CalendarId,
    clock: AtomicU32,
}

fn world() -> World {
    let shelf = Arc::new(Shelf::default());
    let on = Arc::clone(&shelf);
    let server = Http::serve_with(move |exchange| {
        let request = exchange.request();
        let path = request.path().to_owned();
        let writes = matches!(request.method(), "PUT" | "DELETE");
        if *lock(&on.down) {
            return None;
        }
        if writes && *lock(&on.hold_writes) {
            exchange.hold();
        }
        let fault = if writes { lock(&on.fault).take() } else { None };
        if fault.is_some() {
            *lock(&on.down) = true;
        }
        if fault == Some(Fault::LostBefore) {
            return None;
        }
        let held = lock(&on.events).get(&path).cloned();
        let reply = match request.method() {
            "GET" => match held {
                Some((_, raw)) if *lock(&on.no_etags) => Reply::ics(raw),
                Some((etag, raw)) => Reply::ics(raw).header("ETag", format!("\"{etag}\"")),
                None => Reply::new(404, ""),
            },
            "PUT" => {
                let matched = request.header("If-Match").map(str::to_owned);
                let stale = match (&held, matched) {
                    (Some((etag, _)), Some(sent)) => sent != format!("\"{etag}\""),
                    (Some(_), None) | (None, Some(_)) => true,
                    (None, None) => false,
                };
                if stale || *lock(&on.always_stale) {
                    Reply::new(412, "")
                } else if *lock(&on.uid_taken)
                    || on
                        .holder_of(request.body())
                        .is_some_and(|holder| holder != path)
                {
                    Reply::new(409, "")
                } else {
                    let etag = on.put(&path, request.body());
                    if let Some((from, to)) = lock(&on.behind_put).take() {
                        on.put(&path, &request.body().replace(&from, &to));
                    }
                    Reply::new(201, "").header("ETag", format!("\"{etag}\""))
                }
            }
            "DELETE" => {
                let gone = lock(&on.events).remove(&path).is_some();
                Reply::new(if gone { 204 } else { 404 }, "")
            }
            "REPORT" => {
                let events = lock(&on.events).clone();
                let query = request.body().contains("calendar-query");
                let listed: Vec<(String, String)> = events
                    .iter()
                    .filter(|(_, (_, raw))| {
                        !query
                            || raw
                                .lines()
                                .filter_map(|line| line.strip_prefix("UID:"))
                                .any(|uid| request.body().contains(&format!(">{uid}<")))
                    })
                    .map(|(path, (etag, _))| (path.clone(), etag.to_string()))
                    .collect();
                let listed: Vec<(&str, &str)> = listed
                    .iter()
                    .map(|(path, etag)| (path.as_str(), etag.as_str()))
                    .collect();
                Reply::new(207, dav::sync_report("token", &listed, &[]))
                    .header("Content-Type", "application/xml")
            }
            "PROPFIND" => {
                let ctag = on.version.load(Ordering::SeqCst).to_string();
                let body = dav::multistatus(&dav::collection(HOME, "Work", &ctag));
                Reply::new(207, body).header("Content-Type", "application/xml")
            }
            _ => {
                exchange.unscripted();
                Reply::new(500, "")
            }
        };
        if fault == Some(Fault::LostAfter) {
            return None;
        }
        Some(reply)
    });
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(&dir.path().join("tca.db")).unwrap();
    let account = store
        .add_account(&NewAccount {
            base_url: server.url(),
            username: "me".into(),
            email_address: "me@example.com".into(),
        })
        .unwrap();
    let cal = store.add_calendar(account, HOME, "Work").unwrap();
    World {
        sync: Sync::new(),
        server,
        shelf,
        dir,
        store: Mutex::new(store),
        account,
        cal,
        clock: AtomicU32::new(0),
    }
}

fn vevent(uid: &str, lines: &str) -> String {
    format!(
        "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//tca//tests//EN\r\n\
         BEGIN:VEVENT\r\nUID:{uid}\r\nDTSTAMP:20261201T000000Z\r\n\
         DTSTART:20261214T090000Z\r\nDTEND:20261214T100000Z\r\n\
         {lines}END:VEVENT\r\nEND:VCALENDAR\r\n"
    )
}

/// The Event every test but the create ones starts from.
const PLAIN: &str = "SUMMARY:Standup\r\nLOCATION:Room 1\r\nX-KEEP;X-P=1:yes\r\n";

impl World {
    fn creds(&self) -> Credentials {
        Credentials {
            account: self.account,
            base_url: self.server.url(),
            username: "me".into(),
            password: "secret".into(),
        }
    }

    /// Later than every back-off so far.
    fn now(&self) -> Timestamp {
        let days = i64::from(self.clock.fetch_add(1, Ordering::SeqCst));
        Timestamp::from_second(1_797_000_000 + days * 86_400).unwrap()
    }

    fn push(&self) -> PushReport {
        self.sync
            .push_pending(&self.store, &self.creds(), self.now())
            .unwrap()
    }

    fn sync(&self) {
        let report = self
            .sync
            .sync_account(&self.store, &self.creds(), self.now(), false)
            .unwrap();
        for calendar in report {
            assert_eq!(calendar.failed, None);
        }
    }

    /// An Event the server and tca both have.
    fn seed(&self, uid: &str) -> OccurrenceId {
        let raw = vevent(uid, PLAIN);
        let path = format!("{HOME}{uid}.ics");
        let etag = self.shelf.put(&path, &raw);
        lock(&self.store)
            .record_server_copy(
                self.cal,
                &path,
                Some(&format!("\"{etag}\"")),
                raw.as_bytes(),
            )
            .unwrap();
        self.id(uid)
    }

    fn id(&self, uid: &str) -> OccurrenceId {
        OccurrenceId {
            calendar_id: self.cal.raw(),
            uid: uid.into(),
            recurrence_id: None,
        }
    }

    fn edit(&self, id: &OccurrenceId, fields: EventFields) {
        contract::update_event(&mut lock(&self.store), id, &fields, Scope::All, "UTC").unwrap();
    }

    fn retitle(&self, id: &OccurrenceId, title: &str) {
        self.edit(
            id,
            EventFields {
                title: Some(title.into()),
                ..EventFields::default()
            },
        );
    }

    fn delete(&self, id: &OccurrenceId) {
        contract::delete_event(&mut lock(&self.store), id, Scope::All, "UTC").unwrap();
    }

    fn create(&self, title: &str) -> OccurrenceId {
        let new = NewEvent {
            calendar_id: self.cal.raw(),
            title: title.into(),
            location: None,
            description: None,
            categories: None,
            class: None,
            transparency: None,
            all_day: false,
            start: "2026-12-14T09:00".into(),
            end: "2026-12-14T10:00".into(),
            reminders: None,
            recurrence: None,
            attendees: Vec::new(),
        };
        let made = contract::create_event(&mut lock(&self.store), &new, "UTC").unwrap();
        made.upserted[0].id.clone()
    }

    fn turn(&self, direction: Direction) -> UndoResult {
        let mut store = lock(&self.store);
        let state = store.history().state();
        let next = match direction {
            Direction::Undo => state.undo,
            Direction::Redo => state.redo,
        };
        let id = next.expect("something to turn").id;
        let action = store.history().take(direction, id).unwrap();
        undo::turn(&mut store, direction, action, "UTC").unwrap()
    }

    fn try_undo(&self) -> UndoResult {
        self.turn(Direction::Undo)
    }

    fn undo(&self) {
        self.done(Direction::Undo);
    }

    fn redo(&self) {
        self.done(Direction::Redo);
    }

    fn done(&self, direction: Direction) {
        let turned = self.turn(direction);
        assert!(
            matches!(turned.outcome, UndoOutcome::Done { .. }),
            "{turned:?}"
        );
        assert!(turned.changed.is_some());
    }

    fn refused(&self) -> Refusal {
        match self.try_undo().outcome {
            UndoOutcome::Refused { reason, .. } => reason,
            other => panic!("expected a refusal, got {other:?}"),
        }
    }

    fn undoable(&self) -> Option<ActionKind> {
        lock(&self.store).history().state().undo.map(|a| a.kind)
    }

    /// Titles in the week, as the user sees them.
    fn shown(&self) -> Vec<String> {
        let window = "2026-12-01T00:00:00Z".parse::<Timestamp>().unwrap()
            .."2027-03-01T00:00:00Z".parse::<Timestamp>().unwrap();
        lock(&self.store)
            .occurrences(window, &TimeZone::UTC)
            .unwrap()
            .into_iter()
            .map(|stored| stored.occurrence.summary)
            .collect()
    }

    fn on_server(&self) -> Vec<String> {
        lock(&self.shelf.events)
            .values()
            .map(|(_, raw)| raw.clone())
            .collect()
    }

    /// Another client's edit.
    fn elsewhere(&self, from: &str, to: &str) {
        let (path, raw) = {
            let events = lock(&self.shelf.events);
            let (path, (_, raw)) = events.iter().next().unwrap();
            (path.clone(), raw.clone())
        };
        assert!(raw.contains(from), "{raw}");
        self.shelf.put(&path, &raw.replace(from, to));
    }

    /// Makes the store refuse `what`, as a full disk would, until the answer
    /// is called.
    fn broken(&self, what: &str) -> impl FnOnce() + use<> {
        let path = self.dir.path().join("tca.db");
        let run = move |sql: &str| {
            rusqlite::Connection::open(&path)
                .unwrap()
                .execute_batch(sql)
                .unwrap();
        };
        run(&format!(
            "CREATE TRIGGER broken BEFORE {what} BEGIN SELECT RAISE(ABORT, 'broken'); END"
        ));
        move || run("DROP TRIGGER broken")
    }

    fn lose_next(&self, fault: Fault) {
        *lock(&self.shelf.fault) = Some(fault);
    }

    fn back_up(&self) {
        *lock(&self.shelf.down) = false;
    }

    fn conflicts(&self) -> Vec<String> {
        lock(&self.store)
            .pending_changes()
            .unwrap()
            .into_iter()
            .filter_map(|change| match change.state {
                ChangeState::Conflict(reason) => Some(reason),
                _ => None,
            })
            .collect()
    }

    fn settled(&self) {
        let waiting = lock(&self.store).pending_changes().unwrap();
        assert!(waiting.is_empty(), "{waiting:?}");
    }

    /// tca quits and starts again.
    fn restarted(self) -> World {
        let path: PathBuf = self.dir.path().join("tca.db");
        let World {
            sync,
            server,
            shelf,
            dir,
            store,
            account,
            cal,
            clock,
        } = self;
        drop(store);
        World {
            sync,
            server,
            shelf,
            store: Mutex::new(Store::open(&path).unwrap()),
            dir,
            account,
            cal,
            clock,
        }
    }
}

/// The user-visible fields: every line but the ones a write maintains.
fn content(raw: &str) -> Vec<String> {
    let mut lines: Vec<String> = raw
        .lines()
        .filter(|line| {
            !["DTSTAMP", "LAST-MODIFIED", "SEQUENCE", "PRODID", "CREATED"]
                .iter()
                .any(|name| line.starts_with(name))
        })
        .map(str::to_owned)
        .collect();
    lines.sort();
    lines
}

fn assert_original(world: &World, uid: &str) {
    let server = world.on_server();
    assert_eq!(server.len(), 1, "{server:?}");
    assert_eq!(content(&server[0]), content(&vevent(uid, PLAIN)));
}

fn moved() -> EventFields {
    EventFields {
        title: Some("Review".into()),
        location: Some(String::new()),
        start: Some("2026-12-15T13:00".into()),
        end: Some("2026-12-15T14:30".into()),
        ..EventFields::default()
    }
}

#[test]
fn an_unsent_change_is_withdrawn_and_nothing_reaches_the_server() {
    let world = world();
    let id = world.seed("a@tca");
    world.edit(&id, moved());
    world.undo();
    world.settled();
    world.delete(&id);
    world.undo();
    world.settled();
    assert_eq!(world.shown(), ["Standup"]);
    world.create("New");
    world.undo();
    world.settled();
    assert_eq!(world.shown(), ["Standup"]);
    assert_eq!(world.undoable(), None);
    assert_original(&world, "a@tca");
}

#[test]
fn an_accepted_edit_is_undone_on_the_server() {
    let world = world();
    let id = world.seed("a@tca");
    world.edit(&id, moved());
    world.push();
    world.undo();
    assert_eq!(world.shown(), ["Standup"]);
    world.push();
    world.settled();
    assert_original(&world, "a@tca");
}

#[test]
fn an_accepted_delete_comes_back_under_its_uid_at_a_new_address() {
    let world = world();
    let id = world.seed("a@tca");
    world.delete(&id);
    world.push();
    assert!(world.on_server().is_empty());
    world.undo();
    assert_eq!(world.shown(), ["Standup"]);
    world.push();
    world.settled();
    assert_original(&world, "a@tca");
    assert!(!lock(&world.shelf.events).contains_key("/cal/a@tca.ics"));
}

#[test]
fn an_accepted_create_is_deleted_again() {
    let world = world();
    world.create("New");
    world.push();
    assert_eq!(world.on_server().len(), 1);
    world.undo();
    assert!(world.shown().is_empty());
    world.push();
    world.settled();
    assert!(world.on_server().is_empty());
}

#[test]
fn undo_lands_behind_a_change_whose_answer_was_lost() {
    for fault in [Fault::LostAfter, Fault::LostBefore] {
        let world = world();
        let id = world.seed("a@tca");

        world.edit(&id, moved());
        world.lose_next(fault);
        world.push();
        world.undo();
        assert_eq!(world.shown(), ["Standup"]);
        world.back_up();
        world.push();
        world.push();
        world.settled();
        assert_original(&world, "a@tca");

        world.delete(&id);
        world.lose_next(fault);
        world.push();
        world.undo();
        assert_eq!(world.shown(), ["Standup"]);
        world.back_up();
        world.push();
        world.push();
        world.settled();
        assert_original(&world, "a@tca");

        world.create("New");
        world.lose_next(fault);
        world.push();
        world.undo();
        assert_eq!(world.shown(), ["Standup"]);
        world.back_up();
        world.push();
        world.push();
        world.settled();
        assert_original(&world, "a@tca");
    }
}

#[test]
fn an_undo_whose_own_answer_was_lost_lands_once() {
    for fault in [Fault::LostAfter, Fault::LostBefore] {
        let world = world();
        let id = world.seed("a@tca");
        world.edit(&id, moved());
        world.push();
        world.undo();
        world.lose_next(fault);
        world.push();
        world.back_up();
        world.push();
        world.settled();
        assert_original(&world, "a@tca");

        world.delete(&id);
        world.push();
        world.undo();
        world.lose_next(fault);
        world.push();
        world.back_up();
        world.push();
        world.settled();
        assert_original(&world, "a@tca");
    }
}

/// Another client put the Event back elsewhere before the Undo's Create
/// landed, and the user deleted it again: it stays hidden, whatever comes of
/// that Delete.
#[test]
fn a_restored_event_deleted_again_stays_hidden_when_found_elsewhere() {
    let world = world();
    let id = world.seed("a@tca");
    world.delete(&id);
    world.push();
    world.undo();
    world.lose_next(Fault::LostBefore);
    world.push();
    world.back_up();
    world.shelf.put("/cal/other.ics", &vevent("a@tca", PLAIN));
    world.delete(&world.id("a@tca"));
    world.push();
    assert_eq!(lock(&world.store).pending_changes().unwrap().len(), 1);
    assert!(world.shown().is_empty(), "{:?}", world.shown());
}

/// The server took none of it, so the user can let it go.
#[test]
fn a_restored_event_whose_uid_is_taken_can_be_discarded() {
    let world = world();
    let id = world.seed("a@tca");
    world.delete(&id);
    world.push();
    world.undo();
    world
        .shelf
        .put("/cal/other.ics", &vevent("a@tca", "SUMMARY:Theirs\r\n"));
    world.push();
    assert_eq!(world.conflicts(), ["rejected-409"]);
    let mut store = lock(&world.store);
    let change = store.pending_changes().unwrap().remove(0);
    tca_core::pending::discard_change(&mut store, change.id).unwrap();
}

/// Nothing is left to write, so nothing needs an ETag to guard it.
#[test]
fn an_undo_that_landed_is_done_without_an_etag() {
    let world = world();
    let id = world.seed("a@tca");
    world.edit(&id, moved());
    world.push();
    world.undo();
    world.lose_next(Fault::LostAfter);
    world.push();
    world.back_up();
    *lock(&world.shelf.no_etags) = true;
    world.push();
    world.settled();
}

#[test]
fn undo_while_the_push_is_in_flight_lands_after_it() {
    let world = world();
    let id = world.seed("a@tca");
    for deleted in [false, true] {
        if deleted {
            world.delete(&id);
        } else {
            world.edit(&id, moved());
        }
        *lock(&world.shelf.hold_writes) = true;
        std::thread::scope(|scope| {
            let push = scope.spawn(|| world.push());
            world.server.arrival();
            world.undo();
            assert_eq!(world.shown(), ["Standup"]);
            *lock(&world.shelf.hold_writes) = false;
            world.server.release();
            push.join().unwrap();
        });
        world.push();
        world.settled();
        assert_original(&world, "a@tca");
    }
}

#[test]
fn an_undo_made_offline_lands_after_a_restart_and_the_history_is_gone() {
    let world = world();
    let id = world.seed("a@tca");
    world.edit(&id, moved());
    world.push();
    world.undo();
    let world = world.restarted();
    assert_eq!(world.undoable(), None);
    assert_eq!(world.shown(), ["Standup"]);
    world.push();
    world.settled();
    assert_original(&world, "a@tca");
}

#[test]
fn a_newer_value_known_here_refuses_the_whole_undo() {
    let world = world();
    let id = world.seed("a@tca");
    world.edit(&id, moved());
    world.push();
    world.elsewhere("SUMMARY:Review", "SUMMARY:Theirs");
    world.sync();
    assert_eq!(world.refused(), Refusal::Changed);
    assert_eq!(world.undoable(), None);
    world.settled();
    assert!(world.on_server()[0].contains("SUMMARY:Theirs"));
    assert!(world.on_server()[0].contains("DTSTART:20261215T130000Z"));
}

#[test]
fn a_newer_value_found_by_the_push_is_a_conflict() {
    let world = world();
    let id = world.seed("a@tca");
    world.edit(&id, moved());
    world.push();
    world.elsewhere("SUMMARY:Review", "SUMMARY:Theirs");
    world.undo();
    world.push();
    assert_eq!(world.conflicts(), ["undo-clash"]);
    assert!(world.on_server()[0].contains("SUMMARY:Theirs"));

    let change = lock(&world.store).pending_changes().unwrap()[0].id.raw();
    // Applying it again checks again.
    contract::retry_pending_change(&lock(&world.store), change).unwrap();
    world.push();
    assert_eq!(world.conflicts(), ["undo-clash"]);
    contract::discard_pending_change(&mut lock(&world.store), change).unwrap();
    assert_eq!(world.shown(), ["Theirs"]);
}

#[test]
fn a_created_event_changed_elsewhere_is_not_deleted() {
    let world = world();
    world.create("New");
    world.push();
    world.elsewhere("SUMMARY:New", "SUMMARY:Theirs");
    world.undo();
    world.push();
    assert_eq!(world.conflicts(), ["undo-clash"]);
    assert!(world.on_server()[0].contains("SUMMARY:Theirs"));
}

#[test]
fn a_change_to_another_field_survives_undo() {
    let world = world();
    let id = world.seed("a@tca");
    world.retitle(&id, "Review");
    world.push();
    world.elsewhere("LOCATION:Room 1", "LOCATION:Room 2");
    world.undo();
    world.push();
    world.settled();
    let server = &world.on_server()[0];
    assert!(server.contains("SUMMARY:Standup"), "{server}");
    assert!(server.contains("LOCATION:Room 2"), "{server}");
}

/// tca showed "Standup", the server already had "Unseen".
fn overwriting_an_unseen_title() -> World {
    let world = world();
    let id = world.seed("a@tca");
    world.elsewhere("SUMMARY:Standup", "SUMMARY:Unseen");
    world.retitle(&id, "Mine");
    world
}

fn assert_unseen_is_back(world: &World) {
    world.push();
    world.push();
    world.settled();
    assert_eq!(world.shown(), ["Unseen"]);
    assert!(world.on_server()[0].contains("SUMMARY:Unseen"));
}

#[test]
fn undo_restores_the_server_value_the_edit_overwrote() {
    let world = overwriting_an_unseen_title();
    world.push();
    world.undo();
    assert_eq!(world.shown(), ["Unseen"]);
    assert_unseen_is_back(&world);

    for fault in [Fault::LostAfter, Fault::LostBefore] {
        let world = overwriting_an_unseen_title();
        world.lose_next(fault);
        world.push();
        world.undo();
        world.back_up();
        assert_unseen_is_back(&world);

        let world = overwriting_an_unseen_title();
        world.lose_next(fault);
        world.push();
        world.undo();
        world.back_up();
        assert_unseen_is_back(&world.restarted());
    }

    let world = overwriting_an_unseen_title();
    *lock(&world.shelf.hold_writes) = true;
    std::thread::scope(|scope| {
        let push = scope.spawn(|| world.push());
        world.server.arrival();
        world.undo();
        *lock(&world.shelf.hold_writes) = false;
        world.server.release();
        push.join().unwrap();
    });
    assert_unseen_is_back(&world);
}

/// The first attempt never landed and the next one was refused, so the title
/// another client then sets is theirs, even when it is the one tca wanted.
#[test]
fn undo_leaves_a_matching_edit_made_after_a_refused_retry() {
    let unanswered = || {
        let world = world();
        let id = world.seed("a@tca");
        world.retitle(&id, "Mine");
        world.lose_next(Fault::LostBefore);
        world.push();
        world.back_up();
        world.elsewhere("SUMMARY:Standup", "SUMMARY:Theirs");
        world
    };
    let assert_kept = |world: &World| {
        world.push();
        world.settled();
        world.try_undo();
        world.push();
        world.settled();
        let server = &world.on_server()[0];
        assert!(server.contains("SUMMARY:Mine"), "{server}");
    };

    // Refused until the sync gives up; they set it before the next one.
    let world = unanswered();
    *lock(&world.shelf.always_stale) = true;
    world.push();
    *lock(&world.shelf.always_stale) = false;
    world.elsewhere("SUMMARY:Theirs", "SUMMARY:Mine");
    assert_kept(&world);

    // They set it while the retry is on its way.
    let world = unanswered();
    *lock(&world.shelf.hold_writes) = true;
    std::thread::scope(|scope| {
        let push = scope.spawn(|| world.push());
        world.server.arrival();
        world.elsewhere("SUMMARY:Theirs", "SUMMARY:Mine");
        *lock(&world.shelf.hold_writes) = false;
        world.server.release();
        push.join().unwrap();
    });
    assert_kept(&world);
}

/// A refused retry says nothing against the attempt before it, which may have
/// landed already or be what the retry was refused for.
#[test]
fn undo_takes_back_an_edit_that_landed_before_a_refused_retry() {
    let world = world();
    let id = world.seed("a@tca");
    world.retitle(&id, "Mine");
    world.lose_next(Fault::LostAfter);
    world.push();
    world.back_up();
    *lock(&world.shelf.always_stale) = true;
    world.push();
    *lock(&world.shelf.always_stale) = false;
    world.push();
    world.settled();
    world.undo();
    world.push();
    world.settled();
    assert_original(&world, "a@tca");

    // The first attempt lands only while the retry is on its way.
    world.retitle(&id, "Mine");
    world.lose_next(Fault::LostBefore);
    world.push();
    world.back_up();
    *lock(&world.shelf.hold_writes) = true;
    std::thread::scope(|scope| {
        let push = scope.spawn(|| world.push());
        world.server.arrival();
        world.elsewhere("SUMMARY:Standup", "SUMMARY:Mine");
        *lock(&world.shelf.hold_writes) = false;
        world.server.release();
        push.join().unwrap();
    });
    world.push();
    world.settled();
    world.undo();
    world.push();
    world.settled();
    assert_original(&world, "a@tca");
}

#[test]
fn edit_delete_undo_undo_restores_the_event_before_the_edit() {
    for pushed in [false, true] {
        let world = world();
        let id = world.seed("a@tca");
        world.edit(&id, moved());
        if pushed {
            world.push();
        }
        world.delete(&id);
        if pushed {
            world.push();
        }
        world.undo();
        assert_eq!(world.shown(), ["Review"]);
        if pushed {
            world.push();
        }
        world.undo();
        assert_eq!(world.shown(), ["Standup"]);
        world.push();
        world.settled();
        assert_original(&world, "a@tca");
    }
}

#[test]
fn a_taken_uid_finishes_the_restore_only_if_the_same_event_is_live() {
    let world = world();
    let id = world.seed("a@tca");
    world.delete(&id);
    world.push();
    world.undo();
    world.shelf.put("/cal/other.ics", &vevent("a@tca", PLAIN));
    world.push();
    world.settled();
    assert_eq!(world.shown(), ["Standup"]);
    assert_original(&world, "a@tca");
    // Later actions reach it where it is.
    world.retitle(&id, "Again");
    world.push();
    assert!(world.on_server()[0].contains("SUMMARY:Again"));

    world.delete(&id);
    world.push();
    world.undo();
    world
        .shelf
        .put("/cal/third.ics", &vevent("a@tca", "SUMMARY:Another\r\n"));
    world.push();
    assert_eq!(world.conflicts().len(), 1);
    assert!(world.on_server()[0].contains("SUMMARY:Another"));
}

#[test]
fn undoing_an_action_in_conflict_discards_it() {
    let world = world();
    let id = world.seed("a@tca");
    world.delete(&id);
    world.elsewhere("SUMMARY:Standup", "SUMMARY:Theirs");
    world.push();
    assert_eq!(world.conflicts().len(), 1);
    world.undo();
    world.settled();
    world.sync();
    assert_eq!(world.shown(), ["Theirs"]);
}

#[test]
fn an_original_that_conflicts_without_landing_takes_its_undo_along() {
    let world = world();
    let id = world.seed("a@tca");
    world.retitle(&id, "Review");
    *lock(&world.shelf.hold_writes) = true;
    std::thread::scope(|scope| {
        let push = scope.spawn(|| world.push());
        world.server.arrival();
        world.undo();
        // Gone before the held write is applied: it answers 412, then 404.
        lock(&world.shelf.events).clear();
        *lock(&world.shelf.hold_writes) = false;
        world.server.release();
        push.join().unwrap();
    });
    world.settled();
}

#[test]
fn a_discarded_conflict_leaves_the_history() {
    let world = world();
    let id = world.seed("a@tca");
    world.create("First");
    world.push();
    world.delete(&id);
    world
        .shelf
        .put("/cal/a@tca.ics", &vevent("a@tca", "SUMMARY:Theirs\r\n"));
    world.push();
    let change = lock(&world.store).pending_changes().unwrap()[0].id.raw();
    contract::discard_pending_change(&mut lock(&world.store), change).unwrap();
    assert_eq!(world.undoable(), Some(ActionKind::Create));
}

#[test]
fn a_disabled_calendar_keeps_the_action_for_later() {
    let world = world();
    let id = world.seed("a@tca");
    world.retitle(&id, "Review");
    world.push();
    lock(&world.store)
        .set_calendar_disabled(world.cal, true)
        .unwrap();
    let outcome = world.try_undo().outcome;
    assert!(
        matches!(&outcome, UndoOutcome::Failed { obstacle: Obstacle::CalendarDisabled { name }, .. } if name == "Work"),
        "{outcome:?}"
    );
    lock(&world.store)
        .set_calendar_disabled(world.cal, false)
        .unwrap();
    world.undo();
    assert_eq!(world.shown(), ["Standup"]);
}

#[test]
fn what_cannot_be_undone_is_explained_once_and_not_skipped() {
    let world = world();
    let id = world.seed("a@tca");
    world.retitle(&id, "Review");
    contract::import_ics(
        &mut lock(&world.store),
        world.cal.raw(),
        vevent("b@tca", "SUMMARY:Imported\r\n").as_bytes(),
        "UTC",
    )
    .unwrap();
    assert_eq!(world.refused(), Refusal::Unsupported);
    assert_eq!(world.shown(), ["Imported", "Review"]);
    world.undo();
    assert_eq!(world.shown(), ["Imported", "Standup"]);
}

#[test]
fn a_save_that_changes_nothing_is_no_action() {
    let world = world();
    let id = world.seed("a@tca");
    world.retitle(&id, "Standup");
    assert_eq!(world.undoable(), None);
}

#[test]
fn the_rig_takes_a_deleted_uid_again() {
    let (_dir, store) = radicale::rig_store();
    let account = radicale::account(&store);
    let scratch = radicale::scratch(&store, account, "undo", "restore");
    let url = format!("{}{}a.ics", radicale::rig_url(), scratch.href);
    radicale::rig_put(&url, &radicale::event("undo@tca"));
    let creds = radicale::creds(account);
    let sync = Sync::new();
    sync.sync_account(&store, &creds, radicale::now(), false)
        .unwrap();
    let id = OccurrenceId {
        calendar_id: scratch.cal.raw(),
        uid: "undo@tca".into(),
        recurrence_id: None,
    };
    contract::delete_event(&mut lock(&store), &id, Scope::All, "UTC").unwrap();
    sync.push_pending(&store, &creds, radicale::now()).unwrap();
    assert!(radicale::rig_get(&url).is_none());

    let mut guard = lock(&store);
    let newest = guard.history().state().undo.unwrap();
    let action = guard.history().take(Direction::Undo, newest.id).unwrap();
    undo::turn(&mut guard, Direction::Undo, action, "UTC").unwrap();
    drop(guard);
    let report = sync.push_pending(&store, &creds, radicale::now()).unwrap();
    assert_eq!((report.pushed, report.conflicts), (1, 0));
    let href = lock(&store)
        .local_event(scratch.cal, "undo@tca")
        .unwrap()
        .unwrap()
        .href;
    let back = radicale::rig_get(&format!("{}{href}", radicale::rig_url())).unwrap();
    assert!(back.contains("UID:undo@tca"), "{back}");
}

#[test]
fn an_edit_right_behind_the_create_keeps_the_event() {
    let world = world();
    world.create("New");
    *lock(&world.shelf.behind_put) = Some(("SUMMARY:New".into(), "SUMMARY:Theirs".into()));
    world.push();
    assert_eq!(world.shown(), ["Theirs"]);
    assert_eq!(world.refused(), Refusal::Changed);
    world.push();
    assert!(world.on_server()[0].contains("SUMMARY:Theirs"));
}

#[test]
fn a_create_is_not_undone_without_an_etag_to_guard_the_delete() {
    let world = world();
    world.create("New");
    world.push();
    world.undo();
    *lock(&world.shelf.no_etags) = true;
    world.push();
    assert_eq!(world.on_server().len(), 1);
    *lock(&world.shelf.no_etags) = false;
    world.push();
    world.settled();
    assert!(world.on_server().is_empty());
}

#[test]
fn an_undo_that_fails_to_save_queues_nothing() {
    for action in ["edit", "create", "delete"] {
        let world = world();
        // Sent, but with no answer yet: the Undo has to name it.
        match action {
            "edit" => world.retitle(&world.seed("a@tca"), "Review"),
            "create" => drop(world.create("New")),
            _ => world.delete(&world.seed("a@tca")),
        }
        world.lose_next(Fault::LostAfter);
        world.push();
        world.back_up();
        let shown = world.shown();
        let mended = world.broken("UPDATE OF reverses ON pending_changes");
        {
            let mut store = lock(&world.store);
            let newest = store.history().state().undo.unwrap();
            let taken = store.history().take(Direction::Undo, newest.id).unwrap();
            assert!(
                undo::turn(&mut store, Direction::Undo, taken, "UTC").is_err(),
                "{action}"
            );
        }
        assert_eq!(
            lock(&world.store).pending_changes().unwrap().len(),
            1,
            "{action}"
        );
        assert_eq!(world.shown(), shown, "{action}");
        mended();
        world.undo();
        world.push();
        world.settled();
    }
}

#[test]
fn a_dropped_original_and_its_undo_go_together_or_not_at_all() {
    let world = world();
    let id = world.seed("a@tca");
    world.retitle(&id, "Review");
    *lock(&world.shelf.hold_writes) = true;
    let mended = std::thread::scope(|scope| {
        let push = scope.spawn(|| world.push());
        world.server.arrival();
        world.undo();
        lock(&world.shelf.events).clear();
        let mended = world.broken("DELETE ON pending_changes WHEN OLD.reverses IS NULL");
        *lock(&world.shelf.hold_writes) = false;
        world.server.release();
        push.join().unwrap();
        mended
    });
    mended();
    assert_eq!(lock(&world.store).pending_changes().unwrap().len(), 2);
    assert_eq!(world.conflicts().len(), 1);
}

#[test]
fn a_restore_the_server_already_has_settles_whole_or_not_at_all() {
    let world = world();
    let id = world.seed("a@tca");
    world.delete(&id);
    world.push();
    world.undo();
    world.shelf.put("/cal/other.ics", &vevent("a@tca", PLAIN));
    let mended = world.broken("DELETE ON resources WHEN OLD.origin = 'local'");
    let _ = Sync::new().push_pending(&world.store, &world.creds(), world.now());
    mended();
    assert_eq!(lock(&world.store).pending_changes().unwrap().len(), 1);
    assert_eq!(world.shown(), ["Standup"]);
    world.push();
    world.settled();
    assert_eq!(world.shown(), ["Standup"]);
    assert_original(&world, "a@tca");
}

#[test]
fn a_restore_whose_uid_nothing_holds_can_be_discarded() {
    let world = world();
    let id = world.seed("a@tca");
    world.delete(&id);
    world.push();
    world.undo();
    *lock(&world.shelf.uid_taken) = true;
    world.push();
    assert_eq!(world.conflicts().len(), 1);
    let change = lock(&world.store).pending_changes().unwrap()[0].id.raw();
    contract::discard_pending_change(&mut lock(&world.store), change).unwrap();
    world.settled();
    assert!(world.shown().is_empty());
}

#[test]
fn a_field_changed_between_two_attempts_keeps_what_the_others_replaced() {
    let world = world();
    let id = world.seed("a@tca");
    world.elsewhere("SUMMARY:Standup", "SUMMARY:Unseen");
    world.edit(
        &id,
        EventFields {
            title: Some("Review".into()),
            location: Some("Room 9".into()),
            ..EventFields::default()
        },
    );
    world.lose_next(Fault::LostAfter);
    world.push();
    world.back_up();
    world.elsewhere("LOCATION:Room 9", "LOCATION:Theirs");
    world.push();
    world.settled();
    world.undo();
    world.push();
    world.settled();
    let server = &world.on_server()[0];
    assert!(server.contains("SUMMARY:Unseen"), "{server}");
    assert!(server.contains("LOCATION:Theirs"), "{server}");
}

#[test]
fn a_refused_attempt_is_not_taken_for_what_another_client_wrote() {
    let world = world();
    let id = world.seed("a@tca");
    world.retitle(&id, "Review");
    *lock(&world.shelf.always_stale) = true;
    world.push();
    *lock(&world.shelf.always_stale) = false;
    // Another client makes the same change before the next attempt.
    world.elsewhere("SUMMARY:Standup", "SUMMARY:Review");
    world.push();
    world.settled();
    world.try_undo();
    world.push();
    assert!(world.on_server()[0].contains("SUMMARY:Review"));
}

/// Undo, redo, undo and redo again, pushing at the steps `pushes` names.
fn back_and_forth(world: &World, pushes: [bool; 4], before: &[&str], after: &[&str]) {
    for (turn, push) in pushes.into_iter().enumerate() {
        if turn % 2 == 0 {
            world.undo();
            assert_eq!(world.shown(), before);
        } else {
            world.redo();
            assert_eq!(world.shown(), after);
        }
        if push {
            world.push();
        }
    }
    world.push();
    world.settled();
    assert_eq!(world.shown(), after);
    assert_eq!(world.on_server().len(), after.len());
}

/// Every way pushes can fall between the action and three turns of it.
fn at_every_push(act: impl Fn(&World), before: &[&str], after: &[&str]) {
    for bits in 0..32_u8 {
        let world = world();
        act(&world);
        if bits & 16 > 0 {
            world.push();
        }
        let pushes = [bits & 1 > 0, bits & 2 > 0, bits & 4 > 0, bits & 8 > 0];
        back_and_forth(&world, pushes, before, after);
    }
}

/// A sync may fetch a newer Event while its deletion still waits: that one is
/// what the Undo brings back.
#[test]
fn an_undone_delete_is_redone_after_a_sync_brought_a_newer_event() {
    let world = world();
    let id = world.seed("a@tca");
    world.delete(&id);
    world.elsewhere("SUMMARY:Standup", "SUMMARY:Newer");
    let (href, (etag, raw)) = lock(&world.shelf.events)
        .iter()
        .next()
        .map(|(href, event)| (href.clone(), event.clone()))
        .unwrap();
    lock(&world.store)
        .record_server_copy_keeping_delete(
            world.cal,
            &href,
            Some(&format!("\"{etag}\"")),
            raw.as_bytes(),
            None,
        )
        .unwrap();
    world.undo();
    assert_eq!(world.shown(), ["Newer"]);
    world.redo();
    assert_eq!(world.shown(), [""; 0]);
    world.undo();
    assert_eq!(world.shown(), ["Newer"]);
}

#[test]
fn an_edit_is_redone_before_and_after_each_push() {
    let edit = |world: &World| {
        let id = world.seed("a@tca");
        world.edit(&id, moved());
    };
    at_every_push(edit, &["Standup"], &["Review"]);
}

#[test]
fn a_delete_is_redone_before_and_after_each_push() {
    let delete = |world: &World| {
        let id = world.seed("a@tca");
        world.delete(&id);
    };
    at_every_push(delete, &["Standup"], &[]);
}

#[test]
fn a_create_is_redone_before_and_after_each_push() {
    at_every_push(
        |world| {
            world.create("New");
        },
        &[],
        &["New"],
    );
}

#[test]
fn redo_expects_the_value_undo_really_restored() {
    let world = overwriting_an_unseen_title();
    *lock(&world.shelf.hold_writes) = true;
    std::thread::scope(|scope| {
        let push = scope.spawn(|| world.push());
        world.server.arrival();
        world.undo();
        assert_eq!(world.shown(), ["Standup"]);
        *lock(&world.shelf.hold_writes) = false;
        world.server.release();
        push.join().unwrap();
    });
    // The edit settled, and with it what the Undo behind it restores.
    assert_eq!(world.shown(), ["Unseen"]);
    world.push();
    world.redo();
    assert_eq!(world.shown(), ["Mine"]);
    world.push();
    world.undo();
    assert_unseen_is_back(&world);
}

#[test]
fn redo_is_refused_over_a_newer_value() {
    let world = world();
    let id = world.seed("a@tca");
    world.retitle(&id, "Review");
    world.push();
    world.undo();
    world.push();
    world.elsewhere("SUMMARY:Standup", "SUMMARY:Theirs");
    world.sync();
    let outcome = world.turn(Direction::Redo).outcome;
    assert!(
        matches!(
            outcome,
            UndoOutcome::Refused {
                reason: Refusal::Changed,
                ..
            }
        ),
        "{outcome:?}"
    );
    assert_eq!(world.shown(), ["Theirs"]);
}

#[test]
fn only_the_latest_undo_is_redone_and_a_new_action_ends_it() {
    let world = world();
    let id = world.seed("a@tca");
    for title in ["One", "Two", "Three"] {
        world.retitle(&id, title);
        world.push();
    }
    world.undo();
    world.undo();
    world.redo();
    assert_eq!(world.shown(), ["Two"]);
    assert_eq!(lock(&world.store).history().state().redo, None);
    // The redone action is the newest again.
    world.undo();
    assert_eq!(world.shown(), ["One"]);
    world.create("New");
    assert_eq!(lock(&world.store).history().state().redo, None);
}
