// Copyright 2026 hrzlgnm
// SPDX-License-Identifier: MIT

//! Booking Time entries from Events (issue #44, decisions
//! #17, #18, #26, #27) against a fake Clockodo on this machine, asserted on
//! the JSON the UI receives.

mod support;

use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex};

use support::http::{Handle, Http, Reply};

use jiff::Timestamp;
use keyring_core::{CredentialStore, mock};
use serde_json::{Value, json};
use tca_core::{
    api::{self, ErrorKind},
    store::{NewAccount, Store},
    tracking::{
        self, AbsenceBooking, Booking, Choice, EntryEdit,
        clockodo::{NewAbsence, TimeTracker, TrackerError},
        store::StoredTimeEntry,
        views::{self, TimeEntrySnapshot, TimeTrackingRangeQuery},
    },
};
use url::Url;

const ME: &str = r#"{"data":{"id":42,"name":"Ada Lovelace","email":"ada@example.org"}}"#;

const CUSTOMERS: &str = r#"{"paging":{"items_per_page":5000,"current_page":1,"count_pages":1,"count_items":2},
"data":[{"id":1,"name":"Acme","active":true,"billable_default":true,"service_assignments":[5]},
        {"id":2,"name":"Globex","active":true,"billable_default":false,"service_assignments":[]}]}"#;
const PROJECTS: &str = r#"{"paging":{"items_per_page":5000,"current_page":1,"count_pages":1,"count_items":1},
"data":[{"id":10,"customers_id":1,"name":"tca","active":true,"completed":false,"billable_default":true,"count_subprojects":0,"service_assignments":[]}]}"#;
const SUBPROJECTS: &str = r#"{"paging":{"items_per_page":5000,"current_page":1,"count_pages":1,"count_items":0},"data":[]}"#;
const SERVICES: &str = r#"{"paging":{"items_per_page":5000,"current_page":1,"count_pages":1,"count_items":2},
"data":[{"id":5,"name":"Meetings","active":true},{"id":6,"name":"Development","active":true}]}"#;

/// The entry Clockodo made from the Standup booking, billable as the
/// server decided (not as asked).
const CREATED: &str = r#"{"entry":{"id":900,"customers_name":"Acme","projects_name":"tca","services_name":"Meetings",
"customers_id":1,"projects_id":10,"services_id":5,"billable":0,
"time_since":"2026-12-14T08:00:00Z","time_until":"2026-12-14T08:15:00Z",
"duration":900,"text":"Standup","time_insert":"2026-12-14T08:20:00Z"}}"#;

/// The four picker lists, in the order the core asks for them, then the
/// span as Clockodo lists it just before the POST.
const PICKERS: [(&str, &str); 5] = [
    ("200 OK", CUSTOMERS),
    ("200 OK", PROJECTS),
    ("200 OK", SUBPROJECTS),
    ("200 OK", SERVICES),
    ("200 OK", NOTHING),
];

/// A one-off Event in Berlin time: Dec 14, 09:00–09:15 CET, in Meetings.
const STANDUP: &str = "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//tca//tests//EN\r\n\
BEGIN:VEVENT\r\nUID:standup@tca\r\nDTSTAMP:20261201T000000Z\r\n\
DTSTART;TZID=Europe/Berlin:20261214T090000\r\nDTEND;TZID=Europe/Berlin:20261214T091500\r\n\
CATEGORIES:Meetings\r\nSUMMARY:Standup\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n";

/// A weekly UTC Series from Dec 15, led by Development.
const SERIES: &str = "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//tca//tests//EN\r\n\
BEGIN:VEVENT\r\nUID:weekly@tca\r\nDTSTAMP:20261201T000000Z\r\n\
DTSTART:20261215T100000Z\r\nDTEND:20261215T110000Z\r\nRRULE:FREQ=WEEKLY;COUNT=4\r\n\
CATEGORIES:Development,Meetings\r\nSUMMARY:Weekly\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n";

/// Another one-off Event titled like the Standup, on Dec 16, in the same
/// Category spelled in lower case.
const STANDUP_AGAIN: &str = "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//tca//tests//EN\r\n\
BEGIN:VEVENT\r\nUID:standup-2@tca\r\nDTSTAMP:20261201T000000Z\r\n\
DTSTART:20261216T080000Z\r\nDTEND:20261216T081500Z\r\n\
CATEGORIES:meetings\r\nSUMMARY:Standup\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n";

/// Answers each request in turn with `(status, body)`, handing each raw
/// request (headers and body) back. An Absences GET is answered out of
/// band with `auto_absences` while that is set, without consuming a
/// scripted reply and without entering the request log: the guard reads
/// Absences before every booking, and a test that doesn't script them
/// shouldn't have every later reply misaligned. Tests that script Absences
/// pass `None`.
fn fake_clockodo_gated(
    replies: Vec<(&'static str, &'static str)>,
    pause_at: Option<usize>,
    auto_absences: Option<&'static str>,
) -> (Url, Receiver<String>, Option<Sender<()>>, Handle) {
    let (sent, received) = channel();
    let (release, wait) = channel();
    let replies = Mutex::new(replies.into_iter());
    let wait = Mutex::new(wait);
    let index = std::sync::atomic::AtomicUsize::new(0);
    let server = Http::serve_with(move |exchange| {
        let request = exchange.request().raw().to_owned();
        let (status, body) = if request.starts_with("GET /api/v4/absences")
            && let Some(body) = auto_absences
        {
            ("200 OK", body)
        } else if request.starts_with("GET /api/targethours") {
            // Best-effort as well (#601).
            ("200 OK", r#"{"targethours":[]}"#)
        } else if request.starts_with("GET /api/v2/usersNonbusinessDays") {
            // Best-effort beside every refresh (#600): never scripted here.
            (
                "200 OK",
                r#"{"paging":{"current_page":1,"count_pages":1},"data":[]}"#,
            )
        } else {
            let next = replies.lock().unwrap().next()?;
            let _ = sent.send(request);
            let current = index.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            if pause_at == Some(current) {
                let _ = wait.lock().unwrap().recv();
            }
            next
        };
        // A request that never gets an answer: the connection drops.
        if status == "DROP" {
            return None;
        }
        let status = status.split_whitespace().next().unwrap().parse().unwrap();
        Some(Reply::new(status, body).header("Content-Type", "application/json"))
    });
    let base = Url::parse(&format!("{}api/", server.url())).unwrap();
    (base, received, pause_at.map(|_| release), server)
}

/// The request's first line and its JSON body, if any.
fn line_and_body(request: &str) -> (String, Value) {
    let line = request.lines().next().unwrap_or_default().to_owned();
    let body = request
        .split_once("\r\n\r\n")
        .map(|(_, body)| body)
        .filter(|body| !body.is_empty())
        .map(|body| serde_json::from_str(body).unwrap())
        .unwrap_or(Value::Null);
    (line, body)
}

/// tca's configured application identifier (`tauri.conf.json`).
const APP_ID: &str = "com.github.hrzlgnm.tca";

struct Fixture {
    _dir: tempfile::TempDir,
    store: Mutex<Store>,
    tracker: TimeTracker,
    requests: Receiver<String>,
    release: Option<Sender<()>>,
    _server: Handle,
}

/// A store holding the Standup, the weekly Series and a second Standup,
/// with Clockodo connected; `replies` answer the requests after the login.
fn fixture(replies: Vec<(&'static str, &'static str)>) -> Fixture {
    fixture_me(replies, ME)
}

fn fixture_me(replies: Vec<(&'static str, &'static str)>, me: &'static str) -> Fixture {
    fixture_me_gated(replies, me, None)
}

fn fixture_gated(replies: Vec<(&'static str, &'static str)>, pause_at: usize) -> Fixture {
    fixture_me_gated(replies, ME, Some(pause_at))
}

fn fixture_me_gated(
    replies: Vec<(&'static str, &'static str)>,
    me: &'static str,
    pause_at: Option<usize>,
) -> Fixture {
    fixture_with(replies, me, pause_at, Some(NO_ABSENCES))
}

/// A fixture whose Absences reads are scripted like every other request:
/// for the tests that assert what the Absence guard fetched or cached.
fn fixture_scripted(replies: Vec<(&'static str, &'static str)>) -> Fixture {
    fixture_with(replies, ME, None, None)
}

fn fixture_with(
    replies: Vec<(&'static str, &'static str)>,
    me: &'static str,
    pause_at: Option<usize>,
    auto_absences: Option<&'static str>,
) -> Fixture {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(&dir.path().join("tca.db")).unwrap();
    let account = store
        .add_account(&NewAccount {
            base_url: "https://dav.example.org/".into(),
            username: "me@example.org".into(),
            email_address: "Work".into(),
        })
        .unwrap();
    let cal = store
        .add_calendar(account, "/dav/calendars/me/work/", "Work")
        .unwrap();
    for (href, raw) in [
        ("/dav/calendars/me/work/standup.ics", STANDUP),
        ("/dav/calendars/me/work/weekly.ics", SERIES),
        ("/dav/calendars/me/work/standup-2.ics", STANDUP_AGAIN),
    ] {
        store
            .record_server_copy(cal, href, Some("\"1\""), raw.as_bytes())
            .unwrap();
    }
    let (base, requests, release, server) = fake_clockodo_gated(
        [vec![("200 OK", me)], replies].concat(),
        pause_at,
        auto_absences,
    );
    let keyring: Arc<CredentialStore> = mock::Store::new().unwrap();
    let tracker = TimeTracker::new(Some(keyring), base, APP_ID);
    let store = Mutex::new(store);
    tracker
        .connect(&store, "ada@example.org", "secret-key")
        .unwrap();
    requests.recv().unwrap(); // the login
    Fixture {
        _dir: dir,
        store,
        tracker,
        requests,
        release,
        _server: server,
    }
}

/// Booking the Standup, in Meetings, as Acme › tca › Meetings, billable,
/// at its own time.
fn standup_booking() -> Booking {
    Booking {
        category: Some("Meetings".into()),
        choice: Choice {
            customer_id: 1,
            project_id: Some(10),
            subproject_id: None,
            service_id: 5,
            billable: true,
        },
        start: "2026-12-14T08:00:00Z".into(),
        end: "2026-12-14T08:15:00Z".into(),
        text: "Standup".into(),
        zone: "UTC".into(),
        covered: Vec::new(),
    }
}

fn week() -> TimeTrackingRangeQuery {
    TimeTrackingRangeQuery {
        from_date: "2026-12-14".into(),
        to_date: "2026-12-20".into(),
        display_zone: "Europe/Berlin".into(),
    }
}

fn json_of(value: impl serde::Serialize) -> Value {
    serde_json::to_value(value).unwrap()
}

#[test]
fn customer_booking_preferences_keep_project_and_service_defaults_independent() {
    let picker_round = PICKERS[..4].to_vec();
    let f = fixture([picker_round.clone(), picker_round.clone(), picker_round].concat());

    tracking::set_customer_project_default(&f.tracker, &f.store, 1, Some(10)).unwrap();
    tracking::set_customer_service_default(&f.tracker, &f.store, 1, 6).unwrap();
    tracking::set_customer_hidden_from_picker(&f.tracker, &f.store, 1, true).unwrap();

    let preference = tracking::customer_booking_preferences(&f.store)
        .unwrap()
        .into_iter()
        .find(|one| one.customer_id == 1)
        .unwrap();
    assert_eq!(preference.customer, "Acme");
    assert!(preference.project_default_set);
    assert_eq!(preference.project_id, Some(10));
    assert_eq!(preference.project.as_deref(), Some("tca"));
    assert_eq!(preference.service_id, Some(6));
    assert_eq!(preference.service.as_deref(), Some("Development"));
    assert!(preference.hidden_from_picker);

    tracking::set_customer_project_default(&f.tracker, &f.store, 1, None).unwrap();
    let preference = tracking::customer_booking_preferences(&f.store)
        .unwrap()
        .into_iter()
        .find(|one| one.customer_id == 1)
        .unwrap();
    assert!(preference.project_default_set);
    assert_eq!(preference.project_id, None);
    assert_eq!(preference.service_id, Some(6));
    assert!(preference.hidden_from_picker);

    tracking::clear_customer_project_default(&f.store, 1).unwrap();
    let preference = tracking::customer_booking_preferences(&f.store)
        .unwrap()
        .into_iter()
        .find(|one| one.customer_id == 1)
        .unwrap();
    assert!(!preference.project_default_set);
    assert_eq!(preference.service_id, Some(6));
    assert!(preference.hidden_from_picker);
    assert!(
        f.requests
            .try_iter()
            .all(|request| request.starts_with("GET ")),
        "local preferences must never be written to Clockodo"
    );
}

#[test]
fn customer_booking_defaults_reject_projects_from_another_customer_and_unknown_services() {
    let picker_round = PICKERS[..4].to_vec();
    let f = fixture([picker_round.clone(), picker_round].concat());

    let project_error =
        tracking::set_customer_project_default(&f.tracker, &f.store, 2, Some(10)).unwrap_err();
    assert_eq!(project_error.kind, ErrorKind::Validation);
    let service_error =
        tracking::set_customer_service_default(&f.tracker, &f.store, 1, 999).unwrap_err();
    assert_eq!(service_error.kind, ErrorKind::Validation);
    assert!(
        tracking::customer_booking_preferences(&f.store)
            .unwrap()
            .is_empty()
    );
}

#[test]
fn customer_booking_preferences_are_login_scoped_and_hidden_customers_leave_booking_pickers() {
    let picker_round = PICKERS[..4].to_vec();
    let f = fixture([picker_round, vec![("200 OK", ME), ("200 OK", ME)]].concat());
    tracking::set_customer_project_default(&f.tracker, &f.store, 1, Some(10)).unwrap();
    tracking::set_customer_hidden_from_picker(&f.tracker, &f.store, 1, true).unwrap();

    let booking_pickers = tracking::booking_pickers(&f.tracker, &f.store).unwrap();
    assert_eq!(
        booking_pickers
            .customers
            .iter()
            .map(|customer| customer.id)
            .collect::<Vec<_>>(),
        [2]
    );
    assert!(booking_pickers.projects.is_empty());
    assert_eq!(
        tracking::customer_booking_preferences(&f.store)
            .unwrap()
            .iter()
            .find(|preference| preference.customer_id == 1)
            .unwrap()
            .project_id,
        Some(10)
    );

    f.tracker
        .connect(&f.store, "ada@example.org", "reauthenticated")
        .unwrap();
    assert_eq!(
        tracking::customer_booking_preferences(&f.store)
            .unwrap()
            .len(),
        1,
        "same-login reauthentication preserves its local preferences"
    );

    f.tracker
        .connect(&f.store, "ada@work.example", "replacement")
        .unwrap();
    assert!(
        tracking::customer_booking_preferences(&f.store)
            .unwrap()
            .is_empty()
    );
}

#[test]
fn disconnecting_discards_customer_booking_preferences_even_after_same_login_reconnects() {
    let f = fixture([PICKERS[..4].to_vec(), vec![("200 OK", ME)]].concat());
    tracking::set_customer_hidden_from_picker(&f.tracker, &f.store, 1, true).unwrap();
    f.tracker.disconnect(&f.store).unwrap();
    assert_eq!(
        tracking::customer_booking_preferences(&f.store)
            .unwrap_err()
            .kind,
        ErrorKind::NeedsLogin
    );

    f.tracker
        .connect(&f.store, "ada@example.org", "reconnected")
        .unwrap();
    assert!(
        tracking::customer_booking_preferences(&f.store)
            .unwrap()
            .is_empty()
    );
}

#[test]
fn customer_booking_preferences_survive_reopening_the_local_store() {
    let f = fixture(PICKERS[..4].to_vec());
    tracking::set_customer_project_default(&f.tracker, &f.store, 1, None).unwrap();
    let Fixture { _dir, store, .. } = f;
    drop(store);

    let reopened = Mutex::new(Store::open(&_dir.path().join("tca.db")).unwrap());
    let preference = tracking::customer_booking_preferences(&reopened)
        .unwrap()
        .into_iter()
        .find(|one| one.customer_id == 1)
        .unwrap();
    assert!(preference.project_default_set);
    assert_eq!(preference.project_id, None);
}

#[test]
fn a_hidden_customer_still_books() {
    let picker_round = PICKERS[..4].to_vec();
    let f = fixture([picker_round, PICKERS.to_vec(), vec![("200 OK", CREATED)]].concat());
    tracking::set_customer_hidden_from_picker(&f.tracker, &f.store, 1, true).unwrap();

    let booked = tracking::book(&f.tracker, &f.store, &standup_booking()).unwrap();
    assert_eq!(booked.entry.customer_id, Some(1));
}

#[test]
fn a_preference_save_cannot_commit_after_reconnecting_as_the_same_login() {
    let server = Http::serve_with(|exchange| match exchange.index() {
        0 => Some(Reply::json(ME)),
        // The reconnect stores fresher metadata for the same user: only
        // the generation changed, which is a save error, not a login one.
        2 => Some(Reply::json(ME_LOCKED)),
        1 => {
            exchange.hold();
            Some(Reply::json(CUSTOMERS))
        }
        3 => Some(Reply::json(PROJECTS)),
        4 => Some(Reply::json(SUBPROJECTS)),
        5 => Some(Reply::json(SERVICES)),
        _ => Some(Reply::new(500, "")),
    });
    let base = Url::parse(&format!("{}api/", server.url())).unwrap();

    let dir = tempfile::tempdir().unwrap();
    let store = Mutex::new(Store::open(&dir.path().join("tca.db")).unwrap());
    let keyring: Arc<CredentialStore> = mock::Store::new().unwrap();
    let tracker = TimeTracker::new(Some(keyring), base, APP_ID);
    tracker
        .connect(&store, "ada@example.org", "secret-key")
        .unwrap();

    std::thread::scope(|scope| {
        let saving =
            scope.spawn(|| tracking::set_customer_project_default(&tracker, &store, 1, Some(10)));
        server
            .arrival_timeout(std::time::Duration::from_secs(5))
            .unwrap();
        tracker.disconnect(&store).unwrap();
        tracker
            .connect(&store, "ada@example.org", "secret-key")
            .unwrap();
        server.release();
        let error = saving.join().unwrap().unwrap_err();
        assert_eq!(error.kind, ErrorKind::Validation);
        assert!(error.message.contains("reconnected"));
    });
    assert!(
        tracking::customer_booking_preferences(&store)
            .unwrap()
            .is_empty()
    );
}

#[test]
fn a_preference_save_after_reconnecting_as_another_login_needs_login() {
    const ME_OTHER: &str =
        r#"{"data":{"id":43,"name":"Grace Hopper","email":"grace@example.org"}}"#;
    let server = Http::serve_with(|exchange| match exchange.index() {
        0 => Some(Reply::json(ME)),
        1 => {
            exchange.hold();
            Some(Reply::json(CUSTOMERS))
        }
        2 => Some(Reply::json(ME_OTHER)),
        3 => Some(Reply::json(PROJECTS)),
        4 => Some(Reply::json(SUBPROJECTS)),
        5 => Some(Reply::json(SERVICES)),
        _ => Some(Reply::new(500, "")),
    });
    let base = Url::parse(&format!("{}api/", server.url())).unwrap();

    let dir = tempfile::tempdir().unwrap();
    let store = Mutex::new(Store::open(&dir.path().join("tca.db")).unwrap());
    let keyring: Arc<CredentialStore> = mock::Store::new().unwrap();
    let tracker = TimeTracker::new(Some(keyring), base, APP_ID);
    tracker
        .connect(&store, "ada@example.org", "secret-key")
        .unwrap();

    std::thread::scope(|scope| {
        let saving =
            scope.spawn(|| tracking::set_customer_project_default(&tracker, &store, 1, Some(10)));
        server
            .arrival_timeout(std::time::Duration::from_secs(5))
            .unwrap();
        tracker.disconnect(&store).unwrap();
        tracker
            .connect(&store, "grace@example.org", "other-key")
            .unwrap();
        server.release();
        let error = saving.join().unwrap().unwrap_err();
        assert_eq!(error.kind, ErrorKind::NeedsLogin);
        assert!(error.message.contains("changed"), "{}", error.message);
    });
    assert!(
        tracking::customer_booking_preferences(&store)
            .unwrap()
            .is_empty()
    );
}

#[test]
fn booking_an_event_posts_one_entry_and_caches_it() {
    let f = fixture([PICKERS.to_vec(), vec![("200 OK", CREATED)]].concat());

    let booked = tracking::book(&f.tracker, &f.store, &standup_booking()).unwrap();

    // The picker lists are checked first, active ones only.
    for path in [
        "GET /api/v3/customers?",
        "GET /api/v4/projects?",
        "GET /api/v3/subprojects?",
        "GET /api/v4/services?",
    ] {
        let request = f.requests.recv().unwrap();
        assert!(request.starts_with(path), "{request}");
        assert!(request.contains("filter%5Bactive%5D=true"), "{request}");
    }
    // The span as it is, so a lost answer can be told apart from it.
    assert!(
        f.requests
            .recv()
            .unwrap()
            .starts_with("GET /api/v2/entries?")
    );
    let (line, body) = line_and_body(&f.requests.recv().unwrap());
    assert!(line.starts_with("POST /api/v2/entries "), "{line}");
    assert_eq!(
        body,
        json!({
            "customers_id": 1,
            "projects_id": 10,
            "subprojects_id": null,
            "services_id": 5,
            "billable": 1,
            "time_since": "2026-12-14T08:00:00Z",
            "time_until": "2026-12-14T08:15:00Z",
            "text": "Standup",
        })
    );

    // What Clockodo stored, with billable as it decided and names from
    // the picker lists.
    assert_eq!(
        json_of(&booked),
        json!({
            "entry": {
                "id": 900,
                "start": "2026-12-14T08:00:00Z",
                "end": "2026-12-14T08:15:00Z",
                "customer": "Acme",
                "project": "tca",
                "service": "Meetings",
                "text": "Standup",
                "billable": false,
                "clipped": false,
                "customerId": 1,
                "projectId": 10,
                "subprojectId": Value::Null,
                "serviceId": 5,
            },
            "undo": 1,
        })
    );

    // The entry is in the lane before any refresh: the tracked marker is
    // derived from it, not stored.
    let range = json_of(views::get_time_tracking_range(&f.store.lock().unwrap(), &week()).unwrap());
    assert_eq!(range["timeEntries"][0]["id"], 900);
}

/// Booking with no Occurrence involved (#126): the entry posts the same
/// way, lands in the lane, writes no Tracking mapping and no Event
/// relation — and the choice becomes the last-used one a manual booking
/// starts from.
#[test]
fn booking_without_an_event_posts_an_unlinked_entry_and_remembers_the_choice() {
    let f = fixture([PICKERS.to_vec(), vec![("200 OK", CREATED)]].concat());

    let manual = Booking {
        category: None,
        choice: Choice {
            customer_id: 1,
            project_id: Some(10),
            subproject_id: None,
            service_id: 5,
            billable: true,
        },
        start: "2026-12-14T08:00:00Z".into(),
        end: "2026-12-14T08:15:00Z".into(),
        text: String::new(),
        zone: "UTC".into(),
        covered: Vec::new(),
    };
    let booked = tracking::book(&f.tracker, &f.store, &manual).unwrap();
    assert_eq!(booked.entry.id, 900);

    // The entry is in the lane; no Tracking mapping was stored for an
    // Event.
    let range = json_of(views::get_time_tracking_range(&f.store.lock().unwrap(), &week()).unwrap());
    assert_eq!(range["timeEntries"][0]["id"], 900);
    assert_eq!(
        tracking::suggestion(&f.store.lock().unwrap(), "Meetings").unwrap(),
        None
    );
    // The choice is remembered for the next manual booking.
    assert_eq!(
        tracking::last_used_choice(&f.store.lock().unwrap()).unwrap(),
        Some(manual.choice.clone())
    );
}

const ME_OTHER: &str = r#"{"data":{"id":43,"name":"Bob","email":"bob@example.org"}}"#;

/// The last-used choice belongs to the user who booked it: after
/// switching Clockodo accounts it reads as none (#126 review).
#[test]
fn the_last_used_choice_does_not_cross_clockodo_accounts() {
    let f = fixture(
        [
            PICKERS.to_vec(),
            vec![("200 OK", CREATED), ("200 OK", ME_OTHER)],
        ]
        .concat(),
    );
    let manual = Booking {
        category: None,
        choice: Choice {
            customer_id: 1,
            project_id: Some(10),
            subproject_id: None,
            service_id: 5,
            billable: true,
        },
        start: "2026-12-14T08:00:00Z".into(),
        end: "2026-12-14T08:15:00Z".into(),
        text: String::new(),
        zone: "UTC".into(),
        covered: Vec::new(),
    };
    tracking::book(&f.tracker, &f.store, &manual).unwrap();
    assert_eq!(
        tracking::last_used_choice(&f.store.lock().unwrap()).unwrap(),
        Some(manual.choice.clone())
    );
    f.tracker
        .connect(&f.store, "bob@example.org", "other-key")
        .unwrap();
    assert_eq!(
        tracking::last_used_choice(&f.store.lock().unwrap()).unwrap(),
        None
    );
}

/// An Event-based booking also becomes the last-used choice, so a manual
/// booking after it starts where the last booking left off (#126).
#[test]
fn an_event_booking_updates_the_last_used_choice() {
    let f = fixture([PICKERS.to_vec(), vec![("200 OK", CREATED)]].concat());
    let none_yet = tracking::last_used_choice(&f.store.lock().unwrap()).unwrap();
    assert_eq!(none_yet, None);

    tracking::book(&f.tracker, &f.store, &standup_booking()).unwrap();
    assert_eq!(
        tracking::last_used_choice(&f.store.lock().unwrap()).unwrap(),
        Some(standup_booking().choice)
    );
}

const UPDATED: &str = r#"{"entry":{"id":900,"customers_id":1,"projects_id":10,"services_id":5,
"billable":0,"time_since":"2026-12-14T09:00:00Z","time_until":"2026-12-14T09:45:00Z",
"duration":2700,"text":"Standup notes","time_insert":"2026-12-14T08:20:00Z"}}"#;

