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
    hash::{BuildHasher, RandomState},
    sync::{
        Arc, LazyLock, OnceLock,
        atomic::{AtomicU64, Ordering},
    },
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
    pub const STORE_VACUUM: Self = Self::new("store_vacuum");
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
/// number, a size, a duration, a flag or a fixed text; none may hold free text.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Field {
    /// A closed label: an error kind named by the type that owns it, or a
    /// state such as `queued`, `settled` or `conflicted`.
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
    /// A named numeric reference in lowercase hex, matching what the UI
    /// shows (a diagnostic reference).
    Hex(&'static str, u64),
    /// A named fixed text (app version, OS, thread kind): a literal or a
    /// constant. `&'static str` keeps ordinary runtime strings out; never
    /// leak one to get around it.
    Text(&'static str, &'static str),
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
            Field::Hex(name, value) => write!(f, "{name}={value:x}"),
            Field::Text(name, value) => write!(f, "{name}={}", truncate(value)),
        }
    }
}

/// The longest a [`Field::Text`] value may be in a record. Kinds and
/// operation names are static words and are not cut; the frontend forwarder
/// has its own, tighter caps.
pub const MAX_TEXT: usize = 64;

/// What an error may say about itself in a record: a closed kind and, when
/// it has one, an HTTP status. Never its `Display` text, which routinely
/// embeds URLs, hrefs and user values.
pub trait Sanitized {
    fn kind(&self) -> &'static str;
    fn status(&self) -> Option<u16> {
        None
    }
}

/// The allowlisted fields for an error: its kind, and its status if any.
pub fn error_fields(error: &(impl Sanitized + ?Sized)) -> Vec<Field> {
    let mut fields = vec![Field::Kind(error.kind())];
    if let Some(status) = error.status() {
        fields.push(Field::Status(status));
    }
    fields
}

/// Milliseconds since `start`, for a duration field.
pub fn millis(start: std::time::Instant) -> u64 {
    u64::try_from(start.elapsed().as_millis()).unwrap_or(u64::MAX)
}

/// Runs `f` under the current operation, minting one when there is none:
/// the records of one command or worker run then share an id.
pub fn ensure_operation<T>(f: impl FnOnce() -> T) -> T {
    if current_operation_id() != 0 {
        return f();
    }
    with_operation(next_operation_id(), f)
}

