// Copyright 2026 hrzlgnm
// SPDX-License-Identifier: MIT

//! The CalDAV sync engine (issue #32), through the public API only: the
//! hermetic Radicale rig for the real sync paths, scripted fakes for the
//! server quirks no rig reproduces.

use std::sync::Mutex;

use jiff::Timestamp;
use tca_core::store::{AccountId, CalendarId, NewAccount, Store, SyncState, Target};
use tca_core::sync::{Credentials, Sync, SyncActivityObserver, SyncError};

fn rig_url() -> String {
    std::env::var("TCA_TEST_RADICALE_URL").unwrap_or_else(|_| "http://127.0.0.1:5233".into())
}

/// The rig user the sync tests run as: `sync`, never `tca`, so their scratch
/// Calendars never show up in another test target's principal.
const RIG_USER: &str = "sync";
const RIG_PASSWORD: &str = "sync";

fn rig() -> (tempfile::TempDir, Mutex<Store>) {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(&dir.path().join("tca.db")).unwrap();
    (dir, Mutex::new(store))
}

fn lock(store: &Mutex<Store>) -> std::sync::MutexGuard<'_, Store> {
    store
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

fn account(store: &Mutex<Store>) -> AccountId {
    lock(store)
        .add_account(&NewAccount {
            base_url: format!("{}/", rig_url()),
            username: RIG_USER.into(),
            email_address: "Rig".into(),
        })
        .unwrap()
}

fn creds(account: AccountId) -> Credentials {
    Credentials {
        account,
        base_url: format!("{}/", rig_url()),
        username: RIG_USER.into(),
        password: RIG_PASSWORD.into(),
    }
}

/// The test clock for a push.
fn now() -> Timestamp {
    Timestamp::now()
}

fn event(uid: &str) -> Vec<u8> {
    format!(
        "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//tca//tests//EN\r\n\
         BEGIN:VEVENT\r\nUID:{uid}\r\nDTSTAMP:20261201T000000Z\r\n\
         DTSTART:20261214T090000Z\r\nDTEND:20261214T091500Z\r\n\
         SUMMARY:Synced\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n"
    )
    .into_bytes()
}

fn rig_put(url: &str, body: &[u8]) {
    let response = reqwest::blocking::Client::new()
        .put(url)
        .basic_auth(RIG_USER, Some(RIG_PASSWORD))
        .header("Content-Type", "text/calendar; charset=utf-8")
        .body(body.to_vec())
        .send()
        .unwrap();
    assert!(
        response.status().is_success(),
        "PUT {url}: {}",
        response.status()
    );
}

fn rig_delete(url: &str) {
    let response = reqwest::blocking::Client::new()
        .delete(url)
        .basic_auth(RIG_USER, Some(RIG_PASSWORD))
        .send()
        .unwrap();
    assert!(
        response.status().is_success(),
        "DELETE {url}: {}",
        response.status()
    );
}

fn mkcalendar(url: &str) {
    let body = r#"<?xml version="1.0" encoding="utf-8"?>
<mkcalendar xmlns="urn:ietf:params:xml:ns:caldav" xmlns:d="DAV:"><d:set><d:prop><d:displayname>Sync test</d:displayname></d:prop></d:set></mkcalendar>"#;
    let response = reqwest::blocking::Client::new()
        .request(reqwest::Method::from_bytes(b"MKCALENDAR").unwrap(), url)
        .basic_auth(RIG_USER, Some(RIG_PASSWORD))
        .header("Content-Type", "application/xml; charset=utf-8")
        .body(body)
        .send()
        .unwrap();
    assert!(
        response.status().is_success(),
        "MKCALENDAR {url}: {}",
        response.status()
    );
}

/// A scratch Calendar that only this test uses, so parallel tests never see
/// each other's Events. Deleted on drop, so even a failing test leaves the
/// rig behind as it found it.
struct Scratch {
    cal: CalendarId,
    href: String,
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let url = format!("{}{}", rig_url(), self.href);
        let _ = reqwest::blocking::Client::new()
            .delete(&url)
            .basic_auth(RIG_USER, Some(RIG_PASSWORD))
            .send();
    }
}

/// A scratch Calendar that only this test uses. The href is unique per run;
/// leftovers from a failed run never collide.
fn scratch(store: &Mutex<Store>, account: AccountId, tag: &str) -> Scratch {
    let href = format!("/sync/sync-{tag}-{}/", now().as_nanosecond());
    mkcalendar(&format!("{}{}", rig_url(), href));
    let cal = lock(store)
        .add_calendar(account, &href, "Sync test")
        .unwrap();
    Scratch { cal, href }
}

#[test]
fn a_first_sync_pulls_every_event_with_its_etag_and_remembers_where_it_got_to() {
    let (_dir, store) = rig();
    let id = account(&store);
    lock(&store)
        .add_calendar(id, "/sync/seed/", "Seed")
        .unwrap();

    let reports = Sync::new()
        .sync_account(&store, &creds(id), now(), false)
        .unwrap();
    assert_eq!(reports.len(), 1);
    let report = &reports[0];
    assert_eq!(report.fetched, 4, "the seeded Events");
    assert_eq!(report.removed, 0);
    assert!(report.reconciled, "the first sync is a full listing");

    let stored = lock(&store).resource_etags(report.calendar).unwrap();
    assert_eq!(stored.len(), 4);
    assert!(stored.iter().all(|(_, etag)| etag.is_some()));

    let state = lock(&store).sync_state(report.calendar).unwrap();
    assert!(state.sync_token.is_some());
    assert!(state.ctag.is_some());
    assert!(state.last_reconcile.is_some());
}

#[test]
fn a_second_sync_with_nothing_new_fetches_nothing_and_skips_the_reconcile() {
    let (_dir, store) = rig();
    let id = account(&store);
    let scratch = scratch(&store, id, "quiet");
    let cal = scratch.cal;

    let sync = Sync::new();
    let first = &sync.sync_account(&store, &creds(id), now(), false).unwrap()[0];
    assert_eq!(first.calendar, cal);
    assert_eq!(first.fetched, 0);
    let second = &sync.sync_account(&store, &creds(id), now(), false).unwrap()[0];
    assert_eq!(second.fetched, 0);
    assert_eq!(second.removed, 0);
    assert!(
        !second.reconciled,
        "nothing changed and the reconcile is fresh"
    );
}

#[derive(Debug, PartialEq)]
enum Recorded {
    Plan(Vec<CalendarId>),
    PlanUnknown,
    Started(CalendarId),
    Finished(CalendarId),
}

#[derive(Default)]
struct Observed(Mutex<Vec<Recorded>>);

impl SyncActivityObserver for Observed {
    fn plan(&self, calendars: &[CalendarId]) {
        self.0
            .lock()
            .unwrap()
            .push(Recorded::Plan(calendars.to_vec()));
    }

    fn plan_unknown(&self) {
        self.0.lock().unwrap().push(Recorded::PlanUnknown);
    }

    fn calendar_started(&self, calendar: CalendarId) {
        self.0.lock().unwrap().push(Recorded::Started(calendar));
    }

    fn calendar_finished(&self, calendar: CalendarId) {
        self.0.lock().unwrap().push(Recorded::Finished(calendar));
    }
}

#[test]
fn a_run_reports_its_plan_and_brackets_each_calendars_work() {
    let (_dir, store) = rig();
    let id = account(&store);
    lock(&store)
        .add_calendar(id, "/sync/seed/", "Seed")
        .unwrap();
    let scratch = scratch(&store, id, "observed");
    let observed = Observed::default();

    let (reports, error) =
        Sync::new().sync_account_detailed_observed(&store, &creds(id), now(), false, &observed);
    assert!(error.is_none());

    let events = observed.0.lock().unwrap();
    let at = |wanted: &Recorded| {
        events
            .iter()
            .enumerate()
            .filter_map(|(index, event)| (event == wanted).then_some(index))
            .collect::<Vec<_>>()
    };
    assert!(
        matches!(events.first(), Some(Recorded::Plan(_))),
        "the plan comes before any Calendar work"
    );
    // The final plan: a re-list may report a new one mid-run.
    let planned = events
        .iter()
        .rev()
        .find_map(|event| match event {
            Recorded::Plan(planned) => Some(planned),
            _ => None,
        })
        .expect("a plan is reported");
    assert!(planned.contains(&scratch.cal));
    // Every Calendar that was ever started is bracketed, even one a re-list
    // dropped from the final plan.
    let mut started_calendars: Vec<CalendarId> = events
        .iter()
        .filter_map(|event| match event {
            Recorded::Started(calendar) => Some(*calendar),
            _ => None,
        })
        .collect();
    started_calendars.sort_by_key(|calendar| calendar.raw());
    started_calendars.dedup();
    for calendar in &started_calendars {
        let started = at(&Recorded::Started(*calendar));
        let finished = at(&Recorded::Finished(*calendar));
        assert_eq!(started.len(), 1, "one start per started Calendar");
        assert_eq!(finished.len(), 1, "one finish per started Calendar");
        assert!(
            started[0] < finished[0],
            "work is bracketed, not just started"
        );
    }
    for calendar in planned {
        assert!(
            started_calendars.contains(calendar),
            "every finally-planned Calendar is started"
        );
    }
    assert_eq!(
        reports.len(),
        started_calendars.len(),
        "every started Calendar reported exactly once"
    );
    // A re-list can drop a Calendar after it started: a start must follow
    // the plan in force at that moment, not merely any plan that ever named it.
    let planned_before = |index: usize, calendar: CalendarId| {
        events[..index]
            .iter()
            .rev()
            .find_map(|event| match event {
                Recorded::Plan(plan) => Some(plan.contains(&calendar)),
                Recorded::PlanUnknown => Some(false),
                _ => None,
            })
            .unwrap_or(false)
    };
    assert!(
        events.iter().enumerate().all(
            |(index, event)| !matches!(event, Recorded::Started(c) if !planned_before(index, *c))
        ),
        "a Calendar starts only under a plan that names it"
    );
}

#[test]
fn an_event_created_on_the_server_is_fetched_with_its_etag() {
    let (_dir, store) = rig();
    let id = account(&store);
    let scratch = scratch(&store, id, "created");
    let (cal, href) = (scratch.cal, scratch.href.clone());
    let sync = Sync::new();
    sync.sync_account(&store, &creds(id), now(), false).unwrap();

    let resource = format!("{href}created.ics");
    rig_put(&format!("{}{resource}", rig_url()), &event("created@tca"));
    let report = &sync.sync_account(&store, &creds(id), now(), false).unwrap()[0];
    assert_eq!(report.calendar, cal);
    assert_eq!(report.fetched, 1);

    let stored = lock(&store).server_copy(cal, &resource).unwrap().unwrap();
    // Radicale reorders properties on store, so the copy is the server's
    // version, never the bytes sent: same Event, different order.
    assert_eq!(
        tca_core::ical::EventResource::parse(&stored.raw)
            .unwrap()
            .uid(),
        "created@tca"
    );
    assert!(stored.etag.is_some());
    rig_delete(&format!("{}{resource}", rig_url()));
}