const ONE_ENTRY: &str = r#"{"paging":{"items_per_page":1000,"current_page":1,"count_pages":1,"count_items":1},
"entries":[{"id":900,"customers_id":1,"projects_id":10,"services_id":5,"billable":0,
"time_since":"2026-12-14T09:00:00Z","time_until":"2026-12-14T09:45:00Z","duration":2700,
"text":"Standup notes","time_insert":"2026-12-14T08:20:00Z"}]}"#;

/// The edited entry as Clockodo returns it, echoing a multiline text (#510).
const UPDATED_MULTILINE: &str = r#"{"entry":{"id":900,"customers_id":1,"projects_id":10,"services_id":5,
"billable":0,"time_since":"2026-12-14T09:00:00Z","time_until":"2026-12-14T09:45:00Z",
"duration":2700,"text":"First line\nSecond line","time_insert":"2026-12-14T08:20:00Z"}}"#;

/// The entry as Clockodo holds it after the multiline booking (#510).
const CURRENT_ENTRY_MULTILINE: &str = r#"{"paging":{"items_per_page":1000,"current_page":1,"count_pages":1,"count_items":1},
"entries":[{"id":900,"customers_name":"Acme","projects_name":"tca","services_name":"Meetings",
"customers_id":1,"projects_id":10,"services_id":5,"billable":0,
"time_since":"2026-12-14T08:00:00Z","time_until":"2026-12-14T08:15:00Z","duration":900,
"text":"First line\nSecond line","time_insert":"2026-12-14T08:20:00Z"}]}"#;

const CURRENT_ENTRY: &str = r#"{"paging":{"items_per_page":1000,"current_page":1,"count_pages":1,"count_items":1},
"entries":[{"id":900,"customers_name":"Acme","projects_name":"tca","services_name":"Meetings",
"customers_id":1,"projects_id":10,"services_id":5,"billable":0,
"time_since":"2026-12-14T08:00:00Z","time_until":"2026-12-14T08:15:00Z","duration":900,
"text":"Standup","time_insert":"2026-12-14T08:20:00Z"}]}"#;

const CHANGED_ENTRY: &str = r#"{"paging":{"items_per_page":1000,"current_page":1,"count_pages":1,"count_items":1},
"entries":[{"id":900,"customers_name":"Acme","projects_name":"tca","services_name":"Meetings",
"customers_id":1,"projects_id":10,"services_id":5,"billable":1,
"time_since":"2026-12-14T08:00:00Z","time_until":"2026-12-14T08:15:00Z","duration":900,
"text":"Changed in Clockodo","time_insert":"2026-12-14T08:20:00Z"}]}"#;

/// Editing the Standup's entry: new time, text and billable, same ids.
fn standup_edit() -> EntryEdit {
    EntryEdit {
        entry_id: 900,
        expected: TimeEntrySnapshot {
            id: 900,
            start: "2026-12-14T08:00:00Z".into(),
            end: "2026-12-14T08:15:00Z".into(),
            customer: "Acme".into(),
            project: Some("tca".into()),
            service: "Meetings".into(),
            text: Some("Standup".into()),
            billable: false,
            customer_id: Some(1),
            project_id: Some(10),
            subproject_id: None,
            service_id: Some(5),
        },
        choice: Choice {
            customer_id: 1,
            project_id: Some(10),
            subproject_id: None,
            service_id: 5,
            billable: false,
        },
        start: "2026-12-14T09:00:00Z".into(),
        end: "2026-12-14T09:45:00Z".into(),
        text: "Standup notes".into(),
        zone: "UTC".into(),
        covered: Vec::new(),
    }
}

/// Caches one entry directly, as a refresh would have.
fn seed_entry(f: &Fixture, id: i64, since: &str, until: &str) -> TimeEntrySnapshot {
    let entry = StoredTimeEntry {
        id,
        since: since.parse::<Timestamp>().unwrap().as_second(),
        until: until.parse::<Timestamp>().unwrap().as_second(),
        customer: "Acme".into(),
        project: Some("tca".into()),
        service: "Meetings".into(),
        text: Some("Standup".into()),
        billable: false,
        customer_id: Some(1),
        project_id: Some(10),
        subproject_id: None,
        service_id: Some(5),
    };
    f.store
        .lock()
        .unwrap()
        .replace_time_entries(i64::MIN..i64::MAX, std::slice::from_ref(&entry))
        .unwrap();
    snapshot(&entry)
}

