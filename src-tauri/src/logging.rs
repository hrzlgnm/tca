// Copyright 2026 hrzlgnm
// SPDX-License-Identifier: MIT

//! The shell's one logging sink (ADR 0001): a size-bounded rotating file in
//! the platform log directory, filtered, written off the calling thread.
//!
//! The core only emits records; this module owns the destination and the
//! filter, and installs it once before the store, workers or UI start.

use std::{
    fs::{self, File, OpenOptions},
    io::Write,
    path::{Path, PathBuf},
    sync::mpsc,
    thread,
    time::{Duration, Instant},
};

use tauri::Manager;
use tca_core::logging::{Category, Field, Filter, Level, Operation, Record, Sink};

use crate::identity;

/// The environment variable that raises or quiets the log, with optional
/// per-category directives: `TCA_LOG=sync=trace,info`.
pub const FILTER_ENV: &str = "TCA_LOG";

const LOG_FILE: &str = "tca.log";
/// One file's cap, and how many older files are kept: eight MiB at most.
const MAX_BYTES: u64 = 2 * 1024 * 1024;
const KEEP: usize = 3;
/// How many formatted lines may wait for the writer: a full queue drops
/// records instead of blocking the operation being logged.
const QUEUE: usize = 1024;
/// How long a panic waits, in all, for its record to be written.
const PANIC_WAIT: Duration = Duration::from_secs(1);

/// Installs the panic hook and the sink. Best-effort: a log file that cannot
/// be opened never stops the app from starting.
pub fn init<R: tauri::Runtime>(app: &tauri::App<R>) -> Result<(), String> {
    // First, so a panic's text stays off stderr even when the log cannot open.
    install_panic_hook();
    let dir = log_dir(app);
    fs::create_dir_all(&dir)
        .map_err(|err| format!("cannot create the log folder {}: {err}", dir.display()))?;
    let filter = Filter::parse(
        &std::env::var(FILTER_ENV).unwrap_or_default(),
        default_level(),
    );
    let sink = FileSink::start(dir.join(LOG_FILE), filter, MAX_BYTES, KEEP)?;
    tca_core::logging::install_global(sink).map_err(|err| err.to_string())
}

/// Installs the panic hook: one structural record for a panic, never its
/// payload text. The payload is only measured; the location is the source
/// line and column plus a closed thread kind, never a path (a build path can
/// name the user).
fn install_panic_hook() {
    std::panic::set_hook(Box::new(|info| {
        let mut record = Record::new(Level::Error, Category::Panic, Operation::PANIC)
            .field(Field::Kind("panic"));
        if let Some(location) = info.location() {
            record = record
                .field(Field::Count("line", location.line().into()))
                .field(Field::Count("column", location.column().into()));
        }
        let thread = std::thread::current();
        record = record.field(Field::Text("thread", thread_kind(thread.name())));
        let payload = info.payload();
        let bytes = payload
            .downcast_ref::<&str>()
            .map(|text| text.len())
            .or_else(|| payload.downcast_ref::<String>().map(String::len))
            .unwrap_or(0);
        record.field(Field::Bytes("payload", bytes as u64)).emit();
    }));
}

/// A closed name for the panicking thread; anything else is `other`.
fn thread_kind(name: Option<&str>) -> &'static str {
    match name {
        Some("main") => "main",
        Some("tca-log") => "log",
        Some("tca-sync-schedule") => "sync_schedule",
        Some(name) if name.starts_with("tca-") => "worker",
        _ => "other",
    }
}

/// `info` in release builds, `debug` in debug builds: the filter's fallback
/// when no bare level is set.
pub fn default_level() -> Level {
    if cfg!(debug_assertions) {
        Level::Debug
    } else {
        Level::Info
    }
}

/// The log directory for the effective identifier, so a development build
/// never writes into the release app's logs.
pub fn log_dir<R: tauri::Runtime>(app: &tauri::App<R>) -> PathBuf {
    app.path()
        .app_log_dir()
        .map(|dir| with_effective_identifier(&dir))
        // Still isolated by build when the platform has no log directory:
        // a dev and a release build never share a file.
        .unwrap_or_else(|_| {
            std::env::temp_dir()
                .join(identity::effective_identifier())
                .join("logs")
        })
}

