// Copyright 2026 hrzlgnm
// SPDX-License-Identifier: MIT

//! Subscriptions (issue #366) through the core contract, against a local
//! HTTP server that plays the public source and records what it is asked.

mod support;

use std::{
    collections::HashMap,
    sync::{
        Arc, Mutex,
        atomic::{AtomicUsize, Ordering},
    },
};

use support::http::{Handle, Http, Reply as HttpReply};

use jiff::Timestamp;
use serde_json::json;
use tca_core::{
    contract::{self, CalendarRangeQuery, ErrorKind, OccurrenceId, Scope},
    logging::{Category, Field, Level, Operation, Record},
    store::{CalendarId, FeedValidators, Store, SubscriptionKind},
    subscription::{SubscriptionError, Subscriptions},
};

/// One answer the fake source gives.
#[derive(Clone)]
struct Reply {
    status: u16,
    headers: Vec<(String, String)>,
    body: String,
}

fn reply(status: u16, content_type: &str, body: &str) -> Reply {
    Reply {
        status,
        headers: vec![("Content-Type".into(), content_type.into())],
        body: body.into(),
    }
}

/// A request the fake source received.
#[derive(Clone, Debug)]
struct Seen {
    method: String,
    path: String,
    headers: HashMap<String, String>,
}

/// A scriptable public source: answers by method and path; a GET carrying
/// `If-None-Match` equal to a reply's ETag gets a 304.
#[derive(Clone)]
struct Source {
    url: String,
    replies: Arc<Mutex<HashMap<(String, String), Reply>>>,
    seen: Arc<Mutex<Vec<Seen>>>,
    hooks: Arc<Mutex<HashMap<(String, String), Hook>>>,
    _server: Handle,
}

/// Runs while the source holds a request, before it answers.
type Hook = Arc<dyn Fn() + Send + Sync>;

impl Source {
    fn start() -> Self {
        let replies: Arc<Mutex<HashMap<(String, String), Reply>>> = Arc::default();
        let seen: Arc<Mutex<Vec<Seen>>> = Arc::default();
        let hooks: Arc<Mutex<HashMap<(String, String), Hook>>> = Arc::default();
        let server = Http::serve_with({
            let replies = Arc::clone(&replies);
            let seen = Arc::clone(&seen);
            let hooks = Arc::clone(&hooks);
            move |exchange| {
                let request = exchange.request();
                let method = request.method().to_owned();
                let path = request.path().to_owned();
                let headers = request.headers().clone();
                seen.lock().unwrap().push(Seen {
                    method: method.clone(),
                    path: path.clone(),
                    headers: headers.clone(),
                });
                let found = replies
                    .lock()
                    .unwrap()
                    .get(&(method.clone(), path.clone()))
                    .cloned()
                    .unwrap_or_else(|| reply(404, "text/plain", "not here"));
                let etag = found
                    .headers
                    .iter()
                    .find(|(name, _)| name.eq_ignore_ascii_case("etag"))
                    .map(|(_, value)| value.clone());
                let not_modified = method == "GET"
                    && etag.is_some()
                    && headers.get("if-none-match") == etag.as_ref();
                let (status, body) = if not_modified {
                    (304, String::new())
                } else {
                    (found.status, found.body.clone())
                };
                let hook = hooks
                    .lock()
                    .unwrap()
                    .get(&(method.clone(), path.clone()))
                    .cloned();
                if let Some(hook) = hook {
                    hook();
                }
                let mut answer = HttpReply::new(status, body);
                for (name, value) in &found.headers {
                    answer = answer.header(name.clone(), value.clone());
                }
                Some(answer)
            }
        });
        Source {
            url: server.url().trim_end_matches('/').to_owned(),
            replies,
            seen,
            hooks,
            _server: server,
        }
    }

    fn on(&self, method: &str, path: &str, reply: Reply) {
        self.replies
            .lock()
            .unwrap()
            .insert((method.into(), path.into()), reply);
    }

    /// Runs `hook` each time `method` on `path` arrives, before answering.
    fn during(&self, method: &str, path: &str, hook: impl Fn() + Send + Sync + 'static) {
        self.hooks
            .lock()
            .unwrap()
            .insert((method.into(), path.into()), Arc::new(hook));
    }

    fn url(&self, path: &str) -> String {
        format!("{}{path}", self.url)
    }

    fn seen(&self) -> Vec<Seen> {
        self.seen.lock().unwrap().clone()
    }
}

fn new_store() -> (tempfile::TempDir, Mutex<Store>) {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(&dir.path().join("tca.db")).unwrap();
    (dir, Mutex::new(store))
}

fn now() -> Timestamp {
    "2026-12-15T08:00:00Z".parse().unwrap()
}

fn calendar(lines: &str) -> String {
    format!("BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//tests//EN\r\n{lines}END:VCALENDAR\r\n")
}

fn event(uid: &str, summary: &str, start: &str) -> String {
    format!(
        "BEGIN:VEVENT\r\nUID:{uid}\r\nDTSTAMP:20261201T000000Z\r\nDTSTART:{start}\r\n\
         SUMMARY:{summary}\r\nEND:VEVENT\r\n"
    )
}

fn ics(body: &str) -> Reply {
    reply(200, "text/calendar; charset=utf-8", body)
}

fn ics_tagged(body: &str, etag: &str) -> Reply {
    let mut found = ics(body);
    found.headers.push(("ETag".into(), etag.into()));
    found
}

/// The titles of every Occurrence in Calendar `id` in the week of
/// 2026-12-14, sorted.
fn titles(store: &Mutex<Store>, id: CalendarId) -> Vec<String> {
    let view = contract::get_calendar_range(
        &store.lock().unwrap(),
        &CalendarRangeQuery {
            from_date: "2026-12-14".into(),
            to_date: "2026-12-27".into(),
            calendar_ids: vec![id.raw()],
            display_zone: "Europe/Berlin".into(),
        },
    )
    .unwrap();
    let mut found: Vec<String> = view.occurrences.into_iter().map(|o| o.title).collect();
    found.sort();
    found
}