#[test]
fn an_event_deleted_on_the_server_is_forgotten() {
    let (_dir, store) = rig();
    let id = account(&store);
    let scratch = scratch(&store, id, "deleted");
    let (cal, href) = (scratch.cal, scratch.href.clone());
    let sync = Sync::new();
    sync.sync_account(&store, &creds(id), now(), false).unwrap();

    let resource = format!("{href}deleted.ics");
    let url = format!("{}{resource}", rig_url());
    rig_put(&url, &event("deleted@tca"));
    sync.sync_account(&store, &creds(id), now(), false).unwrap();
    assert!(lock(&store).server_copy(cal, &resource).unwrap().is_some());

    rig_delete(&url);
    let report = &sync.sync_account(&store, &creds(id), now(), false).unwrap()[0];
    assert_eq!(report.removed, 1);
    assert!(lock(&store).server_copy(cal, &resource).unwrap().is_none());
}

#[test]
fn a_rejected_sync_token_resyncs_from_scratch() {
    let (_dir, store) = rig();
    let id = account(&store);
    let scratch = scratch(&store, id, "stale");
    let cal = scratch.cal;
    let sync = Sync::new();
    sync.sync_account(&store, &creds(id), now(), false).unwrap();

    lock(&store)
        .set_sync_state(
            cal,
            &SyncState {
                sync_token: Some("bogus".into()),
                ctag: Some("\"bogus\"".into()),
                last_reconcile: Some(now()),
            },
        )
        .unwrap();
    // Radicale rejects the bogus token; Nextcloud and SOGo would silently
    // return a partial list, which the daily reconcile below still catches.
    let report = &sync.sync_account(&store, &creds(id), now(), false).unwrap()[0];
    assert!(report.reconciled);
    let state = lock(&store).sync_state(cal).unwrap();
    assert_ne!(state.sync_token.as_deref(), Some("bogus"));
}

// The quirks no rig reproduces, through scripted fakes: silent partial
// change lists, the SOGo DAV time window, servers without sync-collection.

struct Exchange {
    method: &'static str,
    path: &'static str,
    status: &'static str,
    body: &'static str,
    headers: Vec<(&'static str, &'static str)>,
}

/// Serves each canned response in order, checking the request line, and sends
/// every raw request it saw.
fn scripted(exchanges: Vec<Exchange>) -> (String, std::sync::mpsc::Receiver<Vec<String>>) {
    scripted_with(exchanges, |_| {})
}

/// [`scripted`], calling `before` with each exchange's index once its
/// request arrived and before it is answered.
fn scripted_with(
    exchanges: Vec<Exchange>,
    before: impl Fn(usize) + Send + 'static,
) -> (String, std::sync::mpsc::Receiver<Vec<String>>) {
    use std::{
        io::{Read, Write},
        net::TcpListener,
        sync::mpsc,
        thread,
        time::Duration,
    };

    let server = TcpListener::bind("127.0.0.1:0").unwrap();
    let base = format!("http://{}/", server.local_addr().unwrap());
    let (sent_requests, received_requests) = mpsc::channel();
    thread::spawn(move || {
        let mut seen = Vec::new();
        for (index, exchange) in exchanges.into_iter().enumerate() {
            let (mut conn, _) = server.accept().unwrap();
            conn.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
            let mut raw = Vec::new();
            let mut buf = [0; 4096];
            loop {
                let n = conn.read(&mut buf).unwrap_or(0);
                raw.extend_from_slice(&buf[..n]);
                let text = String::from_utf8_lossy(&raw);
                let complete = text.find("\r\n\r\n").is_some_and(|end| {
                    let headers = &text[..end];
                    let length = headers
                        .lines()
                        .filter_map(|line| {
                            line.split_once(':').and_then(|(name, value)| {
                                name.eq_ignore_ascii_case("content-length")
                                    .then(|| value.trim().parse::<usize>().ok())
                            })
                        })
                        .flatten()
                        .next()
                        .unwrap_or(0);
                    raw.len() >= end + 4 + length || n == 0
                });
                if complete {
                    break;
                }
            }
            let text = String::from_utf8_lossy(&raw).into_owned();
            assert!(
                text.starts_with(&format!("{} {} ", exchange.method, exchange.path)),
                "expected {} {}, got {}",
                exchange.method,
                exchange.path,
                text.lines().next().unwrap_or("")
            );
            seen.push(text);
            before(index);
            let mut head = format!(
                "HTTP/1.1 {}\r\nContent-Length: {}\r\n",
                exchange.status,
                exchange.body.len()
            );
            for (name, value) in &exchange.headers {
                head.push_str(&format!("{name}: {value}\r\n"));
            }
            head.push_str("Connection: close\r\n\r\n");
            let _ = conn.write_all(head.as_bytes());
            let _ = conn.write_all(exchange.body.as_bytes());
        }
        let _ = sent_requests.send(seen);
    });
    (base, received_requests)
}

const CTAG_C2: &str = r#"<?xml version="1.0"?>
<d:multistatus xmlns:d="DAV:" xmlns:cs="http://calendarserver.org/ns/">
  <d:response><d:href>/cal/</d:href><d:propstat><d:prop>
   <cs:getctag>"c2"</cs:getctag></d:prop>
   <d:status>HTTP/1.1 200 OK</d:status></d:propstat></d:response>
</d:multistatus>"#;

const CTAG_C1: &str = r#"<?xml version="1.0"?>
<d:multistatus xmlns:d="DAV:" xmlns:cs="http://calendarserver.org/ns/">
  <d:response><d:href>/cal/</d:href><d:propstat><d:prop>
   <cs:getctag>"c1"</cs:getctag></d:prop>
   <d:status>HTTP/1.1 200 OK</d:status></d:propstat></d:response>
</d:multistatus>"#;

fn partial_report() -> &'static str {
    // Nextcloud and SOGo accept a stale token and answer a partial list: the
    // deletion of a.ics is missing here, only the reconcile catches it.
    r#"<?xml version="1.0"?>
<d:multistatus xmlns:d="DAV:">
  <d:sync-token>tok2</d:sync-token>
</d:multistatus>"#
}

fn listing_without_a() -> &'static str {
    r#"<?xml version="1.0"?>
<d:multistatus xmlns:d="DAV:">
  <d:response><d:href>/cal/</d:href><d:propstat><d:prop>
   <d:resourcetype><d:collection/></d:resourcetype></d:prop>
   <d:status>HTTP/1.1 200 OK</d:status></d:propstat></d:response>
</d:multistatus>"#
}

fn fake_store(
    base: &str,
    cal_href: &str,
) -> (tempfile::TempDir, Mutex<Store>, Credentials, CalendarId) {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(&dir.path().join("tca.db")).unwrap();
    let account = store
        .add_account(&NewAccount {
            base_url: base.into(),
            username: "me".into(),
            email_address: "Fake".into(),
        })
        .unwrap();
    // These fakes script the requests after discovery: mark it as probed so
    // the one-time principal probe does not ask for an exchange they do not
    // expect (the rig-based tests exercise the real probe).
    store.set_account_scheduling(account, false).unwrap();
    let cal = store.add_calendar(account, cal_href, "Fake").unwrap();
    let creds = Credentials {
        account,
        base_url: base.into(),
        username: "me".into(),
        password: "secret".into(),
    };
    (dir, Mutex::new(store), creds, cal)
}

fn state_with_a(store: &Mutex<Store>, cal: CalendarId) {
    lock(store)
        .record_server_copy(cal, "/cal/a.ics", Some("\"1\""), &event("a@tca"))
        .unwrap();
    lock(store)
        .set_sync_state(
            cal,
            &SyncState {
                sync_token: Some("tok1".into()),
                ctag: Some("\"c1\"".into()),
                last_reconcile: Some(now()),
            },
        )
        .unwrap();
}

#[test]
fn a_deletion_the_report_misses_but_the_listing_confirms_is_forgotten() {
    let (base, _requests) = scripted(vec![
        Exchange {
            method: "PROPFIND",
            path: "/cal/",
            status: "207 Multi-Status",
            body: CTAG_C2,
            headers: vec![],
        },
        Exchange {
            method: "REPORT",
            path: "/cal/",
            status: "207 Multi-Status",
            body: partial_report(),
            headers: vec![],
        },
        Exchange {
            method: "PROPFIND",
            path: "/cal/",
            status: "207 Multi-Status",
            body: listing_without_a(),
            headers: vec![],
        },
        // Missing from the listing and not reported deleted: confirmed gone.
        Exchange {
            method: "GET",
            path: "/cal/a.ics",
            status: "404 Not Found",
            body: "",
            headers: vec![],
        },
    ]);
    let (_dir, store, creds, cal) = fake_store(&base, "/cal/");
    state_with_a(&store, cal);

    let report = &Sync::new()
        .sync_account(&store, &creds, now(), false)
        .unwrap()[0];
    assert_eq!(report.removed, 1);
    assert!(report.reconciled);
    assert!(
        lock(&store)
            .server_copy(cal, "/cal/a.ics")
            .unwrap()
            .is_none()
    );
}

#[test]
fn a_calendar_disabled_while_it_is_pulled_stores_nothing_more() {
    let db = std::sync::Arc::new(std::sync::OnceLock::<(std::path::PathBuf, CalendarId)>::new());
    let disable = std::sync::Arc::clone(&db);
    let (base, _requests) = scripted_with(
        vec![
            Exchange {
                method: "PROPFIND",
                path: "/cal/",
                status: "207 Multi-Status",
                body: CTAG_C2,
                headers: vec![],
            },
            Exchange {
                method: "REPORT",
                path: "/cal/",
                status: "207 Multi-Status",
                body: partial_report(),
                headers: vec![],
            },
            Exchange {
                method: "PROPFIND",
                path: "/cal/",
                status: "207 Multi-Status",
                body: listing_without_a(),
                headers: vec![],
            },
            Exchange {
                method: "GET",
                path: "/cal/a.ics",
                status: "404 Not Found",
                body: "",
                headers: vec![],
            },
        ],
        // The user disables the Calendar while the server answers the GET
        // that would confirm a.ics gone.
        move |index| {
            if index == 3 {
                let (path, cal) = disable.get().unwrap();
                Store::open(path)
                    .unwrap()
                    .set_calendar_disabled(*cal, true)
                    .unwrap();
            }
        },
    );
    let (dir, store, creds, cal) = fake_store(&base, "/cal/");
    db.set((dir.path().join("tca.db"), cal)).unwrap();
    state_with_a(&store, cal);

    let reports = Sync::new()
        .sync_account(&store, &creds, now(), false)
        .unwrap();
    assert_eq!(reports.len(), 1);
    assert_eq!(reports[0].failed, None, "a dormant Calendar is no failure");
    assert!(
        lock(&store)
            .server_copy(cal, "/cal/a.ics")
            .unwrap()
            .is_some_and(|kept| !kept.deleted),
        "Disable stops the pull before its next write"
    );
    let state = lock(&store).sync_state(cal).unwrap();
    assert_eq!(state.sync_token.as_deref(), Some("tok1"), "{state:?}");
}

