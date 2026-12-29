// Copyright 2026 hrzlgnm
// SPDX-License-Identifier: MIT

//! Connecting the Clockodo Time tracker (decision #26) against a fake
//! Clockodo on this machine, with an in-memory keyring.

mod support;

use std::sync::{Arc, Mutex};

use support::http::{Http, RawRequests, Reply};

use keyring_core::{CredentialStore, mock};
use tca_core::logging::{self, Field, Level, Operation, Record};
use tca_core::mutex::lock;
use tca_core::store::Store;
use tca_core::tracking::clockodo::{TimeTracker, TrackerError};
use url::Url;

const ME: &str = r#"{"data":{"id":42,"name":"Ada Lovelace","email":"ada@example.org"}}"#;

/// Answers each request in turn with `(status, body)`, handing the raw
/// requests back.
fn fake_clockodo(replies: Vec<(&'static str, &'static str)>) -> (Url, RawRequests) {
    fake_clockodo_with_absences(replies, ("200 OK", EMPTY_ABSENCES))
}

/// As [`fake_clockodo`], with the answer Absence reads get: none, unless a
/// test scripts a refusal.
fn fake_clockodo_with_absences(
    replies: Vec<(&'static str, &'static str)>,
    absence_reply: (&'static str, &'static str),
) -> (Url, RawRequests) {
    fake_clockodo_answering(replies, absence_reply, |_| {
        ("200 OK", EMPTY_NONBUSINESS_DAYS)
    })
}

/// As [`fake_clockodo_with_absences`], with the answer each nonbusiness-day
/// read gets for its request line.
fn fake_clockodo_answering(
    replies: Vec<(&'static str, &'static str)>,
    absence_reply: (&'static str, &'static str),
    nonbusiness_reply: impl Fn(&str) -> (&'static str, &'static str) + Send + Sync + 'static,
) -> (Url, RawRequests) {
    fake_clockodo_with_targets(replies, absence_reply, nonbusiness_reply, |_| {
        ("200 OK", EMPTY_TARGET_HOURS)
    })
}

/// As [`fake_clockodo_answering`], with the answer each target-hours read
/// gets for its request line.
fn fake_clockodo_with_targets(
    replies: Vec<(&'static str, &'static str)>,
    absence_reply: (&'static str, &'static str),
    nonbusiness_reply: impl Fn(&str) -> (&'static str, &'static str) + Send + Sync + 'static,
    targets_reply: impl Fn(&str) -> (&'static str, &'static str) + Send + Sync + 'static,
) -> (Url, RawRequests) {
    let replies = Mutex::new(replies.into_iter());
    let server = Http::serve_with(move |exchange| {
        let request = exchange.request().raw().to_owned();
        // A refresh also reads the user's Absences (#128), Nonbusiness days
        // (#600) and Target hours (#601): answer those without spending a queued reply, so the Time-entry scripts stay
        // unchanged. Any other request with no reply left closes the
        // connection: the test fails fast instead of hanging.
        let (status, body) = if request.contains("/v4/absences") {
            absence_reply
        } else if request.contains("/v2/usersNonbusinessDays") {
            nonbusiness_reply(request.lines().next().unwrap_or_default())
        } else if request.contains("/api/targethours") {
            targets_reply(request.lines().next().unwrap_or_default())
        } else {
            replies.lock().unwrap().next()?
        };
        let status = status.split_whitespace().next().unwrap().parse().unwrap();
        Some(Reply::new(status, body).header("Content-Type", "application/json"))
    });
    let base = Url::parse(&format!("{}api/", server.url())).unwrap();
    (base, server.raw_requests())
}

/// tca's configured application identifier (`tauri.conf.json`).
const APP_ID: &str = "com.github.hrzlgnm.tca";

fn setup(
    base: Url,
) -> (
    TimeTracker,
    Arc<CredentialStore>,
    tempfile::TempDir,
    Mutex<Store>,
) {
    let keyring: Arc<CredentialStore> = mock::Store::new().unwrap();
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(&dir.path().join("tca.db")).unwrap();
    let tracker = TimeTracker::new(Some(Arc::clone(&keyring)), base, APP_ID);
    (tracker, keyring, dir, Mutex::new(store))
}

/// Secrets are filed under the effective app identifier: a key stored for
/// the development identifier is invisible to the release identifier.
#[test]
fn api_keys_are_read_only_from_the_trackers_own_app_identifier() {
    const DEV_ID: &str = "com.github.hrzlgnm.tca.dev";
    let keyring: Arc<CredentialStore> = mock::Store::new().unwrap();
    keyring
        .build(DEV_ID, "clockodo:ada@example.org", None)
        .unwrap()
        .set_password("dev-key")
        .unwrap();
    let base = Url::parse("http://127.0.0.1:9/api/").unwrap();

    let dev = TimeTracker::new(Some(Arc::clone(&keyring)), base.clone(), DEV_ID);
    assert_eq!(
        dev.api_key("ada@example.org").unwrap().as_deref(),
        Some("dev-key")
    );

    let release = TimeTracker::new(Some(Arc::clone(&keyring)), base, APP_ID);
    assert_eq!(release.api_key("ada@example.org").unwrap(), None);
}

/// A tracker configured with the development identifier sends it, not the
/// release identifier, in the Clockodo identification header.
#[test]
fn the_development_identifier_is_sent_to_clockodo_verbatim() {
    const DEV_ID: &str = "com.github.hrzlgnm.tca.dev";
    let (base, requests) = fake_clockodo(vec![("200 OK", ME)]);
    let keyring: Arc<CredentialStore> = mock::Store::new().unwrap();
    let dir = tempfile::tempdir().unwrap();
    let store = Mutex::new(Store::open(&dir.path().join("tca.db")).unwrap());
    let tracker = TimeTracker::new(Some(keyring), base, DEV_ID);
    tracker
        .connect(&store, "ada@example.org", "secret-key")
        .unwrap();

    let request = requests.recv().to_lowercase();
    assert!(
        request.contains(
            "x-clockodo-external-application: com.github.hrzlgnm.tca.dev;ada@example.org"
        )
    );
}

#[test]
fn connecting_checks_the_key_with_clockodo_and_keeps_it_in_the_keyring_only() {
    let (base, requests) = fake_clockodo(vec![("200 OK", ME)]);
    let (tracker, _keyring, _dir, store) = setup(base);

    let connected = tracker
        .connect(&store, " ada@example.org ", "secret-key")
        .unwrap();
    assert_eq!(connected.email, "ada@example.org");
    assert_eq!(connected.user_id, 42);
    assert_eq!(connected.user_name, "Ada Lovelace");
    assert!(!connected.needs_login);

    let request = requests.recv().to_lowercase();
    assert!(request.starts_with("get /api/v4/users/me "), "{request}");
    assert!(request.contains("x-clockodoapiuser: ada@example.org"));
    assert!(request.contains("x-clockodoapikey: secret-key"));
    // The application's identifier, then the trimmed login email.
    assert!(
        request.contains("x-clockodo-external-application: com.github.hrzlgnm.tca;ada@example.org")
    );

    assert_eq!(tracker.status(&store).unwrap(), Some(connected));
    assert_eq!(
        tracker.api_key("ada@example.org").unwrap().as_deref(),
        Some("secret-key")
    );
}

#[test]
fn a_refused_key_saves_nothing() {
    let (base, _requests) = fake_clockodo(vec![("401 Unauthorized", "{}")]);
    let (tracker, _keyring, _dir, store) = setup(base);

    assert!(matches!(
        tracker.connect(&store, "ada@example.org", "wrong"),
        Err(TrackerError::WrongLogin)
    ));
    assert_eq!(tracker.status(&store).unwrap(), None);
    assert_eq!(tracker.api_key("ada@example.org").unwrap(), None);
}

#[test]
fn an_address_without_an_at_is_refused_before_asking_clockodo() {
    let (tracker, _keyring, _dir, store) = setup(Url::parse("http://127.0.0.1:9/api/").unwrap());
    assert!(matches!(
        tracker.connect(&store, "ada", "key"),
        Err(TrackerError::InvalidEmail)
    ));
}

#[test]
fn a_tracker_needs_login_once_marked_or_once_its_key_is_gone_until_connected_again() {
    let (base, _requests) = fake_clockodo(vec![("200 OK", ME), ("200 OK", ME)]);
    let (tracker, keyring, _dir, store) = setup(base);
    tracker.connect(&store, "ada@example.org", "old").unwrap();

    lock(&store).set_time_tracker_needs_login(true).unwrap();
    assert!(tracker.status(&store).unwrap().unwrap().needs_login);
    tracker.connect(&store, "ada@example.org", "new").unwrap();
    assert!(!tracker.status(&store).unwrap().unwrap().needs_login);
    assert_eq!(
        tracker.api_key("ada@example.org").unwrap().as_deref(),
        Some("new")
    );

    keyring
        .build(APP_ID, "clockodo:ada@example.org", None)
        .unwrap()
        .delete_credential()
        .unwrap();
    assert!(tracker.status(&store).unwrap().unwrap().needs_login);
}