fn listed(store: &Mutex<Store>, id: CalendarId) -> contract::CalendarView {
    contract::list_calendars(&store.lock().unwrap())
        .unwrap()
        .into_iter()
        .find(|calendar| calendar.id == id.raw())
        .unwrap()
}

const HOLIDAYS: &str = "X-WR-CALNAME:Holidays\r\n";

fn feed() -> String {
    calendar(&format!(
        "{HOLIDAYS}{}{}",
        event("a@feed", "Alpha", "20261215T100000Z"),
        event("b@feed", "Beta", "20261216T100000Z")
    ))
}

fn add_feed(source: &Source, store: &Mutex<Store>) -> CalendarId {
    source.on("GET", "/holidays.ics", ics_tagged(&feed(), "\"v1\""));
    Subscriptions::new()
        .add(store, &source.url("/holidays.ics"), None, now())
        .unwrap()
        .calendar
}

#[test]
fn a_preview_says_what_a_feed_is_and_saves_nothing() {
    let source = Source::start();
    let (_dir, store) = new_store();
    source.on("GET", "/holidays.ics", ics(&feed()));
    let preview = Subscriptions::new()
        .preview(&store, &source.url("/holidays.ics#top"))
        .unwrap();
    assert_eq!(preview.url, source.url("/holidays.ics"));
    assert_eq!(preview.kind.as_str(), "feed");
    assert_eq!(preview.name, "Holidays");
    assert_eq!(preview.events, Some(2));
    assert!(
        contract::list_calendars(&store.lock().unwrap())
            .unwrap()
            .is_empty()
    );
    let get = &source.seen()[0];
    assert_eq!(get.path, "/holidays.ics");
    assert!(get.headers["accept"].contains("text/calendar"));
    assert!(!get.headers.contains_key("authorization"));
}

#[test]
fn adding_a_feed_creates_a_read_only_calendar_without_an_account_and_lists_its_events() {
    let source = Source::start();
    let (_dir, store) = new_store();
    let id = add_feed(&source, &store);
    let view = listed(&store, id);
    assert_eq!(view.account_id, None);
    assert!(view.read_only);
    assert_eq!(view.name, "Holidays");
    let subscription = view.subscription.unwrap();
    assert_eq!(subscription.kind, SubscriptionKind::Feed);
    assert_eq!(subscription.url, source.url("/holidays.ics"));
    assert!(subscription.last_refresh.is_some());
    assert_eq!(subscription.last_error, None);
    assert_eq!(titles(&store, id), ["Alpha", "Beta"]);
    assert!(store.lock().unwrap().accounts().unwrap().is_empty());
}

#[test]
fn a_typed_name_overrides_the_published_one_and_a_refresh_never_clobbers_it() {
    let source = Source::start();
    let (_dir, store) = new_store();
    source.on("GET", "/holidays.ics", ics(&feed()));
    let subscriptions = Subscriptions::new();
    let added = subscriptions
        .add(
            &store,
            &source.url("/holidays.ics"),
            Some("  Days off "),
            now(),
        )
        .unwrap();
    assert_eq!(added.name, "Days off");
    let renamed = feed().replace("Holidays", "Feiertage");
    source.on("GET", "/holidays.ics", ics(&renamed));
    subscriptions
        .refresh(&store, added.calendar, now())
        .unwrap();
    let view = listed(&store, added.calendar);
    assert_eq!(view.name, "Days off");
    assert_eq!(view.server_name, "Feiertage");
}

#[test]
fn a_feed_without_a_name_is_named_by_its_host_and_last_segment() {
    let source = Source::start();
    let (_dir, store) = new_store();
    source.on(
        "GET",
        "/team/cal.ics",
        ics(&calendar(&event("x@feed", "X", "20261215T100000Z"))),
    );
    let added = Subscriptions::new()
        .add(&store, &source.url("/team/cal.ics"), None, now())
        .unwrap();
    assert_eq!(added.name, "127.0.0.1 cal.ics");
}

