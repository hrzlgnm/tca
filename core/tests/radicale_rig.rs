// Copyright 2026 hrzlgnm
// SPDX-License-Identifier: MIT

//! The hermetic Radicale rig, through the support module: one thin test
//! proving the rig answers, so every suite can rely on `rig()`.

mod support;

use support::radicale::{Rig, rig};

#[test]
fn seeded_calendar_lists_the_seeded_events() {
    let rig = rig();
    let url = rig.url_for("tca/seed/");
    let query = r#"<?xml version="1.0" encoding="utf-8"?>
<C:calendar-query xmlns:D="DAV:" xmlns:C="urn:ietf:params:xml:ns:caldav">
  <D:prop><C:calendar-data/></D:prop>
  <C:filter><C:comp-filter name="VCALENDAR"><C:comp-filter name="VEVENT"/></C:comp-filter></C:filter>
</C:calendar-query>"#;

    let response = Rig::client()
        .request(reqwest::Method::from_bytes(b"REPORT").unwrap(), &url)
        .basic_auth("tca", Some("tca"))
        .header("Depth", "1")
        .header("Content-Type", "application/xml; charset=utf-8")
        .body(query)
        .send()
        .unwrap_or_else(|e| panic!("Radicale rig not reachable at {url} (run `docker compose up -d --wait radicale`): {e}"));

    assert_eq!(response.status().as_u16(), 207, "multistatus expected");
    let body = response.text().unwrap();
    for uid in [
        "tca-fixture-weekly-allday-series",
        "tca-fixture-two-day-allday",
        "tca-fixture-invitation",
        "tca-fixture-weekly-timed-series",
    ] {
        assert!(
            body.contains(&format!("UID:{uid}")),
            "seeded Event {uid} missing"
        );
    }
}
