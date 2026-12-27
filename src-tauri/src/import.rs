// Copyright 2026 hrzlgnm
// SPDX-License-Identifier: MIT

//! Importing `.ics` files (issue #359): the shell's queue of files the desktop
//! opened, the commands that preview and import them, and the pure helpers
//! that tell a file argument from a flag.
//!
//! The file's bytes cross IPC as a number array, so its encoding is decided
//! in exactly one place, the Rust iCalendar seam, whether the file came from
//! the OS or from the in-app picker.

use std::{
    path::{Path, PathBuf},
    sync::Mutex,
};

use tauri::{AppHandle, Emitter, Manager, State};
use tauri_specta::Event;
use tca_core::{
    contract::{self, ApiError, ErrorKind, ImportPreview, ImportReport},
    mutex::lock,
    store::CalendarId,
};

use crate::{
    bindings::events::IcsOpenedEvent,
    calendar,
    language::{self, Language},
    sync::SharedSync,
};

/// A file the desktop asked tca to open, read eagerly so deleting it
/// afterwards still imports.
#[derive(specta::Type, Clone, Debug, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct OpenedIcs {
    pub name: String,
    /// Its bytes, or `None` with `problem` saying why they could not be read.
    pub bytes: Option<Vec<u8>>,
    pub problem: Option<String>,
}

/// The path a file was opened from, while it waits: a second launch with the
/// same file must not queue it twice. Taken files have no path any more.
struct Waiting {
    path: Option<PathBuf>,
    file: OpenedIcs,
}

/// Files opened and not yet drained by the frontend, in arrival order.
#[derive(Default)]
pub struct IcsQueue {
    waiting: Mutex<Vec<Waiting>>,
}

impl IcsQueue {
    /// Queues one file unless the same path still waits. Returns whether it
    /// was queued.
    fn push(&self, path: Option<PathBuf>, file: OpenedIcs) -> bool {
        let mut waiting = lock(&self.waiting);
        if let Some(path) = &path
            && waiting
                .iter()
                .any(|entry| entry.path.as_deref() == Some(path.as_path()))
        {
            return false;
        }
        waiting.push(Waiting { path, file });
        true
    }

    /// Every waiting file, oldest first, leaving the queue empty.
    fn take(&self) -> Vec<OpenedIcs> {
        let mut waiting = lock(&self.waiting);
        std::mem::take(&mut *waiting)
            .into_iter()
            .map(|entry| entry.file)
            .collect()
    }
}

/// Whether a path is an iCalendar file to import: an existing regular file
/// named `.ics` or `.ical`, whatever the case.
fn is_ics_file(path: &Path) -> bool {
    path.is_file()
        && path.extension().is_some_and(|ext| {
            ext.to_str().is_some_and(|ext| {
                ext.eq_ignore_ascii_case("ics") || ext.eq_ignore_ascii_case("ical")
            })
        })
}

/// The files among a launch's arguments: existing iCalendar files, relative
/// paths resolved against `cwd`. The first argument is the executable's own
/// path, and flags (`--hidden`) are never files. Paths are canonicalized, so
/// the same file spelled `sub/../event.ics` or `event.ics` dedupes as one.
pub fn ics_paths(args: impl IntoIterator<Item = String>, cwd: &Path) -> Vec<PathBuf> {
    let mut args = args.into_iter();
    args.next();
    args.filter(|arg| !arg.starts_with('-'))
        .map(|arg| cwd.join(arg))
        .filter(|path| is_ics_file(path))
        .map(canonical)
        .collect()
}

/// One spelling per file, so the queue's dedup sees `sub/../event.ics` and
/// `event.ics` as one. A path that can't be resolved stays as given: the
/// read that follows explains why.
fn canonical(path: PathBuf) -> PathBuf {
    std::fs::canonicalize(&path).unwrap_or(path)
}

/// The files among opened URLs: only `file:` URLs are files.
#[cfg(any(target_os = "macos", test))]
pub fn url_paths(urls: impl IntoIterator<Item = tauri::Url>) -> Vec<PathBuf> {
    urls.into_iter()
        .filter_map(|url| url.to_file_path().ok())
        .map(canonical)
        .collect()
}

fn read_file(path: &Path, language: Language) -> OpenedIcs {
    let name = path
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| path.display().to_string());
    match std::fs::read(path) {
        Ok(bytes) => OpenedIcs {
            name,
            bytes: Some(bytes),
            problem: None,
        },
        Err(err) => OpenedIcs {
            name,
            bytes: None,
            problem: Some(language.unreadable_file(&err)),
        },
    }
}

/// Queues every path the desktop opened and tells the frontend. Returns
/// whether anything was queued. Files arriving before the webview listens are
/// kept: the frontend drains the queue with [`take_opened_ics`] after it
/// subscribes, the same replay as sync outcomes.
pub fn queue_paths<R: tauri::Runtime>(
    app: &AppHandle<R>,
    paths: impl IntoIterator<Item = PathBuf>,
) -> bool {
    let Some(queue) = app.try_state::<IcsQueue>() else {
        return false;
    };
    let mut queued = false;
    for path in paths {
        if queue.push(Some(path.clone()), read_file(&path, language::current(app))) {
            queued = true;
        }
    }
    if queued {
        // Not the typed emit: the single-instance callback can run before
        // `mount_events`, and the registry's absence would panic. NAME is
        // still the generated event's, so the name cannot drift.
        let _ = app.emit(IcsOpenedEvent::NAME, ());
    }
    queued
}