#[test]
fn connecting_another_login_replaces_the_first_and_its_key() {
    let (base, _requests) = fake_clockodo(vec![("200 OK", ME), ("200 OK", ME)]);
    let (tracker, _keyring, _dir, store) = setup(base);
    tracker.connect(&store, "ada@example.org", "one").unwrap();
    tracker.connect(&store, "ada@work.example", "two").unwrap();

    assert_eq!(
        tracker.status(&store).unwrap().unwrap().email,
        "ada@work.example"
    );
    assert_eq!(tracker.api_key("ada@example.org").unwrap(), None);
}

#[test]
fn disconnecting_removes_the_tracker_and_its_key() {
    let (base, _requests) = fake_clockodo(vec![("200 OK", ME)]);
    let (tracker, _keyring, _dir, store) = setup(base);
    tracker.connect(&store, "ada@example.org", "key").unwrap();

    tracker.disconnect(&store).unwrap();
    assert_eq!(tracker.status(&store).unwrap(), None);
    assert_eq!(tracker.api_key("ada@example.org").unwrap(), None);
    // Nothing connected: disconnecting again is no error.
    tracker.disconnect(&store).unwrap();
}

#[test]
fn without_a_keyring_nothing_connects() {
    let dir = tempfile::tempdir().unwrap();
    let store = Mutex::new(Store::open(&dir.path().join("tca.db")).unwrap());
    let tracker = TimeTracker::new(None, Url::parse("http://127.0.0.1:9/api/").unwrap(), APP_ID);
    assert!(matches!(
        tracker.connect(&store, "ada@example.org", "key"),
        Err(TrackerError::NoKeyring)
    ));
}

// ── The Time-entry lane (#43) ────────────────────────────────────────────

use jiff::Timestamp;
use tca_core::tracking::clockodo::Refresh;
use tca_core::tracking::store::{
    StoredAbsence, StoredNonbusinessDay, StoredTargetHours, TargetSchedule,
};
use tca_core::tracking::views::{self, TimeTrackingRangeQuery};

const PAGE_1: &str = r#"{"paging":{"items_per_page":2,"current_page":1,"count_pages":2,"count_items":3},
 "entries":[
  {"id":1,"type":1,"time_since":"2026-12-14T08:00:00Z","time_until":"2026-12-14T09:30:00Z","duration":5400,
   "customers_name":"Acme","projects_name":"Website","services_name":"Design","text":"Mockups","billable":1},
  {"id":2,"type":2,"time_since":"2026-12-14T10:00:00Z","time_until":null,"duration":null,
   "customers_name":"Acme","projects_name":null,"services_name":"Licence","text":null,"billable":1}
 ]}"#;
const PAGE_2: &str = r#"{"paging":{"items_per_page":2,"current_page":2,"count_pages":2,"count_items":3},
 "entries":[
  {"id":3,"type":1,"time_since":"2026-12-15T23:00:00Z","time_until":"2026-12-16T01:00:00Z","duration":7200,
   "customers_name":"Acme","projects_name":null,"services_name":"Support","text":null,"billable":0}
 ]}"#;
const EMPTY: &str = r#"{"paging":{"items_per_page":1000,"current_page":1,"count_pages":1,"count_items":0},"entries":[]}"#;
const EMPTY_ABSENCES: &str = r#"{"data":[]}"#;
const EMPTY_TARGET_HOURS: &str = r#"{"targethours":[]}"#;
const EMPTY_NONBUSINESS_DAYS: &str = r#"{"paging":{"items_per_page":100,"current_page":1,"count_pages":1,"count_items":0},"data":[]}"#;
const EMPTY_CUSTOMERS: &str = r#"{"paging":{"items_per_page":1000,"current_page":1,"count_pages":1,"count_items":0},"data":[]}"#;
const COLORED_ENTRY: &str = r#"{"paging":{"items_per_page":1000,"current_page":1,"count_pages":1,"count_items":1},
 "entries":[
  {"id":11,"type":1,"time_since":"2026-12-14T08:00:00Z","time_until":"2026-12-14T09:00:00Z","duration":3600,
   "customers_name":"Acme","customers_id":1,"projects_name":"Website","projects_id":10,
   "services_name":"Design","services_id":5,"text":"Mockups","billable":1}
 ]}"#;
const COLORED_CUSTOMERS: &str = r#"{"paging":{"items_per_page":1000,"current_page":1,"count_pages":1,"count_items":1},
 "data":[{"id":1,"name":"Acme","active":true,"color":3}]}"#;
const RENAMED_CUSTOMER_COLOR: &str = r#"{"paging":{"items_per_page":1000,"current_page":1,"count_pages":1,"count_items":1},
 "data":[{"id":1,"name":"Acme renamed","active":false,"color":4}]}"#;
const UPDATED_CUSTOMER_COLOR: &str = r#"{"paging":{"items_per_page":1000,"current_page":1,"count_pages":1,"count_items":1},
 "data":[{"id":1,"name":"Acme renamed","active":false,"color":5}]}"#;
const NO_COLOR_CUSTOMER: &str = r#"{"paging":{"items_per_page":1000,"current_page":1,"count_pages":1,"count_items":1},
 "data":[{"id":1,"name":"Acme","active":false},{"id":2,"name":"Globex","active":false,"color":0}]}"#;
const REVISED_ENTRY: &str = r#"{"paging":{"items_per_page":1000,"current_page":1,"count_pages":1,"count_items":1},
 "entries":[
  {"id":11,"type":1,"time_since":"2026-12-14T08:00:00Z","time_until":"2026-12-14T09:00:00Z","duration":3600,
   "customers_name":"Acme","customers_id":1,"projects_name":"Website","projects_id":10,
   "services_name":"Design","services_id":5,"text":"Revised","billable":1}
 ]}"#;

fn connected(
    replies: Vec<(&'static str, &'static str)>,
) -> (TimeTracker, tempfile::TempDir, Mutex<Store>, RawRequests) {
    connected_with(ME, replies)
}

/// As [`connected`], with the answer the connect itself gets: a login whose
/// stored edit lock is already set, say.
fn connected_with(
    me: &'static str,
    replies: Vec<(&'static str, &'static str)>,
) -> (TimeTracker, tempfile::TempDir, Mutex<Store>, RawRequests) {
    let mut all = vec![("200 OK", me)];
    all.extend(replies);
    let (base, requests) = fake_clockodo(all);
    let (tracker, _keyring, dir, store) = setup(base);
    tracker
        .connect(&store, "ada@example.org", "secret-key")
        .unwrap();
    requests.recv();
    (tracker, dir, store, requests)
}

fn at(text: &str) -> Timestamp {
    text.parse().unwrap()
}

fn week(zone: &str) -> TimeTrackingRangeQuery {
    TimeTrackingRangeQuery {
        from_date: "2026-12-14".into(),
        to_date: "2026-12-15".into(),
        display_zone: zone.into(),
    }
}

#[test]
fn a_refresh_reads_every_page_of_the_users_time_entries_over_a_widened_window() {
    let (tracker, _dir, store, requests) = connected(vec![
        ("200 OK", PAGE_1),
        ("200 OK", PAGE_2),
        ("200 OK", EMPTY_CUSTOMERS),
    ]);

    let refreshed = tracker
        .refresh(
            &store,
            at("2026-12-14T00:00:00Z"),
            at("2026-12-16T00:00:00Z"),
        )
        .unwrap();
    assert_eq!(refreshed, Refresh::Changed);

    let first = requests.recv();
    let line = first
        .lines()
        .next()
        .unwrap()
        .replace("%5B", "[")
        .replace("%5D", "]")
        .replace("%3A", ":");
    assert!(line.starts_with("GET /api/v2/entries?"), "{line}");
    for part in [
        "time_since=2026-12-13T00:00:00Z",
        "time_until=2026-12-17T00:00:00Z",
        "filter[users_id]=42",
        "enhanced_list=1",
        "items_per_page=1000",
        "page=1",
    ] {
        assert!(line.contains(part), "{part} in {line}");
    }
    assert!(requests.recv().lines().next().unwrap().contains("page=2"));

    let range = views::get_time_tracking_range(&lock(&store), &week("UTC")).unwrap();
    let entries = serde_json::to_value(range.time_entries).unwrap();
    assert_eq!(
        entries,
        serde_json::json!([
            {"id": 1, "start": "2026-12-14T08:00:00Z", "end": "2026-12-14T09:30:00Z",
             "customer": "Acme", "project": "Website", "service": "Design",
             "text": "Mockups", "billable": true, "clipped": false,
             "customerId": null, "projectId": null, "subprojectId": null, "serviceId": null},
            // Clipped to the range's end, the lump sum left out.
            {"id": 3, "start": "2026-12-15T23:00:00Z", "end": "2026-12-16T00:00:00Z",
             "customer": "Acme", "project": null, "service": "Support",
             "text": null, "billable": false, "clipped": true,
             "customerId": null, "projectId": null, "subprojectId": null, "serviceId": null}
        ])
    );
}