#[test]
fn a_calendar_disabled_while_it_pushes_holds_the_rest_of_its_changes() {
    let a_body: &'static str =
        Box::leak(String::from_utf8(event("a@tca")).unwrap().into_boxed_str());
    let db = std::sync::Arc::new(std::sync::OnceLock::<(std::path::PathBuf, CalendarId)>::new());
    let disable = std::sync::Arc::clone(&db);
    let (base, _requests) = scripted_with(
        vec![
            Exchange {
                method: "PROPFIND",
                path: "/cal/",
                status: "207 Multi-Status",
                body: CTAG_C1,
                headers: vec![],
            },
            Exchange {
                method: "GET",
                path: "/cal/a.ics",
                status: "200 OK",
                body: a_body,
                headers: vec![("ETag", "\"1\"")],
            },
            Exchange {
                method: "PUT",
                path: "/cal/a.ics",
                status: "204 No Content",
                body: "",
                headers: vec![],
            },
            Exchange {
                method: "GET",
                path: "/cal/a.ics",
                status: "200 OK",
                body: a_body,
                headers: vec![("ETag", "\"2\"")],
            },
        ],
        // The user disables the Calendar while the server takes a.ics.
        move |index| {
            if index == 2 {
                let (path, cal) = disable.get().unwrap();
                Store::open(path)
                    .unwrap()
                    .set_calendar_disabled(*cal, true)
                    .unwrap();
            }
        },
    );
    let (dir, store, creds, cal) = fake_store(&base, "/cal/");
    db.set((dir.path().join("tca.db"), cal)).unwrap();
    state_with_a(&store, cal);
    lock(&store)
        .record_server_copy(cal, "/cal/b.ics", Some("\"1\""), &event("b@tca"))
        .unwrap();
    for href in ["/cal/a.ics", "/cal/b.ics"] {
        let target = Target {
            calendar: cal,
            href: href.into(),
            recurrence_id: String::new(),
        };
        tca_core::pending::queue_retitle(&lock(&store), &target, "Retitled").unwrap();
    }

    let reports = Sync::new()
        .sync_account(&store, &creds, now(), false)
        .unwrap();
    assert_eq!(reports.len(), 1);
    assert_eq!(reports[0].failed, None, "a dormant Calendar is no failure");
    let changes = lock(&store).pending_changes().unwrap();
    assert_eq!(changes.len(), 1, "a.ics landed: {changes:?}");
    assert_eq!(changes[0].target.href, "/cal/b.ics");
    assert!(
        matches!(changes[0].state, tca_core::store::ChangeState::Pending)
            && changes[0].next_attempt_at.is_none(),
        "b.ics is held, never tried: {:?}",
        changes[0]
    );
}

#[test]
fn a_calendar_disabled_while_it_pushes_does_not_stop_the_other_calendars() {
    let a_body: &'static str =
        Box::leak(String::from_utf8(event("a@tca")).unwrap().into_boxed_str());
    let b_body: &'static str =
        Box::leak(String::from_utf8(event("b@tca")).unwrap().into_boxed_str());
    let db = std::sync::Arc::new(std::sync::OnceLock::<(std::path::PathBuf, CalendarId)>::new());
    let disable = std::sync::Arc::clone(&db);
    let (base, _requests) = scripted_with(
        vec![
            Exchange {
                method: "GET",
                path: "/cal/a.ics",
                status: "200 OK",
                body: a_body,
                headers: vec![("ETag", "\"1\"")],
            },
            Exchange {
                method: "PUT",
                path: "/cal/a.ics",
                status: "204 No Content",
                body: "",
                headers: vec![],
            },
            Exchange {
                method: "GET",
                path: "/cal/a.ics",
                status: "200 OK",
                body: a_body,
                headers: vec![("ETag", "\"2\"")],
            },
            Exchange {
                method: "GET",
                path: "/two/b.ics",
                status: "200 OK",
                body: b_body,
                headers: vec![("ETag", "\"1\"")],
            },
            Exchange {
                method: "PUT",
                path: "/two/b.ics",
                status: "204 No Content",
                body: "",
                headers: vec![],
            },
            Exchange {
                method: "GET",
                path: "/two/b.ics",
                status: "200 OK",
                body: b_body,
                headers: vec![("ETag", "\"2\"")],
            },
        ],
        // The user disables the first Calendar while the server takes a.ics.
        move |index| {
            if index == 1 {
                let (path, cal) = disable.get().unwrap();
                Store::open(path)
                    .unwrap()
                    .set_calendar_disabled(*cal, true)
                    .unwrap();
            }
        },
    );
    let (dir, store, creds, cal) = fake_store(&base, "/cal/");
    db.set((dir.path().join("tca.db"), cal)).unwrap();
    let two = lock(&store)
        .add_calendar(creds.account, "/two/", "Two")
        .unwrap();
    for (calendar, href, uid) in [
        (cal, "/cal/a.ics", "a@tca"),
        (cal, "/cal/c.ics", "c@tca"),
        (two, "/two/b.ics", "b@tca"),
    ] {
        lock(&store)
            .record_server_copy(calendar, href, Some("\"1\""), &event(uid))
            .unwrap();
        let target = Target {
            calendar,
            href: href.into(),
            recurrence_id: String::new(),
        };
        tca_core::pending::queue_retitle(&lock(&store), &target, "Retitled").unwrap();
    }

    let report = Sync::new()
        .push_pending(&store, &creds, now())
        .expect("a dormant Calendar does not fail the push");
    assert_eq!(
        report.pushed, 2,
        "a.ics landed, and so did b.ics: {report:?}"
    );
    let changes = lock(&store).pending_changes().unwrap();
    assert_eq!(changes.len(), 1, "{changes:?}");
    assert_eq!(changes[0].target.href, "/cal/c.ics", "c.ics is held");
    assert!(changes[0].next_attempt_at.is_none(), "{:?}", changes[0]);
}

#[test]
fn a_calendar_disabled_while_a_write_is_refused_keeps_its_changes() {
    let a_body: &'static str =
        Box::leak(String::from_utf8(event("a@tca")).unwrap().into_boxed_str());
    let db = std::sync::Arc::new(std::sync::OnceLock::<(std::path::PathBuf, CalendarId)>::new());
    let disable = std::sync::Arc::clone(&db);
    let (base, _requests) = scripted_with(
        vec![
            Exchange {
                method: "GET",
                path: "/cal/a.ics",
                status: "200 OK",
                body: a_body,
                headers: vec![("ETag", "\"1\"")],
            },
            Exchange {
                method: "PUT",
                path: "/cal/a.ics",
                status: "403 Forbidden",
                body: "",
                headers: vec![],
            },
        ],
        // The user disables the Calendar while the server refuses a.ics:
        // the refusal would revert every change, but they are held.
        move |index| {
            if index == 1 {
                let (path, cal) = disable.get().unwrap();
                Store::open(path)
                    .unwrap()
                    .set_calendar_disabled(*cal, true)
                    .unwrap();
            }
        },
    );
    let (dir, store, creds, cal) = fake_store(&base, "/cal/");
    db.set((dir.path().join("tca.db"), cal)).unwrap();
    for (href, uid) in [("/cal/a.ics", "a@tca"), ("/cal/b.ics", "b@tca")] {
        lock(&store)
            .record_server_copy(cal, href, Some("\"1\""), &event(uid))
            .unwrap();
        let target = Target {
            calendar: cal,
            href: href.into(),
            recurrence_id: String::new(),
        };
        tca_core::pending::queue_retitle(&lock(&store), &target, "Retitled").unwrap();
    }

    let report = Sync::new().push_pending(&store, &creds, now()).unwrap();
    assert_eq!(report.reverted, 0, "{report:?}");
    let changes = lock(&store).pending_changes().unwrap();
    assert_eq!(changes.len(), 2, "{changes:?}");
    assert!(
        changes
            .iter()
            .all(|change| matches!(change.state, tca_core::store::ChangeState::Pending)),
        "held for re-enable, not reverted: {changes:?}"
    );
}

#[test]
fn a_resource_hidden_but_not_deleted_is_kept_with_its_fresh_copy() {
    // SOGo's DAV time window hides Events from listings without deleting
    // them: the GET still answers, so the resource is kept, not forgotten.
    let get_body: &'static str =
        Box::leak(String::from_utf8(event("a@tca")).unwrap().into_boxed_str());
    let (base, _requests) = scripted(vec![
        Exchange {
            method: "PROPFIND",
            path: "/cal/",
            status: "207 Multi-Status",
            body: CTAG_C2,
            headers: vec![],
        },
        Exchange {
            method: "REPORT",
            path: "/cal/",
            status: "207 Multi-Status",
            body: partial_report(),
            headers: vec![],
        },
        Exchange {
            method: "PROPFIND",
            path: "/cal/",
            status: "207 Multi-Status",
            body: listing_without_a(),
            headers: vec![],
        },
        Exchange {
            method: "GET",
            path: "/cal/a.ics",
            status: "200 OK",
            body: get_body,
            headers: vec![("ETag", "\"9\"")],
        },
    ]);
    let (_dir, store, creds, cal) = fake_store(&base, "/cal/");
    state_with_a(&store, cal);

    let report = &Sync::new()
        .sync_account(&store, &creds, now(), false)
        .unwrap()[0];
    assert_eq!(report.removed, 0);
    let stored = lock(&store)
        .server_copy(cal, "/cal/a.ics")
        .unwrap()
        .unwrap();
    assert_eq!(stored.etag.as_deref(), Some("\"9\""));
}