fn snapshot(entry: &StoredTimeEntry) -> TimeEntrySnapshot {
    let utc = |seconds: i64| {
        Timestamp::from_second(seconds)
            .unwrap()
            .strftime("%Y-%m-%dT%H:%M:%SZ")
            .to_string()
    };
    TimeEntrySnapshot {
        id: entry.id,
        start: utc(entry.since),
        end: utc(entry.until),
        customer: entry.customer.clone(),
        project: entry.project.clone(),
        service: entry.service.clone(),
        text: entry.text.clone(),
        billable: entry.billable,
        customer_id: entry.customer_id,
        project_id: entry.project_id,
        subproject_id: entry.subproject_id,
        service_id: entry.service_id,
    }
}

/// Editing an entry writes only its fields: the Event keeps its Tracking
/// mapping, and the last-used choice does not move (#126 editing layer).
#[test]
fn editing_a_time_entry_updates_only_its_fields() {
    let picker_lists: Vec<(&str, &str)> = PICKERS[..4].to_vec();
    let f = fixture(
        [
            PICKERS.to_vec(),
            vec![("200 OK", CREATED)],
            picker_lists,
            vec![("200 OK", CURRENT_ENTRY), ("200 OK", UPDATED)],
        ]
        .concat(),
    );
    tracking::book(&f.tracker, &f.store, &standup_booking()).unwrap();
    while f.requests.try_recv().is_ok() {}

    let edited = tracking::update_time_entry(&f.tracker, &f.store, &standup_edit()).unwrap();
    let requests = f.requests.try_iter().collect::<Vec<_>>();
    let entry_check = requests
        .iter()
        .find(|request| request.starts_with("GET /api/v2/entries?"))
        .unwrap();
    assert!(entry_check.contains("enhanced_list=1"), "{entry_check}");
    let put = requests.into_iter().find(|r| r.contains("PUT")).unwrap();
    assert!(put.starts_with("PUT /api/v2/entries/900"), "{put}");
    assert_eq!(edited.entry.text.as_deref(), Some("Standup notes"));
    assert!(!edited.entry.billable);

    let range = json_of(views::get_time_tracking_range(&f.store.lock().unwrap(), &week()).unwrap());
    let entry = &range["timeEntries"][0];
    assert_eq!(entry["text"], "Standup notes");
    assert_eq!(entry["start"], "2026-12-14T09:00:00Z");
    assert_eq!(entry["customerId"], 1);
    assert_eq!(entry["billable"], false);
    // The mapping still suggests the booked choice, and the last-used
    // choice is the booking's, not the edit's.
    let suggested = tracking::suggestion(&f.store.lock().unwrap(), "Meetings")
        .unwrap()
        .unwrap();
    assert!(suggested.choice.billable);
    assert_eq!(
        tracking::last_used_choice(&f.store.lock().unwrap()).unwrap(),
        Some(standup_booking().choice)
    );
}

/// A multiline text keeps its lines end to end: only the edges are
/// trimmed, on the way to Clockodo and back through the cache (#510).
#[test]
fn a_multiline_text_round_trips_through_booking_and_editing() {
    let picker_lists: Vec<(&str, &str)> = PICKERS[..4].to_vec();
    let f = fixture(
        [
            PICKERS.to_vec(),
            vec![("200 OK", CREATED)],
            picker_lists,
            vec![
                ("200 OK", CURRENT_ENTRY_MULTILINE),
                ("200 OK", UPDATED_MULTILINE),
            ],
        ]
        .concat(),
    );

    // Booking: the posted text has its inside lines and no edge whitespace.
    let booking = Booking {
        text: "  First line\nSecond line  \n".into(),
        ..standup_booking()
    };
    tracking::book(&f.tracker, &f.store, &booking).unwrap();
    for _ in 0..4 {
        f.requests.recv().unwrap(); // the picker lists
    }
    f.requests.recv().unwrap(); // the span as it is
    let (line, body) = line_and_body(&f.requests.recv().unwrap());
    assert!(line.starts_with("POST /api/v2/entries "), "{line}");
    assert_eq!(body["text"], "First line\nSecond line");

    // Editing: the PUT carries the lines, and the cache returns them.
    let mut edit = standup_edit();
    edit.expected.text = Some("First line\nSecond line".into());
    edit.text = "  First line\nSecond line  \n".into();
    let edited = tracking::update_time_entry(&f.tracker, &f.store, &edit).unwrap();
    let requests = f.requests.try_iter().collect::<Vec<_>>();
    let put = requests.into_iter().find(|r| r.contains("PUT")).unwrap();
    let (line, body) = line_and_body(&put);
    assert!(line.starts_with("PUT /api/v2/entries/900"), "{line}");
    assert_eq!(body["text"], "First line\nSecond line");
    assert_eq!(
        edited.entry.text.as_deref(),
        Some("First line\nSecond line")
    );

    let range = json_of(views::get_time_tracking_range(&f.store.lock().unwrap(), &week()).unwrap());
    assert_eq!(range["timeEntries"][0]["text"], "First line\nSecond line");
}

/// Clockodo wins if the entry changed after the lane loaded it: tca
/// rejects the write, refreshes this entry in the cache, and sends no PUT.
#[test]
fn an_entry_changed_after_loading_is_not_overwritten() {
    let f = fixture([PICKERS[..4].to_vec(), vec![("200 OK", CHANGED_ENTRY)]].concat());
    let expected = seed_entry(&f, 900, "2026-12-14T08:00:00Z", "2026-12-14T08:15:00Z");
    let edit = EntryEdit {
        expected,
        ..standup_edit()
    };

    let (kind, message) =
        error_of(tracking::update_time_entry(&f.tracker, &f.store, &edit).unwrap_err());
    assert_eq!(kind, ErrorKind::Validation);
    assert!(message.contains("changed in Clockodo"), "{message}");

    assert!(
        f.requests
            .try_iter()
            .all(|request| !request.starts_with("PUT "))
    );
    let range = json_of(views::get_time_tracking_range(&f.store.lock().unwrap(), &week()).unwrap());
    let entry = &range["timeEntries"][0];
    assert_eq!(entry["text"], "Changed in Clockodo");
    assert_eq!(entry["billable"], true);
    assert_eq!(entry["customer"], "Acme");
    assert_eq!(entry["project"], "tca");
    assert_eq!(entry["service"], "Meetings");
}

#[test]
fn an_old_edit_snapshot_cannot_overwrite_a_refreshed_entry() {
    let f = fixture(vec![]);
    let expected = seed_entry(&f, 900, "2026-12-14T08:00:00Z", "2026-12-14T08:15:00Z");
    let refreshed = StoredTimeEntry {
        id: 900,
        since: "2026-12-14T08:00:00Z"
            .parse::<Timestamp>()
            .unwrap()
            .as_second(),
        until: "2026-12-14T08:15:00Z"
            .parse::<Timestamp>()
            .unwrap()
            .as_second(),
        customer: "Acme".into(),
        project: Some("tca".into()),
        service: "Meetings".into(),
        text: Some("Changed by refresh".into()),
        billable: true,
        customer_id: Some(1),
        project_id: Some(10),
        subproject_id: None,
        service_id: Some(5),
    };
    f.store
        .lock()
        .unwrap()
        .replace_time_entries(i64::MIN..i64::MAX, std::slice::from_ref(&refreshed))
        .unwrap();
    let edit = EntryEdit {
        expected,
        ..standup_edit()
    };

    let (kind, message) =
        error_of(tracking::update_time_entry(&f.tracker, &f.store, &edit).unwrap_err());
    assert_eq!(kind, ErrorKind::Validation);
    assert!(message.contains("changed since it was loaded"), "{message}");
    assert!(f.requests.try_recv().is_err());
    assert_eq!(
        f.store
            .lock()
            .unwrap()
            .time_entries_overlapping(i64::MIN, i64::MAX)
            .unwrap()[0]
            .text
            .as_deref(),
        Some("Changed by refresh")
    );
}

#[test]
fn a_stale_read_does_not_reconcile_into_a_reconnected_users_cache() {
    let mut f = fixture_gated(
        [PICKERS[..4].to_vec(), vec![("200 OK", CHANGED_ENTRY)]].concat(),
        5,
    );
    let expected = seed_entry(&f, 900, "2026-12-14T08:00:00Z", "2026-12-14T08:15:00Z");
    let edit = EntryEdit {
        expected,
        ..standup_edit()
    };

    std::thread::scope(|scope| {
        let update = scope.spawn(|| tracking::update_time_entry(&f.tracker, &f.store, &edit));
        loop {
            let request = f.requests.recv().unwrap();
            if request.starts_with("GET /api/v2/entries") {
                break;
            }
        }

        let mut next = f.store.lock().unwrap().time_tracker().unwrap().unwrap();
        next.user_id = 43;
        next.user_name = "Grace Hopper".into();
        f.store
            .lock()
            .unwrap()
            .set_time_tracker_then(&next, false, || Ok::<(), tca_core::store::StoreError>(()))
            .unwrap();
        f.release.take().unwrap().send(()).unwrap();

        let (kind, message) = error_of(update.join().unwrap().unwrap_err());
        assert_eq!(kind, ErrorKind::Validation);
        assert!(message.contains("changed in Clockodo"), "{message}");
    });

    let cached = f
        .store
        .lock()
        .unwrap()
        .time_entries_overlapping(i64::MIN, i64::MAX)
        .unwrap();
    assert_eq!(cached[0].text.as_deref(), Some("Standup"));
    assert!(!cached[0].billable);
}

#[test]
fn a_booking_cannot_record_after_reconnecting_as_the_same_login() {
    // Reconnecting the same user bumps the connection generation: the
    // answer that comes back from the held POST belongs to the earlier
    // connection and must not enter the cache, even though the user id
    // is unchanged.
    let mut f = fixture_gated(
        [PICKERS.to_vec(), vec![("200 OK", CREATED), ("200 OK", ME)]].concat(),
        6,
    );

    std::thread::scope(|scope| {
        let booking = scope.spawn(|| tracking::book(&f.tracker, &f.store, &standup_booking()));
        loop {
            let request = f.requests.recv().unwrap();
            if request.starts_with("POST /api/v2/entries") {
                break;
            }
        }
        f.tracker.disconnect(&f.store).unwrap();
        f.tracker
            .connect(&f.store, "ada@example.org", "secret-key")
            .unwrap();
        f.release.take().unwrap().send(()).unwrap();

        let error = booking.join().unwrap().unwrap_err();
        assert_eq!(error.kind, ErrorKind::Validation);
        assert!(error.message.contains("reconnected"), "{}", error.message);
    });

    assert!(
        f.store
            .lock()
            .unwrap()
            .time_entries_overlapping(i64::MIN, i64::MAX)
            .unwrap()
            .is_empty(),
        "the previous login's entry was not recorded"
    );
}

/// Deleting an entry removes it from the lane; the tracked marker is
/// derived from the lane, so nothing else is left behind.
#[test]
fn deleting_a_time_entry_removes_it() {
    let f = fixture(
        [
            PICKERS.to_vec(),
            vec![
                ("200 OK", CREATED),
                ("200 OK", CURRENT_ENTRY),
                ("200 OK", "{}"),
            ],
        ]
        .concat(),
    );
    tracking::book(&f.tracker, &f.store, &standup_booking()).unwrap();

    tracking::delete_time_entry(&f.tracker, &f.store, 900, "UTC").unwrap();
    let range = json_of(views::get_time_tracking_range(&f.store.lock().unwrap(), &week()).unwrap());
    assert_eq!(range["timeEntries"].as_array().unwrap().len(), 0);
}

/// A DELETE whose answer is lost resyncs by fetching the entry by id:
/// a 404 there means it is deleted here too (#126 review).
#[test]
fn a_lost_delete_answer_resyncs_against_clockodo() {
    let f = fixture(
        [
            PICKERS.to_vec(),
            vec![
                ("200 OK", CREATED),
                ("200 OK", CURRENT_ENTRY),
                ("503 Service Unavailable", "{}"),
                (
                    "404 Not Found",
                    r#"{"error":{"message":"entry not found"}}"#,
                ),
            ],
        ]
        .concat(),
    );
    tracking::book(&f.tracker, &f.store, &standup_booking()).unwrap();
    tracking::delete_time_entry(&f.tracker, &f.store, 900, "UTC").unwrap();
    let range = json_of(views::get_time_tracking_range(&f.store.lock().unwrap(), &week()).unwrap());
    assert_eq!(range["timeEntries"].as_array().unwrap().len(), 0);
}

const ME_ROLLING: &str =
    r#"{"data":{"id":42,"name":"Ada Lovelace","email":"ada@example.org","edit_lock_dyn":1}}"#;

/// A rolling lock of one day makes yesterday's entry read-only today,
/// recomputed from the stored setting rather than frozen at connect.
#[test]
fn a_rolling_edit_lock_refuses_yesterdays_entry() {
    let f = fixture_me(vec![], ME_ROLLING);
    let day = |days_ago: i64| {
        (Timestamp::now() - jiff::Span::new().hours(24 * days_ago))
            .strftime("%Y-%m-%dT08:00:00Z")
            .to_string()
    };
    seed_entry(&f, 900, &day(1), &day(1).replace("T08:00", "T08:15"));
    let (kind, message) =
        error_of(tracking::update_time_entry(&f.tracker, &f.store, &standup_edit()).unwrap_err());
    assert_eq!(kind, ErrorKind::Validation);
    assert!(message.contains("edit lock"), "{message}");
}

/// A pre-existing multi-day entry is refused core-side, edit and delete.
#[test]
fn a_multi_day_entry_cannot_be_edited_or_deleted() {
    let f = fixture(vec![]);
    seed_entry(&f, 901, "2026-12-14T08:00:00Z", "2026-12-15T09:00:00Z");
    let edit = EntryEdit {
        entry_id: 901,
        ..standup_edit()
    };
    let (kind, message) =
        error_of(tracking::update_time_entry(&f.tracker, &f.store, &edit).unwrap_err());
    assert_eq!(kind, ErrorKind::Validation);
    assert!(message.contains("cannot span more than a day"), "{message}");
    let (kind, _) =
        error_of(tracking::delete_time_entry(&f.tracker, &f.store, 901, "UTC").unwrap_err());
    assert_eq!(kind, ErrorKind::Validation);
}

const ME_LOCKED: &str = r#"{"data":{"id":42,"name":"Ada Lovelace","email":"ada@example.org","edit_lock":"2026-12-15"}}"#;

/// An entry before the edit lock is refused core-side, edit and delete.
#[test]
fn an_entry_before_the_edit_lock_cannot_be_edited_or_deleted() {
    let f = fixture_me(vec![], ME_LOCKED);
    seed_entry(&f, 900, "2026-12-14T08:00:00Z", "2026-12-14T08:15:00Z");
    let (kind, message) =
        error_of(tracking::update_time_entry(&f.tracker, &f.store, &standup_edit()).unwrap_err());
    assert_eq!(kind, ErrorKind::Validation);
    assert!(message.contains("edit lock"), "{message}");
    let (kind, _) =
        error_of(tracking::delete_time_entry(&f.tracker, &f.store, 900, "UTC").unwrap_err());
    assert_eq!(kind, ErrorKind::Validation);
}

/// A PUT whose answer is lost resyncs: the entry as listed back is the
/// edit, so the update reports that instead of retrying (#126).
#[test]
fn an_uncertain_update_resyncs_instead_of_retrying() {
    let picker_lists: Vec<(&str, &str)> = PICKERS[..4].to_vec();
    let f = fixture(
        [
            PICKERS.to_vec(),
            vec![("200 OK", CREATED)],
            picker_lists,
            vec![
                ("200 OK", CURRENT_ENTRY),
                ("503 Service Unavailable", "{}"),
                ("200 OK", ONE_ENTRY),
            ],
        ]
        .concat(),
    );
    tracking::book(&f.tracker, &f.store, &standup_booking()).unwrap();
    let edited = tracking::update_time_entry(&f.tracker, &f.store, &standup_edit()).unwrap();
    assert_eq!(edited.entry.text.as_deref(), Some("Standup notes"));
    assert!(!edited.entry.billable);
}

