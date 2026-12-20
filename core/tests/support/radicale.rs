// Copyright 2026 hrzlgnm
// SPDX-License-Identifier: MIT

//! The hermetic Radicale rig: `docker compose up -d --wait radicale` serves
//! the seeded fixtures on `127.0.0.1:5233`. Point `TCA_TEST_RADICALE_URL`
//! elsewhere to use another instance, which must serve the same seeds and
//! users.

use std::{sync::Mutex, time::Duration};

use jiff::Timestamp;
use tca_core::{
    mutex::lock,
    store::{AccountId, CalendarId, NewAccount, Store},
    sync::Credentials,
};

/// The rig user the server-backed tests run as: `sync`, never `tca`, so
/// their scratch Calendars never show up in another test target's principal.
pub const RIG_USER: &str = "sync";
pub const RIG_PASSWORD: &str = "sync";

/// A handle on the rig's origin.
pub struct Rig {
    base_url: String,
}

/// The rig, from `TCA_TEST_RADICALE_URL` or the compose default.
pub fn rig() -> Rig {
    Rig {
        base_url: std::env::var("TCA_TEST_RADICALE_URL")
            .unwrap_or_else(|_| "http://127.0.0.1:5233".into())
            .trim_end_matches('/')
            .to_owned(),
    }
}

/// The rig's origin as a string, without a trailing slash.
pub fn rig_url() -> String {
    rig().url().to_owned()
}

impl Rig {
    /// The origin without a trailing slash, e.g. `http://127.0.0.1:5233`.
    pub fn url(&self) -> &str {
        &self.base_url
    }

    /// [`url`](Self::url) joined with `path`.
    pub fn url_for(&self, path: &str) -> String {
        format!("{}/{}", self.base_url, path.trim_start_matches('/'))
    }

    /// A blocking client with a bounded timeout, so a missing rig fails a
    /// test instead of hanging it.
    pub fn client() -> reqwest::blocking::Client {
        reqwest::blocking::Client::builder()
            .timeout(Duration::from_secs(10))
            .build()
            .unwrap()
    }
}

/// A fresh Store in its own temporary directory.
pub fn rig_store() -> (tempfile::TempDir, Mutex<Store>) {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(&dir.path().join("tca.db")).unwrap();
    (dir, Mutex::new(store))
}

pub fn account(store: &Mutex<Store>) -> AccountId {
    lock(store)
        .add_account(&NewAccount {
            base_url: format!("{}/", rig_url()),
            username: RIG_USER.into(),
            email_address: "Rig".into(),
        })
        .unwrap()
}

pub fn creds(account: AccountId) -> Credentials {
    Credentials {
        account,
        base_url: format!("{}/", rig_url()),
        username: RIG_USER.into(),
        password: RIG_PASSWORD.into(),
    }
}

pub fn now() -> Timestamp {
    Timestamp::now()
}

pub fn event(uid: &str) -> Vec<u8> {
    format!(
        "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//tca//tests//EN\r\n\
         BEGIN:VEVENT\r\nUID:{uid}\r\nDTSTAMP:20261201T000000Z\r\n\
         DTSTART:20261214T090000Z\r\nDTEND:20261214T091500Z\r\n\
         SUMMARY:Synced\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n"
    )
    .into_bytes()
}

pub fn rig_put(url: &str, body: &[u8]) {
    let response = Rig::client()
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

/// A server-side edit, the way another client makes one: read the current
/// ETag, then PUT with If-Match.
pub fn rig_edit(url: &str, edit: impl Fn(&str) -> String) {
    let client = Rig::client();
    let got = client
        .get(url)
        .basic_auth(RIG_USER, Some(RIG_PASSWORD))
        .send()
        .unwrap();
    assert!(got.status().is_success(), "GET {url}: {}", got.status());
    let etag = got
        .headers()
        .get("ETag")
        .and_then(|value| value.to_str().ok())
        .unwrap_or_default()
        .to_owned();
    let body = got.text().unwrap();
    let response = client
        .put(url)
        .basic_auth(RIG_USER, Some(RIG_PASSWORD))
        .header("Content-Type", "text/calendar; charset=utf-8")
        .header("If-Match", &etag)
        .body(edit(&body))
        .send()
        .unwrap();
    assert!(
        response.status().is_success(),
        "PUT {url}: {}",
        response.status()
    );
}

pub fn rig_get(url: &str) -> Option<String> {
    let response = Rig::client()
        .get(url)
        .basic_auth(RIG_USER, Some(RIG_PASSWORD))
        .send()
        .unwrap();
    // Gone means 404 specifically: any other failure is a broken test,
    // never silently read as "the resource is gone".
    match response.status() {
        status if status.is_success() => Some(response.text().unwrap()),
        reqwest::StatusCode::NOT_FOUND => None,
        other => panic!("GET {url}: {other}"),
    }
}

pub fn rig_delete(url: &str) {
    let response = Rig::client()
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

pub fn mkcalendar(url: &str) {
    let body = r#"<?xml version="1.0" encoding="utf-8"?>
<mkcalendar xmlns="urn:ietf:params:xml:ns:caldav" xmlns:d="DAV:"><d:set><d:prop><d:displayname>Test</d:displayname></d:prop></d:set></mkcalendar>"#;
    let response = Rig::client()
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
pub struct Scratch {
    pub cal: CalendarId,
    pub href: String,
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let url = format!("{}{}", rig_url(), self.href);
        let _ = Rig::client()
            .delete(&url)
            .basic_auth(RIG_USER, Some(RIG_PASSWORD))
            .send();
    }
}

/// A scratch Calendar that only this test uses. The href is unique per run;
/// leftovers from a failed run never collide. `kind` separates the suites'
/// Calendars on the shared principal.
pub fn scratch(store: &Mutex<Store>, account: AccountId, kind: &str, tag: &str) -> Scratch {
    let href = format!("/sync/{kind}-{tag}-{}/", now().as_nanosecond());
    mkcalendar(&format!("{}{}", rig_url(), href));
    let cal = lock(store).add_calendar(account, &href, "Test").unwrap();
    Scratch { cal, href }
}
