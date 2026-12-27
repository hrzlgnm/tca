// Copyright 2026 hrzlgnm
// SPDX-License-Identifier: MIT

//! Shared fixture for the shell's command tests: a Tauri mock-runtime app with
//! a temporary SQLite Store, an in-memory keyring and every managed state the
//! commands read, plus event capture and the core's loopback HTTP fake.

#![allow(dead_code)]

#[path = "../../core/tests/support/http.rs"]
pub mod http;

use std::{
    path::PathBuf,
    sync::{Arc, Mutex},
};

use keyring_core::{CredentialStore, mock};
use tauri::{App, AppHandle, Listener, Manager, State, Url, test::MockRuntime};
use tauri_specta::{Builder, Event, collect_events};
use tca_core::{
    account::AccountSetup,
    mutex::lock,
    store::{AccountId, CalendarId, NewAccount, Store},
    tracking::clockodo::TimeTracker,
};

use crate::{
    accounts::Accounts,
    bindings::events::{
        CalendarChangedEvent, ClockodoChangedEvent, IcsOpenedEvent, LanguageChangedEvent,
        OpenOccurrenceEvent, OpenRemindersEvent, PendingChangedEvent, StartupRemindersReadyEvent,
        SyncOutcomeEvent, SyncStatusChangedEvent, TimeEntriesChangedEvent, UndoStateChangedEvent,
    },
    import::IcsQueue,
    language::ActiveLanguage,
    reminders::ReminderRuntime,
    spell::SpellConfig,
    sync::BackgroundSync,
};

pub const APP_ID: &str = "com.github.hrzlgnm.tca.test";

/// One event the shell emitted, as a listener saw it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SeenEvent {
    pub name: String,
    pub payload: String,
}

/// A built mock-runtime Tauri app holding all the state the command layer
/// expects.
pub struct Shell {
    pub _dir: tempfile::TempDir,
    pub app: App<MockRuntime>,
    pub accounts: Arc<Accounts>,
    pub background: Arc<BackgroundSync<MockRuntime>>,
    pub keyring: Arc<CredentialStore>,
    pub reminder_runtime: Arc<ReminderRuntime>,
    pub events: Arc<Mutex<Vec<SeenEvent>>>,
}

impl Shell {
    pub fn new() -> Self {
        Self::build(
            Url::parse("http://127.0.0.1:9/api/").unwrap(),
            true,
            SpellConfig::default(),
        )
    }

    /// A fixture whose Clockodo client points at `base`.
    pub fn with_clockodo_base(base: Url) -> Self {
        Self::build(base, true, SpellConfig::default())
    }

    /// A fixture with a local-model spell configuration.
    pub fn with_spell(config: SpellConfig) -> Self {
        Self::build(Url::parse("http://127.0.0.1:9/api/").unwrap(), true, config)
    }

    /// A fixture whose Store failed to open: every command that reads it maps
    /// the failure to an internal error.
    pub fn broken_store() -> Self {
        Self::build(
            Url::parse("http://127.0.0.1:9/api/").unwrap(),
            false,
            SpellConfig::default(),
        )
    }