/// Project 10 was archived: the active list no longer has it.
const NO_PROJECTS: &str = r#"{"paging":{"items_per_page":5000,"current_page":1,"count_pages":1,"count_items":0},"data":[]}"#;

const PICKERS_WITHOUT_PROJECT: [(&str, &str); 4] = [
    ("200 OK", CUSTOMERS),
    ("200 OK", NO_PROJECTS),
    ("200 OK", SUBPROJECTS),
    ("200 OK", SERVICES),
];

#[test]
fn an_entry_of_an_archived_project_keeps_it_when_its_text_is_edited() {
    let f = fixture(
        [
            PICKERS_WITHOUT_PROJECT.to_vec(),
            vec![("200 OK", CURRENT_ENTRY), ("200 OK", UPDATED)],
        ]
        .concat(),
    );
    let expected = seed_entry(&f, 900, "2026-12-14T08:00:00Z", "2026-12-14T08:15:00Z");
    let edit = EntryEdit {
        expected,
        ..standup_edit()
    };

    let edited = tracking::update_time_entry(&f.tracker, &f.store, &edit).unwrap();
    assert_eq!(edited.entry.project.as_deref(), Some("tca"));
    let sent = drained(&f);
    let (line, body) = line_and_body(sent.last().unwrap());
    assert!(line.starts_with("PUT /api/v2/entries/900"), "{line}");
    assert_eq!(body["projects_id"], 10);
    assert_eq!(body["services_id"], 5);
}

#[test]
fn an_entry_cannot_be_switched_to_a_choice_clockodo_no_longer_offers() {
    let f = fixture(PICKERS_WITHOUT_PROJECT.to_vec());
    let expected = seed_entry(&f, 900, "2026-12-14T08:00:00Z", "2026-12-14T08:15:00Z");
    let mut edit = EntryEdit {
        expected,
        ..standup_edit()
    };
    // Another service on the archived project: no longer the entry's own choice.
    edit.choice.service_id = 6;

    let (kind, _) = error_of(tracking::update_time_entry(&f.tracker, &f.store, &edit).unwrap_err());
    assert_eq!(kind, ErrorKind::StaleMapping);
    assert!(
        drained(&f)
            .iter()
            .all(|request| request.starts_with("GET ")),
        "nothing was written"
    );
}

#[test]
fn an_entry_that_left_the_lane_cannot_be_edited() {
    let f = fixture(vec![]);
    let (kind, message) =
        error_of(tracking::update_time_entry(&f.tracker, &f.store, &standup_edit()).unwrap_err());
    assert_eq!(kind, ErrorKind::Validation);
    assert_eq!(message, "this Time entry is not in the lane");
}

#[test]
fn an_edit_answered_after_reconnecting_is_not_recorded_under_the_new_login() {
    let mut f = fixture_gated(
        [
            PICKERS[..4].to_vec(),
            vec![
                ("200 OK", CURRENT_ENTRY),
                ("200 OK", UPDATED),
                ("200 OK", ME),
            ],
        ]
        .concat(),
        6,
    );
    let expected = seed_entry(&f, 900, "2026-12-14T08:00:00Z", "2026-12-14T08:15:00Z");
    let edit = EntryEdit {
        expected,
        ..standup_edit()
    };
    let release = f.release.take().unwrap();

    std::thread::scope(|scope| {
        let update = scope.spawn(|| tracking::update_time_entry(&f.tracker, &f.store, &edit));
        wait_for(&f, "PUT /api/v2/entries/900");
        f.tracker.disconnect(&f.store).unwrap();
        f.tracker
            .connect(&f.store, "ada@example.org", "secret-key")
            .unwrap();
        release.send(()).unwrap();

        let (kind, message) = error_of(update.join().unwrap().unwrap_err());
        assert_eq!(kind, ErrorKind::Validation);
        assert_eq!(
            message,
            "Clockodo was reconnected while saving: the change went to the previous login; \
             check its Time entries in Clockodo"
        );
    });
    let store = f.store.lock().unwrap();
    assert!(
        store
            .time_entries_overlapping(i64::MIN, i64::MAX)
            .unwrap()
            .is_empty()
    );
}

/// The JSON of the error a failed call returns.
fn error_of(err: api::ApiError) -> (ErrorKind, String) {
    (err.kind, err.message)
}

/// A booking from an Event becomes the mapping of its Category, matched
/// whatever its spelling; another Category does not see it (ADR 0020).
#[test]
fn a_booking_becomes_the_mapping_of_its_category() {
    let f = fixture([PICKERS.to_vec(), vec![("200 OK", CREATED)]].concat());
    assert_eq!(
        tracking::suggestion(&f.store.lock().unwrap(), "meetings").unwrap(),
        None
    );

    tracking::book(&f.tracker, &f.store, &standup_booking()).unwrap();
    // `Meetings` and `meetings` are one Category: the mapping, names and
    // all, and nothing says where it came from.
    assert_eq!(
        json_of(tracking::suggestion(&f.store.lock().unwrap(), "meetings").unwrap()),
        json!({
            "choice": {
                "customerId": 1, "projectId": 10, "subprojectId": null,
                "serviceId": 5, "billable": true,
            },
            "customer": "Acme", "project": "tca", "subproject": null,
            "service": "Meetings",
        })
    );
    assert_eq!(
        tracking::suggestion(&f.store.lock().unwrap(), "Development").unwrap(),
        None
    );
}

#[test]
fn a_changed_choice_overwrites_the_category_mapping() {
    let created_again: &str = r#"{"entry":{"id":901,"billable":0}}"#;
    let f = fixture(
        [
            PICKERS.to_vec(),
            vec![("200 OK", CREATED)],
            PICKERS.to_vec(),
            vec![("200 OK", created_again)],
        ]
        .concat(),
    );
    tracking::book(&f.tracker, &f.store, &standup_booking()).unwrap();
    tracking::book(
        &f.tracker,
        &f.store,
        &Booking {
            category: Some("meetings".into()),
            choice: Choice {
                customer_id: 2,
                project_id: None,
                subproject_id: None,
                service_id: 6,
                billable: false,
            },
            start: "2026-12-16T08:00:00Z".into(),
            end: "2026-12-16T08:15:00Z".into(),
            text: "Standup".into(),
            zone: "UTC".into(),
            covered: Vec::new(),
        },
    )
    .unwrap();

    let suggested = tracking::suggestion(&f.store.lock().unwrap(), "Meetings")
        .unwrap()
        .unwrap();
    assert_eq!(
        (suggested.customer.as_str(), suggested.service.as_str()),
        ("Globex", "Development")
    );
}

/// A Category mapping belongs to the Clockodo login that booked it:
/// another login sees none, the first sees it again on reconnecting,
/// and nothing is suggested while nothing is connected.
#[test]
fn category_mappings_do_not_cross_clockodo_logins() {
    let f = fixture(
        [
            PICKERS.to_vec(),
            vec![("200 OK", CREATED), ("200 OK", ME_OTHER), ("200 OK", ME)],
        ]
        .concat(),
    );
    tracking::book(&f.tracker, &f.store, &standup_booking()).unwrap();
    let suggested = || tracking::suggestion(&f.store.lock().unwrap(), "Meetings").unwrap();
    assert!(suggested().is_some());

    f.tracker
        .connect(&f.store, "bob@example.org", "other-key")
        .unwrap();
    assert_eq!(suggested(), None);

    f.tracker
        .connect(&f.store, "ada@example.org", "secret-key")
        .unwrap();
    assert_eq!(suggested().unwrap().customer, "Acme");

    f.tracker.disconnect(&f.store).unwrap();
    assert_eq!(suggested(), None);
}

#[test]
fn a_choice_clockodo_no_longer_offers_is_stale_and_not_posted() {
    // Project 10 was archived: the active list no longer has it.
    let no_projects: &str = r#"{"paging":{"items_per_page":5000,"current_page":1,"count_pages":1,"count_items":0},"data":[]}"#;
    let f = fixture(vec![
        ("200 OK", CUSTOMERS),
        ("200 OK", no_projects),
        ("200 OK", SUBPROJECTS),
        ("200 OK", SERVICES),
    ]);

    let (kind, message) =
        error_of(tracking::book(&f.tracker, &f.store, &standup_booking()).unwrap_err());
    assert_eq!(kind, ErrorKind::StaleMapping);
    assert!(message.contains("project"), "{message}");
    for _ in 0..4 {
        f.requests.recv().unwrap();
    }
    assert!(
        f.requests
            .recv_timeout(std::time::Duration::from_millis(200))
            .is_err()
    );
}

#[test]
fn a_service_deselected_at_project_level_is_stale_and_not_posted() {
    // Service 5 is still active globally, but project 10's assignment now
    // names only service 6: booking the remembered 5 must not post (#127).
    let narrowed: &str = r#"{"paging":{"items_per_page":5000,"current_page":1,"count_pages":1,"count_items":1},
"data":[{"id":10,"customers_id":1,"name":"tca","active":true,"completed":false,"billable_default":true,"count_subprojects":0,"service_assignments":[6]}]}"#;
    let f = fixture(vec![
        ("200 OK", CUSTOMERS),
        ("200 OK", narrowed),
        ("200 OK", SUBPROJECTS),
        ("200 OK", SERVICES),
    ]);

    let (kind, message) =
        error_of(tracking::book(&f.tracker, &f.store, &standup_booking()).unwrap_err());
    assert_eq!(kind, ErrorKind::StaleMapping);
    assert!(message.contains("service"), "{message}");
    for _ in 0..4 {
        f.requests.recv().unwrap();
    }
    assert!(
        f.requests
            .recv_timeout(std::time::Duration::from_millis(200))
            .is_err()
    );
}

#[test]
fn clockodo_refusing_a_booking_says_why_and_tracks_nothing() {
    // An edit lock, as the trial account answered it (#27).
    let locked: &str = r#"{"error":{"message":"The entry is in a period which has been locked for you.","fields":["time_since"]}}"#;
    let f = fixture([PICKERS.to_vec(), vec![("403 Forbidden", locked)]].concat());

    let (kind, message) =
        error_of(tracking::book(&f.tracker, &f.store, &standup_booking()).unwrap_err());
    assert_eq!(kind, ErrorKind::Validation);
    assert_eq!(
        message,
        "The entry is in a period which has been locked for you."
    );
    // Nothing is remembered from a refused booking.
    assert_eq!(
        tracking::suggestion(&f.store.lock().unwrap(), "Meetings").unwrap(),
        None
    );
}

/// The Standup's span read back after a lost answer, holding the entry
/// Clockodo made after all.
const FOUND: &str = r#"{"paging":{"items_per_page":1000,"current_page":1,"count_pages":1,"count_items":1},
"entries":[{"id":900,"time_since":"2026-12-14T08:00:00Z","time_until":"2026-12-14T08:15:00Z",
"duration":900,"customers_id":1,"projects_id":10,"services_id":5,"customers_name":"Acme","projects_name":"tca","services_name":"Meetings",
"text":"Standup","billable":1}]}"#;
const NOTHING: &str = r#"{"paging":{"items_per_page":1000,"current_page":1,"count_pages":1,"count_items":0},"entries":[]}"#;

#[test]
fn a_lost_answer_is_checked_by_reading_the_span_back_never_by_posting_again() {
    let f = fixture([PICKERS.to_vec(), vec![("DROP", ""), ("200 OK", FOUND)]].concat());

    let booked = tracking::book(&f.tracker, &f.store, &standup_booking()).unwrap();
    assert_eq!(booked.entry.id, 900);
    assert!(booked.entry.billable);
    for _ in 0..5 {
        f.requests.recv().unwrap();
    }
    assert!(
        f.requests
            .recv()
            .unwrap()
            .starts_with("POST /api/v2/entries ")
    );
    assert!(
        f.requests
            .recv()
            .unwrap()
            .starts_with("GET /api/v2/entries?")
    );
    let range = json_of(views::get_time_tracking_range(&f.store.lock().unwrap(), &week()).unwrap());
    assert_eq!(range["timeEntries"][0]["id"], 900);
}

#[test]
fn a_lost_answer_with_no_entry_in_the_span_books_nothing() {
    let f = fixture([PICKERS.to_vec(), vec![("DROP", ""), ("200 OK", NOTHING)]].concat());

    let (kind, _) = error_of(tracking::book(&f.tracker, &f.store, &standup_booking()).unwrap_err());
    assert_eq!(kind, ErrorKind::Network);
}

#[test]
fn a_lost_answer_that_cant_be_checked_is_uncertain() {
    let f = fixture([PICKERS.to_vec(), vec![("DROP", ""), ("DROP", "")]].concat());

    let (kind, _) = error_of(tracking::book(&f.tracker, &f.store, &standup_booking()).unwrap_err());
    assert_eq!(kind, ErrorKind::BookingUncertain);
}

#[test]
fn an_entry_deleted_in_clockodo_leaves_the_lane_on_the_next_refresh() {
    let f = fixture(
        [
            PICKERS.to_vec(),
            vec![
                ("200 OK", CREATED),
                ("200 OK", NOTHING),
                ("200 OK", CUSTOMERS),
            ],
        ]
        .concat(),
    );
    tracking::book(&f.tracker, &f.store, &standup_booking()).unwrap();

    let window = api::range_window("2026-12-14", "2026-12-20", "Europe/Berlin").unwrap();
    f.tracker
        .refresh(&f.store, window.start, window.end)
        .unwrap();
    let range = json_of(views::get_time_tracking_range(&f.store.lock().unwrap(), &week()).unwrap());
    assert_eq!(range["timeEntries"].as_array().unwrap().len(), 0);
}

#[test]
fn a_lost_answer_never_takes_an_entry_that_was_there_before_the_post() {
    // The user's own Standup entry, made elsewhere and never cached.
    let f = fixture(vec![
        ("200 OK", CUSTOMERS),
        ("200 OK", PROJECTS),
        ("200 OK", SUBPROJECTS),
        ("200 OK", SERVICES),
        ("200 OK", FOUND),
        ("DROP", ""),
        ("200 OK", FOUND),
    ]);

    let (kind, _) = error_of(tracking::book(&f.tracker, &f.store, &standup_booking()).unwrap_err());
    assert_eq!(kind, ErrorKind::Network);
}

/// Makes the local store refuse new rows in `table`, as a full disk would.
fn break_writes(f: &Fixture, table: &str) {
    other_connection(f)
        .execute_batch(&format!(
            "CREATE TRIGGER broken BEFORE INSERT ON {table}
             BEGIN SELECT RAISE(ABORT, 'disk full'); END"
        ))
        .unwrap();
}

fn repair_writes(f: &Fixture) {
    other_connection(f)
        .execute_batch("DROP TRIGGER broken")
        .unwrap();
}

fn other_connection(f: &Fixture) -> rusqlite::Connection {
    rusqlite::Connection::open(f._dir.path().join("tca.db")).unwrap()
}

/// Waits for the request whose first line starts with `line`.
fn wait_for(f: &Fixture, line: &str) {
    let next = || f.requests.recv_timeout(std::time::Duration::from_secs(10));
    while !next().expect(line).starts_with(line) {}
}