#[test]
fn a_server_without_sync_collection_reconciles_when_the_ctag_moves() {
    let get_body: &'static str =
        Box::leak(String::from_utf8(event("a@tca")).unwrap().into_boxed_str());
    let (base, _requests) = scripted(vec![
        Exchange {
            method: "PROPFIND",
            path: "/cal/",
            status: "207 Multi-Status",
            body: CTAG_C2,
            headers: vec![],
        },
        Exchange {
            method: "REPORT",
            path: "/cal/",
            status: "405 Method Not Allowed",
            body: "",
            headers: vec![],
        },
        Exchange {
            method: "PROPFIND",
            path: "/cal/",
            status: "207 Multi-Status",
            body: r#"<?xml version="1.0"?>
<d:multistatus xmlns:d="DAV:">
  <d:response><d:href>/cal/</d:href><d:propstat><d:prop>
   <d:resourcetype><d:collection/></d:resourcetype></d:prop>
   <d:status>HTTP/1.1 200 OK</d:status></d:propstat></d:response>
  <d:response><d:href>/cal/a.ics</d:href><d:propstat><d:prop>
   <d:getetag>"9"</d:getetag></d:prop>
   <d:status>HTTP/1.1 200 OK</d:status></d:propstat></d:response>
</d:multistatus>"#,
            headers: vec![],
        },
        Exchange {
            method: "GET",
            path: "/cal/a.ics",
            status: "200 OK",
            body: get_body,
            headers: vec![("ETag", "\"9\"")],
        },
    ]);
    let (_dir, store, creds, cal) = fake_store(&base, "/cal/");
    state_with_a(&store, cal);

    let report = &Sync::new()
        .sync_account(&store, &creds, now(), false)
        .unwrap()[0];
    assert_eq!(report.fetched, 1);
    assert!(report.reconciled);
    let state = lock(&store).sync_state(cal).unwrap();
    assert_eq!(state.sync_token, None, "still no token to resume from");
    assert_eq!(state.ctag.as_deref(), Some("\"c2\""));
}

#[test]
fn a_refused_login_surfaces_as_unauthorized() {
    let (base, _requests) = scripted(vec![Exchange {
        method: "PROPFIND",
        path: "/cal/",
        status: "401 Unauthorized",
        body: "",
        headers: vec![],
    }]);
    let (_dir, store, creds, _cal) = fake_store(&base, "/cal/");
    let cal = lock(&store).calendars(creds.account).unwrap()[0].id;
    lock(&store)
        .set_sync_state(cal, &SyncState::default())
        .unwrap();

    assert!(matches!(
        Sync::new().sync_account(&store, &creds, now(), false),
        Err(tca_core::sync::SyncError::Unauthorized)
    ));
    // The pull path marks needs login itself: the caller must not have to
    // know whether the refused login came from the push or the pull.
    assert!(lock(&store).accounts().unwrap()[0].needs_login);
}

#[test]
fn a_write_sends_if_match_and_returns_what_the_get_brings_back() {
    let body: &'static str = Box::leak(String::from_utf8(event("w@tca")).unwrap().into_boxed_str());
    let (base, requests) = scripted(vec![
        Exchange {
            method: "PUT",
            path: "/res.ics",
            status: "204 No Content",
            body: "",
            headers: vec![],
        },
        Exchange {
            method: "GET",
            path: "/res.ics",
            status: "200 OK",
            body,
            headers: vec![("ETag", "\"2\"")],
        },
    ]);
    let (_dir, _store, creds, _cal) = fake_store(&base, "/cal/");
    let url = url::Url::parse(&format!("{base}res.ics")).unwrap();

    let got = Sync::new()
        .write_resource(&creds, &url, &event("w@tca"), Some("\"1\""))
        .unwrap();
    assert_eq!(got.etag.as_deref(), Some("\"2\""));
    assert_eq!(
        tca_core::ical::EventResource::parse(&got.raw)
            .unwrap()
            .uid(),
        "w@tca"
    );

    let seen = requests
        .recv_timeout(std::time::Duration::from_secs(5))
        .unwrap();
    assert!(seen[0].contains("if-match: \"1\""), "{}", seen[0]);
    assert!(!seen[1].contains("if-match"), "{}", seen[1]);
}

#[test]
fn a_create_collision_and_a_missing_delete_keep_their_meaning() {
    let (base, _requests) = scripted(vec![Exchange {
        method: "PUT",
        path: "/res.ics",
        status: "405 Method Not Allowed",
        body: "",
        headers: vec![],
    }]);
    let (_dir, _store, creds, _cal) = fake_store(&base, "/cal/");
    let url = url::Url::parse(&format!("{base}res.ics")).unwrap();
    assert!(matches!(
        Sync::new().create_resource(&creds, &url, &event("w@tca")),
        Err(SyncError::AlreadyExists)
    ));

    let (base, _requests) = scripted(vec![Exchange {
        method: "DELETE",
        path: "/res.ics",
        status: "404 Not Found",
        body: "",
        headers: vec![],
    }]);
    let (_dir, _store, creds, _cal) = fake_store(&base, "/cal/");
    let url = url::Url::parse(&format!("{base}res.ics")).unwrap();
    assert!(matches!(
        Sync::new().delete_resource(&creds, &url, Some("\"1\"")),
        Err(SyncError::NotFound)
    ));
}

#[test]
fn a_read_returns_the_resource_or_none_when_gone() {
    let body: &'static str = Box::leak(String::from_utf8(event("r@tca")).unwrap().into_boxed_str());
    let (base, _requests) = scripted(vec![Exchange {
        method: "GET",
        path: "/res.ics",
        status: "200 OK",
        body,
        headers: vec![("ETag", "\"1\"")],
    }]);
    let (_dir, _store, creds, _cal) = fake_store(&base, "/cal/");
    let url = url::Url::parse(&format!("{base}res.ics")).unwrap();
    let got = Sync::new().read_resource(&creds, &url).unwrap().unwrap();
    assert_eq!(got.etag.as_deref(), Some("\"1\""));

    let (base, _requests) = scripted(vec![Exchange {
        method: "GET",
        path: "/res.ics",
        status: "404 Not Found",
        body: "",
        headers: vec![],
    }]);
    let (_dir, _store, creds, _cal) = fake_store(&base, "/cal/");
    let url = url::Url::parse(&format!("{base}res.ics")).unwrap();
    assert!(Sync::new().read_resource(&creds, &url).unwrap().is_none());
}

#[test]
fn a_reported_change_without_an_etag_is_fetched_not_skipped() {
    // Nextcloud drops ETags whenever it rewrites the body: a missing ETag on
    // either side proves nothing, so the resource is GET, never skipped.
    let body: &'static str = Box::leak(String::from_utf8(event("a@tca")).unwrap().into_boxed_str());
    let (base, _requests) = scripted(vec![
        Exchange {
            method: "PROPFIND",
            path: "/cal/",
            status: "207 Multi-Status",
            body: CTAG_C2,
            headers: vec![],
        },
        Exchange {
            method: "REPORT",
            path: "/cal/",
            status: "207 Multi-Status",
            body: r#"<?xml version="1.0"?>
<d:multistatus xmlns:d="DAV:">
  <d:response><d:href>/cal/a.ics</d:href><d:propstat><d:prop></d:prop>
   <d:status>HTTP/1.1 200 OK</d:status></d:propstat></d:response>
  <d:sync-token>tok2</d:sync-token>
</d:multistatus>"#,
            headers: vec![],
        },
        Exchange {
            method: "GET",
            path: "/cal/a.ics",
            status: "200 OK",
            body,
            headers: vec![("ETag", "\"7\"")],
        },
    ]);
    let (_dir, store, creds, cal) = fake_store(&base, "/cal/");
    lock(&store)
        .record_server_copy(cal, "/cal/a.ics", None, &event("a@tca"))
        .unwrap();
    lock(&store)
        .set_sync_state(
            cal,
            &SyncState {
                sync_token: Some("tok1".into()),
                ctag: Some("\"c2\"".into()),
                last_reconcile: Some(now()),
            },
        )
        .unwrap();

    let report = &Sync::new()
        .sync_account(&store, &creds, now(), false)
        .unwrap()[0];
    assert_eq!(report.fetched, 1, "a missing ETag is no reason to skip");
    assert!(!report.reconciled, "the ctag did not move");
    let stored = lock(&store)
        .server_copy(cal, "/cal/a.ics")
        .unwrap()
        .unwrap();
    assert_eq!(stored.etag.as_deref(), Some("\"7\""));
}

#[test]
fn a_listing_without_an_etag_is_fetched_not_skipped() {
    let body: &'static str = Box::leak(String::from_utf8(event("a@tca")).unwrap().into_boxed_str());
    let (base, _requests) = scripted(vec![
        Exchange {
            method: "PROPFIND",
            path: "/cal/",
            status: "207 Multi-Status",
            body: CTAG_C2,
            headers: vec![],
        },
        Exchange {
            method: "REPORT",
            path: "/cal/",
            status: "207 Multi-Status",
            body: partial_report(),
            headers: vec![],
        },
        Exchange {
            method: "PROPFIND",
            path: "/cal/",
            status: "207 Multi-Status",
            body: r#"<?xml version="1.0"?>
<d:multistatus xmlns:d="DAV:">
  <d:response><d:href>/cal/</d:href><d:propstat><d:prop>
   <d:resourcetype><d:collection/></d:resourcetype></d:prop>
   <d:status>HTTP/1.1 200 OK</d:status></d:propstat></d:response>
  <d:response><d:href>/cal/a.ics</d:href><d:propstat><d:prop></d:prop>
   <d:status>HTTP/1.1 200 OK</d:status></d:propstat></d:response>
</d:multistatus>"#,
            headers: vec![],
        },
        Exchange {
            method: "GET",
            path: "/cal/a.ics",
            status: "200 OK",
            body,
            headers: vec![("ETag", "\"7\"")],
        },
    ]);
    let (_dir, store, creds, cal) = fake_store(&base, "/cal/");
    state_with_a(&store, cal);

    let report = &Sync::new()
        .sync_account(&store, &creds, now(), false)
        .unwrap()[0];
    assert_eq!(report.fetched, 1, "a missing ETag is no reason to skip");
    assert!(report.reconciled);
}

#[test]
fn a_stale_token_resync_confirms_what_the_full_listing_omits() {
    // A tokenless report lists everything present, but a stored href it
    // omits without reporting deleted is only confirmed by the reconcile.
    let (base, _requests) = scripted(vec![
        Exchange {
            method: "PROPFIND",
            path: "/cal/",
            status: "207 Multi-Status",
            body: CTAG_C2,
            headers: vec![],
        },
        Exchange {
            method: "REPORT",
            path: "/cal/",
            status: "403 Forbidden",
            body: "",
            headers: vec![],
        },
        Exchange {
            method: "REPORT",
            path: "/cal/",
            status: "207 Multi-Status",
            body: partial_report(),
            headers: vec![],
        },
        Exchange {
            method: "PROPFIND",
            path: "/cal/",
            status: "207 Multi-Status",
            body: listing_without_a(),
            headers: vec![],
        },
        Exchange {
            method: "GET",
            path: "/cal/a.ics",
            status: "404 Not Found",
            body: "",
            headers: vec![],
        },
        Exchange {
            method: "PROPFIND",
            path: "/cal/",
            status: "207 Multi-Status",
            body: CTAG_C2,
            headers: vec![],
        },
    ]);
    let (_dir, store, creds, cal) = fake_store(&base, "/cal/");
    state_with_a(&store, cal);

    let report = &Sync::new()
        .sync_account(&store, &creds, now(), false)
        .unwrap()[0];
    assert!(report.reconciled);
    assert_eq!(report.removed, 1);
    assert!(
        lock(&store)
            .server_copy(cal, "/cal/a.ics")
            .unwrap()
            .is_none()
    );
    let state = lock(&store).sync_state(cal).unwrap();
    assert_eq!(state.sync_token.as_deref(), Some("tok2"));
}

