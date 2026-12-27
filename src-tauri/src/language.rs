// Copyright 2026 hrzlgnm
// SPDX-License-Identifier: MIT

//! The language of the window, the tray and the notifications (#750). The
//! core stores the preference; this module resolves it with the operating
//! system's preferred languages into the one locale both the frontend and
//! the shell present in, and holds the shell's own messages. Text the core
//! authors stays English and passes through as it is.

use std::sync::{Arc, Mutex};

use tauri::{AppHandle, Manager, State, async_runtime::spawn_blocking};
use tauri_specta::Event;
use tca_core::{
    contract::{self, ApiError, ErrorKind, LanguagePreference, LanguageState},
    logging::{Category, Level, Operation, Record},
    mutex::lock,
    store::Store,
};

use crate::{
    accounts::Accounts, bindings::events::LanguageChangedEvent, meeting::MeetingAction, reminders,
    tray::TrayStatus,
};

const ENGLISH: &str = "en-GB";
const GERMAN: &str = "de-DE";

/// A language the shell has messages in.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Language {
    English,
    German,
}

impl Language {
    /// The language of a locale [`resolve`] returned.
    fn of(locale: &str) -> Self {
        match locale.split('-').next() {
            Some("de") => Self::German,
            _ => Self::English,
        }
    }

    /// Every message has both languages by construction: English, German.
    fn pick<'a>(self, english: &'a str, german: &'a str) -> &'a str {
        match self {
            Self::English => english,
            Self::German => german,
        }
    }

    pub fn tray_open(self) -> &'static str {
        self.pick("Open", "Öffnen")
    }

    pub fn tray_status(self, syncing: bool) -> &'static str {
        if syncing {
            self.pick("Syncing…", "Wird synchronisiert…")
        } else {
            self.pick("Idle", "Bereit")
        }
    }

    pub fn tray_sync_now(self) -> &'static str {
        self.pick("Sync now", "Jetzt synchronisieren")
    }

    pub fn tray_quit(self) -> &'static str {
        self.pick("Quit", "Beenden")
    }

    /// The display name alone when idle, or marked busy while a sync runs.
    pub fn tray_tooltip(self, display_name: &str, syncing: bool) -> String {
        if syncing {
            let state = self.pick("syncing", "wird synchronisiert");
            format!("{display_name} - {state}")
        } else {
            display_name.to_owned()
        }
    }

    pub fn snooze(self) -> &'static str {
        self.pick("Snooze", "Später erinnern")
    }

    pub fn dismiss(self) -> &'static str {
        self.pick("Dismiss", "Schließen")
    }

    pub fn join(self) -> &'static str {
        self.pick("Join", "Teilnehmen")
    }

    pub fn copy(self) -> &'static str {
        self.pick("Copy", "Kopieren")
    }

    pub fn meeting_failed(self, action: MeetingAction) -> &'static str {
        match action {
            MeetingAction::Join => self.pick(
                "Could not open the meeting",
                "Die Besprechung konnte nicht geöffnet werden",
            ),
            MeetingAction::Copy => self.pick(
                "Could not copy the meeting link",
                "Der Besprechungslink konnte nicht kopiert werden",
            ),
        }
    }

    /// As the UI words an internal failure (ADR 0025).
    pub fn internal_failure(self, reference: Option<&str>) -> String {
        let what = self.pick(
            "Something went wrong inside tca",
            "In tca ist etwas schiefgelaufen",
        );
        match reference {
            Some(reference) => {
                let label = self.pick("ref", "Ref.");
                format!("{what} ({label} {reference}).")
            }
            None => format!("{what}."),
        }
    }

    pub fn no_meeting_link(self) -> &'static str {
        self.pick(
            "This Event no longer has a meeting link",
            "Dieser Termin hat keinen Besprechungslink mehr",
        )
    }

    pub fn calendar_gone(self) -> &'static str {
        self.pick(
            "that Calendar no longer exists",
            "Diesen Kalender gibt es nicht mehr",
        )
    }

    pub fn unreadable_file(self, err: &std::io::Error) -> String {
        let what = self.pick(
            "The file can't be read",
            "Die Datei kann nicht gelesen werden",
        );
        format!("{what}: {err}")
    }

    pub fn unreadable_login_entry(self, err: &str) -> String {
        let what = self.pick(
            "tca can't read its login entry",
            "tca kann seinen Autostart-Eintrag nicht lesen",
        );
        format!("{what}: {err}")
    }

    pub fn unchanged_login_entry(self, err: &str) -> String {
        let what = self.pick(
            "tca can't change its login entry",
            "tca kann seinen Autostart-Eintrag nicht ändern",
        );
        format!("{what}: {err}")
    }

    pub fn no_data_folder(self, err: &str) -> String {
        let what = self.pick(
            "tca has no folder for its data",
            "tca hat keinen Ordner für seine Daten",
        );
        format!("{what}: {err}")
    }

    pub fn uncreatable_folder(self, dir: &str, err: &str) -> String {
        match self {
            Self::English => format!("the folder {dir} can't be created: {err}"),
            Self::German => {
                format!("Der Ordner {dir} kann nicht angelegt werden: {err}")
            }
        }
    }

    pub fn unopenable_store(self, path: &str, err: &str) -> String {
        match self {
            Self::English => format!("the calendar store {path} can't be opened: {err}"),
            Self::German => {
                format!("Der Kalenderspeicher {path} kann nicht geöffnet werden: {err}")
            }
        }
    }
}

