// Copyright 2026 hrzlgnm
// SPDX-License-Identifier: MIT

//! What the logging facade records through account setup and discovery:
//! structure only, at the single capturing sink.

mod support;

use std::sync::{Arc, Mutex};

use keyring_core::{CredentialStore, mock};
use support::http::{Http, Reply};
use tca_core::account::{AccountSetup, SetupForm};
use tca_core::logging;
use tca_core::store::Store;

const APP_ID: &str = "com.github.hrzlgnm.tca";
const PASSWORD_CANARY: &str = "password-canary-hunter2";
const EMAIL_CANARY: &str = "canary@example.org";

fn setup() -> (AccountSetup, tempfile::TempDir, Mutex<Store>) {
    let keyring: Arc<CredentialStore> = mock::Store::new().unwrap();
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(&dir.path().join("tca.db")).unwrap();
    (
        AccountSetup::new(Some(keyring), APP_ID),
        dir,
        Mutex::new(store),
    )
}

fn lines(records: &[logging::Record]) -> String {
    records
        .iter()
        .map(ToString::to_string)
        .collect::<Vec<_>>()
        .join("\n")
}

#[test]
fn a_failed_login_emits_its_kind_and_status_but_no_secret() {
    let server = Http::serve_with(|_| Some(Reply::new(401, "no")));
    let url = server.url();
    let form = SetupForm {
        address: url.clone(),
        username: EMAIL_CANARY.into(),
        advanced_url: None,
    };
    let (setup, _dir, store) = setup();
    let (result, records) = logging::capture(|| setup.add(&store, &form, &url, PASSWORD_CANARY));
    assert!(result.is_err(), "the login is refused");

    let lines = lines(&records);
    assert!(lines.contains("account account_add"), "{lines}");
    assert!(lines.contains("kind=wrong_login"), "{lines}");
    assert!(lines.contains("status=401"), "{lines}");
    assert!(lines.contains("duration="), "{lines}");
    assert!(lines.contains("discovery discovery"), "{lines}");
    assert!(!lines.contains(PASSWORD_CANARY), "{lines}");
    assert!(!lines.contains(EMAIL_CANARY), "{lines}");
    assert!(!lines.contains(&url), "{lines}");
}

#[test]
fn a_failed_discovery_emits_its_kind_and_duration() {
    let server = Http::serve_with(|_| Some(Reply::new(500, "broken")));
    let url = server.url();
    let form = SetupForm {
        address: url.clone(),
        username: EMAIL_CANARY.into(),
        advanced_url: None,
    };
    let (setup, _dir, _store) = setup();
    let (result, records) = logging::capture(|| setup.preview(&form));
    assert!(result.is_err(), "nothing answered like a CalDAV server");

    let lines = lines(&records);
    assert!(lines.contains("discovery discovery"), "{lines}");
    assert!(lines.contains("kind=unexpected"), "{lines}");
    assert!(lines.contains("duration="), "{lines}");
    assert!(!lines.contains(&url), "{lines}");
}
