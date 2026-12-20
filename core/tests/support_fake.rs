// Copyright 2026 hrzlgnm
// SPDX-License-Identifier: MIT

//! The shared fake's own proof: routes answer in order, requests are
//! recorded whole, and the DAV helpers build what a server would send.

mod support;

use std::time::Duration;

use support::{Http, Reply, Route, dav};

#[test]
fn routes_answer_in_order_and_record_each_request() {
    let server = Http::serve([
        Route::new("GET", "/feed.ics", 200, "first").header("ETag", "\"1\""),
        Route::new("GET", "/feed.ics", 304, ""),
    ]);

    let first = reqwest::blocking::get(server.url_for("feed.ics")).unwrap();
    assert_eq!(first.status().as_u16(), 200);
    assert_eq!(first.headers()["etag"], "\"1\"");
    assert_eq!(first.text().unwrap(), "first");

    let second = reqwest::blocking::get(server.url_for("feed.ics")).unwrap();
    assert_eq!(second.status().as_u16(), 304);

    let recorded = server.recv_timeout(Duration::from_secs(5)).unwrap();
    assert_eq!(recorded.method(), "GET");
    assert_eq!(recorded.path(), "/feed.ics");
    assert!(recorded.line().starts_with("GET /feed.ics HTTP/1.1"));
    assert_eq!(recorded.header("accept"), Some("*/*"));
    let recorded = server.recv_timeout(Duration::from_secs(5)).unwrap();
    assert_eq!(recorded.path(), "/feed.ics");
}

#[test]
fn a_handler_can_hold_an_answer_until_released() {
    let server = Http::serve([Route::new("GET", "/held", 200, "body").held()]);

    let worker = std::thread::spawn({
        let url = server.url_for("held");
        move || reqwest::blocking::get(url).unwrap().text().unwrap()
    });
    server.arrival();
    let request = server.recv_timeout(Duration::from_secs(5)).unwrap();
    assert_eq!(request.path(), "/held");
    server.release();
    assert_eq!(worker.join().unwrap(), "body");
}

#[test]
fn a_handler_answers_by_request_and_can_drop_the_connection() {
    let server = Http::serve_with(|exchange| {
        if exchange.request().path() == "/dropped" {
            return None;
        }
        Some(Reply::json(r#"{"ok":true}"#).header("X-Count", exchange.index().to_string()))
    });

    let answered = reqwest::blocking::get(server.url_for("answered")).unwrap();
    assert_eq!(answered.status().as_u16(), 200);
    assert_eq!(answered.headers()["x-count"], "0");

    let dropped = reqwest::blocking::get(server.url_for("dropped"));
    assert!(dropped.is_err(), "a dropped connection is no answer");
}

#[test]
fn the_dav_helpers_build_a_sync_report() {
    let body = dav::sync_report("tok2", &[("/cal/a.ics", "9")], &["/cal/gone.ics"]);
    assert!(body.contains("<d:href>/cal/a.ics</d:href>"));
    assert!(body.contains("<d:getetag>\"9\"</d:getetag>"));
    assert!(body.contains("<d:href>/cal/gone.ics</d:href>"));
    assert!(body.contains("HTTP/1.1 404 Not Found"));
    assert!(body.contains("<d:sync-token>tok2</d:sync-token>"));

    let collection = dav::collection("/cal/", "Work", "c1");
    assert!(collection.contains("<d:displayname>Work</d:displayname>"));
    assert!(collection.contains("<cs:getctag>\"c1\"</cs:getctag>"));

    let escaped = dav::response("/cal/a.ics?x=1&y=2", "");
    assert!(
        escaped.contains("<d:href>/cal/a.ics?x=1&amp;y=2</d:href>"),
        "{escaped}"
    );
    let escaped = dav::etag("a<b");
    assert!(
        escaped.contains("<d:getetag>\"a&lt;b\"</d:getetag>"),
        "{escaped}"
    );
    let escaped = dav::sync_report("t&1", &[], &[]);
    assert!(
        escaped.contains("<d:sync-token>t&amp;1</d:sync-token>"),
        "{escaped}"
    );

    let escaped = dav::collection("/cal/", "A & B", "c<1>");
    assert!(
        escaped.contains("<d:displayname>A &amp; B</d:displayname>"),
        "{escaped}"
    );
    assert!(
        escaped.contains("<cs:getctag>\"c&lt;1&gt;\"</cs:getctag>"),
        "{escaped}"
    );
}

#[test]
fn a_route_matches_a_path_prefix() {
    let server = Http::serve([Route::new("GET", "/feed", 200, "ok")]);

    let response = reqwest::blocking::get(server.url_for("feed?x=1")).unwrap();
    assert_eq!(response.status().as_u16(), 200);
    assert_eq!(response.text().unwrap(), "ok");
}

#[test]
fn calendar_data_escapes_its_ics_as_xml_text() {
    let body = dav::calendar_data("SUMMARY:A & B < C");

    assert!(body.contains("A &amp; B &lt; C"), "{body}");
    assert!(!body.contains(" & "), "{body}");
}