#[test]
fn a_reconcile_leaves_a_tombstoned_resource_dead() {
    let (base, requests) = scripted(vec![
        Exchange {
            method: "PROPFIND",
            path: "/cal/",
            status: "207 Multi-Status",
            body: CTAG_C2,
            headers: vec![],
        },
        Exchange {
            method: "REPORT",
            path: "/cal/",
            status: "207 Multi-Status",
            body: partial_report(),
            headers: vec![],
        },
        Exchange {
            method: "PROPFIND",
            path: "/cal/",
            status: "207 Multi-Status",
            body: r#"<?xml version="1.0"?>
<d:multistatus xmlns:d="DAV:">
  <d:response><d:href>/cal/</d:href><d:propstat><d:prop>
   <d:resourcetype><d:collection/></d:resourcetype></d:prop>
   <d:status>HTTP/1.1 200 OK</d:status></d:propstat></d:response>
  <d:response><d:href>/cal/a.ics</d:href><d:propstat><d:prop>
   <d:getetag>"9"</d:getetag></d:prop>
   <d:status>HTTP/1.1 200 OK</d:status></d:propstat></d:response>
</d:multistatus>"#,
            headers: vec![],
        },
    ]);
    let (_dir, store, creds, cal) = fake_store(&base, "/cal/");
    lock(&store)
        .record_server_copy(cal, "/cal/a.ics", Some("\"1\""), &event("a@tca"))
        .unwrap();
    // A Pending change owns the resource, so its deletion tombstones it.
    lock(&store)
        .queue_change(
            &Target {
                calendar: cal,
                href: "/cal/a.ics".into(),
                recurrence_id: String::new(),
            },
            "retitle",
            &serde_json::json!({"v": 1}),
        )
        .unwrap();
    lock(&store)
        .record_server_deletion(cal, "/cal/a.ics")
        .unwrap();
    state_token(&store, cal);

    let report = &Sync::new()
        .sync_account(&store, &creds, now(), false)
        .unwrap()[0];
    assert_eq!(report.fetched, 0, "a tombstone is never refetched");
    assert_eq!(report.removed, 0);
    let kept = lock(&store)
        .server_copy(cal, "/cal/a.ics")
        .unwrap()
        .unwrap();
    assert!(kept.deleted, "the Pending change still owns it");
    let seen = requests
        .recv_timeout(std::time::Duration::from_secs(5))
        .unwrap();
    assert_eq!(seen.len(), 3, "ctag, REPORT, listing — and no GET");
    assert!(seen.iter().all(|request| !request.starts_with("GET ")));
}

fn state_token(store: &Mutex<Store>, cal: CalendarId) {
    lock(store)
        .set_sync_state(
            cal,
            &SyncState {
                sync_token: Some("tok1".into()),
                ctag: Some("\"c1\"".into()),
                last_reconcile: Some(now()),
            },
        )
        .unwrap();
}

#[test]
fn a_resource_url_on_another_server_is_refused_before_any_request() {
    let (base, requests) = scripted(vec![]);
    let (_dir, _store, creds, _cal) = fake_store(&base, "/cal/");
    let evil = url::Url::parse("http://127.0.0.1:9/res.ics").unwrap();
    let sync = Sync::new();
    assert!(matches!(
        sync.read_resource(&creds, &evil),
        Err(SyncError::Setup(_))
    ));
    assert!(matches!(
        sync.write_resource(&creds, &evil, &event("x@tca"), None),
        Err(SyncError::Setup(_))
    ));
    assert!(matches!(
        sync.create_resource(&creds, &evil, &event("x@tca")),
        Err(SyncError::Setup(_))
    ));
    assert!(matches!(
        sync.delete_resource(&creds, &evil, None),
        Err(SyncError::Setup(_))
    ));
    let seen = requests
        .recv_timeout(std::time::Duration::from_secs(5))
        .unwrap();
    assert!(
        seen.is_empty(),
        "no request may carry the password elsewhere"
    );
}

#[test]
fn a_forced_sync_reconciles_even_with_a_fresh_checkpoint() {
    let (_dir, store) = rig();
    let id = account(&store);
    let (_cal, _) = (scratch(&store, id, "forced"), ());
    let sync = Sync::new();
    let first = &sync.sync_account(&store, &creds(id), now(), false).unwrap()[0];
    assert!(first.reconciled, "the first sync is a full listing");
    let second = &sync.sync_account(&store, &creds(id), now(), false).unwrap()[0];
    assert!(
        !second.reconciled,
        "nothing changed and the reconcile is fresh"
    );
    // App start reconciles regardless, per ADR 0004.
    let forced = &sync.sync_account(&store, &creds(id), now(), true).unwrap()[0];
    assert!(forced.reconciled);
}

#[test]
fn a_redirected_calendar_skips_the_collection_that_answered() {
    // /alias/ redirects to /cal/: the Depth-1 listing names /cal/ itself,
    // which must not be fetched as a member.
    let body: &'static str = Box::leak(String::from_utf8(event("a@tca")).unwrap().into_boxed_str());
    let (base, requests) = scripted(vec![
        Exchange {
            method: "PROPFIND",
            path: "/alias/",
            status: "301 Moved Permanently",
            body: "",
            headers: vec![("Location", "/cal/")],
        },
        Exchange {
            method: "PROPFIND",
            path: "/cal/",
            status: "207 Multi-Status",
            body: CTAG_C2,
            headers: vec![],
        },
        Exchange {
            method: "REPORT",
            path: "/alias/",
            status: "301 Moved Permanently",
            body: "",
            headers: vec![("Location", "/cal/")],
        },
        Exchange {
            method: "REPORT",
            path: "/cal/",
            status: "207 Multi-Status",
            body: partial_report(),
            headers: vec![],
        },
        // The reconcile lists from the answering URL directly: the stored
        // /alias/ href only matters for the first contact of each call.
        Exchange {
            method: "PROPFIND",
            path: "/cal/",
            status: "207 Multi-Status",
            body: r#"<?xml version="1.0"?>
<d:multistatus xmlns:d="DAV:">
  <d:response><d:href>/cal/</d:href><d:propstat><d:prop>
   <d:resourcetype><d:collection/></d:resourcetype></d:prop>
   <d:status>HTTP/1.1 200 OK</d:status></d:propstat></d:response>
  <d:response><d:href>/cal/a.ics</d:href><d:propstat><d:prop>
   <d:getetag>"9"</d:getetag></d:prop>
   <d:status>HTTP/1.1 200 OK</d:status></d:propstat></d:response>
</d:multistatus>"#,
            headers: vec![],
        },
        Exchange {
            method: "GET",
            path: "/cal/a.ics",
            status: "200 OK",
            body,
            headers: vec![("ETag", "\"9\"")],
        },
    ]);
    let (_dir, store, creds, cal) = fake_store(&base, "/alias/");
    state_with_a(&store, cal);

    let report = &Sync::new()
        .sync_account(&store, &creds, now(), false)
        .unwrap()[0];
    assert_eq!(report.fetched, 1);
    // Without the skip the run would GET /cal/ itself, whose multistatus
    // body fails to parse as an Event.
    let seen = requests
        .recv_timeout(std::time::Duration::from_secs(5))
        .unwrap();
    assert!(
        seen.iter()
            .all(|request| !request.starts_with("GET /cal/ "))
    );
    let stored = lock(&store)
        .server_copy(cal, "/cal/a.ics")
        .unwrap()
        .unwrap();
    assert_eq!(stored.etag.as_deref(), Some("\"9\""));
}

#[test]
fn a_truncated_answer_lists_no_collection_as_a_member() {
    // A 507 on the collection is a continuation marker, not a member: it is
    // dropped, never fetched as an Event.
    let body: &'static str = Box::leak(String::from_utf8(event("a@tca")).unwrap().into_boxed_str());
    let (base, requests) = scripted(vec![
        Exchange {
            method: "PROPFIND",
            path: "/cal/",
            status: "207 Multi-Status",
            body: CTAG_C2,
            headers: vec![],
        },
        Exchange {
            method: "REPORT",
            path: "/cal/",
            status: "207 Multi-Status",
            body: r#"<?xml version="1.0"?>
<d:multistatus xmlns:d="DAV:">
  <d:response><d:href>/cal/</d:href>
   <d:status>HTTP/1.1 507 Insufficient Storage</d:status></d:response>
  <d:response><d:href>/cal/a.ics</d:href><d:propstat><d:prop>
   <d:getetag>"9"</d:getetag></d:prop>
   <d:status>HTTP/1.1 200 OK</d:status></d:propstat></d:response>
  <d:sync-token>tok2</d:sync-token>
</d:multistatus>"#,
            headers: vec![],
        },
        Exchange {
            method: "GET",
            path: "/cal/a.ics",
            status: "200 OK",
            body,
            headers: vec![("ETag", "\"9\"")],
        },
        Exchange {
            method: "PROPFIND",
            path: "/cal/",
            status: "207 Multi-Status",
            body: r#"<?xml version="1.0"?>
<d:multistatus xmlns:d="DAV:">
  <d:response><d:href>/cal/</d:href><d:propstat><d:prop>
   <d:resourcetype><d:collection/></d:resourcetype></d:prop>
   <d:status>HTTP/1.1 200 OK</d:status></d:propstat></d:response>
  <d:response><d:href>/cal/a.ics</d:href><d:propstat><d:prop>
   <d:getetag>"9"</d:getetag></d:prop>
   <d:status>HTTP/1.1 200 OK</d:status></d:propstat></d:response>
</d:multistatus>"#,
            headers: vec![],
        },
    ]);
    let (_dir, store, creds, cal) = fake_store(&base, "/cal/");
    state_with_a(&store, cal);

    let report = &Sync::new()
        .sync_account(&store, &creds, now(), false)
        .unwrap()[0];
    assert_eq!(report.fetched, 1);
    let seen = requests
        .recv_timeout(std::time::Duration::from_secs(5))
        .unwrap();
    assert!(
        seen.iter()
            .all(|request| !request.starts_with("GET /cal/ "))
    );
}

const VTODO: &str = "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//tca//tests//EN\r\n\
BEGIN:VTODO\r\nUID:task@tca\r\nDTSTAMP:20261201T000000Z\r\nSUMMARY:A task mentioning BEGIN:VEVENT\r\nEND:VTODO\r\nEND:VCALENDAR\r\n";