#[test]
fn a_booked_entry_that_cannot_be_stored_warns_against_booking_it_again() {
    let f = fixture(
        [
            PICKERS.to_vec(),
            vec![("200 OK", CREATED), ("200 OK", FOUND)],
        ]
        .concat(),
    );
    break_writes(&f, "time_entries");

    let (kind, message) =
        error_of(tracking::book(&f.tracker, &f.store, &standup_booking()).unwrap_err());
    assert_eq!(kind, ErrorKind::BookingUncertain);
    assert_eq!(
        message,
        "Clockodo created entry #900 but it could not be recorded locally; \
         refresh the lane instead of booking again"
    );
}

#[test]
fn a_booked_entry_that_could_not_be_stored_at_first_is_recorded_without_another_post() {
    let mut f = fixture_gated(
        [
            PICKERS.to_vec(),
            vec![("200 OK", CREATED), ("200 OK", FOUND)],
        ]
        .concat(),
        7,
    );
    break_writes(&f, "time_entries");
    let release = f.release.take().unwrap();

    std::thread::scope(|scope| {
        let booking = scope.spawn(|| tracking::book(&f.tracker, &f.store, &standup_booking()));
        wait_for(&f, "POST /api/v2/entries");
        // The span is read back: the store works again by then.
        wait_for(&f, "GET /api/v2/entries");
        repair_writes(&f);
        release.send(()).unwrap();
        assert_eq!(booking.join().unwrap().unwrap().entry.id, 900);
    });

    let store = f.store.lock().unwrap();
    let range = json_of(views::get_time_tracking_range(&store, &week()).unwrap());
    assert_eq!(range["timeEntries"].as_array().unwrap().len(), 1);
    assert!(tracking::suggestion(&store, "Meetings").unwrap().is_some());
}

#[test]
fn a_booking_with_a_blank_category_is_refused_before_any_request() {
    let f = fixture(vec![]);
    let booking = Booking {
        category: Some("  ".into()),
        ..standup_booking()
    };
    let (kind, message) = error_of(tracking::book(&f.tracker, &f.store, &booking).unwrap_err());
    assert_eq!(kind, ErrorKind::Validation);
    assert_eq!(message, "the Category must not be empty");
    assert!(drained(&f).is_empty(), "nothing may reach Clockodo");
}

// ── Absences (#128) ────────────────────────────────────────────────────

const NO_ABSENCES: &str = r#"{"data":[]}"#;

/// The Absence Clockodo made for the Christmas booking, status as the
/// tracker assigned it: enquired, awaiting approval.
const CHRISTMAS_ABSENCE: &str = r#"{"data":{"id":77,"users_id":42,"date_since":"2026-12-21","date_until":"2026-12-25","type":1,"status":0,"is_half_day":false,"count_days":5,"count_hours":null,"sick_note":null,"note":"Christmas","public_note":"Office closed"}}"#;

fn absence_booking() -> AbsenceBooking {
    AbsenceBooking {
        absence_type: 1,
        start_date: "2026-12-21".into(),
        end_date: Some("2026-12-25".into()),
        half_day: false,
        count_hours: None,
        sick_note: false,
        note: "Christmas".into(),
        public_note: "Office closed".into(),
        expected_login: Some("ada@example.org".into()),
    }
}

fn absence_week() -> TimeTrackingRangeQuery {
    TimeTrackingRangeQuery {
        from_date: "2026-12-21".into(),
        to_date: "2026-12-27".into(),
        display_zone: "Europe/Berlin".into(),
    }
}

fn drained(f: &Fixture) -> Vec<String> {
    f.requests.try_iter().collect()
}

#[test]
fn booking_an_absence_posts_once_for_the_signed_in_user_without_a_status() {
    let f = fixture_scripted(vec![("200 OK", NO_ABSENCES), ("200 OK", CHRISTMAS_ABSENCE)]);

    let booked = tracking::book_absence(&f.tracker, &f.store, &absence_booking()).unwrap();
    assert_eq!(
        json_of(&booked),
        json!({"id": 77, "startDate": "2026-12-21", "endDate": "2026-12-25",
               "absenceType": 1, "status": "enquired", "halfDay": false,
               "note": "Christmas", "publicNote": "Office closed", "countDays": 5.0})
    );

    let requests = drained(&f);
    assert_eq!(requests.len(), 2, "{requests:?}");
    assert!(requests[0].contains("v4%2Fabsences") || requests[0].contains("v4/absences"));
    assert!(requests[0].contains("filter"), "{requests:?}");
    let (line, body) = line_and_body(&requests[1]);
    assert!(line.starts_with("POST /api/v4/absences"), "{line}");
    assert_eq!(
        body,
        json!({"date_since": "2026-12-21", "date_until": "2026-12-25",
               "type": 1, "users_id": 42, "note": "Christmas",
               "public_note": "Office closed"})
    );

    // Shown by the next range read.
    let range = views::get_time_tracking_range(&f.store.lock().unwrap(), &absence_week()).unwrap();
    assert_eq!(json_of(range.absences), json!([json_of(&booked)]));
}

#[test]
fn a_single_day_half_day_absence_with_a_sick_note_sends_the_start_as_end() {
    const SICK: &str = r#"{"data":{"id":78,"users_id":42,"date_since":"2026-12-21","date_until":"2026-12-21","type":4,"status":1,"is_half_day":true,"count_days":0.5,"count_hours":null,"sick_note":true,"note":null,"public_note":null}}"#;
    let f = fixture_scripted(vec![("200 OK", NO_ABSENCES), ("200 OK", SICK)]);
    let mut booking = absence_booking();
    booking.absence_type = 4;
    booking.end_date = None;
    booking.half_day = true;
    booking.sick_note = true;
    booking.note = String::new();

    let booked = tracking::book_absence(&f.tracker, &f.store, &booking).unwrap();
    // The tracker's approved status passes through unchanged.
    assert_eq!(booked.status, views::AbsenceStatus::Approved);
    assert!(booked.half_day);
    let (_, body) = line_and_body(&drained(&f)[1]);
    // No end date was entered, so the start date is sent as the one-day end.
    assert_eq!(
        body,
        json!({"date_since": "2026-12-21", "date_until": "2026-12-21", "type": 4,
               "users_id": 42, "half_day": true, "sick_note": true,
               "public_note": "Office closed"})
    );
}

#[test]
fn overtime_reduction_carries_hours_and_no_half_day() {
    const OVERTIME: &str = r#"{"data":{"id":79,"users_id":42,"date_since":"2026-12-21","date_until":"2026-12-21","type":3,"status":1,"is_half_day":false,"count_days":0.5,"count_hours":2.5,"sick_note":null,"note":null,"public_note":null}}"#;
    let f = fixture_scripted(vec![("200 OK", NO_ABSENCES), ("200 OK", OVERTIME)]);
    let mut booking = absence_booking();
    booking.absence_type = 3;
    booking.end_date = None;
    booking.count_hours = Some(2.5);
    booking.note = String::new();

    let booked = tracking::book_absence(&f.tracker, &f.store, &booking).unwrap();
    assert_eq!(booked.count_hours, Some(2.5));
    let (_, body) = line_and_body(&drained(&f)[1]);
    assert_eq!(
        body,
        json!({"date_since": "2026-12-21", "date_until": "2026-12-21", "type": 3,
               "users_id": 42, "count_hours": 2.5, "public_note": "Office closed"})
    );
}

#[test]
fn invalid_absences_are_refused_before_any_tracker_call() {
    let f = fixture(vec![]);
    let cases: Vec<(AbsenceBooking, &str)> = vec![
        (
            AbsenceBooking {
                end_date: Some("2026-12-20".into()),
                ..absence_booking()
            },
            "end date is before the start date",
        ),
        (
            AbsenceBooking {
                start_date: "2026-12-31".into(),
                end_date: Some("2027-01-02".into()),
                ..absence_booking()
            },
            "same calendar year",
        ),
        (
            AbsenceBooking {
                half_day: true,
                ..absence_booking()
            },
            "half day",
        ),
        (
            AbsenceBooking {
                absence_type: 3,
                end_date: None,
                count_hours: Some(0.0),
                ..absence_booking()
            },
            "hours",
        ),
        (
            AbsenceBooking {
                absence_type: 3,
                end_date: None,
                count_hours: Some(1001.0),
                ..absence_booking()
            },
            "hours",
        ),
        (
            AbsenceBooking {
                absence_type: 3,
                end_date: None,
                ..absence_booking()
            },
            "hours",
        ),
        (
            AbsenceBooking {
                absence_type: 3,
                end_date: None,
                half_day: true,
                count_hours: Some(2.0),
                ..absence_booking()
            },
            "half day",
        ),
        (
            AbsenceBooking {
                count_hours: Some(2.0),
                ..absence_booking()
            },
            "hours only apply to overtime reduction",
        ),
        (
            AbsenceBooking {
                sick_note: true,
                ..absence_booking()
            },
            "sick note",
        ),
        (
            AbsenceBooking {
                absence_type: 99,
                ..absence_booking()
            },
            "type",
        ),
        (
            AbsenceBooking {
                note: "x".repeat(513),
                ..absence_booking()
            },
            "note is too long",
        ),
        (
            AbsenceBooking {
                start_date: "2026-12-21T09:00:00Z".into(),
                ..absence_booking()
            },
            "start date",
        ),
    ];
    for (booking, expected) in cases {
        let err = tracking::book_absence(&f.tracker, &f.store, &booking).unwrap_err();
        assert_eq!(err.kind, ErrorKind::Validation, "{err:?}");
        assert!(
            err.message.contains(expected),
            "{expected:?} in {:?}",
            err.message
        );
    }
    assert!(
        drained(&f).is_empty(),
        "a refused booking asks Clockodo nothing"
    );
    // Validation comes before the login: disconnected, the same refusal
    // is still a validation error, never NeedsLogin.
    f.tracker.disconnect(&f.store).unwrap();
    let invalid = AbsenceBooking {
        end_date: Some("2026-12-20".into()),
        ..absence_booking()
    };
    let err = tracking::book_absence(&f.tracker, &f.store, &invalid).unwrap_err();
    assert_eq!(err.kind, ErrorKind::Validation, "{err:?}");
}

#[test]
fn an_absence_collision_names_the_dates_it_clashes_with() {
    const EXISTING: &str = r#"{"data":[{"id":7,"users_id":42,"date_since":"2026-12-21","date_until":"2026-12-23","type":1,"status":1,"is_half_day":false,"count_days":3,"count_hours":null,"sick_note":null,"note":null,"public_note":null}]}"#;
    const COLLISION: &str = r#"{"errors":[{"error":{"type":"AbsenceCollision","message":"collision","details":{"colliding_absences":[7]}}}]}"#;
    let f = fixture_scripted(vec![
        ("200 OK", EXISTING),
        ("422 Unprocessable Entity", COLLISION),
    ]);

    let err = tracking::book_absence(&f.tracker, &f.store, &absence_booking()).unwrap_err();
    assert_eq!(err.kind, ErrorKind::Validation);
    assert!(err.message.contains("already covers"), "{}", err.message);
    assert!(
        err.message.contains("2026-12-21 to 2026-12-23"),
        "{}",
        err.message
    );
}

#[test]
fn an_absence_field_refusal_names_the_field_in_plain_words() {
    const FIELDS: &str = r#"{"errors":[{"error":{"type":"FieldsShouldBeEmpty","message":"bad","path":"count_hours","details":["count_hours","public_note"]}}]}"#;
    let f = fixture_scripted(vec![
        ("200 OK", NO_ABSENCES),
        ("422 Unprocessable Entity", FIELDS),
    ]);

    let err = tracking::book_absence(&f.tracker, &f.store, &absence_booking()).unwrap_err();
    assert_eq!(err.kind, ErrorKind::Validation);
    assert!(err.message.contains("hours"), "{}", err.message);
    // Each note is named for itself: the public one is not just "note".
    assert!(err.message.contains("public note"), "{}", err.message);
    assert!(!err.message.contains("count_hours"), "{}", err.message);
}

#[test]
fn a_refused_absence_explains_what_clockodo_objects_to() {
    let cases = [
        (
            r#"{"errors":[{"error":{"type":"HalfDayAbsenceTooLong"}}]}"#,
            "A half-day Absence can only cover a single day",
        ),
        (
            r#"{"errors":[{"error":{"type":"UntilMustBeInSameYear"}}]}"#,
            "The end date must be in the same calendar year as the start date; \
             book each year separately",
        ),
        (
            r#"{"errors":[{"error":{"type":"UntilBeforeSinceIsForbidden"}}]}"#,
            "The end date is before the start date",
        ),
        (
            r#"{"errors":[{"error":{"type":"FieldsShouldBeEmpty"}}]}"#,
            "Some fields are not accepted for this Absence type",
        ),
        (
            r#"{"errors":[{"error":{"type":"StatusIsForbidden"}}]}"#,
            "Clockodo does not allow this Absence for your login",
        ),
        (
            r#"{"errors":[{"error":{"type":"CannotManageAbsencesOfUser"}}]}"#,
            "Clockodo would not let tca book this Absence for the connected login",
        ),
        (
            r#"{"errors":[{"error":{"type":"Empty","path":"date_until"}}]}"#,
            "The end date is missing",
        ),
        (
            r#"{"errors":[{"error":{"type":"Empty"}}]}"#,
            "A required field is empty",
        ),
        // A code tca doesn't know: Clockodo's own words, if it has any.
        (
            r#"{"errors":[{"error":{"type":"QuotaExceeded","message":"No quota left"}}]}"#,
            "No quota left",
        ),
        (
            r#"{"errors":[{"error":{"type":"QuotaExceeded","message":" "}}]}"#,
            "Clockodo refused this Absence",
        ),
    ];
    for (body, expected) in cases {
        assert_eq!(absence_refusal(body), expected, "{body}");
    }
}

/// Clockodo documents a list of wrapped errors; the other shapes it could
/// send read the same, and an unreadable one still names the status.
#[test]
fn an_absence_refusal_is_read_in_every_shape_clockodo_may_send() {
    for body in [
        r#"{"errors":[{"type":"StatusIsForbidden"}]}"#,
        r#"{"error":{"type":"StatusIsForbidden"}}"#,
        r#"{"type":"StatusIsForbidden"}"#,
    ] {
        assert_eq!(
            absence_refusal(body),
            "Clockodo does not allow this Absence for your login",
            "{body}"
        );
    }
    assert_eq!(
        absence_refusal("<html>busy</html>"),
        "Clockodo refused this Absence (422 Unprocessable Entity)"
    );
}

/// What the user reads when Clockodo refuses to book an Absence, answering `body`.
fn absence_refusal(body: &'static str) -> String {
    let f = fixture_scripted(vec![
        ("200 OK", NO_ABSENCES),
        ("422 Unprocessable Entity", body),
    ]);
    let err = tracking::book_absence(&f.tracker, &f.store, &absence_booking()).unwrap_err();
    assert_eq!(err.kind, ErrorKind::Validation);
    err.message
}

#[test]
fn a_lost_absence_answer_resyncs_instead_of_posting_twice() {
    let f = fixture_scripted(vec![
        ("200 OK", NO_ABSENCES),
        ("DROP", ""),
        (
            "200 OK",
            r#"{"data":[{"id":77,"users_id":42,"date_since":"2026-12-21","date_until":"2026-12-25","type":1,"status":0,"is_half_day":false,"count_days":5,"count_hours":null,"sick_note":null,"note":"Christmas","public_note":"Office closed"}]}"#,
        ),
    ]);

    let booked = tracking::book_absence(&f.tracker, &f.store, &absence_booking()).unwrap();
    assert_eq!(booked.id, 77);
    let requests = drained(&f);
    assert_eq!(
        requests.iter().filter(|r| r.starts_with("POST ")).count(),
        1,
        "{requests:?}"
    );
}