/// The effective locale: an explicit choice's own, or for System the first
/// preferred one in a supported language, keeping its region.
fn resolve(preference: LanguagePreference, preferred: &[String]) -> String {
    match preference {
        LanguagePreference::En => ENGLISH.to_owned(),
        LanguagePreference::De => GERMAN.to_owned(),
        LanguagePreference::System => preferred
            .iter()
            .find_map(|locale| supported(locale))
            .unwrap_or_else(|| ENGLISH.to_owned()),
    }
}

/// A preferred locale as language and region, when its language is one tca
/// speaks. Scripts, variants and extensions change nothing tca shows.
fn supported(locale: &str) -> Option<String> {
    let mut parts = locale.split(['-', '_', '.', '@']);
    let (language, fallback) = match parts.next()?.to_ascii_lowercase().as_str() {
        "en" => ("en", ENGLISH),
        "de" => ("de", GERMAN),
        _ => return None,
    };
    let region = parts
        .take_while(|part| part.len() > 1)
        .find(|part| part.len() == 2 && part.bytes().all(|byte| byte.is_ascii_alphabetic()));
    Some(region.map_or_else(
        || fallback.to_owned(),
        |region| format!("{language}-{}", region.to_ascii_uppercase()),
    ))
}

/// The active language, managed on the app before anything shows text.
pub struct ActiveLanguage {
    /// The system's preferred locales as this launch found them.
    preferred: Vec<String>,
    state: Mutex<LanguageState>,
    /// Held across a whole change, so two cannot interleave their store
    /// write, labels and announcement.
    changing: Mutex<()>,
}

impl ActiveLanguage {
    pub fn from_system() -> Self {
        Self::new(sys_locale::get_locales().collect())
    }

    fn new(preferred: Vec<String>) -> Self {
        let state = LanguageState {
            preference: LanguagePreference::System,
            locale: resolve(LanguagePreference::System, &preferred),
        };
        Self {
            preferred,
            state: Mutex::new(state),
            changing: Mutex::new(()),
        }
    }

    pub fn language(&self) -> Language {
        Language::of(&lock(&self.state).locale)
    }

    /// Takes up the saved preference. One that can't be read leaves System
    /// for this session.
    pub fn load(&self, store: &Mutex<Store>) {
        match contract::get_language(&lock(store)) {
            Ok(preference) => self.activate(preference),
            Err(err) => Record::new(Level::Warn, Category::Store, Operation::new("language"))
                .with_error(&err)
                .emit(),
        }
    }

    fn state(&self) -> LanguageState {
        lock(&self.state).clone()
    }

