// Copyright 2026 hrzlgnm
// SPDX-License-Identifier: MIT

//! Account setup commands (ADR 0007): two-phase setup, listing, re-login and
//! removal. The password crosses IPC once, as an input, and is never returned.

use std::sync::{Arc, Mutex, MutexGuard};

use serde::{Deserialize, Serialize};
use tauri::{AppHandle, State, async_runtime::spawn_blocking};
use tca_core::{
    account::{AccountSetup, SetupError, SetupForm, Via},
    clockodo::TimeTracker,
    store::{AccountId, Store},
};

pub struct Accounts {
    pub setup: AccountSetup,
    /// The Clockodo Time tracker, which shares the store and keyring.
    pub tracker: TimeTracker,
    /// The store, or why it could not be opened; every command then fails
    /// with that message, so the window still opens and says what is wrong.
    pub store: Result<Mutex<Store>, String>,
}

impl Accounts {
    pub(crate) fn store(&self) -> Result<&Mutex<Store>, Failure> {
        self.store.as_ref().map_err(|message| Failure {
            kind: "store",
            message: message.clone(),
            tried: vec![],
        })
    }
}

pub(crate) fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Form {
    address: String,
    username: String,
    advanced_url: Option<String>,
}

impl From<Form> for SetupForm {
    fn from(form: Form) -> Self {
        Self {
            address: form.address,
            username: form.username,
            advanced_url: form.advanced_url,
        }
    }
}

/// An error as the UI sees it: a kind to branch on and a message to show.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Failure {
    kind: &'static str,
    pub(crate) message: String,
    /// What discovery tried, for the Advanced field (`needsServerUrl` only).
    tried: Vec<String>,
}

impl Failure {
    pub(crate) fn new(kind: &'static str, message: String) -> Self {
        Self {
            kind,
            message,
            tried: vec![],
        }
    }
}

impl From<SetupError> for Failure {
    fn from(err: SetupError) -> Self {
        let message = err.to_string();
        let (kind, tried) = match err {
            SetupError::InvalidAddress(_) => ("invalidAddress", vec![]),
            SetupError::Insecure(_) => ("insecure", vec![]),
            SetupError::CredentialsInUrl => ("credentialsInUrl", vec![]),
            SetupError::NoCalendars(_) => ("noCalendars", vec![]),
            SetupError::NoKeyring => ("noKeyring", vec![]),
            SetupError::NeedsServerUrl { tried } => ("needsServerUrl", tried),
            SetupError::WrongLogin => ("wrongLogin", vec![]),
            SetupError::NoEmailAddress => ("noEmailAddress", vec![]),
            SetupError::AccountExists => ("accountExists", vec![]),
            SetupError::UnknownAccount => ("unknownAccount", vec![]),
            SetupError::Server(_) => ("server", vec![]),
            SetupError::Keyring(_) => ("keyring", vec![]),
            SetupError::Store(_) => ("store", vec![]),
        };
        Self {
            kind,
            message,
            tried,
        }
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Preview {
    url: String,
    via: &'static str,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Added {
    id: i64,
    url: String,
    calendars: Vec<String>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Account {
    id: i64,
    email_address: String,
    url: String,
    username: String,
    calendars: u32,
    needs_login: bool,
    unsynced_changes: u32,
}

type Shared<'a> = State<'a, Arc<Accounts>>;

/// Runs blocking core work (HTTP, keyring, SQLite) off the async runtime.
async fn blocking<T: Send + 'static>(
    accounts: &Shared<'_>,
    work: impl FnOnce(&Accounts) -> Result<T, Failure> + Send + 'static,
) -> Result<T, Failure> {
    let accounts = Arc::clone(accounts);
    spawn_blocking(move || work(&accounts))
        .await
        .map_err(|err| Failure {
            kind: "internal",
            message: err.to_string(),
            tried: vec![],
        })?
}

#[tauri::command]
pub async fn preview_account_setup(accounts: Shared<'_>, form: Form) -> Result<Preview, Failure> {
    blocking(&accounts, move |a| {
        let preview = a.setup.preview(&form.into())?;
        let via = match preview.via {
            Via::WellKnown => "wellKnown",
            Via::Input => "input",
            Via::KnownProvider => "knownProvider",
            Via::Advanced => "advanced",
        };
        Ok(Preview {
            url: preview.url,
            via,
        })
    })
    .await
}

#[tauri::command]
pub async fn add_account(
    accounts: Shared<'_>,
    background: crate::sync::SharedSync<'_>,
    form: Form,
    url: String,
    password: String,
) -> Result<Added, Failure> {
    let added = blocking(&accounts, move |a| {
        let added = a.setup.add(a.store()?, &form.into(), &url, &password)?;
        Ok(Added {
            id: added.id.raw(),
            url: added.url,
            calendars: added.calendars,
        })
    })
    .await?;
    // The initial sync, in the background: the new Account's Calendars
    // have no Events until it runs.
    background.queue_account(
        AccountId::from_raw(added.id),
        crate::sync::Trigger {
            authorized: true,
            ..Default::default()
        },
    );
    Ok(added)
}

#[tauri::command]
pub async fn list_accounts(accounts: Shared<'_>) -> Result<Vec<Account>, Failure> {
    blocking(&accounts, |a| {
        Ok(a.setup
            .accounts(a.store()?)?
            .into_iter()
            .map(|stored| Account {
                id: stored.id.raw(),
                email_address: stored.account.email_address,
                url: stored.account.base_url,
                username: stored.account.username,
                calendars: stored.calendars,
                needs_login: stored.needs_login,
                unsynced_changes: stored.unsynced_changes,
            })
            .collect())
    })
    .await
}

#[tauri::command]
pub async fn log_in_again(
    accounts: Shared<'_>,
    background: crate::sync::SharedSync<'_>,
    id: i64,
    password: String,
) -> Result<(), Failure> {
    blocking(&accounts, move |a| {
        Ok(a.setup
            .log_in_again(a.store()?, AccountId::from_raw(id), &password)?)
    })
    .await?;
    // Sync again now that the login works (clears the needs-login mark).
    // Forced reconcile: startup's forced pass skipped this Account while
    // it needed login, so the deleted-event safety net is still owed.
    background.queue_account(
        AccountId::from_raw(id),
        crate::sync::Trigger {
            force_reconcile: true,
            authorized: true,
        },
    );
    Ok(())
}

#[tauri::command]
pub async fn remove_account(app: AppHandle, accounts: Shared<'_>, id: i64) -> Result<(), Failure> {
    blocking(&accounts, move |a| {
        Ok(a.setup
            .remove(&mut lock(a.store()?), AccountId::from_raw(id))?)
    })
    .await?;
    // The removed Account took its Calendars with it: every view re-reads
    // the list, which may now be empty (the week then says No Calendars).
    crate::calendar::announce(&app, Vec::new());
    Ok(())
}