/// Queues the iCalendar files among a launch's arguments.
pub fn queue_launch_args<R: tauri::Runtime>(
    app: &AppHandle<R>,
    args: impl IntoIterator<Item = String>,
    cwd: &Path,
) -> bool {
    queue_paths(app, ics_paths(args, cwd))
}

/// [`queue_paths`] for the URLs a macOS `Opened` event carries.
#[cfg(target_os = "macos")]
pub fn queue_urls<R: tauri::Runtime>(
    app: &AppHandle<R>,
    urls: impl IntoIterator<Item = tauri::Url>,
) -> bool {
    queue_paths(app, url_paths(urls))
}

/// Reads an `.ics` file and answers what it would import, writing nothing.
/// The parse runs off the main thread: a large file must not freeze the window.
#[tauri::command]
pub async fn preview_ics_import(
    content: Vec<u8>,
    display_zone: String,
) -> Result<ImportPreview, ApiError> {
    tauri::async_runtime::spawn_blocking(move || {
        contract::preview_ics_import(&content, &display_zone)
    })
    .await
    .map_err(|err| ApiError::new(ErrorKind::Internal, err.to_string()))?
}

/// Imports an `.ics` file's Events into one Calendar as Pending Creates.
#[tauri::command]
pub async fn import_ics<R: tauri::Runtime>(
    app: AppHandle<R>,
    accounts: calendar::Shared<'_>,
    background: SharedSync<'_, R>,
    calendar_id: i64,
    content: Vec<u8>,
    display_zone: String,
) -> Result<ImportReport, ApiError> {
    let result = calendar::with_store(&accounts, move |store| {
        contract::import_ics(store, calendar_id, &content, &display_zone)
    })
    .await?;
    // A file whose every Event was already there queued nothing: no view
    // changed, and a push would find no Pending change.
    if !result.imported.is_empty() {
        calendar::announce(&app, vec![calendar_id]);
        background.queue_calendar(CalendarId::from_raw(calendar_id));
    }
    Ok(result)
}

/// Drains the files opened since the frontend last asked.
#[tauri::command]
pub fn take_opened_ics(queue: State<'_, IcsQueue>) -> Vec<OpenedIcs> {
    queue.take()
}

#[cfg(test)]
mod tests {
    use std::{fs, path::Path};

    use super::{ics_paths, url_paths};

    #[test]
    fn only_existing_ics_files_count() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        fs::create_dir(root.join("folder.ics")).unwrap();
        fs::write(root.join("event.ics"), "BEGIN:VCALENDAR").unwrap();
        fs::write(root.join("EVENT.ICAL"), "BEGIN:VCALENDAR").unwrap();
        fs::write(root.join("notes.txt"), "text").unwrap();
        let args = |list: &[&str]| list.iter().map(|arg| arg.to_string()).collect::<Vec<_>>();
        let names = |paths: Vec<std::path::PathBuf>| {
            paths
                .into_iter()
                .map(|path| path.file_name().unwrap().to_string_lossy().into_owned())
                .collect::<Vec<_>>()
        };

        let found = ics_paths(
            args(&[
                "/usr/bin/tca",
                "--hidden",
                "event.ics",
                "EVENT.ICAL",
                "notes.txt",
                "folder.ics",
                "missing.ics",
            ]),
            root,
        );
        assert_eq!(names(found), ["event.ics", "EVENT.ICAL"]);

        // The executable's own path never counts, even with an .ics name.
        let exe = root.join("tca.ics");
        fs::write(&exe, "binary").unwrap();
        let found = ics_paths(args(&[exe.to_str().unwrap()]), root);
        assert!(found.is_empty());

        // The same file spelled through `..` is the same waiting file.
        fs::create_dir(root.join("sub")).unwrap();
        let found = ics_paths(args(&["/usr/bin/tca", "sub/../event.ics"]), root);
        assert_eq!(found, [fs::canonicalize(root.join("event.ics")).unwrap()]);

        // Absolute paths ignore the working directory.
        let found = ics_paths(
            args(&["/usr/bin/tca", root.join("event.ics").to_str().unwrap()]),
            Path::new("/"),
        );
        assert_eq!(names(found), ["event.ics"]);
    }

    #[test]
    fn only_file_urls_become_paths() {
        let urls = [
            "file:///home/me/invite.ics",
            "https://example.org/invite.ics",
            "mailto:me@example.org",
        ]
        .into_iter()
        .map(|url| url.parse().unwrap());
        assert_eq!(
            url_paths(urls),
            [std::path::PathBuf::from("/home/me/invite.ics")]
        );
    }
}
