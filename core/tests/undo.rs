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
    attendees::{AttendeeInput, AttendeesEdit},
    contract::{self, EventFields, NewEvent, OccurrenceId, Scope},
    history::{ActionKind, Direction, Obstacle, Refusal, UndoOutcome},
    ical::{AttendeeRole, RecurrenceChange, When},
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
    /// The server refuses it.
    Refused,
    /// The server doesn't allow it.
    Forbidden,
    /// The server says the Event changed.
    Stale,
    /// Answered with a receipt, and not done.
    Queued,
}

#[derive(Default)]
struct Shelf {
    events: Mutex<BTreeMap<String, (u32, String)>>,
    fault: Mutex<Option<Fault>>,
    /// Which write from now on the fault hits.
    fault_at: Mutex<u32>,
    down: Mutex<bool>,
    hold_writes: Mutex<bool>,
    hold_reads: Mutex<bool>,
    /// The Event whose GETs fail.
    unreadable_at: Mutex<Option<String>>,
    /// Another client's edit, from and to, right behind the next PUT, of the
    /// Event that holds the first.
    behind_put: Mutex<Option<(String, String)>>,
    /// How many PUTs pass before that one.
    behind_nth: Mutex<u32>,
    /// Whether a GET names no ETag.
    no_etags: Mutex<bool>,
    /// Whether a PUT finds its UID taken, by nothing a search shows.
    uid_taken: Mutex<bool>,
    /// Whether every PUT is answered with 412.
    always_stale: Mutex<bool>,
    /// How many PUTs were answered with 412.
    refusals: AtomicU32,
    /// Adds a line to what it stores: servers do that.
    rewrites: Mutex<bool>,
    /// A PUT is answered without the ETag of what it stored.
    unnamed: Mutex<bool>,
    /// Writes the first as the second in what it stores.
    moves_zone: Mutex<Option<(&'static str, &'static str)>>,
    /// Adds a parameter to a title it stores.
    respells: Mutex<bool>,
    version: AtomicU32,
}

impl Shelf {
    fn put(&self, path: &str, raw: &str) -> u32 {
        let version = self.version.fetch_add(1, Ordering::SeqCst) + 1;
        lock(&self.events).insert(path.into(), (version, raw.into()));
        version
    }