    fn activate(&self, preference: LanguagePreference) {
        *lock(&self.state) = LanguageState {
            preference,
            locale: resolve(preference, &self.preferred),
        };
    }

    /// Saves a choice, then takes it up and announces it. A failed save
    /// changes and announces nothing.
    fn change(
        &self,
        store: &Mutex<Store>,
        preference: LanguagePreference,
        announce: impl FnOnce(&LanguageState),
    ) -> Result<LanguageState, ApiError> {
        let _changing = lock(&self.changing);
        contract::set_language(&lock(store), preference)?;
        self.activate(preference);
        let state = self.state();
        announce(&state);
        Ok(state)
    }
}

/// The language to compose a message in now.
pub fn current(app: &AppHandle) -> Language {
    app.state::<ActiveLanguage>().language()
}

/// The language preference and the locale it resolves to.
#[tauri::command]
pub fn get_language(active: State<'_, ActiveLanguage>) -> LanguageState {
    active.state()
}

/// Chooses the language of the window, tray and notifications: a local
/// preference of this installation, never written to a server.
#[tauri::command]
pub async fn set_language(
    app: AppHandle,
    accounts: State<'_, Arc<Accounts>>,
    preference: LanguagePreference,
) -> Result<LanguageState, ApiError> {
    let accounts = Arc::clone(&accounts);
    spawn_blocking(move || {
        app.state::<ActiveLanguage>()
            .change(accounts.store()?, preference, |state| {
                let language = Language::of(&state.locale);
                if reminders::register_actions(&app, language).is_err() {
                    Record::new(Level::Warn, Category::Reminder, Operation::new("language")).emit();
                }
                if let Some(tray) = app.try_state::<TrayStatus>() {
                    tray.set_language(language);
                }
                let _ = LanguageChangedEvent(state.clone()).emit(&app);
            })
    })
    .await
    .map_err(|err| ApiError::new(ErrorKind::Internal, err.to_string()))?
}

#[cfg(test)]
mod tests {
    use super::*;

    fn system(preferred: &[&str]) -> String {
        let preferred: Vec<_> = preferred.iter().map(|&locale| locale.to_owned()).collect();
        resolve(LanguagePreference::System, &preferred)
    }

    fn store() -> (tempfile::TempDir, Mutex<Store>) {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(&dir.path().join("tca.db")).unwrap();
        (dir, Mutex::new(store))
    }

    #[test]
    fn an_explicit_language_ignores_the_system() {
        let preferred = ["de-AT".to_owned()];
        assert_eq!(resolve(LanguagePreference::En, &preferred), "en-GB");
        let preferred = ["en-US".to_owned()];
        assert_eq!(resolve(LanguagePreference::De, &preferred), "de-DE");
    }

    #[test]
    fn system_takes_the_first_supported_locale_with_its_region() {
        for locale in ["de-AT", "de-CH", "de-DE", "en-US", "en-GB"] {
            assert_eq!(system(&[locale]), locale);
        }
        assert_eq!(system(&["fr-FR", "de-CH", "en-US"]), "de-CH");
        assert_eq!(system(&["de"]), "de-DE");
        assert_eq!(system(&["en"]), "en-GB");
        assert_eq!(system(&["de-Latn-AT"]), "de-AT");
        assert_eq!(system(&["en-u-ca-gregory"]), "en-GB");
    }

    #[test]
    fn system_falls_back_to_english() {
        assert_eq!(system(&["fr-FR", "C", ""]), "en-GB");
        assert_eq!(system(&[]), "en-GB");
    }

    #[test]
    fn a_change_is_saved_taken_up_and_announced() {
        let (_dir, store) = store();
        let active = ActiveLanguage::new(vec!["de-AT".into()]);
        assert_eq!(active.state().preference, LanguagePreference::System);
        assert_eq!(active.state().locale, "de-AT");

        let mut announced = None;
        let state = active
            .change(&store, LanguagePreference::En, |state| {
                announced = Some(state.clone());
            })
            .unwrap();
        assert_eq!(state.locale, "en-GB");
        assert_eq!(announced, Some(state.clone()));
        assert_eq!(active.state(), state);

        let next_launch = ActiveLanguage::new(vec!["de-AT".into()]);
        next_launch.load(&store);
        assert_eq!(next_launch.state(), state);
    }

