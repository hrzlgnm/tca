// Copyright 2026 hrzlgnm
// SPDX-License-Identifier: MIT

//! The one logging facade (ADR 0001): structured records built only from an
//! allowlist of fields, emitted into the single sink the shell owns.
//!
//! Redaction is by construction, not by filtering. A [`Field`] can hold a
//! closed kind, an HTTP status, a count, a size, a duration, a flag or a
//! local numeric id, and a [`Record`]'s operation is a `&'static str` that
//! only ever names an operation. No variant can carry an Event title, an
//! Account URL, a href, a token or a password, so no code path can leak one
//! by forgetting to redact it.

use std::{
    cell::{Cell, RefCell},
    fmt,
    sync::{Arc, OnceLock},
};

/// How loud a record is. A closed set: the filter and the sink match on it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Level {
    Error,
    Warn,
    Info,
    Debug,
    Trace,
}

impl Level {
    pub const ALL: [Level; 5] = [
        Level::Error,
        Level::Warn,
        Level::Info,
        Level::Debug,
        Level::Trace,
    ];

    pub const fn name(self) -> &'static str {
        match self {
            Level::Error => "error",
            Level::Warn => "warn",
            Level::Info => "info",
            Level::Debug => "debug",
            Level::Trace => "trace",
        }
    }

    /// The level a directive names, case-insensitively.
    pub fn parse(text: &str) -> Option<Self> {
        Self::ALL
            .into_iter()
            .find(|level| level.name().eq_ignore_ascii_case(text.trim()))
    }
}

impl fmt::Display for Level {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.name())
    }
}

/// What part of tca a record is about. A closed set, so the filter can name
/// each one and the frontend forwarder can validate against it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Category {
    Startup,
    Store,
    Account,
    Discovery,
    Sync,
    Mutation,
    Pending,
    Reminder,
    Tracking,
    Frontend,
    Command,
    Panic,
}

impl Category {
    pub const ALL: [Category; 12] = [
        Category::Startup,
        Category::Store,
        Category::Account,
        Category::Discovery,
        Category::Sync,
        Category::Mutation,
        Category::Pending,
        Category::Reminder,
        Category::Tracking,
        Category::Frontend,
        Category::Command,
        Category::Panic,
    ];

    pub const fn name(self) -> &'static str {
        match self {
            Category::Startup => "startup",
            Category::Store => "store",
            Category::Account => "account",
            Category::Discovery => "discovery",
            Category::Sync => "sync",
            Category::Mutation => "mutation",
            Category::Pending => "pending",
            Category::Reminder => "reminder",
            Category::Tracking => "tracking",
            Category::Frontend => "frontend",
            Category::Command => "command",
            Category::Panic => "panic",
        }
    }

    /// The category a directive names, case-insensitively.
    pub fn parse(text: &str) -> Option<Self> {
        Self::ALL
            .into_iter()
            .find(|category| category.name().eq_ignore_ascii_case(text.trim()))
    }
}

impl fmt::Display for Category {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.name())
    }
}

/// The operation a record is about, as a name. Only `&'static str` can be
/// one: a value read at runtime (a title, a URL) is not a `'static` string,
/// so it cannot become an operation name by mistake.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Operation(&'static str);

impl Operation {
    pub const STARTUP: Self = Self::new("startup");
    pub const STORE_OPEN: Self = Self::new("store_open");
    pub const ACCOUNT_PREVIEW: Self = Self::new("account_preview");
    pub const ACCOUNT_ADD: Self = Self::new("account_add");
    pub const ACCOUNT_LOGIN: Self = Self::new("account_login");
    pub const ACCOUNT_REMOVE: Self = Self::new("account_remove");
    pub const DISCOVERY: Self = Self::new("discovery");
    pub const SYNC_RUN: Self = Self::new("sync_run");
    pub const SYNC_PUSH: Self = Self::new("sync_push");
    pub const SYNC_PULL: Self = Self::new("sync_pull");
    pub const SYNC_RECONCILE: Self = Self::new("sync_reconcile");
    pub const SYNC_CONFLICT: Self = Self::new("sync_conflict");
    pub const MUTATION: Self = Self::new("mutation");
    pub const PENDING: Self = Self::new("pending");
    pub const REMINDER: Self = Self::new("reminder");
    pub const TRACKING: Self = Self::new("tracking");
    pub const COMMAND: Self = Self::new("command");
    pub const FRONTEND: Self = Self::new("frontend");
    pub const PANIC: Self = Self::new("panic");