    fn holder_of(&self, path: &str, raw: &str) -> Option<String> {
        let uid = raw.lines().find(|line| line.starts_with("UID:"))?;
        lock(&self.events)
            .iter()
            .find(|(at, (_, held))| {
                at.rsplit_once('/').map(|(home, _)| home)
                    == path.rsplit_once('/').map(|(home, _)| home)
                    && held.lines().any(|line| line == uid)
            })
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
        if request.method() == "GET" && *lock(&on.hold_reads) {
            exchange.hold();
        }
        let fault = if writes && lock(&on.fault).is_some() {
            let mut at = lock(&on.fault_at);
            *at = at.saturating_sub(1);
            if *at == 0 {
                lock(&on.fault).take()
            } else {
                None
            }
        } else {
            None
        };
        if fault == Some(Fault::Refused) {
            return Some(Reply::new(400, ""));
        }
        if fault == Some(Fault::Forbidden) {
            return Some(Reply::new(403, ""));
        }
        if fault == Some(Fault::Stale) {
            return Some(Reply::new(412, ""));
        }
        if fault == Some(Fault::Queued) {
            return Some(Reply::new(303, "").header("Location", "/receipt"));
        }
        if fault.is_some() {
            *lock(&on.down) = true;
        }
        if fault == Some(Fault::LostBefore) {
            return None;
        }
        let held = lock(&on.events).get(&path).cloned();
        let reply = match request.method() {
            "GET" if lock(&on.unreadable_at).as_ref() == Some(&path) => Reply::new(500, ""),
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
                    on.refusals.fetch_add(1, Ordering::SeqCst);
                    Reply::new(412, "")
                } else if *lock(&on.uid_taken)
                    || on
                        .holder_of(&path, request.body())
                        .is_some_and(|holder| holder != path)
                {
                    Reply::new(409, "")
                } else {
                    let mut body = request.body().to_owned();
                    if *lock(&on.rewrites) && !body.contains("X-SERVER:") {
                        body = body.replace("SUMMARY:", "X-SERVER:1\r\nSUMMARY:");
                    }
                    if let Some((from, to)) = *lock(&on.moves_zone) {
                        body = body.replace(from, to);
                    }
                    if *lock(&on.respells) {
                        body = body.replace("SUMMARY:", "SUMMARY;LANGUAGE=en:");
                    }
                    let etag = on.put(&path, &body);
                    let mut passing = lock(&on.behind_nth);
                    if *passing > 0 {
                        *passing -= 1;
                    } else if let Some((from, to)) = lock(&on.behind_put).take() {
                        // The one just written, or else another.
                        let hit = lock(&on.events)
                            .iter()
                            .filter(|(_, (_, raw))| raw.contains(&from))
                            .max_by_key(|(_, (etag, _))| *etag)
                            .map(|(path, (_, raw))| (path.clone(), raw.replace(&from, &to)));
                        if let Some((path, raw)) = hit {
                            on.put(&path, &raw);
                        }
                    }
                    let done = Reply::new(201, "");
                    if *lock(&on.unnamed) {
                        done
                    } else {
                        done.header("ETag", format!("\"{etag}\""))
                    }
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
                    .filter(|(at, (_, raw))| {
                        at.starts_with(&path)
                            && (!query
                                || raw
                                    .lines()
                                    .filter_map(|line| line.strip_prefix("UID:"))
                                    .any(|uid| request.body().contains(&format!(">{uid}<"))))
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
            "PROPFIND" if path == OTHER => {
                let ctag = on.version.load(Ordering::SeqCst).to_string();
                let body = dav::multistatus(&dav::collection(OTHER, "Private", &ctag));
                Reply::new(207, body).header("Content-Type", "application/xml")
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

    /// Where the server keeps the Series that holds `line`.
    fn path_of(&self, line: &str) -> String {
        lock(&self.shelf.events)
            .iter()
            .find(|(_, (_, raw))| raw.contains(line))
            .map(|(path, _)| path.clone())
            .unwrap()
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
        let mut shown: Vec<String> = lock(&self.store)
            .occurrences(window, &TimeZone::UTC)
            .unwrap()
            .into_iter()
            .map(|stored| stored.occurrence.summary)
            .collect();
        shown.sort();
        shown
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

/// The server refused the edit and tca took it back, so nothing is left to
/// undo.
#[test]
fn an_undo_of_an_edit_the_server_never_took_is_refused() {
    let world = world();
    let id = world.seed("a@tca");
    world.retitle(&id, "Review");
    *lock(&world.shelf.fault) = Some(Fault::Forbidden);
    world.push();
    assert_eq!(world.shown(), ["Standup"]);
    assert_eq!(world.refused(), Refusal::NeverReached);
    assert_eq!(world.shown(), ["Standup"]);
}

/// Deleted, moved back or brought back by someone else meanwhile: an Undo
/// neither fails halfway nor makes a second copy.
#[test]
fn an_undo_is_refused_when_the_event_went_or_came_back_meanwhile() {
    // An edited Event is gone.
    let edited = world();
    let id = edited.seed("a@tca");
    edited.retitle(&id, "Review");
    edited.push();
    lock(&edited.shelf.events).clear();
    edited.sync();
    assert_eq!(edited.refused(), Refusal::Gone);
    assert!(edited.on_server().is_empty());

    // So is the new Series of a Split.
    let split = split_world();
    split.push();
    split.settled();
    lock(&split.shelf.events).retain(|_, (_, raw)| !raw.contains("SUMMARY:Later"));
    split.sync();
    assert_eq!(split.refused(), Refusal::Gone);
    assert_eq!(split.on_server().len(), 1);

    // The new Series an Undo joined again is back before the Redo.
    let joined = split_world();
    joined.push();
    let later = lock(&joined.shelf.events)
        .values()
        .map(|(_, raw)| raw.clone())
        .find(|raw| raw.contains("SUMMARY:Later"))
        .unwrap();
    joined.undo();
    joined.push();
    joined.settled();
    assert_eq!(joined.on_server().len(), 1);
    joined.shelf.put(&format!("{HOME}again.ics"), &later);
    joined.sync();
    let outcome = joined.turn(Direction::Redo).outcome;
    assert!(
        matches!(
            outcome,
            UndoOutcome::Refused {
                reason: Refusal::AlreadyBack,
                ..
            }
        ),
        "{outcome:?}"
    );
    assert_eq!(joined.on_server().len(), 2);

    // A deleted Event is there again.
    let deleted = world();
    let id = deleted.seed("a@tca");
    deleted.delete(&id);
    deleted.push();
    deleted.settled();
    deleted
        .shelf
        .put(&format!("{HOME}again.ics"), &vevent("a@tca", PLAIN));
    deleted.sync();
    assert_eq!(deleted.refused(), Refusal::AlreadyBack);
    assert_eq!(deleted.on_server().len(), 1);

    // A moved Event has a copy in the Calendar it left.
    let moved = world();
    let other = moved.other();
    let id = moved.seed("a@tca");
    moved.move_to(&id, other, None);
    moved.push_all();
    moved
        .shelf
        .put(&format!("{HOME}again.ics"), &vevent("a@tca", PLAIN));
    moved.sync();
    assert_eq!(moved.refused(), Refusal::AlreadyBack);
    assert_eq!(moved.on_server().len(), 2);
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

/// Six days from the 14th at 09:00: the 16th is an Override at 11:00, the
/// 17th is excluded.
const SERIES: &str = "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//tca//tests//EN\r\n\
    BEGIN:VEVENT\r\nUID:s@tca\r\nDTSTAMP:20261201T000000Z\r\n\
    DTSTART:20261214T090000Z\r\nDTEND:20261214T100000Z\r\n\
    RRULE:FREQ=DAILY;COUNT=6\r\nEXDATE:20261217T090000Z\r\n\
    SUMMARY:Standup\r\nX-KEEP:yes\r\nEND:VEVENT\r\n\
    BEGIN:VEVENT\r\nUID:s@tca\r\nDTSTAMP:20261201T000000Z\r\n\
    RECURRENCE-ID:20261216T090000Z\r\n\
    DTSTART:20261216T110000Z\r\nDTEND:20261216T120000Z\r\n\
    SUMMARY:Special\r\nLOCATION:Hall\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n";

const SERIES_DAYS: [&str; 5] = [
    "14 09 Standup",
    "15 09 Standup",
    "16 11 Special",
    "18 09 Standup",
    "19 09 Standup",
];

impl World {
    fn seed_series(&self) {
        let etag = self.shelf.put("/cal/s.ics", SERIES);
        lock(&self.store)
            .record_server_copy(
                self.cal,
                "/cal/s.ics",
                Some(&format!("\"{etag}\"")),
                SERIES.as_bytes(),
            )
            .unwrap();
    }

    /// The Occurrence that was planned for `day` at 09:00.
    fn on(&self, day: u32) -> OccurrenceId {
        OccurrenceId {
            recurrence_id: Some(format!("202612{day}T090000Z")),
            ..self.id("s@tca")
        }
    }

    /// Every Occurrence shown, as day, hour and title.
    fn days(&self) -> Vec<String> {
        let window = "2026-12-01T00:00:00Z".parse::<Timestamp>().unwrap()
            .."2027-03-01T00:00:00Z".parse::<Timestamp>().unwrap();
        let mut days: Vec<String> = lock(&self.store)
            .occurrences(window, &TimeZone::UTC)
            .unwrap()
            .into_iter()
            .map(|stored| {
                let When::Timed { start, .. } = stored.occurrence.when else {
                    panic!("a timed Event")
                };
                format!(
                    "{} {}",
                    TimeZone::UTC.to_datetime(start).strftime("%d %H"),
                    stored.occurrence.summary
                )
            })
            .collect();
        days.sort();
        days
    }

    /// What the server holds, whatever the addresses and new UIDs are.
    fn contents(&self) -> Vec<Vec<String>> {
        let mut contents: Vec<Vec<String>> = self
            .on_server()
            .iter()
            .map(|raw| {
                content(raw)
                    .into_iter()
                    .filter(|line| !line.starts_with("UID:") || line == "UID:s@tca")
                    .collect()
            })
            .collect();
        contents.sort();
        contents
    }

    fn change(&self, id: &OccurrenceId, scope: Scope, fields: &EventFields) {
        contract::update_event(&mut lock(&self.store), id, fields, scope, "UTC").unwrap();
    }

    fn drop_from(&self, id: &OccurrenceId, scope: Scope) {
        contract::delete_event(&mut lock(&self.store), id, scope, "UTC").unwrap();
    }
}

fn titled(title: &str) -> EventFields {
    EventFields {
        title: Some(title.into()),
        ..EventFields::default()
    }
}

/// Undoes and redoes `act` on the Series with pushes at every point, and
/// checks what is shown and what the server ends up with, both ways.
fn series_both_ways(act: impl Fn(&World)) {
    for bits in 0..16_u8 {
        let world = world();
        world.seed_series();
        act(&world);
        let after = world.days();
        assert_ne!(after, SERIES_DAYS);
        let pushes = |bit: u8| bits & bit > 0;
        if pushes(1) {
            world.push();
        }
        world.undo();
        assert_eq!(world.days(), SERIES_DAYS, "undone, pushes {bits:04b}");
        if pushes(2) {
            world.push();
            world.settled();
            assert_eq!(world.contents(), [content(SERIES)], "pushes {bits:04b}");
        }
        world.redo();
        assert_eq!(world.days(), after, "redone, pushes {bits:04b}");
        if pushes(4) {
            world.push();
            world.settled();
            assert_eq!(world.days(), after);
        }
        world.undo();
        if pushes(8) {
            world.push();
        }
        assert_eq!(world.days(), SERIES_DAYS);
        world.push();
        world.settled();
        world.sync();
        assert_eq!(world.days(), SERIES_DAYS);
        assert_eq!(world.contents(), [content(SERIES)], "pushes {bits:04b}");
    }
}

#[test]
fn an_edit_of_the_whole_series_is_undone_and_redone() {
    series_both_ways(|world| world.change(&world.on(14), Scope::All, &titled("Daily")));
}

#[test]
fn a_shift_of_the_whole_series_is_undone_and_redone() {
    series_both_ways(|world| {
        let fields = EventFields {
            start: Some("2026-12-14T13:00".into()),
            end: Some("2026-12-14T14:00".into()),
            ..EventFields::default()
        };
        world.change(&world.on(14), Scope::All, &fields);
    });
}

#[test]
fn ending_the_repeat_is_undone_and_redone() {
    series_both_ways(|world| {
        let fields = EventFields {
            recurrence: Some(RecurrenceChange::Remove),
            ..EventFields::default()
        };
        world.change(&world.on(14), Scope::All, &fields);
    });
}

#[test]
fn deleting_the_whole_series_is_undone_and_redone() {
    series_both_ways(|world| world.drop_from(&world.on(14), Scope::All));
}

#[test]
fn an_edit_of_one_occurrence_is_undone_and_redone() {
    series_both_ways(|world| world.change(&world.on(15), Scope::ThisOne, &titled("Once")));
}

#[test]
fn an_edit_of_an_override_is_undone_and_redone() {
    series_both_ways(|world| world.change(&world.on(16), Scope::ThisOne, &titled("Once")));
}

/// In the Series itself and in an Override alike, a refused retry neither
/// claims another client's matching edit nor hides that the attempt before it
/// landed.
#[test]
fn a_refused_retry_in_a_series_only_undoes_what_tca_wrote() {
    for (day, scope, was) in [
        (14, Scope::All, "SUMMARY:Standup"),
        (16, Scope::ThisOne, "SUMMARY:Special"),
    ] {
        let unanswered = |fault| {
            let world = world();
            world.seed_series();
            world.change(&world.on(day), scope, &titled("Mine"));
            world.lose_next(fault);
            world.push();
            world.back_up();
            world
        };
        let refused = |world: &World| {
            *lock(&world.shelf.always_stale) = true;
            world.push();
            *lock(&world.shelf.always_stale) = false;
        };

        let world = unanswered(Fault::LostBefore);
        world.elsewhere(was, "SUMMARY:Theirs");
        refused(&world);
        world.elsewhere("SUMMARY:Theirs", "SUMMARY:Mine");
        world.push();
        world.settled();
        world.try_undo();
        world.push();
        world.settled();
        let theirs = SERIES.replace(was, "SUMMARY:Mine");
        assert_eq!(world.contents(), [content(&theirs)], "{was}");

        let world = unanswered(Fault::LostAfter);
        refused(&world);
        world.push();
        world.settled();
        world.undo();
        world.push();
        world.settled();
        assert_eq!(world.contents(), [content(SERIES)], "{was}");
    }
}

#[test]
fn deleting_one_occurrence_is_undone_and_redone() {
    series_both_ways(|world| world.drop_from(&world.on(15), Scope::ThisOne));
}

#[test]
fn deleting_an_override_is_undone_and_redone() {
    series_both_ways(|world| world.drop_from(&world.on(16), Scope::ThisOne));
}

#[test]
fn deleting_this_and_following_is_undone_and_redone() {
    series_both_ways(|world| world.drop_from(&world.on(16), Scope::ThisAndFollowing));
}

#[test]
fn a_split_is_undone_and_redone() {
    series_both_ways(|world| {
        world.change(&world.on(15), Scope::ThisAndFollowing, &titled("Later"));
    });
}

fn split_world() -> World {
    let world = world();
    world.seed_series();
    world.change(&world.on(15), Scope::ThisAndFollowing, &titled("Later"));
    world
}

#[test]
fn a_split_is_not_undone_once_either_series_changed() {
    for (path_of, from, to) in [
        ("SUMMARY:Later", "SUMMARY:Later", "SUMMARY:Theirs"),
        ("UID:s@tca", "RRULE:", "RRULE:INTERVAL=1;"),
        // Not a field the Split touched.
        ("UID:s@tca", "SUMMARY:Standup", "SUMMARY:Theirs"),
    ] {
        for known_here in [true, false] {
            let world = split_world();
            world.push();
            world.settled();
            let (path, raw) = lock(&world.shelf.events)
                .iter()
                .find(|(_, (_, raw))| raw.contains(path_of))
                .map(|(path, (_, raw))| (path.clone(), raw.clone()))
                .unwrap();
            world.shelf.put(&path, &raw.replace(from, to));
            if known_here {
                world.sync();
                assert_eq!(world.refused(), Refusal::Changed);
                world.settled();
            } else {
                world.undo();
                world.push();
                assert_eq!(world.conflicts(), ["undo-clash"]);
            }
            assert_eq!(world.on_server().len(), 2);
        }
    }
}

#[test]
fn a_rejoin_interrupted_at_either_write_loses_no_occurrence() {
    for fault in [Fault::LostAfter, Fault::LostBefore] {
        for write in 1..=2 {
            for redo in [false, true] {
                let world = split_world();
                world.push();
                world.undo();
                if redo {
                    world.push();
                    world.redo();
                }
                let wanted = world.days();
                assert_eq!(lock(&world.store).pending_changes().unwrap().len(), 1);
                *lock(&world.shelf.fault_at) = write;
                world.lose_next(fault);
                world.push();
                // Whatever landed, every day is still somewhere.
                let there = world.on_server().join("");
                assert!(there.contains("Hall"), "{there}");
                assert_eq!(world.days(), wanted);
                world.back_up();
                let world = world.restarted();
                assert_eq!(world.days(), wanted);
                world.push();
                world.push();
                world.settled();
                world.sync();
                assert_eq!(world.days(), wanted);
                assert_eq!(world.on_server().len(), if redo { 2 } else { 1 });
            }
        }
    }
}

#[test]
fn undo_behind_a_split_being_sent_joins_it_again() {
    let world = split_world();
    *lock(&world.shelf.hold_writes) = true;
    std::thread::scope(|scope| {
        let push = scope.spawn(|| world.push());
        world.server.arrival();
        world.undo();
        assert_eq!(world.days(), SERIES_DAYS);
        *lock(&world.shelf.hold_writes) = false;
        world.server.release();
        push.join().unwrap();
    });
    world.push();
    world.settled();
    assert_eq!(world.contents(), [content(SERIES)]);
}

#[test]
fn a_half_finished_split_in_conflict_makes_undo_wait() {
    let world = split_world();
    world.lose_next(Fault::LostAfter);
    world.push();
    world.back_up();
    world.push();
    assert_eq!(world.conflicts().len(), 1);
    let outcome = world.try_undo().outcome;
    assert!(
        matches!(
            outcome,
            UndoOutcome::Failed {
                obstacle: Obstacle::Unsettled,
                ..
            }
        ),
        "{outcome:?}"
    );
    assert_eq!(world.undoable(), Some(ActionKind::Edit));
    assert!(world.days().contains(&"19 09 Later".to_owned()));
}

#[test]
fn another_excluded_occurrence_survives_the_undo_of_one() {
    let world = world();
    world.seed_series();
    world.drop_from(&world.on(15), Scope::ThisOne);
    world.push();
    world.elsewhere(
        "EXDATE:20261217T090000Z",
        "EXDATE:20261217T090000Z,20261218T090000Z",
    );
    world.sync();
    world.undo();
    world.push();
    world.settled();
    assert_eq!(
        world.days(),
        [
            "14 09 Standup",
            "15 09 Standup",
            "16 11 Special",
            "19 09 Standup"
        ]
    );
}

#[test]
fn an_override_or_end_changed_since_refuses_the_undo() {
    let world = world();
    world.seed_series();
    world.change(&world.on(15), Scope::ThisOne, &titled("Once"));
    world.push();
    world.elsewhere("SUMMARY:Once", "SUMMARY:Theirs");
    world.sync();
    assert_eq!(world.refused(), Refusal::Changed);

    let other = self::world();
    other.seed_series();
    other.drop_from(&other.on(18), Scope::ThisAndFollowing);
    other.push();
    let raw = other.on_server().remove(0);
    let rule = raw.lines().find(|line| line.starts_with("RRULE")).unwrap();
    other.elsewhere(rule, "RRULE:FREQ=DAILY;COUNT=2");
    other.sync();
    assert_eq!(other.refused(), Refusal::Changed);
}

#[test]
fn moving_a_series_back_never_strands_an_override_made_since() {
    let world = world();
    world.seed_series();
    let fields = EventFields {
        start: Some("2026-12-14T13:00".into()),
        end: Some("2026-12-14T14:00".into()),
        ..EventFields::default()
    };
    world.change(&world.on(14), Scope::All, &fields);
    world.push();
    world.elsewhere(
        "END:VCALENDAR",
        "BEGIN:VEVENT\r\nUID:s@tca\r\nDTSTAMP:20261201T000000Z\r\n\
         RECURRENCE-ID:20261218T130000Z\r\nDTSTART:20261218T150000Z\r\n\
         DTEND:20261218T160000Z\r\nSUMMARY:Theirs\r\nEND:VEVENT\r\nEND:VCALENDAR",
    );
    world.sync();
    assert_eq!(world.refused(), Refusal::Changed);
}

/// Undoes or redoes the Split while its write is on the way, with the
/// second write refused: half of it stands on the server.
fn turned_behind_a_half_landed_push(world: &World, direction: Direction) {
    *lock(&world.shelf.hold_writes) = true;
    std::thread::scope(|scope| {
        let push = scope.spawn(|| world.push());
        world.server.arrival();
        // The held write goes through, and the one after it is refused.
        *lock(&world.shelf.fault_at) = 2;
        *lock(&world.shelf.fault) = Some(Fault::Refused);
        let outcome = world.turn(direction).outcome;
        assert!(matches!(outcome, UndoOutcome::Done { .. }), "{outcome:?}");
        *lock(&world.shelf.hold_writes) = false;
        world.server.release();
        push.join().unwrap();
    });
}

/// The Calendar turns read-only before the first write of the Undo or Redo of
/// a Split, or between its two.
#[test]
fn a_calendar_turned_read_only_keeps_a_half_done_undo_of_a_split() {
    for (direction, nth) in [
        (Direction::Undo, 1),
        (Direction::Undo, 2),
        (Direction::Redo, 1),
        (Direction::Redo, 2),
    ] {
        let world = split_world();
        world.push();
        if direction == Direction::Redo {
            world.undo();
            world.push();
        }
        let before = world.days();
        world.turn(direction);
        let after = world.days();
        *lock(&world.shelf.fault_at) = nth;
        *lock(&world.shelf.fault) = Some(Fault::Forbidden);
        world.push();
        let shown = if nth == 1 { &before } else { &after };
        assert_eq!(&world.days(), shown, "{direction:?} {nth}");
        // Writing is allowed again.
        world.push();
        world.sync();
        assert_eq!(&world.days(), shown, "{direction:?} {nth}");
        assert_eq!(
            world.on_server().len(),
            if shown == &SERIES_DAYS { 1 } else { 2 }
        );
    }
}

#[test]
fn an_undo_waits_behind_a_split_that_conflicts_half_done() {
    let world = split_world();
    turned_behind_a_half_landed_push(&world, Direction::Undo);
    assert_eq!(world.conflicts().len(), 1);
    let waiting = lock(&world.store).pending_changes().unwrap();
    assert_eq!(waiting.len(), 2, "the Undo is still queued: {waiting:?}");
    // Retrying the Split finishes it, and then the Undo takes it back.
    contract::retry_pending_change(&lock(&world.store), waiting[0].id.raw()).unwrap();
    world.push();
    world.push();
    world.settled();
    assert_eq!(world.contents(), [content(SERIES)]);
}

#[test]
fn a_redo_waits_behind_a_rejoin_that_conflicts_half_done() {
    let world = split_world();
    let after = world.days();
    world.push();
    world.undo();
    turned_behind_a_half_landed_push(&world, Direction::Redo);
    let waiting = lock(&world.store).pending_changes().unwrap();
    assert_eq!(waiting.len(), 2, "both are still queued: {waiting:?}");
    contract::retry_pending_change(&lock(&world.store), waiting[0].id.raw()).unwrap();
    world.push();
    world.push();
    world.settled();
    world.sync();
    assert_eq!(world.days(), after);
    assert_eq!(world.on_server().len(), 2);
}

#[test]
fn a_rejoin_leaves_a_series_that_is_by_now_somebody_elses() {
    let world = split_world();
    world.push();
    world.settled();
    world.undo();
    let theirs = "ORGANIZER:mailto:ann@example.org\r\n\
        ATTENDEE:mailto:me@example.com\r\nX-KEEP:yes";
    let path = "/cal/s.ics";
    let raw = lock(&world.shelf.events)[path].1.clone();
    world.shelf.put(path, &raw.replace("X-KEEP:yes", theirs));
    world.push();
    assert_eq!(world.conflicts(), ["read-only"]);
    assert_eq!(world.on_server().len(), 2);
}

#[test]
fn a_split_is_undone_and_redone_on_a_server_that_rewrites_events() {
    let world = split_world();
    *lock(&world.shelf.rewrites) = true;
    for _ in 0..2 {
        world.push();
        world.sync();
        world.undo();
        world.push();
        world.sync();
        assert_eq!(world.days(), SERIES_DAYS);
        world.redo();
    }
    world.push();
    world.settled();
    assert_eq!(world.on_server().len(), 2);
}

#[test]
fn an_edit_right_behind_a_split_is_not_undone_with_it() {
    for (first, from, to) in [
        (true, "SUMMARY:Standup", "SUMMARY:Theirs"),
        (false, "SUMMARY:Later", "SUMMARY:Theirs"),
    ] {
        let world = split_world();
        *lock(&world.shelf.behind_put) = Some((from.into(), to.into()));
        *lock(&world.shelf.behind_nth) = u32::from(!first);
        world.push();
        world.settled();
        assert_eq!(world.refused(), Refusal::Changed, "{from}");
        world.push();
        assert!(world.on_server().iter().any(|raw| raw.contains(to)));
    }
}

/// A Split on the server whose Undo is queued but not yet sent, with the
/// addresses of the old Series and the new one.
fn undone_split() -> (World, [String; 2]) {
    let world = split_world();
    world.push();
    world.settled();
    let paths = [world.path_of("UID:s@tca"), world.path_of("SUMMARY:Later")];
    world.undo();
    (world, paths)
}

#[test]
fn a_split_is_not_undone_once_either_series_is_gone() {
    for (gone, reason) in [
        (0, tca_core::pending::EVENT_GONE),
        (1, tca_core::pending::UNDO_CLASH),
    ] {
        let (world, paths) = undone_split();
        lock(&world.shelf.events).remove(&paths[gone]);
        let left = world.on_server();
        world.push();
        assert_eq!(world.conflicts(), [reason]);
        assert_eq!(world.on_server(), left);
    }
}

#[test]
fn a_split_is_not_undone_over_a_series_that_cannot_be_understood() {
    for broken in 0..2 {
        let (world, paths) = undone_split();
        world.shelf.put(&paths[broken], "not a calendar");
        let left = world.on_server();
        world.push();
        assert_eq!(world.conflicts(), [tca_core::pending::UNREADABLE_COPY]);
        assert_eq!(world.on_server(), left);
    }
}

#[test]
fn the_undo_of_a_split_waits_until_the_server_shows_both_series() {
    for failing in 0..2 {
        let (world, paths) = undone_split();
        let before = world.on_server();
        *lock(&world.shelf.unreadable_at) = Some(paths[failing].clone());
        assert_eq!(world.push().deferred, 1);
        assert_eq!(world.on_server(), before);
        *lock(&world.shelf.unreadable_at) = None;
        world.push();
        world.settled();
        assert_eq!(world.contents(), [content(SERIES)]);
    }
}

#[test]
fn the_undo_of_a_split_the_server_keeps_refusing_waits_for_a_later_sync() {
    let (world, _) = undone_split();
    let before = world.on_server();
    *lock(&world.shelf.always_stale) = true;
    let report = world.push();
    assert_eq!((report.deferred, report.conflicts), (1, 0));
    assert_eq!(world.shelf.refusals.load(Ordering::SeqCst), 3);
    assert_eq!(world.on_server(), before);
    *lock(&world.shelf.always_stale) = false;
    world.push();
    world.settled();
    assert_eq!(world.contents(), [content(SERIES)]);
}

#[test]
fn the_undo_of_a_split_taken_back_while_the_series_are_read_writes_nothing() {
    let (world, _) = undone_split();
    let before = world.on_server();
    let change = lock(&world.store).pending_changes().unwrap()[0].id;
    *lock(&world.shelf.hold_reads) = true;
    std::thread::scope(|scope| {
        let push = scope.spawn(|| world.push());
        world.server.arrival();
        lock(&world.store).remove_change(change).unwrap();
        *lock(&world.shelf.hold_reads) = false;
        world.server.release();
        let report = push.join().unwrap();
        assert_eq!((report.pushed, report.conflicts), (0, 0));
    });
    assert_eq!(world.on_server(), before);
}

#[test]
fn a_split_is_not_undone_without_an_etag_to_guard_the_delete() {
    let world = split_world();
    world.push();
    world.undo();
    *lock(&world.shelf.no_etags) = true;
    world.push();
    assert_eq!(world.on_server().len(), 2);
    *lock(&world.shelf.no_etags) = false;
    world.push();
    world.settled();
    assert_eq!(world.on_server().len(), 1);
}

const OTHER: &str = "/other/";

impl World {
    /// A second Calendar on the same server.
    fn other(&self) -> CalendarId {
        lock(&self.store)
            .add_calendar(self.account, OTHER, "Private")
            .unwrap()
    }

    fn move_to(&self, id: &OccurrenceId, calendar: CalendarId, title: Option<&str>) {
        let fields = EventFields {
            calendar_id: Some(calendar.raw()),
            title: title.map(str::to_owned),
            ..EventFields::default()
        };
        self.change(id, Scope::All, &fields);
    }

    /// The Calendars, by path, the server has Events in.
    fn homes(&self) -> Vec<String> {
        lock(&self.shelf.events)
            .keys()
            .map(|path| path[..=path.rfind('/').unwrap()].to_owned())
            .collect()
    }

    /// Pushes until nothing waits: a chained Move waits for the one before.
    fn push_all(&self) {
        for _ in 0..4 {
            self.push();
        }
        self.settled();
    }
}

fn move_both_ways(series: bool) {
    for bits in 0..16_u8 {
        let world = world();
        let other = world.other();
        let (id, original) = if series {
            world.seed_series();
            (world.on(14), SERIES.to_owned())
        } else {
            (world.seed("a@tca"), vevent("a@tca", PLAIN))
        };
        let before = world.days();
        world.move_to(&id, other, Some("Review"));
        let after = world.days();
        assert_ne!(after, before);
        if bits & 1 > 0 {
            world.push_all();
            assert_eq!(world.homes(), [OTHER]);
        }
        world.undo();
        assert_eq!(world.days(), before, "pushes {bits:04b}");
        if bits & 2 > 0 {
            world.push_all();
            assert_eq!(world.homes(), [HOME]);
            assert_eq!(content(&world.on_server()[0]), content(&original));
        }
        world.redo();
        assert_eq!(world.days(), after);
        if bits & 4 > 0 {
            world.push_all();
            assert_eq!(world.homes(), [OTHER]);
        }
        world.undo();
        if bits & 8 > 0 {
            world.push();
        }
        world.push_all();
        assert_eq!(world.days(), before);
        assert_eq!(world.homes(), [HOME]);
        assert_eq!(content(&world.on_server()[0]), content(&original));
    }
}

#[test]
fn a_move_and_its_edits_are_undone_and_redone() {
    move_both_ways(false);
}

#[test]
fn a_move_of_a_series_is_undone_and_redone() {
    move_both_ways(true);
}

#[test]
fn undoing_a_move_whose_answer_was_lost_brings_the_event_back() {
    for fault in [Fault::LostAfter, Fault::LostBefore] {
        for write in 1..=2 {
            let world = world();
            let other = world.other();
            let id = world.seed("a@tca");
            // The server's location is one tca has not seen.
            world.elsewhere("LOCATION:Room 1", "LOCATION:Room 2");
            world.move_to(&id, other, Some("Review"));
            *lock(&world.shelf.fault_at) = write;
            world.lose_next(fault);
            world.push();
            world.undo();
            assert_eq!(world.shown(), ["Standup"]);
            world.back_up();
            let world = world.restarted();
            world.push_all();
            assert_eq!(world.homes(), [HOME]);
            let server = &world.on_server()[0];
            assert!(server.contains("SUMMARY:Standup"), "{server}");
            assert!(server.contains("LOCATION:Room 2"), "{server}");
        }
    }
}

#[test]
fn a_moved_event_deleted_elsewhere_is_not_brought_back() {
    let world = world();
    let other = world.other();
    let id = world.seed("a@tca");
    world.move_to(&id, other, None);
    world.push_all();
    world.undo();
    lock(&world.shelf.events).clear();
    world.push();
    world.push();
    assert_eq!(world.conflicts(), ["event-gone"]);
    assert!(world.homes().is_empty());
}

#[test]
fn a_move_with_a_new_title_is_undone_on_a_server_that_respells_it() {
    let world = world();
    let other = world.other();
    let id = world.seed("a@tca");
    *lock(&world.shelf.respells) = true;
    world.move_to(&id, other, Some("Review"));
    world.push_all();
    world.sync();
    world.undo();
    world.push_all();
    assert_eq!(world.homes(), [HOME]);
    assert_eq!(world.shown(), ["Standup"]);
}

/// The Undo's own copy arrived, but its answer did not, and the Event was
/// changed before the next try.
#[test]
fn an_undo_of_a_move_that_clashes_leaves_no_copy_of_its_own() {
    for touched in [false, true] {
        let world = world();
        let other = world.other();
        let id = world.seed("a@tca");
        world.move_to(&id, other, None);
        world.push_all();
        world.undo();
        world.lose_next(Fault::LostAfter);
        world.push();
        world.back_up();
        let there = lock(&world.shelf.events).clone();
        for (path, (_, raw)) in there {
            if touched || path.starts_with(OTHER) {
                world.shelf.put(&path, &raw.replace("Room 1", "Room 2"));
            }
        }
        world.push();
        assert_eq!(world.conflicts(), ["undo-clash"]);
        let change = lock(&world.store).pending_changes().unwrap()[0].id;
        let discarded = tca_core::pending::discard_change(&mut lock(&world.store), change);
        // Somebody changed the copy: neither is tca's to delete.
        assert_eq!(discarded.is_err(), touched);
        assert_eq!(world.homes().len(), if touched { 2 } else { 1 });
        if !touched {
            world.push();
            world.sync();
            assert_eq!(world.homes(), [OTHER]);
            assert_eq!(world.shown(), ["Standup"]);
        }
    }
}

/// The Undo clashes, and whether its own copy went is open: only a push that
/// knows may call it a Conflict, which can be discarded.
#[test]
fn an_undo_of_a_move_that_clashes_waits_until_its_own_copy_is_gone() {
    let world = world();
    let other = world.other();
    let id = world.seed("a@tca");
    world.move_to(&id, other, None);
    world.push_all();
    world.undo();
    world.lose_next(Fault::LostAfter);
    world.push();
    world.back_up();
    let source = lock(&world.shelf.events)
        .keys()
        .find(|path| path.starts_with(OTHER))
        .cloned()
        .unwrap();
    let raw = lock(&world.shelf.events)[&source].1.clone();
    world.shelf.put(&source, &raw.replace("Room 1", "Room 2"));
    world.lose_next(Fault::LostBefore);
    let report = world.push();
    assert_eq!((report.conflicts, report.deferred), (0, 1));
    assert_eq!(world.homes().len(), 2);
    world.back_up();
    world.push();
    assert_eq!(world.conflicts(), ["undo-clash"]);
    assert_eq!(world.homes(), [OTHER]);
}

#[test]
fn a_moved_event_changed_since_stays_where_it_is() {
    for known_here in [true, false] {
        let world = world();
        let other = world.other();
        let id = world.seed("a@tca");
        world.move_to(&id, other, None);
        world.push_all();
        world.elsewhere("LOCATION:Room 1", "LOCATION:Room 2");
        if known_here {
            world.sync();
            assert_eq!(world.refused(), Refusal::Changed);
        } else {
            world.undo();
            world.push();
            assert_eq!(world.conflicts(), ["undo-clash"]);
        }
        assert_eq!(world.homes(), [OTHER]);
    }
}

#[test]
fn a_move_waits_for_a_disabled_calendar_and_ends_with_a_read_only_one() {
    let world = world();
    let other = world.other();
    let id = world.seed("a@tca");
    world.move_to(&id, other, None);
    world.push_all();
    for disabled in [world.cal, other] {
        lock(&world.store)
            .set_calendar_disabled(disabled, true)
            .unwrap();
        let outcome = world.try_undo().outcome;
        assert!(matches!(outcome, UndoOutcome::Failed { .. }), "{outcome:?}");
        lock(&world.store)
            .set_calendar_disabled(disabled, false)
            .unwrap();
    }
    lock(&world.store)
        .set_calendar_read_only(world.cal, true)
        .unwrap();
    assert_eq!(world.refused(), Refusal::CalendarReadOnly);
}

/// Three Events in one file.
fn import(world: &World) {
    let events: String = ["One", "Two", "Three"]
        .iter()
        .map(|title| {
            let event = vevent(&format!("{title}@tca"), &format!("SUMMARY:{title}\r\n"));
            let from = event.find("BEGIN:VEVENT").unwrap();
            event[from..event.find("END:VCALENDAR").unwrap()].to_owned()
        })
        .collect();
    let file = format!(
        "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//tca//tests//EN\r\n{events}END:VCALENDAR\r\n"
    );
    contract::import_ics(
        &mut lock(&world.store),
        world.cal.raw(),
        file.as_bytes(),
        "UTC",
    )
    .unwrap();
}

#[test]
fn an_import_is_one_action() {
    at_every_push(import, &[], &["One", "Three", "Two"]);
}

#[test]
fn an_import_keeps_the_events_changed_since() {
    let world = world();
    let id = world.seed("a@tca");
    world.retitle(&id, "Before");
    import(&world);
    world.push();
    let (path, raw) = lock(&world.shelf.events)
        .iter()
        .find(|(_, (_, raw))| raw.contains("SUMMARY:Two"))
        .map(|(path, (_, raw))| (path.clone(), raw.clone()))
        .unwrap();
    world
        .shelf
        .put(&path, &raw.replace("SUMMARY:Two", "SUMMARY:Theirs"));
    world.sync();
    let outcome = world.try_undo().outcome;
    assert!(
        matches!(
            outcome,
            UndoOutcome::Partly {
                turned: 2,
                kept: 1,
                waiting: 0,
                ..
            }
        ),
        "{outcome:?}"
    );
    assert_eq!(world.shown(), ["Before", "Theirs"]);
    // What was refused belongs to neither: the next press goes further back.
    assert_eq!(world.undoable(), Some(ActionKind::Edit));
    world.redo();
    assert_eq!(world.shown(), ["Before", "One", "Theirs", "Three"]);
    world.undo();
    world.undo();
    assert_eq!(world.shown(), ["Standup", "Theirs"]);
    world.push();
    world.settled();
    assert_eq!(world.on_server().len(), 2);
}

#[test]
fn what_could_not_be_undone_yet_is_all_the_next_undo_tries() {
    let world = world();
    import(&world);
    world.push();
    // Two copies of one Event: which to take back is not settled.
    let copy = vevent("Two@tca", "SUMMARY:Two\r\n");
    lock(&world.store)
        .record_server_copy(world.cal, "/cal/copy.ics", None, copy.as_bytes())
        .unwrap();
    let outcome = world.try_undo().outcome;
    assert!(
        matches!(
            outcome,
            UndoOutcome::Partly {
                turned: 2,
                kept: 0,
                waiting: 1,
                ..
            }
        ),
        "{outcome:?}"
    );
    // The server never had the copy.
    world.shelf.version.fetch_add(1, Ordering::SeqCst);
    world.sync();
    world.undo();
    assert!(world.shown().is_empty());
    world.redo();
    assert_eq!(world.shown(), ["One", "Three", "Two"]);
    world.push();
    world.settled();
    assert_eq!(world.on_server().len(), 3);
}

#[test]
fn an_edit_right_behind_a_move_is_not_undone_with_it() {
    let world = world();
    let other = world.other();
    let id = world.seed("a@tca");
    world.move_to(&id, other, None);
    *lock(&world.shelf.behind_put) = Some(("SUMMARY:Standup".into(), "SUMMARY:Theirs".into()));
    world.push_all();
    world.settled();
    assert_eq!(world.refused(), Refusal::Changed);
    world.push_all();
    assert_eq!(world.shown(), ["Theirs"]);
}

#[test]
fn an_interrupted_rejoin_is_not_discarded_half_done() {
    let world = split_world();
    world.push();
    world.undo();
    let change = lock(&world.store).pending_changes().unwrap()[0].id.raw();
    *lock(&world.shelf.fault_at) = 2;
    world.lose_next(Fault::LostBefore);
    world.push();
    contract::discard_pending_change(&mut lock(&world.store), change).unwrap_err();
    world.back_up();
    world.push();
    world.settled();
    assert_eq!(world.contents(), [content(SERIES)]);
}

/// The new Series is on the server by then, so it is not taken away here:
/// the next pull says what became of it.
#[test]
fn discarding_a_redone_split_in_conflict_keeps_its_landed_new_series() {
    let world = split_world();
    world.push();
    let both = world.on_server().len();
    world.undo();
    world.push();
    world.redo();
    *lock(&world.shelf.fault_at) = 2;
    *lock(&world.shelf.fault) = Some(Fault::Refused);
    world.push();
    assert_eq!(world.conflicts().len(), 1);
    assert_eq!(world.on_server().len(), both, "the new Series landed");
    let change = lock(&world.store).pending_changes().unwrap()[0].id.raw();
    contract::discard_pending_change(&mut lock(&world.store), change).unwrap();
    world.settled();
    let stored = lock(&world.store).resource_etags(world.cal).unwrap().len();
    assert_eq!(stored, both);
}

#[test]
fn a_rejoin_never_sent_or_in_conflict_can_be_discarded() {
    for sent in [false, true] {
        let world = split_world();
        world.push();
        world.undo();
        if sent {
            *lock(&world.shelf.fault_at) = 2;
            *lock(&world.shelf.fault) = Some(Fault::Refused);
            world.push();
            assert_eq!(world.conflicts().len(), 1);
        }
        let change = lock(&world.store).pending_changes().unwrap()[0].id.raw();
        contract::discard_pending_change(&mut lock(&world.store), change).unwrap();
        world.settled();
    }
}

/// The Undo of a Split takes two writes: whatever becomes of either, no
/// Occurrence is lost or shown twice, and Redo splits the Series again.
#[test]
fn a_disturbed_undo_of_a_split_loses_and_doubles_nothing() {
    for (fault, nth) in [
        (Fault::Queued, 1),
        (Fault::Stale, 1),
        (Fault::Stale, 2),
        (Fault::Queued, 2),
        (Fault::LostAfter, 2),
    ] {
        let world = split_world();
        world.push();
        let split = world.days();
        world.undo();
        *lock(&world.shelf.fault_at) = nth;
        world.lose_next(fault);
        for _ in 0..2 {
            world.push();
            world.back_up();
        }
        world.settled();
        world.sync();
        assert_eq!(world.days(), SERIES_DAYS);
        world.redo();
        world.push();
        world.settled();
        world.sync();
        assert_eq!(world.days(), split);
    }
}

#[test]
fn an_edit_of_the_new_series_while_its_undo_is_sent_is_not_deleted() {
    let world = split_world();
    world.push();
    world.undo();
    *lock(&world.shelf.behind_put) = Some(("SUMMARY:Later".into(), "SUMMARY:Theirs".into()));
    world.push();
    assert_eq!(world.conflicts(), ["undo-clash"]);
    assert!(
        world
            .on_server()
            .iter()
            .any(|raw| raw.contains("SUMMARY:Theirs"))
    );
}

/// RFC 4791 has a server that rewrites an Event leave the ETag out.
#[test]
fn a_split_is_undone_where_rewritten_events_come_without_an_etag() {
    let world = split_world();
    world.push();
    *lock(&world.shelf.rewrites) = true;
    *lock(&world.shelf.unnamed) = true;
    world.undo();
    world.push();
    world.settled();
    let server = world.on_server();
    assert_eq!(server.len(), 1, "{server:?}");
    assert!(server[0].contains("SUMMARY:Special"), "{server:?}");
}

/// A server may write the time an Override stands for in another zone.
#[test]
fn an_edit_of_an_occurrence_is_undone_and_redone_where_its_override_is_respelled() {
    for special in [false, true] {
        let world = world();
        let mut series = SERIES
            .replace(
                "DTSTART:20261214T090000Z",
                "DTSTART;TZID=Europe/Berlin:20261214T100000",
            )
            .replace(
                "DTEND:20261214T100000Z",
                "DTEND;TZID=Europe/Berlin:20261214T110000",
            );
        let id = if special {
            const HERE: &str = "RECURRENCE-ID;TZID=Europe/Berlin:20261216T100000";
            series = series.replace("RECURRENCE-ID:20261216T090000Z", HERE);
            *lock(&world.shelf.moves_zone) = Some((HERE, "RECURRENCE-ID:20261216T090000Z"));
            "20261216T100000"
        } else {
            *lock(&world.shelf.moves_zone) = Some((
                "RECURRENCE-ID;TZID=Europe/Berlin:20261215T100000",
                "RECURRENCE-ID:20261215T090000Z",
            ));
            "20261215T100000"
        };
        let etag = world.shelf.put("/cal/s.ics", &series);
        lock(&world.store)
            .record_server_copy(
                world.cal,
                "/cal/s.ics",
                Some(&format!("\"{etag}\"")),
                series.as_bytes(),
            )
            .unwrap();
        let id = OccurrenceId {
            recurrence_id: Some(id.into()),
            ..world.id("s@tca")
        };
        assert_eq!(world.days(), SERIES_DAYS);
        world.change(&id, Scope::ThisOne, &titled("Mine"));
        world.push();
        let edited = world.days();
        assert_ne!(edited, SERIES_DAYS);
        for _ in 0..2 {
            world.undo();
            assert_eq!(world.days(), SERIES_DAYS);
            world.push();
            world.settled();
            world.sync();
            assert_eq!(world.days(), SERIES_DAYS);
            world.redo();
            world.push();
            world.settled();
            world.sync();
            assert_eq!(world.days(), edited);
        }
    }
}

/// A Split undone on the server and done again here.
fn split_again() -> World {
    let world = split_world();
    world.push();
    world.undo();
    world.push();
    world.redo();
    world
}

#[test]
fn a_new_series_whose_answer_was_lost_on_redo_follows_the_server() {
    let world = split_again();
    world.lose_next(Fault::LostAfter);
    world.push();
    world.back_up();
    world.push();
    world.settled();
    world.elsewhere("SUMMARY:Later", "SUMMARY:Theirs");
    world.sync();
    assert!(world.days().contains(&"15 09 Theirs".into()));
}

#[test]
fn a_new_series_deleted_before_its_redo_is_sent_is_deleted_there() {
    let world = split_again();
    let changes = lock(&world.store).pending_changes().unwrap();
    let tail = changes[0].intent["tail"].as_str().unwrap();
    let uid = tail.lines().find_map(|line| line.strip_prefix("UID:"));
    world.drop_from(&world.id(uid.unwrap()), Scope::All);
    world.push();
    world.push();
    world.settled();
    assert_eq!(world.on_server().len(), 1);
    assert_eq!(world.days(), ["14 09 Standup"]);
}

/// The server says something is there already, but a second look finds
/// nothing: the upload is simply sent again.
#[test]
fn a_redo_of_a_split_uploads_the_new_series_again_if_nothing_took_its_place() {
    let world = split_again();
    let split = world.days();
    world.lose_next(Fault::Stale);
    assert_eq!(world.push().pushed, 1);
    world.settled();
    world.sync();
    assert_eq!(world.days(), split);
    assert_eq!(world.on_server().len(), 2);
}

/// Another Event took the place of the new Series right behind its upload.
#[test]
fn a_redo_of_a_split_keeps_the_old_series_if_the_new_one_is_not_there() {
    let world = split_again();
    let changes = lock(&world.store).pending_changes().unwrap();
    let tail = changes[0].intent["tail"].as_str().unwrap();
    let uid = tail.lines().find(|line| line.starts_with("UID:")).unwrap();
    *lock(&world.shelf.behind_put) = Some((uid.into(), "UID:other@tca".into()));
    world.push();
    assert_eq!(world.conflicts(), [tca_core::pending::UNDO_CLASH]);
    let whole = |raw: &String| raw.contains("UID:s@tca") && raw.contains("COUNT=6");
    assert!(world.on_server().iter().any(whole));
}

#[test]
fn a_split_is_done_again_where_the_restored_override_was_rewritten() {
    let world = split_world();
    world.push();
    let split = world.days();
    *lock(&world.shelf.rewrites) = true;
    world.undo();
    world.push();
    world.settled();
    world.redo();
    world.push();
    world.settled();
    world.sync();
    assert_eq!(world.days(), split);
}

/// What the server made of the first write is kept if the second one fails.
#[test]
fn a_split_sent_in_two_goes_on_a_server_that_rewrites_events() {
    let world = split_world();
    *lock(&world.shelf.rewrites) = true;
    let interrupted = |world: &World| {
        *lock(&world.shelf.fault_at) = 2;
        world.lose_next(Fault::LostBefore);
        world.push();
        world.back_up();
        world.push();
        world.settled();
        world.sync();
    };
    interrupted(&world);
    let split = world.days();
    for _ in 0..2 {
        world.undo();
        world.push();
        world.sync();
        assert_eq!(world.days(), SERIES_DAYS);
        world.redo();
        interrupted(&world);
        assert_eq!(world.days(), split);
    }
}

#[test]
fn a_redo_of_a_split_sent_in_two_goes_knows_what_the_server_made_of_the_first() {
    let world = split_world();
    world.push();
    let split = world.days();
    world.undo();
    world.push();
    world.redo();
    *lock(&world.shelf.rewrites) = true;
    *lock(&world.shelf.fault_at) = 2;
    world.lose_next(Fault::LostBefore);
    world.push();
    world.back_up();
    world.push();
    world.settled();
    world.sync();
    assert_eq!(world.days(), split);
    world.undo();
    world.push();
    world.settled();
    assert_eq!(world.days(), SERIES_DAYS);
}

/// The new Series has nothing but the change that is cancelled to bring it
/// to the server.
#[test]
fn deleting_the_old_half_of_an_unsent_split_done_again_keeps_the_new_one() {
    let world = world();
    contract::import_ics(
        &mut lock(&world.store),
        world.cal.raw(),
        SERIES.as_bytes(),
        "UTC",
    )
    .unwrap();
    world.change(&world.on(15), Scope::ThisAndFollowing, &titled("Later"));
    world.undo();
    world.redo();
    world.drop_from(&world.on(14), Scope::All);
    let left = world.days();
    world.push();
    world.settled();
    assert_eq!(world.on_server().len(), 1);
    assert_eq!(world.days(), left);
}

#[test]
fn an_undo_waits_behind_a_move_that_conflicts_half_done() {
    let world = world();
    let other = world.other();
    let id = world.seed("a@tca");
    let before = world.on_server();
    world.move_to(&id, other, None);
    turned_behind_a_half_landed_push(&world, Direction::Undo);
    let waiting = lock(&world.store).pending_changes().unwrap();
    assert_eq!(waiting.len(), 2, "both are still queued: {waiting:?}");
    contract::retry_pending_change(&lock(&world.store), waiting[0].id.raw()).unwrap();
    world.push_all();
    assert_eq!(world.homes(), [HOME]);
    assert_eq!(content(&world.on_server()[0]), content(&before[0]));
}

#[test]
fn a_refused_part_is_told_even_if_the_rest_has_to_wait() {
    let world = world();
    import(&world);
    world.push();
    // One was changed, and the others have a second copy each.
    let events = lock(&world.shelf.events).clone();
    for (path, (_, raw)) in &events {
        if raw.contains("SUMMARY:Two") {
            world
                .shelf
                .put(path, &raw.replace("SUMMARY:Two", "SUMMARY:Theirs"));
        }
    }
    world.sync();
    for title in ["One", "Three"] {
        let copy = vevent(&format!("{title}@tca"), &format!("SUMMARY:{title}\r\n"));
        lock(&world.store)
            .record_server_copy(
                world.cal,
                &format!("/cal/copy-{title}.ics"),
                None,
                copy.as_bytes(),
            )
            .unwrap();
    }
    let outcome = world.try_undo().outcome;
    assert!(
        matches!(
            outcome,
            UndoOutcome::Partly {
                turned: 0,
                kept: 1,
                waiting: 2,
                ..
            }
        ),
        "{outcome:?}"
    );
}

#[test]
fn parts_already_undone_are_told_even_if_the_store_fails_at_the_next() {
    let world = world();
    import(&world);
    world.push();
    let mended =
        world.broken("INSERT ON pending_changes WHEN (SELECT COUNT(*) FROM pending_changes) > 0");
    let outcome = world.try_undo().outcome;
    mended();
    assert!(
        matches!(
            outcome,
            UndoOutcome::Partly {
                turned: 1,
                kept: 0,
                waiting: 2,
                ..
            }
        ),
        "{outcome:?}"
    );
    world.undo();
    world.push();
    world.settled();
    assert!(world.on_server().is_empty());
}

const ME: &str = "ORGANIZER:mailto:me@example.com\r\n\
    ATTENDEE;PARTSTAT=ACCEPTED:mailto:me@example.com\r\n\
    ATTENDEE;PARTSTAT=ACCEPTED;ROLE=REQ-PARTICIPANT:mailto:ann@example.org\r\n\
    ATTENDEE;PARTSTAT=DECLINED;ROLE=REQ-PARTICIPANT:mailto:bob@example.org\r\n\
    SEQUENCE:3\r\n";

/// A world with a scheduling server and `raw` on it and here.
fn meeting_world(raw: &str) -> World {
    let world = world();
    lock(&world.store)
        .set_account_scheduling(world.account, true)
        .unwrap();
    lock(&world.store)
        .set_account_outbox_url(world.account, Some("/outbox/"))
        .unwrap();
    let etag = world.shelf.put("/cal/m.ics", raw);
    lock(&world.store)
        .record_server_copy(
            world.cal,
            "/cal/m.ics",
            Some(&format!("\"{etag}\"")),
            raw.as_bytes(),
        )
        .unwrap();
    world
}

fn meeting() -> String {
    vevent("m@tca", &format!("SUMMARY:Review\r\n{ME}"))
}

fn sequence(raw: &str) -> u32 {
    raw.lines()
        .filter_map(|line| line.strip_prefix("SEQUENCE:"))
        .map(|value| value.parse().unwrap())
        .max()
        .unwrap_or(0)
}

/// Whether attendees may be told, as the Undo or Redo said.
fn notifies(outcome: &UndoOutcome) -> bool {
    let UndoOutcome::Done { notifies, .. } = outcome else {
        panic!("{outcome:?}")
    };
    *notifies
}

#[test]
fn a_deleted_meeting_comes_back_as_a_later_revision_that_asks_again() {
    let world = meeting_world(&meeting());
    let id = world.id("m@tca");
    world.delete(&id);
    // Nobody was told yet: it is as if nothing had happened.
    assert!(!notifies(&world.try_undo().outcome));
    world.push();
    assert_eq!(world.on_server(), [meeting()]);

    let mut last = 3;
    world.redo();
    for _ in 0..3 {
        world.push();
        assert!(world.on_server().is_empty());
        assert!(notifies(&world.try_undo().outcome));
        world.push();
        world.settled();
        let back = world.on_server().remove(0);
        // The cancellation was a revision of its own.
        assert!(sequence(&back) > last + 1, "{back}");
        last = sequence(&back);
        let answer = |who: &str| {
            let line = back
                .replace("\r\n ", "")
                .lines()
                .find(|line| line.starts_with("ATTENDEE") && line.ends_with(who))
                .unwrap()
                .to_owned();
            line.contains("PARTSTAT=NEEDS-ACTION")
        };
        assert!(answer("ann@example.org") && answer("bob@example.org"));
        assert!(!answer("me@example.com"), "the organizer still comes");
        assert!(notifies(&world.turn(Direction::Redo).outcome));
    }
}

#[test]
fn an_edit_of_a_meeting_is_undone_as_a_later_revision_and_keeps_the_answers() {
    let world = meeting_world(&meeting());
    world.retitle(&world.id("m@tca"), "Retro");
    world.push();
    assert_eq!(sequence(&world.on_server()[0]), 4);
    // Bob comes after all, which is no change of the Meeting.
    world.elsewhere("PARTSTAT=DECLINED", "PARTSTAT=ACCEPTED");
    world.sync();
    assert!(notifies(&world.try_undo().outcome));
    world.push();
    world.settled();
    let back = world.on_server().remove(0);
    assert_eq!(sequence(&back), 5);
    assert!(back.contains("SUMMARY:Review"));
    assert!(
        !back.contains("DECLINED") && !back.contains("NEEDS-ACTION"),
        "{back}"
    );
}

#[test]
fn an_attendee_taken_off_and_put_back_is_asked_again() {
    let world = meeting_world(&meeting());
    let party = |email: &str| tca_core::attendees::AttendeeInput {
        address: email.into(),
        name: None,
        role: tca_core::ical::AttendeeRole::Required,
    };
    world.edit(
        &world.id("m@tca"),
        EventFields {
            attendees: Some(tca_core::attendees::AttendeesEdit {
                before: vec![party("ann@example.org"), party("bob@example.org")],
                after: vec![party("ann@example.org")],
            }),
            ..EventFields::default()
        },
    );
    world.push();
    assert!(!world.on_server()[0].contains("bob@example.org"));
    assert!(notifies(&world.try_undo().outcome));
    world.push();
    world.settled();
    let back = world.on_server().remove(0).replace("\r\n ", "");
    let line = |who: &str| {
        back.lines()
            .find(|line| line.starts_with("ATTENDEE") && line.ends_with(who))
            .unwrap()
            .to_owned()
    };
    assert!(line("ann@example.org").contains("PARTSTAT=ACCEPTED"));
    assert!(line("bob@example.org").contains("PARTSTAT=NEEDS-ACTION"));
}

#[test]
fn a_reply_that_came_in_since_does_not_keep_a_new_meeting_from_being_undone() {
    let world = meeting_world(&meeting());
    let file = meeting().replace("m@tca", "n@tca");
    contract::import_ics(
        &mut lock(&world.store),
        world.cal.raw(),
        file.as_bytes(),
        "UTC",
    )
    .unwrap();
    world.push();
    let (path, raw) = lock(&world.shelf.events)
        .iter()
        .find(|(_, (_, raw))| raw.contains("n@tca"))
        .map(|(path, (_, raw))| (path.clone(), raw.clone()))
        .unwrap();
    world.shelf.put(
        &path,
        &raw.replace("PARTSTAT=DECLINED", "PARTSTAT=TENTATIVE"),
    );
    world.sync();
    assert!(notifies(&world.try_undo().outcome));
    world.push();
    world.settled();
    assert_eq!(world.on_server().len(), 1);
}

#[test]
fn an_undo_attendees_never_see_does_not_claim_to_tell_them() {
    let world = meeting_world(&meeting());
    world.edit(
        &world.id("m@tca"),
        EventFields {
            categories: Some(vec!["Deep work".into()]),
            ..EventFields::default()
        },
    );
    world.push();
    assert!(!notifies(&world.try_undo().outcome));
    world.push();
    assert_eq!(sequence(&world.on_server()[0]), 3);

    // Without scheduling the server tells nobody.
    let world = self::world();
    contract::import_ics(
        &mut lock(&world.store),
        world.cal.raw(),
        meeting().as_bytes(),
        "UTC",
    )
    .unwrap();
    world.push();
    assert!(!notifies(&world.try_undo().outcome));
}

/// The user's own mark on one Occurrence makes an Override of it, which its
/// attendees need not hear of. A new title for it is news.
#[test]
fn only_what_attendees_see_of_an_occurrence_makes_its_undo_a_revision() {
    let series = SERIES.replace("SUMMARY:", &format!("{ME}SUMMARY:"));
    let mark = EventFields {
        categories: Some(vec!["Deep work".into()]),
        ..EventFields::default()
    };
    for (fields, news) in [(mark, false), (titled("Once"), true)] {
        let world = meeting_world(&series);
        world.change(&world.on(15), Scope::ThisOne, &fields);
        for direction in [Direction::Undo, Direction::Redo, Direction::Undo] {
            world.push();
            let before = sequence(&world.on_server()[0]);
            assert_eq!(notifies(&world.turn(direction).outcome), news);
            world.push();
            world.settled();
            let raw = world.on_server().remove(0);
            assert_eq!(sequence(&raw) > before, news, "{raw}");
            assert_eq!(
                raw.contains("Deep work"),
                !news && direction == Direction::Redo
            );
        }
    }
}

/// Nobody was asked yet, so nobody is asked again.
/// The Series with one Occurrence marked by the user, which made an Override.
fn marked_occurrence() -> World {
    let world = meeting_world(&SERIES.replace("SUMMARY:", &format!("{ME}SUMMARY:")));
    let mark = EventFields {
        categories: Some(vec!["Deep work".into()]),
        ..EventFields::default()
    };
    world.change(&world.on(15), Scope::ThisOne, &mark);
    world.push();
    world.settled();
    world
}

/// What the Override of the 15th says, or the Series if there is none.
fn on_the_15th(world: &World) -> String {
    let raw = world.on_server().remove(0).replace("\r\n ", "");
    let mut all = raw.split("BEGIN:VEVENT").skip(1);
    let series = all.next().unwrap().to_owned();
    all.find(|one| one.contains("RECURRENCE-ID:20261215"))
        .map_or(series, str::to_owned)
}

#[test]
fn a_mark_done_again_takes_the_answers_and_the_revision_of_the_series() {
    let world = marked_occurrence();
    let revision = sequence(&on_the_15th(&world));
    assert!(revision > 0);
    world.undo();
    world.push();
    world.elsewhere("PARTSTAT=DECLINED", "PARTSTAT=TENTATIVE");
    world.sync();
    world.redo();
    world.push();
    world.settled();
    let marked = on_the_15th(&world);
    assert!(marked.contains("Deep work"));
    assert!(
        marked.contains("TENTATIVE") && !marked.contains("DECLINED"),
        "{marked}"
    );
    assert_eq!(sequence(&marked), revision);
}

#[test]
fn an_answer_for_one_occurrence_outlives_the_undo_of_its_mark() {
    for lost in [None, Some(Fault::LostAfter), Some(Fault::LostBefore)] {
        for sent in [false, true] {
            let world = marked_occurrence();
            let marked = on_the_15th(&world);
            world.elsewhere(
                &marked_answer(&world, "DECLINED"),
                &marked_answer(&world, "TENTATIVE"),
            );
            world.sync();
            assert!(marked.contains("DECLINED"));
            assert!(!notifies(&world.try_undo().outcome));
            if let Some(fault) = lost {
                world.lose_next(fault);
                world.push();
                world.back_up();
            }
            if sent {
                world.push();
                world.settled();
                world.sync();
                let left = on_the_15th(&world);
                assert!(
                    left.contains("RECURRENCE-ID") && left.contains("TENTATIVE"),
                    "{left}"
                );
                assert!(!left.contains("Deep work"));
            }
            assert!(!notifies(&world.turn(Direction::Redo).outcome));
            world.push();
            world.push();
            world.settled();
            let again = on_the_15th(&world);
            assert!(
                again.contains("Deep work") && again.contains("TENTATIVE"),
                "{again}"
            );
            assert_eq!(
                world.on_server()[0]
                    .matches("RECURRENCE-ID:20261215")
                    .count(),
                1
            );
        }
    }
}

/// The Override of the 15th as the server has it, with Bob's answer there.
fn marked_answer(world: &World, answer: &str) -> String {
    let raw = world.on_server().remove(0);
    let at = raw.find("RECURRENCE-ID:20261215").unwrap();
    let from = raw[..at].rfind("BEGIN:VEVENT").unwrap();
    let to = at + raw[at..].find("END:VEVENT").unwrap();
    raw[from..to].replace("PARTSTAT=DECLINED", &format!("PARTSTAT={answer}"))
}

#[test]
fn a_mark_on_an_occurrence_is_no_news_where_its_override_is_respelled() {
    let world = meeting_world(
        &SERIES
            .replace("SUMMARY:", &format!("{ME}SUMMARY:"))
            .replace(
                "DTSTART:20261214T090000Z",
                "DTSTART;TZID=Europe/Berlin:20261214T100000",
            )
            .replace(
                "DTEND:20261214T100000Z",
                "DTEND;TZID=Europe/Berlin:20261214T110000",
            ),
    );
    *lock(&world.shelf.moves_zone) = Some((
        "RECURRENCE-ID;TZID=Europe/Berlin:20261215T100000",
        "RECURRENCE-ID:20261215T090000Z",
    ));
    let id = OccurrenceId {
        recurrence_id: Some("20261215T100000".into()),
        ..world.id("s@tca")
    };
    let mark = EventFields {
        categories: Some(vec!["Deep work".into()]),
        ..EventFields::default()
    };
    world.change(&id, Scope::ThisOne, &mark);
    world.push();
    let before = sequence(&world.on_server()[0]);
    for direction in [Direction::Undo, Direction::Redo] {
        assert!(!notifies(&world.turn(direction).outcome), "{direction:?}");
        world.push();
        world.settled();
        assert_eq!(sequence(&world.on_server()[0]), before);
    }
}

/// The same Meeting in another Calendar was never sent from there.
#[test]
fn a_meeting_restored_in_one_calendar_was_not_cancelled_in_another() {
    let world = meeting_world(&meeting());
    let other = lock(&world.store)
        .add_calendar(world.account, "/other/", "Other")
        .unwrap();
    world.delete(&world.id("m@tca"));
    world.push();
    world.undo();
    world.push();
    contract::import_ics(
        &mut lock(&world.store),
        other.raw(),
        meeting().as_bytes(),
        "UTC",
    )
    .unwrap();
    world.delete(&OccurrenceId {
        calendar_id: other.raw(),
        ..world.id("m@tca")
    });
    assert!(!notifies(&world.try_undo().outcome));
    let back = lock(&world.store)
        .local_event(other, "m@tca")
        .unwrap()
        .unwrap();
    let raw = String::from_utf8(back.event.to_bytes()).unwrap();
    assert!(!raw.contains("NEEDS-ACTION"), "{raw}");
}

#[test]
fn an_import_of_nothing_but_the_meetings_of_others_is_not_reversible() {
    let world = world();
    let theirs = vevent("i@tca", &format!("SUMMARY:Theirs\r\n{THEIRS}"));
    contract::import_ics(
        &mut lock(&world.store),
        world.cal.raw(),
        theirs.as_bytes(),
        "UTC",
    )
    .unwrap();
    world.push();
    let undo = lock(&world.store).history().state().undo.unwrap();
    assert!(!undo.reversible);
    assert_eq!(world.refused(), Refusal::Unsupported);
}

#[test]
fn a_meeting_that_was_never_sent_comes_back_as_it_was() {
    let acts: [fn(&World); 2] = [
        |world| {
            world.delete(&world.id("n@tca"));
            assert!(!notifies(&world.try_undo().outcome));
        },
        |world| {
            assert!(!notifies(&world.try_undo().outcome));
            assert!(!notifies(&world.turn(Direction::Redo).outcome));
        },
    ];
    for act in acts {
        let world = meeting_world(&meeting());
        let file = meeting().replace("m@tca", "n@tca");
        contract::import_ics(
            &mut lock(&world.store),
            world.cal.raw(),
            file.as_bytes(),
            "UTC",
        )
        .unwrap();
        let sent_as = |world: &World| {
            let store = lock(&world.store);
            let there = store.local_event(world.cal, "n@tca").unwrap().unwrap();
            String::from_utf8(there.event.to_bytes()).unwrap()
        };
        let imported = sent_as(&world);
        act(&world);
        assert_eq!(sent_as(&world), imported);
        world.push();
        world.settled();
        assert_eq!(world.on_server().len(), 2);

        // Once sent, a deletion is a cancellation: they are asked again.
        world.delete(&world.id("n@tca"));
        world.push();
        assert!(notifies(&world.try_undo().outcome));
        assert!(sent_as(&world).contains("PARTSTAT=NEEDS-ACTION"));
        assert!(sequence(&sent_as(&world)) > sequence(&imported) + 1);
    }
}

#[test]
fn a_cancelled_meeting_deleted_again_before_its_undo_was_sent_still_tells() {
    let world = meeting_world(&meeting());
    world.delete(&world.id("m@tca"));
    world.push();
    assert!(world.on_server().is_empty());
    assert!(notifies(&world.try_undo().outcome));
    world.delete(&world.id("m@tca"));
    assert!(notifies(&world.try_undo().outcome));
    // Withdrawn, and asked for again.
    world.turn(Direction::Redo);
    assert!(notifies(&world.try_undo().outcome));
    world.push();
    world.settled();
    let back = world.on_server().remove(0);
    assert!(sequence(&back) > 4 && back.contains("PARTSTAT=NEEDS-ACTION"));
}

#[test]
fn a_series_with_attendees_is_undone_in_every_scope() {
    let series = SERIES.replace("SUMMARY:", &format!("{ME}SUMMARY:"));
    let acts: [fn(&World); 5] = [
        |world| world.change(&world.on(14), Scope::All, &titled("Daily")),
        |world| world.change(&world.on(15), Scope::ThisOne, &titled("Once")),
        |world| world.drop_from(&world.on(16), Scope::ThisOne),
        |world| world.drop_from(&world.on(16), Scope::ThisAndFollowing),
        |world| world.change(&world.on(15), Scope::ThisAndFollowing, &titled("Later")),
    ];
    for (at, act) in acts.iter().enumerate() {
        let world = meeting_world(&series);
        act(&world);
        let after = world.days();
        for _ in 0..2 {
            world.push();
            let sent = world.on_server().iter().map(|raw| sequence(raw)).max();
            assert!(notifies(&world.try_undo().outcome), "{at}");
            assert_eq!(world.days(), SERIES_DAYS, "{at}");
            world.push();
            world.settled();
            let back = world.on_server();
            assert_eq!(back.len(), 1);
            assert!(Some(sequence(&back[0])) > sent, "{at}: {}", back[0]);
            assert!(notifies(&world.turn(Direction::Redo).outcome), "{at}");
            assert_eq!(world.days(), after, "{at}");
        }
    }
}

/// The old Series gets its Occurrences back, and its attendees hear of it.
#[test]
fn undoing_a_split_that_left_the_new_series_nobody_may_tell_the_old_ones() {
    let ann = "ATTENDEE;ROLE=REQ-PARTICIPANT:mailto:ann@example.org\r\n";
    let world = meeting_world(&SERIES.replacen(
        "X-KEEP:yes\r\n",
        &format!("X-KEEP:yes\r\nORGANIZER:mailto:me@example.com\r\n{ann}"),
        1,
    ));
    world.change(
        &world.on(15),
        Scope::ThisAndFollowing,
        &EventFields {
            attendees: Some(AttendeesEdit {
                before: vec![AttendeeInput {
                    address: "ann@example.org".into(),
                    name: None,
                    role: AttendeeRole::Required,
                }],
                after: Vec::new(),
            }),
            ..EventFields::default()
        },
    );
    world.push();
    let server = world.on_server();
    assert_eq!(server.len(), 2);
    assert_eq!(server.join("").matches("ATTENDEE").count(), 1);
    assert!(notifies(&world.try_undo().outcome));
    world.push();
    assert!(notifies(&world.turn(Direction::Redo).outcome));
}

/// Attendees of the new Series alone make it a Meeting, so its refusal is
/// about them too.
#[test]
fn a_refused_new_series_with_attendees_reverts_no_other_change() {
    for direction in [Direction::Undo, Direction::Redo] {
        let world = meeting_world(SERIES);
        let other = world.seed("a@tca");
        let ann = AttendeeInput {
            address: "ann@example.org".into(),
            name: None,
            role: AttendeeRole::Required,
        };
        world.change(
            &world.on(15),
            Scope::ThisAndFollowing,
            &EventFields {
                attendees: Some(AttendeesEdit {
                    before: Vec::new(),
                    after: vec![ann],
                }),
                ..EventFields::default()
            },
        );
        world.push();
        // The Undo deletes the new Series last, the Redo creates it first.
        let mut write = 2;
        if direction == Direction::Redo {
            world.undo();
            world.push();
            write = 1;
        }
        world.settled();
        world.turn(direction);
        world.retitle(&other, "Retro");
        *lock(&world.shelf.fault_at) = write;
        *lock(&world.shelf.fault) = Some(Fault::Forbidden);
        world.push();
        assert_eq!(
            world.conflicts(),
            [tca_core::pending::SCHEDULING_REFUSED],
            "{direction:?}"
        );
        world.push();
        assert!(world.on_server().join("").contains("SUMMARY:Retro"));
    }
}

const THEIRS: &str = "ORGANIZER:mailto:ann@example.org\r\n\
    ATTENDEE;PARTSTAT=NEEDS-ACTION:mailto:me@example.com\r\n\
    ATTENDEE;PARTSTAT=ACCEPTED:mailto:ann@example.org\r\n";

#[test]
fn a_reply_and_a_deleted_invitation_are_explained_once() {
    let world = meeting_world(&vevent("m@tca", &format!("SUMMARY:Review\r\n{THEIRS}")));
    let own = world.seed("a@tca");
    world.retitle(&own, "Retro");
    let id = world.id("m@tca");
    contract::reply_event(
        &mut lock(&world.store),
        &id,
        contract::Partstat::Accepted,
        Scope::All,
        "UTC",
    )
    .unwrap();
    world.push();
    world.delete(&id);
    assert_eq!(world.undoable(), Some(ActionKind::DeleteInvitation));
    assert_eq!(world.refused(), Refusal::Unsupported);
    assert_eq!(world.undoable(), Some(ActionKind::Reply));
    assert_eq!(world.refused(), Refusal::Unsupported);
    world.undo();
    assert_eq!(world.shown(), ["Standup"]);
}

#[test]
fn an_import_keeps_the_meetings_of_others_it_brought() {
    let world = world();
    let theirs = vevent("i@tca", &format!("SUMMARY:Theirs\r\n{THEIRS}"));
    let own = vevent("o@tca", "SUMMARY:Mine\r\n");
    let from = own.find("BEGIN:VEVENT").unwrap();
    let to = own.find("END:VCALENDAR").unwrap();
    let file = theirs.replace("END:VCALENDAR", &format!("{}END:VCALENDAR", &own[from..to]));
    contract::import_ics(
        &mut lock(&world.store),
        world.cal.raw(),
        file.as_bytes(),
        "UTC",
    )
    .unwrap();
    world.push();
    let outcome = world.try_undo().outcome;
    assert!(
        matches!(
            outcome,
            UndoOutcome::Partly {
                turned: 1,
                kept: 1,
                reason: Some(Refusal::Unsupported),
                ..
            }
        ),
        "{outcome:?}"
    );
    assert_eq!(world.shown(), ["Theirs"]);
}