#[test]
fn a_series_an_override_an_all_day_event_a_reminder_and_a_foreign_zone_survive() {
    let source = Source::start();
    let (_dir, store) = new_store();
    let body = calendar(
        "BEGIN:VTIMEZONE\r\nTZID:Custom/Far\r\nBEGIN:STANDARD\r\nDTSTART:19700101T000000\r\n\
         TZOFFSETFROM:-0500\r\nTZOFFSETTO:-0500\r\nEND:STANDARD\r\nEND:VTIMEZONE\r\n\
         BEGIN:VEVENT\r\nUID:s@feed\r\nDTSTAMP:20261201T000000Z\r\n\
         DTSTART;TZID=Custom/Far:20261214T090000\r\nDTEND;TZID=Custom/Far:20261214T100000\r\n\
         RRULE:FREQ=DAILY;COUNT=3\r\nSUMMARY:Daily\r\n\
         BEGIN:VALARM\r\nACTION:DISPLAY\r\nTRIGGER:-PT15M\r\nDESCRIPTION:x\r\nEND:VALARM\r\n\
         END:VEVENT\r\n\
         BEGIN:VEVENT\r\nUID:s@feed\r\nDTSTAMP:20261201T000000Z\r\n\
         RECURRENCE-ID;TZID=Custom/Far:20261215T090000\r\n\
         DTSTART;TZID=Custom/Far:20261215T110000\r\nDTEND;TZID=Custom/Far:20261215T120000\r\n\
         SUMMARY:Moved\r\nEND:VEVENT\r\n\
         BEGIN:VEVENT\r\nUID:d@feed\r\nDTSTAMP:20261201T000000Z\r\n\
         DTSTART;VALUE=DATE:20261224\r\nDTEND;VALUE=DATE:20261225\r\nSUMMARY:Eve\r\n\
         END:VEVENT\r\n",
    );
    source.on("GET", "/c.ics", ics(&body));
    let id = Subscriptions::new()
        .add(&store, &source.url("/c.ics"), None, now())
        .unwrap()
        .calendar;
    assert_eq!(titles(&store, id), ["Daily", "Daily", "Eve", "Moved"]);
    let view = contract::get_calendar_range(
        &store.lock().unwrap(),
        &CalendarRangeQuery {
            from_date: "2026-12-14".into(),
            to_date: "2026-12-27".into(),
            calendar_ids: vec![id.raw()],
            display_zone: "UTC".into(),
        },
    )
    .unwrap();
    let first = view
        .occurrences
        .iter()
        .find(|one| one.title == "Daily")
        .unwrap();
    // 09:00 at -05:00 is 14:00Z.
    assert_eq!(
        serde_json::to_value(&first.start).unwrap()["instantUtc"],
        "2026-12-14T14:00:00Z"
    );
    let eve = view
        .occurrences
        .iter()
        .find(|one| one.title == "Eve")
        .unwrap();
    assert!(eve.all_day);
    assert_eq!(serde_json::to_value(&eve.start).unwrap(), "2026-12-24");
    let due = contract::get_due_reminders(
        &store.lock().unwrap(),
        "2026-12-14T13:00:00Z",
        "2026-12-14T14:00:00Z",
        "UTC",
    )
    .unwrap();
    assert_eq!(due.len(), 1);
    assert_eq!(due[0].title, "Daily");
}

#[test]
fn a_second_refresh_with_a_matching_etag_gets_a_304_and_changes_nothing() {
    let source = Source::start();
    let (_dir, store) = new_store();
    let id = add_feed(&source, &store);
    let refreshed = Subscriptions::new().refresh(&store, id, now()).unwrap();
    assert_eq!((refreshed.changed, refreshed.removed), (0, 0));
    let last = source.seen().last().cloned().unwrap();
    assert_eq!(last.headers["if-none-match"], "\"v1\"");
    assert_eq!(titles(&store, id), ["Alpha", "Beta"]);
}

#[test]
fn a_changed_feed_updates_one_uid_and_forgets_a_vanished_one() {
    let source = Source::start();
    let (_dir, store) = new_store();
    let id = add_feed(&source, &store);
    let changed = calendar(&format!(
        "{HOLIDAYS}{}",
        event("a@feed", "Alpha moved", "20261215T120000Z")
    ));
    source.on("GET", "/holidays.ics", ics_tagged(&changed, "\"v2\""));
    let refreshed = Subscriptions::new().refresh(&store, id, now()).unwrap();
    assert_eq!((refreshed.changed, refreshed.removed), (1, 1));
    assert_eq!(titles(&store, id), ["Alpha moved"]);
}

#[test]
fn a_failing_source_keeps_the_previous_events_and_records_an_error_naming_the_host() {
    let source = Source::start();
    let (_dir, store) = new_store();
    let id = add_feed(&source, &store);
    let subscriptions = Subscriptions::new();
    for broken in [
        reply(500, "text/plain", "oops"),
        reply(404, "text/plain", "gone"),
        reply(
            200,
            "text/html",
            "<!DOCTYPE html><html><body>Hi</body></html>",
        ),
    ] {
        source.on("GET", "/holidays.ics", broken);
        assert!(subscriptions.refresh(&store, id, now()).is_err());
        assert_eq!(titles(&store, id), ["Alpha", "Beta"]);
        let error = listed(&store, id).subscription.unwrap().last_error.unwrap();
        assert!(error.contains("127.0.0.1"), "{error}");
        assert!(!error.contains("holidays.ics"), "{error}");
    }
    // A good answer clears the error again.
    source.on("GET", "/holidays.ics", ics(&feed()));
    subscriptions.refresh(&store, id, now()).unwrap();
    assert_eq!(listed(&store, id).subscription.unwrap().last_error, None);
}

#[test]
fn a_cancel_message_does_not_empty_the_calendar() {
    let source = Source::start();
    let (_dir, store) = new_store();
    let id = add_feed(&source, &store);
    let cancel = calendar(&format!(
        "METHOD:CANCEL\r\n{}",
        event("a@feed", "Alpha", "20261215T100000Z")
    ));
    source.on("GET", "/holidays.ics", ics(&cancel));
    let err = Subscriptions::new().refresh(&store, id, now()).unwrap_err();
    assert!(matches!(err, SubscriptionError::Message { .. }));
    assert_eq!(titles(&store, id), ["Alpha", "Beta"]);
}

#[test]
fn an_unreadable_event_keeps_its_old_copy_while_another_updates() {
    let source = Source::start();
    let (_dir, store) = new_store();
    let id = add_feed(&source, &store);
    // Two Primaries under one UID can't be read; Beta changes.
    let partly = calendar(&format!(
        "{HOLIDAYS}{}{}{}",
        event("a@feed", "Alpha 1", "20261215T100000Z"),
        event("a@feed", "Alpha 2", "20261215T110000Z"),
        event("b@feed", "Beta changed", "20261216T100000Z")
    ));
    source.on("GET", "/holidays.ics", ics_tagged(&partly, "\"v2\""));
    let subscriptions = Subscriptions::new();
    subscriptions.refresh(&store, id, now()).unwrap();
    assert_eq!(titles(&store, id), ["Alpha", "Beta changed"]);
    // An unclean snapshot keeps no validators: the next refresh fetches the
    // whole feed again instead of a 304 that would freeze the old copy.
    subscriptions.refresh(&store, id, now()).unwrap();
    let last = source.seen().pop().unwrap();
    assert_eq!(last.headers.get("if-none-match"), None);
}