/// Replaces the configured (release) identifier in a platform path with the
/// effective one; leaf paths without it are left alone.
fn with_effective_identifier(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    let mut replaced = false;
    for component in path.components() {
        if !replaced && component.as_os_str() == identity::RELEASE_IDENTIFIER {
            out.push(identity::effective_identifier());
            replaced = true;
        } else {
            out.push(component);
        }
    }
    out
}

/// Forwards one frontend record into the same sink. The payload is
/// untrusted: every field is validated against a closed set in the core.
#[tauri::command]
pub fn forward_frontend_log(
    level: String,
    category: String,
    operation: String,
    error_kind: Option<String>,
    diagnostic_id: Option<String>,
) {
    tca_core::logging::forward(
        &level,
        &category,
        &operation,
        error_kind.as_deref(),
        diagnostic_id.as_deref(),
    );
}

/// The installed sink: filters, formats and hands the line to the writer.
struct FileSink {
    filter: Filter,
    lines: mpsc::SyncSender<Line>,
}

/// A formatted record for the writer, which drops `written` once the line is
/// in the file.
struct Line {
    text: String,
    written: Option<mpsc::Sender<()>>,
}

impl FileSink {
    fn start(path: PathBuf, filter: Filter, max_bytes: u64, keep: usize) -> Result<Self, String> {
        let (lines, queue) = mpsc::sync_channel::<Line>(QUEUE);
        let mut file = RotatingFile::new(path, max_bytes, keep);
        thread::Builder::new()
            .name("tca-log".into())
            .spawn(move || {
                for line in queue {
                    file.write_line(&line.text);
                    drop(line.written);
                }
            })
            .map_err(|err| format!("cannot start the log writer: {err}"))?;
        Ok(Self { filter, lines })
    }
}

impl Sink for FileSink {
    fn record(&self, record: &Record) {
        if !self.filter.enabled(record.category, record.level) {
            return;
        }
        let mut line = Line {
            text: record.to_string(),
            written: None,
        };
        // A full queue or a gone writer drops the line: logging never
        // blocks the operation it describes.
        if record.category != Category::Panic {
            let _ = self.lines.try_send(line);
            return;
        }
        // A panic may end the process: wait, briefly, for room in the queue
        // and for its record to be written.
        let deadline = Instant::now() + PANIC_WAIT;
        let (written, wait) = mpsc::channel();
        line.written = Some(written);
        while let Err(mpsc::TrySendError::Full(unsent)) = self.lines.try_send(line) {
            if Instant::now() >= deadline {
                return;
            }
            line = unsent;
            thread::sleep(Duration::from_millis(1));
        }
        let _ = wait.recv_timeout(deadline.saturating_duration_since(Instant::now()));
    }
}

/// One bounded log: `base` is the newest file, `base.1` … `base.keep` the
/// older ones. Rotating by size keeps the total at `max_bytes * (keep + 1)`.
struct RotatingFile {
    path: PathBuf,
    max_bytes: u64,
    keep: usize,
    file: Option<File>,
    written: u64,
}

impl RotatingFile {
    fn new(path: PathBuf, max_bytes: u64, keep: usize) -> Self {
        Self {
            path,
            max_bytes,
            keep,
            file: None,
            written: 0,
        }
    }

    fn write_line(&mut self, line: &str) {
        if self.max_bytes == 0 {
            return;
        }
        // One record never exceeds a file on its own: the cap holds even
        // for a pathological line.
        let line = fit(line, self.max_bytes.saturating_sub(1) as usize);
        let bytes = line.len() as u64 + 1;
        if self.file.is_none() {
            self.open();
        }
        // A failed rotation drops the record instead of growing the full file.
        if self.written + bytes > self.max_bytes && self.written > 0 && !self.rotate() {
            return;
        }
        if let Some(file) = self.file.as_mut() {
            // A failed write drops the line and reopens on the next one.
            if writeln!(file, "{line}")
                .and_then(|()| file.flush())
                .is_err()
            {
                self.file = None;
                return;
            }
            self.written += bytes;
        }
    }

    fn open(&mut self) {
        if let Some(dir) = self.path.parent() {
            let _ = fs::create_dir_all(dir);
        }
        match OpenOptions::new()
            .create(true)
            .append(true)
            .open(&self.path)
        {
            Ok(file) => {
                self.written = file.metadata().map(|meta| meta.len()).unwrap_or(0);
                self.file = Some(file);
            }
            Err(_) => self.file = None,
        }
    }

