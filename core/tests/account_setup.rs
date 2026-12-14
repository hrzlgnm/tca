// Copyright 2026 hrzlgnm
// SPDX-License-Identifier: MIT

//! Account setup (decision #13) against the hermetic Radicale rig
//! (`docker compose up -d --wait radicale`), with an in-memory keyring.

use std::sync::{Arc, Mutex};

use keyring_core::{CredentialStore, mock};
use tca_core::account::{AccountSetup, AccountSync, SetupError, SetupForm, Via};
use tca_core::store::{Store, StoredAccount};
use tca_core::sync::Sync;

fn rig_url() -> String {
    std::env::var("TCA_TEST_RADICALE_URL").unwrap_or_else(|_| "http://127.0.0.1:5233".into())
}

fn form() -> SetupForm {
    SetupForm {
        address: rig_url(),
        username: "tca".into(),
        advanced_url: None,
    }
}

/// The URL preview resolves the rig to, which `add` is then given.
fn previewed() -> String {
    format!("{}/", rig_url())
}

fn new_store() -> (tempfile::TempDir, Mutex<Store>) {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(&dir.path().join("tca.db")).unwrap();
    (dir, Mutex::new(store))
}

fn setup() -> (AccountSetup, tempfile::TempDir, Mutex<Store>) {
    let keyring: Arc<CredentialStore> = mock::Store::new().unwrap();
    let (dir, store) = new_store();
    (AccountSetup::new(Some(keyring)), dir, store)
}

fn listed(setup: &AccountSetup, store: &Mutex<Store>) -> Vec<StoredAccount> {
    setup.accounts(store).unwrap()
}

#[test]
fn preview_resolves_the_server_through_well_known_without_a_password() {
    let (setup, _dir, _store) = setup();
    let preview = setup.preview(&form()).unwrap();
    assert_eq!(preview.via, Via::WellKnown);
    assert_eq!(preview.url, format!("{}/", rig_url()));
}

#[test]
fn adding_saves_the_account_with_every_event_calendar_and_keeps_the_password_in_the_keyring() {
    let (setup, _dir, store) = setup();
    let added = setup.add(&store, &form(), &previewed(), "tca").unwrap();

    assert_eq!(added.url, format!("{}/", rig_url()));
    assert_eq!(added.calendars, ["Seed"]);
    let accounts = listed(&setup, &store);
    assert_eq!(accounts.len(), 1);
    assert_eq!(accounts[0].id, added.id);
    assert_eq!(accounts[0].calendars, 1);
    assert!(!accounts[0].needs_login);
    assert_eq!(
        setup.password(&accounts[0].account).unwrap().as_deref(),
        Some("tca")
    );
}

#[test]
fn a_wrong_password_saves_nothing() {
    let (setup, _dir, store) = setup();
    assert!(matches!(
        setup.add(&store, &form(), &previewed(), "wrong"),
        Err(SetupError::WrongLogin)
    ));
    assert!(listed(&setup, &store).is_empty());
}

#[test]
fn without_a_keyring_setup_stops_and_saves_nothing() {
    let (_dir, store) = new_store();
    let setup = AccountSetup::new(None);

    assert!(matches!(setup.preview(&form()), Err(SetupError::NoKeyring)));
    assert!(matches!(
        setup.add(&store, &form(), &previewed(), "tca"),
        Err(SetupError::NoKeyring)
    ));
    assert!(store.lock().unwrap().accounts().unwrap().is_empty());
}

#[test]
fn the_same_login_on_the_same_server_is_added_once() {
    let (setup, _dir, store) = setup();
    setup.add(&store, &form(), &previewed(), "tca").unwrap();
    assert!(matches!(
        setup.add(&store, &form(), &previewed(), "tca"),
        Err(SetupError::AccountExists)
    ));
}

#[test]
fn an_unreachable_server_asks_for_the_advanced_url_and_says_what_failed() {
    let (setup, _dir, _store) = setup();
    let unreachable = SetupForm {
        address: "http://127.0.0.1:9/".into(),
        username: "tca".into(),
        advanced_url: None,
    };
    let Err(SetupError::NeedsServerUrl { tried }) = setup.preview(&unreachable) else {
        panic!("expected NeedsServerUrl");
    };
    assert_eq!(tried.len(), 2, "{tried:?}");
    assert!(
        tried[0].starts_with("http://127.0.0.1:9/.well-known/caldav"),
        "{tried:?}"
    );
}

#[test]
fn the_advanced_url_is_used_when_given() {
    let (setup, _dir, store) = setup();
    let advanced = SetupForm {
        address: "tca@example.invalid".into(),
        username: "tca".into(),
        advanced_url: Some(format!("{}/", rig_url())),
    };
    assert_eq!(setup.preview(&advanced).unwrap().via, Via::Advanced);
    assert_eq!(
        setup
            .add(&store, &advanced, &previewed(), "tca")
            .unwrap()
            .calendars,
        ["Seed"]
    );
}