    /// A name written in the source. Never pass runtime text: it does not
    /// have the `'static` lifetime, and a leaked value would defeat the
    /// allowlist.
    pub const fn new(name: &'static str) -> Self {
        Self(name)
    }

    pub const fn name(self) -> &'static str {
        self.0
    }
}

impl fmt::Display for Operation {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.0)
    }
}

/// One allowlisted field of a record. Every variant is a kind, a code, a
/// number, a size, a duration or a flag; none can hold free text.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Field {
    /// A closed error kind, named by the type that owns it.
    Kind(&'static str),
    /// An HTTP status code.
    Status(u16),
    /// A named count.
    Count(&'static str, u64),
    /// A named byte size.
    Bytes(&'static str, u64),
    /// A named duration in milliseconds.
    Millis(&'static str, u64),
    /// A named boolean flag.
    Flag(&'static str, bool),
    /// A named local numeric id (Account, Calendar, Pending change, entry).
    Id(&'static str, i64),
}

impl fmt::Display for Field {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Field::Kind(kind) => write!(f, "kind={kind}"),
            Field::Status(status) => write!(f, "status={status}"),
            Field::Count(name, value) => write!(f, "{name}={value}"),
            Field::Bytes(name, value) => write!(f, "{name}={value}B"),
            Field::Millis(name, value) => write!(f, "{name}={value}ms"),
            Field::Flag(name, value) => write!(f, "{name}={value}"),
            Field::Id(name, value) => write!(f, "{name}={value}"),
        }
    }
}

/// One structured log record: safe by construction, never user content.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Record {
    pub at: jiff::Timestamp,
    pub level: Level,
    pub category: Category,
    pub operation: Operation,
    /// The operation this record belongs to, minted per command or worker
    /// run; 0 when there is none.
    pub operation_id: u64,
    pub fields: Vec<Field>,
}

impl Record {
    pub fn new(level: Level, category: Category, operation: Operation) -> Self {
        Self {
            at: jiff::Timestamp::now(),
            level,
            category,
            operation,
            operation_id: current_operation_id(),
            fields: Vec::new(),
        }
    }

    pub fn field(mut self, field: Field) -> Self {
        self.fields.push(field);
        self
    }

    /// Attaches a correlation id explicitly, for a record emitted on behalf
    /// of an operation running elsewhere.
    pub fn operation_id(mut self, id: u64) -> Self {
        self.operation_id = id;
        self
    }

    /// Hands the record to the sink: the capturing one in tests, else the
    /// shell's. Emitting never fails the operation being logged.
    pub fn emit(self) {
        emit(&self);
    }
}

impl fmt::Display for Record {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "{} {:<5} {} {}",
            self.at, self.level, self.category, self.operation
        )?;
        if self.operation_id != 0 {
            write!(f, " op={}", self.operation_id)?;
        }
        for field in &self.fields {
            write!(f, " {field}")?;
        }
        Ok(())
    }
}

/// Where records go. The shell owns the one real sink; tests capture with
/// their own.
pub trait Sink: Send + Sync + 'static {
    fn record(&self, record: &Record);
}

/// The process-wide sink, installed once by the shell at startup.
static GLOBAL: OnceLock<Box<dyn Sink>> = OnceLock::new();

thread_local! {
    /// The sinks a test installed for its own thread, innermost last: they
    /// take precedence over the global one so tests never touch it.
    static CAPTURE: RefCell<Vec<Arc<dyn Sink>>> = const { RefCell::new(Vec::new()) };
    static OPERATION: Cell<u64> = const { Cell::new(0) };
}

/// Installs the process-wide sink. Only the shell does this, once; a second
/// install is refused rather than silently replacing the first.
pub fn install_global(sink: impl Sink) -> Result<(), AlreadyInstalled> {
    GLOBAL.set(Box::new(sink)).map_err(|_| AlreadyInstalled)
}

#[derive(Debug, PartialEq, Eq)]
pub struct AlreadyInstalled;

impl fmt::Display for AlreadyInstalled {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("a logging sink is already installed")
    }
}

impl std::error::Error for AlreadyInstalled {}