#[test]
fn a_todo_in_a_mixed_calendar_is_skipped_not_fatal() {
    // Discovery accepts VEVENT+VTODO Calendars; a task-only resource is no
    // Event, so it is skipped and the checkpoint still advances.
    let (base, _requests) = scripted(vec![
        Exchange {
            method: "PROPFIND",
            path: "/cal/",
            status: "207 Multi-Status",
            body: CTAG_C2,
            headers: vec![],
        },
        Exchange {
            method: "REPORT",
            path: "/cal/",
            status: "207 Multi-Status",
            body: r#"<?xml version="1.0"?>
<d:multistatus xmlns:d="DAV:">
  <d:response><d:href>/cal/task.ics</d:href><d:propstat><d:prop>
   <d:getetag>"1"</d:getetag></d:prop>
   <d:status>HTTP/1.1 200 OK</d:status></d:propstat></d:response>
  <d:sync-token>tok2</d:sync-token>
</d:multistatus>"#,
            headers: vec![],
        },
        Exchange {
            method: "GET",
            path: "/cal/task.ics",
            status: "200 OK",
            body: VTODO,
            headers: vec![("ETag", "\"1\"")],
        },
    ]);
    let (_dir, store, creds, cal) = fake_store(&base, "/cal/");
    // The ctag is current, so only the REPORT runs: the point is what the
    // apply does with a task, not the reconcile.
    lock(&store)
        .set_sync_state(
            cal,
            &SyncState {
                sync_token: Some("tok1".into()),
                ctag: Some("\"c2\"".into()),
                last_reconcile: Some(now()),
            },
        )
        .unwrap();

    let report = &Sync::new()
        .sync_account(&store, &creds, now(), false)
        .unwrap()[0];
    assert_eq!(report.fetched, 0);
    assert_eq!(report.removed, 0);
    assert!(
        lock(&store)
            .server_copy(cal, "/cal/task.ics")
            .unwrap()
            .is_none()
    );
    let state = lock(&store).sync_state(cal).unwrap();
    assert_eq!(state.sync_token.as_deref(), Some("tok2"));
}

#[test]
fn an_unreadable_event_still_fails_the_run() {
    // Only recognized VTODO content is skipped; free text mentioning a
    // VTODO is not a task, so it fails loudly instead of passing silently.
    let (base, _requests) = scripted(vec![
        Exchange {
            method: "PROPFIND",
            path: "/cal/",
            status: "207 Multi-Status",
            body: CTAG_C2,
            headers: vec![],
        },
        Exchange {
            method: "REPORT",
            path: "/cal/",
            status: "207 Multi-Status",
            body: r#"<?xml version="1.0"?>
<d:multistatus xmlns:d="DAV:">
  <d:response><d:href>/cal/broken.ics</d:href><d:propstat><d:prop>
   <d:getetag>"1"</d:getetag></d:prop>
   <d:status>HTTP/1.1 200 OK</d:status></d:propstat></d:response>
  <d:sync-token>tok2</d:sync-token>
</d:multistatus>"#,
            headers: vec![],
        },
        Exchange {
            method: "GET",
            path: "/cal/broken.ics",
            status: "200 OK",
            body: "this mentions BEGIN:VTODO but is otherwise not iCalendar at all",
            headers: vec![("ETag", "\"1\"")],
        },
    ]);
    let (_dir, store, creds, cal) = fake_store(&base, "/cal/");
    lock(&store)
        .set_sync_state(
            cal,
            &SyncState {
                sync_token: Some("tok1".into()),
                ctag: Some("\"c1\"".into()),
                last_reconcile: Some(now()),
            },
        )
        .unwrap();

    assert!(matches!(
        Sync::new().sync_account(&store, &creds, now(), false),
        Err(SyncError::Store(_))
    ));
}

#[test]
fn a_repeated_deletion_report_counts_nothing_and_keeps_the_tombstone() {
    let (base, _requests) = scripted(vec![
        Exchange {
            method: "PROPFIND",
            path: "/cal/",
            status: "207 Multi-Status",
            body: CTAG_C1,
            headers: vec![],
        },
        Exchange {
            method: "REPORT",
            path: "/cal/",
            status: "207 Multi-Status",
            body: r#"<?xml version="1.0"?>
<d:multistatus xmlns:d="DAV:">
  <d:response><d:href>/cal/a.ics</d:href>
   <d:status>HTTP/1.1 404 Not Found</d:status></d:response>
  <d:sync-token>tok2</d:sync-token>
</d:multistatus>"#,
            headers: vec![],
        },
    ]);
    let (_dir, store, creds, cal) = fake_store(&base, "/cal/");
    lock(&store)
        .record_server_copy(cal, "/cal/a.ics", Some("\"1\""), &event("a@tca"))
        .unwrap();
    // A Pending change owns the resource, so its deletion tombstones it.
    lock(&store)
        .queue_change(
            &Target {
                calendar: cal,
                href: "/cal/a.ics".into(),
                recurrence_id: String::new(),
            },
            "retitle",
            &serde_json::json!({"v": 1}),
        )
        .unwrap();
    lock(&store)
        .record_server_deletion(cal, "/cal/a.ics")
        .unwrap();
    lock(&store)
        .set_sync_state(
            cal,
            &SyncState {
                sync_token: Some("tok1".into()),
                ctag: Some("\"c1\"".into()),
                last_reconcile: Some(now()),
            },
        )
        .unwrap();

    let report = &Sync::new()
        .sync_account(&store, &creds, now(), false)
        .unwrap()[0];
    assert_eq!(report.removed, 0, "the tombstone is already gone");
    assert!(!report.reconciled, "the ctag did not move");
    let kept = lock(&store)
        .server_copy(cal, "/cal/a.ics")
        .unwrap()
        .unwrap();
    assert!(kept.deleted);
}

#[test]
fn sync_skips_a_disabled_calendar_without_any_request() {
    let (base, _requests) = scripted(vec![]);
    let (_dir, store, creds, cal) = fake_store(&base, "/cal/");
    lock(&store).set_calendar_disabled(cal, true).unwrap();

    let reports = Sync::new().sync_account(&store, &creds, now(), false);
    assert!(
        matches!(&reports, Ok(rs) if rs.is_empty()),
        "a dormant Calendar syncs nothing and reports nothing"
    );
}

#[test]
fn refresh_keeps_a_disabled_calendar_missing_from_the_server_until_re_enabled() {
    const EMPTY_LISTING: &str = r#"<?xml version="1.0"?>
<d:multistatus xmlns:d="DAV:">
</d:multistatus>"#;
    // Discovery chains three PROPFINDs (principal, home set, calendars);
    // two refreshes need six.
    let exchange = || Exchange {
        method: "PROPFIND",
        path: "/",
        status: "207 Multi-Status",
        body: EMPTY_LISTING,
        headers: vec![],
    };
    let (base, _requests) = scripted(vec![
        exchange(),
        exchange(),
        exchange(),
        exchange(),
        exchange(),
        exchange(),
    ]);
    let (_dir, store, creds, cal) = fake_store(&base, "/cal/");
    lock(&store)
        .record_server_copy(cal, "/cal/a.ics", Some("\"1\""), &event("a@tca"))
        .unwrap();
    lock(&store)
        .queue_change(
            &Target {
                calendar: cal,
                href: "/cal/a.ics".into(),
                recurrence_id: String::new(),
            },
            "retitle",
            &serde_json::json!({"v": 1}),
        )
        .unwrap();
    lock(&store).set_calendar_disabled(cal, true).unwrap();

    // Dormant: the deletion is undetectable and nothing is reported.
    let report = Sync::new().refresh_account(&store, &creds).unwrap();
    assert!(report.calendars.is_empty(), "{:?}", report.calendars);
    let kept = lock(&store).calendars(creds.account).unwrap()[0].clone();
    assert!(!kept.gone && kept.disabled);
    assert_eq!(
        lock(&store).pending_changes().unwrap()[0].state,
        tca_core::store::ChangeState::Pending,
        "held intents stay held"
    );

    // Re-enabled: the same listing now discovers the deletion — gone
    // supersedes disabled and the held intent becomes a calendar-gone Conflict.
    lock(&store).set_calendar_disabled(cal, false).unwrap();
    let report = Sync::new().refresh_account(&store, &creds).unwrap();
    assert!(
        report
            .calendars
            .iter()
            .any(|change| change.calendar_id == cal.raw()
                && change.change == tca_core::sync::CalendarChange::Gone),
        "the re-enable refresh reports the deletion: {:?}",
        report.calendars
    );
    let gone = lock(&store).calendars(creds.account).unwrap()[0].clone();
    assert!(gone.gone && !gone.disabled, "{gone:?}");
    assert_eq!(
        lock(&store).pending_changes().unwrap()[0].state,
        tca_core::store::ChangeState::Conflict("calendar-gone".into())
    );
}

#[test]
fn refresh_stores_the_principals_addresses_in_order() {
    const PRINCIPAL: &str = r#"<?xml version="1.0"?>
<d:multistatus xmlns:d="DAV:" xmlns:c="urn:ietf:params:xml:ns:caldav">
  <d:response><d:href>/</d:href><d:propstat><d:prop>
    <d:current-user-principal><d:href>/p/</d:href></d:current-user-principal>
  </d:prop><d:status>HTTP/1.1 200 OK</d:status></d:propstat></d:response>
</d:multistatus>"#;
    const HOME: &str = r#"<?xml version="1.0"?>
<d:multistatus xmlns:d="DAV:" xmlns:c="urn:ietf:params:xml:ns:caldav">
  <d:response><d:href>/p/</d:href><d:propstat><d:prop>
    <c:calendar-home-set><d:href>/cal/</d:href></c:calendar-home-set>
    <c:calendar-user-address-set>
      <d:href>mailto:primary@example.org</d:href>
      <d:href>mailto:alias@example.org</d:href>
    </c:calendar-user-address-set>
  </d:prop><d:status>HTTP/1.1 200 OK</d:status></d:propstat></d:response>
</d:multistatus>"#;
    const CALENDARS: &str = r#"<?xml version="1.0"?>
<d:multistatus xmlns:d="DAV:" xmlns:c="urn:ietf:params:xml:ns:caldav">
  <d:response><d:href>/cal/</d:href><d:propstat><d:prop>
    <d:resourcetype><d:collection/><c:calendar/></d:resourcetype>
    <d:displayname>Fake</d:displayname>
  </d:prop><d:status>HTTP/1.1 200 OK</d:status></d:propstat></d:response>
</d:multistatus>"#;
    let exchange = |path, body| Exchange {
        method: "PROPFIND",
        path,
        status: "207 Multi-Status",
        body,
        headers: vec![],
    };
    let (base, _requests) = scripted(vec![
        exchange("/", PRINCIPAL),
        exchange("/p/", HOME),
        exchange("/cal/", CALENDARS),
    ]);
    let (_dir, store, creds, _cal) = fake_store(&base, "/cal/");

    Sync::new().refresh_account(&store, &creds).unwrap();
    assert_eq!(
        lock(&store).account_user_addresses(creds.account).unwrap(),
        ["mailto:primary@example.org", "mailto:alias@example.org"],
        "in the server's order: the first is primary"
    );
}