#[test]
fn the_same_url_is_refused_twice_whatever_its_spelling() {
    let source = Source::start();
    let (_dir, store) = new_store();
    add_feed(&source, &store);
    let subscriptions = Subscriptions::new();
    let again = source
        .url("/holidays.ics#again")
        .replace("http://", "HTTP://");
    assert!(matches!(
        subscriptions.add(&store, &again, None, now()),
        Err(SubscriptionError::AlreadySubscribed)
    ));
    assert_eq!(
        contract::list_calendars(&store.lock().unwrap())
            .unwrap()
            .len(),
        1
    );
}

#[test]
fn a_webcal_link_is_the_same_calendar_as_its_https_form() {
    let (_dir, store) = new_store();
    let subscriptions = Subscriptions::new();
    // Nothing answers at example.invalid; normalization happens first.
    store
        .lock()
        .unwrap()
        .add_subscription(
            "https://example.invalid/cal.ics",
            tca_core::store::SubscriptionKind::Feed,
            "Cal",
            None,
        )
        .unwrap();
    assert!(matches!(
        subscriptions.preview(&store, "webcal://example.invalid/cal.ics"),
        Err(SubscriptionError::AlreadySubscribed)
    ));
}

#[test]
fn remote_http_and_a_url_with_a_password_are_refused_before_any_request() {
    let (_dir, store) = new_store();
    let subscriptions = Subscriptions::new();
    let err = subscriptions
        .add(&store, "http://example.org/cal.ics", None, now())
        .unwrap_err();
    assert!(matches!(err, SubscriptionError::Insecure { .. }));
    let err = subscriptions
        .add(
            &store,
            "https://me:hunter2@example.org/cal.ics",
            None,
            now(),
        )
        .unwrap_err();
    assert!(matches!(err, SubscriptionError::CredentialsInUrl));
    assert!(!err.to_string().contains("hunter2"));
    assert!(
        contract::list_calendars(&store.lock().unwrap())
            .unwrap()
            .is_empty()
    );
}

#[test]
fn a_public_caldav_collection_that_refuses_a_plain_get_is_still_detected() {
    let source = Source::start();
    let (_dir, store) = new_store();
    let base = "/dav/public/team/";
    // Some servers forbid GET on a collection yet answer its PROPFIND.
    source.on("GET", base, reply(403, "text/plain", "forbidden"));
    source.on(
        "PROPFIND",
        base,
        reply(207, "application/xml", &collection("Team", "c1")),
    );
    let preview = Subscriptions::new()
        .preview(&store, &source.url(base))
        .unwrap();
    assert_eq!(preview.kind.as_str(), "caldav");
    assert_eq!(preview.name, "Team");
}

#[test]
fn a_source_that_wants_a_login_is_sent_to_account_setup() {
    let source = Source::start();
    let (_dir, store) = new_store();
    source.on("GET", "/private.ics", reply(401, "text/plain", "login"));
    let err = Subscriptions::new()
        .add(&store, &source.url("/private.ics"), None, now())
        .unwrap_err();
    assert!(matches!(err, SubscriptionError::NeedsLogin { .. }));
    assert!(err.to_string().contains("add it as an Account"));
    assert!(
        contract::list_calendars(&store.lock().unwrap())
            .unwrap()
            .is_empty()
    );
}

#[test]
fn a_url_that_is_neither_source_is_refused_with_no_row() {
    let source = Source::start();
    let (_dir, store) = new_store();
    source.on(
        "GET",
        "/page",
        reply(200, "text/html", "<!DOCTYPE html><html></html>"),
    );
    let err = Subscriptions::new()
        .add(&store, &source.url("/page"), None, now())
        .unwrap_err();
    assert!(matches!(err, SubscriptionError::NotACalendar { .. }));
    assert!(err.to_string().contains("an HTML page"), "{err}");
    assert!(
        contract::list_calendars(&store.lock().unwrap())
            .unwrap()
            .is_empty()
    );
}

const HOME: &str = r#"<?xml version="1.0"?>
<d:multistatus xmlns:d="DAV:"><d:response><d:href>/dav/home/</d:href><d:propstat><d:prop>
<d:resourcetype><d:collection/></d:resourcetype></d:prop><d:status>HTTP/1.1 200 OK</d:status>
</d:propstat></d:response></d:multistatus>"#;

#[test]
fn publisher_text_that_is_no_method_or_media_type_is_not_repeated_in_errors() {
    let source = Source::start();
    let (_dir, store) = new_store();
    let secret = "https://example.org/private-s3cret/basic.ics";
    source.on(
        "GET",
        "/message.ics",
        ics(&format!(
            "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//tca//tests//EN\r\n\
             METHOD:{secret}\r\nEND:VCALENDAR\r\n"
        )),
    );
    source.on("GET", "/odd", reply(200, secret, "not a calendar"));
    for path in ["/message.ics", "/odd"] {
        let err = Subscriptions::new()
            .add(&store, &source.url(path), None, now())
            .unwrap_err();
        assert!(!err.to_string().contains("s3cret"), "{err}");
    }
    // A real method and a real media type are still named.
    source.on(
        "GET",
        "/cancel.ics",
        ics(
            "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//tca//tests//EN\r\n\
             METHOD:CANCEL\r\nEND:VCALENDAR\r\n",
        ),
    );
    source.on("GET", "/json", reply(200, "application/json", "{}"));
    let cancel = Subscriptions::new()
        .add(&store, &source.url("/cancel.ics"), None, now())
        .unwrap_err();
    assert!(cancel.to_string().contains("CANCEL"), "{cancel}");
    let json = Subscriptions::new()
        .add(&store, &source.url("/json"), None, now())
        .unwrap_err();
    assert!(json.to_string().contains("application/json"), "{json}");
}