#[test]
fn an_account_whose_login_was_refused_needs_login_until_it_logs_in_again() {
    let (setup, _dir, store) = setup();
    let id = setup.add(&store, &form(), &previewed(), "tca").unwrap().id;
    store.lock().unwrap().set_needs_login(id, true).unwrap();
    assert!(listed(&setup, &store)[0].needs_login);

    assert!(matches!(
        setup.log_in_again(&store, id, "wrong"),
        Err(SetupError::WrongLogin)
    ));
    assert!(listed(&setup, &store)[0].needs_login);

    setup.log_in_again(&store, id, "tca").unwrap();
    assert!(!listed(&setup, &store)[0].needs_login);
}

#[test]
fn removing_an_account_also_removes_its_password() {
    let (setup, _dir, store) = setup();
    let id = setup.add(&store, &form(), &previewed(), "tca").unwrap().id;
    let account = listed(&setup, &store)[0].account.clone();

    setup.remove(&mut store.lock().unwrap(), id).unwrap();
    assert!(listed(&setup, &store).is_empty());
    assert_eq!(setup.password(&account).unwrap(), None);
}

#[test]
fn an_account_whose_password_left_the_keyring_needs_login() {
    let (setup, _dir, store) = setup();
    setup.add(&store, &form(), &previewed(), "tca").unwrap();

    let fresh_keyring: Arc<CredentialStore> = mock::Store::new().unwrap();
    assert!(listed(&AccountSetup::new(Some(fresh_keyring)), &store)[0].needs_login);
}

#[test]
fn without_a_keyring_accounts_stay_listed_as_needing_login_and_are_kept_until_it_returns() {
    let (setup, _dir, store) = setup();
    let id = setup.add(&store, &form(), &previewed(), "tca").unwrap().id;

    let no_keyring = AccountSetup::new(None);
    let accounts = listed(&no_keyring, &store);
    assert_eq!(accounts.len(), 1);
    assert!(accounts[0].needs_login);

    // Removing it now would strand its password in the keyring.
    assert!(matches!(
        no_keyring.remove(&mut store.lock().unwrap(), id),
        Err(SetupError::NoKeyring)
    ));
    assert_eq!(listed(&no_keyring, &store).len(), 1);

    setup.remove(&mut store.lock().unwrap(), id).unwrap();
    assert!(listed(&setup, &store).is_empty());
}

#[test]
fn a_keyring_failure_on_removal_keeps_the_account_to_retry() {
    let keyring: Arc<CredentialStore> = mock::Store::new().unwrap();
    let setup = AccountSetup::new(Some(Arc::clone(&keyring)));
    let (_dir, store) = new_store();
    let added = setup.add(&store, &form(), &previewed(), "tca").unwrap();
    let entry = keyring
        .build("tca", &format!("tca@{}", added.url), None)
        .unwrap();
    let cred: &mock::Cred = entry.as_any().downcast_ref().unwrap();
    cred.set_error(keyring_core::Error::NoStorageAccess("locked".into()));

    assert!(setup.remove(&mut store.lock().unwrap(), added.id).is_err());
    let accounts = listed(&setup, &store);
    assert_eq!(accounts.len(), 1, "the Account stays for a retry");
    assert!(!accounts[0].needs_login, "and its password too");

    setup.remove(&mut store.lock().unwrap(), added.id).unwrap();
    assert!(listed(&setup, &store).is_empty());
}

#[test]
fn add_logs_in_at_the_previewed_url_without_discovering_again() {
    let (setup, _dir, store) = setup();
    // Discovery would fail for this address; add must not try it.
    let unreachable = SetupForm {
        address: "http://127.0.0.1:9/".into(),
        username: "tca".into(),
        advanced_url: None,
    };
    let added = setup
        .add(&store, &unreachable, &previewed(), "tca")
        .unwrap();
    assert_eq!(added.url, previewed());
    assert!(matches!(
        setup.add(&store, &form(), "http://dav.example.org/", "tca"),
        Err(SetupError::Insecure(_))
    ));
}