    fn build(base: Url, open_store: bool, spell: SpellConfig) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let db_path = dir.path().join("tca.db");
        let keyring: Arc<CredentialStore> = mock::Store::new().unwrap();
        let active = ActiveLanguage::from_system();
        let store: Result<Mutex<Store>, String> = if open_store {
            let store = Mutex::new(Store::open(&db_path).expect("open test store"));
            active.load(&store);
            Ok(store)
        } else {
            Err("the test store could not be opened".to_owned())
        };
        let runtime = Arc::new(ReminderRuntime::new());
        let accounts = Arc::new(Accounts {
            setup: AccountSetup::new(Some(Arc::clone(&keyring)), APP_ID),
            tracker: TimeTracker::new(Some(Arc::clone(&keyring)), base, APP_ID),
            store,
        });
        let app = tauri::test::mock_builder()
            .plugin(tauri_plugin_notification::init())
            .manage(IcsQueue::default())
            .manage(active)
            .manage(spell)
            .manage(Arc::clone(&runtime))
            .manage(Arc::clone(&accounts))
            .build(tauri::test::mock_context(tauri::test::noop_assets()))
            .expect("build mock Tauri app");
        let background = BackgroundSync::new(app.handle().clone(), Arc::clone(&accounts));
        app.manage(Arc::clone(&background));
        mount_events(&app);
        let events = Arc::new(Mutex::new(Vec::new()));
        for name in ALL_EVENTS {
            let sink = Arc::clone(&events);
            app.listen_any(*name, move |event| {
                sink.lock().unwrap().push(SeenEvent {
                    name: (*name).to_owned(),
                    payload: event.payload().to_owned(),
                });
            });
        }
        Self {
            _dir: dir,
            app,
            accounts,
            background,
            keyring,
            reminder_runtime: runtime,
            events,
        }
    }

    pub fn handle(&self) -> AppHandle<MockRuntime> {
        self.app.handle().clone()
    }

    pub fn store(&self) -> &Mutex<Store> {
        self.accounts.store().expect("test store is open")
    }

    pub fn with_store<T>(&self, work: impl FnOnce(&mut Store) -> T) -> T {
        work(&mut lock(self.store()))
    }

    pub fn state<T: Send + Sync + 'static>(&self) -> State<'_, T> {
        self.app.state::<T>()
    }

    pub fn account_state(&self) -> State<'_, Arc<Accounts>> {
        self.app.state::<Arc<Accounts>>()
    }

    pub fn background_state(&self) -> State<'_, Arc<BackgroundSync<MockRuntime>>> {
        self.app.state::<Arc<BackgroundSync<MockRuntime>>>()
    }

    pub fn reminder_state(&self) -> State<'_, Arc<ReminderRuntime>> {
        self.app.state::<Arc<ReminderRuntime>>()
    }

    pub fn active_language(&self) -> State<'_, ActiveLanguage> {
        self.app.state::<ActiveLanguage>()
    }

    pub fn take_events(&self) -> Vec<SeenEvent> {
        std::mem::take(&mut *self.events.lock().unwrap())
    }

    pub fn has_event(&self, name: &str) -> bool {
        self.events
            .lock()
            .unwrap()
            .iter()
            .any(|event| event.name == name)
    }

    /// Adds an Account and stores its password in the in-memory keyring, so
    /// it does not read as needing login.
    pub fn seed_account(&self) -> AccountId {
        self.seed_account_at("http://127.0.0.1:9/")
    }

    pub fn seed_account_at(&self, base_url: &str) -> AccountId {
        let username = "me@example.org";
        let id = self
            .with_store(|store| {
                store.add_account(&NewAccount {
                    base_url: base_url.to_owned(),
                    username: username.to_owned(),
                    email_address: username.to_owned(),
                })
            })
            .unwrap();
        let account = self.with_store(|store| store.account(id).unwrap().unwrap());
        self.keyring
            .build(
                APP_ID,
                &format!("{}@{}", account.username, account.base_url),
                None,
            )
            .unwrap()
            .set_password("secret")
            .unwrap();
        id
    }

    pub fn seed_calendar(&self, account: AccountId) -> CalendarId {
        self.seed_calendar_named(account, "/cal/work/", "Work")
    }

    pub fn seed_calendar_named(&self, account: AccountId, href: &str, name: &str) -> CalendarId {
        self.with_store(|store| store.add_calendar(account, href, name))
            .unwrap()
    }

    pub fn seed_event(&self, calendar: CalendarId, uid: &str, ics: &str) {
        self.with_store(|store| {
            store
                .record_server_copy(
                    calendar,
                    &format!("/cal/work/{uid}.ics"),
                    Some("\"1\""),
                    ics.as_bytes(),
                )
                .unwrap()
        });
    }

    pub fn db_path(&self) -> PathBuf {
        self._dir.path().join("tca.db")
    }
}

fn mount_events(app: &App<MockRuntime>) {
    Builder::<MockRuntime>::new()
        .events(collect_events![
            CalendarChangedEvent,
            SyncStatusChangedEvent,
            SyncOutcomeEvent,
            PendingChangedEvent,
            UndoStateChangedEvent,
            TimeEntriesChangedEvent,
            ClockodoChangedEvent,
            StartupRemindersReadyEvent,
            OpenOccurrenceEvent,
            OpenRemindersEvent,
            LanguageChangedEvent,
            IcsOpenedEvent,
        ])
        .mount_events(app)
        .expect("mount events for the mock runtime");
}

/// A mock app holding the same state as [`Shell`] but no [`ReminderRuntime`],
/// so a test can start the reminder loop itself.
pub fn bare_reminder_app(accounts: Arc<Accounts>) -> App<MockRuntime> {
    let active = ActiveLanguage::from_system();
    if let Ok(store) = &accounts.store {
        active.load(store);
    }
    let app = tauri::test::mock_builder()
        .plugin(tauri_plugin_notification::init())
        .manage(IcsQueue::default())
        .manage(active)
        .manage(SpellConfig::default())
        .manage(accounts)
        .build(tauri::test::mock_context(tauri::test::noop_assets()))
        .expect("build bare mock Tauri app");
    mount_events(&app);
    app
}

/// Runs an async command on Tauri's async runtime to completion.
pub fn block<F: std::future::Future>(future: F) -> F::Output {
    tauri::async_runtime::block_on(future)
}

pub const ALL_EVENTS: &[&str] = &[
    CalendarChangedEvent::NAME,
    SyncStatusChangedEvent::NAME,
    SyncOutcomeEvent::NAME,
    PendingChangedEvent::NAME,
    UndoStateChangedEvent::NAME,
    TimeEntriesChangedEvent::NAME,
    ClockodoChangedEvent::NAME,
    StartupRemindersReadyEvent::NAME,
    OpenOccurrenceEvent::NAME,
    OpenRemindersEvent::NAME,
    LanguageChangedEvent::NAME,
    IcsOpenedEvent::NAME,
];