#[test]
fn a_caldav_home_is_refused_as_more_than_one_calendar() {
    let source = Source::start();
    let (_dir, store) = new_store();
    source.on(
        "PROPFIND",
        "/dav/home/",
        reply(207, "application/xml", HOME),
    );
    let err = Subscriptions::new()
        .add(&store, &source.url("/dav/home/"), None, now())
        .unwrap_err();
    assert!(matches!(err, SubscriptionError::NotOneCalendar { .. }));
    assert!(err.to_string().contains("name one calendar"));
}

const PLAIN_RESOURCE: &str = r#"<?xml version="1.0"?>
<d:multistatus xmlns:d="DAV:"><d:response><d:href>/notes.txt</d:href><d:propstat><d:prop>
<d:resourcetype/></d:prop><d:status>HTTP/1.1 200 OK</d:status>
</d:propstat></d:response></d:multistatus>"#;

#[test]
fn a_plain_webdav_file_is_not_a_calendar_rather_than_many() {
    let source = Source::start();
    let (_dir, store) = new_store();
    source.on("GET", "/notes.txt", reply(200, "text/plain", "hello"));
    source.on(
        "PROPFIND",
        "/notes.txt",
        reply(207, "application/xml", PLAIN_RESOURCE),
    );
    let err = Subscriptions::new()
        .add(&store, &source.url("/notes.txt"), None, now())
        .unwrap_err();
    assert!(
        matches!(err, SubscriptionError::NotACalendar { .. }),
        "{err}"
    );
}

fn collection(name: &str, ctag: &str) -> String {
    format!(
        r#"<?xml version="1.0"?>
<d:multistatus xmlns:d="DAV:" xmlns:c="urn:ietf:params:xml:ns:caldav" xmlns:cs="http://calendarserver.org/ns/">
<d:response><d:href>/dav/public/team/</d:href><d:propstat><d:prop>
<d:resourcetype><d:collection/><c:calendar/></d:resourcetype><d:displayname>{name}</d:displayname>
<cs:getctag>{ctag}</cs:getctag>
<d:current-user-privilege-set><d:privilege><d:all/></d:privilege></d:current-user-privilege-set>
</d:prop><d:status>HTTP/1.1 200 OK</d:status></d:propstat></d:response></d:multistatus>"#
    )
}

