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
};

use tca_core::logging::{Filter, Level, Record, Sink};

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

/// Installs the sink. Best-effort: a log file that cannot be opened never
/// stops the app from starting.
pub fn init(app: &tauri::App) -> Result<(), String> {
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
pub fn log_dir(app: &tauri::App) -> PathBuf {
    app.path()
        .app_log_dir()
        .map(|dir| with_effective_identifier(&dir))
        .unwrap_or_else(|_| PathBuf::from(LOG_FILE))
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

/// The installed sink: filters, formats and hands the line to the writer.
struct FileSink {
    filter: Filter,
    lines: mpsc::SyncSender<String>,
}

impl FileSink {
    fn start(path: PathBuf, filter: Filter, max_bytes: u64, keep: usize) -> Result<Self, String> {
        let (lines, queue) = mpsc::sync_channel(QUEUE);
        let mut file = RotatingFile::new(path, max_bytes, keep);
        thread::Builder::new()
            .name("tca-log".into())
            .spawn(move || {
                for line in queue {
                    file.write_line(&line);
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
        // A full queue or a gone writer drops the line: logging never
        // blocks the operation it describes.
        let _ = self.lines.try_send(record.to_string());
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
        let bytes = line.len() as u64 + 1;
        if self.file.is_none() {
            self.open();
        }
        if self.written + bytes > self.max_bytes && self.written > 0 {
            self.rotate();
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

    fn rotate(&mut self) {
        self.file = None;
        let old = |n: usize| shifted(&self.path, n);
        let _ = fs::remove_file(old(self.keep));
        for n in (1..self.keep).rev() {
            let _ = fs::rename(old(n), old(n + 1));
        }
        if self.keep > 0 {
            let _ = fs::rename(&self.path, old(1));
        } else {
            let _ = fs::remove_file(&self.path);
        }
        self.written = 0;
        self.open();
    }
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
    fn a_line_longer_than_the_cap_still_gets_written_whole() {
        let dir = tempfile::tempdir().unwrap();
        let base = dir.path().join(LOG_FILE);
        let mut file = RotatingFile::new(base.clone(), 10, 1);
        file.write_line("a line far longer than the cap");
        let written = fs::read_to_string(&base).unwrap();
        assert!(written.contains("far longer"), "{written}");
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
}
