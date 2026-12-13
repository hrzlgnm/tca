// Copyright 2026 hrzlgnm
// SPDX-License-Identifier: MIT

//! The hermetic Radicale rig: `docker compose up -d --wait radicale` serves seeded fixtures.
//! Point `TCA_TEST_RADICALE_URL` elsewhere to use another instance.

use std::time::Duration;

const USER: &str = "tca";
const PASSWORD: &str = "tca";

fn base_url() -> String {
    std::env::var("TCA_TEST_RADICALE_URL").unwrap_or_else(|_| "http://127.0.0.1:5233".into())
}

#[test]
fn seeded_calendar_lists_the_seeded_events() {
    let url = format!("{}/tca/seed/", base_url());
    let query = r#"<?xml version="1.0" encoding="utf-8"?>
<C:calendar-query xmlns:D="DAV:" xmlns:C="urn:ietf:params:xml:ns:caldav">
  <D:prop><C:calendar-data/></D:prop>
  <C:filter><C:comp-filter name="VCALENDAR"><C:comp-filter name="VEVENT"/></C:comp-filter></C:filter>
</C:calendar-query>"#;

    let response = reqwest::blocking::Client::builder()
        .timeout(Duration::from_secs(10))
        .build()
        .unwrap()
        .request(reqwest::Method::from_bytes(b"REPORT").unwrap(), &url)
        .basic_auth(USER, Some(PASSWORD))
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
