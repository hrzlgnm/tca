// Copyright 2026 hrzlgnm
// SPDX-License-Identifier: MIT

//! Account setup (decision #13) against the hermetic Radicale rig
//! (`docker compose up -d --wait radicale`), with an in-memory keyring.

mod support;

use std::sync::{Arc, Mutex};

use support::http::{Handle, Http, Reply};

use keyring_core::{CredentialStore, mock};
use tca_core::account::{AccountSetup, SetupError, SetupForm, Via};
use tca_core::store::{Store, StoredAccount};

/// Secrets are filed under the app identifier, as in production.
const APP_ID: &str = "com.github.hrzlgnm.tca";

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

/// The same login, with an email address typed in: setup refuses an Account
/// with no email address, and the rig's login itself is not one.
fn email_form() -> SetupForm {
    SetupForm {
        address: "tca@example.org".into(),
        ..form()
    }
}

/// Points discovery at the rig by its URL while the user name supplies the
/// email address.
fn preview_form() -> SetupForm {
    SetupForm {
        username: "tca@example.org".into(),
        ..form()
    }
}

/// The URL preview resolves the rig to, which `add` is then given.
fn previewed() -> String {
    format!("{}/", rig_url())
}

fn form_without_email() -> SetupForm {
    SetupForm {
        address: "http://127.0.0.1:9/".into(),
        username: "tca".into(),
        advanced_url: None,
    }
}

fn new_store() -> (tempfile::TempDir, Mutex<Store>) {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(&dir.path().join("tca.db")).unwrap();
    (dir, Mutex::new(store))
}

fn setup() -> (AccountSetup, tempfile::TempDir, Mutex<Store>) {
    let keyring: Arc<CredentialStore> = mock::Store::new().unwrap();
    let (dir, store) = new_store();
    (AccountSetup::new(Some(keyring), APP_ID), dir, store)
}

fn listed(setup: &AccountSetup, store: &Mutex<Store>) -> Vec<StoredAccount> {
    setup.accounts(store).unwrap()
}

/// A local DAV server answering every request with `body` as a 207
/// multistatus, at the URL it returns. Any login is accepted.
fn serve(body: &'static str) -> (String, Handle) {
    let server = Http::serve_with(move |_| Some(Reply::xml(body)));
    (server.url(), server)
}

/// A plain WebDAV server: no calendars for Events.
const NO_CALENDARS: &str = r#"<?xml version="1.0"?><d:multistatus xmlns:d="DAV:"><d:response><d:href>/</d:href><d:propstat><d:prop><d:resourcetype><d:collection/></d:resourcetype></d:prop><d:status>HTTP/1.1 200 OK</d:status></d:propstat></d:response></d:multistatus>"#;

/// One principal with one Event Calendar, everything at `/`.
const ONE_CALENDAR: &str = r#"<?xml version="1.0"?>
<d:multistatus xmlns:d="DAV:" xmlns:c="urn:ietf:params:xml:ns:caldav">
  <d:response>
    <d:href>/</d:href>
    <d:propstat>
      <d:prop>
        <d:current-user-principal><d:href>/</d:href></d:current-user-principal>
        <c:calendar-home-set><d:href>/</d:href></c:calendar-home-set>
        <d:resourcetype><d:collection/><c:calendar/></d:resourcetype>
        <d:displayname>Seed</d:displayname>
        <c:supported-calendar-component-set><c:comp name="VEVENT"/></c:supported-calendar-component-set>
      </d:prop>
      <d:status>HTTP/1.1 200 OK</d:status>
    </d:propstat>
  </d:response>
</d:multistatus>"#;

#[test]
fn preview_resolves_the_server_through_well_known_without_a_password() {
    let (setup, _dir, _store) = setup();
    let preview = setup.preview(&preview_form()).unwrap();
    assert_eq!(preview.via, Via::WellKnown);
    assert_eq!(preview.url, format!("{}/", rig_url()));
}