#[test]
fn a_server_without_event_calendars_is_not_added() {
    use std::{
        io::{Read, Write},
        net::TcpListener,
        thread,
    };

    // A plain WebDAV server: every PROPFIND answers 207 with no calendars.
    let server = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}/", server.local_addr().unwrap());
    thread::spawn(move || {
        for conn in server.incoming() {
            let mut conn = conn.unwrap();
            let mut request = [0; 8192];
            let _ = conn.read(&mut request);
            let body = r#"<?xml version="1.0"?><d:multistatus xmlns:d="DAV:"><d:response><d:href>/</d:href><d:propstat><d:prop><d:resourcetype><d:collection/></d:resourcetype></d:prop><d:status>HTTP/1.1 200 OK</d:status></d:propstat></d:response></d:multistatus>"#;
            let response = format!(
                "HTTP/1.1 207 Multi-Status\r\nContent-Type: application/xml\r\n\
                 Content-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            let _ = conn.write_all(response.as_bytes());
        }
    });

    let (setup, _dir, store) = setup();
    assert!(matches!(
        setup.add(&store, &form(), &url, "pw"),
        Err(SetupError::NoCalendars(_))
    ));
    assert!(listed(&setup, &store).is_empty());
}

#[test]
fn a_keyring_failure_on_add_saves_nothing() {
    let keyring: Arc<CredentialStore> = mock::Store::new().unwrap();
    let setup = AccountSetup::new(Some(Arc::clone(&keyring)));
    let (_dir, store) = new_store();
    let entry = keyring
        .build("tca", &format!("tca@{}", previewed()), None)
        .unwrap();
    let cred: &mock::Cred = entry.as_any().downcast_ref().unwrap();
    cred.set_error(keyring_core::Error::NoStorageAccess("locked".into()));

    assert!(matches!(
        setup.add(&store, &form(), &previewed(), "tca"),
        Err(SetupError::NoKeyring)
    ));
    assert!(listed(&setup, &store).is_empty());
}

fn sync_all(
    setup: &AccountSetup,
    store: &Mutex<Store>,
) -> Vec<(tca_core::store::AccountId, AccountSync)> {
    setup
        .sync_all(&Sync::new(), store, jiff::Timestamp::now())
        .unwrap()
}

#[test]
fn syncing_every_account_pulls_its_events_and_names_its_calendars() {
    let (setup, _dir, store) = setup();
    let id = setup.add(&store, &form(), &previewed(), "tca").unwrap().id;
    let calendar = store.lock().unwrap().calendars(id).unwrap()[0].clone();
    let uid = format!("sync-all-{}", std::process::id());
    let href = format!("{}{uid}.ics", calendar.href);
    let url = format!("{}{href}", rig_url());
    let put = reqwest::blocking::Client::new()
        .put(&url)
        .basic_auth("tca", Some("tca"))
        .header("Content-Type", "text/calendar; charset=utf-8")
        .body(format!(
            "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//tca//tests//EN\r\n\
             BEGIN:VEVENT\r\nUID:{uid}\r\nDTSTAMP:20261201T000000Z\r\n\
             DTSTART:20261214T090000Z\r\nDTEND:20261214T091500Z\r\n\
             SUMMARY:Synced\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n"
        ))
        .send()
        .unwrap();
    assert!(put.status().is_success(), "PUT {url}: {}", put.status());

    let synced = sync_all(&setup, &store);
    let cleanup = reqwest::blocking::Client::new()
        .delete(&url)
        .basic_auth("tca", Some("tca"))
        .send();
    let calendars: Vec<_> = store
        .lock()
        .unwrap()
        .calendars(id)
        .unwrap()
        .iter()
        .map(|calendar| calendar.id)
        .collect();
    assert_eq!(synced, vec![(id, AccountSync::Synced { calendars })]);
    assert!(
        store
            .lock()
            .unwrap()
            .local_event(calendar.id, &uid)
            .unwrap()
            .is_some()
    );
    assert!(cleanup.unwrap().status().is_success());
}

#[test]
fn a_refused_password_needs_login_and_is_not_tried_again() {
    let keyring: Arc<CredentialStore> = mock::Store::new().unwrap();
    let setup = AccountSetup::new(Some(Arc::clone(&keyring)));
    let (_dir, store) = new_store();
    let added = setup.add(&store, &form(), &previewed(), "tca").unwrap();
    keyring
        .build("tca", &format!("tca@{}", added.url), None)
        .unwrap()
        .set_password("changed-on-the-server")
        .unwrap();

    assert_eq!(
        sync_all(&setup, &store),
        vec![(added.id, AccountSync::NeedsLogin)]
    );
    assert!(listed(&setup, &store)[0].needs_login);
    // Skipped from now on, until it logs in again.
    assert_eq!(
        sync_all(&setup, &store),
        vec![(added.id, AccountSync::NeedsLogin)]
    );
}

#[test]
fn an_account_whose_password_left_the_keyring_is_not_synced() {
    let (setup, _dir, store) = setup();
    let id = setup.add(&store, &form(), &previewed(), "tca").unwrap().id;
    let fresh = AccountSetup::new(Some(mock::Store::new().unwrap()));
    assert_eq!(
        sync_all(&fresh, &store),
        vec![(id, AccountSync::NeedsLogin)]
    );
}