#[test]
fn a_refresh_returns_the_customer_id_and_clockodo_color_on_each_time_entry() {
    let (tracker, _dir, store, requests) = connected(vec![
        ("200 OK", COLORED_ENTRY),
        ("200 OK", COLORED_CUSTOMERS),
    ]);

    tracker
        .refresh(
            &store,
            at("2026-12-14T00:00:00Z"),
            at("2026-12-16T00:00:00Z"),
        )
        .unwrap();

    requests.recv();
    let customers_request = requests.recv();
    assert!(
        customers_request
            .lines()
            .next()
            .unwrap()
            .starts_with("GET /api/v3/customers?"),
        "{customers_request}"
    );
    assert!(!customers_request.contains("filter%5Bactive%5D"));

    let range = views::get_time_tracking_range(&lock(&store), &week("UTC")).unwrap();
    assert_eq!(
        serde_json::to_value(range.time_entries).unwrap(),
        serde_json::json!([{
            "id": 11, "start": "2026-12-14T08:00:00Z", "end": "2026-12-14T09:00:00Z",
            "customer": "Acme", "project": "Website", "service": "Design", "text": "Mockups",
            "billable": true, "clipped": false,
            "customerId": 1, "projectId": 10, "subprojectId": null, "serviceId": 5,
            "colorCode": 3
        }])
    );
}

#[test]
fn a_local_customer_color_override_wins_until_reset_and_follows_a_rename() {
    let (tracker, dir, store, _requests) = connected(vec![
        ("200 OK", COLORED_ENTRY),
        ("200 OK", COLORED_CUSTOMERS),
        ("200 OK", COLORED_ENTRY),
        ("200 OK", RENAMED_CUSTOMER_COLOR),
        ("200 OK", COLORED_ENTRY),
        ("200 OK", UPDATED_CUSTOMER_COLOR),
    ]);
    let (from, to) = (at("2026-12-14T00:00:00Z"), at("2026-12-16T00:00:00Z"));
    tracker.refresh(&store, from, to).unwrap();
    views::set_time_customer_color(&lock(&store), 1, Some(7)).unwrap();
    drop(store);
    let store = Mutex::new(Store::open(&dir.path().join("tca.db")).unwrap());

    assert_eq!(tracker.refresh(&store, from, to).unwrap(), Refresh::Changed);
    let colors = views::get_time_customer_colors(&lock(&store)).unwrap();
    assert_eq!(colors[0].customer, "Acme renamed");
    assert_eq!(colors[0].clockodo_color, Some(4));
    assert_eq!(colors[0].override_color, Some(7));
    assert_eq!(colors[0].color_code, Some(7));
    assert_eq!(
        views::get_time_tracking_range(&lock(&store), &week("UTC"))
            .unwrap()
            .time_entries[0]
            .color_code,
        Some(7)
    );

    views::set_time_customer_color(&lock(&store), 1, None).unwrap();
    assert_eq!(
        views::get_time_customer_colors(&lock(&store)).unwrap()[0].color_code,
        Some(4),
        "reset uses the most recently fetched Clockodo color"
    );
    assert_eq!(tracker.refresh(&store, from, to).unwrap(), Refresh::Changed);
    assert_eq!(
        views::get_time_customer_colors(&lock(&store)).unwrap()[0].color_code,
        Some(5),
        "a later Clockodo change reaches tca when no override is set"
    );
}

#[test]
fn a_custom_rgb_override_persists_and_can_be_reset() {
    let (tracker, dir, store, _requests) = connected(vec![
        ("200 OK", COLORED_ENTRY),
        ("200 OK", COLORED_CUSTOMERS),
    ]);
    tracker
        .refresh(
            &store,
            at("2026-12-14T00:00:00Z"),
            at("2026-12-16T00:00:00Z"),
        )
        .unwrap();
    let custom = 0x1123456;
    views::set_time_customer_color(&lock(&store), 1, Some(custom)).unwrap();
    drop(store);
    let store = Mutex::new(Store::open(&dir.path().join("tca.db")).unwrap());
    assert_eq!(
        views::get_time_tracking_range(&lock(&store), &week("UTC"))
            .unwrap()
            .time_entries[0]
            .color_code,
        Some(custom)
    );
    for boundary in [0x1000000, 0x1ffffff] {
        views::set_time_customer_color(&lock(&store), 1, Some(boundary)).unwrap();
    }
    for invalid in [10, 0x1000000 - 1, 0x2000000] {
        assert_eq!(
            views::set_time_customer_color(&lock(&store), 1, Some(invalid))
                .unwrap_err()
                .kind,
            tca_core::api::ErrorKind::Validation
        );
    }
    views::set_time_customer_color(&lock(&store), 1, None).unwrap();
    assert_eq!(
        views::get_time_customer_colors(&lock(&store)).unwrap()[0].color_code,
        Some(3)
    );
}

#[test]
fn a_customer_without_a_clockodo_color_uses_the_neutral_range_value() {
    let (tracker, _dir, store, _requests) = connected(vec![
        ("200 OK", COLORED_ENTRY),
        ("200 OK", NO_COLOR_CUSTOMER),
    ]);

    tracker
        .refresh(
            &store,
            at("2026-12-14T00:00:00Z"),
            at("2026-12-16T00:00:00Z"),
        )
        .unwrap();
    let range = views::get_time_tracking_range(&lock(&store), &week("UTC")).unwrap();
    assert_eq!(range.time_entries[0].color_code, None);
    let customers = views::get_time_customer_colors(&lock(&store)).unwrap();
    let customer = customers
        .iter()
        .find(|customer| customer.customer_id == 1)
        .unwrap();
    assert_eq!(customer.customer, "Acme");
    assert_eq!(customer.color_code, None);
    assert_eq!(
        customers
            .iter()
            .find(|customer| customer.customer_id == 2)
            .unwrap()
            .color_code,
        None
    );
    assert_eq!(
        views::set_time_customer_color(&lock(&store), 1, Some(0))
            .unwrap_err()
            .kind,
        tca_core::api::ErrorKind::Validation
    );
    assert_eq!(
        views::set_time_customer_color(&lock(&store), 999, Some(1))
            .unwrap_err()
            .kind,
        tca_core::api::ErrorKind::NotFound
    );
}

#[test]
fn a_failed_customer_color_fetch_keeps_the_last_color_and_refreshes_entries() {
    let (tracker, _dir, store, _requests) = connected(vec![
        ("200 OK", COLORED_ENTRY),
        ("200 OK", COLORED_CUSTOMERS),
        ("200 OK", REVISED_ENTRY),
        ("500 Internal Server Error", "{}"),
    ]);
    let (from, to) = (at("2026-12-14T00:00:00Z"), at("2026-12-16T00:00:00Z"));
    tracker.refresh(&store, from, to).unwrap();

    let (refreshed, records) = logging::capture(|| tracker.refresh(&store, from, to));
    assert_eq!(refreshed.unwrap(), Refresh::Changed);
    assert_warned(&records, "customer_colors");
    let range = views::get_time_tracking_range(&lock(&store), &week("UTC")).unwrap();
    let entry = &range.time_entries[0];
    assert_eq!(entry.text.as_deref(), Some("Revised"));
    assert_eq!(entry.color_code, Some(3));
}

/// A best-effort read that failed leaves a record the release filter
/// (`info`) keeps, since nothing else reports it.
fn assert_warned(records: &[Record], operation: &'static str) {
    let record = records
        .iter()
        .find(|record| record.operation == Operation::new(operation))
        .expect("the failure is recorded");
    assert_eq!(record.level, Level::Warn);
    assert!(
        record
            .fields
            .iter()
            .any(|field| matches!(field, Field::Kind(_)))
    );
}

