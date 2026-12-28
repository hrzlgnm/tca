// Copyright 2026 hrzlgnm
// SPDX-License-Identifier: MIT

//! The CalDAV sync engine (issue #32), through the public API only: the
//! hermetic Radicale rig for the real sync paths, scripted fakes for the
//! server quirks no rig reproduces.

mod support;

use std::path::PathBuf;
use std::sync::{Arc, Mutex, OnceLock};

use support::dav;
use support::http::{Http, Reply, Route};
use support::radicale::{
    account, creds, event, now, rig_delete, rig_put, rig_store as rig, rig_url, scratch,
};
use tca_core::logging::{Field, Level};
use tca_core::mutex::lock;
use tca_core::store::{CalendarId, NewAccount, Store, SyncState, Target};
use tca_core::sync::{
    CalendarChange, CalendarChangeView, Credentials, Privileges, Sync, SyncActivityObserver,
    SyncError,
};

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
    assert_eq!(state.ctag, None, "the sync token is enough");
    assert!(state.last_reconcile.is_some());
}

#[test]
fn a_second_sync_with_nothing_new_fetches_nothing_and_skips_the_reconcile() {
    let (_dir, store) = rig();
    let id = account(&store);
    let scratch = scratch(&store, id, "sync", "quiet");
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
    let scratch = scratch(&store, id, "sync", "observed");
    let observed = Observed::default();

    let (reports, error) = Sync::new().sync_account_at(
        &store,
        &creds(id),
        now(),
        false,
        Privileges::Unread,
        &observed,
    );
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
    let scratch = scratch(&store, id, "sync", "created");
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
    let scratch = scratch(&store, id, "sync", "deleted");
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
    let scratch = scratch(&store, id, "sync", "stale");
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
    before: impl Fn(usize) + Send + std::marker::Sync + 'static,
) -> (String, std::sync::mpsc::Receiver<Vec<String>>) {
    use std::{sync::mpsc, thread};

    let count = exchanges.len();
    let server = Http::serve_with(move |exchange| {
        let index = exchange.index();
        let Some(scripted) = exchanges.get(index) else {
            return Some(Reply::new(500, ""));
        };
        let line = exchange.request().line().to_owned();
        assert!(
            line.starts_with(&format!("{} {} ", scripted.method, scripted.path)),
            "expected {} {}, got {line}",
            scripted.method,
            scripted.path
        );
        before(index);
        let status = scripted
            .status
            .split_whitespace()
            .next()
            .unwrap()
            .parse()
            .unwrap();
        let mut reply = Reply::new(status, scripted.body);
        for (name, value) in &scripted.headers {
            reply = reply.header(*name, *value);
        }
        Some(reply)
    });
    let base = server.url();
    let (sent_requests, received_requests) = mpsc::channel();
    let requests = server.clone();
    thread::spawn(move || {
        let seen = (0..count)
            .map(|_| requests.recv().raw().to_owned())
            .collect::<Vec<_>>();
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
        .sync_account(&store, &creds, now(), true)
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
    let db = Arc::new(OnceLock::<(PathBuf, CalendarId)>::new());
    let disable = Arc::clone(&db);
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
        .sync_account(&store, &creds, now(), true)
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
    let db = Arc::new(OnceLock::<(PathBuf, CalendarId)>::new());
    let disable = Arc::clone(&db);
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
    let db = Arc::new(OnceLock::<(PathBuf, CalendarId)>::new());
    let disable = Arc::clone(&db);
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
    let db = Arc::new(OnceLock::<(PathBuf, CalendarId)>::new());
    let disable = Arc::clone(&db);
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
        .sync_account(&store, &creds, now(), true)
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
            body: CTAG_C2,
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
        .sync_account(&store, &creds, now(), true)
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

/// What the server says about each resource when tca asks for it, listed or
/// not, decides whether it is kept, fetched or forgotten.
#[test]
fn a_reconcile_settles_every_resource_by_what_the_server_answers() {
    let asked = Arc::new(Mutex::new(Vec::new()));
    let log = Arc::clone(&asked);
    let server = Http::serve_with(move |exchange| {
        let line = exchange.request().line().to_owned();
        let mut words = line.split_whitespace();
        let (method, path) = (words.next().unwrap(), words.next().unwrap());
        if method == "GET" {
            lock(&log).push(path.to_owned());
        }
        let raw = exchange.request().raw();
        Some(match (method, path) {
            // The first asks for the privileges, the listing only for ETags.
            ("PROPFIND", _) if raw.contains("current-user-privilege-set") => {
                Reply::new(207, CTAG_C2)
            }
            ("PROPFIND", _) => {
                let listed: String = [
                    ("/cal/same.ics", "1"),
                    ("/cal/vanished.ics", "2"),
                    ("/cal/now-a-task.ics", "2"),
                    ("/cal/deleted-here.ics", "2"),
                    ("/cal/composed-here.ics", "2"),
                    ("/cal/task.ics", "1"),
                ]
                .iter()
                .map(|(href, etag)| {
                    let etag = format!("<d:getetag>\"{etag}\"</d:getetag>");
                    dav::response(href, &dav::propstat(&etag, "200 OK"))
                })
                .collect();
                Reply::xml(dav::multistatus(&listed))
            }
            ("REPORT", _) => Reply::new(207, partial_report()),
            ("GET", "/cal/now-a-task.ics" | "/cal/task.ics" | "/cal/hidden-task.ics") => {
                Reply::new(200, VTODO)
            }
            ("GET", "/cal/hidden.ics") => {
                Reply::new(200, String::from_utf8(event("fresh@tca")).unwrap())
            }
            _ => Reply::new(404, ""),
        })
    });
    let (_dir, store, creds, cal) = fake_store(&server.url(), "/cal/");
    for name in [
        "same",
        "vanished",
        "now-a-task",
        "hidden",
        "hidden-task",
        "gone",
    ] {
        lock(&store)
            .record_server_copy(
                cal,
                &format!("/cal/{name}.ics"),
                Some("\"1\""),
                &event(&format!("{name}@tca")),
            )
            .unwrap();
    }
    // Pending changes own these two: the push settles them, not the pull.
    let deleted_here = Target {
        calendar: cal,
        href: "/cal/deleted-here.ics".into(),
        recurrence_id: String::new(),
    };
    {
        let mut store = lock(&store);
        store
            .record_server_copy(cal, &deleted_here.href, Some("\"1\""), &event("d@tca"))
            .unwrap();
        store
            .queue_change(&deleted_here, "retitle", &serde_json::json!({"v": 1}))
            .unwrap();
        store
            .record_server_deletion(cal, &deleted_here.href)
            .unwrap();
        tca_core::pending::queue_create(&mut store, cal, "/cal/composed-here.ics", &event("c@tca"))
            .unwrap();
    }
    state_token(&store, cal);

    let report = &Sync::new()
        .sync_account(&store, &creds, now(), true)
        .unwrap()[0];

    assert!(report.failed.is_none(), "{:?}", report.failed);
    assert_eq!((report.fetched, report.removed), (1, 4));
    let mut left: Vec<String> = lock(&store)
        .resource_etags(cal)
        .unwrap()
        .into_iter()
        .map(|(href, _)| href)
        .collect();
    left.sort();
    assert_eq!(left, ["/cal/hidden.ics", "/cal/same.ics"]);
    let hidden = lock(&store).server_copy(cal, "/cal/hidden.ics").unwrap();
    assert_eq!(hidden.unwrap().raw, event("fresh@tca"));
    let mut asked = lock(&asked).clone();
    asked.sort();
    assert_eq!(
        asked,
        [
            "/cal/gone.ics",
            "/cal/hidden-task.ics",
            "/cal/hidden.ics",
            "/cal/now-a-task.ics",
            "/cal/task.ics",
            "/cal/vanished.ics",
        ],
        "each once; the unchanged one and the two owned ones not at all"
    );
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
        .sync_account(&store, &creds, now(), true)
        .unwrap()[0];
    // A GET would meet a server with no answers left, and fail the pull.
    assert!(report.failed.is_none(), "{:?}", report.failed);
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
    assert_eq!(seen.len(), 3, "privileges, REPORT, listing — and no GET");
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
    let (_cal, _) = (scratch(&store, id, "sync", "forced"), ());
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
        .sync_account(&store, &creds, now(), true)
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
        .sync_account(&store, &creds, now(), true)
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

/// A server whose Calendar list holds `listed` (path and name) and answers
/// each `gone` path with 404. Every request to `/` gets `root` as its status.
fn listing_server(
    root: u16,
    listed: &'static [(&'static str, &'static str)],
    gone: &'static [&'static str],
) -> support::http::Handle {
    let one = |href: &str, props: &str| {
        Reply::xml(dav::multistatus(&dav::response(
            href,
            &dav::propstat(props, "200 OK"),
        )))
    };
    Http::serve_with(move |exchange| {
        let line = exchange.request().line().to_owned();
        let path = line.split_whitespace().nth(1).unwrap();
        Some(match path {
            "/" if root != 207 => Reply::new(root, ""),
            "/" => one(
                "/",
                "<d:current-user-principal><d:href>/p/</d:href></d:current-user-principal>",
            ),
            "/p/" => one(
                "/p/",
                "<c:calendar-home-set><d:href>/home/</d:href></c:calendar-home-set>",
            ),
            "/home/" => {
                let calendars: String = listed
                    .iter()
                    .map(|(href, name)| {
                        let props = format!(
                            "<d:resourcetype><d:collection/><c:calendar/></d:resourcetype>\
                             <d:displayname>{name}</d:displayname>"
                        );
                        dav::response(href, &dav::propstat(&props, "200 OK"))
                    })
                    .collect();
                Reply::xml(dav::multistatus(&calendars))
            }
            path if gone.contains(&path) => Reply::new(404, ""),
            _ => empty_calendar(),
        })
    })
}

fn names(store: &Mutex<Store>, creds: &Credentials) -> Vec<String> {
    let mut names: Vec<String> = lock(store)
        .calendars(creds.account)
        .unwrap()
        .into_iter()
        .map(|calendar| calendar.display_name)
        .collect();
    names.sort();
    names
}

fn told(changes: &[CalendarChangeView]) -> Vec<(&str, CalendarChange)> {
    let mut told: Vec<_> = changes
        .iter()
        .map(|change| (change.name.as_str(), change.change))
        .collect();
    told.sort_by_key(|(name, _)| *name);
    told
}

#[test]
fn a_refresh_tells_which_calendars_were_added_renamed_and_removed() {
    let server = listing_server(207, &[("/cal/", "Team"), ("/new/", "New")], &[]);
    let (_dir, store, creds, _cal) = fake_store(&server.url(), "/cal/");
    lock(&store)
        .add_calendar(creds.account, "/old/", "Old")
        .unwrap();

    let report = Sync::new().refresh_account(&store, &creds).unwrap();
    assert_eq!(
        told(&report.calendars),
        [
            ("New", CalendarChange::Added),
            ("Old", CalendarChange::Removed),
            ("Team", CalendarChange::Renamed),
        ]
    );
    assert_eq!(names(&store, &creds), ["New", "Team"]);

    let again = Sync::new().refresh_account(&store, &creds).unwrap();
    assert!(again.calendars.is_empty(), "nothing changed since");
}

#[test]
fn a_calendar_deleted_since_the_last_listing_is_removed_and_new_ones_join_the_run() {
    let server = listing_server(207, &[("/new/", "New")], &["/cal/"]);
    let (_dir, store, creds, cal) = fake_store(&server.url(), "/cal/");

    let reports = Sync::new()
        .sync_account(&store, &creds, now(), false)
        .unwrap();
    assert_eq!(reports.len(), 2);
    assert_eq!(reports[0].calendar, cal);
    assert_eq!(reports[0].failed, None);
    assert_eq!(
        told(&reports[0].lifecycle),
        [
            ("Fake", CalendarChange::Removed),
            ("New", CalendarChange::Added),
        ]
    );
    assert_eq!(reports[1].failed, None);
    assert!(reports[1].reconciled, "the new Calendar synced in this run");
    assert_eq!(names(&store, &creds), ["New"]);
}

#[test]
fn a_calendar_answering_404_while_still_listed_is_kept_and_reported_failed() {
    let server = listing_server(207, &[("/cal/", "Fake")], &["/cal/"]);
    let (_dir, store, creds, _cal) = fake_store(&server.url(), "/cal/");

    let reports = Sync::new()
        .sync_account(&store, &creds, now(), false)
        .unwrap();
    assert_eq!(reports.len(), 1);
    assert_eq!(
        reports[0].failed.as_deref(),
        Some("Calendar collection 404 contradicted the Calendar list")
    );
    assert_eq!(names(&store, &creds), ["Fake"]);
}

#[test]
fn a_calendar_the_server_fails_is_logged_and_does_not_stop_the_others() {
    let server = Http::serve_with(|exchange| {
        Some(if exchange.request().line().contains(" /cal/ ") {
            Reply::new(503, "")
        } else {
            empty_calendar()
        })
    });
    let (_dir, store, creds, cal) = fake_store(&server.url(), "/cal/");
    let other = lock(&store)
        .add_calendar(creds.account, "/other/", "Other")
        .unwrap();

    let (result, records) =
        tca_core::logging::capture(|| Sync::new().sync_account(&store, &creds, now(), false));
    let failures: Vec<_> = result
        .unwrap()
        .into_iter()
        .map(|report| (report.calendar, report.failed))
        .collect();
    assert_eq!(
        failures,
        [
            (
                cal,
                Some("the server failed: the server answered 503 Service Unavailable".into())
            ),
            (other, None),
        ]
    );
    let warned: Vec<_> = records
        .iter()
        .filter(|record| record.level == Level::Warn)
        .collect();
    assert_eq!(warned.len(), 1, "{warned:?}");
    assert!(warned[0].fields.contains(&Field::Id("calendar", cal.raw())));
}

/// The run lists its Calendars once, at the start: what the user disables
/// or removes while an earlier one syncs must not be contacted any more.
#[test]
fn a_calendar_disabled_or_removed_with_its_account_before_its_turn_is_not_contacted() {
    for removed in [false, true] {
        let db = Arc::new(OnceLock::<(PathBuf, CalendarId)>::new());
        let paths = Arc::new(Mutex::new(Vec::new()));
        let server = Http::serve_with({
            let (db, paths) = (Arc::clone(&db), Arc::clone(&paths));
            move |exchange| {
                let line = exchange.request().line().to_owned();
                let path = line.split_whitespace().nth(1).unwrap();
                paths.lock().unwrap().push(path.to_owned());
                let (file, other) = db.get().unwrap();
                let mut store = Store::open(file).unwrap();
                if removed {
                    if let Some(account) = store.accounts().unwrap().first() {
                        store.remove_account(account.id).unwrap();
                    }
                } else {
                    store.set_calendar_disabled(*other, true).unwrap();
                }
                Some(empty_calendar())
            }
        });
        let (dir, store, creds, _cal) = fake_store(&server.url(), "/cal/");
        let other = lock(&store)
            .add_calendar(creds.account, "/other/", "Other")
            .unwrap();
        db.set((dir.path().join("tca.db"), other)).unwrap();

        let reports = Sync::new()
            .sync_account(&store, &creds, now(), false)
            .unwrap();
        assert!(reports.iter().all(|report| report.failed.is_none()));
        let paths = paths.lock().unwrap();
        assert!(!paths.is_empty());
        assert!(paths.iter().all(|path| path == "/cal/"), "{paths:?}");
    }
}

fn empty_calendar() -> Reply {
    Reply::xml(dav::sync_report("tok", &[], &[]))
}

#[test]
fn a_missing_calendar_does_not_stop_the_others_when_the_list_cannot_be_read() {
    let server = listing_server(503, &[], &["/cal/"]);
    let (_dir, store, creds, cal) = fake_store(&server.url(), "/cal/");
    let other = lock(&store)
        .add_calendar(creds.account, "/other/", "Other")
        .unwrap();
    let observed = Observed::default();

    let (reports, error) =
        Sync::new().sync_account_at(&store, &creds, now(), false, Privileges::Unread, &observed);
    assert!(error.is_none(), "{error:?}");
    let failed = |id| {
        let report = reports.iter().find(|report| report.calendar == id);
        report.expect("a report").failed.is_some()
    };
    assert!(failed(cal));
    assert!(!failed(other));
    assert_eq!(
        names(&store, &creds),
        ["Fake", "Other"],
        "nothing is dropped"
    );
    // The run's progress is known again after the failed listing.
    let plans: Vec<bool> = observed
        .0
        .lock()
        .unwrap()
        .iter()
        .filter_map(|event| match event {
            Recorded::Plan(_) => Some(true),
            Recorded::PlanUnknown => Some(false),
            _ => None,
        })
        .collect();
    assert_eq!(plans, [true, false, true]);
}

#[test]
fn a_login_refused_while_listing_calendars_ends_the_run_and_asks_for_a_login() {
    let server = listing_server(401, &[], &["/cal/"]);
    let (_dir, store, creds, _cal) = fake_store(&server.url(), "/cal/");

    let result = Sync::new().sync_account(&store, &creds, now(), false);
    assert!(matches!(result, Err(SyncError::Unauthorized)));
    assert!(lock(&store).accounts().unwrap()[0].needs_login);
}

#[test]
fn an_account_on_plain_http_is_not_synced() {
    let (_dir, store, creds, _cal) = fake_store("http://dav.example.org/", "/cal/");
    let result = Sync::new().sync_account(&store, &creds, now(), false);
    assert_eq!(
        result.err().unwrap().to_string(),
        "cannot sync: http://dav.example.org/ uses plain http; \
         only https is allowed, except to this computer"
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
    <c:schedule-inbox-URL><d:href>/p/inbox/</d:href></c:schedule-inbox-URL>
    <c:schedule-outbox-URL><d:href>/p/outbox/</d:href></c:schedule-outbox-URL>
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
    // A refresh stores the scheduling capability with the outbox: a server
    // that gained it shows the Finder without a re-login.
    let account = lock(&store).accounts().unwrap().remove(0);
    assert!(account.scheduling_available);
    assert_eq!(
        account.outbox_url.as_deref(),
        Some(format!("{base}p/outbox/").as_str())
    );
}

#[test]
fn a_refresh_that_fails_to_read_the_addresses_keeps_the_stored_ones() {
    // Without the property at all (404) the server names no address.
    for (status, kept) in [
        ("500 Internal Server Error", vec!["mailto:me@example.org"]),
        ("404 Not Found", vec![]),
    ] {
        let server = Http::serve_with(move |exchange| {
            let props = match exchange.index() {
                0 => "<d:current-user-principal><d:href>/p/</d:href></d:current-user-principal>",
                1 => "<c:calendar-home-set><d:href>/cal/</d:href></c:calendar-home-set>",
                _ => {
                    "<d:resourcetype><d:collection/><c:calendar/></d:resourcetype>\
                     <d:displayname>Fake</d:displayname>"
                }
            };
            let href = ["/", "/p/", "/cal/"][exchange.index().min(2)];
            let failed = if exchange.index() == 1 {
                format!(
                    "<d:propstat><d:prop><c:calendar-user-address-set/></d:prop>\
                     <d:status>HTTP/1.1 {status}</d:status></d:propstat>"
                )
            } else {
                String::new()
            };
            Some(Reply::xml(format!(
                "<?xml version=\"1.0\"?><d:multistatus xmlns:d=\"DAV:\" \
                 xmlns:c=\"urn:ietf:params:xml:ns:caldav\"><d:response><d:href>{href}</d:href>\
                 <d:propstat><d:prop>{props}</d:prop><d:status>HTTP/1.1 200 OK</d:status>\
                 </d:propstat>{failed}</d:response></d:multistatus>"
            )))
        });
        let (_dir, store, creds, _cal) = fake_store(&server.url(), "/cal/");
        lock(&store)
            .set_account_user_addresses(creds.account, &["mailto:me@example.org".into()])
            .unwrap();
        Sync::new().refresh_account(&store, &creds).unwrap();
        let stored = lock(&store).account_user_addresses(creds.account).unwrap();
        assert_eq!(stored, kept, "{status}");
    }
}

#[test]
fn a_network_path_href_is_refused_before_any_fetch() {
    // An absolute href whose path starts with `//` would swap the host when
    // joined back: refuse it instead of sending the password elsewhere. The
    // href needs the fake's own origin to reach that guard, so this test
    // answers by hand with the fake's URL.
    let server = Http::serve_with(|exchange| {
        let body = if exchange.index() == 0 {
            CTAG_C2.to_owned()
        } else {
            format!(
                r#"<?xml version="1.0"?>
<d:multistatus xmlns:d="DAV:">
  <d:response><d:href>{base}/evil.example/a.ics</d:href><d:propstat><d:prop>
   <d:getetag>"1"</d:getetag></d:prop>
   <d:status>HTTP/1.1 200 OK</d:status></d:propstat></d:response>
  <d:sync-token>tok2</d:sync-token>
</d:multistatus>"#,
                base = exchange.url()
            )
        };
        Some(Reply::xml(body))
    });

    let (_dir, store, creds, cal) = fake_store(&server.url(), "/cal/");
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
    let first = server
        .recv_timeout(std::time::Duration::from_secs(5))
        .unwrap();
    let second = server
        .recv_timeout(std::time::Duration::from_secs(5))
        .unwrap();
    assert!(
        first.method() != "GET" && second.method() != "GET",
        "no request may carry the password elsewhere"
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
        .sync_account(&store, &creds, now(), true)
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
    let body: &'static str = Box::leak(String::from_utf8(event("a@tca")).unwrap().into_boxed_str());
    let report_body: &'static str = r#"<?xml version="1.0"?>
<d:multistatus xmlns:d="DAV:">
  <d:response><d:href>/cal/a.ics</d:href><d:propstat><d:prop>
   <d:getetag>"9"</d:getetag></d:prop>
   <d:status>HTTP/1.1 200 OK</d:status></d:propstat></d:response>
  <d:sync-token>tok2</d:sync-token>
</d:multistatus>"#;

    let server = Http::serve([
        Route::new("PROPFIND", "/cal/", 207, CTAG_C1),
        // Hold the REPORT open until the main thread has landed run B.
        Route::new("REPORT", "/cal/", 207, report_body).held(),
        Route::new("GET", "/cal/a.ics", 200, body).header("ETag", "\"9\""),
    ]);

    let (_dir, store, creds, cal) = fake_store(&server.url(), "/cal/");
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
        server.arrival();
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
        server.release();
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

#[test]
fn a_sync_run_emits_one_record_per_phase_without_names() {
    let (_dir, store) = rig();
    let id = account(&store);
    let scratch = scratch(&store, id, "sync", "quiet");
    let (result, records) =
        tca_core::logging::capture(|| Sync::new().sync_account(&store, &creds(id), now(), false));
    assert!(result.is_ok());
    let lines = records
        .iter()
        .map(ToString::to_string)
        .collect::<Vec<_>>()
        .join("\n");
    assert!(lines.contains("sync sync_run"), "{lines}");
    assert!(lines.contains("sync sync_pull"), "{lines}");
    assert!(lines.contains("fetched="), "{lines}");
    assert!(lines.contains("duration="), "{lines}");
    assert!(
        lines.contains(&format!("calendar={}", scratch.cal.raw())),
        "{lines}"
    );
    assert!(
        !lines.contains("quiet"),
        "a Calendar name is never logged: {lines}"
    );
}

/// What the user reads beside a Calendar whose sync failed, for a server
/// that answers with `exchanges`.
fn shown_failure(exchanges: Vec<Exchange>) -> String {
    let (base, _requests) = scripted(exchanges);
    let (_dir, store, creds, cal) = fake_store(&base, "/cal/");
    state_with_a(&store, cal);
    let reports = Sync::new()
        .sync_account(&store, &creds, now(), false)
        .unwrap();
    assert_eq!(reports.len(), 1);
    reports[0].failed.clone().expect("the sync failed")
}

fn answer(method: &'static str, status: &'static str, body: &'static str) -> Exchange {
    Exchange {
        method,
        path: "/cal/",
        status,
        body,
        headers: Vec::new(),
    }
}

#[test]
fn a_calendar_the_server_refuses_or_fails_to_open_says_so() {
    assert_eq!(
        shown_failure(vec![answer("PROPFIND", "403 Forbidden", "")]),
        "the server does not let tca read the Calendar"
    );
    assert_eq!(
        shown_failure(vec![answer("PROPFIND", "503 Service Unavailable", "")]),
        "the server failed: the server answered 503 Service Unavailable"
    );
}

/// Both are a 403, but only one of them was about a write.
#[test]
fn a_refused_write_is_told_apart_from_a_refused_read() {
    assert_eq!(
        SyncError::Forbidden.to_string(),
        "the server forbade the write: read-only, or a trashed href refusing its second delete"
    );
    assert_eq!(
        SyncError::ReadForbidden.to_string(),
        "the server does not let tca read the Calendar"
    );
}

#[test]
fn a_calendar_redirected_to_another_server_is_not_followed_and_says_so() {
    let mut elsewhere = answer("PROPFIND", "302 Found", "");
    elsewhere.headers = vec![("Location", "https://calendar.example.org/cal/")];
    assert_eq!(
        shown_failure(vec![elsewhere]),
        "the server failed: redirected to https://calendar.example.org/cal/, \
         which is not allowed"
    );
}

/// A rejected sync token is asked again without one: a server that refuses
/// that too can't be synced, and the user is told which way it refused.
#[test]
fn a_server_that_refuses_a_fresh_start_after_a_rejected_token_says_so() {
    let retried = |status| {
        shown_failure(vec![
            answer("PROPFIND", "207 Multi-Status", CTAG_C2),
            answer("REPORT", "403 Forbidden", ""),
            answer("REPORT", status, ""),
        ])
    };
    assert_eq!(
        retried("403 Forbidden"),
        "the server does not let tca read the Calendar"
    );
    assert_eq!(
        retried("405 Method Not Allowed"),
        "the server failed: the server has no sync-collection"
    );
}

/// How the fake of [`batch_server`] answers a `calendar-multiget`.
#[derive(Clone, Copy, PartialEq)]
enum Batch {
    /// As SOGo does: no CR, and non-ASCII text as character references.
    Sogo,
    /// As [`Batch::Sogo`], with a report that misses every change.
    SilentReport,
    /// Every href absolute and escaped more than it needs to be, beside a
    /// resource nobody asked for and one on another server.
    OddHrefs,
    /// `/cal/e1.ics` reported 404, `e2` left out, `e3` without an ETag.
    Gaps,
    Status(u16),
    BadXml,
    /// The first batch as SOGo, then no connection for anything.
    DiesAfterFirst,
}

struct BatchServer {
    _handle: support::http::Handle,
    base: String,
    /// `METHOD path`, with `multiget n` for a batch of n.
    seen: Arc<Mutex<Vec<String>>>,
}

impl BatchServer {
    fn count(&self, start: &str) -> usize {
        let seen = self.seen.lock().unwrap();
        seen.iter().filter(|line| line.starts_with(start)).count()
    }

    fn batches(&self) -> Vec<String> {
        let seen = self.seen.lock().unwrap();
        seen.iter()
            .filter(|line| line.starts_with("multiget"))
            .cloned()
            .collect()
    }
}

/// A server holding `members` (path, body), each with the ETag `"n"`, all of
/// them new since any token. `during` runs while a batch is in flight.
fn batch_server(
    members: Vec<(String, String)>,
    batch: Batch,
    during: impl Fn() + Send + std::marker::Sync + 'static,
) -> BatchServer {
    let seen = Arc::new(Mutex::new(Vec::new()));
    let log = Arc::clone(&seen);
    let handle = Http::serve_with(move |exchange| {
        let request = exchange.request();
        let (method, path, body) = (request.method(), request.path(), request.body());
        let multiget = body.contains("calendar-multiget");
        let before = {
            let mut log = log.lock().unwrap();
            let before = log.iter().any(|line: &String| line.starts_with("multiget"));
            log.push(if multiget {
                format!("multiget {}", body.matches("<d:href>").count())
            } else {
                format!("{method} {path}")
            });
            before
        };
        if batch == Batch::DiesAfterFirst && before {
            return None;
        }
        if multiget {
            during();
            return Some(match batch {
                Batch::Status(status) => Reply::new(status, ""),
                Batch::BadXml => Reply::new(207, "<d:multistatus"),
                _ => Reply::new(207, batch_answer(&members, batch, body, exchange.url())),
            });
        }
        let listed: Vec<(&str, &str)> = members
            .iter()
            .map(|(path, _)| (path.as_str(), "n"))
            .collect();
        Some(match method {
            "REPORT" if batch == Batch::SilentReport => {
                Reply::new(207, dav::sync_report("tok2", &[], &[]))
            }
            "REPORT" => Reply::new(207, dav::sync_report("tok2", &listed, &[])),
            "PROPFIND" if body.contains("current-user-privilege-set") => Reply::new(207, CTAG_C1),
            "PROPFIND" => Reply::new(
                207,
                dav::multistatus(
                    &listed
                        .iter()
                        .map(|(path, etag)| dav::resource(path, etag))
                        .collect::<String>(),
                ),
            ),
            _ => match members.iter().find(|(known, _)| known == path) {
                Some((_, ics)) => Reply::new(200, ics.clone()).header("ETag", "\"n\""),
                None => Reply::new(404, ""),
            },
        })
    });
    BatchServer {
        base: handle.url().to_string(),
        _handle: handle,
        seen,
    }
}

fn batch_answer(members: &[(String, String)], batch: Batch, asked: &str, base: &str) -> String {
    let answer = |href: &str, etag: Option<&str>, ics: &str| {
        let text: String = ics
            .replace('\r', "")
            .chars()
            .map(|c| match c {
                '&' => "&amp;".into(),
                '<' => "&lt;".into(),
                c if c.is_ascii() => c.to_string(),
                c => format!("&#{};", u32::from(c)),
            })
            .collect();
        let etag = etag.map_or(String::new(), |etag| {
            format!("<d:getetag>{etag}</d:getetag>")
        });
        format!(
            "<d:response><d:href>{href}</d:href><d:propstat><d:prop>{etag}\
             <c:calendar-data xmlns:c=\"urn:ietf:params:xml:ns:caldav\">{text}</c:calendar-data>\
             </d:prop><d:status>HTTP/1.1 200 OK</d:status></d:propstat></d:response>"
        )
    };
    let mut responses = String::new();
    for (path, ics) in members {
        if !asked.contains(&format!("<d:href>{path}</d:href>")) {
            continue;
        }
        responses.push_str(&match (batch, path.as_str()) {
            (Batch::Gaps, "/cal/e1.ics") => format!(
                "<d:response><d:href>{path}</d:href>\
                 <d:status>HTTP/1.1 404 Not Found</d:status></d:response>"
            ),
            (Batch::Gaps, "/cal/e2.ics") => String::new(),
            (Batch::Gaps, "/cal/e3.ics") => answer(path, None, ics),
            (Batch::OddHrefs, _) => answer(
                &format!(
                    "{}{}",
                    base.trim_end_matches('/'),
                    path.replace("/e", "/%65").replace("%c3%a4", "%C3%A4")
                ),
                Some("\"n\""),
                ics,
            ),
            _ => answer(path, Some("\"n\""), ics),
        });
    }
    if batch == Batch::OddHrefs {
        let stray = String::from_utf8(event("stray@tca")).unwrap();
        responses.push_str(&answer("/cal/stray.ics", Some("\"n\""), &stray));
        responses.push_str(&answer(
            "http://elsewhere.invalid/cal/e0.ics",
            Some("\"wrong\""),
            &stray,
        ));
    }
    dav::multistatus(&responses)
}

fn members(count: usize) -> Vec<(String, String)> {
    (0..count)
        .map(|n| {
            let ics = String::from_utf8(event(&format!("e{n}@tca"))).unwrap();
            (format!("/cal/e{n}.ics"), ics)
        })
        .collect()
}

/// A store that has reconciled just now, so a run only reads the report.
fn batch_store(server: &BatchServer) -> (tempfile::TempDir, Mutex<Store>, Credentials, CalendarId) {
    let (dir, store, creds, cal) = fake_store(&server.base, "/cal/");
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
    (dir, store, creds, cal)
}

fn assert_stored(store: &Mutex<Store>, cal: CalendarId, members: &[(String, String)]) {
    for (path, ics) in members {
        let copy = lock(store).server_copy(cal, path).unwrap();
        let copy = copy.unwrap_or_else(|| panic!("{path} is not stored"));
        assert_eq!(String::from_utf8(copy.raw).unwrap(), *ics, "{path}");
        assert_eq!(copy.etag.as_deref(), Some("\"n\""), "{path}");
    }
    let stored = lock(store).resource_etags(cal).unwrap();
    assert_eq!(stored.len(), members.len(), "{stored:?}");
}

#[test]
fn changed_events_are_fetched_fifty_at_a_time() {
    let all = members(120);
    let server = batch_server(all.clone(), Batch::Sogo, || {});
    let (_dir, store, creds, cal) = batch_store(&server);

    let report = &Sync::new()
        .sync_account(&store, &creds, now(), false)
        .unwrap()[0];
    assert_eq!(report.failed, None);
    assert_eq!((report.fetched, report.removed), (120, 0));
    assert_eq!(
        server.batches(),
        ["multiget 50", "multiget 50", "multiget 20"]
    );
    assert_eq!(server.count("GET"), 0);
    assert_stored(&store, cal, &all);
}

#[test]
fn a_single_changed_event_is_fetched_with_a_plain_get() {
    let all = members(1);
    let server = batch_server(all.clone(), Batch::Sogo, || {});
    let (_dir, store, creds, cal) = batch_store(&server);

    Sync::new()
        .sync_account(&store, &creds, now(), false)
        .unwrap();
    assert!(server.batches().is_empty());
    assert_eq!(server.count("GET"), 1);
    assert_stored(&store, cal, &all);
}

#[test]
fn a_full_reconcile_fetches_what_moved_in_batches() {
    let all = members(60);
    let server = batch_server(all.clone(), Batch::SilentReport, || {});
    let (_dir, store, creds, cal) = batch_store(&server);
    // Ten are known, under an ETag that has moved since; the rest are new.
    for (path, ics) in &all[..10] {
        lock(&store)
            .record_server_copy(cal, path, Some("\"old\""), ics.as_bytes())
            .unwrap();
    }

    let report = &Sync::new()
        .sync_account(&store, &creds, now(), true)
        .unwrap()[0];
    assert!(report.reconciled);
    assert_eq!(report.fetched, 60);
    assert_eq!(server.batches(), ["multiget 50", "multiget 10"]);
    assert_eq!(server.count("GET"), 0);
    assert_stored(&store, cal, &all);
}

#[test]
fn text_from_a_batch_is_stored_with_the_bytes_a_get_gives() {
    let mut all = members(2);
    all[0].1 = all[0].1.replace(
        "SUMMARY:Synced",
        "SUMMARY:Bu\u{308}ro & <Café> \u{2764}\u{fe0f} 👩‍💻 \r\n folded",
    );
    let server = batch_server(all.clone(), Batch::Sogo, || {});
    let (_dir, store, creds, cal) = batch_store(&server);

    Sync::new()
        .sync_account(&store, &creds, now(), false)
        .unwrap();
    assert_eq!(server.batches(), ["multiget 2"]);
    assert_eq!(server.count("GET"), 0);
    assert_stored(&store, cal, &all);
}

#[test]
fn batch_hrefs_match_however_the_server_spells_them() {
    let mut all = members(3);
    all[1].0 = "/cal/e%c3%a4.ics".into();
    let server = batch_server(all.clone(), Batch::OddHrefs, || {});
    let (_dir, store, creds, cal) = batch_store(&server);

    Sync::new()
        .sync_account(&store, &creds, now(), false)
        .unwrap();
    assert_eq!(server.count("GET"), 0);
    assert_stored(&store, cal, &all);
}

#[test]
fn an_event_a_batch_does_not_answer_in_full_gets_its_own_get() {
    let all = members(5);
    let server = batch_server(all.clone(), Batch::Gaps, || {});
    let (_dir, store, creds, cal) = batch_store(&server);
    // Known already, so believing the batch's 404 would forget it.
    lock(&store)
        .record_server_copy(cal, "/cal/e1.ics", Some("\"1\""), all[1].1.as_bytes())
        .unwrap();

    let report = &Sync::new()
        .sync_account(&store, &creds, now(), false)
        .unwrap()[0];
    assert_eq!((report.fetched, report.removed), (5, 0));
    assert_eq!(server.batches(), ["multiget 5"]);
    assert_eq!(server.count("GET"), 3);
    assert_stored(&store, cal, &all);
}

#[test]
fn a_failed_batch_leaves_the_rest_of_the_pull_to_single_gets() {
    for batch in [
        Batch::Status(501),
        Batch::Status(403),
        Batch::Status(500),
        Batch::BadXml,
    ] {
        let all = members(60);
        let server = batch_server(all.clone(), batch, || {});
        let (_dir, store, creds, cal) = batch_store(&server);

        let report = &Sync::new()
            .sync_account(&store, &creds, now(), false)
            .unwrap()[0];
        assert_eq!(report.failed, None);
        assert_eq!(report.fetched, 60);
        assert_eq!(server.batches(), ["multiget 50"], "tried once a run");
        assert_eq!(server.count("GET"), 60);
        assert_stored(&store, cal, &all);
    }
}

#[test]
fn a_login_refused_for_a_batch_is_not_repeated_for_each_event() {
    let server = batch_server(members(5), Batch::Status(401), || {});
    let (_dir, store, creds, _cal) = batch_store(&server);

    let run = Sync::new().sync_account(&store, &creds, now(), false);
    assert!(matches!(run, Err(SyncError::Unauthorized)));
    assert_eq!(server.batches(), ["multiget 5"]);
    assert_eq!(server.count("GET"), 0);
}

#[test]
fn a_change_made_while_a_batch_is_in_flight_wins() {
    let all = members(4);
    let db = Arc::new(OnceLock::<(PathBuf, CalendarId)>::new());
    let shared = Arc::clone(&db);
    let server = batch_server(all.clone(), Batch::Sogo, move || {
        let (path, cal) = shared.get().unwrap();
        let mut store = Store::open(path).unwrap();
        store
            .record_local_copy(*cal, "/cal/e0.ics", &event("mine@tca"))
            .unwrap();
        store
            .queue_change(
                &Target {
                    calendar: *cal,
                    href: "/cal/e1.ics".into(),
                    recurrence_id: String::new(),
                },
                "delete",
                &serde_json::json!({}),
            )
            .unwrap();
        store.tombstone(*cal, "/cal/e1.ics").unwrap();
    });
    let (dir, store, creds, cal) = batch_store(&server);
    db.set((dir.path().join("tca.db"), cal)).unwrap();
    lock(&store)
        .record_server_copy(cal, "/cal/e1.ics", Some("\"1\""), all[1].1.as_bytes())
        .unwrap();

    let report = &Sync::new()
        .sync_account(&store, &creds, now(), false)
        .unwrap()[0];
    assert_eq!(report.failed, None);
    let copy = |path| lock(&store).server_copy(cal, path).unwrap().unwrap();
    let mine = copy("/cal/e0.ics");
    assert!(mine.local);
    assert_eq!(mine.raw, event("mine@tca"));
    assert!(copy("/cal/e1.ics").deleted, "a deletion is not undone");
    assert_eq!(copy("/cal/e2.ics").raw, all[2].1.as_bytes());
}

#[test]
fn a_calendar_disabled_while_a_batch_is_in_flight_stores_nothing_more() {
    let db = Arc::new(OnceLock::<(PathBuf, CalendarId)>::new());
    let shared = Arc::clone(&db);
    let server = batch_server(members(60), Batch::Sogo, move || {
        let (path, cal) = shared.get().unwrap();
        Store::open(path)
            .unwrap()
            .set_calendar_disabled(*cal, true)
            .unwrap();
    });
    let (dir, store, creds, cal) = batch_store(&server);
    db.set((dir.path().join("tca.db"), cal)).unwrap();

    let report = &Sync::new()
        .sync_account(&store, &creds, now(), false)
        .unwrap()[0];
    assert_eq!(report.failed, None, "a dormant Calendar is no failure");
    assert_eq!(server.batches(), ["multiget 50"]);
    assert_eq!(server.count("GET"), 0);
    assert!(lock(&store).resource_etags(cal).unwrap().is_empty());
}

#[test]
fn a_task_in_a_batch_is_skipped() {
    let mut all = members(3);
    let events = [all[0].clone(), all[2].clone()];
    all[1].1 = "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//tca//tests//EN\r\n\
                BEGIN:VTODO\r\nUID:task@tca\r\nDTSTAMP:20261201T000000Z\r\n\
                SUMMARY:A task\r\nEND:VTODO\r\nEND:VCALENDAR\r\n"
        .into();
    let server = batch_server(all, Batch::Sogo, || {});
    let (_dir, store, creds, cal) = batch_store(&server);

    let report = &Sync::new()
        .sync_account(&store, &creds, now(), false)
        .unwrap()[0];
    assert_eq!((report.failed.as_ref(), report.fetched), (None, 2));
    assert_stored(&store, cal, &events);
}

#[test]
fn a_pull_cut_short_keeps_its_batches_and_fetches_only_the_rest_next_time() {
    let all = members(80);
    let dying = batch_server(all.clone(), Batch::DiesAfterFirst, || {});
    let (_dir, store, creds, cal) = batch_store(&dying);

    let report = &Sync::new()
        .sync_account(&store, &creds, now(), false)
        .unwrap()[0];
    assert!(report.failed.is_some());
    assert_eq!(lock(&store).resource_etags(cal).unwrap().len(), 50);
    let state = lock(&store).sync_state(cal).unwrap();
    assert_eq!(state.sync_token.as_deref(), Some("tok1"), "not advanced");

    let back = batch_server(all.clone(), Batch::Sogo, || {});
    let creds = Credentials {
        base_url: back.base.clone(),
        ..creds
    };
    let report = &Sync::new()
        .sync_account(&store, &creds, now(), false)
        .unwrap()[0];
    assert_eq!((report.failed.as_ref(), report.fetched), (None, 30));
    assert_eq!(back.batches(), ["multiget 30"]);
    assert_stored(&store, cal, &all);
}

#[test]
fn a_real_server_answers_a_first_sync_in_batches() {
    let (_dir, store) = rig();
    let id = account(&store);
    let calendar = scratch(&store, id, "sync", "batches");
    for n in 0..55 {
        rig_put(
            &format!("{}{}e%20{n}.ics", rig_url(), calendar.href),
            &event(&format!("e{n}@tca")),
        );
    }

    let sync = Sync::new();
    let first = &sync.sync_account(&store, &creds(id), now(), false).unwrap()[0];
    assert_eq!((first.failed.as_ref(), first.fetched), (None, 55));
    let stored = lock(&store).resource_etags(calendar.cal).unwrap();
    assert_eq!(stored.len(), 55);
    assert!(stored.iter().all(|(_, etag)| etag.is_some()));

    let second = &sync.sync_account(&store, &creds(id), now(), true).unwrap()[0];
    assert_eq!((second.fetched, second.removed), (0, 0));
}

/// One run as the app starts it, right after listing the Calendars.
fn listed_run(
    store: &Mutex<Store>,
    creds: &Credentials,
    now: jiff::Timestamp,
) -> Vec<tca_core::sync::SyncReport> {
    let (reports, error) = Sync::new().sync_account_at(
        store,
        creds,
        now,
        false,
        Privileges::Listed,
        &Observed::default(),
    );
    assert!(error.is_none(), "{error:?}");
    reports
}

#[test]
fn an_idle_run_sends_one_request_for_each_calendar() {
    let server = batch_server(members(3), Batch::SilentReport, || {});
    let (_dir, store, creds, cal) = batch_store(&server);

    let reports = listed_run(&store, &creds, now());
    assert_eq!(reports[0].failed, None);
    assert!(!reports[0].reconciled);
    assert_eq!(*server.seen.lock().unwrap(), ["REPORT /cal/"]);
    let state = lock(&store).sync_state(cal).unwrap();
    assert_eq!(state.sync_token.as_deref(), Some("tok2"));
}

#[test]
fn a_remote_change_is_fetched_without_a_full_listing() {
    let all = members(1);
    let server = batch_server(all.clone(), Batch::Sogo, || {});
    let (_dir, store, creds, cal) = batch_store(&server);

    let reports = listed_run(&store, &creds, now());
    assert!(!reports[0].reconciled);
    assert_eq!(
        *server.seen.lock().unwrap(),
        ["REPORT /cal/", "GET /cal/e0.ics"]
    );
    assert_stored(&store, cal, &all);
}

#[test]
fn a_day_after_the_last_reconcile_the_calendar_is_listed_in_full() {
    let all = members(3);
    let server = batch_server(all.clone(), Batch::SilentReport, || {});
    let (_dir, store, creds, cal) = batch_store(&server);

    let tomorrow = now() + jiff::SignedDuration::from_hours(24);
    let reports = listed_run(&store, &creds, tomorrow);
    assert!(reports[0].reconciled);
    assert_stored(&store, cal, &all);
}

#[test]
fn a_calendar_listed_as_read_only_reverts_its_changes_without_asking_again() {
    let server = batch_server(members(1), Batch::SilentReport, || {});
    let (_dir, store, creds, cal) = batch_store(&server);
    {
        let mut store = lock(&store);
        tca_core::pending::queue_create(&mut store, cal, "/cal/new.ics", &event("new@tca"))
            .unwrap();
        store.set_calendar_read_only(cal, true).unwrap();
    }

    listed_run(&store, &creds, now());
    let seen = server.seen.lock().unwrap().clone();
    assert!(
        seen.iter()
            .all(|line| !line.starts_with("PUT") && !line.starts_with("PROPFIND")),
        "{seen:?}"
    );
    let changes = lock(&store).pending_changes().unwrap();
    let states: Vec<_> = changes.iter().map(|change| &change.state).collect();
    assert_eq!(states, [&tca_core::store::ChangeState::Reverted]);
}

#[test]
fn losing_all_access_after_the_listing_keeps_the_pending_changes() {
    for (status, failure) in [
        (403, "the server does not let tca read the Calendar"),
        (
            503,
            "the server failed: the server answered 503 Service Unavailable",
        ),
    ] {
        let refusing = Http::serve_with(move |exchange| {
            Some(Reply::new(
                if exchange.request().method() == "PUT" {
                    403
                } else {
                    status
                },
                "",
            ))
        });
        let (_dir, store, creds, cal) = fake_store(&refusing.url(), "/cal/");
        let change = tca_core::pending::queue_create(
            &mut lock(&store),
            cal,
            "/cal/new.ics",
            &event("new@tca"),
        )
        .unwrap();

        let reports = listed_run(&store, &creds, now());
        assert_eq!(reports[0].failed.as_deref(), Some(failure));
        let changes = lock(&store).pending_changes().unwrap();
        assert_eq!(changes.len(), 1);
        assert_eq!(changes[0].state, tca_core::store::ChangeState::Pending);
        assert!(
            lock(&store).local_event(cal, "new@tca").unwrap().is_some(),
            "an Event that exists only here is not hidden"
        );

        // Nothing landed, so the user can still take it back.
        tca_core::pending::discard_change(&mut lock(&store), change).unwrap();
        assert!(lock(&store).pending_changes().unwrap().is_empty());
    }
}

#[test]
fn a_change_kept_through_lost_access_is_sent_once_it_returns() {
    let refused = Arc::new(std::sync::atomic::AtomicBool::new(true));
    let gate = Arc::clone(&refused);
    let stored = Arc::new(Mutex::new(false));
    let server = Http::serve_with(move |exchange| {
        let request = exchange.request();
        if gate.load(std::sync::atomic::Ordering::SeqCst) {
            return Some(Reply::new(403, ""));
        }
        Some(match request.method() {
            "PUT" => {
                *stored.lock().unwrap() = true;
                Reply::new(201, "").header("ETag", "\"1\"")
            }
            "GET" if *stored.lock().unwrap() => {
                Reply::new(200, String::from_utf8(event("new@tca")).unwrap())
                    .header("ETag", "\"1\"")
            }
            "REPORT" => Reply::new(207, dav::sync_report("tok1", &[("/cal/new.ics", "1")], &[])),
            "PROPFIND" => Reply::new(207, dav::multistatus(&dav::resource("/cal/new.ics", "1"))),
            _ => Reply::new(404, ""),
        })
    });
    let (_dir, store, creds, cal) = fake_store(&server.url(), "/cal/");
    tca_core::pending::queue_create(&mut lock(&store), cal, "/cal/new.ics", &event("new@tca"))
        .unwrap();
    assert!(listed_run(&store, &creds, now())[0].failed.is_some());

    refused.store(false, std::sync::atomic::Ordering::SeqCst);
    let reports = listed_run(&store, &creds, now());
    assert_eq!(reports[0].failed, None);
    assert!(lock(&store).pending_changes().unwrap().is_empty());
    let copy = lock(&store).server_copy(cal, "/cal/new.ics").unwrap();
    assert_eq!(copy.unwrap().etag.as_deref(), Some("\"1\""));
}