/// Runs `f`, emitting one record for its outcome with a duration field:
/// success at `success_level` with the fields `detail` derives, failure at
/// `warn` with only the error's sanitised kind and status. Returns the
/// result unchanged.
pub fn outcome<T, E: Sanitized>(
    category: Category,
    operation: Operation,
    success_level: Level,
    f: impl FnOnce() -> Result<T, E>,
    detail: impl FnOnce(&T) -> Vec<Field>,
) -> Result<T, E> {
    let start = std::time::Instant::now();
    let result = f();
    let duration = Field::Millis("duration", millis(start));
    match &result {
        Ok(value) => {
            let mut record = Record::new(success_level, category, operation).field(duration);
            for field in detail(value) {
                record = record.field(field);
            }
            record.emit();
        }
        Err(err) => Record::new(Level::Warn, category, operation)
            .with_error(err)
            .field(duration)
            .emit(),
    }
    result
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

    /// Adds an error's sanitised fields: its kind and status, never its text.
    pub fn with_error(mut self, error: &(impl Sanitized + ?Sized)) -> Self {
        self.fields.extend(error_fields(error));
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
    OPERATION_IDS.next.fetch_add(1, Ordering::Relaxed)
}

/// The ids this launch has minted: `first` up to, not including, `next`.
struct OperationIds {
    first: u64,
    next: AtomicU64,
}

static OPERATION_IDS: LazyLock<OperationIds> = LazyLock::new(|| {
    let first = first_operation_id();
    OperationIds {
        first,
        next: AtomicU64::new(first),
    }
});

/// Whether this launch minted `id`.
fn is_minted(id: u64) -> bool {
    (OPERATION_IDS.first..OPERATION_IDS.next.load(Ordering::Relaxed)).contains(&id)
}

/// Where a launch starts counting: the log outlives a launch, so counting
/// from 1 each time would give one reference to several failures. Random, 32
/// bits to keep references short, and never 0, which means no operation.
fn first_operation_id() -> u64 {
    (RandomState::new().hash_one(0) >> 32).max(1)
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

/// Validates and emits one forwarded frontend record. The webview is
/// untrusted: everything is matched against a closed set, so an unknown
/// level or category drops the record, an unknown kind or a reference this
/// launch never minted is dropped from it, and no text is ever interpolated.
pub fn forward(
    level: &str,
    category: &str,
    operation: &str,
    error_kind: Option<&str>,
    diagnostic_id: Option<&str>,
) {
    let Some(level) = Level::parse(level) else {
        return;
    };
    let Some(category) = Category::parse(category) else {
        return;
    };
    if category != Category::Frontend {
        return;
    }
    let operation = match cap(operation, 16) {
        "command" => Operation::COMMAND,
        "unhandled" => Operation::new("unhandled"),
        "update" => Operation::new("update"),
        _ => Operation::FRONTEND,
    };
    let reference = diagnostic_id
        .and_then(parse_diagnostic_id)
        .filter(|id| is_minted(*id));
    let mut record = Record::new(level, category, operation);
    if let Some(kind) = error_kind.and_then(known_error_kind) {
        record = record.field(Field::Kind(kind));
    }
    if let Some(id) = reference {
        // The same operation id as the Rust record it references: the
        // frontend and core halves of one failure line up.
        record = record.field(Field::Hex("diagnostic", id)).operation_id(id);
    }
    record.emit();
}

/// Cuts text to `max` characters, on a character boundary.
fn cap(text: &str, max: usize) -> &str {
    match text.char_indices().nth(max) {
        Some((end, _)) => &text[..end],
        None => text,
    }
}

/// Cuts text to [`MAX_TEXT`].
pub fn truncate(text: &str) -> &str {
    cap(text, MAX_TEXT)
}

/// The frontend's camelCase error kinds mapped to the closed set the records
/// use; anything else is no kind at all.
fn known_error_kind(text: &str) -> Option<&'static str> {
    use crate::api::ErrorKind;
    let kind = match cap(text, 32) {
        "validation" => ErrorKind::Validation,
        "notFound" => ErrorKind::NotFound,
        "readOnly" => ErrorKind::ReadOnly,
        "needsLogin" => ErrorKind::NeedsLogin,
        "network" => ErrorKind::Network,
        "doubleBooking" => ErrorKind::DoubleBooking,
        "staleMapping" => ErrorKind::StaleMapping,
        "alreadySynced" => ErrorKind::AlreadySynced,
        "bookingUncertain" => ErrorKind::BookingUncertain,
        "internal" => ErrorKind::Internal,
        _ => return None,
    };
    Some(kind.name())
}

/// A diagnostic reference as a record id: short lowercase hex only, so the
/// reference stays a number and never carries text.
fn parse_diagnostic_id(text: &str) -> Option<u64> {
    // Lowercase only, exactly as the shell writes it, and never a prefix of
    // a longer reference: a truncated id would name a different record.
    if text.is_empty()
        || text.len() > 16
        || !text
            .chars()
            .all(|c| c.is_ascii_digit() || ('a'..='f').contains(&c))
    {
        return None;
    }
    u64::from_str_radix(text, 16).ok()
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

// The error types of the core, each answering with a closed kind and, where
// it knows one, the HTTP status: the only way an error reaches a record.

impl Sanitized for reqwest::Error {
    fn kind(&self) -> &'static str {
        "http"
    }

    fn status(&self) -> Option<u16> {
        self.status().map(|status| status.as_u16())
    }
}

impl Sanitized for std::io::Error {
    fn kind(&self) -> &'static str {
        "io"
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
    fn each_launch_starts_its_operation_ids_elsewhere() {
        let (one, other) = (first_operation_id(), first_operation_id());
        assert_ne!(one, other);
        for id in [one, other] {
            assert!((1..=u64::from(u32::MAX)).contains(&id));
        }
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

    #[test]
    fn text_is_capped_on_a_char_boundary() {
        let long = "é".repeat(MAX_TEXT + 10);
        assert_eq!(truncate(&long).chars().count(), MAX_TEXT);
        assert_eq!(truncate("short"), "short");
    }

    /// Every user-related value the redaction list names, as a canary that
    /// would stand out if it ever reached a record.
    const CANARIES: [&str; 12] = [
        "CANARY-event-title",
        "CANARY@example.com",
        "https://alice:s3cret@cal.example.com/dav/",
        "/home/alice/.local/share/tca",
        "/calendars/alice/work/event.ics",
        "CANARY-UID-42",
        "\"CANARY-ETAG\"",
        "CANARY-sync-token",
        "CANARY Clockodo Customer",
        "CANARY time entry note",
        "CANARY-password",
        "CANARY-api-key",
    ];

    fn error_lines(canary: &str) -> Vec<String> {
        let errors: Vec<Box<dyn Sanitized>> = vec![
            Box::new(crate::api::ApiError::new(
                crate::api::ErrorKind::Internal,
                canary,
            )),
            Box::new(crate::store::StoreError::NotALocalRow(canary.to_string())),
            Box::new(crate::store::OpenError::Corrupt(canary.to_string())),
            Box::new(crate::sync::SyncError::Server(canary.to_string())),
            Box::new(crate::sync::SyncError::Store(
                crate::store::StoreError::NotALocalRow(canary.to_string()),
            )),
            Box::new(crate::account::SetupError::Server(canary.to_string())),
            Box::new(crate::account::SetupError::InvalidAddress(
                canary.to_string(),
            )),
            Box::new(crate::pending::PendingError::WrongState(canary.to_string())),
            Box::new(crate::dav::DavError::Unexpected(canary.to_string())),
            Box::new(crate::dav::DavError::BadRedirect(canary.to_string())),
        ];
        errors
            .iter()
            .map(|error| {
                Record::new(Level::Trace, Category::Sync, Operation::SYNC_RUN)
                    .with_error(&**error)
                    .to_string()
            })
            .collect()
    }

    #[test]
    fn the_whole_redaction_list_stays_out_of_records_at_maximum_verbosity() {
        // Max verbosity keeps every category at every level ...
        let filter = Filter::parse("trace", Level::Error);
        for category in Category::ALL {
            assert!(filter.enabled(category, Level::Trace));
        }
        // ... and the records it would keep still carry none of the list.
        for canary in CANARIES {
            for line in error_lines(canary) {
                assert!(!line.contains("CANARY"), "{line}");
                assert!(!line.contains("alice"), "{line}");
                assert!(!line.contains("s3cret"), "{line}");
            }
        }
    }

    #[test]
    fn the_frontend_forwarder_drops_what_is_not_allowlisted() {
        let (_, records) = capture(|| {
            forward(
                "trace",
                "frontend",
                "CANARY-operation-https://alice@example.org",
                Some("CANARY-kind"),
                Some("CANARY-not-hex"),
            )
        });
        assert_eq!(records.len(), 1, "a known level and category are kept");
        let line = records[0].to_string();
        assert!(!line.contains("CANARY"), "{line}");
        assert!(!line.contains("alice"), "{line}");
        assert!(line.contains("frontend frontend"), "{line}");
    }

    #[test]
    fn the_frontend_forwarder_keeps_a_known_kind_and_a_numeric_reference() {
        let id = next_operation_id();
        let reference = format!("{id:x}");
        let (_, records) = capture(|| {
            forward(
                "error",
                "frontend",
                "command",
                Some("notFound"),
                Some(&reference),
            )
        });
        assert_eq!(
            records[0].fields,
            vec![Field::Kind("not_found"), Field::Hex("diagnostic", id)]
        );
        assert_eq!(records[0].operation, Operation::COMMAND);
        assert_eq!(records[0].operation_id, id, "same id as the Rust record");
    }

    /// The frontend names kinds as the contract does, the log in its own
    /// style: a kind it can't place would drop out of a bug report.
    #[test]
    fn every_error_kind_the_frontend_reports_reaches_the_log() {
        for (reported, logged) in [
            ("validation", "validation"),
            ("notFound", "not_found"),
            ("readOnly", "read_only"),
            ("needsLogin", "needs_login"),
            ("network", "network"),
            ("doubleBooking", "double_booking"),
            ("staleMapping", "stale_mapping"),
            ("alreadySynced", "already_synced"),
            ("bookingUncertain", "booking_uncertain"),
            ("internal", "internal"),
        ] {
            let (_, records) =
                capture(|| forward("error", "frontend", "command", Some(reported), None));
            assert_eq!(records[0].fields, [Field::Kind(logged)], "{reported}");
        }
    }

    #[test]
    fn a_failed_update_check_is_told_from_a_failed_command() {
        let (_, records) = capture(|| forward("warn", "frontend", "update", None, None));
        assert!(records[0].to_string().contains("frontend update"));
    }

    #[test]
    fn a_malformed_diagnostic_reference_is_dropped() {
        for bad in ["4F2A", "0123456789abcdef0", "not-hex", ""] {
            let (_, records) = capture(|| forward("error", "frontend", "command", None, Some(bad)));
            assert!(records[0].fields.is_empty(), "{bad}");
        }
        // Every id the core can mint fits, up to the largest.
        assert_eq!(
            parse_diagnostic_id(&format!("{:x}", u64::MAX)),
            Some(u64::MAX)
        );
    }

    /// Well-formed is not enough: the webview must not choose a number that
    /// ends up in a log meant for sharing.
    #[test]
    fn a_reference_this_launch_never_minted_is_dropped() {
        let first = OPERATION_IDS.first;
        for id in [first - 1, u64::MAX] {
            let text = format!("{id:x}");
            let (_, records) =
                capture(|| forward("error", "frontend", "command", None, Some(&text)));
            assert!(records[0].fields.is_empty(), "{text}");
            assert_eq!(records[0].operation_id, 0, "{text}");
        }
    }

    #[test]
    fn an_unknown_level_or_category_drops_the_forwarded_record() {
        for (level, category) in [("loud", "frontend"), ("info", "sync"), ("info", "CANARY")] {
            let (_, records) = capture(|| forward(level, category, "command", None, None));
            assert!(records.is_empty(), "{level} {category}");
        }
    }

    /// Each of these can come from more than one response, or from none.
    #[test]
    fn an_error_that_lost_its_status_reports_none() {
        assert_eq!(crate::sync::SyncError::AlreadyExists.status(), None);
        assert_eq!(crate::dav::DavError::AlreadyExists.status(), None);
        assert_eq!(crate::dav::DavError::SyncUnsupported.status(), None);
        assert_eq!(crate::dav::DavError::PreconditionFailed.status(), Some(412));
    }

    #[test]
    fn an_error_logs_its_kind_and_status_but_never_its_text() {
        let record = Record::new(Level::Error, Category::Sync, Operation::SYNC_PUSH)
            .with_error(&crate::sync::SyncError::Rejected(409));
        assert_eq!(
            record.fields,
            vec![Field::Kind("rejected"), Field::Status(409)]
        );
        let record = Record::new(Level::Error, Category::Account, Operation::ACCOUNT_LOGIN)
            .with_error(&crate::account::SetupError::WrongLogin);
        assert_eq!(
            record.fields,
            vec![Field::Kind("wrong_login"), Field::Status(401)]
        );
    }
}

#[cfg(test)]
mod coverage_tests {
    use super::*;

    #[test]
    fn operations_and_installed_errors_render_their_names() {
        let operation = Operation::new("custom_operation");
        assert_eq!(operation.name(), "custom_operation");
        assert_eq!(operation.to_string(), "custom_operation");
        assert_eq!(
            AlreadyInstalled.to_string(),
            "a logging sink is already installed"
        );
    }

    #[test]
    fn build_defaults_follow_the_debug_flag() {
        assert_eq!(
            Filter::default_for_build(true).default_level(),
            Level::Debug
        );
        assert_eq!(
            Filter::default_for_build(false).default_level(),
            Level::Info
        );
    }

    #[test]
    fn ensure_operation_reuses_an_existing_operation() {
        let id = next_operation_id();
        let (_, records) = capture(|| {
            with_operation(id, || {
                ensure_operation(|| {
                    Record::new(Level::Info, Category::Sync, Operation::SYNC_RUN).emit();
                });
            });
        });
        assert_eq!(records.len(), 1);
        assert_eq!(records[0].operation_id, id);
    }

    #[test]
    fn frontend_forwarding_maps_unhandled_and_unknown_operations() {
        let (_, records) = capture(|| {
            forward("info", "frontend", "unhandled", None, None);
            forward("info", "frontend", "update", None, None);
            forward("info", "frontend", "something-else", None, None);
        });
        assert_eq!(records.len(), 3);
        assert!(
            records
                .iter()
                .all(|record| record.category == Category::Frontend)
        );
        assert_eq!(records[0].operation, Operation::new("unhandled"));
        assert_eq!(records[1].operation, Operation::new("update"));
        assert_eq!(records[2].operation, Operation::FRONTEND);
    }

    #[test]
    fn io_and_http_errors_are_sanitized() {
        let io = std::io::Error::other("disk");
        assert_eq!(Sanitized::kind(&io), "io");
        assert_eq!(Sanitized::status(&io), None);

        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let server = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut buffer = [0u8; 1024];
            let _ = std::io::Read::read(&mut stream, &mut buffer);
            let _ = std::io::Write::write_all(
                &mut stream,
                b"HTTP/1.1 503 Service Unavailable\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
            );
        });
        let err = reqwest::blocking::Client::new()
            .get(format!("http://{address}/"))
            .send()
            .unwrap()
            .error_for_status()
            .unwrap_err();
        assert_eq!(Sanitized::kind(&err), "http");
        assert_eq!(Sanitized::status(&err), Some(503));
        let err = reqwest::blocking::Client::new()
            .get("http://127.0.0.1:9/")
            .send()
            .unwrap_err();
        assert_eq!(Sanitized::kind(&err), "http");
        assert_eq!(Sanitized::status(&err), None);
        let _ = server.join();
    }
}