    #[test]
    fn a_failed_save_changes_and_announces_nothing() {
        let (dir, store) = store();
        rusqlite::Connection::open(dir.path().join("tca.db"))
            .unwrap()
            .execute_batch("DROP TABLE language")
            .unwrap();
        let active = ActiveLanguage::new(vec!["en-US".into()]);
        let result = active.change(&store, LanguagePreference::De, |_| panic!("announced"));
        assert!(result.is_err());
        assert_eq!(active.state().locale, "en-US");
        // Reading fails the same way, and leaves System.
        active.load(&store);
        assert_eq!(active.state().preference, LanguagePreference::System);
    }

    #[test]
    fn labels_in_both_languages() {
        use Language::{English, German};
        let labels = |language: Language| {
            [
                language.tray_open(),
                language.tray_status(false),
                language.tray_status(true),
                language.tray_sync_now(),
                language.tray_quit(),
                language.snooze(),
                language.dismiss(),
                language.join(),
                language.copy(),
            ]
        };
        assert_eq!(
            labels(English),
            [
                "Open",
                "Idle",
                "Syncing…",
                "Sync now",
                "Quit",
                "Snooze",
                "Dismiss",
                "Join",
                "Copy"
            ]
        );
        assert_eq!(
            labels(German),
            [
                "Öffnen",
                "Bereit",
                "Wird synchronisiert…",
                "Jetzt synchronisieren",
                "Beenden",
                "Später erinnern",
                "Schließen",
                "Teilnehmen",
                "Kopieren",
            ]
        );
    }

    #[test]
    fn composed_messages_in_both_languages() {
        use Language::{English, German};
        assert_eq!(
            English.internal_failure(Some("a1")),
            "Something went wrong inside tca (ref a1)."
        );
        assert_eq!(
            German.internal_failure(Some("a1")),
            "In tca ist etwas schiefgelaufen (Ref. a1)."
        );
        assert_eq!(
            German.internal_failure(None),
            "In tca ist etwas schiefgelaufen."
        );
        assert_eq!(
            English.no_meeting_link(),
            "This Event no longer has a meeting link"
        );
        assert_eq!(
            German.no_meeting_link(),
            "Dieser Termin hat keinen Besprechungslink mehr"
        );
    }

    #[test]
    fn failures_in_both_languages() {
        use Language::{English, German};
        let messages = |language: Language| {
            [
                language.meeting_failed(MeetingAction::Join).to_owned(),
                language.meeting_failed(MeetingAction::Copy).to_owned(),
                language.calendar_gone().to_owned(),
                language.unreadable_file(&std::io::Error::other("why")),
                language.unreadable_login_entry("why"),
                language.unchanged_login_entry("why"),
                language.no_data_folder("why"),
                language.uncreatable_folder("/data", "why"),
                language.unopenable_store("/data/tca.db", "why"),
            ]
        };
        assert_eq!(
            messages(English),
            [
                "Could not open the meeting",
                "Could not copy the meeting link",
                "that Calendar no longer exists",
                "The file can't be read: why",
                "tca can't read its login entry: why",
                "tca can't change its login entry: why",
                "tca has no folder for its data: why",
                "the folder /data can't be created: why",
                "the calendar store /data/tca.db can't be opened: why",
            ]
        );
        assert_eq!(
            messages(German),
            [
                "Die Besprechung konnte nicht geöffnet werden",
                "Der Besprechungslink konnte nicht kopiert werden",
                "Diesen Kalender gibt es nicht mehr",
                "Die Datei kann nicht gelesen werden: why",
                "tca kann seinen Autostart-Eintrag nicht lesen: why",
                "tca kann seinen Autostart-Eintrag nicht ändern: why",
                "tca hat keinen Ordner für seine Daten: why",
                "Der Ordner /data kann nicht angelegt werden: why",
                "Der Kalenderspeicher /data/tca.db kann nicht geöffnet werden: why",
            ]
        );
    }
}