    /// Moves the current file aside; false when it could not, so the
    /// caller drops the record rather than writing past the cap.
    fn rotate(&mut self) -> bool {
        self.file = None;
        let old = |n: usize| shifted(&self.path, n);
        let _ = fs::remove_file(old(self.keep));
        for n in (1..self.keep).rev() {
            let _ = fs::rename(old(n), old(n + 1));
        }
        let moved = if self.keep > 0 {
            fs::rename(&self.path, old(1)).is_ok()
        } else {
            fs::remove_file(&self.path).is_ok()
        };
        if !moved {
            return false;
        }
        self.written = 0;
        self.open();
        true
    }
}

/// Cuts `text` to at most `max` bytes, on a character boundary.
fn fit(text: &str, max: usize) -> &str {
    if text.len() <= max {
        return text;
    }
    let mut end = max;
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    &text[..end]
}

fn shifted(path: &Path, n: usize) -> PathBuf {
    let mut name = path.as_os_str().to_os_string();
    name.push(format!(".{n}"));
    PathBuf::from(name)
}

#[cfg(test)]
mod tests {
    use super::*;
    use tca_core::logging::{Category, Operation};

    fn record(level: Level, category: Category) -> Record {
        Record::new(level, category, Operation::SYNC_RUN)
            .field(tca_core::logging::Field::Count("pushed", 1))
    }

    #[test]
    fn the_effective_identifier_replaces_the_configured_one() {
        let configured = Path::new("/data")
            .join(identity::RELEASE_IDENTIFIER)
            .join("logs");
        let effective = with_effective_identifier(&configured);
        assert_eq!(
            effective,
            Path::new("/data")
                .join(identity::effective_identifier())
                .join("logs")
        );
        assert_eq!(
            with_effective_identifier(Path::new("/elsewhere/logs")),
            Path::new("/elsewhere/logs")
        );
    }

    #[test]
    fn rotation_keeps_the_total_bounded_and_the_newest_line() {
        let dir = tempfile::tempdir().unwrap();
        let base = dir.path().join(LOG_FILE);
        let mut file = RotatingFile::new(base.clone(), 20, 2);
        for n in 0..10 {
            file.write_line(&format!("line-{n:02}-xxxxxxxx"));
        }
        let files: Vec<_> = fs::read_dir(dir.path())
            .unwrap()
            .map(|entry| entry.unwrap().path())
            .collect();
        assert_eq!(files.len(), 3, "the base plus two kept files");
        let total: u64 = files
            .iter()
            .map(|path| fs::metadata(path).unwrap().len())
            .sum();
        assert!(total <= 20 * 3, "{total}");
        let newest = fs::read_to_string(&base).unwrap();
        assert!(newest.contains("line-09"), "{newest}");
    }

    #[test]
    fn init_creates_the_log_folder_under_the_configured_app_directory() {
        use tauri::test::{mock_builder, mock_context, noop_assets};
        use tauri::utils::config::AppDirectoriesOverride;

        let dir = tempfile::tempdir().unwrap();
        let mut context = mock_context(noop_assets());
        context.config_mut().identifier = identity::RELEASE_IDENTIFIER.into();
        context.config_mut().app.app_directories_override =
            Some(AppDirectoriesOverride::Root(dir.path().to_path_buf()));
        let app = mock_builder().build(context).unwrap();
        assert_eq!(log_dir(&app), dir.path().join("logs"));
        init(&app).unwrap();
        Record::new(Level::Info, Category::Startup, Operation::STARTUP).emit();
        let path = dir.path().join("logs").join(LOG_FILE);
        for _ in 0..100 {
            if fs::read_to_string(&path)
                .map(|written| written.contains("startup"))
                .unwrap_or(false)
            {
                return;
            }
            thread::sleep(Duration::from_millis(10));
        }
        panic!("the startup record was not written to {}", path.display());
    }