#[test]
fn a_failed_absence_read_is_recorded_and_keeps_the_refresh() {
    let (base, _requests) = fake_clockodo_with_absences(
        vec![
            ("200 OK", ME),
            ("200 OK", COLORED_ENTRY),
            ("200 OK", COLORED_CUSTOMERS),
        ],
        ("500 Internal Server Error", "{}"),
    );
    let (tracker, _keyring, _dir, store) = setup(base);
    tracker
        .connect(&store, "ada@example.org", "secret-key")
        .unwrap();
    let (from, to) = (at("2026-12-14T00:00:00Z"), at("2026-12-16T00:00:00Z"));
    let (refreshed, records) = logging::capture(|| tracker.refresh(&store, from, to));
    assert_eq!(refreshed.unwrap(), Refresh::Changed);
    assert_warned(&records, "absences");
}

#[test]
fn a_refresh_drops_entries_gone_from_clockodo_and_says_when_nothing_changed() {
    let (tracker, _dir, store, _requests) = connected(vec![
        ("200 OK", PAGE_1),
        ("200 OK", PAGE_2),
        ("200 OK", EMPTY_CUSTOMERS),
        ("200 OK", EMPTY),
        ("200 OK", EMPTY_CUSTOMERS),
        ("200 OK", EMPTY),
        ("200 OK", EMPTY_CUSTOMERS),
    ]);
    let (from, to) = (at("2026-12-14T00:00:00Z"), at("2026-12-16T00:00:00Z"));
    tracker.refresh(&store, from, to).unwrap();

    assert_eq!(tracker.refresh(&store, from, to).unwrap(), Refresh::Changed);
    let range = views::get_time_tracking_range(&lock(&store), &week("UTC")).unwrap();
    assert_eq!(range.time_entries, vec![]);
    assert_eq!(
        tracker.refresh(&store, from, to).unwrap(),
        Refresh::Unchanged
    );
}

#[test]
fn a_refused_key_puts_the_tracker_in_needs_login_and_keeps_the_cache() {
    let (tracker, _dir, store, _requests) = connected(vec![
        ("200 OK", PAGE_1),
        ("200 OK", PAGE_2),
        ("200 OK", EMPTY_CUSTOMERS),
        ("401 Unauthorized", "{}"),
    ]);
    let (from, to) = (at("2026-12-14T00:00:00Z"), at("2026-12-16T00:00:00Z"));
    tracker.refresh(&store, from, to).unwrap();

    assert_eq!(
        tracker.refresh(&store, from, to).unwrap(),
        Refresh::LoggedOut
    );
    assert!(tracker.status(&store).unwrap().unwrap().needs_login);
    let range = views::get_time_tracking_range(&lock(&store), &week("UTC")).unwrap();
    assert_eq!(range.time_entries.len(), 2, "the cached lane stays");
    // Needing login, it asks Clockodo nothing until connected again.
    assert_eq!(tracker.refresh(&store, from, to).unwrap(), Refresh::Skipped);
}

#[test]
fn disconnecting_forgets_the_cached_time_entries() {
    let (tracker, _dir, store, _requests) = connected(vec![
        ("200 OK", COLORED_ENTRY),
        ("200 OK", COLORED_CUSTOMERS),
        ("200 OK", ME),
    ]);
    tracker
        .refresh(
            &store,
            at("2026-12-14T00:00:00Z"),
            at("2026-12-16T00:00:00Z"),
        )
        .unwrap();
    views::set_time_customer_color(&lock(&store), 1, Some(7)).unwrap();
    tracker.disconnect(&store).unwrap();
    let range = views::get_time_tracking_range(&lock(&store), &week("UTC")).unwrap();
    assert_eq!(range.time_entries, vec![]);
    assert!(
        views::get_time_customer_colors(&lock(&store))
            .unwrap()
            .is_empty()
    );
    tracker
        .connect(&store, "ada@example.org", "new-key")
        .unwrap();
    assert!(
        views::get_time_customer_colors(&lock(&store))
            .unwrap()
            .is_empty(),
        "reconnecting the same login does not restore its former override"
    );
}

#[test]
fn a_refused_absence_read_marks_the_tracker_needing_login() {
    let (base, requests) = fake_clockodo_with_absences(
        vec![
            ("200 OK", ME),
            ("200 OK", EMPTY),
            ("200 OK", EMPTY_CUSTOMERS),
        ],
        ("401 Unauthorized", "{}"),
    );
    let (tracker, _keyring, _dir, store) = setup(base);
    tracker
        .connect(&store, "ada@example.org", "secret-key")
        .unwrap();
    requests.recv();
    assert_eq!(
        tracker
            .refresh(
                &store,
                at("2026-12-14T00:00:00Z"),
                at("2026-12-16T00:00:00Z"),
            )
            .unwrap(),
        Refresh::LoggedOut
    );
    assert!(tracker.status(&store).unwrap().unwrap().needs_login);
}

/// A year's end read in two pages, with a co-worker's day Clockodo should
/// not have sent.
const DAYS_2026_PAGE_1: &str = r#"{"paging":{"items_per_page":100,"current_page":1,"count_pages":2,"count_items":3},
 "data":[
  {"users_id":42,"days":[
   {"id":7,"nonbusiness_group_id":1,"type":1,"name":"New Year","half_day":false,"surcharge_special":false,"evaluated_date":"2026-01-01"}]},
  {"users_id":43,"days":[
   {"id":9,"nonbusiness_group_id":2,"type":1,"name":"Not mine","half_day":false,"surcharge_special":false,"evaluated_date":"2026-12-31"}]}
 ]}"#;
const DAYS_2026_PAGE_2: &str = r#"{"paging":{"items_per_page":100,"current_page":2,"count_pages":2,"count_items":3},
 "data":[{"users_id":42,"days":[
   {"id":8,"nonbusiness_group_id":1,"type":1,"name":"New Year's Eve","half_day":true,"surcharge_special":true,"evaluated_date":"2026-12-31"}]}
 ]}"#;
const DAYS_2027: &str = r#"{"paging":{"items_per_page":100,"current_page":1,"count_pages":1,"count_items":1},
 "data":[{"users_id":42,"days":[
   {"id":7,"nonbusiness_group_id":1,"type":1,"name":"New Year","half_day":false,"surcharge_special":false,"evaluated_date":"2027-01-01"}]}
 ]}"#;

fn nonbusiness_days(store: &Mutex<Store>, from: &str, to: &str) -> serde_json::Value {
    let query = TimeTrackingRangeQuery {
        from_date: from.into(),
        to_date: to.into(),
        display_zone: "UTC".into(),
    };
    let range = views::get_time_tracking_range(&lock(store), &query).unwrap();
    serde_json::to_value(range.nonbusiness_days).unwrap()
}

#[test]
fn a_refresh_reads_every_page_of_the_users_nonbusiness_days_for_each_year() {
    let asked = Arc::new(Mutex::new(Vec::new()));
    let log = Arc::clone(&asked);
    let (base, _requests) = fake_clockodo_answering(
        vec![
            ("200 OK", ME),
            ("200 OK", EMPTY),
            ("200 OK", EMPTY_CUSTOMERS),
        ],
        ("200 OK", EMPTY_ABSENCES),
        move |line| {
            let line = line.replace("%5B", "[").replace("%5D", "]");
            let answer = if line.contains("year=2027") {
                DAYS_2027
            } else if line.contains("&page=2") {
                DAYS_2026_PAGE_2
            } else {
                DAYS_2026_PAGE_1
            };
            lock(&log).push(line);
            ("200 OK", answer)
        },
    );
    let (tracker, _keyring, _dir, store) = setup(base);
    tracker
        .connect(&store, "ada@example.org", "secret-key")
        .unwrap();
    let refreshed = tracker.refresh(
        &store,
        at("2026-12-28T00:00:00Z"),
        at("2027-01-04T00:00:00Z"),
    );
    assert_eq!(refreshed.unwrap(), Refresh::Changed);

    let asked = lock(&asked);
    assert_eq!(asked.len(), 3, "two pages of 2026, one of 2027: {asked:?}");
    for (line, year) in asked.iter().zip(["2026", "2026", "2027"]) {
        assert!(
            line.starts_with("GET /api/v2/usersNonbusinessDays?"),
            "{line}"
        );
        for part in ["filter[users_id]=42", &format!("year={year}")] {
            assert!(line.contains(part), "{part} in {line}");
        }
    }
    // The recurring New Year keeps both of its dates.
    assert_eq!(
        nonbusiness_days(&store, "2026-01-01", "2027-01-01"),
        serde_json::json!([
            {"date": "2026-01-01", "name": "New Year", "halfDay": false},
            {"date": "2026-12-31", "name": "New Year's Eve", "halfDay": true},
            {"date": "2027-01-01", "name": "New Year", "halfDay": false},
        ])
    );
    // Both ends of the asked range are included, and nothing outside it.
    assert_eq!(
        nonbusiness_days(&store, "2026-12-31", "2026-12-31"),
        serde_json::json!([{"date": "2026-12-31", "name": "New Year's Eve", "halfDay": true}])
    );
    assert_eq!(
        nonbusiness_days(&store, "2026-12-14", "2026-12-20"),
        serde_json::json!([])
    );

    tracker.disconnect(&store).unwrap();
    assert_eq!(
        nonbusiness_days(&store, "2026-01-01", "2027-01-01"),
        serde_json::json!([]),
        "disconnecting forgets them"
    );
}