#[test]
fn a_lost_absence_answer_with_no_readback_is_uncertain_not_network() {
    let f = fixture_scripted(vec![
        ("200 OK", NO_ABSENCES),
        ("DROP", ""),
        ("200 OK", NO_ABSENCES),
    ]);

    let err = tracking::book_absence(&f.tracker, &f.store, &absence_booking()).unwrap_err();
    // An empty read-back does not prove the POST failed: never invite another.
    assert_eq!(err.kind, ErrorKind::BookingUncertain);
    let requests = drained(&f);
    assert_eq!(
        requests.iter().filter(|r| r.starts_with("POST ")).count(),
        1,
        "{requests:?}"
    );
}

#[test]
fn a_booked_absence_that_cannot_be_stored_warns_against_booking_it_again() {
    let f = fixture_scripted(vec![
        ("200 OK", NO_ABSENCES),
        ("200 OK", CHRISTMAS_ABSENCE),
        ("200 OK", APPROVED_CHRISTMAS),
    ]);
    break_writes(&f, "absences");

    let (kind, message) =
        error_of(tracking::book_absence(&f.tracker, &f.store, &absence_booking()).unwrap_err());
    assert_eq!(kind, ErrorKind::BookingUncertain);
    assert_eq!(
        message,
        "Clockodo created Absence #77 but it could not be recorded locally; \
         refresh the lane instead of booking again"
    );
}

/// The store works again by the time the year is read back: what Clockodo
/// lists by then wins, and without a list the answer to the POST is kept.
#[test]
fn a_booked_absence_that_could_not_be_stored_at_first_is_recorded_without_another_post() {
    for (read_back, status) in [
        (("200 OK", APPROVED_CHRISTMAS), "approved"),
        (("503 Service Unavailable", "{}"), "enquired"),
    ] {
        let mut f = fixture_with(
            vec![
                ("200 OK", NO_ABSENCES),
                ("200 OK", CHRISTMAS_ABSENCE),
                read_back,
            ],
            ME,
            Some(3),
            None,
        );
        break_writes(&f, "absences");
        let release = f.release.take().unwrap();

        let booked = std::thread::scope(|scope| {
            let booking =
                scope.spawn(|| tracking::book_absence(&f.tracker, &f.store, &absence_booking()));
            wait_for(&f, "POST /api/v4/absences");
            wait_for(&f, "GET /api/v4/absences");
            repair_writes(&f);
            release.send(()).unwrap();
            json_of(booking.join().unwrap().unwrap())
        });

        assert_eq!(booked["status"], status);
        let range =
            views::get_time_tracking_range(&f.store.lock().unwrap(), &absence_week()).unwrap();
        assert_eq!(json_of(range.absences), json!([booked]));
    }
}

#[test]
fn an_absence_booked_while_reconnecting_is_not_recorded_under_the_new_login() {
    let mut f = fixture_with(
        vec![
            ("200 OK", NO_ABSENCES),
            ("200 OK", CHRISTMAS_ABSENCE),
            ("200 OK", ME),
        ],
        ME,
        Some(2),
        None,
    );
    let release = f.release.take().unwrap();

    std::thread::scope(|scope| {
        let booking =
            scope.spawn(|| tracking::book_absence(&f.tracker, &f.store, &absence_booking()));
        wait_for(&f, "POST /api/v4/absences");
        f.tracker.disconnect(&f.store).unwrap();
        f.tracker
            .connect(&f.store, "ada@example.org", "secret-key")
            .unwrap();
        release.send(()).unwrap();

        let (kind, message) = error_of(booking.join().unwrap().unwrap_err());
        assert_eq!(kind, ErrorKind::BookingUncertain);
        assert_eq!(
            message,
            "Clockodo created Absence #77 but the account changed before it could be \
             recorded locally; refresh the lane instead of booking again"
        );
    });
    let range = views::get_time_tracking_range(&f.store.lock().unwrap(), &absence_week()).unwrap();
    assert!(range.absences.is_empty());
}

/// The Christmas Absence as the year lists it once a manager approved it.
const APPROVED_CHRISTMAS: &str = r#"{"data":[{"id":77,"users_id":42,"date_since":"2026-12-21","date_until":"2026-12-25","type":1,"status":1,"is_half_day":false,"count_days":5,"count_hours":null,"sick_note":null,"note":"Christmas","public_note":"Office closed"}]}"#;

#[test]
fn a_refresh_reads_the_users_own_absences_and_no_one_elses() {
    const SERVED: &str = r#"{"data":[
      {"id":7,"users_id":42,"date_since":"2026-12-21","date_until":"2026-12-23","type":1,"status":1,"is_half_day":false,"count_days":3,"count_hours":null,"sick_note":null,"note":null,"public_note":null},
      {"id":8,"users_id":99,"date_since":"2026-12-21","date_until":"2026-12-21","type":8,"status":1,"is_half_day":false,"count_days":1,"count_hours":null,"sick_note":null,"note":null,"public_note":null}
    ]}"#;
    // One Absences read per asked year: the window's and the one before
    // it, since an Absence starting last year can run into this one.
    let f = fixture_scripted(vec![
        ("200 OK", NOTHING),
        ("200 OK", CUSTOMERS),
        ("200 OK", SERVED),
        ("200 OK", SERVED),
    ]);
    let window = api::range_window("2026-12-21", "2026-12-27", "Europe/Berlin").unwrap();
    f.tracker
        .refresh(&f.store, window.start, window.end)
        .unwrap();
    let asked: Vec<String> = drained(&f)
        .into_iter()
        .filter(|request| request.starts_with("GET /api/v4/absences"))
        .collect();
    assert_eq!(asked.len(), 2, "{asked:?}");
    assert!(asked[0].contains("filter%5Byear%5D=2025"), "{}", asked[0]);
    assert!(asked[1].contains("filter%5Byear%5D=2026"), "{}", asked[1]);

    let range = views::get_time_tracking_range(&f.store.lock().unwrap(), &absence_week()).unwrap();
    let absences = range.absences;
    assert_eq!(absences.len(), 1);
    assert_eq!(absences[0].id, 7);
    assert_eq!(absences[0].status, views::AbsenceStatus::Approved);
}

#[test]
fn a_booking_on_a_sick_day_outside_the_shown_week_is_refused_after_a_fresh_read() {
    const SICK_DAY: &str = r#"{"data":[{"id":70,"users_id":42,"date_since":"2026-12-14","date_until":"2026-12-14","type":4,"status":1,"is_half_day":false,"count_days":1,"count_hours":null,"sick_note":null,"note":null,"public_note":null}]}"#;
    // The stored week holds nothing: only the pre-booking read can know.
    let f = fixture_scripted(
        [
            PICKERS[..4].to_vec(),
            vec![("200 OK", NO_ABSENCES), ("200 OK", SICK_DAY)],
        ]
        .concat(),
    );

    let err = tracking::book(&f.tracker, &f.store, &standup_booking()).unwrap_err();
    assert_eq!(err.kind, ErrorKind::DoubleBooking);
    assert!(err.message.contains("Sick day"), "{}", err.message);
    assert!(err.message.contains("Dec 14, 2026"), "{}", err.message);

    let requests = drained(&f);
    let read: Vec<&String> = requests
        .iter()
        .filter(|request| request.starts_with("GET /api/v4/absences"))
        .collect();
    assert_eq!(read.len(), 2, "{requests:?}");
    assert!(read[0].contains("filter%5Byear%5D=2025"), "{}", read[0]);
    assert!(read[1].contains("filter%5Byear%5D=2026"), "{}", read[1]);
    assert!(
        !requests.iter().any(|request| request.starts_with("POST ")),
        "a blocked booking sends nothing: {requests:?}"
    );

    // The read reseeded the cache the week view draws from.
    let range = views::get_time_tracking_range(&f.store.lock().unwrap(), &week()).unwrap();
    assert_eq!(range.absences[0].id, 70);
}

#[test]
fn the_absence_read_follows_the_display_zone_at_a_year_boundary() {
    const NEW_YEAR_SICK: &str = r#"{"data":[{"id":79,"users_id":42,"date_since":"2027-01-01","date_until":"2027-01-01","type":4,"status":1,"is_half_day":false,"count_days":1,"count_hours":null,"sick_note":null,"note":null,"public_note":null}]}"#;
    let f = fixture_scripted(
        [
            PICKERS[..4].to_vec(),
            vec![("200 OK", NO_ABSENCES), ("200 OK", NEW_YEAR_SICK)],
        ]
        .concat(),
    );
    // 09:00 on Jan 1 in Auckland, still Dec 31 in UTC: the Absence's year
    // is the Display zone's, not UTC's.
    let mut booking = standup_booking();
    booking.start = "2026-12-31T20:00:00Z".into();
    booking.end = "2026-12-31T20:30:00Z".into();
    booking.zone = "Pacific/Auckland".into();

    let err = tracking::book(&f.tracker, &f.store, &booking).unwrap_err();
    assert_eq!(err.kind, ErrorKind::DoubleBooking);
    assert!(err.message.contains("Sick day"), "{}", err.message);
    let requests = drained(&f);
    let read: Vec<&String> = requests
        .iter()
        .filter(|request| request.starts_with("GET /api/v4/absences"))
        .collect();
    assert_eq!(read.len(), 2, "{requests:?}");
    assert!(read[0].contains("filter%5Byear%5D=2026"), "{}", read[0]);
    assert!(read[1].contains("filter%5Byear%5D=2027"), "{}", read[1]);
}

#[test]
fn work_on_an_absence_is_refused_naming_the_day_and_the_kind_of_absence() {
    for (absence_type, named) in [
        (1, "Holiday from quota"),
        (2, "Special leave"),
        (4, "Sick day"),
        (5, "Sick day of a child"),
        (6, "School / further education"),
        (7, "Maternity protection"),
        (10, "Special leave (unpaid)"),
        (11, "Sick day (unpaid)"),
        (12, "Sick day of a child (unpaid)"),
        (13, "Quarantine"),
        (14, "Military / alternative service"),
        (15, "Sick day (sickness benefit)"),
        // One Clockodo added since.
        (16, "Absence"),
    ] {
        let absence = json!({"data": [{
            "id": 70, "users_id": 42, "date_since": "2026-12-14", "date_until": "2026-12-14",
            "type": absence_type, "status": 1, "is_half_day": false, "count_days": 1,
            "count_hours": null, "sick_note": null, "note": null, "public_note": null,
        }]});
        let f = fixture_scripted(
            [
                PICKERS[..4].to_vec(),
                vec![
                    ("200 OK", NO_ABSENCES),
                    ("200 OK", absence.to_string().leak()),
                ],
            ]
            .concat(),
        );
        let err = tracking::book(&f.tracker, &f.store, &standup_booking()).unwrap_err();
        assert_eq!(err.kind, ErrorKind::DoubleBooking);
        assert_eq!(
            err.message,
            format!("Cannot book work on Dec 14, 2026: {named}")
        );
    }
}

#[test]
fn home_office_and_work_out_of_office_stay_bookable() {
    for working_absence in [
        r#"{"data":[{"id":71,"users_id":42,"date_since":"2026-12-14","date_until":"2026-12-14","type":8,"status":1,"is_half_day":false,"count_days":1,"count_hours":null,"sick_note":null,"note":null,"public_note":null}]}"#,
        r#"{"data":[{"id":72,"users_id":42,"date_since":"2026-12-14","date_until":"2026-12-14","type":9,"status":1,"is_half_day":false,"count_days":1,"count_hours":null,"sick_note":null,"note":null,"public_note":null}]}"#,
    ] {
        let f = fixture_scripted(
            [
                PICKERS[..4].to_vec(),
                vec![
                    ("200 OK", NO_ABSENCES),
                    ("200 OK", working_absence),
                    ("200 OK", NOTHING),
                    ("200 OK", CREATED),
                ],
            ]
            .concat(),
        );
        tracking::book(&f.tracker, &f.store, &standup_booking()).unwrap();
    }
}

/// Clockodo doesn't say which half is off (#614).
#[test]
fn a_half_day_absence_blocks_neither_half() {
    const HALF_SICK: &str = r#"{"data":[{"id":73,"users_id":42,"date_since":"2026-12-14","date_until":"2026-12-14","type":4,"status":1,"is_half_day":true,"count_days":0.5,"count_hours":null,"sick_note":null,"note":null,"public_note":null}]}"#;
    for (start, end) in [("08:00", "09:00"), ("11:00", "13:00"), ("14:00", "15:00")] {
        let f = fixture_scripted(
            [
                PICKERS[..4].to_vec(),
                vec![
                    ("200 OK", NO_ABSENCES),
                    ("200 OK", HALF_SICK),
                    ("200 OK", NOTHING),
                    ("200 OK", CREATED),
                ],
            ]
            .concat(),
        );
        let mut booking = standup_booking();
        booking.start = format!("2026-12-14T{start}:00Z");
        booking.end = format!("2026-12-14T{end}:00Z");
        tracking::book(&f.tracker, &f.store, &booking).unwrap();
    }
}

#[test]
fn a_declined_absence_blocks_nothing() {
    const DECLINED_SICK: &str = r#"{"data":[{"id":74,"users_id":42,"date_since":"2026-12-14","date_until":"2026-12-14","type":4,"status":2,"is_half_day":false,"count_days":1,"count_hours":null,"sick_note":null,"note":null,"public_note":null}]}"#;
    let f = fixture_scripted(
        [
            PICKERS[..4].to_vec(),
            vec![
                ("200 OK", NO_ABSENCES),
                ("200 OK", DECLINED_SICK),
                ("200 OK", NOTHING),
                ("200 OK", CREATED),
            ],
        ]
        .concat(),
    );
    tracking::book(&f.tracker, &f.store, &standup_booking()).unwrap();
}

#[test]
fn editing_an_entry_already_on_the_same_absence_stays_allowed() {
    const SICK_DAY: &str = r#"{"data":[{"id":75,"users_id":42,"date_since":"2026-12-14","date_until":"2026-12-14","type":4,"status":1,"is_half_day":false,"count_days":1,"count_hours":null,"sick_note":null,"note":null,"public_note":null}]}"#;
    let f = fixture_scripted(
        [
            PICKERS[..4].to_vec(),
            vec![
                ("200 OK", NO_ABSENCES),
                ("200 OK", SICK_DAY),
                ("200 OK", CURRENT_ENTRY),
                ("200 OK", UPDATED),
            ],
        ]
        .concat(),
    );
    let expected = seed_entry(&f, 900, "2026-12-14T08:00:00Z", "2026-12-14T08:15:00Z");
    let mut edit = standup_edit();
    edit.expected = expected;
    tracking::update_time_entry(&f.tracker, &f.store, &edit).unwrap();
}

