// Copyright 2026 hrzlgnm
// SPDX-License-Identifier: MIT

//! Account setup commands (ADR 0007): two-phase setup, listing, re-login and
//! removal. The password crosses IPC once, as an input, and is never returned.

use std::sync::{Arc, Mutex};

use serde::{Deserialize, Serialize};
use tauri::{AppHandle, State, async_runtime::spawn_blocking};
use tca_core::{
    account::{AccountSetup, SetupForm, Via, set_alias_addresses},
    contract::{ApiError, ErrorKind},
    mutex::lock,
    store::{AccountId, Store},
    tracking::clockodo::TimeTracker,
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
    pub(crate) fn store(&self) -> Result<&Mutex<Store>, ApiError> {
        self.store
            .as_ref()
            .map_err(|message| ApiError::new(ErrorKind::Internal, message.clone()))
    }
}

#[derive(specta::Type, Deserialize)]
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

#[derive(specta::Type, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Preview {
    url: String,
    via: &'static str,
}

#[derive(specta::Type, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Added {
    id: i64,
    url: String,
    calendars: Vec<String>,
}

#[derive(specta::Type, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Account {
    id: i64,
    email_address: String,
    /// The addresses the user added by hand, in order.
    alias_addresses: Vec<String>,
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
    work: impl FnOnce(&Accounts) -> Result<T, ApiError> + Send + 'static,
) -> Result<T, ApiError> {
    let accounts = Arc::clone(accounts);
    spawn_blocking(move || work(&accounts))
        .await
        .map_err(|err| ApiError::new(ErrorKind::Internal, err.to_string()))?
}

#[tauri::command]
pub async fn preview_account_setup(accounts: Shared<'_>, form: Form) -> Result<Preview, ApiError> {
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
pub async fn add_account<R: tauri::Runtime>(
    _app: AppHandle<R>,
    accounts: Shared<'_>,
    background: crate::sync::SharedSync<'_, R>,
    form: Form,
    url: String,
    password: String,
) -> Result<Added, ApiError> {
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
pub async fn list_accounts(accounts: Shared<'_>) -> Result<Vec<Account>, ApiError> {
    blocking(&accounts, |a| {
        Ok(a.setup
            .accounts(a.store()?)?
            .into_iter()
            .map(|stored| Account {
                id: stored.id.raw(),
                email_address: stored.account.email_address,
                alias_addresses: stored.alias_addresses,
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
pub async fn log_in_again<R: tauri::Runtime>(
    _app: AppHandle<R>,
    accounts: Shared<'_>,
    background: crate::sync::SharedSync<'_, R>,
    id: i64,
    password: String,
) -> Result<(), ApiError> {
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
pub async fn set_account_alias_addresses<R: tauri::Runtime>(
    app: AppHandle<R>,
    accounts: Shared<'_>,
    id: i64,
    aliases: Vec<String>,
) -> Result<(), ApiError> {
    blocking(&accounts, move |a| {
        Ok(set_alias_addresses(
            &lock(a.store()?),
            AccountId::from_raw(id),
            &aliases,
        )?)
    })
    .await?;
    // Who the user is decides which Events are Invitations or theirs to
    // change: every view reads its Occurrences again.
    crate::calendar::announce(&app, Vec::new());
    Ok(())
}

#[tauri::command]
pub async fn remove_account<R: tauri::Runtime>(
    app: AppHandle<R>,
    accounts: Shared<'_>,
    id: i64,
) -> Result<(), ApiError> {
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
