// Copyright 2026 hrzlgnm
// SPDX-License-Identifier: MIT

//! Connecting the Clockodo Time tracker (decision #26) against a fake
//! Clockodo on this machine, with an in-memory keyring.

use std::io::{Read, Write};
use std::net::TcpListener;
use std::sync::mpsc::{Receiver, channel};
use std::sync::{Arc, Mutex};

use keyring_core::{CredentialStore, mock};
use tca_core::clockodo::{TimeTracker, TrackerError};
use tca_core::store::Store;
use url::Url;

const ME: &str = r#"{"data":{"id":42,"name":"Ada Lovelace","email":"ada@example.org"}}"#;

/// Answers each request in turn with `(status, body)`, handing the raw
/// requests back.
fn fake_clockodo(replies: Vec<(&'static str, &'static str)>) -> (Url, Receiver<String>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let base = Url::parse(&format!("http://{}/api/", listener.local_addr().unwrap())).unwrap();
    let (sent, received) = channel();
    std::thread::spawn(move || {
        for (status, body) in replies {
            let Ok((mut conn, _)) = listener.accept() else {
                return;
            };
            let mut buf = vec![0; 16384];
            let n = conn.read(&mut buf).unwrap_or(0);
            let _ = sent.send(String::from_utf8_lossy(&buf[..n]).into_owned());
            let _ = write!(
                conn,
                "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\
                 Connection: close\r\n\r\n{body}",
                body.len()
            );
        }
    });
    (base, received)
}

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
    let tracker = TimeTracker::new(Some(Arc::clone(&keyring)), base);
    (tracker, keyring, dir, Mutex::new(store))
}

fn lock(store: &Mutex<Store>) -> std::sync::MutexGuard<'_, Store> {
    store.lock().unwrap()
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

    let request = requests.recv().unwrap().to_lowercase();
    assert!(request.starts_with("get /api/v4/users/me "), "{request}");
    assert!(request.contains("x-clockodoapiuser: ada@example.org"));
    assert!(request.contains("x-clockodoapikey: secret-key"));
    assert!(request.contains("x-clockodo-external-application: tca;ada@example.org"));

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
        .build("tca", "clockodo:ada@example.org", None)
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
    let tracker = TimeTracker::new(None, Url::parse("http://127.0.0.1:9/api/").unwrap());
    assert!(matches!(
        tracker.connect(&store, "ada@example.org", "key"),
        Err(TrackerError::NoKeyring)
    ));
}