#[test]
fn a_copy_onto_the_same_absence_is_refused() {
    const SICK_DAY: &str = r#"{"data":[{"id":76,"users_id":42,"date_since":"2026-12-14","date_until":"2026-12-14","type":4,"status":1,"is_half_day":false,"count_days":1,"count_hours":null,"sick_note":null,"note":null,"public_note":null}]}"#;
    let f = fixture_scripted(
        [
            PICKERS[..4].to_vec(),
            vec![("200 OK", NO_ABSENCES), ("200 OK", SICK_DAY)],
        ]
        .concat(),
    );
    // The entry already there is not the one being booked: a copy is new work.
    seed_entry(&f, 900, "2026-12-14T08:00:00Z", "2026-12-14T08:15:00Z");
    let copy = Booking {
        category: None,
        choice: Choice {
            customer_id: 1,
            project_id: Some(10),
            subproject_id: None,
            service_id: 5,
            billable: true,
        },
        start: "2026-12-14T08:00:00Z".into(),
        end: "2026-12-14T08:15:00Z".into(),
        text: "Copy".into(),
        zone: "UTC".into(),
        covered: Vec::new(),
    };
    let err = tracking::book(&f.tracker, &f.store, &copy).unwrap_err();
    assert_eq!(err.kind, ErrorKind::DoubleBooking);
    assert!(err.message.contains("Sick day"), "{}", err.message);
}

#[test]
fn a_booking_without_a_connected_tracker_needs_login() {
    let f = fixture(vec![]);
    f.tracker.disconnect(&f.store).unwrap();
    let err = tracking::book(&f.tracker, &f.store, &standup_booking()).unwrap_err();
    assert_eq!(err.kind, ErrorKind::NeedsLogin);
}

#[test]
fn a_booking_with_a_refused_key_needs_login_as_before() {
    let f = fixture_scripted(
        [
            PICKERS[..4].to_vec(),
            vec![("401 Unauthorized", r#"{"error":"unauthorized"}"#)],
        ]
        .concat(),
    );
    let err = tracking::book(&f.tracker, &f.store, &standup_booking()).unwrap_err();
    assert_eq!(err.kind, ErrorKind::NeedsLogin);
}

#[test]
fn prefetched_picker_lists_serve_later_reads_without_another_request() {
    // One round of replies only: a refetch on the later read would have
    // nothing to answer it. The prefetch is what a dialog opened after
    // startup or connecting reads (#214) — it must land in the cache the
    // dialog reads.
    let f = fixture(PICKERS[..4].to_vec());

    f.tracker.prefetch_pickers(&f.store).unwrap();
    for _ in 0..4 {
        f.requests.recv().unwrap();
    }

    let listed = tracking::pickers(&f.tracker, &f.store).unwrap();
    assert_eq!(
        listed
            .customers
            .iter()
            .map(|c| c.name.as_str())
            .collect::<Vec<_>>(),
        ["Acme", "Globex"]
    );
    assert!(f.requests.try_recv().is_err(), "the later read refetched");
}

#[test]
fn concurrent_picker_warmups_share_one_fetch() {
    // The first warm-up is held at the customers request while a second
    // arrives (a dialog opening during the background warm-up, #214): it
    // must reuse the in-flight fetch, not start another. One round of
    // replies only, so a second fetch has nothing to answer it.
    let mut f = fixture_gated(PICKERS[..4].to_vec(), 1);
    let tracker = &f.tracker;
    let store = &f.store;

    std::thread::scope(|scope| {
        let warming = scope.spawn(|| tracker.prefetch_pickers(store));
        // The gated customers request: the first warm-up is in flight.
        let request = f.requests.recv().unwrap();
        assert!(request.starts_with("GET /api/v3/customers?"), "{request}");

        let (calling, called) = channel();
        let dialog = scope.spawn(move || {
            calling.send(()).unwrap();
            tracking::pickers(tracker, store)
        });
        called.recv().unwrap();
        f.release.take().unwrap().send(()).unwrap();

        warming.join().unwrap().unwrap();
        let listed = dialog.join().unwrap().unwrap();
        assert_eq!(
            listed
                .customers
                .iter()
                .map(|c| c.name.as_str())
                .collect::<Vec<_>>(),
            ["Acme", "Globex"]
        );
    });

    let mut requests = Vec::new();
    while let Ok(request) = f.requests.try_recv() {
        requests.push(request);
    }
    assert_eq!(requests.len(), 3, "one fetch, after the gated customers");
}

#[test]
fn a_warmup_replaced_mid_fetch_answers_for_the_new_login_not_the_old() {
    // A warm-up in flight while the login is replaced (#214): its answer
    // belongs to the previous login and must neither be returned nor
    // cached for the new one — the read answers with the new login's
    // lists, fetched for it.
    const ME_OTHER: &str =
        r#"{"data":{"id":43,"name":"Grace Hopper","email":"grace@example.org"}}"#;
    const OTHER_CUSTOMERS: &str = r#"{"paging":{"items_per_page":5000,"current_page":1,"count_pages":1,"count_items":1},
"data":[{"id":9,"name":"Initech","active":true,"billable_default":true,"service_assignments":[]}]}"#;

    let server = Http::serve_with(|exchange| match exchange.index() {
        0 => Some(Reply::json(ME)),
        1 => {
            exchange.hold();
            Some(Reply::json(CUSTOMERS))
        }
        2 => Some(Reply::json(ME_OTHER)),
        3 | 7 => Some(Reply::json(PROJECTS)),
        4 | 8 => Some(Reply::json(SUBPROJECTS)),
        5 | 9 => Some(Reply::json(SERVICES)),
        6 => Some(Reply::json(OTHER_CUSTOMERS)),
        _ => Some(Reply::new(500, "")),
    });
    let base = Url::parse(&format!("{}api/", server.url())).unwrap();
    let requests = server.raw_requests();

    let dir = tempfile::tempdir().unwrap();
    let store = Mutex::new(Store::open(&dir.path().join("tca.db")).unwrap());
    let keyring: Arc<CredentialStore> = mock::Store::new().unwrap();
    let tracker = TimeTracker::new(Some(keyring), base, APP_ID);
    tracker
        .connect(&store, "ada@example.org", "secret-key")
        .unwrap();

    std::thread::scope(|scope| {
        let warming = scope.spawn(|| tracker.prefetch_pickers(&store));
        server
            .arrival_timeout(std::time::Duration::from_secs(5))
            .unwrap();
        tracker.disconnect(&store).unwrap();
        tracker
            .connect(&store, "grace@example.org", "other-key")
            .unwrap();
        server.release();
        warming.join().unwrap().unwrap();
    });

    // By the time the warm-up returned it had fetched the new login's
    // lists itself: the replaced login's four lists, then its own four.
    // (The two logins are the GETs that are not picker lists.)
    let picker_gets = requests
        .try_iter()
        .filter(|request| {
            ["customers", "projects", "subprojects", "services"]
                .iter()
                .any(|list| request.contains(list))
        })
        .count();
    assert_eq!(picker_gets, 8, "the warm-up fetched for the new login");

    let listed = tracking::pickers(&tracker, &store).unwrap();
    assert_eq!(
        listed
            .customers
            .iter()
            .map(|c| c.name.as_str())
            .collect::<Vec<_>>(),
        ["Initech"]
    );
}

#[test]
fn a_refused_replaced_login_does_not_report_needs_login_for_the_new_one() {
    // The previous login's key is refused while its fetch is in flight and
    // the login was replaced meanwhile (#214 review): that refusal is not
    // the new connection's, so a dialog read must answer for the new login
    // instead of reporting needs-login.
    const ME_OTHER: &str =
        r#"{"data":{"id":43,"name":"Grace Hopper","email":"grace@example.org"}}"#;
    const OTHER_CUSTOMERS: &str = r#"{"paging":{"items_per_page":5000,"current_page":1,"count_pages":1,"count_items":1},
"data":[{"id":9,"name":"Initech","active":true,"billable_default":true,"service_assignments":[]}]}"#;

    let server = Http::serve_with(|exchange| match exchange.index() {
        0 => Some(Reply::json(ME)),
        1 => {
            exchange.hold();
            Some(Reply::new(401, "{}").header("Content-Type", "application/json"))
        }
        2 => Some(Reply::json(ME_OTHER)),
        3 => Some(Reply::json(OTHER_CUSTOMERS)),
        4 => Some(Reply::json(PROJECTS)),
        5 => Some(Reply::json(SUBPROJECTS)),
        6 => Some(Reply::json(SERVICES)),
        _ => Some(Reply::new(500, "")),
    });
    let base = Url::parse(&format!("{}api/", server.url())).unwrap();

    let dir = tempfile::tempdir().unwrap();
    let store = Mutex::new(Store::open(&dir.path().join("tca.db")).unwrap());
    let keyring: Arc<CredentialStore> = mock::Store::new().unwrap();
    let tracker = TimeTracker::new(Some(keyring), base, APP_ID);
    tracker
        .connect(&store, "ada@example.org", "secret-key")
        .unwrap();

    std::thread::scope(|scope| {
        let dialog = scope.spawn(|| tracking::pickers(&tracker, &store));
        server
            .arrival_timeout(std::time::Duration::from_secs(5))
            .unwrap();
        tracker.disconnect(&store).unwrap();
        tracker
            .connect(&store, "grace@example.org", "other-key")
            .unwrap();
        server.release();

        let listed = dialog.join().unwrap().unwrap();
        assert_eq!(
            listed
                .customers
                .iter()
                .map(|c| c.name.as_str())
                .collect::<Vec<_>>(),
            ["Initech"]
        );
    });
}

#[test]
fn the_picker_lists_are_cached_for_display_but_booking_refetches_them() {
    // First the dialog's lists, then the booking's fresh fetch (and the
    // span check and the entry itself). The second dialog read must be
    // served from the cache: with no replies left for it, a refetch would
    // fail — and the booking would then misalign every reply after it.
    let mut replies: Vec<(&str, &str)> = PICKERS[..4].to_vec();
    replies.extend(PICKERS);
    replies.push(("200 OK", CREATED));
    let f = fixture(replies);

    let listed = tracking::pickers(&f.tracker, &f.store).unwrap();
    for _ in 0..4 {
        f.requests.recv().unwrap();
    }
    assert_eq!(tracking::pickers(&f.tracker, &f.store).unwrap(), listed);

    tracking::book(&f.tracker, &f.store, &standup_booking()).unwrap();
}

#[test]
fn a_malformed_absence_date_is_refused_before_any_request() {
    let f = fixture(vec![]);
    let malformed = NewAbsence {
        since: "2026-12-21".into(),
        // A direct Rust caller can send an explicitly empty end date.
        until: Some(String::new()),
        absence_type: 1,
        half_day: false,
        count_hours: None,
        sick_note: false,
        note: None,
        public_note: None,
    };
    let err = f
        .tracker
        .create_absence(&f.store, &malformed, Some(42))
        .unwrap_err();
    assert!(matches!(err, TrackerError::Refused(_)), "{err:?}");
    assert!(drained(&f).is_empty(), "nothing may reach Clockodo");
}

#[test]
fn a_booking_whose_form_login_was_replaced_is_refused_before_any_request() {
    let f = fixture(vec![]);
    let mut booking = absence_booking();
    booking.expected_login = Some("someone-else@example.org".into());
    let err = tracking::book_absence(&f.tracker, &f.store, &booking).unwrap_err();
    assert_eq!(err.kind, ErrorKind::Validation);
    assert!(err.message.contains("reconnected"), "{}", err.message);
    assert!(drained(&f).is_empty(), "nothing may reach Clockodo");
}

// ── What refuses, and what it leaves behind ────────────────────────────

const ONE_SUBPROJECT: &str = r#"{"paging":{"items_per_page":5000,"current_page":1,"count_pages":1,"count_items":1},
"data":[{"id":20,"projects_id":10,"name":"Phase 2","active":true,"completed":false,"billable_default":1,"service_assignments":[]}]}"#;

/// The picker lists with a Subproject under the Project.
const PICKERS_WITH_SUBPROJECT: [(&str, &str); 4] = [
    ("200 OK", CUSTOMERS),
    ("200 OK", PROJECTS),
    ("200 OK", ONE_SUBPROJECT),
    ("200 OK", SERVICES),
];

fn lane(f: &Fixture) -> Vec<StoredTimeEntry> {
    f.store
        .lock()
        .unwrap()
        .time_entries_overlapping(i64::MIN, i64::MAX)
        .unwrap()
}

/// Signs in again as the same login, as the settings would.
fn reconnect(f: &Fixture) {
    f.tracker.disconnect(&f.store).unwrap();
    f.tracker
        .connect(&f.store, "ada@example.org", "secret-key")
        .unwrap();
}

#[test]
fn booking_defaults_are_refused_for_a_customer_clockodo_does_not_offer() {
    let round = PICKERS[..4].to_vec();
    let f = fixture([round.clone(), round.clone(), round].concat());
    for refused in [
        tracking::set_customer_project_default(&f.tracker, &f.store, 99, None),
        tracking::set_customer_service_default(&f.tracker, &f.store, 99, 5),
        tracking::set_customer_hidden_from_picker(&f.tracker, &f.store, 99, true),
    ] {
        assert_eq!(
            error_of(refused.unwrap_err()),
            (
                ErrorKind::Validation,
                "that Customer is not currently bookable".into()
            )
        );
    }
    assert!(
        tracking::customer_booking_preferences(&f.store)
            .unwrap()
            .iter()
            .all(|preference| preference.customer_id != 99)
    );
}

#[test]
fn booking_defaults_need_a_connected_tracker() {
    let f = fixture(vec![]);
    f.tracker.disconnect(&f.store).unwrap();
    for refused in [
        tracking::set_customer_project_default(&f.tracker, &f.store, 1, None),
        tracking::set_customer_hidden_from_picker(&f.tracker, &f.store, 1, true),
        tracking::clear_customer_project_default(&f.store, 1),
        tracking::clear_customer_service_default(&f.store, 1),
    ] {
        assert_eq!(refused.unwrap_err().kind, ErrorKind::NeedsLogin);
    }
}

#[test]
fn clearing_a_service_default_keeps_the_project_default() {
    let round = PICKERS[..4].to_vec();
    let f = fixture([round.clone(), round].concat());
    tracking::set_customer_project_default(&f.tracker, &f.store, 1, Some(10)).unwrap();
    tracking::set_customer_service_default(&f.tracker, &f.store, 1, 6).unwrap();

    tracking::clear_customer_service_default(&f.store, 1).unwrap();
    let preferences = tracking::customer_booking_preferences(&f.store).unwrap();
    let preference = preferences.iter().find(|one| one.customer_id == 1).unwrap();
    assert_eq!(preference.service_id, None);
    assert_eq!(preference.service, None);
    assert_eq!(preference.project_id, Some(10));
}

#[test]
fn a_booking_that_ends_before_it_starts_or_has_no_time_is_not_sent() {
    let f = fixture(vec![]);
    for (start, end, why) in [
        (
            "2026-12-14T09:00:00Z",
            "2026-12-14T08:00:00Z",
            "the entry must end after it starts",
        ),
        (
            "2026-12-14T09:00:00Z",
            "2026-12-14T09:00:00Z",
            "the entry must end after it starts",
        ),
        (
            "this morning",
            "2026-12-14T09:00:00Z",
            "\"this morning\" is not a time",
        ),
    ] {
        let booking = Booking {
            start: start.into(),
            end: end.into(),
            ..standup_booking()
        };
        assert_eq!(
            error_of(tracking::book(&f.tracker, &f.store, &booking).unwrap_err()),
            (ErrorKind::Validation, why.into())
        );
    }
    assert!(drained(&f).is_empty(), "nothing may reach Clockodo");
}