#[test]
fn a_network_path_href_is_refused_before_any_fetch() {
    // An absolute href whose path starts with `//` would swap the host when
    // joined back: refuse it instead of sending the password elsewhere. The
    // href needs the fake's own origin to reach that guard, so this test
    // serves its two exchanges by hand.
    use std::{
        io::{Read, Write},
        net::TcpListener,
        time::Duration,
    };

    let server = TcpListener::bind("127.0.0.1:0").unwrap();
    let base = format!("http://{}/", server.local_addr().unwrap());
    let report: &'static str = Box::leak(
        format!(
            r#"<?xml version="1.0"?>
<d:multistatus xmlns:d="DAV:">
  <d:response><d:href>{base}/evil.example/a.ics</d:href><d:propstat><d:prop>
   <d:getetag>"1"</d:getetag></d:prop>
   <d:status>HTTP/1.1 200 OK</d:status></d:propstat></d:response>
  <d:sync-token>tok2</d:sync-token>
</d:multistatus>"#
        )
        .into_boxed_str(),
    );
    let seen = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    let recorded = seen.clone();
    std::thread::spawn(move || {
        for body in [CTAG_C2, report] {
            let (mut conn, _) = server.accept().unwrap();
            conn.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
            let mut raw = Vec::new();
            let mut buf = [0; 4096];
            // Headers first, then exactly the body they promise.
            loop {
                let n = conn.read(&mut buf).unwrap_or(0);
                raw.extend_from_slice(&buf[..n]);
                if n == 0 || received(&raw) {
                    break;
                }
            }
            recorded
                .lock()
                .unwrap()
                .push(String::from_utf8_lossy(&raw).into_owned());
            let head = format!(
                "HTTP/1.1 207 Multi-Status\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                body.len()
            );
            let _ = conn.write_all(head.as_bytes());
            let _ = conn.write_all(body.as_bytes());
        }
    });

    fn received(raw: &[u8]) -> bool {
        let text = String::from_utf8_lossy(raw);
        let Some(end) = text.find("\r\n\r\n") else {
            return false;
        };
        let length = text[..end]
            .lines()
            .filter_map(|line| {
                line.split_once(':').and_then(|(name, value)| {
                    name.eq_ignore_ascii_case("content-length")
                        .then(|| value.trim().parse::<usize>().ok())
                })
            })
            .flatten()
            .next()
            .unwrap_or(0);
        raw.len() >= end + 4 + length
    }

    let (_dir, store, creds, cal) = fake_store(&base, "/cal/");
    lock(&store)
        .set_sync_state(
            cal,
            &SyncState {
                sync_token: Some("tok1".into()),
                ctag: Some("\"c1\"".into()),
                last_reconcile: Some(now()),
            },
        )
        .unwrap();

    let result = Sync::new().sync_account(&store, &creds, now(), false);
    assert!(matches!(result, Err(SyncError::Setup(_))));
    assert!(
        seen.lock()
            .unwrap()
            .iter()
            .all(|request| !request.starts_with("GET "))
    );
}

#[test]
fn a_redirected_truncation_marker_is_not_fetched_as_a_member() {
    // A 507 for the answering collection is a continuation marker even
    // across a redirect: /alias/ answers from /cal/, whose marker the
    // tokenless listing would otherwise fetch as an Event.
    let body: &'static str = Box::leak(String::from_utf8(event("a@tca")).unwrap().into_boxed_str());
    let (base, requests) = scripted(vec![
        Exchange {
            method: "PROPFIND",
            path: "/alias/",
            status: "301 Moved Permanently",
            body: "",
            headers: vec![("Location", "/cal/")],
        },
        Exchange {
            method: "PROPFIND",
            path: "/cal/",
            status: "207 Multi-Status",
            body: CTAG_C2,
            headers: vec![],
        },
        Exchange {
            method: "REPORT",
            path: "/alias/",
            status: "301 Moved Permanently",
            body: "",
            headers: vec![("Location", "/cal/")],
        },
        Exchange {
            method: "REPORT",
            path: "/cal/",
            status: "207 Multi-Status",
            body: r#"<?xml version="1.0"?>
<d:multistatus xmlns:d="DAV:">
  <d:response><d:href>/cal/</d:href>
   <d:status>HTTP/1.1 507 Insufficient Storage</d:status></d:response>
  <d:response><d:href>/cal/a.ics</d:href><d:propstat><d:prop>
   <d:getetag>"9"</d:getetag></d:prop>
   <d:status>HTTP/1.1 200 OK</d:status></d:propstat></d:response>
  <d:sync-token>tok2</d:sync-token>
</d:multistatus>"#,
            headers: vec![],
        },
        Exchange {
            method: "GET",
            path: "/cal/a.ics",
            status: "200 OK",
            body,
            headers: vec![("ETag", "\"9\"")],
        },
        // The reconcile lists from the answering URL directly.
        Exchange {
            method: "PROPFIND",
            path: "/cal/",
            status: "207 Multi-Status",
            body: r#"<?xml version="1.0"?>
<d:multistatus xmlns:d="DAV:">
  <d:response><d:href>/cal/</d:href><d:propstat><d:prop>
   <d:resourcetype><d:collection/></d:resourcetype></d:prop>
   <d:status>HTTP/1.1 200 OK</d:status></d:propstat></d:response>
  <d:response><d:href>/cal/a.ics</d:href><d:propstat><d:prop>
   <d:getetag>"9"</d:getetag></d:prop>
   <d:status>HTTP/1.1 200 OK</d:status></d:propstat></d:response>
</d:multistatus>"#,
            headers: vec![],
        },
    ]);
    let (_dir, store, creds, cal) = fake_store(&base, "/alias/");
    state_with_a(&store, cal);

    let report = &Sync::new()
        .sync_account(&store, &creds, now(), false)
        .unwrap()[0];
    assert_eq!(report.fetched, 1);
    let seen = requests
        .recv_timeout(std::time::Duration::from_secs(5))
        .unwrap();
    assert!(
        seen.iter()
            .all(|request| !request.starts_with("GET /cal/ "))
    );
}

#[test]
fn a_checkpoint_from_the_future_still_reconciles() {
    // The clock moved backward: last_reconcile lies ahead, so the daily
    // guard must not postpone the reconcile past its interval.
    let (base, _requests) = scripted(vec![
        Exchange {
            method: "PROPFIND",
            path: "/cal/",
            status: "207 Multi-Status",
            body: CTAG_C1,
            headers: vec![],
        },
        Exchange {
            method: "REPORT",
            path: "/cal/",
            status: "207 Multi-Status",
            body: partial_report(),
            headers: vec![],
        },
        Exchange {
            method: "PROPFIND",
            path: "/cal/",
            status: "207 Multi-Status",
            body: listing_without_a(),
            headers: vec![],
        },
        Exchange {
            method: "GET",
            path: "/cal/a.ics",
            status: "404 Not Found",
            body: "",
            headers: vec![],
        },
    ]);
    let (_dir, store, creds, cal) = fake_store(&base, "/cal/");
    lock(&store)
        .record_server_copy(cal, "/cal/a.ics", Some("\"1\""), &event("a@tca"))
        .unwrap();
    lock(&store)
        .set_sync_state(
            cal,
            &SyncState {
                sync_token: Some("tok1".into()),
                ctag: Some("\"c1\"".into()),
                last_reconcile: Some(now() + jiff::SignedDuration::from_hours(1)),
            },
        )
        .unwrap();

    let report = &Sync::new()
        .sync_account(&store, &creds, now(), false)
        .unwrap()[0];
    assert!(report.reconciled);
    assert_eq!(report.removed, 1);
}

#[test]
fn a_relative_href_resolves_against_the_answering_calendar() {
    // /alias/ redirects to /cal/; a relative REPORT href must resolve
    // against /cal/, not the requested /alias/.
    let body: &'static str = Box::leak(String::from_utf8(event("a@tca")).unwrap().into_boxed_str());
    let (base, requests) = scripted(vec![
        Exchange {
            method: "PROPFIND",
            path: "/alias/",
            status: "301 Moved Permanently",
            body: "",
            headers: vec![("Location", "/cal/")],
        },
        Exchange {
            method: "PROPFIND",
            path: "/cal/",
            status: "207 Multi-Status",
            body: CTAG_C2,
            headers: vec![],
        },
        Exchange {
            method: "REPORT",
            path: "/alias/",
            status: "301 Moved Permanently",
            body: "",
            headers: vec![("Location", "/cal/")],
        },
        Exchange {
            method: "REPORT",
            path: "/cal/",
            status: "207 Multi-Status",
            body: r#"<?xml version="1.0"?>
<d:multistatus xmlns:d="DAV:">
  <d:response><d:href>a.ics</d:href><d:propstat><d:prop>
   <d:getetag>"9"</d:getetag></d:prop>
   <d:status>HTTP/1.1 200 OK</d:status></d:propstat></d:response>
  <d:sync-token>tok2</d:sync-token>
</d:multistatus>"#,
            headers: vec![],
        },
        Exchange {
            method: "GET",
            path: "/cal/a.ics",
            status: "200 OK",
            body,
            headers: vec![("ETag", "\"9\"")],
        },
    ]);
    let (_dir, store, creds, cal) = fake_store(&base, "/alias/");
    lock(&store)
        .record_server_copy(cal, "/cal/a.ics", Some("\"1\""), &event("a@tca"))
        .unwrap();
    // The ctag is current, so only the REPORT runs: the point is what the
    // relative href resolves against.
    lock(&store)
        .set_sync_state(
            cal,
            &SyncState {
                sync_token: Some("tok1".into()),
                ctag: Some("\"c2\"".into()),
                last_reconcile: Some(now()),
            },
        )
        .unwrap();

    let report = &Sync::new()
        .sync_account(&store, &creds, now(), false)
        .unwrap()[0];
    assert_eq!(report.fetched, 1);
    let stored = lock(&store)
        .server_copy(cal, "/cal/a.ics")
        .unwrap()
        .unwrap();
    assert_eq!(stored.etag.as_deref(), Some("\"9\""));
    let seen = requests
        .recv_timeout(std::time::Duration::from_secs(5))
        .unwrap();
    assert!(
        seen.iter()
            .all(|request| !request.starts_with("GET /alias/"))
    );
}