/// Sends a record to the innermost installed sink. With none, it is dropped:
/// logging is best-effort and never fails its caller.
pub fn emit(record: &Record) {
    let captured = CAPTURE.with(|stack| stack.borrow().last().cloned());
    if let Some(sink) = captured {
        sink.record(record);
        return;
    }
    if let Some(sink) = GLOBAL.get() {
        sink.record(record);
    }
}

struct CollectingSink(Arc<std::sync::Mutex<Vec<Record>>>);

impl Sink for CollectingSink {
    fn record(&self, record: &Record) {
        if let Ok(mut records) = self.0.lock() {
            records.push(record.clone());
        }
    }
}

/// Runs `f` with a capturing sink on this thread and returns what it
/// emitted. The seam every logging test asserts through; the core never
/// installs a subscriber of its own.
#[doc(hidden)]
pub fn capture<T>(f: impl FnOnce() -> T) -> (T, Vec<Record>) {
    let records = Arc::new(std::sync::Mutex::new(Vec::new()));
    let sink: Arc<dyn Sink> = Arc::new(CollectingSink(Arc::clone(&records)));
    let guard = CaptureGuard::push(sink);
    let value = f();
    drop(guard);
    let records = records
        .lock()
        .map(|records| records.clone())
        .unwrap_or_default();
    (value, records)
}

struct CaptureGuard;

impl CaptureGuard {
    fn push(sink: Arc<dyn Sink>) -> Self {
        CAPTURE.with(|stack| stack.borrow_mut().push(sink));
        Self
    }
}

impl Drop for CaptureGuard {
    fn drop(&mut self) {
        CAPTURE.with(|stack| {
            stack.borrow_mut().pop();
        });
    }
}

/// Mints a correlation id for one command invocation or worker run.
pub fn next_operation_id() -> u64 {
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
    NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
}

/// The operation id records on this thread carry, or 0.
pub fn current_operation_id() -> u64 {
    OPERATION.with(Cell::get)
}

/// Runs `f` as part of operation `id`, restoring the previous one after.
pub fn with_operation<T>(id: u64, f: impl FnOnce() -> T) -> T {
    let previous = OPERATION.with(|cell| cell.replace(id));
    let _guard = OperationGuard(previous);
    f()
}

struct OperationGuard(u64);

impl Drop for OperationGuard {
    fn drop(&mut self) {
        OPERATION.with(|cell| cell.set(self.0));
    }
}

/// The level filter: a default level plus per-category directives, parsed
/// from the shell's environment variable.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Filter {
    default: Level,
    directives: Vec<(Category, Level)>,
}

impl Filter {
    /// What the build logs when no variable is set: `info` in release,
    /// `debug` in debug builds.
    pub fn default_for_build(debug_build: bool) -> Self {
        Self {
            default: if debug_build {
                Level::Debug
            } else {
                Level::Info
            },
            directives: Vec::new(),
        }
    }

    /// Parses `[[category=]level][,...]`, e.g. `debug` or
    /// `sync=trace,store=warn,info`. An unknown category or level is ignored,
    /// keeping the rest; `fallback` is the level when no bare level is given.
    pub fn parse(input: &str, fallback: Level) -> Self {
        let mut filter = Self {
            default: fallback,
            directives: Vec::new(),
        };
        for directive in input.split(',') {
            let directive = directive.trim();
            if directive.is_empty() {
                continue;
            }
            match directive.split_once('=') {
                Some((category, level)) => {
                    let (Some(category), Some(level)) =
                        (Category::parse(category), Level::parse(level))
                    else {
                        continue;
                    };
                    match filter
                        .directives
                        .iter_mut()
                        .find(|(known, _)| *known == category)
                    {
                        Some(entry) => entry.1 = level,
                        None => filter.directives.push((category, level)),
                    }
                }
                None => {
                    if let Some(level) = Level::parse(directive) {
                        filter.default = level;
                    }
                }
            }
        }
        filter
    }

    pub fn default_level(&self) -> Level {
        self.default
    }

    pub fn directive(&self, category: Category) -> Option<Level> {
        self.directives
            .iter()
            .find(|(known, _)| *known == category)
            .map(|(_, level)| *level)
    }