    #[test]
    fn a_line_longer_than_the_cap_is_cut_to_fit() {
        let dir = tempfile::tempdir().unwrap();
        let base = dir.path().join(LOG_FILE);
        let mut file = RotatingFile::new(base.clone(), 10, 1);
        file.write_line("a line far longer than the cap");
        let written = fs::read_to_string(&base).unwrap();
        assert_eq!(written, "a line fa\n", "never past the cap");
    }

    #[test]
    fn a_multibyte_line_is_cut_on_a_character_boundary() {
        let dir = tempfile::tempdir().unwrap();
        let base = dir.path().join(LOG_FILE);
        let mut file = RotatingFile::new(base.clone(), 8, 1);
        file.write_line("äöüßé");
        let written = fs::read_to_string(&base).unwrap();
        assert_eq!(written, "äöü\n");
    }

    #[test]
    fn a_panic_record_is_in_the_file_before_the_panic_goes_on() {
        // A fresh writer each time: without the wait, it is still starting
        // when the file is read.
        for _ in 0..20 {
            let dir = tempfile::tempdir().unwrap();
            let base = dir.path().join(LOG_FILE);
            let filter = Filter::parse("", Level::Info);
            let sink = FileSink::start(base.clone(), filter, MAX_BYTES, KEEP).unwrap();
            sink.record(&record(Level::Error, Category::Panic));
            let written = fs::read_to_string(&base).unwrap_or_default();
            assert!(written.contains("error panic"), "{written}");
        }
    }

    #[test]
    fn a_panic_record_waits_for_room_in_a_full_queue() {
        let (lines, queue) = mpsc::sync_channel(1);
        let filter = Filter::parse("", Level::Info);
        let sink = FileSink { filter, lines };
        sink.record(&record(Level::Info, Category::Sync));
        let writer = thread::spawn(move || {
            thread::sleep(Duration::from_millis(50));
            queue.iter().map(|line| line.text).collect::<Vec<_>>()
        });
        sink.record(&record(Level::Error, Category::Panic));
        drop(sink);
        let texts = writer.join().unwrap();
        assert!(texts.iter().any(|text| text.contains("error panic")));
    }

    #[test]
    fn the_sink_applies_the_filter_before_writing() {
        let dir = tempfile::tempdir().unwrap();
        let base = dir.path().join(LOG_FILE);
        let filter = Filter::parse("sync=warn", Level::Error);
        let sink = FileSink::start(base.clone(), filter, MAX_BYTES, KEEP).unwrap();
        sink.record(&record(Level::Info, Category::Sync));
        sink.record(&record(Level::Warn, Category::Sync));
        sink.record(&record(Level::Error, Category::Startup));
        drop(sink);
        // The writer thread ends with the last sender; give it a moment.
        for _ in 0..100 {
            if fs::read_to_string(&base)
                .unwrap_or_default()
                .lines()
                .count()
                == 2
            {
                break;
            }
            thread::sleep(std::time::Duration::from_millis(10));
        }
        let written = fs::read_to_string(&base).unwrap();
        let lines: Vec<_> = written.lines().collect();
        assert_eq!(lines.len(), 2, "{written}");
        assert!(lines[0].contains("warn sync"), "{written}");
        assert!(lines[1].contains("error startup"), "{written}");
    }

    #[test]
    fn a_panic_is_logged_with_the_kind_of_thread_but_neither_its_name_nor_its_text() {
        install_panic_hook();
        let logged = |name: &str| {
            thread::Builder::new()
                .name(name.into())
                .spawn(|| {
                    let (_, records) = tca_core::logging::capture(|| {
                        std::panic::catch_unwind(|| panic!("CANARY")).unwrap_err()
                    });
                    records[0].to_string()
                })
                .unwrap()
                .join()
                .unwrap()
        };
        let lines = [
            ("main", "main"),
            ("tca-log", "log"),
            ("tca-sync-schedule", "sync_schedule"),
            ("tca-CANARY", "worker"),
            ("CANARY", "other"),
        ]
        .map(|(name, kind)| (logged(name), kind));
        drop(std::panic::take_hook());
        for (line, kind) in lines {
            let fields: Vec<&str> = line.split_whitespace().collect();
            assert!(
                fields.contains(&format!("thread={kind}").as_str()),
                "{line}"
            );
            assert!(fields.contains(&"payload=6B"), "{line}");
            assert!(!line.contains("CANARY"), "{line}");
        }
    }
}