#[test]
fn a_failed_nonbusiness_read_keeps_the_last_days_and_the_refresh() {
    let answers = Mutex::new(
        vec![
            ("200 OK", DAYS_2026_PAGE_2),
            ("500 Internal Server Error", "{}"),
            // Refused here alone, the key still works for the entries.
            ("401 Unauthorized", "{}"),
            ("200 OK", EMPTY_NONBUSINESS_DAYS),
            ("200 OK", EMPTY_NONBUSINESS_DAYS),
        ]
        .into_iter(),
    );
    let (base, _requests) = fake_clockodo_answering(
        vec![
            ("200 OK", ME),
            ("200 OK", EMPTY),
            ("200 OK", EMPTY_CUSTOMERS),
            ("200 OK", COLORED_ENTRY),
            ("200 OK", EMPTY_CUSTOMERS),
            ("200 OK", COLORED_ENTRY),
            ("200 OK", EMPTY_CUSTOMERS),
            ("200 OK", COLORED_ENTRY),
            ("200 OK", EMPTY_CUSTOMERS),
            ("200 OK", COLORED_ENTRY),
            ("200 OK", EMPTY_CUSTOMERS),
        ],
        ("200 OK", EMPTY_ABSENCES),
        move |_| lock(&answers).next().unwrap(),
    );
    let (tracker, _keyring, _dir, store) = setup(base);
    tracker
        .connect(&store, "ada@example.org", "secret-key")
        .unwrap();
    let (from, to) = (at("2026-12-14T00:00:00Z"), at("2026-12-16T00:00:00Z"));
    let eve = serde_json::json!([
        {"date": "2026-12-31", "name": "New Year's Eve", "halfDay": true}
    ]);
    let cached = || nonbusiness_days(&store, "2026-01-01", "2026-12-31");
    // The days alone are a change worth announcing.
    assert_eq!(tracker.refresh(&store, from, to).unwrap(), Refresh::Changed);
    assert_eq!(cached(), eve);

    let (refreshed, records) = logging::capture(|| tracker.refresh(&store, from, to));
    assert_eq!(refreshed.unwrap(), Refresh::Changed);
    assert_warned(&records, "nonbusiness_days");
    let range = views::get_time_tracking_range(&lock(&store), &week("UTC")).unwrap();
    assert_eq!(range.time_entries.len(), 1, "the entries are committed");
    assert_eq!(cached(), eve);

    assert_eq!(
        tracker.refresh(&store, from, to).unwrap(),
        Refresh::Unchanged
    );
    assert!(!tracker.status(&store).unwrap().unwrap().needs_login);
    assert_eq!(cached(), eve);

    // A successful answer replaces them.
    assert_eq!(tracker.refresh(&store, from, to).unwrap(), Refresh::Changed);
    assert_eq!(cached(), serde_json::json!([]));
    assert_eq!(
        tracker.refresh(&store, from, to).unwrap(),
        Refresh::Unchanged
    );
}

#[test]
fn without_a_tracker_a_refresh_asks_nothing() {
    let (base, _requests) = fake_clockodo(vec![]);
    let (tracker, _keyring, _dir, store) = setup(base);
    assert_eq!(
        tracker
            .refresh(
                &store,
                at("2026-12-14T00:00:00Z"),
                at("2026-12-16T00:00:00Z")
            )
            .unwrap(),
        Refresh::Skipped
    );
}

#[test]
fn logging_in_again_keeps_the_cache_and_another_user_starts_empty() {
    const BOB: &str = r#"{"data":{"id":7,"name":"Bob","email":"bob@example.org"}}"#;
    let (tracker, _dir, store, _requests) = connected(vec![
        ("200 OK", PAGE_1),
        ("200 OK", PAGE_2),
        ("200 OK", COLORED_CUSTOMERS),
        ("200 OK", ME),
        ("200 OK", BOB),
    ]);
    tracker
        .refresh(
            &store,
            at("2026-12-14T00:00:00Z"),
            at("2026-12-16T00:00:00Z"),
        )
        .unwrap();
    let cached = || {
        views::get_time_tracking_range(&lock(&store), &week("UTC"))
            .unwrap()
            .time_entries
            .len()
    };
    assert_eq!(cached(), 2);
    views::set_time_customer_color(&lock(&store), 1, Some(7)).unwrap();

    tracker
        .connect(&store, "ada@example.org", "new-key")
        .unwrap();
    assert_eq!(cached(), 2, "the same Clockodo user keeps the cache");
    assert_eq!(
        views::get_time_customer_colors(&lock(&store)).unwrap()[0].override_color,
        Some(7),
        "the same login keeps its local override"
    );

    tracker
        .connect(&store, "bob@example.org", "bobs-key")
        .unwrap();
    assert_eq!(cached(), 0, "another user's entries aren't Bob's");
    assert!(
        views::get_time_customer_colors(&lock(&store))
            .unwrap()
            .is_empty()
    );
}

#[test]
fn a_refusal_of_the_key_replaced_meanwhile_leaves_the_new_login_alone() {
    // Clockodo refuses the refresh's old key, but only after the user has
    // logged in again with a new one.
    let server = Http::serve_with(|exchange| match exchange.index() {
        0 | 2 => Some(Reply::json(ME)),
        1 => {
            exchange.hold();
            Some(Reply::new(401, "{}").header("Content-Type", "application/json"))
        }
        _ => Some(Reply::new(500, "")),
    });
    let base = Url::parse(&format!("{}api/", server.url())).unwrap();
    let (tracker, _keyring, _dir, store) = setup(base);
    tracker
        .connect(&store, "ada@example.org", "old-key")
        .unwrap();

    std::thread::scope(|scope| {
        let refreshing = scope.spawn(|| {
            tracker.refresh(
                &store,
                at("2026-12-14T00:00:00Z"),
                at("2026-12-16T00:00:00Z"),
            )
        });
        server
            .arrival_timeout(std::time::Duration::from_secs(5))
            .unwrap();
        tracker
            .connect(&store, "ada@example.org", "new-key")
            .unwrap();
        server.release();
        assert_eq!(refreshing.join().unwrap().unwrap(), Refresh::Skipped);
    });
    assert!(!tracker.status(&store).unwrap().unwrap().needs_login);
}

#[test]
fn an_in_flight_refresh_cannot_write_after_the_connection_changes() {
    for (disconnect, email) in [
        (false, "ada@example.org"),
        (true, "ada@example.org"),
        (false, "ada@work.example"),
    ] {
        let server = Http::serve_with(|exchange| match exchange.index() {
            0 | 3 => Some(Reply::json(ME)),
            1 => Some(Reply::json(COLORED_ENTRY)),
            2 => {
                exchange.hold();
                Some(Reply::json(COLORED_CUSTOMERS))
            }
            _ => Some(Reply::new(500, "")),
        });
        let base = Url::parse(&format!("{}api/", server.url())).unwrap();
        let (tracker, _keyring, _dir, store) = setup(base);
        tracker.connect(&store, "ada@example.org", "key").unwrap();
        std::thread::scope(|scope| {
            let refreshing = scope.spawn(|| {
                tracker.refresh(
                    &store,
                    at("2026-12-14T00:00:00Z"),
                    at("2026-12-16T00:00:00Z"),
                )
            });
            server
                .arrival_timeout(std::time::Duration::from_secs(5))
                .unwrap();
            if disconnect {
                tracker.disconnect(&store).unwrap();
            }

            tracker.connect(&store, email, "key").unwrap();
            server.release();
            assert_eq!(refreshing.join().unwrap().unwrap(), Refresh::Skipped);
        });
        assert!(
            views::get_time_tracking_range(&lock(&store), &week("UTC"))
                .unwrap()
                .time_entries
                .is_empty()
        );
        assert!(
            views::get_time_customer_colors(&lock(&store))
                .unwrap()
                .is_empty()
        );
    }
}