    /// Whether a record at `level` in `category` is kept.
    pub fn enabled(&self, category: Category, level: Level) -> bool {
        level <= self.directive(category).unwrap_or(self.default)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_record_holds_only_allowlisted_fields() {
        let record = Record::new(Level::Info, Category::Sync, Operation::SYNC_RUN)
            .operation_id(7)
            .field(Field::Count("fetched", 3))
            .field(Field::Status(401))
            .field(Field::Flag("conflict", true))
            .field(Field::Id("calendar", 12));
        let line = record.to_string();
        assert!(line.contains("info"), "{line}");
        assert!(line.contains("sync sync_run"), "{line}");
        assert!(line.contains("op=7"), "{line}");
        assert!(line.contains("fetched=3"), "{line}");
        assert!(line.contains("status=401"), "{line}");
        assert!(line.contains("conflict=true"), "{line}");
        assert!(line.contains("calendar=12"), "{line}");
    }

    #[test]
    fn capture_collects_what_a_thread_emits_and_nothing_after() {
        let (_, records) = capture(|| {
            Record::new(Level::Warn, Category::Store, Operation::STORE_OPEN)
                .field(Field::Kind("sqlite"))
                .emit();
            Record::new(Level::Trace, Category::Sync, Operation::SYNC_PULL)
                .field(Field::Count("pulled", 2))
                .emit();
        });
        assert_eq!(records.len(), 2);
        assert_eq!(records[0].level, Level::Warn);
        assert_eq!(records[0].fields, vec![Field::Kind("sqlite")]);
        assert_eq!(records[1].fields, vec![Field::Count("pulled", 2)]);
    }

    #[test]
    fn a_nested_capture_sees_only_its_own_records() {
        let (_, outer) = capture(|| {
            Record::new(Level::Info, Category::Sync, Operation::SYNC_RUN).emit();
            let (_, inner) = capture(|| {
                Record::new(Level::Info, Category::Sync, Operation::SYNC_PUSH).emit();
            });
            assert_eq!(inner.len(), 1);
            Record::new(Level::Info, Category::Sync, Operation::SYNC_PULL).emit();
        });
        assert_eq!(outer.len(), 2);
    }

    #[test]
    fn an_operation_id_spans_the_records_of_one_run() {
        let id = next_operation_id();
        let (_, records) = capture(|| {
            with_operation(id, || {
                Record::new(Level::Info, Category::Sync, Operation::SYNC_PUSH).emit();
                Record::new(Level::Info, Category::Sync, Operation::SYNC_PULL).emit();
            });
            Record::new(Level::Info, Category::Sync, Operation::SYNC_RUN).emit();
        });
        assert_eq!(records[0].operation_id, id);
        assert_eq!(records[1].operation_id, id);
        assert_eq!(records[2].operation_id, 0, "outside the run again");
    }

    #[test]
    fn the_filter_keeps_a_default_and_per_category_directives() {
        let filter = Filter::parse(
            "sync=trace, store = warn , bogus=debug,nonsense,info",
            Level::Error,
        );
        assert_eq!(filter.default_level(), Level::Info);
        assert_eq!(filter.directive(Category::Sync), Some(Level::Trace));
        assert_eq!(filter.directive(Category::Store), Some(Level::Warn));
        assert_eq!(filter.directive(Category::Account), None);
        assert!(filter.enabled(Category::Sync, Level::Trace));
        assert!(filter.enabled(Category::Store, Level::Warn));
        assert!(!filter.enabled(Category::Store, Level::Info));
        assert!(!filter.enabled(Category::Account, Level::Debug));
        assert!(filter.enabled(Category::Account, Level::Info));
    }

    #[test]
    fn a_bare_level_sets_the_default_and_the_last_directive_wins() {
        let filter = Filter::parse("warn,sync=debug,sync=error", Level::Trace);
        assert_eq!(filter.default_level(), Level::Warn);
        assert_eq!(filter.directive(Category::Sync), Some(Level::Error));
    }

    #[test]
    fn an_empty_filter_is_the_build_default() {
        let filter = Filter::parse("", Level::Info);
        assert_eq!(filter.default_level(), Level::Info);
        assert!(filter.directive(Category::Sync).is_none());
    }

    #[test]
    fn levels_order_from_error_to_trace() {
        assert!(Level::Error < Level::Warn);
        assert!(Level::Warn < Level::Info);
        assert!(Level::Info < Level::Debug);
        assert!(Level::Debug < Level::Trace);
    }
}