fn sync_report(token: &str, changed: &[(&str, &str)], deleted: &[&str]) -> String {
    let mut body = String::from(r#"<?xml version="1.0"?><d:multistatus xmlns:d="DAV:">"#);
    for (href, etag) in changed {
        body.push_str(&format!(
            "<d:response><d:href>{href}</d:href><d:propstat><d:prop><d:getetag>{etag}</d:getetag>\
             </d:prop><d:status>HTTP/1.1 200 OK</d:status></d:propstat></d:response>"
        ));
    }
    for href in deleted {
        body.push_str(&format!(
            "<d:response><d:href>{href}</d:href><d:status>HTTP/1.1 404 Not Found</d:status></d:response>"
        ));
    }
    body.push_str(&format!(
        "<d:sync-token>{token}</d:sync-token></d:multistatus>"
    ));
    body
}

#[test]
fn a_public_caldav_collection_is_detected_pulled_and_never_written() {
    let source = Source::start();
    let (_dir, store) = new_store();
    let base = "/dav/public/team/";
    source.on(
        "PROPFIND",
        base,
        reply(207, "application/xml", &collection("Team", "c1")),
    );
    source.on(
        "REPORT",
        base,
        reply(
            207,
            "application/xml",
            &sync_report(
                "t1",
                &[
                    ("/dav/public/team/a.ics", "\"a1\""),
                    ("/dav/public/team/b.ics", "\"b1\""),
                ],
                &[],
            ),
        ),
    );
    let one = |uid: &str, title: &str, start: &str| ics(&calendar(&event(uid, title, start)));
    source.on(
        "GET",
        "/dav/public/team/a.ics",
        one("a@dav", "Alpha", "20261215T100000Z"),
    );
    source.on(
        "GET",
        "/dav/public/team/b.ics",
        one("b@dav", "Beta", "20261216T100000Z"),
    );

    let subscriptions = Subscriptions::new();
    let preview = subscriptions.preview(&store, &source.url(base)).unwrap();
    assert_eq!(preview.kind.as_str(), "caldav");
    assert_eq!(preview.name, "Team");
    assert_eq!(preview.events, None);

    let added = subscriptions
        .add(&store, &source.url(base), None, now())
        .unwrap();
    let view = listed(&store, added.calendar);
    assert_eq!(view.account_id, None);
    assert!(view.read_only);
    assert_eq!(view.subscription.unwrap().kind, SubscriptionKind::CalDav);

    // The first refresh pulls both.
    subscriptions
        .refresh(&store, added.calendar, now())
        .unwrap();
    assert_eq!(titles(&store, added.calendar), ["Alpha", "Beta"]);

    // The server deletes Beta: the next sync-collection says so.
    source.on(
        "REPORT",
        base,
        reply(
            207,
            "application/xml",
            &sync_report("t2", &[], &["/dav/public/team/b.ics"]),
        ),
    );
    subscriptions
        .refresh(&store, added.calendar, now())
        .unwrap();
    assert_eq!(titles(&store, added.calendar), ["Alpha"]);

    for seen in source.seen() {
        assert!(
            !matches!(seen.method.as_str(), "PUT" | "POST" | "DELETE"),
            "{seen:?}"
        );
        assert!(!seen.headers.contains_key("authorization"), "{seen:?}");
    }
}

#[test]
fn a_collection_redirected_to_another_origin_is_listed_and_fetched_there() {
    let moved = Source::start();
    let source = Source::start();
    let base = "/dav/public/team/";
    let (_dir, store) = new_store();
    let to_moved = || Reply {
        status: 301,
        headers: vec![("Location".into(), moved.url(base))],
        body: String::new(),
    };
    source.on("PROPFIND", base, to_moved());
    source.on("REPORT", base, to_moved());
    // One answer serves the Depth-0 probe and the Depth-1 listing: the
    // collection first, then its one member.
    let listing = collection("Team", "c1").replace(
        "</d:multistatus>",
        "<d:response><d:href>/dav/public/team/a.ics</d:href><d:propstat><d:prop>\
         <d:getetag>\"a1\"</d:getetag></d:prop><d:status>HTTP/1.1 200 OK</d:status>\
         </d:propstat></d:response></d:multistatus>",
    );
    moved.on("PROPFIND", base, reply(207, "application/xml", &listing));
    moved.on(
        "REPORT",
        base,
        reply(405, "text/plain", "no sync-collection"),
    );
    moved.on(
        "GET",
        "/dav/public/team/a.ics",
        ics(&calendar(&event("a@dav", "Alpha", "20261215T100000Z"))),
    );
    let subscriptions = Subscriptions::new();
    let id = subscriptions
        .add(&store, &source.url(base), None, now())
        .unwrap()
        .calendar;
    subscriptions.refresh(&store, id, now()).unwrap();
    assert_eq!(titles(&store, id), ["Alpha"]);
}

#[test]
fn the_startup_refresh_lists_a_caldav_collection_even_when_its_ctag_is_unchanged() {
    let source = Source::start();
    let (_dir, store) = new_store();
    let base = "/dav/public/team/";
    source.on(
        "PROPFIND",
        base,
        reply(207, "application/xml", &collection("Team", "c1")),
    );
    source.on(
        "REPORT",
        base,
        reply(405, "text/plain", "no sync-collection"),
    );
    let subscriptions = Subscriptions::new();
    let id = subscriptions
        .add(&store, &source.url(base), None, now())
        .unwrap()
        .calendar;
    let listings = || {
        source
            .seen()
            .iter()
            .filter(|seen| seen.method == "PROPFIND")
            .filter(|seen| seen.headers.get("depth").map(String::as_str) == Some("1"))
            .count()
    };
    // The first pull lists everything; a plain refresh with the same ctag
    // then trusts it.
    subscriptions.refresh(&store, id, now()).unwrap();
    let after_first = listings();
    subscriptions.refresh(&store, id, now()).unwrap();
    assert_eq!(listings(), after_first);
    // App start reconciles whatever the ctag says (ADR 0004).
    subscriptions.refresh_with(&store, id, now(), true).unwrap();
    assert_eq!(listings(), after_first + 1);
}

#[test]
fn a_gone_caldav_collection_keeps_its_events_and_records_the_error() {
    let source = Source::start();
    let (_dir, store) = new_store();
    let base = "/dav/public/team/";
    source.on(
        "PROPFIND",
        base,
        reply(207, "application/xml", &collection("Team", "c1")),
    );
    source.on(
        "REPORT",
        base,
        reply(
            207,
            "application/xml",
            &sync_report("t1", &[("/dav/public/team/a.ics", "\"a1\"")], &[]),
        ),
    );
    source.on(
        "GET",
        "/dav/public/team/a.ics",
        ics(&calendar(&event("a@dav", "Alpha", "20261215T100000Z"))),
    );
    let subscriptions = Subscriptions::new();
    let id = subscriptions
        .add(&store, &source.url(base), None, now())
        .unwrap()
        .calendar;
    subscriptions.refresh(&store, id, now()).unwrap();
    source.on("PROPFIND", base, reply(404, "text/plain", "gone"));
    assert!(subscriptions.refresh(&store, id, now()).is_err());
    assert_eq!(titles(&store, id), ["Alpha"]);
    let view = listed(&store, id);
    assert!(view.subscription.unwrap().last_error.is_some());
    assert!(!view.gone);
}

/// Subscribes to a public CalDAV collection that answered its first probe.
fn add_collection(source: &Source, store: &Mutex<Store>, base: &str) -> CalendarId {
    source.on(
        "PROPFIND",
        base,
        reply(207, "application/xml", &collection("Team", "c1")),
    );
    Subscriptions::new()
        .add(store, &source.url(base), None, now())
        .unwrap()
        .calendar
}

#[test]
fn a_collection_that_cannot_be_listed_says_why() {
    let elsewhere = Reply {
        headers: vec![("Location".into(), "http://calendar.example.org/".into())],
        ..reply(302, "text/plain", "")
    };
    let foreign = sync_report("t1", &[("http://[broken/a.ics", "\"a1\"")], &[]);
    let cases = [
        (
            reply(401, "text/plain", "log in"),
            "this calendar on 127.0.0.1 needs a login; add it as an Account",
        ),
        (
            reply(404, "text/plain", "gone"),
            "127.0.0.1 could not be refreshed: the calendar is no longer there (404)",
        ),
        (
            elsewhere,
            "127.0.0.1 could not be refreshed: it redirected somewhere tca does not follow",
        ),
        (
            reply(503, "text/plain", "busy"),
            "127.0.0.1 could not be refreshed: the server failed: \
             the server answered 503 Service Unavailable",
        ),
        (
            reply(207, "application/xml", &foreign),
            "127.0.0.1 could not be refreshed: it listed an Event tca can't resolve",
        ),
    ];
    for (answer, expected) in cases {
        let source = Source::start();
        let (_dir, store) = new_store();
        let base = "/dav/public/team/";
        let id = add_collection(&source, &store, base);
        source.on("REPORT", base, answer);

        assert!(Subscriptions::new().refresh(&store, id, now()).is_err());
        let shown = listed(&store, id).subscription.unwrap().last_error;
        assert_eq!(shown.as_deref(), Some(expected));
    }
}

/// A refresh runs in the background, so its record is all a bug report has
/// of a failure: the kind tells failures apart without naming the source.
#[test]
fn a_failed_refresh_is_logged_by_kind_without_its_source() {
    let source = Source::start();
    let (_dir, store) = new_store();
    let id = add_feed(&source, &store);
    let subscriptions = Subscriptions::new();
    let cancelled = calendar(&format!(
        "METHOD:CANCEL\r\n{}",
        event("a@feed", "Alpha", "20261215T100000Z")
    ));
    let logged = |calendar| {
        let err = subscriptions.refresh(&store, calendar, now()).unwrap_err();
        Record::new(Level::Warn, Category::Sync, Operation::SYNC_PULL)
            .with_error(&err)
            .fields
    };
    for (answer, kind) in [
        (reply(401, "text/plain", "log in"), "needs_login"),
        (reply(500, "text/plain", "broken"), "unreachable"),
        (reply(200, "text/html", "<html></html>"), "not_a_calendar"),
        (ics(&cancelled), "message"),
    ] {
        source.on("GET", "/holidays.ics", answer);
        assert_eq!(logged(id), [Field::Kind(kind)]);
    }
    subscriptions.remove(&store, id).unwrap();
    assert_eq!(logged(id), [Field::Kind("unknown_subscription")]);
}

#[test]
fn a_public_caldav_collection_that_starts_refusing_asks_for_a_login() {
    let source = Source::start();
    let (_dir, store) = new_store();
    let base = "/dav/public/team/";
    source.on(
        "PROPFIND",
        base,
        reply(207, "application/xml", &collection("Team", "c1")),
    );
    let subscriptions = Subscriptions::new();
    let id = subscriptions
        .add(&store, &source.url(base), None, now())
        .unwrap()
        .calendar;
    source.on("PROPFIND", base, reply(403, "text/plain", "forbidden"));
    let err = subscriptions.refresh(&store, id, now()).unwrap_err();
    assert!(matches!(err, SubscriptionError::NeedsLogin { .. }), "{err}");
}

#[test]
fn removing_a_subscription_removes_its_calendar_and_events() {
    let source = Source::start();
    let (_dir, store) = new_store();
    let id = add_feed(&source, &store);
    let subscriptions = Subscriptions::new();
    subscriptions.remove(&store, id).unwrap();
    assert!(
        contract::list_calendars(&store.lock().unwrap())
            .unwrap()
            .is_empty()
    );
    assert!(titles(&store, id).is_empty());
    assert!(matches!(
        subscriptions.remove(&store, id),
        Err(SubscriptionError::UnknownSubscription)
    ));
}

#[test]
fn a_disabled_subscription_is_not_refreshed() {
    let source = Source::start();
    let (_dir, store) = new_store();
    let id = add_feed(&source, &store);
    contract::set_calendar_disabled(&store.lock().unwrap(), id.raw(), true).unwrap();
    let before = source.seen().len();
    Subscriptions::new().refresh(&store, id, now()).unwrap();
    assert_eq!(source.seen().len(), before);
}

#[test]
fn a_snapshot_that_lands_after_the_subscription_was_disabled_changes_nothing() {
    let source = Source::start();
    let (_dir, store) = new_store();
    let id = add_feed(&source, &store);
    let before = titles(&store, id);
    assert!(!before.is_empty());
    // A refresh already in flight when the user disabled the Subscription:
    // its clean, empty snapshot must not empty the dormant Calendar.
    contract::set_calendar_disabled(&store.lock().unwrap(), id.raw(), true).unwrap();
    let applied = store
        .lock()
        .unwrap()
        .apply_feed_snapshot(id, &[], true, &FeedValidators::default(), None)
        .unwrap();
    assert_eq!(applied, (0, 0));
    contract::set_calendar_disabled(&store.lock().unwrap(), id.raw(), false).unwrap();
    assert_eq!(titles(&store, id), before);
}

/// Disables the Calendar, as the user would while a refresh waits.
fn disable_when_asked(
    store: &Arc<Mutex<Store>>,
    id: CalendarId,
) -> impl Fn() + Send + Sync + use<> {
    let store = Arc::clone(store);
    move || contract::set_calendar_disabled(&store.lock().unwrap(), id.raw(), true).unwrap()
}

#[test]
fn a_feed_disabled_while_it_answers_keeps_its_events_name_and_status() {
    let source = Source::start();
    let (_dir, store) = new_store();
    let store = Arc::new(store);
    let id = add_feed(&source, &store);
    let before = listed(&store, id);
    source.on(
        "GET",
        "/holidays.ics",
        ics(&calendar("X-WR-CALNAME:Renamed\r\n")),
    );
    source.during("GET", "/holidays.ics", disable_when_asked(&store, id));
    let later: Timestamp = "2026-12-16T08:00:00Z".parse().unwrap();
    Subscriptions::new().refresh(&store, id, later).unwrap();
    contract::set_calendar_disabled(&store.lock().unwrap(), id.raw(), false).unwrap();
    let after = listed(&store, id);
    assert_eq!(titles(&store, id), ["Alpha", "Beta"]);
    assert_eq!(after.name, before.name);
    assert_eq!(
        after.subscription.unwrap().last_refresh,
        before.subscription.unwrap().last_refresh
    );
}

#[test]
fn a_caldav_collection_disabled_during_its_probe_is_not_pulled() {
    let source = Source::start();
    let (_dir, store) = new_store();
    let store = Arc::new(store);
    let base = "/dav/public/team/";
    source.on(
        "PROPFIND",
        base,
        reply(207, "application/xml", &collection("Team", "c1")),
    );
    let id = Subscriptions::new()
        .add(&store, &source.url(base), None, now())
        .unwrap()
        .calendar;
    source.during("PROPFIND", base, disable_when_asked(&store, id));
    Subscriptions::new().refresh(&store, id, now()).unwrap();
    assert!(source.seen().iter().all(|seen| seen.method != "REPORT"));
    contract::set_calendar_disabled(&store.lock().unwrap(), id.raw(), false).unwrap();
    assert_eq!(listed(&store, id).subscription.unwrap().last_refresh, None);
}

#[test]
fn a_caldav_collection_disabled_while_its_name_is_asked_keeps_its_name() {
    let source = Source::start();
    let (_dir, store) = new_store();
    let store = Arc::new(store);
    let base = "/dav/public/team/";
    source.on(
        "PROPFIND",
        base,
        reply(207, "application/xml", &collection("Team", "c1")),
    );
    let id = Subscriptions::new()
        .add(&store, &source.url(base), None, now())
        .unwrap()
        .calendar;
    source.on(
        "PROPFIND",
        base,
        reply(207, "application/xml", &collection("Renamed", "c2")),
    );
    // The first PROPFIND is the probe; the second asks for the name.
    let disable = disable_when_asked(&store, id);
    let asked = AtomicUsize::new(0);
    source.during("PROPFIND", base, move || {
        if asked.fetch_add(1, Ordering::SeqCst) == 1 {
            disable();
        }
    });
    Subscriptions::new().refresh(&store, id, now()).unwrap();
    contract::set_calendar_disabled(&store.lock().unwrap(), id.raw(), false).unwrap();
    assert_eq!(listed(&store, id).name, "Team");
}

#[test]
fn a_caldav_collection_disabled_while_it_is_pulled_stores_nothing_more() {
    let source = Source::start();
    let (_dir, store) = new_store();
    let store = Arc::new(store);
    let base = "/dav/public/team/";
    source.on(
        "PROPFIND",
        base,
        reply(207, "application/xml", &collection("Team", "c1")),
    );
    source.on(
        "REPORT",
        base,
        reply(
            207,
            "application/xml",
            &sync_report("t1", &[("/dav/public/team/a.ics", "\"a1\"")], &[]),
        ),
    );
    source.on(
        "GET",
        "/dav/public/team/a.ics",
        ics(&calendar(&event("a@dav", "Alpha", "20261215T100000Z"))),
    );
    let id = Subscriptions::new()
        .add(&store, &source.url(base), None, now())
        .unwrap()
        .calendar;
    // Disabled after the probe's re-check, while the Event is fetched.
    source.during(
        "GET",
        "/dav/public/team/a.ics",
        disable_when_asked(&store, id),
    );
    Subscriptions::new().refresh(&store, id, now()).unwrap();
    contract::set_calendar_disabled(&store.lock().unwrap(), id.raw(), false).unwrap();
    assert!(titles(&store, id).is_empty());
    assert_eq!(
        store.lock().unwrap().sync_state(id).unwrap().sync_token,
        None
    );
    assert_eq!(listed(&store, id).subscription.unwrap().last_refresh, None);
}

#[test]
fn broken_xml_from_a_caldav_collection_is_not_quoted_in_its_error() {
    let source = Source::start();
    let (_dir, store) = new_store();
    let store = Arc::new(store);
    let base = "/dav/public/team/";
    source.on(
        "PROPFIND",
        base,
        reply(207, "application/xml", &collection("Team", "c1")),
    );
    let id = Subscriptions::new()
        .add(&store, &source.url(base), None, now())
        .unwrap()
        .calendar;
    source.on(
        "PROPFIND",
        base,
        reply(207, "application/xml", "<secret-capability-1234:prop/>"),
    );
    let _ = Subscriptions::new().refresh(&store, id, now());
    let error = listed(&store, id).subscription.unwrap().last_error.unwrap();
    assert!(error.contains("broken XML"), "{error}");
    assert!(!error.contains("secret-capability"), "{error}");
}

#[test]
fn every_mutation_and_the_default_calendar_refuse_a_subscription() {
    let source = Source::start();
    let (_dir, store) = new_store();
    let id = add_feed(&source, &store);
    let mut guard = store.lock().unwrap();
    let read_only = |err: contract::ApiError| assert_eq!(err.kind, ErrorKind::ReadOnly, "{err}");

    let new: contract::NewEvent = serde_json::from_value(json!({
        "calendarId": id.raw(), "title": "Mine",
        "start": "2026-12-15T10:00", "end": "2026-12-15T11:00"
    }))
    .unwrap();
    read_only(contract::create_event(&mut guard, &new, "UTC").unwrap_err());

    let occurrence = OccurrenceId {
        calendar_id: id.raw(),
        uid: "a@feed".into(),
        recurrence_id: None,
    };
    let fields: contract::EventFields = serde_json::from_value(json!({
        "title": "Renamed", "location": null, "description": null,
        "categories": null, "class": null, "start": null, "end": null
    }))
    .unwrap();
    read_only(
        contract::update_event(&mut guard, &occurrence, &fields, Scope::All, "UTC").unwrap_err(),
    );
    read_only(contract::delete_event(&mut guard, &occurrence, Scope::All, "UTC").unwrap_err());
    read_only(
        contract::import_ics(
            &mut guard,
            id.raw(),
            calendar(&event("n@x", "N", "20261215T100000Z")).as_bytes(),
            "UTC",
        )
        .unwrap_err(),
    );
    read_only(contract::set_calendar_default(&guard, id.raw()).unwrap_err());
    read_only(contract::set_calendar_default_reminder(&guard, id.raw(), Some(15)).unwrap_err());
    // Local display preferences stay allowed.
    contract::set_calendar_color(&guard, id.raw(), "#123456").unwrap();
    contract::set_calendar_hidden(&guard, id.raw(), true).unwrap();
    contract::set_calendar_display_name(&guard, id.raw(), "Mine").unwrap();
    assert!(guard.pending_changes().unwrap().is_empty());
}