#[test]
fn an_old_refusal_cannot_log_out_a_reconnected_login_with_the_same_key() {
    let server = Http::serve_with(|exchange| match exchange.index() {
        0 | 2 => Some(Reply::json(ME)),
        1 => {
            exchange.hold();
            Some(Reply::new(401, "{}").header("Content-Type", "application/json"))
        }
        _ => Some(Reply::new(500, "")),
    });
    let base = Url::parse(&format!("{}api/", server.url())).unwrap();
    let (tracker, _keyring, _dir, store) = setup(base);
    tracker.connect(&store, "ada@example.org", "key").unwrap();
    std::thread::scope(|scope| {
        let refreshing = scope.spawn(|| {
            tracker.refresh(
                &store,
                at("2026-12-14T00:00:00Z"),
                at("2026-12-16T00:00:00Z"),
            )
        });
        server
            .arrival_timeout(std::time::Duration::from_secs(5))
            .unwrap();
        tracker.connect(&store, "ada@example.org", "key").unwrap();
        server.release();
        assert_eq!(refreshing.join().unwrap().unwrap(), Refresh::Skipped);
    });
    assert!(!tracker.status(&store).unwrap().unwrap().needs_login);
}

// ── Refreshing the edit lock on startup (#333) ──────────────────────────

const ME_LOCK_DYN: &str =
    r#"{"data":{"id":42,"name":"Ada Lovelace","email":"ada@example.org","edit_lock_dyn":3}}"#;
const ME_LOCK_FIXED: &str = r#"{"data":{"id":42,"name":"Ada Lovelace","email":"ada@example.org","edit_lock":"2026-12-15"}}"#;
const ME_LOCK_FIXED_NEW: &str = r#"{"data":{"id":42,"name":"Ada Lovelace","email":"ada@example.org","edit_lock":"2026-12-17"}}"#;
const ME_LOCK_BOTH: &str = r#"{"data":{"id":42,"name":"Ada Lovelace","email":"ada@example.org","edit_lock":"2026-12-17","edit_lock_dyn":10}}"#;

#[test]
fn a_startup_refresh_updates_a_changed_rolling_edit_lock() {
    let (tracker, _dir, store, requests) = connected(vec![("200 OK", ME_LOCK_DYN)]);

    assert_eq!(tracker.refresh_edit_lock(&store).unwrap(), Refresh::Changed);
    assert_eq!(
        lock(&store).time_tracker().unwrap().unwrap().edit_lock_dyn,
        Some(3)
    );
    let request = requests.recv();
    assert!(request.starts_with("GET /api/v4/users/me "), "{request}");
}

#[test]
fn a_startup_refresh_updates_a_changed_fixed_edit_lock() {
    let (tracker, _dir, store, _requests) = connected(vec![("200 OK", ME_LOCK_FIXED)]);

    assert_eq!(tracker.refresh_edit_lock(&store).unwrap(), Refresh::Changed);
    assert_eq!(
        lock(&store)
            .time_tracker()
            .unwrap()
            .unwrap()
            .edit_lock
            .as_deref(),
        Some("2026-12-15")
    );
}

#[test]
fn a_startup_refresh_leaves_an_unchanged_row_alone() {
    let (tracker, _dir, store, _requests) =
        connected_with(ME_LOCK_DYN, vec![("200 OK", ME_LOCK_DYN)]);
    let before = lock(&store).time_tracker().unwrap();

    assert_eq!(
        tracker.refresh_edit_lock(&store).unwrap(),
        Refresh::Unchanged
    );
    assert_eq!(lock(&store).time_tracker().unwrap(), before);
}

#[test]
fn a_startup_refresh_keeps_a_lock_the_reply_does_not_mention() {
    let (tracker, _dir, store, _requests) =
        connected_with(ME_LOCK_DYN, vec![("200 OK", ME_LOCK_FIXED_NEW)]);

    assert_eq!(tracker.refresh_edit_lock(&store).unwrap(), Refresh::Changed);
    let tracker = lock(&store).time_tracker().unwrap().unwrap();
    assert_eq!(tracker.edit_lock.as_deref(), Some("2026-12-17"));
    assert_eq!(
        tracker.edit_lock_dyn,
        Some(3),
        "an absent field keeps its stored value"
    );
}

#[test]
fn a_startup_refresh_writes_both_lock_columns_together() {
    let (tracker, _dir, store, _requests) =
        connected_with(ME_LOCK_DYN, vec![("200 OK", ME_LOCK_BOTH)]);

    assert_eq!(tracker.refresh_edit_lock(&store).unwrap(), Refresh::Changed);
    let tracker = lock(&store).time_tracker().unwrap().unwrap();
    assert_eq!(tracker.edit_lock.as_deref(), Some("2026-12-17"));
    assert_eq!(tracker.edit_lock_dyn, Some(10));
}

#[test]
fn a_startup_refresh_without_a_tracker_asks_nothing() {
    let (base, requests) = fake_clockodo(vec![]);
    let (tracker, _keyring, _dir, store) = setup(base);

    assert_eq!(tracker.refresh_edit_lock(&store).unwrap(), Refresh::Skipped);
    assert!(
        requests
            .recv_timeout(std::time::Duration::from_millis(200))
            .is_err()
    );
}

#[test]
fn a_startup_refresh_skips_a_tracker_that_needs_login() {
    let (tracker, _dir, store, requests) = connected(vec![]);
    lock(&store).set_time_tracker_needs_login(true).unwrap();

    assert_eq!(tracker.refresh_edit_lock(&store).unwrap(), Refresh::Skipped);
    assert!(
        requests
            .recv_timeout(std::time::Duration::from_millis(200))
            .is_err()
    );
}

#[test]
fn a_refused_key_during_the_startup_refresh_marks_needs_login() {
    let (tracker, _dir, store, _requests) = connected(vec![("401 Unauthorized", "{}")]);

    assert_eq!(
        tracker.refresh_edit_lock(&store).unwrap(),
        Refresh::LoggedOut
    );
    assert!(tracker.status(&store).unwrap().unwrap().needs_login);
}

#[test]
fn an_in_flight_startup_refresh_cannot_write_after_a_reconnect() {
    let server = Http::serve_with(|exchange| match exchange.index() {
        0 | 2 => Some(Reply::json(ME)),
        1 => {
            exchange.hold();
            Some(Reply::json(ME_LOCK_DYN))
        }
        _ => Some(Reply::new(500, "")),
    });
    let base = Url::parse(&format!("{}api/", server.url())).unwrap();
    let (tracker, _keyring, _dir, store) = setup(base);
    tracker.connect(&store, "ada@example.org", "key").unwrap();
    std::thread::scope(|scope| {
        let refreshing = scope.spawn(|| tracker.refresh_edit_lock(&store));
        server
            .arrival_timeout(std::time::Duration::from_secs(5))
            .unwrap();
        tracker.connect(&store, "ada@example.org", "key").unwrap();
        server.release();
        assert_eq!(refreshing.join().unwrap().unwrap(), Refresh::Skipped);
    });
    assert_eq!(
        lock(&store).time_tracker().unwrap().unwrap().edit_lock_dyn,
        None,
        "the old read's answer was discarded"
    );
}

#[test]
fn another_login_starts_without_the_previous_ones_nonbusiness_days() {
    const BOB: &str = r#"{"data":{"id":7,"name":"Bob","email":"bob@example.org"}}"#;
    let (base, _requests) = fake_clockodo_answering(
        vec![
            ("200 OK", ME),
            ("200 OK", EMPTY),
            ("200 OK", EMPTY_CUSTOMERS),
            ("200 OK", ME),
            ("200 OK", BOB),
        ],
        ("200 OK", EMPTY_ABSENCES),
        |_| ("200 OK", DAYS_2026_PAGE_2),
    );
    let (tracker, _keyring, _dir, store) = setup(base);
    tracker.connect(&store, "ada@example.org", "key").unwrap();
    let (from, to) = (at("2026-12-14T00:00:00Z"), at("2026-12-16T00:00:00Z"));
    tracker.refresh(&store, from, to).unwrap();
    let cached = || {
        let days = nonbusiness_days(&store, "2026-01-01", "2026-12-31");
        days.as_array().unwrap().len()
    };
    tracker
        .connect(&store, "ada@example.org", "new-key")
        .unwrap();
    assert_eq!(cached(), 1, "the same Clockodo user keeps them");
    tracker.connect(&store, "bob@example.org", "key").unwrap();
    assert_eq!(cached(), 0, "Ada's days aren't Bob's");
}