#[test]
fn adding_saves_the_account_with_every_event_calendar_and_keeps_the_password_in_the_keyring() {
    let (setup, _dir, store) = setup();
    let added = setup
        .add(&store, &email_form(), &previewed(), "tca")
        .unwrap();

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
fn the_typed_email_address_names_the_account() {
    let (setup, _dir, store) = setup();
    setup
        .add(&store, &email_form(), &previewed(), "tca")
        .unwrap();
    assert_eq!(
        listed(&setup, &store)[0].account.email_address,
        "tca@example.org"
    );
}

#[test]
fn without_an_email_address_nothing_is_added_before_the_server_is_contacted() {
    let (setup, _dir, store) = setup();
    // Discovery would fail for this address; the missing email is found first.
    let no_email = form_without_email();
    assert!(matches!(
        setup.preview(&no_email),
        Err(SetupError::NoEmailAddress)
    ));
    assert!(matches!(
        setup.add(&store, &no_email, &previewed(), "tca"),
        Err(SetupError::NoEmailAddress)
    ));
    assert!(listed(&setup, &store).is_empty());
}

#[test]
fn a_wrong_password_saves_nothing() {
    let (setup, _dir, store) = setup();
    assert!(matches!(
        setup.add(&store, &email_form(), &previewed(), "wrong"),
        Err(SetupError::WrongLogin)
    ));
    assert!(listed(&setup, &store).is_empty());
}

#[test]
fn without_a_keyring_setup_stops_and_saves_nothing() {
    let (_dir, store) = new_store();
    let setup = AccountSetup::new(None, APP_ID);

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
    setup
        .add(&store, &email_form(), &previewed(), "tca")
        .unwrap();
    assert!(matches!(
        setup.add(&store, &email_form(), &previewed(), "tca"),
        Err(SetupError::AccountExists)
    ));
}

#[test]
fn an_unreachable_server_asks_for_the_advanced_url_and_says_what_failed() {
    let (setup, _dir, _store) = setup();
    let unreachable = SetupForm {
        address: "http://127.0.0.1:9/".into(),
        username: "tca@example.org".into(),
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
    let id = setup
        .add(&store, &email_form(), &previewed(), "tca")
        .unwrap()
        .id;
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
    let id = setup
        .add(&store, &email_form(), &previewed(), "tca")
        .unwrap()
        .id;
    let account = listed(&setup, &store)[0].account.clone();

    setup.remove(&mut store.lock().unwrap(), id).unwrap();
    assert!(listed(&setup, &store).is_empty());
    assert_eq!(setup.password(&account).unwrap(), None);
}

#[test]
fn an_account_whose_password_left_the_keyring_needs_login() {
    let (setup, _dir, store) = setup();
    setup
        .add(&store, &email_form(), &previewed(), "tca")
        .unwrap();

    let fresh_keyring: Arc<CredentialStore> = mock::Store::new().unwrap();
    assert!(listed(&AccountSetup::new(Some(fresh_keyring), APP_ID), &store)[0].needs_login);
}

/// Passwords are filed under the app identifier: one stored for the
/// development identifier does not count for the release identifier.
#[test]
fn passwords_are_read_only_from_the_setups_own_app_identifier() {
    const DEV_ID: &str = "com.github.hrzlgnm.tca.dev";
    let keyring: Arc<CredentialStore> = mock::Store::new().unwrap();
    let dev = AccountSetup::new(Some(Arc::clone(&keyring)), DEV_ID);
    let (_dir, store) = new_store();
    dev.add(&store, &email_form(), &previewed(), "tca").unwrap();

    assert!(!listed(&dev, &store)[0].needs_login);
    let release = AccountSetup::new(Some(keyring), APP_ID);
    assert!(listed(&release, &store)[0].needs_login);
}

#[test]
fn without_a_keyring_accounts_stay_listed_as_needing_login_and_are_kept_until_it_returns() {
    let (setup, _dir, store) = setup();
    let id = setup
        .add(&store, &email_form(), &previewed(), "tca")
        .unwrap()
        .id;

    let no_keyring = AccountSetup::new(None, APP_ID);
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
    let setup = AccountSetup::new(Some(Arc::clone(&keyring)), APP_ID);
    let (_dir, store) = new_store();
    let added = setup
        .add(&store, &email_form(), &previewed(), "tca")
        .unwrap();
    let entry = keyring
        .build(APP_ID, &format!("tca@{}", added.url), None)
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
    // Discovery for this address would fail; add must not try it.
    let unreachable = SetupForm {
        address: "tca@example.invalid".into(),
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
    let (url, _server) = serve(NO_CALENDARS);
    let (setup, _dir, store) = setup();
    assert!(matches!(
        setup.add(&store, &email_form(), &url, "pw"),
        Err(SetupError::NoCalendars(_))
    ));
    assert!(listed(&setup, &store).is_empty());
}

#[test]
fn a_url_address_with_an_email_user_name_stores_the_user_name() {
    let (url, _server) = serve(ONE_CALENDAR);
    let (setup, _dir, store) = setup();
    let form = SetupForm {
        address: url.clone(),
        username: "ada@example.org".into(),
        advanced_url: None,
    };
    setup.add(&store, &form, &url, "pw").unwrap();
    assert_eq!(
        listed(&setup, &store)[0].account.email_address,
        "ada@example.org"
    );
}

#[test]
fn the_typed_email_address_wins_over_the_user_name() {
    let (url, _server) = serve(ONE_CALENDAR);
    let (setup, _dir, store) = setup();
    let form = SetupForm {
        address: "typed@example.org".into(),
        username: "user@example.org".into(),
        advanced_url: None,
    };
    setup.add(&store, &form, &url, "pw").unwrap();
    assert_eq!(
        listed(&setup, &store)[0].account.email_address,
        "typed@example.org"
    );
}

#[test]
fn a_keyring_failure_on_add_saves_nothing() {
    let keyring: Arc<CredentialStore> = mock::Store::new().unwrap();
    let setup = AccountSetup::new(Some(Arc::clone(&keyring)), APP_ID);
    let (_dir, store) = new_store();
    let entry = keyring
        .build(APP_ID, &format!("tca@{}", previewed()), None)
        .unwrap();
    let cred: &mock::Cred = entry.as_any().downcast_ref().unwrap();
    cred.set_error(keyring_core::Error::NoStorageAccess("locked".into()));

    assert!(matches!(
        setup.add(&store, &email_form(), &previewed(), "tca"),
        Err(SetupError::NoKeyring)
    ));
    assert!(listed(&setup, &store).is_empty());
}

/// The setup form shows the refusal as it is worded here.
#[test]
fn a_refused_setup_tells_the_user_what_to_change() {
    let (setup, _dir, store) = setup();
    let refused = |form: &SetupForm, url: &str| {
        setup
            .add(&store, form, url, "tca")
            .map(|_| ())
            .unwrap_err()
            .to_string()
    };
    assert_eq!(
        refused(&form_without_email(), &previewed()),
        "no email address given: enter one as the address or user name, so \
         Invitations can be matched to the Account"
    );
    assert_eq!(
        refused(&email_form(), "http://dav.example.org/"),
        "http://dav.example.org/ uses plain http; only https is allowed, except to this computer"
    );
    let (no_calendars, _server) = serve(NO_CALENDARS);
    assert_eq!(
        refused(&email_form(), &no_calendars),
        format!("{no_calendars} has no calendars for events")
    );
    setup
        .add(&store, &email_form(), &previewed(), "tca")
        .unwrap();
    assert_eq!(
        refused(&email_form(), &previewed()),
        "this login on this server is already added"
    );
}