#[test]
fn a_slower_sync_does_not_roll_back_a_newer_checkpoint() {
    // Run A starts from tok1; while its REPORT is held open, run B lands
    // and saves tok9. A must still apply what it fetched, but must not
    // save its older token over B's.
    use std::{
        io::{Read, Write},
        net::{TcpListener, TcpStream},
        sync::mpsc,
        time::Duration,
    };

    fn exchange(conn: &mut TcpStream, status: &str, body: &str) {
        let mut raw = Vec::new();
        let mut buf = [0; 4096];
        loop {
            let n = conn.read(&mut buf).unwrap_or(0);
            // EOF first: a peer that closes before the headers end must not
            // spin this loop on zero-byte reads.
            if n == 0 {
                break;
            }
            raw.extend_from_slice(&buf[..n]);
            let text = String::from_utf8_lossy(&raw);
            let done = text.find("\r\n\r\n").is_some_and(|end| {
                let length = text[..end]
                    .lines()
                    .filter_map(|line| {
                        line.split_once(':').and_then(|(name, value)| {
                            name.eq_ignore_ascii_case("content-length")
                                .then(|| value.trim().parse::<usize>().ok())
                        })
                    })
                    .flatten()
                    .next()
                    .unwrap_or(0);
                raw.len() >= end + 4 + length
            });
            if done {
                break;
            }
        }
        let head = format!(
            "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
            body.len()
        );
        let _ = conn.write_all(head.as_bytes());
        let _ = conn.write_all(body.as_bytes());
    }

    let body: &'static str = Box::leak(String::from_utf8(event("a@tca")).unwrap().into_boxed_str());
    let report_body: &'static str = r#"<?xml version="1.0"?>
<d:multistatus xmlns:d="DAV:">
  <d:response><d:href>/cal/a.ics</d:href><d:propstat><d:prop>
   <d:getetag>"9"</d:getetag></d:prop>
   <d:status>HTTP/1.1 200 OK</d:status></d:propstat></d:response>
  <d:sync-token>tok2</d:sync-token>
</d:multistatus>"#;

    let server = TcpListener::bind("127.0.0.1:0").unwrap();
    let base = format!("http://{}/", server.local_addr().unwrap());
    let (report_seen_tx, report_seen_rx) = mpsc::channel::<()>();
    let (release_tx, release_rx) = mpsc::channel::<()>();
    std::thread::spawn(move || {
        let (mut conn, _) = server.accept().unwrap();
        exchange(&mut conn, "207 Multi-Status", CTAG_C1);
        // Hold the REPORT open until the main thread has landed run B.
        let (mut conn, _) = server.accept().unwrap();
        let mut raw = Vec::new();
        let mut buf = [0; 4096];
        loop {
            let n = conn.read(&mut buf).unwrap_or(0);
            // EOF first: a peer that closes early must not spin this loop.
            if n == 0 {
                break;
            }
            raw.extend_from_slice(&buf[..n]);
            let text = String::from_utf8_lossy(&raw);
            let done = text.find("\r\n\r\n").is_some_and(|end| {
                let length = text[..end]
                    .lines()
                    .filter_map(|line| {
                        line.split_once(':').and_then(|(name, value)| {
                            name.eq_ignore_ascii_case("content-length")
                                .then(|| value.trim().parse::<usize>().ok())
                        })
                    })
                    .flatten()
                    .next()
                    .unwrap_or(0);
                raw.len() >= end + 4 + length
            });
            if done {
                break;
            }
        }
        report_seen_tx.send(()).unwrap();
        release_rx.recv_timeout(Duration::from_secs(10)).unwrap();
        let head = format!(
            "HTTP/1.1 207 Multi-Status\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
            report_body.len()
        );
        let _ = conn.write_all(head.as_bytes());
        let _ = conn.write_all(report_body.as_bytes());
        let (mut conn, _) = server.accept().unwrap();
        exchange(&mut conn, "200 OK", body);
    });

    let (_dir, store, creds, cal) = fake_store(&base, "/cal/");
    lock(&store)
        .record_server_copy(cal, "/cal/a.ics", Some("\"1\""), &event("a@tca"))
        .unwrap();
    lock(&store)
        .set_sync_state(
            cal,
            &SyncState {
                sync_token: Some("tok1".into()),
                ctag: Some("\"c1\"".into()),
                last_reconcile: Some(now()),
            },
        )
        .unwrap();

    std::thread::scope(|scope| {
        let worker = scope.spawn(|| Sync::new().sync_account(&store, &creds, now(), false));
        // Wait until run A is inside its REPORT, then land run B first.
        report_seen_rx
            .recv_timeout(Duration::from_secs(10))
            .unwrap();
        lock(&store)
            .set_sync_state(
                cal,
                &SyncState {
                    sync_token: Some("tok9".into()),
                    ctag: Some("\"c9\"".into()),
                    last_reconcile: Some(now()),
                },
            )
            .unwrap();
        release_tx.send(()).unwrap();
        let report = &worker.join().unwrap().unwrap()[0];
        assert_eq!(report.fetched, 1, "run A's fetch still applies");
    });

    // Run A's older token must not roll back run B's checkpoint, while the
    // fetched copy it recorded stays.
    let state = lock(&store).sync_state(cal).unwrap();
    assert_eq!(state.sync_token.as_deref(), Some("tok9"));
    let stored = lock(&store)
        .server_copy(cal, "/cal/a.ics")
        .unwrap()
        .unwrap();
    assert_eq!(stored.raw, event("a@tca"));
}

#[test]
fn a_task_taking_over_an_events_href_retires_the_cached_event() {
    // The href served an Event, the server now serves a task there: the
    // cached Event must not keep showing in the views.
    let (base, _requests) = scripted(vec![
        Exchange {
            method: "PROPFIND",
            path: "/cal/",
            status: "207 Multi-Status",
            body: CTAG_C2,
            headers: vec![],
        },
        Exchange {
            method: "REPORT",
            path: "/cal/",
            status: "207 Multi-Status",
            body: r#"<?xml version="1.0"?>
<d:multistatus xmlns:d="DAV:">
  <d:response><d:href>/cal/a.ics</d:href><d:propstat><d:prop>
   <d:getetag>"9"</d:getetag></d:prop>
   <d:status>HTTP/1.1 200 OK</d:status></d:propstat></d:response>
  <d:sync-token>tok2</d:sync-token>
</d:multistatus>"#,
            headers: vec![],
        },
        Exchange {
            method: "GET",
            path: "/cal/a.ics",
            status: "200 OK",
            body: VTODO,
            headers: vec![("ETag", "\"9\"")],
        },
    ]);
    let (_dir, store, creds, cal) = fake_store(&base, "/cal/");
    lock(&store)
        .record_server_copy(cal, "/cal/a.ics", Some("\"1\""), &event("a@tca"))
        .unwrap();
    // The ctag is current, so only the REPORT runs.
    lock(&store)
        .set_sync_state(
            cal,
            &SyncState {
                sync_token: Some("tok1".into()),
                ctag: Some("\"c2\"".into()),
                last_reconcile: Some(now()),
            },
        )
        .unwrap();

    let report = &Sync::new()
        .sync_account(&store, &creds, now(), false)
        .unwrap()[0];
    assert_eq!(report.fetched, 0);
    assert_eq!(report.removed, 1, "the superseded Event is retired");
    let stored = lock(&store).server_copy(cal, "/cal/a.ics").unwrap();
    assert!(
        stored.is_none_or(|known| known.deleted),
        "no live Event remains at the task's href"
    );
}

const READ_ONLY_C1: &str = r#"<?xml version="1.0"?>
<d:multistatus xmlns:d="DAV:" xmlns:cs="http://calendarserver.org/ns/">
  <d:response><d:href>/cal/</d:href><d:propstat><d:prop>
   <cs:getctag>"c1"</cs:getctag>
   <d:current-user-privilege-set><d:privilege><d:read/></d:privilege></d:current-user-privilege-set>
  </d:prop><d:status>HTTP/1.1 200 OK</d:status></d:propstat></d:response>
</d:multistatus>"#;

#[test]
fn a_calendar_turned_read_only_reverts_its_pending_changes_without_writing() {
    // Only the probe and the report: a PUT would break the script.
    let (base, _requests) = scripted(vec![
        Exchange {
            method: "PROPFIND",
            path: "/cal/",
            status: "207 Multi-Status",
            body: READ_ONLY_C1,
            headers: vec![],
        },
        Exchange {
            method: "REPORT",
            path: "/cal/",
            status: "207 Multi-Status",
            body: partial_report(),
            headers: vec![],
        },
    ]);
    let (_dir, store, creds, cal) = fake_store(&base, "/cal/");
    state_with_a(&store, cal);
    let target = Target {
        calendar: cal,
        href: "/cal/a.ics".into(),
        recurrence_id: String::new(),
    };
    tca_core::pending::queue_retitle(&lock(&store), &target, "Never sent").unwrap();

    let reports = Sync::new()
        .sync_account(&store, &creds, now(), false)
        .unwrap();
    assert_eq!(reports[0].failed, None);
    assert!(lock(&store).calendar(cal).unwrap().unwrap().read_only);
    let changes = lock(&store).pending_changes().unwrap();
    assert_eq!(changes.len(), 1);
    assert!(
        matches!(changes[0].state, tca_core::store::ChangeState::Reverted),
        "{:?}",
        changes[0].state
    );
}

#[test]
fn a_calendar_granted_write_again_is_writable_at_the_next_sync() {
    let (base, _requests) = scripted(vec![
        Exchange {
            method: "PROPFIND",
            path: "/cal/",
            status: "207 Multi-Status",
            body: CTAG_C1,
            headers: vec![],
        },
        Exchange {
            method: "REPORT",
            path: "/cal/",
            status: "207 Multi-Status",
            body: partial_report(),
            headers: vec![],
        },
    ]);
    let (_dir, store, creds, cal) = fake_store(&base, "/cal/");
    state_with_a(&store, cal);
    lock(&store).set_calendar_read_only(cal, true).unwrap();

    Sync::new()
        .sync_account(&store, &creds, now(), false)
        .unwrap();
    assert!(!lock(&store).calendar(cal).unwrap().unwrap().read_only);
}

#[test]
fn a_create_that_already_landed_settles_instead_of_reverting_when_the_calendar_turns_read_only() {
    let (base, _requests) = scripted(vec![
        Exchange {
            method: "PROPFIND",
            path: "/cal/",
            status: "207 Multi-Status",
            body: READ_ONLY_C1,
            headers: vec![],
        },
        Exchange {
            method: "REPORT",
            path: "/cal/",
            status: "207 Multi-Status",
            body: partial_report(),
            headers: vec![],
        },
    ]);
    let (_dir, store, creds, cal) = fake_store(&base, "/cal/");
    state_with_a(&store, cal);
    let landed = event("landed@tca");
    tca_core::pending::queue_create(&mut lock(&store), cal, "/cal/landed.ics", &landed).unwrap();
    // The app stopped after storing the server's copy, before settling.
    lock(&store)
        .record_server_copy(cal, "/cal/landed.ics", Some("\"1\""), &landed)
        .unwrap();

    Sync::new()
        .sync_account(&store, &creds, now(), false)
        .unwrap();
    assert!(lock(&store).pending_changes().unwrap().is_empty());
    assert!(
        lock(&store)
            .local_event(cal, "landed@tca")
            .unwrap()
            .is_some()
    );
}