/// Two of Ada's rows, one of each kind, and a co-worker's Clockodo should
/// not have sent: 20 hours a week until 2026-12-15, then 184 a month.
const TARGETS: &str = r#"{"targethours":[
  {"id":1,"users_id":42,"type":"weekly","surcharge_models_id":null,"date_since":"2026-01-01","date_until":"2026-12-15","test_data":false,
   "monday":4.5,"tuesday":4,"wednesday":4,"thursday":4,"friday":3.5,"saturday":0,"sunday":0,
   "compensation_daily":0,"absence_fixed_credit":false},
  {"id":2,"users_id":42,"type":"monthly","surcharge_models_id":3,"date_since":"2026-12-16","date_until":null,"test_data":false,
   "workday_monday":true,"workday_tuesday":true,"workday_wednesday":true,"workday_thursday":true,"workday_friday":true,
   "workday_saturday":false,"workday_sunday":false,"monthly_target":184,"compensation_monthly":0.5},
  {"id":3,"users_id":43,"type":"weekly","surcharge_models_id":null,"date_since":"2026-12-17","date_until":null,"test_data":false,
   "monday":1,"tuesday":1,"wednesday":1,"thursday":1,"friday":1,"saturday":1,"sunday":1,
   "compensation_daily":0,"absence_fixed_credit":false}
 ]}"#;

/// The Target hours the range from `from` to `to` answers, as (date, hours).
fn targets(store: &Mutex<Store>, from: &str, to: &str) -> Vec<(String, f64)> {
    let query = TimeTrackingRangeQuery {
        from_date: from.into(),
        to_date: to.into(),
        display_zone: "UTC".into(),
    };
    views::get_time_tracking_range(&lock(store), &query)
        .unwrap()
        .targets
        .into_iter()
        .map(|target| (target.date, target.ms as f64 / 3_600_000.0))
        .collect()
}

#[test]
fn a_refresh_reads_the_users_target_hours_for_each_date() {
    let asked = Arc::new(Mutex::new(Vec::new()));
    let log = Arc::clone(&asked);
    let (base, _requests) = fake_clockodo_with_targets(
        vec![
            ("200 OK", ME),
            ("200 OK", EMPTY),
            ("200 OK", EMPTY_CUSTOMERS),
        ],
        ("200 OK", EMPTY_ABSENCES),
        |_| ("200 OK", EMPTY_NONBUSINESS_DAYS),
        move |line| {
            lock(&log).push(line.to_owned());
            ("200 OK", TARGETS)
        },
    );
    let (tracker, _keyring, _dir, store) = setup(base);
    tracker.connect(&store, "ada@example.org", "key").unwrap();
    let (from, to) = (at("2026-12-14T00:00:00Z"), at("2026-12-21T00:00:00Z"));
    // The targets alone are a change worth announcing.
    assert_eq!(tracker.refresh(&store, from, to).unwrap(), Refresh::Changed);
    assert_eq!(*lock(&asked), ["GET /api/targethours?users_id=42 HTTP/1.1"]);
    let day = |date: &str, hours: f64| (date.to_owned(), hours);
    // December 2026 has 23 workdays: 8 hours of the monthly 184 each. The
    // weekend is covered, so it is a zero rather than nothing.
    assert_eq!(
        targets(&store, "2026-12-14", "2026-12-20"),
        [
            day("2026-12-14", 4.5),
            day("2026-12-15", 4.0),
            day("2026-12-16", 8.0),
            day("2026-12-17", 8.0),
            day("2026-12-18", 8.0),
            day("2026-12-19", 0.0),
            day("2026-12-20", 0.0),
        ]
    );
    // Before the first row nothing is set at all.
    assert_eq!(
        targets(&store, "2025-12-30", "2026-01-01"),
        [day("2026-01-01", 4.0)]
    );

    tracker.disconnect(&store).unwrap();
    assert_eq!(targets(&store, "2026-12-14", "2026-12-20"), []);
}

#[test]
fn a_failed_target_read_keeps_the_last_ones_and_the_refresh() {
    let answers = Mutex::new(
        vec![
            ("200 OK", TARGETS),
            ("500 Internal Server Error", "{}"),
            // Refused here alone, the key still works for the entries.
            ("401 Unauthorized", "{}"),
            ("200 OK", TARGETS),
            ("200 OK", EMPTY_TARGET_HOURS),
        ]
        .into_iter(),
    );
    let (base, _requests) = fake_clockodo_with_targets(
        vec![
            ("200 OK", ME),
            ("200 OK", EMPTY),
            ("200 OK", EMPTY_CUSTOMERS),
            ("200 OK", COLORED_ENTRY),
            ("200 OK", EMPTY_CUSTOMERS),
            ("200 OK", COLORED_ENTRY),
            ("200 OK", EMPTY_CUSTOMERS),
            ("200 OK", COLORED_ENTRY),
            ("200 OK", EMPTY_CUSTOMERS),
            ("200 OK", COLORED_ENTRY),
            ("200 OK", EMPTY_CUSTOMERS),
        ],
        ("200 OK", EMPTY_ABSENCES),
        |_| ("200 OK", EMPTY_NONBUSINESS_DAYS),
        move |_| lock(&answers).next().unwrap(),
    );
    let (tracker, _keyring, _dir, store) = setup(base);
    tracker.connect(&store, "ada@example.org", "key").unwrap();
    let (from, to) = (at("2026-12-14T00:00:00Z"), at("2026-12-16T00:00:00Z"));
    let cached = || targets(&store, "2026-12-14", "2026-12-20").len();
    assert_eq!(tracker.refresh(&store, from, to).unwrap(), Refresh::Changed);
    assert_eq!(cached(), 7);

    let (refreshed, records) = logging::capture(|| tracker.refresh(&store, from, to));
    assert_eq!(refreshed.unwrap(), Refresh::Changed, "the entry is new");
    assert_warned(&records, "target_hours");
    assert_eq!(cached(), 7);

    let refresh = || tracker.refresh(&store, from, to).unwrap();
    assert_eq!(refresh(), Refresh::Unchanged);
    assert!(!tracker.status(&store).unwrap().unwrap().needs_login);
    assert_eq!(cached(), 7);
    assert_eq!(refresh(), Refresh::Unchanged, "the same rows again");
    assert_eq!(refresh(), Refresh::Changed, "a removed target");
    assert_eq!(cached(), 0);
}

/// Eight hours from Monday to Thursday and a short Friday.
const SHORT_FRIDAY: TargetSchedule = TargetSchedule::Weekly {
    hours: [8.0, 8.0, 8.0, 8.0, 5.0, 0.0, 0.0],
};

/// The hours left of `schedule` from `from` to `to`, by date, with these
/// Absences and Nonbusiness days cached for the connected login.
fn hours_left(
    schedule: Option<TargetSchedule>,
    absences: &[StoredAbsence],
    nonbusiness_days: &[StoredNonbusinessDay],
    (from, to): (&str, &str),
) -> Vec<f64> {
    let (base, _requests) = fake_clockodo(vec![("200 OK", ME)]);
    let (tracker, _keyring, _dir, store) = setup(base);
    tracker.connect(&store, "ada@example.org", "key").unwrap();
    let rows: Vec<_> = schedule
        .into_iter()
        .map(|schedule| StoredTargetHours {
            id: 1,
            user_id: 42,
            since: "2026-01-01".into(),
            until: None,
            schedule,
        })
        .collect();
    lock(&store)
        .replace_time_tracker_cache(
            0..1,
            &[],
            None,
            Some((&[2026], absences)),
            Some((&[2026], nonbusiness_days)),
            Some(&rows),
        )
        .unwrap();
    targets(&store, from, to)
        .into_iter()
        .map(|(_, hours)| hours)
        .collect()
}

/// Monday to Sunday.
const WEEK: (&str, &str) = ("2026-12-14", "2026-12-20");

fn nonbusiness_day(date: &str, half_day: bool) -> StoredNonbusinessDay {
    StoredNonbusinessDay {
        id: 1,
        date: date.into(),
        name: "Founders' day".into(),
        half_day,
    }
}

#[test]
fn a_nonbusiness_day_takes_its_share_off_the_target() {
    let days = [
        nonbusiness_day("2026-12-15", false),
        nonbusiness_day("2026-12-18", true),
        nonbusiness_day("2026-12-19", false),
    ];
    assert_eq!(
        hours_left(Some(SHORT_FRIDAY), &[], &days, WEEK),
        [8.0, 0.0, 8.0, 8.0, 2.5, 0.0, 0.0]
    );
}

/// An approved whole-day vacation.
fn vacation(since: &str, until: &str) -> StoredAbsence {
    StoredAbsence {
        id: 1,
        since: since.into(),
        until: until.into(),
        absence_type: 1,
        status: 1,
        half_day: false,
        count_hours: None,
        sick_note: None,
        note: None,
        public_note: None,
        count_days: None,
    }
}