#[test]
fn a_booking_before_the_edit_lock_is_not_sent() {
    let f = fixture_me(vec![], ME_LOCKED);
    assert_eq!(
        error_of(tracking::book(&f.tracker, &f.store, &standup_booking()).unwrap_err()),
        (
            ErrorKind::Validation,
            "entries before 2026-12-15 are locked by the edit lock".into()
        )
    );
    assert!(drained(&f).is_empty(), "nothing may reach Clockodo");
}

/// With a fixed and a rolling edit lock, the later one holds.
#[test]
fn the_stricter_of_two_edit_locks_holds() {
    const FIXED_LATER: &str = r#"{"data":{"id":42,"name":"Ada Lovelace","email":"ada@example.org","edit_lock":"2999-01-01","edit_lock_dyn":3}}"#;
    const ROLLING_LATER: &str = r#"{"data":{"id":42,"name":"Ada Lovelace","email":"ada@example.org","edit_lock":"2001-01-01","edit_lock_dyn":3}}"#;
    let lock = |me| {
        let f = fixture_me(vec![], me);
        let lock = f.store.lock().unwrap().edit_lock().unwrap();
        lock.unwrap()
    };
    assert_eq!(lock(FIXED_LATER), "2999-01-01");
    assert!(lock(ROLLING_LATER).as_str() > "2001-01-01");
}

#[test]
fn a_customer_or_service_clockodo_no_longer_offers_is_named() {
    let f = fixture([&PICKERS[..4], &PICKERS[..4]].concat());
    let choice = |customer_id, service_id| Choice {
        customer_id,
        project_id: None,
        subproject_id: None,
        service_id,
        billable: true,
    };
    for (choice, what) in [(choice(99, 5), "customer"), (choice(2, 99), "service")] {
        let booking = Booking {
            choice,
            ..standup_booking()
        };
        assert_eq!(
            error_of(tracking::book(&f.tracker, &f.store, &booking).unwrap_err()),
            (
                ErrorKind::StaleMapping,
                format!("Clockodo no longer offers this {what}; pick another")
            )
        );
    }
    assert!(
        drained(&f)
            .iter()
            .all(|request| !request.starts_with("POST"))
    );
}

#[test]
fn a_subproject_is_offered_and_booked_with_its_project() {
    let f = fixture(
        [
            PICKERS_WITH_SUBPROJECT.to_vec(),
            PICKERS_WITH_SUBPROJECT.to_vec(),
            vec![("200 OK", NOTHING), ("200 OK", CREATED)],
        ]
        .concat(),
    );
    let offered = tracking::booking_pickers(&f.tracker, &f.store).unwrap();
    assert_eq!(
        json_of(&offered.subprojects),
        json!([{"id": 20, "projectId": 10, "name": "Phase 2",
                "billableDefault": true, "serviceAssignments": []}])
    );

    let mut booking = standup_booking();
    booking.choice.subproject_id = Some(20);
    tracking::book(&f.tracker, &f.store, &booking).unwrap();
    let post = drained(&f)
        .into_iter()
        .find(|request| request.starts_with("POST"))
        .unwrap();
    assert_eq!(line_and_body(&post).1["subprojects_id"], 20);
    let suggested = tracking::suggestion(&f.store.lock().unwrap(), "Meetings")
        .unwrap()
        .unwrap();
    assert_eq!(suggested.subproject.as_deref(), Some("Phase 2"));
}

/// An entry gone from Clockodo, or no longer the user's to see, leaves the
/// lane instead of being written again.
#[test]
fn an_edit_of_an_entry_gone_from_clockodo_removes_it_from_the_lane() {
    for answer in [
        ("200 OK", NOTHING),
        ("404 Not Found", r#"{"error":{"message":"not found"}}"#),
    ] {
        let f = fixture([PICKERS[..4].to_vec(), vec![answer]].concat());
        seed_entry(&f, 900, "2026-12-14T08:00:00Z", "2026-12-14T08:15:00Z");
        let (kind, message) = error_of(
            tracking::update_time_entry(&f.tracker, &f.store, &standup_edit()).unwrap_err(),
        );
        assert_eq!(kind, ErrorKind::Validation);
        assert!(message.contains("changed in Clockodo"), "{message}");
        assert!(lane(&f).is_empty());
        assert!(
            drained(&f)
                .iter()
                .all(|request| !request.starts_with("PUT"))
        );
    }
}

/// Neither an unanswered check nor a refused change touches the lane.
#[test]
fn an_edit_clockodo_does_not_take_keeps_the_entry_as_it_was() {
    for (answers, expected) in [
        (
            vec![("503 Service Unavailable", "{}")],
            (ErrorKind::Network, "503"),
        ),
        (
            vec![
                ("200 OK", CURRENT_ENTRY),
                (
                    "403 Forbidden",
                    r#"{"error":{"message":"the entry is billed"}}"#,
                ),
            ],
            (ErrorKind::Validation, "the entry is billed"),
        ),
    ] {
        let f = fixture([PICKERS[..4].to_vec(), answers].concat());
        seed_entry(&f, 900, "2026-12-14T08:00:00Z", "2026-12-14T08:15:00Z");
        let before = lane(&f);
        let (kind, message) = error_of(
            tracking::update_time_entry(&f.tracker, &f.store, &standup_edit()).unwrap_err(),
        );
        assert_eq!(kind, expected.0, "{message}");
        assert!(message.contains(expected.1), "{message}");
        assert_eq!(lane(&f), before);
    }
}

#[test]
fn an_entry_that_left_the_lane_cannot_be_deleted() {
    let f = fixture(vec![]);
    assert_eq!(
        error_of(tracking::delete_time_entry(&f.tracker, &f.store, 900, "UTC").unwrap_err()),
        (
            ErrorKind::Validation,
            "this Time entry is not in the lane".into()
        )
    );
    assert!(drained(&f).is_empty(), "nothing may reach Clockodo");
}

/// The lost answer was a failure after all: the entry is still in Clockodo.
#[test]
fn a_delete_that_did_not_land_keeps_the_entry() {
    let f = fixture(vec![
        ("200 OK", CURRENT_ENTRY),
        ("503 Service Unavailable", "{}"),
        ("200 OK", CREATED),
    ]);
    seed_entry(&f, 900, "2026-12-14T08:00:00Z", "2026-12-14T08:15:00Z");
    let (kind, _) =
        error_of(tracking::delete_time_entry(&f.tracker, &f.store, 900, "UTC").unwrap_err());
    assert_eq!(kind, ErrorKind::Network);
    assert_eq!(lane(&f).len(), 1);
}

#[test]
fn a_delete_answered_after_reconnecting_says_where_the_entry_went() {
    let mut f = fixture_gated(
        vec![("200 OK", CURRENT_ENTRY), ("200 OK", "{}"), ("200 OK", ME)],
        2,
    );
    seed_entry(&f, 900, "2026-12-14T08:00:00Z", "2026-12-14T08:15:00Z");
    let release = f.release.take().unwrap();
    std::thread::scope(|scope| {
        let delete = scope.spawn(|| tracking::delete_time_entry(&f.tracker, &f.store, 900, "UTC"));
        wait_for(&f, "DELETE /api/v2/entries/900");
        reconnect(&f);
        release.send(()).unwrap();
        assert_eq!(
            error_of(delete.join().unwrap().unwrap_err()),
            (
                ErrorKind::Validation,
                "Clockodo was reconnected while deleting: the entry was deleted from the \
                 previous login; check its Time entries in Clockodo"
                    .into()
            )
        );
    });
}

/// The booked entry could not be stored, and the login changed before the
/// span was read back: it is the previous login's and stays out.
#[test]
fn an_unstored_booking_is_not_recorded_under_a_new_login() {
    let mut f = fixture_gated(
        [
            PICKERS.to_vec(),
            vec![("200 OK", CREATED), ("200 OK", FOUND), ("200 OK", ME)],
        ]
        .concat(),
        7,
    );
    break_writes(&f, "time_entries");
    let release = f.release.take().unwrap();
    std::thread::scope(|scope| {
        let booking = scope.spawn(|| tracking::book(&f.tracker, &f.store, &standup_booking()));
        wait_for(&f, "POST /api/v2/entries");
        wait_for(&f, "GET /api/v2/entries");
        repair_writes(&f);
        reconnect(&f);
        release.send(()).unwrap();
        assert_eq!(
            error_of(booking.join().unwrap().unwrap_err()),
            (
                ErrorKind::BookingUncertain,
                "Clockodo created entry #900 but the account changed before it could be \
                 recorded locally; refresh the lane instead of booking again"
                    .into()
            )
        );
    });
    assert!(lane(&f).is_empty());
}

#[test]
fn an_unstored_absence_is_not_recorded_under_a_new_login() {
    let mut f = fixture_with(
        vec![
            ("200 OK", NO_ABSENCES),
            ("200 OK", CHRISTMAS_ABSENCE),
            ("200 OK", APPROVED_CHRISTMAS),
            ("200 OK", ME),
        ],
        ME,
        Some(3),
        None,
    );
    break_writes(&f, "absences");
    let release = f.release.take().unwrap();
    std::thread::scope(|scope| {
        let booking =
            scope.spawn(|| tracking::book_absence(&f.tracker, &f.store, &absence_booking()));
        wait_for(&f, "POST /api/v4/absences");
        wait_for(&f, "GET /api/v4/absences");
        repair_writes(&f);
        reconnect(&f);
        release.send(()).unwrap();
        let (kind, message) = error_of(booking.join().unwrap().unwrap_err());
        assert_eq!(kind, ErrorKind::BookingUncertain);
        assert!(message.contains("the account changed"), "{message}");
    });
    let range = views::get_time_tracking_range(&f.store.lock().unwrap(), &absence_week()).unwrap();
    assert!(range.absences.is_empty());
}

#[test]
fn an_absence_refusal_names_every_field_in_plain_words() {
    let everything = "Clockodo does not accept start date, half day, sick note, note, type, \
                      cost centre for this Absence type";
    assert_eq!(
        absence_refusal(
            r#"{"errors":[{"error":{"type":"FieldsShouldBeEmpty","details":
                {"fields":["date_since","half_day","sick_note","note","type","cost_centre"]}}}]}"#
        ),
        everything
    );
    assert_eq!(
        absence_refusal(
            r#"{"errors":[{"error":{"type":"FieldsShouldBeEmpty","details":{"half_day":["no"]}}}]}"#
        ),
        "Clockodo does not accept half day for this Absence type"
    );
    assert_eq!(
        absence_refusal(r#"{"errors":[{"error":{"type":"FieldsShouldBeEmpty","details":5}}]}"#),
        "Some fields are not accepted for this Absence type"
    );
    assert_eq!(
        absence_refusal(r#"{"errors":[{"error":{"type":"AbsenceHasToBeDeclined"}}]}"#),
        "This Absence has to be declined in Clockodo before it can be deleted there"
    );
}

#[test]
fn an_absence_collision_on_one_day_names_that_day_once() {
    const EXISTING: &str = r#"{"data":[{"id":7,"users_id":42,"date_since":"2026-12-22","date_until":"2026-12-22","type":1,"status":1,"is_half_day":false,"count_days":1,"count_hours":null,"sick_note":null,"note":null,"public_note":null}]}"#;
    const COLLISION: &str = r#"{"errors":[{"error":{"type":"AbsenceCollision","details":{"colliding_absences":[7]}}}]}"#;
    let f = fixture_scripted(vec![
        ("200 OK", EXISTING),
        ("422 Unprocessable Entity", COLLISION),
    ]);
    let err = tracking::book_absence(&f.tracker, &f.store, &absence_booking()).unwrap_err();
    assert_eq!(
        err.message,
        "An Absence already covers part of this span: 2026-12-22"
    );
}

/// Whether the user may try again depends on whether Clockodo can have
/// booked the Absence.
#[test]
fn an_absence_clockodo_does_not_confirm_says_whether_to_try_again() {
    let unreadable = ("200 OK", r#"{"data":{"id":77}}"#);
    for (answers, expected) in [
        (
            vec![("403 Forbidden", r#"{"error":{"message":"no Absences"}}"#)],
            ErrorKind::Validation,
        ),
        (vec![("429 Too Many Requests", "{}")], ErrorKind::Network),
        (
            vec![unreadable, ("503 Service Unavailable", "{}")],
            ErrorKind::BookingUncertain,
        ),
        (
            vec![("DROP", ""), ("DROP", "")],
            ErrorKind::BookingUncertain,
        ),
    ] {
        let f = fixture_scripted([vec![("200 OK", NO_ABSENCES)], answers].concat());
        let err = tracking::book_absence(&f.tracker, &f.store, &absence_booking()).unwrap_err();
        assert_eq!(err.kind, expected, "{}", err.message);
        let range =
            views::get_time_tracking_range(&f.store.lock().unwrap(), &absence_week()).unwrap();
        assert!(range.absences.is_empty());
        let posts = drained(&f);
        assert_eq!(
            posts.iter().filter(|one| one.starts_with("POST")).count(),
            1
        );
    }
}

#[test]
fn work_on_a_long_absence_is_refused_naming_its_first_and_last_day() {
    for (until, span) in [
        ("2026-12-18", "Dec 14 to Dec 18, 2026"),
        ("2027-01-02", "Dec 14, 2026 to Jan 2, 2027"),
    ] {
        let absence = json!({"data": [{
            "id": 70, "users_id": 42, "date_since": "2026-12-14", "date_until": until,
            "type": 1, "status": 1, "is_half_day": false, "count_days": 5,
            "count_hours": null, "sick_note": null, "note": null, "public_note": null,
        }]});
        let f = fixture_scripted(
            [
                PICKERS[..4].to_vec(),
                vec![
                    ("200 OK", NO_ABSENCES),
                    ("200 OK", absence.to_string().leak()),
                ],
            ]
            .concat(),
        );
        assert_eq!(
            error_of(tracking::book(&f.tracker, &f.store, &standup_booking()).unwrap_err()),
            (
                ErrorKind::DoubleBooking,
                format!("Cannot book work on {span}: Holiday from quota")
            )
        );
    }
}

/// An answer tca can't read must not empty the lane; a running clock is no
/// Time entry yet.
#[test]
fn a_refresh_keeps_the_lane_when_the_answer_is_unreadable() {
    const BAD_TIME: &str = r#"{"paging":{"items_per_page":1000,"current_page":1,"count_pages":1,"count_items":1},
"entries":[{"id":1,"time_since":"noon","time_until":"2026-12-14T09:00:00Z","duration":60}]}"#;
    const RUNNING: &str = r#"{"paging":{"items_per_page":1000,"current_page":1,"count_pages":1,"count_items":1},
"entries":[{"id":1,"time_since":"2026-12-14T08:00:00Z","time_until":null,"duration":60}]}"#;
    let f = fixture(vec![
        ("200 OK", "<html>busy</html>"),
        ("200 OK", BAD_TIME),
        ("200 OK", RUNNING),
        ("200 OK", CUSTOMERS),
    ]);
    seed_entry(&f, 900, "2026-12-14T08:00:00Z", "2026-12-14T08:15:00Z");
    let window = api::range_window("2026-12-14", "2026-12-20", "Europe/Berlin").unwrap();
    let refresh = || f.tracker.refresh(&f.store, window.start, window.end);

    for _ in 0..2 {
        let err = refresh().unwrap_err();
        assert!(matches!(err, TrackerError::Server(_)), "{err:?}");
        assert_eq!(lane(&f).len(), 1);
    }
    refresh().unwrap();
    assert!(lane(&f).is_empty(), "a running clock is not shown");
}