#[test]
fn an_approved_absence_takes_its_share_off_the_target() {
    let half = StoredAbsence {
        id: 2,
        half_day: true,
        ..vacation("2026-12-18", "2026-12-18")
    };
    let whole = vacation("2026-12-15", "2026-12-16");
    assert_eq!(
        hours_left(Some(SHORT_FRIDAY), &[whole, half], &[], WEEK),
        [8.0, 0.0, 0.0, 8.0, 2.5, 0.0, 0.0]
    );
}

#[test]
fn only_an_approved_absence_reduces_the_target() {
    // Enquired, approved, declined, approval cancelled, cancelled, unknown.
    let left = [0, 1, 2, 3, 4, 5].map(|status| {
        let absence = StoredAbsence {
            status,
            ..vacation("2026-12-14", "2026-12-14")
        };
        hours_left(
            Some(SHORT_FRIDAY),
            &[absence],
            &[],
            ("2026-12-14", "2026-12-14"),
        )[0]
    });
    assert_eq!(left, [8.0, 0.0, 8.0, 8.0, 8.0, 8.0]);
}

#[test]
fn only_absence_types_that_free_from_work_reduce_the_target() {
    let keeps_target: Vec<i64> = (0..=16)
        .filter(|&absence_type| {
            let absence = StoredAbsence {
                absence_type,
                count_hours: (absence_type == 3).then_some(4.0),
                ..vacation("2026-12-14", "2026-12-14")
            };
            let left = hours_left(
                Some(SHORT_FRIDAY),
                &[absence],
                &[],
                ("2026-12-14", "2026-12-14"),
            );
            left == [8.0]
        })
        .collect();
    // Overtime reduction, home office, work out of office and unknown types.
    assert_eq!(keeps_target, [0, 3, 8, 9, 16]);
}

#[test]
fn an_absence_given_in_hours_leaves_the_target_alone() {
    let absence = StoredAbsence {
        count_hours: Some(4.0),
        ..vacation("2026-12-14", "2026-12-14")
    };
    assert_eq!(
        hours_left(Some(SHORT_FRIDAY), &[absence], &[], WEEK),
        [8.0, 8.0, 8.0, 8.0, 5.0, 0.0, 0.0]
    );
}

#[test]
fn absences_and_nonbusiness_days_on_one_date_take_off_at_most_the_whole_target() {
    let half = |date: &str| StoredAbsence {
        id: 2,
        half_day: true,
        ..vacation(date, date)
    };
    let absences = [
        vacation("2026-12-14", "2026-12-15"),
        half("2026-12-16"),
        StoredAbsence {
            id: 3,
            ..half("2026-12-17")
        },
    ];
    let days = [
        nonbusiness_day("2026-12-15", false),
        nonbusiness_day("2026-12-16", true),
        nonbusiness_day("2026-12-17", false),
    ];
    assert_eq!(
        hours_left(Some(SHORT_FRIDAY), &absences, &days, WEEK),
        [0.0, 0.0, 0.0, 0.0, 5.0, 0.0, 0.0]
    );
}

#[test]
fn a_long_absence_reduces_only_its_own_dates() {
    let absences = [vacation("2026-12-10", "2026-12-21")];
    let left = |range| hours_left(Some(SHORT_FRIDAY), &absences, &[], range);
    // A week entirely off keeps its dates, as zeros.
    assert_eq!(left(WEEK), [0.0; 7]);
    assert_eq!(
        left(("2026-12-08", "2026-12-11")),
        [8.0, 8.0, 0.0, 0.0],
        "before it starts"
    );
    assert_eq!(
        left(("2026-12-19", "2026-12-22")),
        [0.0, 0.0, 0.0, 8.0],
        "after it ends"
    );
}

#[test]
fn a_monthly_target_is_reduced_by_each_dates_own_share() {
    // December 2026 has 23 workdays: 8 hours of the 184 each.
    let monthly = TargetSchedule::Monthly {
        target: 184.0,
        workdays: [true, true, true, true, true, false, false],
    };
    assert_eq!(
        hours_left(
            Some(monthly),
            &[vacation("2026-12-14", "2026-12-14")],
            &[nonbusiness_day("2026-12-15", true)],
            WEEK
        ),
        [0.0, 4.0, 8.0, 8.0, 8.0, 0.0, 0.0]
    );
}

#[test]
fn absences_and_nonbusiness_days_never_invent_a_target() {
    let left = hours_left(
        None,
        &[vacation("2026-12-14", "2026-12-14")],
        &[nonbusiness_day("2026-12-15", false)],
        WEEK,
    );
    assert_eq!(left, [0.0; 0]);
}

#[test]
fn target_hours_belong_to_the_connected_login() {
    const BOB: &str = r#"{"data":{"id":7,"name":"Bob","email":"bob@example.org"}}"#;
    let (base, _requests) = fake_clockodo(vec![("200 OK", ME), ("200 OK", ME), ("200 OK", BOB)]);
    let (tracker, _keyring, _dir, store) = setup(base);
    let row = |id, user_id, since: &str, hours| StoredTargetHours {
        id,
        user_id,
        since: since.into(),
        until: None,
        schedule: TargetSchedule::Weekly { hours: [hours; 7] },
    };
    let rows = [
        row(1, 42, "2026-01-01", 8.0),
        row(2, 42, "2026-12-14", 0.0),
        row(3, 7, "2026-12-14", 6.0),
    ];
    tracker.connect(&store, "ada@example.org", "key").unwrap();
    lock(&store)
        .replace_time_tracker_cache(0..1, &[], None, None, None, Some(&rows))
        .unwrap();
    let cached = || targets(&store, "2026-12-13", "2026-12-14");
    // The later row wins, its zero included, and Bob's never counts.
    let adas = [
        ("2026-12-13".to_owned(), 8.0),
        ("2026-12-14".to_owned(), 0.0),
    ];
    assert_eq!(cached(), adas);
    tracker.connect(&store, "ada@example.org", "new").unwrap();
    assert_eq!(cached(), adas, "the same Clockodo user keeps them");
    tracker.connect(&store, "bob@example.org", "key").unwrap();
    assert_eq!(cached(), [], "nothing is kept for another login");
}

/// What a refused connect shows in Settings, for Clockodo answering `status`.
fn connect_refusal(status: &'static str) -> String {
    let (base, _requests) = fake_clockodo(vec![(status, "{}")]);
    let (tracker, _keyring, _dir, store) = setup(base);
    tracker
        .connect(&store, "ada@example.org", "key")
        .unwrap_err()
        .to_string()
}

#[test]
fn a_connect_that_fails_tells_the_user_what_to_do() {
    assert_eq!(
        connect_refusal("401 Unauthorized"),
        "Clockodo refused this email address and API key"
    );
    assert_eq!(
        connect_refusal("429 Too Many Requests"),
        "Clockodo asked tca to slow down; try again later"
    );
    assert_eq!(
        connect_refusal("500 Internal Server Error"),
        "Clockodo failed: v4/users/me answered 500 Internal Server Error"
    );

    let base = Url::parse("http://127.0.0.1:9/api/").unwrap();
    let (tracker, _keyring, _dir, store) = setup(base.clone());
    assert_eq!(
        tracker
            .connect(&store, "ada", "key")
            .unwrap_err()
            .to_string(),
        "enter the email address you log in to Clockodo with"
    );
    let without_keyring = TimeTracker::new(None, base, APP_ID);
    assert_eq!(
        without_keyring
            .connect(&store, "ada@example.org", "key")
            .unwrap_err()
            .to_string(),
        "no keyring is available to keep the API key in; start a Secret Service \
         provider such as gnome-keyring and try again"
    );
}

/// Nothing else reports a failed best-effort read, so its record has to
/// tell an endpoint that is missing from one that never answered.
#[test]
fn a_best_effort_read_logs_whether_clockodo_refused_or_never_answered() {
    // No reply is left for the Customers read: the connection closes.
    let (base, _requests) = fake_clockodo_with_absences(
        vec![("200 OK", ME), ("200 OK", COLORED_ENTRY)],
        ("404 Not Found", "{}"),
    );
    let (tracker, _keyring, _dir, store) = setup(base);
    tracker
        .connect(&store, "ada@example.org", "secret-key")
        .unwrap();
    let (from, to) = (at("2026-12-14T00:00:00Z"), at("2026-12-16T00:00:00Z"));
    let (refreshed, records) = logging::capture(|| tracker.refresh(&store, from, to));
    assert_eq!(refreshed.unwrap(), Refresh::Changed);
    let logged = |operation| {
        &records
            .iter()
            .find(|record| record.operation == Operation::new(operation))
            .expect("the failure is recorded")
            .fields
    };
    assert_eq!(logged("customer_colors"), &[Field::Kind("unreachable")]);
    assert_eq!(
        logged("absences"),
        &[Field::Kind("not_found"), Field::Status(404)]
    );
}
