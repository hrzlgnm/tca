// Copyright 2026 hrzlgnm
// SPDX-License-Identifier: MIT

//! The local store (ADR 0006): one SQLite file in the app-data dir.
//!
//! Each server resource's raw bytes are canonical, with its ETag beside
//! them. Occurrences are never materialized: every range query expands them
//! from `raw`.

use std::{
    cell::{RefCell, RefMut},
    collections::{HashMap, HashSet},
    fmt, fs, io,
    ops::Range,
    path::Path,
    sync::{Arc, Mutex},
};

use jiff::{Timestamp, tz::TimeZone};
use rusqlite::{Connection, OptionalExtension, Transaction, TransactionBehavior, params};

use crate::{
    account::effective_addresses,
    attendees::{is_contact_name, is_email_address, same_address},
    history::History,
    ical::{
        CalendarReminder, ClockedReminder, EventResource, Occurrence, ParseError, When,
        bare_address, wall_seconds,
    },
    intent::Intent,
    logging::{Category, Field, Level, Operation, Record, Sanitized},
    undo::Replaced,
};

/// Schema migrations, in order: the database's `user_version` counts how
/// many have run. Never edit one that has shipped; append a new one.
const MIGRATIONS: &[&str] = &[
    include_str!("store/baseline.sql"),
    include_str!("store/learned_contacts.sql"),
    include_str!("store/alias_addresses.sql"),
    include_str!("store/learned_contact_edits.sql"),
    include_str!("store/undo.sql"),
    include_str!("store/language.sql"),
];

/// An Account's row. It holds no secrets: credentials live in the keyring.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NewAccount {
    pub base_url: String,
    pub username: String,
    /// The user's email address: setup guarantees it, and Invitation
    /// identity falls back to it.
    pub email_address: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct AccountId(i64);

impl AccountId {
    /// The id as an opaque number for the UI; [`AccountId::from_raw`] takes it back.
    pub fn raw(self) -> i64 {
        self.0
    }

    pub fn from_raw(raw: i64) -> Self {
        Self(raw)
    }
}

/// An Account as listed for the UI.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StoredAccount {
    pub id: AccountId,
    pub account: NewAccount,
    /// The user's `mailto:` addresses from the principal's
    /// calendar-user-address-set, as the server wrote them and in its
    /// order: the first is primary.
    pub user_addresses: Vec<String>,
    /// The bare email addresses the user added by hand, which count as theirs
    /// besides the server's. Discovery never touches them.
    pub alias_addresses: Vec<String>,
    /// The principal offers CalDAV scheduling, so a Reply can be delivered.
    pub scheduling_available: bool,
    /// Whether that was actually probed; an Account from before the probe is
    /// probed once on its next sync.
    pub scheduling_probed: bool,
    /// Whether the server writes `SCHEDULE-STATUS`; `None` until a completed
    /// Reply tells (decision #22).
    pub schedule_status_written: Option<bool>,
    /// The principal's schedule-outbox-URL: where a free/busy request is
    /// posted; `None` without scheduling.
    pub outbox_url: Option<String>,
    pub calendars: u32,
    /// The server refused the stored login; the user has to log in again.
    pub needs_login: bool,
    /// Pending changes and Conflicts that removing the Account would lose.
    pub unsynced_changes: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct CalendarId(i64);

impl CalendarId {
    /// The id as an opaque number for the UI; [`CalendarId::from_raw`] takes it back.
    pub fn raw(self) -> i64 {
        self.0
    }

    pub fn from_raw(raw: i64) -> Self {
        Self(raw)
    }
}

/// The Calendar colour presets (issue #144), in assignment order. The
/// frontend mirrors them for its swatches; any opaque `#rrggbb` hex is a
/// valid stored colour (#279). Keep the two lists in sync.
pub const CALENDAR_COLORS: [&str; 7] = [
    "#6e56cf", "#0b8fd6", "#12a37f", "#d98a0b", "#d9473f", "#d63f8c", "#5a7d8f",
];

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StoredReminderAction {
    pub calendar: CalendarId,
    pub uid: String,
    pub recurrence_id: String,
    pub trigger_at: i64,
    pub action: String,
    pub snooze_until: Option<i64>,
}

/// One materialised Reminder firing (#265): a derived row, rebuilt from the
/// Event's raw bytes and dropped when they change.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StoredReminderFiring {
    pub calendar: CalendarId,
    pub href: String,
    pub uid: String,
    pub recurrence_id: String,
    pub trigger_at: i64,
    pub start_at: Option<i64>,
    pub end_at: Option<i64>,
    pub title: String,
    pub location: Option<String>,
    pub cancelled: bool,
}

/// A resource's Reminder-projection stamp, read before any raw bytes.
struct Meta {
    known: bool,
    /// The Pending-change fingerprint the firings were built from.
    pending: Option<String>,
}

/// What kind of public source a Subscription follows.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, serde::Serialize, specta::Type)]
#[serde(rename_all = "lowercase")]
pub enum SubscriptionKind {
    /// An iCalendar feed (`.ics`, `webcal://`).
    Feed,
    /// A public CalDAV collection.
    CalDav,
}

impl SubscriptionKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Feed => "feed",
            Self::CalDav => "caldav",
        }
    }

    fn from_stored(text: &str) -> Option<Self> {
        match text {
            "feed" => Some(Self::Feed),
            "caldav" => Some(Self::CalDav),
            _ => None,
        }
    }
}

/// The Subscription that owns a Calendar: its normalized URL, its kind,
/// and how its last refresh went.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StoredSubscription {
    /// The normalized URL, the Subscription's identity. A feed URL may be
    /// a secret capability: never logged or put in an error message.
    pub url: String,
    pub kind: SubscriptionKind,
    /// When a refresh last succeeded.
    pub last_refresh: Option<Timestamp>,
    /// Why the last refresh failed; `None` after a success.
    pub last_error: Option<String>,
}

/// A feed's HTTP validators, sent back on the next refresh.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct FeedValidators {
    pub etag: Option<String>,
    pub last_modified: Option<String>,
}

/// A Calendar, as stored: under one Account, or owned by one Subscription.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StoredCalendar {
    pub id: CalendarId,
    /// The owning Account; `None` for a Subscription's Calendar.
    pub account: Option<AccountId>,
    /// The owning Subscription; `None` for an Account's Calendar.
    pub subscription: Option<StoredSubscription>,
    pub href: String,
    pub display_name: String,
    pub gone: bool,
    /// The server grants the user no write to it (a Read-only Calendar).
    pub read_only: bool,
    /// The Calendar's stored colour: an opaque `#rrggbb` hex value, one of
    /// [`CALENDAR_COLORS`] unless the user picked a custom one.
    pub color: String,
    /// The user hid it from the week view; a display preference only.
    pub hidden: bool,
    /// Switched off in Accounts: dormant (no sync, display, pickers or
    /// editing), with local Events and unsynced changes held.
    pub disabled: bool,
    /// The locally set Display name; `None` shows the server name.
    pub display_name_override: Option<String>,
    /// The Reminder offset new Events in this Calendar start with (#290),
    /// in minutes before the start; `None` means no default.
    pub default_reminder: Option<i64>,
    /// This Calendar's own Reminders for its Events (#375), applied only
    /// while it is read-only. A local preference, never written.
    pub calendar_reminder: CalendarReminder,
    /// The one default Calendar for new Events (#238); at most one
    /// Calendar of the whole store has it.
    pub is_default: bool,
}

impl StoredCalendar {
    /// The name to show wherever the Calendar is named: the local Display
    /// name when set, else the server-given name.
    pub fn effective_name(&self) -> &str {
        self.display_name_override
            .as_deref()
            .filter(|name| !name.is_empty())
            .unwrap_or(&self.display_name)
    }

    /// The Calendar Reminders that apply to its Events: only a Read-only
    /// Calendar's (a Subscription's included) ever do.
    pub fn reminder_in_effect(&self) -> CalendarReminder {
        if self.read_only {
            self.calendar_reminder
        } else {
            CalendarReminder::default()
        }
    }
}

/// Where a Calendar's sync stands: the `sync-collection` token, the last
/// seen `getctag`, and when the full ETag reconcile last ran.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SyncState {
    pub sync_token: Option<String>,
    pub ctag: Option<String>,
    pub last_reconcile: Option<Timestamp>,
}

/// A resource as the server last gave it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ServerCopy {
    pub etag: Option<String>,
    pub raw: Vec<u8>,
    /// The server no longer has it; kept only while something refers to it.
    pub deleted: bool,
    /// Composed locally and never confirmed by the server — tracked as
    /// provenance of its own, never inferred from a missing ETag: a
    /// server copy may carry none (Nextcloud drops it on rewrite).
    pub local: bool,
    /// Local generation of this row: bumped on every store of a server
    /// copy, so a settlement can tell "the same row again" from "a
    /// newer copy stored meanwhile" even when ETag and bytes are
    /// identical (a recreated resource with no ETag).
    pub version: u32,
}

/// What a Pending change edits: one resource, and within it one Occurrence
/// (its RECURRENCE-ID text as written in the resource) or, when
/// `recurrence_id` is empty, the whole Event.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Target {
    pub calendar: CalendarId,
    pub href: String,
    pub recurrence_id: String,
}

/// A Pending change's place in the global order.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ChangeId(i64);

impl ChangeId {
    /// The id as an opaque number: its place in the global order, which
    /// a preserved descendant Create inherits from the Split that made it.
    pub fn raw(self) -> i64 {
        self.0
    }
}

/// What a push's claim on a Pending change found.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PushClaim {
    /// The push now owns the change until it records the outcome.
    Claimed,
    /// The change was discarded or settled since the push read it.
    Gone,
    /// Another push is sending it right now.
    Busy,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ChangeState {
    Pending,
    /// The change no longer applies to the server's copy; the user decides.
    Conflict(String),
    /// The Calendar became read-only, so the server copy stands again.
    Reverted,
}

/// A Pending change, in the order it was made.
#[derive(Clone, Debug, PartialEq)]
pub struct PendingChange {
    pub id: ChangeId,
    pub target: Target,
    pub kind: String,
    /// The versioned intent (`v` field); its Rust type owns the schema.
    pub intent: serde_json::Value,
    pub state: ChangeState,
    /// How many pushes tried this change and failed without a verdict.
    pub attempts: u32,
    /// When the next push may try again; `None` for "as soon as possible".
    pub next_attempt_at: Option<Timestamp>,
    /// Bumped by every amendment (an offline Reply changing its mind).
    /// A push that lands the previous revision must not settle the new
    /// one: outcomes apply only to the revision that was sent.
    pub revision: u32,
    /// When a push claimed this change, while its outcome is still
    /// unrecorded (issue #94). Cleared as the outcome is recorded;
    /// a leftover from a dead run blocks discard until a push settles it.
    pub push_claimed_at: Option<Timestamp>,
    /// What its write replaces on the server, once one was about to be sent.
    pub replaced: Option<Replaced>,
    /// The earlier change this one takes back, while that is still queued.
    pub reverses: Option<ChangeId>,
}

impl PendingChange {
    /// Whether this came after `earlier`, on an Event `earlier` changed.
    pub(crate) fn builds_on(&self, earlier: &Self) -> bool {
        self.id > earlier.id
            && affected_rows(self).any(|row| affected_rows(earlier).any(|other| other == row))
    }

    /// Whether a write of this change was ever sent, or may have been.
    pub(crate) fn may_have_landed(&self) -> bool {
        self.push_claimed_at.is_some()
            || self.replaced.is_some()
            || match Intent::from_stored(&self.kind, &self.intent) {
                Some(Intent::Create { claimed, .. }) => claimed,
                Some(Intent::Split { phase, .. } | Intent::Move { phase, .. }) => {
                    phase != crate::intent::SplitPhase::None
                }
                _ => false,
            }
    }
}

/// How many of an Account's changes are in each state. Reverted ones count
/// until dismissed: their count is the notice a read-only Calendar leaves.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ChangeCounts {
    pub pending: u32,
    pub conflict: u32,
    pub reverted: u32,
}

/// An Occurrence with the resource it was expanded from.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StoredOccurrence {
    pub calendar: CalendarId,
    pub href: String,
    pub occurrence: Occurrence,
    /// A Pending change of this Event has not reached the server yet.
    pub pending: bool,
    /// A Conflict waits on this Event for the user to decide.
    pub conflict: bool,
}

/// One Event as the user sees it: its stored copy with its Pending changes
/// replayed over it (ADR 0006).
#[derive(Clone, Debug)]
pub struct LocalEvent {
    pub calendar: CalendarId,
    pub href: String,
    pub event: EventResource,
    /// A Pending change of this Event has not reached the server yet.
    pub pending: bool,
    /// A Conflict waits on this Event for the user to decide.
    pub conflict: bool,
    /// The copy the user last saw, when the organizer has since changed the
    /// Invitation's time, place or repeat (issue #567).
    pub last_seen: Option<EventResource>,
}

/// An organizer's change to an Invitation's time, place or repeat, as sync stored it.
#[derive(Clone, Debug)]
pub struct ArrivedChange {
    pub calendar: CalendarId,
    pub before: EventResource,
    pub now: EventResource,
}

pub struct Store {
    pub(crate) conn: Connection,
    /// Changes to Invitations not yet told in a notification (issue #567).
    /// In memory only: the stored last-seen copy keeps the card marked, so a
    /// crash loses no more than the notification.
    arrived: RefCell<Vec<ArrivedChange>>,
    /// The Events first stored since their Calendar's latest pull began, by
    /// UID: a Series Split off from one of these is as new as it is.
    first_copies: RefCell<HashSet<(CalendarId, String)>>,
    /// Pending changes a push has picked up and not yet recorded an
    /// outcome for (issue #80): discard refuses them, since the
    /// write may be on the wire. Kept in memory only, so a crash
    /// mid-push leaves no stale marker behind.
    /// Changes a push is sending, by the claim timestamp this push
    /// wrote — or `None` when the claim predates it (left by a crashed
    /// run): such an inherited claim is not this push's to clear.
    in_flight: RefCell<HashMap<ChangeId, Option<i64>>>,
    /// One lock per Calendar that sync runs hold while they push and pull
    /// it (issue #78), so overlapping runs take turns instead of storing
    /// an older fetched copy over a newer one.
    calendar_sync: RefCell<HashMap<CalendarId, Arc<Mutex<()>>>>,
    /// What Undo can reverse: in memory only, it ends with the session.
    history: RefCell<History>,
    /// Deleted Events that Undo put back this session once the server may
    /// have heard of the deletion, by Calendar and UID.
    revived: RefCell<HashSet<(CalendarId, String)>>,
}

/// A fetched copy, ready to store.
struct FetchedCopy {
    uid: String,
    /// What to keep as the user's last-seen copy.
    last_seen: Option<Vec<u8>>,
    arrived: Option<ArrivedChange>,
}

impl FetchedCopy {
    fn upsert(
        &self,
        conn: &Connection,
        calendar: CalendarId,
        href: &str,
        etag: Option<&str>,
        raw: &[u8],
    ) -> Result<(), StoreError> {
        conn.execute(
            "INSERT INTO resources (calendar_id, href, uid, etag, raw, origin, last_seen_raw)
             VALUES (?1, ?2, ?3, ?4, ?5, 'server', ?6)
             ON CONFLICT (calendar_id, href) DO UPDATE
             SET uid = excluded.uid, etag = excluded.etag, raw = excluded.raw,
                 deleted_at = NULL, origin = 'server',
                 version = resources.version + 1,
                 last_seen_raw = excluded.last_seen_raw",
            params![calendar.0, href, self.uid, etag, raw, self.last_seen],
        )?;
        learn_contacts(conn, calendar, raw)
    }
}

impl Store {
    /// Opens the store at `path`, creating it (and its directory) if
    /// missing, and migrates it to this binary's schema.
    pub fn open(path: &Path) -> Result<Self, OpenError> {
        Self::open_with(path, MIGRATIONS)
    }

    pub(crate) fn open_with(path: &Path, migrations: &[&str]) -> Result<Self, OpenError> {
        if let Some(dir) = path.parent() {
            fs::create_dir_all(dir)?;
        }
        create_private(path)?;
        let mut conn = Connection::open(path)?;
        // Nothing may write to the file before it is known to be ours and
        // readable: a store we cannot read is refused, never wiped.
        check_integrity(&conn)?;
        let found = user_version(&conn)?;
        if found > migrations.len() {
            return Err(OpenError::NewerSchema {
                found,
                supported: migrations.len(),
            });
        }
        conn.pragma_update(None, "journal_mode", "WAL")?;
        // The bundled SQLite turns foreign keys on by default.
        conn.pragma_update(None, "foreign_keys", false)?;
        if found > 0 && found < migrations.len() {
            back_up(&conn, path, found)?;
        }
        migrate(&mut conn, migrations)?;
        conn.pragma_update(None, "foreign_keys", true)?;
        Ok(Self {
            conn,
            arrived: RefCell::default(),
            first_copies: RefCell::default(),
            in_flight: RefCell::default(),
            history: RefCell::default(),
            revived: RefCell::default(),
            calendar_sync: RefCell::default(),
        })
    }

    pub fn add_account(&self, account: &NewAccount) -> Result<AccountId, StoreError> {
        self.conn.execute(
            "INSERT INTO accounts (base_url, username, email_address) VALUES (?1, ?2, ?3)",
            params![account.base_url, account.username, account.email_address],
        )?;
        Ok(AccountId(self.conn.last_insert_rowid()))
    }

    /// Saves an Account with its Calendars (`(href, display name,
    /// read-only)`) at once.
    pub fn add_account_with_calendars(
        &mut self,
        account: &NewAccount,
        calendars: &[(&str, &str, bool)],
    ) -> Result<AccountId, StoreError> {
        let tx = self.conn.transaction()?;
        tx.execute(
            "INSERT INTO accounts (base_url, username, email_address) VALUES (?1, ?2, ?3)",
            params![account.base_url, account.username, account.email_address],
        )?;
        let id = tx.last_insert_rowid();
        for (href, display_name, read_only) in calendars {
            let color = first_unused_color(&tx)?;
            tx.execute(
                "INSERT INTO calendars (account_id, href, display_name, read_only, color)
                 VALUES (?1, ?2, ?3, ?4, ?5)",
                params![id, href, display_name, read_only, color],
            )?;
        }
        tx.commit()?;
        Ok(AccountId(id))
    }

    pub fn find_account(
        &self,
        base_url: &str,
        username: &str,
    ) -> Result<Option<AccountId>, StoreError> {
        Ok(self
            .conn
            .query_row(
                "SELECT id FROM accounts WHERE base_url = ?1 AND username = ?2",
                params![base_url, username],
                |row| row.get(0).map(AccountId),
            )
            .optional()?)
    }

    pub fn account(&self, id: AccountId) -> Result<Option<NewAccount>, StoreError> {
        Ok(self
            .conn
            .query_row(
                "SELECT base_url, username, email_address FROM accounts WHERE id = ?1",
                params![id.0],
                |row| {
                    Ok(NewAccount {
                        base_url: row.get(0)?,
                        username: row.get(1)?,
                        email_address: row.get(2)?,
                    })
                },
            )
            .optional()?)
    }

    /// Every Account, oldest first.
    pub fn accounts(&self) -> Result<Vec<StoredAccount>, StoreError> {
        let mut stmt = self.conn.prepare(
            "SELECT a.id, a.base_url, a.username, a.email_address, a.needs_login,
                    (SELECT count(*) FROM calendars c WHERE c.account_id = a.id),
                    (SELECT count(*) FROM pending_changes p
                       JOIN calendars c ON c.id = p.calendar_id
                      WHERE c.account_id = a.id AND p.state IN ('pending', 'conflict')),
                    a.user_addresses, a.scheduling_available, a.schedule_status_written,
                    a.scheduling_probed, a.outbox_url, a.alias_addresses
               FROM accounts a ORDER BY a.id",
        )?;
        let rows = stmt.query_map([], |row| {
            Ok(StoredAccount {
                id: AccountId(row.get(0)?),
                account: NewAccount {
                    base_url: row.get(1)?,
                    username: row.get(2)?,
                    email_address: row.get(3)?,
                },
                needs_login: row.get(4)?,
                calendars: row.get(5)?,
                unsynced_changes: row.get(6)?,
                user_addresses: addresses(row.get(7)?),
                scheduling_available: row.get(8)?,
                schedule_status_written: row.get(9)?,
                scheduling_probed: row.get(10)?,
                outbox_url: row.get(11)?,
                alias_addresses: addresses(row.get(12)?),
            })
        })?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// Stores the user's addresses from the principal's
    /// calendar-user-address-set.
    pub fn set_account_user_addresses(
        &self,
        id: AccountId,
        addresses: &[String],
    ) -> Result<(), StoreError> {
        let tx = Transaction::new_unchecked(&self.conn, TransactionBehavior::Immediate)?;
        fill_account_contacts(&tx, id)?;
        tx.execute(
            "UPDATE accounts SET user_addresses = ?2 WHERE id = ?1",
            params![id.0, serde_json::to_string(addresses)?],
        )?;
        forget_account_contacts(&tx, id)?;
        tx.commit()?;
        Ok(())
    }

    /// Replaces the addresses the user added to an Account by hand;
    /// [`crate::account::set_alias_addresses`] checks them first.
    pub(crate) fn set_account_alias_addresses(
        &self,
        id: AccountId,
        addresses: &[String],
    ) -> Result<(), StoreError> {
        let tx = Transaction::new_unchecked(&self.conn, TransactionBehavior::Immediate)?;
        fill_account_contacts(&tx, id)?;
        tx.execute(
            "UPDATE accounts SET alias_addresses = ?2 WHERE id = ?1",
            params![id.0, serde_json::to_string(addresses)?],
        )?;
        forget_account_contacts(&tx, id)?;
        tx.commit()?;
        Ok(())
    }

    /// Stores the principal's schedule-outbox-URL, or clears it when the
    /// server offers none.
    pub fn set_account_outbox_url(
        &self,
        id: AccountId,
        outbox_url: Option<&str>,
    ) -> Result<(), StoreError> {
        self.conn.execute(
            "UPDATE accounts SET outbox_url = ?2 WHERE id = ?1",
            params![id.0, outbox_url],
        )?;
        Ok(())
    }

    /// Stores whether the principal offers CalDAV scheduling.
    pub fn set_account_scheduling(&self, id: AccountId, available: bool) -> Result<(), StoreError> {
        self.conn.execute(
            "UPDATE accounts SET scheduling_available = ?2, scheduling_probed = 1
              WHERE id = ?1",
            params![id.0, available],
        )?;
        Ok(())
    }

    /// Learns whether the Account's server writes `SCHEDULE-STATUS` from a
    /// completed Reply's body (decision #22); the latest Reply wins.
    pub fn set_account_schedule_status_written(
        &self,
        id: AccountId,
        written: bool,
    ) -> Result<(), StoreError> {
        self.conn.execute(
            "UPDATE accounts SET schedule_status_written = ?2 WHERE id = ?1",
            params![id.0, written],
        )?;
        Ok(())
    }

    /// The user's addresses stored for an Account, as the principal named
    /// them; empty until discovery stored any.
    pub fn account_user_addresses(&self, id: AccountId) -> Result<Vec<String>, StoreError> {
        let text: Option<String> = self
            .conn
            .query_row(
                "SELECT user_addresses FROM accounts WHERE id = ?1",
                params![id.0],
                |row| row.get(0),
            )
            .optional()?;
        Ok(text.map(addresses).unwrap_or_default())
    }

    pub fn set_needs_login(&self, id: AccountId, needs_login: bool) -> Result<(), StoreError> {
        self.conn.execute(
            "UPDATE accounts SET needs_login = ?2 WHERE id = ?1",
            params![id.0, needs_login],
        )?;
        Ok(())
    }

    /// Removes an Account with everything stored for it, unsynced changes
    /// included, and gives the disk space it took back. Reclaiming is best
    /// effort: the Account is gone by then, so a failure (a nearly full disk,
    /// say) is recorded rather than returned.
    pub fn remove_account(&mut self, id: AccountId) -> Result<(), StoreError> {
        let removed = self
            .conn
            .execute("DELETE FROM accounts WHERE id = ?1", params![id.0])?;
        if removed > 0
            && let Err(err) = self.reclaim_space()
        {
            Record::new(Level::Warn, Category::Store, Operation::STORE_VACUUM)
                .with_error(&err)
                .field(Field::Id("account", id.0))
                .emit();
        }
        Ok(())
    }

    /// Rebuilds the file without its free pages. In WAL mode the rebuilt
    /// image goes through the WAL, so the file only shrinks, and the WAL is
    /// only emptied, once a truncating checkpoint has run. That runs after a
    /// failed rebuild too: the WAL still holds the deletion.
    fn reclaim_space(&self) -> Result<(), StoreError> {
        let rebuilt = self.conn.execute_batch("VACUUM");
        let busy = self
            .conn
            .query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |row| {
                row.get::<_, bool>(0)
            });
        rebuilt?;
        if busy? {
            // The pragma answers this in its row instead of failing.
            let code = rusqlite::ffi::Error::new(rusqlite::ffi::SQLITE_BUSY);
            return Err(rusqlite::Error::SqliteFailure(code, None).into());
        }
        Ok(())
    }

    pub fn add_calendar(
        &self,
        account: AccountId,
        href: &str,
        display_name: &str,
    ) -> Result<CalendarId, StoreError> {
        self.conn.execute(
            "INSERT INTO calendars (account_id, href, display_name, color)
             VALUES (?1, ?2, ?3, ?4)",
            params![
                account.0,
                href,
                display_name,
                first_unused_color(&self.conn)?
            ],
        )?;
        Ok(CalendarId(self.conn.last_insert_rowid()))
    }

    /// Refreshes one discovered Calendar: matching href, renaming an existing
    /// row in place, or inserting a new selected Calendar. The selected state
    /// lives in the existing UI preference seam; a new row is selected by
    /// default because list reads include every stored Event Calendar.
    pub fn refresh_calendar(
        &self,
        account: AccountId,
        href: &str,
        display_name: &str,
        read_only: bool,
    ) -> Result<CalendarId, StoreError> {
        // A read-only change and the re-projection it requires commit together.
        let tx = self.conn.unchecked_transaction()?;
        let existing = tx
            .query_row(
                "SELECT id, read_only FROM calendars WHERE account_id = ?1 AND href = ?2",
                params![account.0, href],
                |row| Ok((CalendarId(row.get(0)?), row.get::<_, bool>(1)?)),
            )
            .optional()?;
        if let Some((id, was_read_only)) = existing {
            tx.execute(
                "UPDATE calendars SET display_name = ?3, gone = 0, read_only = ?4
                 WHERE id = ?1 AND account_id = ?2",
                params![id.0, account.0, display_name, read_only],
            )?;
            // Its own Reminders apply only while it is read-only.
            if was_read_only != read_only {
                Self::invalidate_reminder_projection(&tx, id)?;
            }
            tx.commit()?;
            return Ok(id);
        }
        tx.execute(
            "INSERT INTO calendars (account_id, href, display_name, read_only, color)
             VALUES (?1, ?2, ?3, ?4, ?5)",
            params![
                account.0,
                href,
                display_name,
                read_only,
                first_unused_color(&tx)?
            ],
        )?;
        let id = CalendarId(tx.last_insert_rowid());
        tx.commit()?;
        Ok(id)
    }

    /// Marks a Calendar gone and every Pending change or Conflict in it as a
    /// `calendar-gone` Conflict. The Calendar and its resources stay visible.
    pub fn mark_calendar_gone(&mut self, calendar: CalendarId) -> Result<(), StoreError> {
        let tx = self.conn.transaction()?;
        // `gone` supersedes `disabled`: a dormant Calendar discovered
        // deleted on re-enable loses the flag; the tombstone takes over.
        tx.execute(
            "UPDATE calendars SET gone = 1, disabled = 0 WHERE id = ?1",
            [calendar.0],
        )?;
        tx.execute(
            "UPDATE pending_changes
             SET state = 'conflict', conflict_reason = 'calendar-gone', next_attempt_at = NULL
             WHERE calendar_id = ?1 AND state IN ('pending', 'conflict')",
            [calendar.0],
        )?;
        tx.commit()?;
        Ok(())
    }

    /// Removes a gone Calendar and all of its resources/sync state in one
    /// transaction. Refuses live Calendars.
    pub(crate) fn remove_calendar(&mut self, calendar: CalendarId) -> Result<bool, StoreError> {
        let existed = self
            .conn
            .execute("DELETE FROM calendars WHERE id = ?1", [calendar.0])?;
        Ok(existed == 1)
    }

    pub fn is_calendar_gone(&self, calendar: CalendarId) -> Result<bool, StoreError> {
        Ok(self
            .conn
            .query_row(
                "SELECT gone FROM calendars WHERE id = ?1",
                [calendar.0],
                |row| row.get(0),
            )
            .optional()?
            .unwrap_or(false))
    }

    pub fn remove_gone_calendar(&mut self, calendar: CalendarId) -> Result<bool, StoreError> {
        let tx = self.conn.transaction()?;
        let gone: bool = tx
            .query_row(
                "SELECT gone FROM calendars WHERE id = ?1",
                [calendar.0],
                |row| row.get(0),
            )
            .optional()?
            .unwrap_or(false);
        if !gone {
            return Ok(false);
        }
        let has_unsynced: bool = tx.query_row(
            "SELECT EXISTS (
                 SELECT 1 FROM pending_changes
                 WHERE calendar_id = ?1 AND state IN ('pending', 'conflict')
             )",
            [calendar.0],
            |row| row.get(0),
        )?;
        if has_unsynced {
            return Ok(false);
        }
        tx.execute("DELETE FROM calendars WHERE id = ?1", [calendar.0])?;
        tx.commit()?;
        Ok(true)
    }

    /// One Calendar, or `None` once it was removed.
    pub fn calendar(&self, calendar: CalendarId) -> Result<Option<StoredCalendar>, StoreError> {
        Ok(self
            .conn
            .query_row(
                &format!("SELECT {CALENDAR_COLUMNS} FROM calendars WHERE id = ?1"),
                [calendar.0],
                calendar_from_row,
            )
            .optional()?)
    }

    /// Records whether the server lets the user write to a Calendar.
    /// Returns whether the flag changed. A Read-only Calendar applies its
    /// own Reminders, so a real change re-projects them.
    pub fn set_calendar_read_only(
        &self,
        calendar: CalendarId,
        read_only: bool,
    ) -> Result<bool, StoreError> {
        let tx = self.conn.unchecked_transaction()?;
        let changed = tx.execute(
            // A Subscription's Calendar is read-only by being one.
            "UPDATE calendars SET read_only = ?2
             WHERE id = ?1 AND read_only <> ?2 AND subscription_url IS NULL",
            params![calendar.0, read_only],
        )?;
        if changed == 1 {
            Self::invalidate_reminder_projection(&tx, calendar)?;
        }
        tx.commit()?;
        Ok(changed == 1)
    }

    /// Sets a Calendar's stored colour (the user picked it in the legend).
    /// Returns whether the colour changed.
    pub fn set_calendar_color(
        &self,
        calendar: CalendarId,
        color: &str,
    ) -> Result<bool, StoreError> {
        let changed = self.conn.execute(
            "UPDATE calendars SET color = ?2 WHERE id = ?1 AND color <> ?2",
            params![calendar.0, color],
        )?;
        Ok(changed == 1)
    }

    /// Every configured Category colour, sorted by name case-insensitively.
    pub fn category_colors(&self) -> Result<Vec<(String, String)>, StoreError> {
        let mut stmt = self
            .conn
            .prepare("SELECT name, color FROM category_colors ORDER BY name COLLATE NOCASE")?;
        let rows = stmt.query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// Sets a Category's colour, keeping the spelling first configured: the
    /// key is case-insensitive, Unicode included, even though SQLite's
    /// NOCASE folds ASCII only. Returns whether anything changed.
    pub fn set_category_color(&self, name: &str, color: &str) -> Result<bool, StoreError> {
        let key = self
            .category_color_spelling(name)?
            .unwrap_or_else(|| name.to_owned());
        let changed = self.conn.execute(
            "INSERT INTO category_colors (name, color) VALUES (?1, ?2)
             ON CONFLICT (name) DO UPDATE SET color = excluded.color
             WHERE color <> excluded.color",
            params![key, color],
        )?;
        Ok(changed == 1)
    }

    /// Clears a Category's colour, whatever spelling it was stored under.
    /// Returns whether one was configured.
    pub fn clear_category_color(&self, name: &str) -> Result<bool, StoreError> {
        let matching = self.category_color_spellings(name)?;
        let mut changed = false;
        for spelling in matching {
            changed |= self
                .conn
                .execute("DELETE FROM category_colors WHERE name = ?1", [spelling])?
                == 1;
        }
        Ok(changed)
    }

    /// The stored spelling of the first colour row naming `name`, Unicode
    /// case aside.
    fn category_color_spelling(&self, name: &str) -> Result<Option<String>, StoreError> {
        Ok(self.category_color_spellings(name)?.into_iter().next())
    }

    /// Every stored spelling naming `name`, Unicode case aside.
    fn category_color_spellings(&self, name: &str) -> Result<Vec<String>, StoreError> {
        let mut stmt = self.conn.prepare("SELECT name FROM category_colors")?;
        let rows = stmt.query_map([], |row| row.get::<_, String>(0))?;
        let wanted = name.to_lowercase();
        let mut found = Vec::new();
        for row in rows {
            let spelling = row?;
            if spelling.to_lowercase() == wanted {
                found.push(spelling);
            }
        }
        Ok(found)
    }

    /// Distinct Categories across every stored Event resource, sorted
    /// case-insensitively with the first spelling kept.
    pub fn known_categories(&self) -> Result<Vec<String>, StoreError> {
        let mut stmt = self
            .conn
            .prepare("SELECT raw FROM resources WHERE deleted_at IS NULL")?;
        let mut rows = stmt.query([])?;
        let mut found: Vec<String> = Vec::new();
        while let Some(row) = rows.next()? {
            let Ok(event) = EventResource::parse(row.get_ref(0)?.as_blob()?) else {
                continue;
            };
            for category in event.all_categories() {
                if !found
                    .iter()
                    .any(|seen| seen.to_lowercase() == category.to_lowercase())
                {
                    found.push(category);
                }
            }
        }
        found.sort_by_key(|category| category.to_lowercase());
        Ok(found)
    }

    /// The people met at `calendar`'s Events started by `now` or invited by
    /// then, the most recent first and never the user. Empty for an unknown
    /// Calendar.
    pub fn attendee_suggestions(
        &self,
        calendar: CalendarId,
        now: Timestamp,
    ) -> Result<Vec<LearnedContact>, StoreError> {
        self.fill_contacts(calendar)?;
        let me = self.user_addresses(calendar)?;
        let mut stmt = self.conn.prepare(
            // A time that gave the name is a sighting too, and may be one the
            // times of every sighting no longer hold.
            "WITH met AS (
                 SELECT address, name,
                        CASE WHEN last_at <= ?2 THEN last_at
                             WHEN reached_at <= ?2 THEN reached_at
                             ELSE first_at END AS seen_at,
                        CASE WHEN named_last_at <= ?2 THEN named_last_at
                             WHEN named_reached_at <= ?2 THEN named_reached_at
                             WHEN named_first_at <= ?2 THEN named_first_at
                             END AS named_at
                   FROM learned_contacts
                  WHERE calendar_id = ?1 AND first_at <= ?2),
             person AS (
                 SELECT address,
                        (SELECT name FROM met AS named
                          WHERE named.address = met.address AND named_at IS NOT NULL
                          ORDER BY named_at DESC LIMIT 1) AS latest_name,
                        max(max(seen_at, ifnull(named_at, seen_at))) AS latest_at
                   FROM met
                  GROUP BY address)
             -- Ordered by what was learned, so that an edit moves nobody.
             SELECT ifnull(edit.address, person.address),
                    CASE WHEN edit.address IS NOT NULL THEN edit.name
                         ELSE latest_name END
               FROM person
               LEFT JOIN learned_contact_edits AS edit
                 ON edit.calendar_id = ?1 AND edit.learned_address = person.address
              ORDER BY latest_at DESC,
                       ifnull(latest_name, person.address) COLLATE NOCASE, person.address",
        )?;
        let rows = stmt.query_map(params![calendar.0, now.as_second()], |row| {
            Ok(LearnedContact {
                address: row.get(0)?,
                name: row.get(1)?,
            })
        })?;
        let mut found = rows.collect::<Result<Vec<_>, _>>()?;
        found.retain(|person| !is_own_address(&me, &person.address));
        Ok(found)
    }

    /// Every learned contact of every Calendar as the user sees it, those
    /// only an Event still to come names included but never the user, by
    /// Calendar and then by name. An unedited one has the latest name given
    /// by `now`, or else the latest a planned Event gives.
    pub fn learned_contacts(&self, now: Timestamp) -> Result<Vec<ShownContact>, StoreError> {
        let mut found = vec![];
        let mut stmt = self.conn.prepare(
            "WITH known AS (
                 SELECT address, name, named_last_at,
                        CASE WHEN named_last_at <= ?2 THEN named_last_at
                             WHEN named_reached_at <= ?2 THEN named_reached_at
                             WHEN named_first_at <= ?2 THEN named_first_at
                             END AS named_at
                   FROM learned_contacts
                  WHERE calendar_id = ?1)
             SELECT ifnull(edit.address, known.address) AS shown_address,
                    CASE WHEN edit.address IS NOT NULL THEN edit.name
                         ELSE (SELECT name FROM known AS named
                                WHERE named.address = known.address
                                ORDER BY named_at DESC, named_last_at DESC
                                LIMIT 1) END AS shown_name,
                    edit.address IS NOT NULL
               FROM known
               LEFT JOIN learned_contact_edits AS edit
                 ON edit.calendar_id = ?1 AND edit.learned_address = known.address
              GROUP BY known.address
              ORDER BY ifnull(shown_name, shown_address) COLLATE NOCASE,
                       shown_address COLLATE NOCASE",
        )?;
        for calendar in self.all_calendars()? {
            self.fill_contacts(calendar.id)?;
            let me = self.user_addresses(calendar.id)?;
            let rows = stmt.query_map(params![calendar.id.0, now.as_second()], |row| {
                Ok(ShownContact {
                    calendar: calendar.id,
                    calendar_name: calendar.effective_name().to_owned(),
                    address: row.get(0)?,
                    name: row.get(1)?,
                    edited: row.get(2)?,
                })
            })?;
            for row in rows {
                let contact = row?;
                if !is_own_address(&me, &contact.address) {
                    found.push(contact);
                }
            }
        }
        Ok(found)
    }

    /// Shows the contact `calendar` knows by `address`, the shown one or
    /// else the one it was learned with, as `edited` from now on, and pins it
    /// against learning. `edited` is taken as valid.
    pub fn edit_learned_contact(
        &self,
        calendar: CalendarId,
        address: &str,
        edited: &LearnedContact,
    ) -> Result<ContactEditOutcome, StoreError> {
        self.fill_contacts(calendar)?;
        // The write lock first: nothing may be learned between the checks
        // and the edit.
        let tx = Transaction::new_unchecked(&self.conn, TransactionBehavior::Immediate)?;
        let Some(learned) = learned_address(&tx, calendar, address)? else {
            return Ok(ContactEditOutcome::UnknownContact);
        };
        if is_own_address(&own_addresses(&tx, calendar)?, &edited.address) {
            return Ok(ContactEditOutcome::OwnAddress);
        }
        let taken: bool = tx.query_row(
            "SELECT EXISTS (
                 SELECT 1 FROM learned_contact_edits
                  WHERE calendar_id = ?1 AND address = ?2 AND learned_address <> ?3)
                 OR EXISTS (
                 SELECT 1 FROM learned_contacts AS other
                  WHERE calendar_id = ?1 AND address = ?2 AND address <> ?3
                    AND NOT EXISTS (
                        SELECT 1 FROM learned_contact_edits AS edit
                         WHERE edit.calendar_id = ?1
                           AND edit.learned_address = other.address))",
            params![calendar.0, edited.address, learned],
            |row| row.get(0),
        )?;
        if taken {
            return Ok(ContactEditOutcome::AddressTaken);
        }
        tx.execute(
            "INSERT INTO learned_contact_edits (calendar_id, learned_address, address, name)
             VALUES (?1, ?2, ?3, ?4)
             ON CONFLICT (calendar_id, learned_address)
             DO UPDATE SET address = excluded.address, name = excluded.name",
            params![calendar.0, learned, edited.address, edited.name],
        )?;
        tx.commit()?;
        Ok(ContactEditOutcome::Saved)
    }

    /// Deletes the contact `calendar` knows by `address`, found as
    /// [`Self::edit_learned_contact`] finds it, with its edit. No Event
    /// brings it back, under the address it was learned with or the edited
    /// one. Returns whether there was one.
    pub fn delete_learned_contact(
        &self,
        calendar: CalendarId,
        address: &str,
    ) -> Result<bool, StoreError> {
        self.fill_contacts(calendar)?;
        let tx = Transaction::new_unchecked(&self.conn, TransactionBehavior::Immediate)?;
        let Some(learned) = learned_address(&tx, calendar, address)? else {
            return Ok(false);
        };
        tx.execute(
            "INSERT OR IGNORE INTO forgotten_contacts (calendar_id, address)
             SELECT ?1, ?2
             UNION ALL
             SELECT calendar_id, address FROM learned_contact_edits
              WHERE calendar_id = ?1 AND learned_address = ?2",
            params![calendar.0, learned],
        )?;
        tx.execute(
            "DELETE FROM learned_contact_edits WHERE calendar_id = ?1 AND learned_address = ?2",
            params![calendar.0, learned],
        )?;
        tx.execute(
            "DELETE FROM learned_contacts WHERE calendar_id = ?1 AND address = ?2",
            params![calendar.0, learned],
        )?;
        tx.commit()?;
        Ok(true)
    }

    /// Makes a Calendar's contacts ready to read or change: learns, once,
    /// from the resources stored before contacts were learned on storing, and
    /// removes what is stored for the user's own addresses.
    fn fill_contacts(&self, calendar: CalendarId) -> Result<(), StoreError> {
        let filled: Option<bool> = self
            .conn
            .query_row(
                "SELECT contacts_filled FROM calendars WHERE id = ?1",
                [calendar.0],
                |row| row.get(0),
            )
            .optional()?;
        let Some(filled) = filled else {
            return Ok(());
        };
        // Most reads find nothing to do, and must not wait for a writer.
        if filled && !has_own_contacts(&self.conn, calendar)? {
            return Ok(());
        }
        let tx = Transaction::new_unchecked(&self.conn, TransactionBehavior::Immediate)?;
        forget_own_contacts(&tx, calendar, &own_addresses(&tx, calendar)?)?;
        if !filled {
            learn_stored(&tx, calendar)?;
        }
        tx.commit()?;
        Ok(())
    }

    /// Remembers that the user invited `people` in `calendar` at `now`. Of a
    /// contact they edited, that changes only when one known from Events
    /// still to come is first suggested: now. Inviting oneself changes nothing.
    pub fn record_invited(
        &self,
        calendar: CalendarId,
        people: &[LearnedContact],
        now: Timestamp,
    ) -> Result<(), StoreError> {
        let people = learnable_people(
            people
                .iter()
                .map(|person| (person.address.clone(), person.name.clone())),
        );
        let tx = Transaction::new_unchecked(&self.conn, TransactionBehavior::Immediate)?;
        let people = forget_and_leave_out_own(&tx, calendar, people)?;
        // Inviting someone is the user's own word that they want them back.
        for person in &people {
            tx.execute(
                "DELETE FROM forgotten_contacts WHERE calendar_id = ?1 AND address = ?2",
                params![calendar.0, person.address],
            )?;
            // The contact shown with the address, or else the one learned
            // with it. One already met keeps its times, and so its place.
            tx.execute(
                "WITH pinned AS (
                     SELECT learned_address FROM learned_contact_edits
                      WHERE calendar_id = ?1 AND (address = ?2 OR learned_address = ?2)
                      ORDER BY address = ?2 DESC LIMIT 1)
                 UPDATE learned_contacts SET first_at = ?3, reached_at = ?3
                  WHERE calendar_id = ?1
                    AND address = (SELECT learned_address FROM pinned)
                    AND (SELECT min(first_at) FROM learned_contacts
                          WHERE calendar_id = ?1
                            AND address = (SELECT learned_address FROM pinned)) > ?3",
                params![calendar.0, person.address, now.as_second()],
            )?;
        }
        note_contacts(&tx, calendar, &people, now.as_second(), now.as_second())?;
        tx.commit()?;
        Ok(())
    }

    /// Hides a Calendar from the week view, or shows it again.
    /// Returns whether the choice changed.
    pub fn set_calendar_hidden(
        &self,
        calendar: CalendarId,
        hidden: bool,
    ) -> Result<bool, StoreError> {
        let changed = self.conn.execute(
            "UPDATE calendars SET hidden = ?2 WHERE id = ?1 AND hidden <> ?2",
            params![calendar.0, hidden],
        )?;
        Ok(changed == 1)
    }

    /// Switches a Calendar off (dormant) or back on. Independent of
    /// `hidden`. Returns whether the choice changed.
    pub fn set_calendar_disabled(
        &self,
        calendar: CalendarId,
        disabled: bool,
    ) -> Result<bool, StoreError> {
        let changed = self.conn.execute(
            "UPDATE calendars SET disabled = ?2 WHERE id = ?1 AND disabled <> ?2",
            params![calendar.0, disabled],
        )?;
        Ok(changed == 1)
    }

    /// Sets the local Display name shown instead of the server name;
    /// `None` (or an empty name) clears the override. A local display
    /// preference: never written to the server. Returns whether it changed.
    pub fn set_calendar_display_name(
        &self,
        calendar: CalendarId,
        display_name: Option<&str>,
    ) -> Result<bool, StoreError> {
        let name = display_name.filter(|name| !name.is_empty());
        let changed = self.conn.execute(
            "UPDATE calendars SET display_name_override = ?2
             WHERE id = ?1 AND display_name_override IS NOT ?2",
            params![calendar.0, name],
        )?;
        Ok(changed == 1)
    }

    /// Sets the Reminder offset new Events in this Calendar start with;
    /// `None` clears it. A local preference: never written to the server.
    /// Returns whether it changed.
    pub fn set_calendar_default_reminder(
        &self,
        calendar: CalendarId,
        default_reminder: Option<i64>,
    ) -> Result<bool, StoreError> {
        let changed = self.conn.execute(
            "UPDATE calendars SET default_reminder = ?2
             WHERE id = ?1 AND default_reminder IS NOT ?2",
            params![calendar.0, default_reminder],
        )?;
        Ok(changed == 1)
    }

    /// Sets a Read-only Calendar's own Reminders (#375); `None` offsets turn
    /// one off. A local preference: never written to the source. Returns
    /// whether anything changed, re-projecting the Calendar's Reminders when
    /// it did.
    pub fn set_calendar_reminder(
        &self,
        calendar: CalendarId,
        reminder: CalendarReminder,
    ) -> Result<bool, StoreError> {
        // The setting and the cache invalidation it requires commit together:
        // a half-applied save would leave stale firings no retry could fix.
        let tx = self.conn.unchecked_transaction()?;
        let changed = tx.execute(
            "UPDATE calendars
                SET calendar_reminder_timed = ?2,
                    calendar_reminder_all_day = ?3,
                    source_reminders_silenced = ?4
              WHERE id = ?1
                AND (calendar_reminder_timed IS NOT ?2
                  OR calendar_reminder_all_day IS NOT ?3
                  OR source_reminders_silenced <> ?4)",
            params![
                calendar.0,
                reminder.timed,
                reminder.all_day,
                i64::from(reminder.silenced)
            ],
        )?;
        if changed == 1 {
            Self::invalidate_reminder_projection(&tx, calendar)?;
        }
        tx.commit()?;
        Ok(changed == 1)
    }

    /// Forgets a Calendar's projected Reminder firings, so the next query
    /// rebuilds them from the current settings (ADR 0015: a derived cache).
    fn invalidate_reminder_projection(
        conn: &Connection,
        calendar: CalendarId,
    ) -> Result<(), StoreError> {
        conn.execute(
            "UPDATE resources SET reminder_known = 0 WHERE calendar_id = ?1",
            [calendar.0],
        )?;
        conn.execute(
            "DELETE FROM reminder_firings WHERE calendar_id = ?1",
            [calendar.0],
        )?;
        Ok(())
    }

    /// Makes one Calendar the default for new Events, replacing any
    /// previous one: the singleton row is the whole preference. A local
    /// choice, never written to the server. Returns whether it changed.
    pub fn set_calendar_default(&self, calendar: CalendarId) -> Result<bool, StoreError> {
        let changed = self.conn.execute(
            "INSERT INTO default_calendar (singleton, calendar_id) VALUES (1, ?1)
             ON CONFLICT (singleton) DO UPDATE SET calendar_id = excluded.calendar_id
             WHERE calendar_id <> excluded.calendar_id",
            [calendar.0],
        )?;
        Ok(changed == 1)
    }

    /// Whether Reminder notifications ask the desktop for a sound (#554).
    /// A singleton local preference: no row means on.
    pub fn reminder_sound(&self) -> Result<bool, StoreError> {
        Ok(self
            .conn
            .query_row(
                "SELECT enabled FROM reminder_sound WHERE singleton = 1",
                [],
                |row| row.get(0),
            )
            .optional()?
            .unwrap_or(true))
    }

    /// Turns Reminder sounds on or off, returning whether the stored value
    /// changed. A local preference, never written to the server.
    pub fn set_reminder_sound(&self, enabled: bool) -> Result<bool, StoreError> {
        let changed = self.conn.execute(
            "INSERT INTO reminder_sound (singleton, enabled) VALUES (1, ?1)
             ON CONFLICT (singleton) DO UPDATE SET enabled = excluded.enabled
             WHERE enabled <> excluded.enabled",
            [enabled],
        )?;
        Ok(changed == 1)
    }

    /// The interface's language preference (#750) as stored. A singleton
    /// local preference: `None` when it was never chosen.
    pub fn language(&self) -> Result<Option<String>, StoreError> {
        Ok(self
            .conn
            .query_row(
                "SELECT preference FROM language WHERE singleton = 1",
                [],
                |row| row.get(0),
            )
            .optional()?)
    }

    /// Stores the interface's language preference, returning whether the
    /// stored value changed. A local preference, never written to a server.
    pub fn set_language(&self, preference: &str) -> Result<bool, StoreError> {
        let changed = self.conn.execute(
            "INSERT INTO language (singleton, preference) VALUES (1, ?1)
             ON CONFLICT (singleton) DO UPDATE SET preference = excluded.preference
             WHERE preference <> excluded.preference",
            [preference],
        )?;
        Ok(changed == 1)
    }

    /// Saves a new Subscription with its one read-only Calendar, named
    /// `display_name` by its source and `display_name_override` locally.
    /// `None` when that URL is already subscribed.
    pub fn add_subscription(
        &mut self,
        url: &str,
        kind: SubscriptionKind,
        display_name: &str,
        display_name_override: Option<&str>,
    ) -> Result<Option<CalendarId>, StoreError> {
        let tx = self.conn.transaction()?;
        let id = insert_subscription(&tx, url, kind, display_name, display_name_override)?;
        tx.commit()?;
        Ok(id)
    }

    /// Saves a new feed Subscription together with its first snapshot and
    /// a successful refresh at `now`, in one transaction: a failure leaves
    /// no row behind and the URL free. `None` when that URL is already
    /// subscribed.
    pub fn add_feed_subscription(
        &mut self,
        url: &str,
        display_name: &str,
        display_name_override: Option<&str>,
        snapshot: &FeedRows<'_>,
        now: Timestamp,
    ) -> Result<Option<CalendarId>, StoreError> {
        let tx = self.conn.transaction()?;
        let Some(id) = insert_subscription(
            &tx,
            url,
            SubscriptionKind::Feed,
            display_name,
            display_name_override,
        )?
        else {
            return Ok(None);
        };
        write_feed_snapshot(&tx, id, snapshot)?;
        write_subscription_refresh(&tx, id, now, None)?;
        tx.commit()?;
        Ok(Some(id))
    }

    /// The Calendar of the Subscription to `url` (normalized), if any.
    pub fn subscription_calendar(&self, url: &str) -> Result<Option<CalendarId>, StoreError> {
        Ok(self
            .conn
            .query_row(
                "SELECT id FROM calendars WHERE subscription_url = ?1",
                [url],
                |row| row.get(0).map(CalendarId),
            )
            .optional()?)
    }

    /// Removes a Subscription: its Calendar, resources, sync state and
    /// display preferences, in one statement. Whether it existed.
    pub fn remove_subscription(&mut self, calendar: CalendarId) -> Result<bool, StoreError> {
        let removed = self.conn.execute(
            "DELETE FROM calendars WHERE id = ?1 AND subscription_url IS NOT NULL",
            [calendar.0],
        )?;
        Ok(removed == 1)
    }

    /// Updates the name a Subscription's source publishes; the local
    /// Display name override is left alone, and so is a Disabled
    /// Subscription, whose next refresh after re-enabling brings the name.
    pub fn set_subscription_name(
        &self,
        calendar: CalendarId,
        name: &str,
    ) -> Result<(), StoreError> {
        write_subscription_name(&self.conn, calendar, name)
    }

    /// The validators a feed answered with last time.
    pub fn feed_validators(&self, calendar: CalendarId) -> Result<FeedValidators, StoreError> {
        Ok(self
            .conn
            .query_row(
                "SELECT feed_etag, feed_last_modified FROM calendar_sync WHERE calendar_id = ?1",
                [calendar.0],
                |row| {
                    Ok(FeedValidators {
                        etag: row.get(0)?,
                        last_modified: row.get(1)?,
                    })
                },
            )
            .optional()?
            .unwrap_or_default())
    }

    /// Records how a Subscription refresh ended: a success stamps `now`
    /// and clears the error, a failure keeps the last success and records
    /// why.
    pub fn record_subscription_refresh(
        &self,
        calendar: CalendarId,
        now: Timestamp,
        error: Option<&str>,
    ) -> Result<(), StoreError> {
        write_subscription_refresh(&self.conn, calendar, now, error)
    }

    /// Applies one feed snapshot to a Subscription's Calendar in one
    /// transaction: each `(href, raw)` is stored when its bytes changed, and
    /// when the snapshot is `complete` every stored resource it no longer
    /// names is forgotten. An incomplete snapshot only merges. The
    /// validators, and the `name` the feed publishes if any, are saved
    /// with it: a later 304 never replays them. A Disabled Calendar is
    /// left as it is. Returns `(changed, removed)`.
    pub fn apply_feed_snapshot(
        &mut self,
        calendar: CalendarId,
        resources: &[(String, String, Vec<u8>)],
        complete: bool,
        validators: &FeedValidators,
        name: Option<&str>,
    ) -> Result<(u32, u32), StoreError> {
        let tx = self.conn.transaction()?;
        // Checked under this lock: a refresh that was in flight when the
        // Subscription was Disabled leaves the dormant Calendar as it is.
        let feed: bool = tx
            .query_row(
                "SELECT subscription_kind = 'feed' AND NOT disabled FROM calendars WHERE id = ?1",
                [calendar.0],
                |row| row.get::<_, Option<bool>>(0),
            )
            .optional()?
            .flatten()
            .unwrap_or(false);
        if !feed {
            return Ok((0, 0));
        }
        let counts = write_feed_snapshot(
            &tx,
            calendar,
            &FeedRows {
                resources,
                complete,
                validators,
            },
        )?;
        if let Some(name) = name {
            write_subscription_name(&tx, calendar, name)?;
        }
        tx.commit()?;
        Ok(counts)
    }

    /// Every Calendar of one Account, oldest first.
    pub fn calendars(&self, account: AccountId) -> Result<Vec<StoredCalendar>, StoreError> {
        let mut stmt = self.conn.prepare(&format!(
            "SELECT {CALENDAR_COLUMNS} FROM calendars WHERE account_id = ?1 ORDER BY id"
        ))?;
        let rows = stmt.query_map([account.0], calendar_from_row)?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// Every Calendar of every Account, oldest first.
    pub fn all_calendars(&self) -> Result<Vec<StoredCalendar>, StoreError> {
        let mut stmt = self.conn.prepare(&format!(
            "SELECT {CALENDAR_COLUMNS} FROM calendars ORDER BY id"
        ))?;
        let rows = stmt.query_map([], calendar_from_row)?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// Records a local Dismiss or Snooze for one Reminder identity, or
    /// that it was shown (`fired`), stamped with when.
    pub fn set_reminder_action(
        &self,
        calendar: CalendarId,
        uid: &str,
        recurrence_id: &str,
        trigger_at: i64,
        action: &str,
        snooze_until: Option<i64>,
    ) -> Result<(), StoreError> {
        self.conn.execute(
            "INSERT INTO reminder_actions
             (calendar_id, uid, recurrence_id, trigger_at, action, snooze_until, fired_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, CASE WHEN ?5 = 'fired' THEN unixepoch() END)
             ON CONFLICT (calendar_id, uid, recurrence_id, trigger_at)
             DO UPDATE SET action = excluded.action, snooze_until = excluded.snooze_until,
                           fired_at = excluded.fired_at",
            params![
                calendar.raw(),
                uid,
                recurrence_id,
                trigger_at,
                action,
                snooze_until,
            ],
        )?;
        Ok(())
    }

    /// Forgets the action recorded for one Reminder identity, if any.
    pub fn clear_reminder_action(
        &self,
        calendar: CalendarId,
        uid: &str,
        recurrence_id: &str,
        trigger_at: i64,
    ) -> Result<(), StoreError> {
        self.conn.execute(
            "DELETE FROM reminder_actions
             WHERE calendar_id = ?1 AND uid = ?2 AND recurrence_id = ?3
               AND trigger_at = ?4",
            params![calendar.raw(), uid, recurrence_id, trigger_at],
        )?;
        Ok(())
    }

    /// All locally recorded Reminder actions.
    pub fn reminder_actions(&self) -> Result<Vec<StoredReminderAction>, StoreError> {
        let mut stmt = self.conn.prepare(
            "SELECT calendar_id, uid, recurrence_id, trigger_at, action, snooze_until
             FROM reminder_actions",
        )?;
        let rows = stmt.query_map([], |row| {
            Ok(StoredReminderAction {
                calendar: CalendarId::from_raw(row.get(0)?),
                uid: row.get(1)?,
                recurrence_id: row.get(2)?,
                trigger_at: row.get(3)?,
                action: row.get(4)?,
                snooze_until: row.get(5)?,
            })
        })?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// The Reminders recorded as shown at or after `since` (Unix seconds),
    /// newest first, each with when it was shown.
    pub fn reminders_fired_since(
        &self,
        since: i64,
    ) -> Result<Vec<(StoredReminderAction, i64)>, StoreError> {
        let mut stmt = self.conn.prepare(
            "SELECT calendar_id, uid, recurrence_id, trigger_at, action, snooze_until, fired_at
             FROM reminder_actions
             WHERE action = 'fired' AND fired_at >= ?1
             ORDER BY fired_at DESC, trigger_at DESC",
        )?;
        let rows = stmt.query_map([since], |row| {
            Ok((
                StoredReminderAction {
                    calendar: CalendarId::from_raw(row.get(0)?),
                    uid: row.get(1)?,
                    recurrence_id: row.get(2)?,
                    trigger_at: row.get(3)?,
                    action: row.get(4)?,
                    snooze_until: row.get(5)?,
                },
                row.get(6)?,
            ))
        })?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// Every Calendar holding a live copy of the Event `uid`, `extra`
    /// included: one Reminder shown for them all is settled in each.
    pub fn calendars_holding(
        &self,
        uid: &str,
        extra: CalendarId,
    ) -> Result<Vec<CalendarId>, StoreError> {
        let mut stmt = self.conn.prepare(
            "SELECT ?2 UNION
             SELECT calendar_id FROM resources WHERE uid = ?1 AND deleted_at IS NULL
             ORDER BY 1",
        )?;
        let rows = stmt.query_map(params![uid, extra.raw()], |row| {
            Ok(CalendarId::from_raw(row.get(0)?))
        })?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// Records `action` for one Reminder in every Calendar holding a live
    /// copy of its Event, and in `calendar`, in one statement: the copies
    /// are one Reminder, so none is left behind.
    pub fn set_reminder_action_for_copies(
        &self,
        calendar: CalendarId,
        uid: &str,
        recurrence_id: &str,
        trigger_at: i64,
        action: &str,
        snooze_until: Option<i64>,
    ) -> Result<(), StoreError> {
        self.conn.execute(
            "INSERT INTO reminder_actions
             (calendar_id, uid, recurrence_id, trigger_at, action, snooze_until, fired_at)
             SELECT copy, ?2, ?3, ?4, ?5, ?6, CASE WHEN ?5 = 'fired' THEN unixepoch() END
             FROM (
                 SELECT ?1 AS copy UNION
                 SELECT calendar_id FROM resources WHERE uid = ?2 AND deleted_at IS NULL
             ) WHERE true
             ON CONFLICT (calendar_id, uid, recurrence_id, trigger_at)
             DO UPDATE SET action = excluded.action, snooze_until = excluded.snooze_until,
                           fired_at = excluded.fired_at",
            params![
                calendar.raw(),
                uid,
                recurrence_id,
                trigger_at,
                action,
                snooze_until,
            ],
        )?;
        Ok(())
    }

    /// The recorded action for one Reminder identity, if any.
    pub fn reminder_action(
        &self,
        calendar: CalendarId,
        uid: &str,
        recurrence_id: &str,
        trigger_at: i64,
    ) -> Result<Option<StoredReminderAction>, StoreError> {
        Ok(self
            .conn
            .query_row(
                "SELECT calendar_id, uid, recurrence_id, trigger_at, action, snooze_until
                 FROM reminder_actions
                 WHERE calendar_id = ?1 AND uid = ?2 AND recurrence_id = ?3
                   AND trigger_at = ?4",
                params![calendar.raw(), uid, recurrence_id, trigger_at],
                |row| {
                    Ok(StoredReminderAction {
                        calendar: CalendarId::from_raw(row.get(0)?),
                        uid: row.get(1)?,
                        recurrence_id: row.get(2)?,
                        trigger_at: row.get(3)?,
                        action: row.get(4)?,
                        snooze_until: row.get(5)?,
                    })
                },
            )
            .optional()?)
    }

    /// The local view of one resource, addressed as the store holds it.
    pub fn local_event_at(
        &self,
        calendar: CalendarId,
        href: &str,
    ) -> Result<Option<LocalEvent>, StoreError> {
        Ok(self
            .local_events_where(
                "deleted_at IS NULL AND calendar_id = ?1 AND href = ?2",
                params![calendar.0, href],
            )?
            .into_iter()
            .next())
    }

    /// Due Reminder firings in `[from, to)` from the derived projection
    /// (#265), or `None` when it cannot answer exactly and the caller must
    /// expand Events instead. It never answers partially: a window outside
    /// the materialised horizon falls back. Missing or stale per-Event
    /// projections are built first, and Floating and All-day firings are
    /// resolved in `display` at query time, so neither a Pending change nor
    /// a Display-zone change costs a whole-store rebuild (#328).
    pub fn reminder_projection(
        &self,
        from: Timestamp,
        to: Timestamp,
        display: &TimeZone,
    ) -> Result<Option<Vec<StoredReminderFiring>>, StoreError> {
        let now = Timestamp::now().as_second();
        if from.as_second() < now.saturating_sub(REMINDER_RETENTION)
            || to.as_second() > now.saturating_add(REMINDER_HORIZON)
        {
            return Ok(None);
        }
        let window = self.reminder_window(now, to)?;
        // Pending changes are not a reason to give up: each resource's stamp
        // records the changes its firings were built from, so only the ones
        // whose local view moved are rebuilt (#328).
        let stamps = pending_stamps(&self.pending_changes()?);
        self.rebuild_reminders(&window, &stamps, display)?;
        // A resource that could not be read or rebuilt leaves the answer
        // incomplete: expand instead, never return part of it.
        if !self.reminder_needs(&stamps, 1)?.is_empty() {
            return Ok(None);
        }

        self.stored_firings(from, to, display).map(Some)
    }

    /// The window every row is materialised over, `built_at`'s, moved
    /// forward when it ends before `to`.
    ///
    /// A query past its future edge cannot be answered from the rows, so the
    /// move marks the Events that can fire for a rebuild: no answer goes out
    /// until every one of them is rebuilt, and an idle store recovers instead
    /// of degrading to expansion forever.
    fn reminder_window(&self, now: i64, to: Timestamp) -> Result<Range<Timestamp>, StoreError> {
        let mut built_at: Option<i64> = self
            .conn
            .query_row(
                "SELECT built_at FROM reminder_projection_state WHERE singleton = 1",
                [],
                |row| row.get(0),
            )
            .optional()?;
        if built_at.is_none_or(|built| to.as_second() > built.saturating_add(REMINDER_HORIZON)) {
            built_at = Some(now);
            // Together: a window moved without the marks would claim rows
            // that were never built. Deleted Events are marked too, as their
            // delete may be undone.
            let tx = self.conn.unchecked_transaction()?;
            tx.execute(
                "INSERT INTO reminder_projection_state (singleton, built_at) VALUES (1, ?1)
                 ON CONFLICT (singleton) DO UPDATE SET built_at = excluded.built_at",
                [now],
            )?;
            tx.execute(
                "UPDATE resources SET reminder_known = 0
                  WHERE reminder_known = 1
                    AND (reminder_has_alarms = 1
                      OR calendar_id IN (
                          SELECT id FROM calendars
                           WHERE read_only = 1
                             AND (calendar_reminder_timed IS NOT NULL
                               OR calendar_reminder_all_day IS NOT NULL)))",
                [],
            )?;
            tx.commit()?;
        }
        let built_at = built_at.unwrap_or(now);
        Ok(
            Timestamp::from_second(built_at.saturating_sub(REMINDER_RETENTION))
                .unwrap_or(Timestamp::MIN)
                ..Timestamp::from_second(built_at.saturating_add(REMINDER_HORIZON))
                    .unwrap_or(Timestamp::MAX),
        )
    }

    /// Rebuilds the firings of one slice of the stale resources over `window`.
    fn rebuild_reminders(
        &self,
        window: &Range<Timestamp>,
        stamps: &HashMap<(i64, String), String>,
        display: &TimeZone,
    ) -> Result<(), StoreError> {
        let needs = self.reminder_needs(stamps, REMINDER_BUILD_BUDGET)?;

        // A bounded slice per read: a rebuild must not hold the store for
        // the whole projection. Until the rest is built the projection
        // gives no answer, its caller expands instead, and the next tick
        // continues from the rows stamped here.
        let mut locals = Vec::new();
        let mut unreadable = Vec::new();
        for (calendar, href) in needs {
            match self.local_event_at(calendar, &href)? {
                Some(local) => locals.push(local),
                // The expansion path skips bytes the parser rejects, so this
                // resource can produce nothing either: stamp it that way
                // rather than letting it disable the projection forever.
                None => unreadable.push((calendar, href)),
            }
        }
        if locals.is_empty() && unreadable.is_empty() {
            return Ok(());
        }
        let tx = self.conn.unchecked_transaction()?;
        for (calendar, href) in unreadable {
            tx.execute(
                "DELETE FROM reminder_firings WHERE calendar_id = ?1 AND href = ?2",
                params![calendar.0, href],
            )?;
            tx.execute(
                "UPDATE resources
                    SET reminder_known = 1, reminder_has_alarms = 0,
                        reminder_pending = ?3
                  WHERE calendar_id = ?1 AND href = ?2 AND deleted_at IS NULL",
                params![calendar.0, href, stamps.get(&(calendar.0, href.clone())),],
            )?;
        }
        for local in &locals {
            self.build_reminder_rows(
                &tx,
                local,
                window.start,
                window.end,
                stamps
                    .get(&(local.calendar.0, local.href.clone()))
                    .map(String::as_str),
                display,
            )?;
        }
        tx.commit()?;
        Ok(())
    }

    /// The stored firings with a trigger in `[from, to)`, in trigger order.
    fn stored_firings(
        &self,
        from: Timestamp,
        to: Timestamp,
        display: &TimeZone,
    ) -> Result<Vec<StoredReminderFiring>, StoreError> {
        let slack = REMINDER_CLOCK_SLACK;
        let mut stmt = self.conn.prepare(
            "SELECT f.calendar_id, f.href, f.uid, f.recurrence_id, f.trigger_at,
                    f.start_at, f.end_at, f.title, f.location, f.cancelled,
                    f.trigger_wall, f.span_wall
               FROM reminder_firings f
               JOIN resources r ON r.calendar_id = f.calendar_id AND r.href = f.href
              WHERE r.deleted_at IS NULL
                AND ((f.trigger_wall = 0 AND f.trigger_at >= ?1 AND f.trigger_at < ?2)
                  OR (f.trigger_wall = 1 AND f.trigger_at >= ?3 AND f.trigger_at < ?4))",
        )?;
        let mut rows = stmt.query(params![
            from.as_second(),
            to.as_second(),
            from.as_second().saturating_sub(slack),
            to.as_second().saturating_add(slack)
        ])?;
        let mut found = Vec::new();
        while let Some(row) = rows.next()? {
            let trigger_at: i64 = row.get(4)?;
            let trigger_at = match row.get::<_, i64>(10)? {
                0 => trigger_at,
                _ => match crate::ical::resolve_wall(display, trigger_at) {
                    Some(at) => at,
                    // A wall clock this zone cannot place is no firing in
                    // this window; the expansion path would skip it too.
                    None => continue,
                },
            };
            if trigger_at < from.as_second() || trigger_at >= to.as_second() {
                continue;
            }
            let span_wall = row.get::<_, i64>(11)?;
            found.push(StoredReminderFiring {
                calendar: CalendarId::from_raw(row.get(0)?),
                href: row.get(1)?,
                uid: row.get(2)?,
                recurrence_id: row.get(3)?,
                trigger_at,
                start_at: resolve_span(display, row.get(5)?, span_wall),
                end_at: resolve_span(display, row.get(6)?, span_wall),
                title: row.get(7)?,
                location: row.get(8)?,
                cancelled: row.get::<_, i64>(9)? != 0,
            });
        }
        // Wall rows were searched widened, so their resolved order is not
        // the index's: sort the merged answer.
        found.sort_by(|a, b| {
            a.trigger_at
                .cmp(&b.trigger_at)
                .then_with(|| a.uid.cmp(&b.uid))
        });
        Ok(found)
    }

    /// The resources whose projection is stale: unbuilt ones, ones stamped
    /// from other Pending changes, and ones a Pending change newly names.
    /// Reads only the small dirty set, never every resource (#328), and at
    /// most `limit` of it so a rebuild stays bounded.
    fn reminder_needs(
        &self,
        stamps: &HashMap<(i64, String), String>,
        limit: usize,
    ) -> Result<Vec<(CalendarId, String)>, StoreError> {
        let mut needs = Vec::new();
        let mut seen: HashSet<(i64, String)> = HashSet::new();
        let mut stmt = self.conn.prepare(
            "SELECT calendar_id, href, reminder_known, reminder_pending
               FROM resources
              WHERE deleted_at IS NULL AND (reminder_known = 0 OR reminder_pending IS NOT NULL)",
        )?;
        let mut rows = stmt.query([])?;
        while needs.len() < limit {
            let Some(row) = rows.next()? else {
                break;
            };
            let calendar: i64 = row.get(0)?;
            let href: String = row.get(1)?;
            let one = Meta {
                known: row.get::<_, i64>(2)? != 0,
                pending: row.get(3)?,
            };
            seen.insert((calendar, href.clone()));
            if reminder_stale(
                &one,
                stamps.get(&(calendar, href.clone())).map(String::as_str),
            ) {
                needs.push((CalendarId::from_raw(calendar), href));
            }
        }
        // A change queued on a resource that had none: its stamp just
        // appeared, so the dirty index above does not know the row yet.
        for (calendar, href) in stamps.keys() {
            if needs.len() >= limit {
                break;
            }
            if seen.contains(&(*calendar, href.clone())) {
                continue;
            }
            let one: Option<Meta> = self
                .conn
                .query_row(
                    "SELECT reminder_known, reminder_pending FROM resources
                      WHERE deleted_at IS NULL AND calendar_id = ?1 AND href = ?2",
                    params![calendar, href],
                    |row| {
                        Ok(Meta {
                            known: row.get::<_, i64>(0)? != 0,
                            pending: row.get(1)?,
                        })
                    },
                )
                .optional()?;
            if let Some(one) = one
                && reminder_stale(
                    &one,
                    stamps.get(&(*calendar, href.clone())).map(String::as_str),
                )
            {
                needs.push((CalendarId::from_raw(*calendar), href.clone()));
            }
        }
        Ok(needs)
    }

    /// Rebuilds one resource's firing rows over `[from, to)` and stamps it.
    fn build_reminder_rows(
        &self,
        tx: &Connection,
        local: &LocalEvent,
        from: Timestamp,
        to: Timestamp,
        pending: Option<&str>,
        display: &TimeZone,
    ) -> Result<(), StoreError> {
        tx.execute(
            "DELETE FROM reminder_firings WHERE calendar_id = ?1 AND href = ?2",
            params![local.calendar.0, local.href],
        )?;
        // A Read-only Calendar's own Reminder stands in for its Events'
        // alarms, or replaces them when the source's are silenced (#375).
        let calendar = self
            .calendar(local.calendar)?
            .map(|calendar| calendar.reminder_in_effect())
            .unwrap_or_default();
        let has_alarms = local.event.has_alarms();
        // Whether anything can fire: the source's alarms unless silenced,
        // or the Calendar's Reminder for a kind that has an offset.
        let may_fire = (has_alarms && !calendar.silenced) || calendar.is_set();
        if may_fire {
            // One expansion of the Occurrences gives every firing its span
            // and clock. A firing can precede its Occurrence, so look wider
            // than the firing window: the same year the fallback search uses.
            let reach = jiff::SignedDuration::from_secs(366 * 86_400);
            let span_from = from.saturating_sub(reach).unwrap_or(Timestamp::MIN);
            let span_to = to.saturating_add(reach).unwrap_or(Timestamp::MAX);
            let mut spans: HashMap<String, OccurrenceInfo> = HashMap::new();
            for one in local.event.placed(span_from..span_to, display) {
                let Some(info) = occurrence_info(&one, display) else {
                    continue;
                };
                let key = one
                    .recurrence_id
                    .as_deref()
                    .unwrap_or_default()
                    .trim_end_matches('Z')
                    .to_owned();
                // `reminders` spells a timed midnight Occurrence as a bare
                // date; `placed` keeps its full date-time identity.
                if key.len() > 8
                    && key.as_bytes().get(8) == Some(&b'T')
                    && key.get(9..).is_some_and(|time| time.starts_with("000000"))
                {
                    spans.insert(key[..8].to_owned(), info.clone());
                }
                spans.insert(key, info);
            }
            // A trigger can precede its Occurrence by more than the span
            // expansion reaches. The identity itself names the date, so one
            // narrow expansion around it finds the Occurrence.
            let info_for = |identity: &str| -> Option<OccurrenceInfo> {
                if let Some(info) = spans.get(identity) {
                    return Some(info.clone());
                }
                let date = identity.get(..8)?;
                let year = date.get(0..4)?.parse().ok()?;
                let month = date.get(4..6)?.parse().ok()?;
                let day = date.get(6..8)?.parse().ok()?;
                let at = jiff::civil::Date::new(year, month, day)
                    .ok()?
                    .to_zoned_datetime(TimeZone::UTC)
                    .ok()?
                    .timestamp()
                    .as_second();
                let from = Timestamp::from_second(at.saturating_sub(3 * 86_400)).ok()?;
                let to = Timestamp::from_second(at.saturating_add(3 * 86_400)).ok()?;
                local
                    .event
                    .placed(from..to, display)
                    .into_iter()
                    .find_map(|one| {
                        let key = one
                            .recurrence_id
                            .as_deref()
                            .unwrap_or_default()
                            .trim_end_matches('Z')
                            .to_owned();
                        let matches = key == identity
                            || (identity.len() == 8
                                && key.starts_with(identity)
                                && key.get(9..).is_some_and(|time| time.starts_with("000000")));
                        matches.then(|| occurrence_info(&one, display)).flatten()
                    })
            };
            // Wall firings are kept widened by the most a zone can move a
            // clock: one outside this window here may be inside it in the
            // zone a later query resolves them in. Fixed instants are kept
            // only inside the window.
            let slack = jiff::SignedDuration::from_secs(REMINDER_CLOCK_SLACK);
            let wide_from = from.saturating_sub(slack).unwrap_or(Timestamp::MIN);
            let wide_to = to.saturating_add(slack).unwrap_or(Timestamp::MAX);
            for clocked in
                local
                    .event
                    .reminders_with_calendar_clocked(wide_from..wide_to, display, calendar)
            {
                let ClockedReminder { reminder, wall } = clocked;
                if wall.is_none() && (reminder.at < from || reminder.at >= to) {
                    continue;
                }
                let recurrence_id = reminder.recurrence_id.clone().unwrap_or_default();
                let written = recurrence_id.trim_end_matches('Z');
                // A midnight timed Occurrence is spelled date-only by
                // `reminders`; Overrides are keyed by the full date-time.
                let identity = if written.len() == 8 {
                    spans
                        .keys()
                        .find(|key| {
                            key.len() > 8
                                && key.starts_with(written)
                                && key.get(9..).is_some_and(|time| time.starts_with("000000"))
                        })
                        .map_or(written, String::as_str)
                } else {
                    written
                };
                let (span, span_wall) = match info_for(identity) {
                    Some(OccurrenceInfo {
                        span: Some(span),
                        wall,
                    }) => (Some(span), wall),
                    _ if recurrence_id.is_empty() => (local.event.times(), 0),
                    _ => (None, 0),
                };
                tx.execute(
                    "INSERT OR REPLACE INTO reminder_firings
                     (calendar_id, href, uid, recurrence_id, trigger_at, trigger_wall,
                      start_at, end_at, span_wall, title, location, cancelled)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)",
                    params![
                        local.calendar.0,
                        local.href,
                        local.event.uid(),
                        recurrence_id,
                        wall.unwrap_or(reminder.at.as_second()),
                        i64::from(wall.is_some()),
                        span.map(|(start, _)| start),
                        span.map(|(_, end)| end),
                        span_wall,
                        reminder.summary,
                        local.event.location(identity),
                        i64::from(local.event.occurrence_cancelled(identity)),
                    ],
                )?;
            }
        }
        tx.execute(
            "UPDATE resources
                SET reminder_known = 1, reminder_has_alarms = ?3, reminder_pending = ?4
              WHERE calendar_id = ?1 AND href = ?2",
            params![local.calendar.0, local.href, i64::from(has_alarms), pending,],
        )?;
        Ok(())
    }

    /// Where a Calendar's sync stands; empty when it never synced.
    pub fn sync_state(&self, calendar: CalendarId) -> Result<SyncState, StoreError> {
        Ok(self
            .conn
            .query_row(
                "SELECT sync_token, ctag, last_reconcile FROM calendar_sync
                 WHERE calendar_id = ?1",
                [calendar.0],
                |row| {
                    let last_reconcile: Option<i64> = row.get(2)?;
                    Ok(SyncState {
                        sync_token: row.get(0)?,
                        ctag: row.get(1)?,
                        last_reconcile: last_reconcile
                            .map(Timestamp::from_second)
                            .transpose()
                            .map_err(|err| {
                                rusqlite::Error::FromSqlConversionFailure(
                                    2,
                                    rusqlite::types::Type::Integer,
                                    Box::new(err),
                                )
                            })?,
                    })
                },
            )
            .optional()?
            .unwrap_or_default())
    }

    /// Remembers where a Calendar's sync stands.
    pub fn set_sync_state(
        &self,
        calendar: CalendarId,
        state: &SyncState,
    ) -> Result<(), StoreError> {
        self.conn.execute(
            "INSERT INTO calendar_sync (calendar_id, sync_token, ctag, last_reconcile)
             VALUES (?1, ?2, ?3, ?4)
             ON CONFLICT (calendar_id) DO UPDATE
             SET sync_token = excluded.sync_token, ctag = excluded.ctag,
                 last_reconcile = excluded.last_reconcile",
            params![
                calendar.0,
                state.sync_token,
                state.ctag,
                state.last_reconcile.map(|ts| ts.as_second())
            ],
        )?;
        Ok(())
    }

    /// A pull of `calendar` begins: what earlier ones stored, finished or
    /// not, is known to the user.
    pub fn begin_pull(&self, calendar: CalendarId) {
        self.first_copies
            .borrow_mut()
            .retain(|(stored, _)| *stored != calendar);
    }

    /// Saves where a Calendar's sync stands, but only when it still stands
    /// where `expected` says: the comparison and the write share one lock,
    /// so a run that waited on the server cannot overwrite a checkpoint
    /// another run saved meanwhile. Whether the save happened.
    pub fn set_sync_state_if(
        &self,
        calendar: CalendarId,
        expected: &SyncState,
        state: &SyncState,
    ) -> Result<bool, StoreError> {
        if &self.sync_state(calendar)? != expected {
            return Ok(false);
        }
        self.set_sync_state(calendar, state)?;
        Ok(true)
    }

    /// Stores the server's copy of a resource, as fetched: its exact bytes
    /// and its ETag, which Nextcloud sometimes omits.
    pub fn record_server_copy(
        &self,
        calendar: CalendarId,
        href: &str,
        etag: Option<&str>,
        raw: &[u8],
    ) -> Result<(), StoreError> {
        let copy = self.read_fetched(calendar, href, raw)?;
        let tx = self.conn.unchecked_transaction()?;
        copy.upsert(&tx, calendar, href, etag, raw)?;
        tx.commit()?;
        self.arrived.borrow_mut().extend(copy.arrived);
        Ok(())
    }

    /// Reads a fetched copy against the stored one: whether it is an
    /// Invitation whose time, place or repeat its organizer changed. A copy
    /// new to the store changes nothing but as [`Self::read_first`] says, and neither does one the user can't be
    /// told to be only an attendee of.
    fn read_fetched(
        &self,
        calendar: CalendarId,
        href: &str,
        raw: &[u8],
    ) -> Result<FetchedCopy, StoreError> {
        let event = EventResource::parse(raw)?;
        let uid = event.uid().to_owned();
        let unchanged = |last_seen| FetchedCopy {
            uid: uid.clone(),
            last_seen,
            arrived: None,
        };
        let stored: Option<(Vec<u8>, Option<Vec<u8>>)> = self
            .conn
            .query_row(
                "SELECT raw, last_seen_raw FROM resources
                  WHERE calendar_id = ?1 AND href = ?2 AND uid = ?3",
                params![calendar.0, href, uid],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()?;
        let Some((before_raw, last_seen)) = stored else {
            return self.read_first(calendar, event);
        };
        if before_raw == raw {
            return Ok(unchanged(last_seen));
        }
        let me = self.user_addresses(calendar)?;
        if me.is_empty() || !event.is_invitation(&me) {
            return Ok(unchanged(None));
        }
        // A stored copy a newer parser rejects has nothing to compare.
        let Ok(before) = EventResource::parse(&before_raw) else {
            return Ok(unchanged(None));
        };
        // The Display zone is the reader's, who tells what really moved.
        let moved = |since: &EventResource| event.may_have_moved_since(since);
        let last_seen = last_seen.unwrap_or(before_raw);
        let waits = EventResource::parse(&last_seen).is_ok_and(|seen| moved(&seen));
        let arrived = moved(&before);
        Ok(FetchedCopy {
            uid,
            last_seen: waits.then_some(last_seen),
            arrived: arrived.then_some(ArrivedChange {
                calendar,
                before,
                now: event,
            }),
        })
    }

    /// Reads the first copy of an Event: new to the user, unless it is a
    /// Series its organizer Split off from an Invitation stored by an earlier
    /// sync (issue #579). That one's copy is then what the user last saw.
    fn read_first(
        &self,
        calendar: CalendarId,
        event: EventResource,
    ) -> Result<FetchedCopy, StoreError> {
        let uid = event.uid().to_owned();
        let key = (calendar, uid.clone());
        let split_from = self.split_from(calendar, &event)?;
        self.first_copies.borrow_mut().insert(key);
        let mut copy = FetchedCopy {
            uid,
            last_seen: None,
            arrived: None,
        };
        let Some((before, last_seen)) = split_from else {
            return Ok(copy);
        };
        if EventResource::parse(&last_seen).is_ok_and(|seen| event.may_have_moved_since(&seen)) {
            copy.last_seen = Some(last_seen);
        }
        copy.arrived = event
            .may_have_moved_since(&before)
            .then_some(ArrivedChange {
                calendar,
                before,
                now: event,
            });
        Ok(copy)
    }

    /// The Series `event` was Split off from, and the copy of it the user last
    /// saw. Of several it is linked to, the latest: one split again keeps
    /// its older links.
    fn split_from(
        &self,
        calendar: CalendarId,
        event: &EventResource,
    ) -> Result<Option<(EventResource, Vec<u8>)>, StoreError> {
        let siblings = event.siblings();
        if siblings.is_empty() || self.sync_state(calendar)? == SyncState::default() {
            return Ok(None);
        }
        // Stored under another href already: renamed, not new.
        let known: bool = self.conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM resources WHERE calendar_id = ?1 AND uid = ?2)",
            params![calendar.0, event.uid()],
            |row| row.get(0),
        )?;
        let me = self.user_addresses(calendar)?;
        if known || me.is_empty() || !event.is_invitation(&me) {
            return Ok(None);
        }
        let mut found: Option<(i64, EventResource, Vec<u8>)> = None;
        for uid in siblings {
            if self
                .first_copies
                .borrow()
                .contains(&(calendar, uid.clone()))
            {
                continue;
            }
            let stored: Option<(Vec<u8>, Option<Vec<u8>>)> = self
                .conn
                .query_row(
                    "SELECT raw, last_seen_raw FROM resources
                      WHERE calendar_id = ?1 AND uid = ?2 AND deleted_at IS NULL",
                    params![calendar.0, uid],
                    |row| Ok((row.get(0)?, row.get(1)?)),
                )
                .optional()?;
            let Some((raw, last_seen)) = stored else {
                continue;
            };
            let Ok(old) = EventResource::parse(&raw) else {
                continue;
            };
            let Some((old_start, _)) = old.times() else {
                continue;
            };
            if event.split_off(&old)
                && old.is_invitation(&me)
                && found
                    .as_ref()
                    .is_none_or(|(latest, ..)| old_start > *latest)
            {
                found = Some((old_start, old, last_seen.unwrap_or(raw)));
            }
        }
        Ok(found.map(|(_, old, last_seen)| (old, last_seen)))
    }

    /// The addresses the user is known by in `calendar`'s Account; empty
    /// when none is known.
    pub(crate) fn user_addresses(&self, calendar: CalendarId) -> Result<Vec<String>, StoreError> {
        own_addresses(&self.conn, calendar)
    }

    /// The changes to Invitations stored since the last call.
    pub(crate) fn take_arrived_changes(&self) -> Vec<ArrivedChange> {
        self.arrived.take()
    }

    /// The user has seen what changed on this Invitation.
    pub(crate) fn forget_last_seen(
        &self,
        calendar: CalendarId,
        href: &str,
    ) -> Result<(), StoreError> {
        self.conn.execute(
            "UPDATE resources SET last_seen_raw = NULL WHERE calendar_id = ?1 AND href = ?2",
            params![calendar.0, href],
        )?;
        Ok(())
    }

    /// Stores a server copy, preserving a queued Delete's tombstone in
    /// the same transaction: the upsert and the tombstone land together,
    /// so no reader can catch the Event resurrected between them, and a
    /// crash leaves the delete queued on a hidden Event, not a visible
    /// one with its delete intent already gone.
    pub fn record_server_copy_keeping_delete(
        &mut self,
        calendar: CalendarId,
        href: &str,
        etag: Option<&str>,
        raw: &[u8],
        verified_etag: Option<&str>,
    ) -> Result<(), StoreError> {
        let copy = self.read_fetched(calendar, href, raw)?;
        let tx = self.conn.transaction()?;
        copy.upsert(&tx, calendar, href, etag, raw)?;
        keep_deleted_tx(&tx, calendar, href)?;
        // The verified Create validator lands in the same transaction
        // as the copy it came from: a crash between the two could never
        // leave a waiting Delete without its baseline (which would
        // force a spurious conflict on restart).
        if let Some(verified) = verified_etag {
            tx.execute(
                "UPDATE pending_changes
                  SET intent = json_set(intent, '$.etag', ?3, '$.await_create', json('false'))
                  WHERE calendar_id = ?1 AND href = ?2 AND kind = 'delete'
                    AND state = 'pending'
                    AND json_extract(intent, '$.await_create') = 1",
                params![calendar.0, href, verified],
            )?;
        }
        tx.commit()?;
        self.arrived.borrow_mut().extend(copy.arrived);
        Ok(())
    }

    /// Records a server deletion — unless the row has become locally
    /// composed since the fetch that observed the deletion: a Create
    /// queued at this href during the GET owns the row, and tombstoning
    /// it would hide an unsent Event. Check and write share one lock.
    /// Whether the deletion was recorded.
    pub fn record_server_deletion_if_server(
        &mut self,
        calendar: CalendarId,
        href: &str,
    ) -> Result<bool, StoreError> {
        let local: bool = self
            .conn
            .query_row(
                "SELECT origin = 'local' FROM resources
              WHERE calendar_id = ?1 AND href = ?2",
                params![calendar.0, href],
                |row| row.get(0),
            )
            .optional()?
            .unwrap_or(false);
        if local {
            return Ok(false);
        }
        self.record_server_deletion(calendar, href)?;
        Ok(true)
    }

    /// Every live server resource's href and ETag in one Calendar, for
    /// the sync's ETag reconcile. Tombstoned resources stay out: the
    /// Pending changes that keep them own their fate until they reach
    /// the server. Locally composed rows stay out too: a 404 for a
    /// resource the server has never seen is expected, not a deletion.
    pub fn resource_etags(
        &self,
        calendar: CalendarId,
    ) -> Result<Vec<(String, Option<String>)>, StoreError> {
        let mut stmt = self.conn.prepare(
            "SELECT href, etag FROM resources
             WHERE calendar_id = ?1 AND deleted_at IS NULL AND origin = 'server'
             ORDER BY href",
        )?;
        let rows = stmt.query_map([calendar.0], |row| {
            let href: String = row.get(0)?;
            let etag: Option<String> = row.get(1)?;
            Ok((href, etag))
        })?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// The server's copy of a resource, tombstoned or not.
    pub fn server_copy(
        &self,
        calendar: CalendarId,
        href: &str,
    ) -> Result<Option<ServerCopy>, StoreError> {
        Ok(self
            .conn
            .query_row(
                "SELECT etag, raw, deleted_at IS NOT NULL, origin = 'local', version
                 FROM resources WHERE calendar_id = ?1 AND href = ?2",
                params![calendar.0, href],
                |row| {
                    Ok(ServerCopy {
                        etag: row.get(0)?,
                        raw: row.get(1)?,
                        deleted: row.get(2)?,
                        local: row.get(3)?,
                        version: row.get::<_, i64>(4)?.max(0) as u32,
                    })
                },
            )
            .optional()?)
    }

    /// Stores a locally composed resource: an Event the user created, or a
    /// Split's new Series. Its bytes are the local view until its PUT
    /// lands and brings back a server copy with an ETag.
    pub fn record_local_copy(
        &self,
        calendar: CalendarId,
        href: &str,
        raw: &[u8],
    ) -> Result<(), StoreError> {
        let uid = EventResource::parse(raw)?.uid().to_owned();
        let tx = self.conn.unchecked_transaction()?;
        // A row the server has confirmed is canonical (ADR 0006): a local
        // compose may only rewrite a row that is still purely local —
        // a Split tail being recomposed onto fresher bytes — never a
        // server-origin row, ETag or no ETag.
        match self.origin_of(calendar, href)? {
            Some(true) => {
                return Err(StoreError::NotALocalRow(format!(
                    "{href} has a server copy; a local compose cannot overwrite it"
                )));
            }
            Some(false) => {
                tx.execute(
                    "UPDATE resources SET uid = ?3, raw = ?4, deleted_at = NULL,
                         version = version + 1
                      WHERE calendar_id = ?1 AND href = ?2",
                    params![calendar.0, href, uid, raw],
                )?;
            }
            None => {
                tx.execute(
                    "INSERT INTO resources (calendar_id, href, uid, etag, raw, origin)
                     VALUES (?1, ?2, ?3, NULL, ?4, 'local')",
                    params![calendar.0, href, uid, raw],
                )?;
            }
        }
        learn_contacts(&tx, calendar, raw)?;
        tx.commit()?;
        Ok(())
    }

    /// Whether a row is locally composed (`Some(false)`), server-origin
    /// (`Some(true)`), or absent (`None`).
    fn origin_of(&self, calendar: CalendarId, href: &str) -> Result<Option<bool>, StoreError> {
        Ok(self
            .conn
            .query_row(
                "SELECT origin = 'server' FROM resources
                  WHERE calendar_id = ?1 AND href = ?2",
                params![calendar.0, href],
                |row| row.get::<_, bool>(0),
            )
            .optional()?)
    }

    /// Runs `work` as one transaction: all of it stands, or none. The Store
    /// calls it makes must write outside a transaction or in a savepoint.
    pub(crate) fn atomically<T, E: From<StoreError>>(
        &mut self,
        work: impl FnOnce(&mut Self) -> Result<T, E>,
    ) -> Result<T, E> {
        const UNDONE: &str = "ROLLBACK TO atomically; RELEASE atomically";
        let run = |store: &Self, sql| store.conn.execute_batch(sql).map_err(StoreError::from);
        run(self, "SAVEPOINT atomically")?;
        let result = work(self).and_then(|done| {
            run(self, "RELEASE atomically")?;
            Ok(done)
        });
        if result.is_err() {
            run(self, UNDONE)?;
        }
        result
    }

    /// Composes a local row and queues its change in one transaction: a
    /// crash must never leave a visible local Event with no intent to
    /// push it, nor an intent whose row never landed.
    pub fn queue_local_row(
        &mut self,
        calendar: CalendarId,
        href: &str,
        raw: &[u8],
        target: &Target,
        kind: &str,
        intent: &serde_json::Value,
    ) -> Result<ChangeId, StoreError> {
        let uid = EventResource::parse(raw)?.uid().to_owned();
        let tx = self.conn.savepoint()?;
        insert_local_row_tx(&tx, calendar, href, &uid, raw)?;
        let id = insert_change_tx(&tx, target, kind, intent)?;
        tx.commit()?;
        Ok(id)
    }

    /// Queues a change that also takes the Event at `hidden` out of view.
    pub fn queue_hiding(
        &mut self,
        target: &Target,
        kind: &str,
        intent: &serde_json::Value,
        hidden: &str,
    ) -> Result<ChangeId, StoreError> {
        let tx = self.conn.savepoint()?;
        let id = insert_change_tx(&tx, target, kind, intent)?;
        tx.execute(
            "UPDATE resources SET deleted_at = ?3 WHERE calendar_id = ?1 AND href = ?2",
            params![target.calendar.0, hidden, Timestamp::now().as_second()],
        )?;
        tx.commit()?;
        Ok(id)
    }

    /// Queues a cross-Calendar Move in one transaction: the moved bytes
    /// become a local row in the target Calendar, the source row is
    /// tombstoned, and the Move intent (targeted at the source) is the
    /// one change that pushes both writes. When `cancel` is given (the
    /// source was an unclaimed local Create), cancelling it — deleting
    /// its row and preserving its Split descendants in the source
    /// Calendar — is part of the same transaction, so a crash can
    /// neither strand the Event rowless nor hide it with no intent.
    #[allow(clippy::too_many_arguments)]
    pub fn queue_move_local(
        &mut self,
        calendar: CalendarId,
        href: &str,
        raw: &[u8],
        target: &Target,
        kind: &str,
        intent: &serde_json::Value,
        cancel: Option<Cancellation<'_>>,
        source_raw: &[u8],
    ) -> Result<ChangeId, StoreError> {
        let uid = EventResource::parse(raw)?.uid().to_owned();
        let tx = self.conn.savepoint()?;
        if let Some((delete_rows, creates)) = cancel {
            apply_cancellation_tx(&tx, target.calendar, delete_rows, creates, None)?;
        }
        insert_local_row_tx(&tx, calendar, href, &uid, raw)?;
        if cancel.is_some() {
            // The cancellation deleted the source row whole; put its
            // tombstone back holding the *pre-move* bytes, so the Move
            // change (targeted at the source) has its anchor and a
            // discard restores the Event as it was before the move —
            // edits made with the move go with it when it is discarded.
            insert_local_row_tx(&tx, target.calendar, &target.href, &uid, source_raw)?;
        }
        let tombstoned = tx.execute(
            "UPDATE resources SET deleted_at = ?3
             WHERE calendar_id = ?1 AND href = ?2",
            params![target.calendar.0, target.href, Timestamp::now().as_second()],
        )?;
        if tombstoned != 1 {
            return Err(StoreError::NotALocalRow(format!(
                "no row to move at {}",
                target.href
            )));
        }
        let id = insert_change_tx(&tx, target, kind, intent)?;
        tx.commit()?;
        Ok(id)
    }

    /// Discards a pending Move in one transaction: the source stands
    /// again (untombstoned, or restored as the local Create it was
    /// cancelled from when the move was queued), the target row and
    /// the Move intent go with it (Split descendants preserved as
    /// Creates in the target Calendar, as for a discarded Create) —
    /// a crash must never split the restore from the cancellation and
    /// leave the still-queued Move to complete itself.
    #[allow(clippy::too_many_arguments)]
    pub fn discard_move(
        &mut self,
        source: &Target,
        target_calendar: CalendarId,
        target_href: &str,
        target_delete_rows: &[String],
        target_creates: &[(String, i64, serde_json::Value)],
        restore_raw: Option<&[u8]>,
        move_change: ChangeId,
    ) -> Result<(), StoreError> {
        let tx = self.conn.savepoint()?;
        match restore_raw {
            Some(raw) => {
                let uid = EventResource::parse(raw)?.uid().to_owned();
                insert_local_row_tx(&tx, source.calendar, &source.href, &uid, raw)?;
                insert_change_tx(
                    &tx,
                    source,
                    "create",
                    &serde_json::json!({"v": 1, "uid": uid, "claimed": false}),
                )?;
            }
            None => {
                tx.execute(
                    "UPDATE resources SET deleted_at = NULL
                     WHERE calendar_id = ?1 AND href = ?2",
                    params![source.calendar.0, source.href],
                )?;
            }
        }
        // A destination the server already owns is never hard-deleted
        // by a discard: the Move is resolved (its intent removed, the
        // source restored above) while the server copy stands.
        let target_is_server: Option<bool> = tx
            .query_row(
                "SELECT origin = 'server' FROM resources
                 WHERE calendar_id = ?1 AND href = ?2",
                params![target_calendar.0, target_href],
                |row| row.get::<_, bool>(0),
            )
            .optional()?;
        if target_is_server == Some(true) {
            tx.execute(
                "DELETE FROM pending_changes WHERE seq = ?1",
                [move_change.0],
            )?;
        } else {
            apply_cancellation_tx(
                &tx,
                target_calendar,
                target_delete_rows,
                target_creates,
                Some(move_change),
            )?;
        }
        tx.commit()?;
        Ok(())
    }

    /// Queues a delete and tombstones its row in one transaction: a crash
    /// must never leave a runnable delete intent with the Event still
    /// showing, nor a hidden Event with nothing to delete it server-side.
    /// The intent is inserted first so the tombstone's sweep sees the
    /// reference that keeps the row.
    pub fn queue_delete_local(
        &mut self,
        target: &Target,
        kind: &str,
        intent: &serde_json::Value,
    ) -> Result<ChangeId, StoreError> {
        let tx = self.conn.savepoint()?;
        tx.execute(
            "INSERT INTO pending_changes (calendar_id, href, recurrence_id, kind, intent)
             VALUES (?1, ?2, ?3, ?4, ?5)",
            params![
                target.calendar.0,
                target.href,
                target.recurrence_id,
                kind,
                intent.to_string()
            ],
        )?;
        let id = ChangeId(tx.last_insert_rowid());
        tx.execute(
            "UPDATE resources SET deleted_at = ?3 WHERE calendar_id = ?1 AND href = ?2",
            params![target.calendar.0, target.href, Timestamp::now().as_second()],
        )?;
        purge_unreferenced_tombstones(&tx)?;
        tx.commit()?;
        Ok(id)
    }

    /// Marks a resource deleted locally — the user's own delete — keeping
    /// a tombstone while anything local still refers to it.
    pub fn tombstone(&mut self, calendar: CalendarId, href: &str) -> Result<(), StoreError> {
        let tx = self.conn.transaction()?;
        tx.execute(
            "UPDATE resources SET deleted_at = ?3 WHERE calendar_id = ?1 AND href = ?2",
            params![calendar.0, href, Timestamp::now().as_second()],
        )?;
        purge_unreferenced_tombstones(&tx)?;
        tx.commit()?;
        Ok(())
    }

    /// Brings a tombstoned row back to life: the user undid their delete,
    /// or kept the server's copy in a delete race. The stored copy stands
    /// again exactly as the server last gave it.
    pub fn untombstone(&self, calendar: CalendarId, href: &str) -> Result<(), StoreError> {
        self.conn.execute(
            "UPDATE resources SET deleted_at = NULL WHERE calendar_id = ?1 AND href = ?2",
            params![calendar.0, href],
        )?;
        Ok(())
    }

    /// Removes a locally composed row whole: the Event never reached the
    /// server, so nothing has to be cancelled there. Its Pending changes go
    /// with it. A row the server has confirmed is refused: its copy is
    /// the server's to delete, through a queued delete.
    pub fn remove_resource(&mut self, calendar: CalendarId, href: &str) -> Result<(), StoreError> {
        match self.origin_of(calendar, href)? {
            Some(false) => {}
            _ => {
                return Err(StoreError::NotALocalRow(format!(
                    "{href} has a server copy; only a locally composed row can be removed"
                )));
            }
        }
        let tx = self.conn.transaction()?;
        tx.execute(
            "DELETE FROM resources WHERE calendar_id = ?1 AND href = ?2",
            params![calendar.0, href],
        )?;
        purge_unreferenced_tombstones(&tx)?;
        tx.commit()?;
        Ok(())
    }

    /// Cancels an unclaimed local Create whole: queues a Create intent
    /// for each surviving Split tail (`(href, payload)` pairs), then
    /// removes the head row — cascading its Create/Split intents — all
    /// in one transaction, so a failure or crash mid-way rolls back to
    /// the pre-cancel state instead of stranding a tail or duplicating
    /// its intent on retry.
    pub fn apply_cancellation(
        &mut self,
        calendar: CalendarId,
        delete_rows: &[String],
        creates: &[(String, i64, serde_json::Value)],
        also_delete_change: Option<ChangeId>,
    ) -> Result<(), StoreError> {
        let tx = self.conn.savepoint()?;
        apply_cancellation_tx(&tx, calendar, delete_rows, creates, also_delete_change)?;
        tx.commit()?;
        Ok(())
    }

    /// Settles a replay's 404 observation atomically: only when the
    /// row still carries the ETag, bytes, and version the fetch
    /// started from
    /// (nobody else stored a newer copy meanwhile) and the change
    /// still stands at the expected revision. Tombstones the row,
    /// applies the optional intent rewrite/removal, all in one
    /// transaction — a delayed 404 can neither clear a concurrent
    /// settlement nor hide a newer head. Returns whether it settled.
    ///
    /// The bytes are compared as well as the ETag: a server that
    /// supplies no ETag would otherwise make `None == None` pass for
    /// a copy a concurrent pull replaced with different bytes, and
    /// the stale 404 would hide the replacement. Identical bytes are
    /// the unchanged copy whatever the validator situation.
    #[allow(clippy::too_many_arguments)]
    pub fn settle_gone(
        &mut self,
        change: ChangeId,
        expected_revision: u32,
        calendar: CalendarId,
        href: &str,
        before_etag: Option<&str>,
        before_raw: Option<&[u8]>,
        before_version: Option<u32>,
        new_intent: Option<&serde_json::Value>,
        remove_intent: bool,
    ) -> Result<bool, StoreError> {
        let tx = self.conn.transaction()?;
        let row: Option<(Option<String>, bool, Vec<u8>, i64)> = tx
            .query_row(
                "SELECT etag, origin = 'local', raw, version FROM resources
                  WHERE calendar_id = ?1 AND href = ?2",
                params![calendar.0, href],
                |row| {
                    Ok((
                        row.get::<_, Option<String>>(0)?,
                        row.get::<_, bool>(1)?,
                        row.get::<_, Vec<u8>>(2)?,
                        row.get::<_, i64>(3)?,
                    ))
                },
            )
            .optional()?;
        let Some((etag, local, raw, version)) = row else {
            return Ok(false);
        };
        // The generation is compared too: bytes and ETag can both
        // coincide with the snapshot (a resource recreated identically
        // with no ETag, stored again by a concurrent pull), and only
        // the version knows the row was rewritten meanwhile.
        let version = version.max(0) as u32;
        if local
            || etag.as_deref() != before_etag
            || before_raw != Some(raw.as_slice())
            || before_version != Some(version)
        {
            return Ok(false);
        }
        let current_revision: Option<i64> = tx
            .query_row(
                "SELECT revision FROM pending_changes WHERE seq = ?1",
                [change.0],
                |row| row.get(0),
            )
            .optional()?;
        if current_revision != Some(i64::from(expected_revision)) {
            return Ok(false);
        }
        if let Some(intent) = new_intent {
            tx.execute(
                "UPDATE pending_changes SET intent = ?2, revision = revision + 1
                  WHERE seq = ?1",
                params![change.0, intent.to_string()],
            )?;
        }
        if remove_intent {
            tx.execute("DELETE FROM pending_changes WHERE seq = ?1", [change.0])?;
        }
        tx.execute(
            "UPDATE resources SET deleted_at = ?3
              WHERE calendar_id = ?1 AND href = ?2",
            params![calendar.0, href, Timestamp::now().as_second()],
        )?;
        purge_unreferenced_tombstones(&tx)?;
        tx.commit()?;
        Ok(true)
    }

    /// Forgets a resource the server no longer has, keeping a tombstone
    /// while anything local still refers to it.
    pub fn record_server_deletion(
        &mut self,
        calendar: CalendarId,
        href: &str,
    ) -> Result<(), StoreError> {
        self.tombstone(calendar, href)
    }

    /// Every Occurrence overlapping `window`, expanded on demand, in time
    /// order. Floating times happen at their clock time in `display`.
    ///
    /// The view is computed (ADR 0006): each Event's Pending changes are
    /// replayed over its stored copy in memory, in the order they were
    /// made, so the user's own Event shows their change while it travels.
    /// A reverted change stands as the server copy again; an intent that
    /// cannot apply is skipped, and what is underneath shows.
    pub fn occurrences(
        &self,
        window: Range<Timestamp>,
        display: &TimeZone,
    ) -> Result<Vec<StoredOccurrence>, StoreError> {
        let mut found = Vec::new();
        for local in self.local_events_in(window.clone())? {
            found.extend(
                local
                    .event
                    .occurrences(window.clone(), display)
                    .into_iter()
                    .map(|occurrence| StoredOccurrence {
                        calendar: local.calendar,
                        href: local.href.clone(),
                        occurrence,
                        pending: local.pending,
                        conflict: local.conflict,
                    }),
            );
        }
        found.sort_by_key(|stored| start(&stored.occurrence, display));
        Ok(found)
    }

    /// Every live Event's local view: its stored copy with its Pending
    /// changes replayed over it in the order they were made. A reverted
    /// change stands as the server copy again; an intent that cannot
    /// apply is skipped, and what is underneath shows.
    pub fn local_events(&self) -> Result<Vec<LocalEvent>, StoreError> {
        self.local_events_where("deleted_at IS NULL", [])
    }

    /// The local view of the live Event with `uid` in `calendar`, if any.
    pub fn local_event(
        &self,
        calendar: CalendarId,
        uid: &str,
    ) -> Result<Option<LocalEvent>, StoreError> {
        Ok(self
            .local_events_where(
                "deleted_at IS NULL AND calendar_id = ?1 AND uid = ?2",
                params![calendar.0, uid],
            )?
            .into_iter()
            .next())
    }

    /// How many live resources in `calendar` carry `uid`: more than one
    /// only mid-sync, or on a server breaking RFC 4791's UID rule.
    pub fn live_resources_with_uid(
        &self,
        calendar: CalendarId,
        uid: &str,
    ) -> Result<usize, StoreError> {
        let count: i64 = self.conn.query_row(
            "SELECT COUNT(*) FROM resources
              WHERE deleted_at IS NULL AND calendar_id = ?1 AND uid = ?2",
            params![calendar.0, uid],
            |row| row.get(0),
        )?;
        Ok(usize::try_from(count).unwrap_or(usize::MAX))
    }

    fn local_events_where(
        &self,
        filter: &str,
        params: impl rusqlite::Params,
    ) -> Result<Vec<LocalEvent>, StoreError> {
        self.local_events_matching(filter, params, None)
    }

    /// The live Events that may have an Occurrence in `window`, skipping the
    /// ones whose stored search span cannot reach it. A resource whose span
    /// is not known yet is read and indexed here, once. Pending changes can
    /// move an Event past its stored span, so while any exist every resource
    /// is read, as before.
    pub fn local_events_in(&self, window: Range<Timestamp>) -> Result<Vec<LocalEvent>, StoreError> {
        self.local_events_matching("deleted_at IS NULL", [], Some(&window))
    }

    fn local_events_matching(
        &self,
        filter: &str,
        params: impl rusqlite::Params,
        window: Option<&Range<Timestamp>>,
    ) -> Result<Vec<LocalEvent>, StoreError> {
        let changes = self.pending_changes()?;
        let replayed = replayed_by_resource(&changes);
        let mut found = Vec::new();
        let mut spans = Vec::new();
        let mut read = |rows: &mut rusqlite::Rows<'_>| -> Result<(), StoreError> {
            while let Some(row) = rows.next()? {
                let calendar = CalendarId(row.get(0)?);
                let href: String = row.get(1)?;
                let known: bool = row.get(3)?;
                let flags = replayed
                    .get(&(calendar, href.as_str()))
                    .cloned()
                    .unwrap_or_default();
                // Bytes were parsed when stored; if a newer parser rejects
                // them, the other Events must still show. The raw bytes stay.
                let Ok(mut event) = EventResource::parse(row.get_ref(2)?.as_blob()?) else {
                    continue;
                };
                let span = (!known).then(|| event.search_span());
                for change in flags.changes {
                    if let Some(intent) = Intent::from_stored(&change.kind, &change.intent) {
                        let _ = intent.replay_over(&mut event);
                    }
                }
                found.push(LocalEvent {
                    calendar,
                    href: href.clone(),
                    event,
                    pending: flags.pending,
                    conflict: flags.conflict,
                    last_seen: row
                        .get_ref(4)?
                        .as_blob_or_null()?
                        .and_then(|raw| EventResource::parse(raw).ok()),
                });
                if let Some(span) = span {
                    spans.push((calendar, href, span));
                }
            }
            Ok(())
        };
        match window {
            // Two reads, not one `OR`: each uses its own partial index
            // instead of scanning every raw blob. The window's seconds are
            // this process's own integers, never text from outside.
            Some(window) if changes.is_empty() => {
                let unindexed = "SELECT calendar_id, href, raw, span_known, last_seen_raw FROM resources \
                                  WHERE deleted_at IS NULL AND span_known = 0";
                read(&mut self.conn.prepare(unindexed)?.query([])?)?;
                let open = format!(
                    "SELECT calendar_id, href, raw, span_known, last_seen_raw FROM resources \
                      WHERE deleted_at IS NULL AND span_known = 1 AND span_last IS NULL \
                        AND span_first <= {}",
                    window.end.as_second()
                );
                read(&mut self.conn.prepare(&open)?.query([])?)?;
                let closed = format!(
                    "SELECT calendar_id, href, raw, span_known, last_seen_raw FROM resources \
                      WHERE deleted_at IS NULL AND span_known = 1 AND span_last IS NOT NULL \
                        AND span_last >= {} AND span_first <= {}",
                    window.start.as_second(),
                    window.end.as_second()
                );
                read(&mut self.conn.prepare(&closed)?.query([])?)?;
            }
            _ => {
                let sql = format!(
                    "SELECT calendar_id, href, raw, span_known, last_seen_raw FROM resources WHERE {filter}"
                );
                read(&mut self.conn.prepare(&sql)?.query(params)?)?;
            }
        }
        // The two indexed branches come back unordered.
        found.sort_by(|a, b| {
            a.calendar
                .0
                .cmp(&b.calendar.0)
                .then_with(|| a.href.cmp(&b.href))
        });
        if !spans.is_empty() {
            // One transaction: a store's first read indexes thousands of rows,
            // and each autocommit would be its own fsync.
            let tx = self.conn.unchecked_transaction()?;
            for (calendar, href, span) in spans {
                tx.execute(
                    "UPDATE resources SET span_known = 1, span_first = ?3, span_last = ?4
                      WHERE calendar_id = ?1 AND href = ?2 AND span_known = 0",
                    params![calendar.0, href, span.first, span.last],
                )?;
            }
            tx.commit()?;
        }
        Ok(found)
    }

    /// Queues a change behind every earlier one. Its target resource must
    /// be in the store.
    pub fn queue_change(
        &self,
        target: &Target,
        kind: &str,
        intent: &serde_json::Value,
    ) -> Result<ChangeId, StoreError> {
        self.conn.execute(
            "INSERT INTO pending_changes (calendar_id, href, recurrence_id, kind, intent)
             VALUES (?1, ?2, ?3, ?4, ?5)",
            params![
                target.calendar.0,
                target.href,
                target.recurrence_id,
                kind,
                intent.to_string()
            ],
        )?;
        Ok(ChangeId(self.conn.last_insert_rowid()))
    }

    /// Queues a change that replaces the earlier *pending or conflicted*
    /// change of the same kind on the same target, keeping its place in
    /// the order. This is the offline Reply's amend; any other kind queues
    /// behind everything instead.
    pub fn queue_change_amending(
        &self,
        target: &Target,
        kind: &str,
        intent: &serde_json::Value,
    ) -> Result<ChangeId, StoreError> {
        let existing = self.conn.query_row(
            "SELECT seq FROM pending_changes
              WHERE calendar_id = ?1 AND href = ?2 AND recurrence_id = ?3
                AND kind = ?4 AND state IN ('pending', 'conflict')
              ORDER BY seq DESC LIMIT 1",
            params![target.calendar.0, target.href, target.recurrence_id, kind],
            |row| row.get::<_, i64>(0),
        );
        match existing {
            Ok(seq) => {
                self.conn.execute(
                    "UPDATE pending_changes
                      SET intent = ?5, state = 'pending', conflict_reason = NULL,
                          attempts = 0, next_attempt_at = NULL,
                          revision = revision + 1
                      WHERE seq = ?4",
                    params![
                        target.calendar.0,
                        target.href,
                        target.recurrence_id,
                        seq,
                        intent.to_string()
                    ],
                )?;
                Ok(ChangeId(seq))
            }
            Err(rusqlite::Error::QueryReturnedNoRows) => self.queue_change(target, kind, intent),
            Err(other) => Err(other.into()),
        }
    }

    /// Every Pending change, Conflicts and reverted ones included, oldest
    /// first.
    pub fn pending_changes(&self) -> Result<Vec<PendingChange>, StoreError> {
        let mut stmt = self.conn.prepare(
            "SELECT seq, calendar_id, href, recurrence_id, kind, intent, state,
                    conflict_reason, attempts, next_attempt_at, revision, push_claimed_at_ms,
                    replaced, reverses
             FROM pending_changes ORDER BY seq",
        )?;
        let mut rows = stmt.query([])?;
        let mut changes = Vec::new();
        while let Some(row) = rows.next()? {
            let state = match row.get_ref(6)?.as_str()? {
                "conflict" => ChangeState::Conflict(row.get(7)?),
                "reverted" => ChangeState::Reverted,
                _ => ChangeState::Pending,
            };
            let next_attempt_at: Option<i64> = row.get(9)?;
            let push_claimed_at_ms: Option<i64> = row.get(11)?;
            changes.push(PendingChange {
                id: ChangeId(row.get(0)?),
                target: Target {
                    calendar: CalendarId(row.get(1)?),
                    href: row.get(2)?,
                    recurrence_id: row.get(3)?,
                },
                kind: row.get(4)?,
                intent: serde_json::from_str(row.get_ref(5)?.as_str()?)?,
                state,
                attempts: u32::try_from(row.get::<_, i64>(8)?).unwrap_or(0),
                replaced: row
                    .get_ref(12)?
                    .as_str_or_null()?
                    .map(serde_json::from_str)
                    .transpose()?,
                reverses: row.get::<_, Option<i64>>(13)?.map(ChangeId),
                revision: u32::try_from(row.get::<_, i64>(10)?).unwrap_or(0),
                push_claimed_at: push_claimed_at_ms
                    .map(Timestamp::from_millisecond)
                    .transpose()
                    .map_err(|err| {
                        rusqlite::Error::FromSqlConversionFailure(
                            11,
                            rusqlite::types::Type::Integer,
                            Box::new(err),
                        )
                    })?,
                next_attempt_at: next_attempt_at
                    .map(Timestamp::from_second)
                    .transpose()
                    .map_err(|err| {
                        rusqlite::Error::FromSqlConversionFailure(
                            9,
                            rusqlite::types::Type::Integer,
                            Box::new(err),
                        )
                    })?,
            });
        }
        Ok(changes)
    }

    /// How many of the Account's changes are in each state, for status
    /// reporting: held changes on Disabled Calendars are excluded (they
    /// stay counted in the Account-removal warning's unsynced total).
    pub fn change_counts(&self, account: AccountId) -> Result<ChangeCounts, StoreError> {
        let mut stmt = self.conn.prepare(
            "SELECT p.state, count(*) FROM pending_changes p
               JOIN calendars c ON c.id = p.calendar_id
              WHERE c.account_id = ?1 AND c.disabled = 0 GROUP BY p.state",
        )?;
        let rows = stmt.query_map([account.0], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, i64>(1)?))
        })?;
        let mut counts = ChangeCounts::default();
        for row in rows {
            let (state, how_many) = row?;
            let how_many = u32::try_from(how_many).unwrap_or(u32::MAX);
            match state.as_str() {
                "pending" => counts.pending = how_many,
                "conflict" => counts.conflict = how_many,
                "reverted" => counts.reverted = how_many,
                _ => {}
            }
        }
        Ok(counts)
    }

    /// Drops every reverted change of a Calendar: the user dismissed the
    /// notice that its read-only state reverted them. How many went.
    pub fn dismiss_reverted(&mut self, calendar: CalendarId) -> Result<u32, StoreError> {
        // The notice rows are often the last reference keeping a hidden
        // local row (a reverted Create, say): purge in the same
        // transaction, as remove_change does.
        let tx = self.conn.transaction()?;
        let gone = tx.execute(
            "DELETE FROM pending_changes WHERE calendar_id = ?1 AND state = 'reverted'",
            [calendar.0],
        )?;
        purge_unreferenced_tombstones(&tx)?;
        tx.commit()?;
        Ok(u32::try_from(gone).unwrap_or(u32::MAX))
    }

    /// The lock a sync run holds on a Calendar while it pushes and pulls
    /// it. Take it with the store unlocked: the run waits on it, and the
    /// run holding it needs the store meanwhile.
    pub fn calendar_sync_lock(&self, calendar: CalendarId) -> Arc<Mutex<()>> {
        Arc::clone(self.calendar_sync.borrow_mut().entry(calendar).or_default())
    }

    /// Marks a change as being sent, if it is still a Pending change no
    /// other push is sending: one discarded since the push read
    /// it is not sent, and neither is one already on the wire.
    pub fn begin_push(&self, change: ChangeId) -> Result<PushClaim, StoreError> {
        let pending: bool = self.conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM pending_changes
              WHERE seq = ?1 AND state = 'pending')",
            params![change.0],
            |row| row.get(0),
        )?;
        if !pending {
            return Ok(PushClaim::Gone);
        }
        if self.in_flight.borrow().contains_key(&change) {
            return Ok(PushClaim::Busy);
        }
        // The claim is durable before any request goes out (issue
        // #94): cleared when the outcome is recorded, so a crash
        // mid-push leaves evidence the write may have landed. A
        // leftover claim refuses discard until a later push settles the
        // change — and a push that finds one already there inherits
        // it: it must not clear evidence of a write it never sent.
        let inherited: Option<i64> = self.conn.query_row(
            "SELECT push_claimed_at_ms FROM pending_changes WHERE seq = ?1",
            params![change.0],
            |row| row.get(0),
        )?;
        if inherited.is_some() {
            self.in_flight.borrow_mut().insert(change, None);
            return Ok(PushClaim::Claimed);
        }
        let token = now_ms();
        match self.conn.execute(
            "UPDATE pending_changes SET push_claimed_at_ms = ?2
              WHERE seq = ?1 AND state = 'pending'",
            params![change.0, token],
        ) {
            Ok(1) => {
                self.in_flight.borrow_mut().insert(change, Some(token));
                Ok(PushClaim::Claimed)
            }
            Ok(_) => Ok(PushClaim::Gone),
            Err(err) => Err(err.into()),
        }
    }

    /// Clears the mark once the push recorded the change's outcome —
    /// the durable claim too (issue #94), including settled pushes
    /// that recorded no outcome because nothing was sent. A claim
    /// this push inherited is kept: a pre-write failure now proves
    /// nothing about the earlier push that left it. A failed clear
    /// leaves a refusal a later settled push clears.
    pub fn end_push(&self, change: ChangeId) -> Result<(), StoreError> {
        let token = self.in_flight.borrow_mut().remove(&change);
        if let Some(Some(token)) = token {
            self.conn.execute(
                "UPDATE pending_changes
                  SET push_claimed_at_ms = NULL
                  WHERE seq = ?1 AND push_claimed_at_ms = ?2",
                params![change.0, token],
            )?;
        }
        Ok(())
    }

    /// Whether a push is sending the change right now.
    pub fn is_in_flight(&self, change: ChangeId) -> bool {
        self.in_flight.borrow().contains_key(&change)
    }

    /// Counts one more failed push of a change, and when the next one may
    /// try again. `None` means "as soon as possible" again.
    pub fn note_attempt(
        &self,
        change: ChangeId,
        next_attempt_at: Option<Timestamp>,
    ) -> Result<(), StoreError> {
        self.conn.execute(
            "UPDATE pending_changes
              SET attempts = attempts + 1, next_attempt_at = ?2,
                  push_claimed_at_ms = NULL
              WHERE seq = ?1",
            params![change.0, next_attempt_at.map(|at| at.as_second())],
        )?;
        Ok(())
    }

    /// The attempt count stored for a change, if it still exists. A push
    /// recording an attempt unconditionally computes its backoff from
    /// this rather than the snapshot it claimed, which an amendment may
    /// have reset meanwhile (issue #226).
    pub fn attempts(&self, change: ChangeId) -> Result<Option<u32>, StoreError> {
        let attempts: Option<i64> = self
            .conn
            .query_row(
                "SELECT attempts FROM pending_changes WHERE seq = ?1",
                params![change.0],
                |row| row.get(0),
            )
            .optional()?;
        Ok(attempts.map(|count| u32::try_from(count).unwrap_or(0)))
    }

    /// Counts one more failed push whose write may have landed
    /// unconfirmed, even if the Pending intent was amended meanwhile.
    pub fn note_unconfirmed_attempt(
        &self,
        change: ChangeId,
        next_attempt_at: Option<Timestamp>,
    ) -> Result<(), StoreError> {
        self.conn.execute(
            "UPDATE pending_changes
              SET attempts = attempts + 1, next_attempt_at = ?2,
                  push_claimed_at_ms = NULL
              WHERE seq = ?1",
            params![change.0, next_attempt_at.map(|next| next.as_second())],
        )?;
        Ok(())
    }

    /// Counts one more failed push — only when the change is still the
    /// revision that was sent: an amendment meanwhile owns the intent.
    /// Whether the attempt was noted.
    pub fn note_attempt_at_revision(
        &self,
        change: ChangeId,
        revision: u32,
        next_attempt_at: Option<Timestamp>,
    ) -> Result<bool, StoreError> {
        let gone = self.conn.execute(
            "UPDATE pending_changes
              SET attempts = attempts + 1, next_attempt_at = ?3,
                  push_claimed_at_ms = NULL
              WHERE seq = ?1 AND revision = ?2",
            params![
                change.0,
                i64::from(revision),
                next_attempt_at.map(|at| at.as_second())
            ],
        )?;
        Ok(gone == 1)
    }

    /// Marks a Conflict — only for the revision that was sent; an
    /// amended intent stays pending for its own push. Whether it marked.
    pub fn mark_conflict_at_revision(
        &self,
        change: ChangeId,
        revision: u32,
        reason: &str,
    ) -> Result<bool, StoreError> {
        let gone = self.conn.execute(
            "UPDATE pending_changes
              SET state = 'conflict', conflict_reason = ?3,
                  push_claimed_at_ms = NULL
              WHERE seq = ?1 AND revision = ?2",
            params![change.0, i64::from(revision), reason],
        )?;
        Ok(gone == 1)
    }

    /// The session's actions, for Undo.
    pub fn history(&self) -> RefMut<'_, History> {
        self.history.borrow_mut()
    }

    pub(crate) fn note_revived(&self, calendar: CalendarId, uid: &str) {
        self.revived.borrow_mut().insert((calendar, uid.to_owned()));
    }

    pub(crate) fn was_revived(&self, calendar: CalendarId, uid: &str) -> bool {
        self.revived.borrow().contains(&(calendar, uid.to_owned()))
    }

    /// Saves what a change's write is about to replace on the server, for
    /// the revision being sent. Whether that revision still stands.
    pub fn note_replaced(
        &self,
        change: ChangeId,
        revision: u32,
        replaced: &Replaced,
    ) -> Result<bool, StoreError> {
        let noted = self.conn.execute(
            "UPDATE pending_changes SET replaced = ?3 WHERE seq = ?1 AND revision = ?2",
            params![
                change.0,
                i64::from(revision),
                serde_json::to_string(replaced)?
            ],
        )?;
        Ok(noted == 1)
    }

    /// Forgets what a refused write was about to replace: it replaced
    /// nothing.
    pub fn forget_replaced(&self, change: ChangeId, revision: u32) -> Result<(), StoreError> {
        self.conn.execute(
            "UPDATE pending_changes SET replaced = NULL WHERE seq = ?1 AND revision = ?2",
            params![change.0, i64::from(revision)],
        )?;
        Ok(())
    }

    /// [`Store::note_replaced`] once the Event stands on the server, while
    /// the rest of the change is still to do.
    pub fn note_landed(
        &self,
        change: ChangeId,
        revision: u32,
        replaced: &Replaced,
    ) -> Result<bool, StoreError> {
        let noted = self.note_replaced(change, revision, replaced)?;
        if noted {
            crate::undo::correct(&mut self.history.borrow_mut(), change, None, Some(replaced));
        }
        Ok(noted)
    }

    /// Names the earlier change this one takes back, if that still waits.
    pub fn set_reverses(
        &self,
        change: ChangeId,
        reverses: Option<ChangeId>,
    ) -> Result<(), StoreError> {
        self.conn.execute(
            "UPDATE pending_changes SET reverses = ?2 WHERE seq = ?1",
            params![change.0, reverses.map(|id| id.0)],
        )?;
        Ok(())
    }

    /// Settles a restored Event the server already has, at `found`, where
    /// another client or an earlier attempt put it: the server's copy takes
    /// the local row's place, with every later change to it. A Delete among
    /// them keeps it hidden.
    pub fn adopt_restored(
        &mut self,
        change: ChangeId,
        revision: u32,
        target: &Target,
        found: &str,
        etag: Option<&str>,
        raw: &[u8],
    ) -> Result<bool, StoreError> {
        let copy = self.read_fetched(target.calendar, found, raw)?;
        let tx = self.conn.transaction()?;
        let Some((reversal, replaced)) = settle_change_tx(&tx, change, revision)? else {
            return Ok(false);
        };
        copy.upsert(&tx, target.calendar, found, etag, raw)?;
        tx.execute(
            "UPDATE pending_changes SET href = ?3 WHERE calendar_id = ?1 AND href = ?2",
            params![target.calendar.0, target.href, found],
        )?;
        tx.execute(
            "DELETE FROM resources
              WHERE calendar_id = ?1 AND href = ?2 AND origin = 'local'",
            params![target.calendar.0, target.href],
        )?;
        keep_deleted_tx(&tx, target.calendar, found)?;
        purge_unreferenced_tombstones(&tx)?;
        tx.commit()?;
        self.arrived.borrow_mut().extend(copy.arrived);
        crate::undo::settled(
            &mut self.history.borrow_mut(),
            change,
            reversal,
            replaced.as_ref(),
        );
        Ok(true)
    }

    /// Drops a change — only the revision that was sent. An amendment
    /// made while its push was in flight keeps its intent queued for the
    /// next push. Whether the row went.
    pub fn remove_change_at_revision(
        &mut self,
        change: ChangeId,
        revision: u32,
    ) -> Result<bool, StoreError> {
        let tx = self.conn.transaction()?;
        let Some((reversal, replaced)) = settle_change_tx(&tx, change, revision)? else {
            return Ok(false);
        };
        purge_unreferenced_tombstones(&tx)?;
        tx.commit()?;
        crate::undo::settled(
            &mut self.history.borrow_mut(),
            change,
            reversal,
            replaced.as_ref(),
        );
        Ok(true)
    }

    /// Drops a pending Split and its still-local tail row in one
    /// transaction. A tail the server already confirms (the create
    /// landed, its bookkeeping did not) is left standing: only the
    /// intent goes.
    /// Puts a change back to pending, fresh: the user retried it, or a
    /// resolution amended it. Backoff and Conflict reason are forgotten;
    /// an outstanding durable claim is not — retry sent no request, so
    /// it proves nothing about a possibly landed earlier write.
    pub fn mark_pending(&self, change: ChangeId) -> Result<(), StoreError> {
        self.conn.execute(
            "UPDATE pending_changes
              SET state = 'pending', conflict_reason = NULL,
                  attempts = 0, next_attempt_at = NULL
              WHERE seq = ?1",
            [change.0],
        )?;
        Ok(())
    }

    /// Rewrites a change's intent in place — a resolution amending it,
    /// like "delete anyway" marking the delete forced.
    pub fn set_intent(
        &self,
        change: ChangeId,
        intent: &serde_json::Value,
    ) -> Result<(), StoreError> {
        self.set_intent_checked(change, intent).map(|_| ())
    }

    /// Like `set_intent`, but reports whether a row was actually
    /// updated: a change discarded while its push was in flight has no
    /// row left to mark, and the push must stop instead of sending a
    /// write for an intent the user already dropped.
    pub fn set_intent_checked(
        &self,
        change: ChangeId,
        intent: &serde_json::Value,
    ) -> Result<bool, StoreError> {
        let updated = self.conn.execute(
            "UPDATE pending_changes SET intent = ?2 WHERE seq = ?1",
            params![change.0, intent.to_string()],
        )?;
        Ok(updated == 1)
    }

    /// Rewrites a change's intent only at the expected revision,
    /// bumping it: the compare and the write share one lock, so a
    /// concurrent push cannot clear or confirm over this push's
    /// attempt. Returns the new revision, or `None` when the row is
    /// gone or another transition landed first.
    pub fn set_intent_at_revision(
        &self,
        change: ChangeId,
        expected_revision: u32,
        intent: &serde_json::Value,
    ) -> Result<Option<u32>, StoreError> {
        let updated = self.conn.execute(
            "UPDATE pending_changes
              SET intent = ?2, revision = revision + 1
              WHERE seq = ?1 AND revision = ?3",
            params![change.0, intent.to_string(), i64::from(expected_revision)],
        )?;
        Ok((updated == 1).then(|| expected_revision + 1))
    }

    /// Rewrites a change's intent unconditionally, advancing its
    /// revision in the same operation, and returns the new revision:
    /// the forced path for a write this push itself just proved (a
    /// direct 2xx) whose CAS lost to a concurrent push's transition.
    /// The returned token invalidates every earlier attempt's outcome
    /// for this change, exactly as a won CAS would — reading the
    /// standing revision afterwards could adopt a token that belongs
    /// to the concurrent attempt instead. `None` when no row stands.
    pub fn set_intent_bumping_revision(
        &self,
        change: ChangeId,
        intent: &serde_json::Value,
    ) -> Result<Option<u32>, StoreError> {
        let updated = self.conn.execute(
            "UPDATE pending_changes SET intent = ?2, revision = revision + 1
              WHERE seq = ?1",
            params![change.0, intent.to_string()],
        )?;
        if updated != 1 {
            return Ok(None);
        }
        let revision: i64 = self.conn.query_row(
            "SELECT revision FROM pending_changes WHERE seq = ?1",
            [change.0],
            |row| row.get(0),
        )?;
        Ok(u32::try_from(revision).ok())
    }

    /// Marks a Split Attempted and saves its recomposed tail row in one
    /// transaction, only from the expected phase+revision: a discard
    /// or a concurrent push's transition since the snapshot aborts the
    /// whole thing (no tail written, no phase marked), and a landed
    /// mark makes the tail's existence and the phase agree atomically.
    /// Returns the new revision.
    #[allow(clippy::too_many_arguments)]
    pub fn save_split_tail_attempt(
        &mut self,
        change: ChangeId,
        expected_phase: &str,
        expected_revision: u32,
        intent: &serde_json::Value,
        calendar: CalendarId,
        tail_href: &str,
        tail_raw: &[u8],
    ) -> Result<Option<u32>, StoreError> {
        let tx = self.conn.transaction()?;
        let current: Option<(String, i64)> = tx
            .query_row(
                "SELECT intent, revision FROM pending_changes WHERE seq = ?1",
                [change.0],
                |row| Ok((row.get::<_, String>(0)?, row.get::<_, i64>(1)?)),
            )
            .optional()?;
        let Some((current_intent, revision)) = current else {
            return Ok(None);
        };
        if revision != i64::from(expected_revision) {
            return Ok(None);
        }
        let phase = serde_json::from_str::<serde_json::Value>(&current_intent)
            .ok()
            .map(
                |value| match value.get("phase").and_then(serde_json::Value::as_str) {
                    Some(phase) => phase.to_owned(),
                    None if value
                        .get("truncated")
                        .and_then(serde_json::Value::as_bool)
                        .unwrap_or(false) =>
                    {
                        "attempted".to_owned()
                    }
                    None => "none".to_owned(),
                },
            )
            .unwrap_or_else(|| "none".to_owned());
        if phase != expected_phase {
            return Ok(None);
        }
        let uid = EventResource::parse(tail_raw)?.uid().to_owned();
        tx.execute(
            "UPDATE pending_changes SET intent = ?2, revision = revision + 1
              WHERE seq = ?1",
            params![change.0, intent.to_string()],
        )?;
        // A server-origin tail row (a concurrent push already created
        // it) is left standing; only a purely local tail is rewritten.
        let tail_origin: Option<bool> = tx
            .query_row(
                "SELECT origin = 'server' FROM resources
                  WHERE calendar_id = ?1 AND href = ?2",
                params![calendar.0, tail_href],
                |row| row.get::<_, bool>(0),
            )
            .optional()?;
        if tail_origin != Some(true) {
            tx.execute(
                "INSERT INTO resources (calendar_id, href, uid, etag, raw, origin)
                 VALUES (?1, ?2, ?3, NULL, ?4, 'local')
                 ON CONFLICT (calendar_id, href) DO UPDATE
                 SET uid = excluded.uid, raw = excluded.raw, deleted_at = NULL,
                     version = resources.version + 1",
                params![calendar.0, tail_href, uid, tail_raw],
            )?;
            learn_contacts(&tx, calendar, tail_raw)?;
        }
        // A Delete already queued on this tail keeps it hidden: the
        // recompose must not resurrect it in the occurrence view.
        let tail_delete_pending: bool = tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM pending_changes
              WHERE calendar_id = ?1 AND state = 'pending'
                AND (href = ?2 AND kind IN ('delete', 'move')
                  OR kind = 'rejoin' AND json_extract(intent, '$.href') = ?2))",
            params![calendar.0, tail_href],
            |row| row.get(0),
        )?;
        if tail_delete_pending {
            tx.execute(
                "UPDATE resources SET deleted_at = ?3
                  WHERE calendar_id = ?1 AND href = ?2",
                params![calendar.0, tail_href, Timestamp::now().as_second()],
            )?;
        }
        tx.commit()?;
        Ok(Some(expected_revision + 1))
    }

    pub fn mark_conflict(&self, change: ChangeId, reason: &str) -> Result<(), StoreError> {
        self.set_state(change, "conflict", Some(reason))
    }

    pub fn mark_reverted(&self, change: ChangeId) -> Result<(), StoreError> {
        self.set_state(change, "reverted", None)
    }

    /// Puts a change back to the reverted state, remembering why.
    pub fn mark_reverted_with_reason(
        &self,
        change: ChangeId,
        reason: &str,
    ) -> Result<(), StoreError> {
        self.set_state(change, "reverted", Some(reason))
    }

    /// Drops a change: it reached the server, or the user discarded it.
    /// Cancels a queued Delete whole: the tombstone lifts and the intent
    /// goes in one transaction. Splitting the two would let a crash
    /// between them leave the Delete queued over a live row — the
    /// next push would then delete the server Event the user kept.
    pub fn cancel_delete(
        &mut self,
        change: ChangeId,
        calendar: CalendarId,
        href: &str,
    ) -> Result<(), StoreError> {
        let tx = self.conn.savepoint()?;
        tx.execute(
            "UPDATE resources SET deleted_at = NULL WHERE calendar_id = ?1 AND href = ?2",
            params![calendar.0, href],
        )?;
        tx.execute("DELETE FROM pending_changes WHERE seq = ?1", [change.0])?;
        purge_unreferenced_tombstones(&tx)?;
        tx.commit()?;
        Ok(())
    }

    pub fn remove_change(&mut self, change: ChangeId) -> Result<(), StoreError> {
        let tx = self.conn.savepoint()?;
        tx.execute("DELETE FROM pending_changes WHERE seq = ?1", [change.0])?;
        purge_unreferenced_tombstones(&tx)?;
        tx.commit()?;
        Ok(())
    }

    fn set_state(
        &self,
        change: ChangeId,
        state: &str,
        reason: Option<&str>,
    ) -> Result<(), StoreError> {
        self.conn.execute(
            "UPDATE pending_changes SET state = ?2, conflict_reason = ?3 WHERE seq = ?1",
            params![change.0, state, reason],
        )?;
        Ok(())
    }
}

/// The Pending changes that shape each resource's local view, by row: its
/// pending and Conflict flags, and the intents to replay in the order they
/// were made. A Split flags the new Series' row too; a reverted change is
/// neither, for the server copy stands again.
fn replayed_by_resource<'a>(
    changes: &'a [PendingChange],
) -> HashMap<(CalendarId, &'a str), ReplayFlags<'a>> {
    let mut by: HashMap<(CalendarId, &'a str), ReplayFlags<'a>> = HashMap::new();
    for change in changes {
        let (pending, conflict) = match &change.state {
            ChangeState::Pending => (true, false),
            ChangeState::Conflict(_) => (false, true),
            ChangeState::Reverted => continue,
        };
        for key in affected_rows(change) {
            let entry = by.entry(key).or_default();
            entry.pending |= pending;
            entry.conflict |= conflict;
            // The Split replays its truncation over its own row; its tail
            // row's bytes are already its local view.
            if key.1 == change.target.href {
                entry.changes.push(change);
            }
        }
    }
    by
}

/// The rows one Pending change names: its target, a Split's new Series, and
/// a Move's destination. Only the target's bytes are replayed; the others
/// carry the change's status.
fn affected_rows(change: &PendingChange) -> impl Iterator<Item = (CalendarId, &str)> {
    let target = Some((change.target.calendar, change.target.href.as_str()));
    let tail = Intent::split_tail_href(&change.kind, &change.intent)
        .map(|href| (change.target.calendar, href));
    // A Move's destination card shows the Move's pending/conflict state even
    // though the intent is keyed to the source (whose row is hidden): status
    // only - the destination row's bytes are already its local view, so the
    // intent must not replay over them.
    let destination = match Intent::from_stored(&change.kind, &change.intent) {
        Some(Intent::Move { calendar_id, .. }) => change
            .intent
            .get("href")
            .and_then(serde_json::Value::as_str)
            .map(|href| (CalendarId::from_raw(calendar_id), href)),
        _ => None,
    };
    [target, tail, destination].into_iter().flatten()
}

/// A fingerprint of the Pending changes naming each row, by identity: the
/// Reminder projection is rebuilt when it changes (#328). Every write to
/// `pending_changes` - queue, amend, discard, revert, remove - changes it,
/// so no write path can miss its invalidation; a mismatch on read is the
/// safety net.
fn pending_stamps(changes: &[PendingChange]) -> HashMap<(i64, String), String> {
    use std::fmt::Write as _;

    let mut stamps: HashMap<(i64, String), String> = HashMap::new();
    for change in changes {
        let state = match &change.state {
            ChangeState::Pending => "pending",
            ChangeState::Conflict(_) => "conflict",
            ChangeState::Reverted => "reverted",
        };
        for (calendar, href) in affected_rows(change) {
            let stamp = stamps.entry((calendar.0, href.to_owned())).or_default();
            let intent = change.intent.to_string();
            // Lengths separate the parts, so no crafted intent can forge
            // another change's fingerprint.
            let _ = write!(
                stamp,
                "{}:{}:{}:{}:{}:{}:{};",
                change.id.0,
                change.revision,
                state,
                change.kind.len(),
                change.kind,
                intent.len(),
                intent
            );
        }
    }
    stamps
}

/// Whether a resource's projected firings need rebuilding: never built, or
/// built from other Pending changes.
fn reminder_stale(one: &Meta, stamp: Option<&str>) -> bool {
    !one.known || one.pending.as_deref() != stamp
}

/// An Occurrence's start and end as instants, All-day dates at midnight in
/// the Display zone.
fn placed_span(one: &crate::ical::Placed, display: &TimeZone) -> Option<(i64, i64)> {
    match one.occurrence.when {
        When::Timed { start, end } => Some((start.as_second(), end.as_second())),
        When::AllDay { start, end } => {
            let midnight = |date: jiff::civil::Date| {
                date.to_zoned_datetime(display.clone())
                    .ok()
                    .map(|zoned| zoned.timestamp().as_second())
            };
            Some((midnight(start)?, midnight(end)?))
        }
    }
}

/// One Occurrence's span and clock for the Reminder projection: the span
/// either as instants or as wall-clock components, and which they are.
#[derive(Clone)]
struct OccurrenceInfo {
    span: Option<(i64, i64)>,
    /// 0 an instant, 1 a Floating wall clock, 2 All-day dates.
    wall: i64,
}

/// The span and clock of one Occurrence, zone-independent for Floating and
/// All-day times so a Display-zone change rebuilds nothing (#328).
fn occurrence_info(one: &crate::ical::Placed, display: &TimeZone) -> Option<OccurrenceInfo> {
    match one.occurrence.when {
        When::AllDay { start, end } => Some(OccurrenceInfo {
            span: Some((crate::ical::wall_date(start)?, crate::ical::wall_date(end)?)),
            wall: 2,
        }),
        // Floating times belong to no zone: their wall clock is what the
        // Display zone places at query time.
        When::Timed { .. } if one.zone.is_none() => {
            let (start, end) = one.local?;
            Some(OccurrenceInfo {
                span: Some((
                    crate::ical::wall_seconds(start)?,
                    crate::ical::wall_seconds(end)?,
                )),
                wall: 1,
            })
        }
        When::Timed { .. } => Some(OccurrenceInfo {
            span: placed_span(one, display),
            wall: 0,
        }),
    }
}

/// A projected span in `display`: an instant stays, a wall clock resolves,
/// an All-day date starts its day.
fn resolve_span(display: &TimeZone, at: Option<i64>, wall: i64) -> Option<i64> {
    let at = at?;
    match wall {
        0 => Some(at),
        1 => crate::ical::resolve_wall(display, at),
        _ => {
            let date = TimeZone::UTC
                .to_datetime(Timestamp::from_second(at).ok()?)
                .date();
            date.to_zoned_datetime(display.clone())
                .ok()
                .map(|zoned| zoned.timestamp().as_second())
        }
    }
}

/// One resource's flags and intents for the read overlay.
#[derive(Clone, Default)]
struct ReplayFlags<'a> {
    pending: bool,
    conflict: bool,
    changes: Vec<&'a PendingChange>,
}

/// Hard-deletes every tombstone nothing refers to any more. Every table
/// that refers to resources must be checked here.
/// A cancelled Create's effects: the rows to delete and its preserved
/// Split descendants (href, queue seq, create payload) to keep.
pub type Cancellation<'a> = (&'a [String], &'a [(String, i64, serde_json::Value)]);
/// The owned form, while a queue is still computing it.
pub type OwnedCancellation = (Vec<String>, Vec<(String, i64, serde_json::Value)>);

/// Someone an Event names, as attendee suggestions know them.
pub struct LearnedContact {
    pub address: String,
    pub name: Option<String>,
}

/// A learned contact as the user sees it: with their edit, if they made one.
pub struct ShownContact {
    pub calendar: CalendarId,
    /// The Calendar's effective name.
    pub calendar_name: String,
    pub address: String,
    pub name: Option<String>,
    pub edited: bool,
}

/// What became of an edit of a learned contact.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ContactEditOutcome {
    Saved,
    /// The Calendar has no such contact.
    UnknownContact,
    /// Another contact of the Calendar is shown with the new address.
    AddressTaken,
    /// The new address is one of the user's own.
    OwnAddress,
}

/// The addresses the user is known by in `calendar`'s Account; empty when
/// none is known, or without an Account (a Subscription).
fn own_addresses(conn: &Connection, calendar: CalendarId) -> Result<Vec<String>, StoreError> {
    let found = conn
        .prepare_cached(
            "SELECT a.email_address, a.user_addresses, a.alias_addresses
               FROM calendars AS c JOIN accounts AS a ON a.id = c.account_id
              WHERE c.id = ?1",
        )?
        .query_row([calendar.0], |row| {
            let email: String = row.get(0)?;
            Ok(effective_addresses(
                &email,
                &addresses(row.get(1)?),
                &addresses(row.get(2)?),
            ))
        })
        .optional()?;
    Ok(found.unwrap_or_default())
}

fn is_own_address(own: &[String], address: &str) -> bool {
    own.iter().any(|mine| same_address(mine, address))
}

/// `people` but for the user, whose stored contacts go too: an address may
/// have been learned before it was known to be theirs.
fn forget_and_leave_out_own(
    conn: &Connection,
    calendar: CalendarId,
    mut people: Vec<LearnedContact>,
) -> Result<Vec<LearnedContact>, StoreError> {
    let own = own_addresses(conn, calendar)?;
    forget_own_contacts(conn, calendar, &own)?;
    people.retain(|person| !is_own_address(&own, &person.address));
    Ok(people)
}

/// Every way a contact's stored address may spell one of the `own` ones, case
/// aside.
fn own_spellings(own: &[String]) -> impl Iterator<Item = String> {
    own.iter()
        .map(|mine| bare_address(mine.trim()))
        .filter(|mine| !mine.is_empty())
        .flat_map(|mine| [mine.to_owned(), format!("mailto:{mine}")])
}

/// Whether [`forget_own_contacts`] has anything to remove.
fn has_own_contacts(conn: &Connection, calendar: CalendarId) -> Result<bool, StoreError> {
    let mut stored = conn.prepare_cached(
        "SELECT 1 FROM learned_contacts WHERE calendar_id = ?1 AND address = ?2
         UNION ALL
         SELECT 1 FROM learned_contact_edits
          WHERE calendar_id = ?1 AND (learned_address = ?2 OR address = ?2)",
    )?;
    for mine in own_spellings(&own_addresses(conn, calendar)?) {
        if stored.exists(params![calendar.0, mine])? {
            return Ok(true);
        }
    }
    Ok(false)
}

/// Removes what `calendar` learned about the user's `own` addresses, and the
/// edits that show a contact with one: that contact is shown as learned
/// again. Deleted contacts stay remembered.
fn forget_own_contacts(
    conn: &Connection,
    calendar: CalendarId,
    own: &[String],
) -> Result<(), StoreError> {
    let mut unlearn = conn
        .prepare_cached("DELETE FROM learned_contacts WHERE calendar_id = ?1 AND address = ?2")?;
    let mut unedit = conn.prepare_cached(
        "DELETE FROM learned_contact_edits
          WHERE calendar_id = ?1 AND (learned_address = ?2 OR address = ?2)
         RETURNING learned_address",
    )?;
    let mut restored: Vec<String> = vec![];
    for mine in own_spellings(own) {
        unlearn.execute(params![calendar.0, mine])?;
        let rows = unedit.query_map(params![calendar.0, mine], |row| row.get(0))?;
        for learned in rows {
            restored.push(learned?);
        }
    }
    // The user may have given the address such an edit left to another
    // contact, which keeps it: no address is shown twice.
    let mut give_way = conn.prepare_cached(
        "DELETE FROM learned_contacts
          WHERE calendar_id = ?1 AND address = ?2
            AND EXISTS (SELECT 1 FROM learned_contact_edits
                         WHERE calendar_id = ?1 AND address = ?2)",
    )?;
    for learned in restored {
        give_way.execute(params![calendar.0, learned])?;
    }
    Ok(())
}

/// Learns the contacts of every resource `calendar` stores, which is then
/// filled for good.
fn learn_stored(conn: &Connection, calendar: CalendarId) -> Result<(), StoreError> {
    let mut stmt = conn.prepare("SELECT raw FROM resources WHERE calendar_id = ?1")?;
    let mut rows = stmt.query([calendar.0])?;
    while let Some(row) = rows.next()? {
        learn_contacts(conn, calendar, row.get_ref(0)?.as_blob()?)?;
    }
    conn.execute(
        "UPDATE calendars SET contacts_filled = 1 WHERE id = ?1",
        [calendar.0],
    )?;
    Ok(())
}

/// [`learn_stored`] in every Calendar of `account` not filled yet. Called
/// before the Account's addresses change: filled later, a Calendar would learn
/// an address that was the user's when its Events were stored.
fn fill_account_contacts(conn: &Connection, account: AccountId) -> Result<(), StoreError> {
    let calendars = conn
        .prepare("SELECT id FROM calendars WHERE account_id = ?1 AND NOT contacts_filled")?
        .query_map([account.0], |row| row.get(0).map(CalendarId))?
        .collect::<Result<Vec<_>, _>>()?;
    for calendar in calendars {
        learn_stored(conn, calendar)?;
    }
    Ok(())
}

/// [`forget_own_contacts`] in every Calendar of `account`.
fn forget_account_contacts(conn: &Connection, account: AccountId) -> Result<(), StoreError> {
    let calendars = conn
        .prepare("SELECT id FROM calendars WHERE account_id = ?1")?
        .query_map([account.0], |row| row.get(0).map(CalendarId))?
        .collect::<Result<Vec<_>, _>>()?;
    for calendar in calendars {
        forget_own_contacts(conn, calendar, &own_addresses(conn, calendar)?)?;
    }
    Ok(())
}

/// The address `calendar` learned the contact at `address` with: `address` is
/// the one it is shown with, or else the learned one itself.
fn learned_address(
    conn: &Connection,
    calendar: CalendarId,
    address: &str,
) -> Result<Option<String>, StoreError> {
    Ok(conn.query_row(
        "SELECT ifnull(
             (SELECT learned_address FROM learned_contact_edits
               WHERE calendar_id = ?1 AND address = ?2),
             (SELECT address FROM learned_contacts
               WHERE calendar_id = ?1 AND address = ?2))",
        params![calendar.0, address],
        |row| row.get(0),
    )?)
}

/// Learns the people an Event resource names as its Calendar's contacts;
/// called wherever a resource is stored, in the same transaction. The user is
/// never one of them. A resource no parser reads, or without an Occurrence,
/// teaches nothing.
fn learn_contacts(conn: &Connection, calendar: CalendarId, raw: &[u8]) -> Result<(), StoreError> {
    let Ok(event) = EventResource::parse(raw) else {
        return Ok(());
    };
    let people = event
        .all_people()
        .map(|person| (person.email(), person.name.clone()));
    let found = learnable_people(people);
    // Most Events name nobody.
    if found.is_empty() {
        return Ok(());
    }
    let found = forget_and_leave_out_own(conn, calendar, found)?;
    // Expanding is the costly part.
    if found.is_empty() {
        return Ok(());
    }
    // A Floating or All-day start is told on UTC: a row can't follow the
    // Display zone, and hours don't matter to a suggestion.
    let start = match event.first_occurrence(&TimeZone::UTC) {
        Some(When::Timed { start, .. }) => Some(start.as_second()),
        Some(When::AllDay { start, .. }) => wall_seconds(start.at(0, 0, 0, 0)),
        None => None,
    };
    let Some(start) = start else {
        return Ok(());
    };
    note_contacts(conn, calendar, &found, start, Timestamp::now().as_second())
}

/// The people worth learning among `people`'s `(address, name)`s, each once.
/// One Event may name a person twice (an Override, the organizer as an
/// attendee): the first name it gives counts.
fn learnable_people(people: impl Iterator<Item = (String, Option<String>)>) -> Vec<LearnedContact> {
    let mut found: Vec<LearnedContact> = vec![];
    for (address, name) in people {
        let address = address.trim();
        if !is_email_address(address) {
            continue;
        }
        let name = name
            .as_deref()
            .map(str::trim)
            .filter(|name| !name.is_empty() && is_contact_name(name, address))
            .map(str::to_owned);
        match found
            .iter_mut()
            .find(|seen| seen.address.eq_ignore_ascii_case(address))
        {
            Some(seen) => seen.name = seen.name.take().or(name),
            None => found.push(LearnedContact {
                address: address.to_owned(),
                name,
            }),
        }
    }
    found
}

/// Notes that `calendar` met or invited `people`, as [`learnable_people`]
/// gives them, at `at`; `now` tells whether that is still to come. The one
/// way anybody is learned, so the one place that leaves out a contact the
/// user edited or deleted, by the address it was learned with and by the
/// edited one.
fn note_contacts(
    conn: &Connection,
    calendar: CalendarId,
    people: &[LearnedContact],
    at: i64,
    now: i64,
) -> Result<(), StoreError> {
    let mut select = conn.prepare_cached(
        "SELECT address, name, first_at, reached_at, last_at,
                named_first_at, named_reached_at, named_last_at
           FROM learned_contacts
          WHERE calendar_id = ?1 AND address = ?2",
    )?;
    let mut delete = conn
        .prepare_cached("DELETE FROM learned_contacts WHERE calendar_id = ?1 AND address = ?2")?;
    let mut insert = conn.prepare_cached(
        "INSERT INTO learned_contacts
             (calendar_id, address, name, first_at, reached_at, last_at,
              named_first_at, named_reached_at, named_last_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
    )?;
    let mut settled = conn.prepare_cached(
        "SELECT 1 FROM learned_contact_edits
          WHERE calendar_id = ?1 AND (learned_address = ?2 OR address = ?2)
         UNION ALL
         SELECT 1 FROM forgotten_contacts WHERE calendar_id = ?1 AND address = ?2",
    )?;
    for LearnedContact { address, name } in people {
        if settled.exists(params![calendar.0, address])? {
            continue;
        }
        // Every row of a person keeps the first spelling of the address.
        let mut spelling = address.clone();
        let mut known: Vec<ContactRow> = vec![];
        let mut rows = select.query(params![calendar.0, address])?;
        while let Some(row) = rows.next()? {
            spelling = row.get(0)?;
            let named_first: Option<i64> = row.get(5)?;
            known.push(ContactRow {
                name: row.get(1)?,
                seen: SeenTimes {
                    first: row.get(2)?,
                    reached: row.get(3)?,
                    last: row.get(4)?,
                },
                named: match named_first {
                    Some(first) => Some(SeenTimes {
                        first,
                        reached: row.get(6)?,
                        last: row.get(7)?,
                    }),
                    None => None,
                },
            });
        }
        drop(rows);
        let updated = merge_sighting(&known, name.as_deref(), at, now);
        if updated == known {
            continue;
        }
        delete.execute(params![calendar.0, address])?;
        for ContactRow { name, seen, named } in updated {
            insert.execute(params![
                calendar.0,
                spelling,
                name,
                seen.first,
                seen.reached,
                seen.last,
                named.map(|named| named.first),
                named.map(|named| named.reached),
                named.map(|named| named.last),
            ])?;
        }
    }
    Ok(())
}

/// What a `learned_contacts` row keeps of the times someone was seen.
#[derive(Clone, Copy, PartialEq)]
struct SeenTimes {
    first: i64,
    /// The latest that had come when the row was written, or `first`.
    reached: i64,
    last: i64,
}

impl SeenTimes {
    /// Nothing for no times at all.
    fn of(times: &[i64], now: i64) -> Option<Self> {
        let first = *times.iter().min()?;
        let reached = times.iter().copied().filter(|time| *time <= now).max();
        Some(Self {
            first,
            reached: reached.unwrap_or(first),
            last: *times.iter().max()?,
        })
    }

    fn all(self) -> [i64; 3] {
        [self.first, self.reached, self.last]
    }
}

/// A `learned_contacts` row of one address.
#[derive(Clone, PartialEq)]
struct ContactRow {
    name: Option<String>,
    /// Every time the person was seen, with this name or with none.
    seen: SeenTimes,
    /// Of those, the times that gave the name.
    named: Option<SeenTimes>,
}

/// One address's `rows` once the person is also seen as `name` at `at`.
fn merge_sighting(rows: &[ContactRow], name: Option<&str>, at: i64, now: i64) -> Vec<ContactRow> {
    // Without a name, the time counts for the latest name known.
    let target = name.or_else(|| {
        let latest = rows
            .iter()
            .max_by_key(|row| row.named.map(|named| named.last));
        latest.and_then(|row| row.name.as_deref())
    });
    let mut target_seen = vec![at];
    let mut target_named = vec![];
    if name.is_some() {
        target_named.push(at);
    }
    let mut merged = vec![];
    for row in rows {
        let mut seen = row.seen.all().to_vec();
        let mut named = row.named.map_or(vec![], |named| named.all().to_vec());
        if row.name.as_deref() == target {
            target_seen.append(&mut seen);
            target_named.append(&mut named);
            continue;
        }
        if name.is_some() {
            // An Event stored again with the name corrected.
            seen.retain(|time| *time != at);
            named.retain(|time| *time != at);
        }
        if named.is_empty() {
            // Never seen by this name after all, or by none: whatever times
            // are left count for the name given now.
            target_seen.append(&mut seen);
            continue;
        }
        seen.extend(&named);
        merged.extend(contact_row(row.name.as_deref(), &seen, &named, now));
    }
    merged.extend(contact_row(target, &target_seen, &target_named, now));
    // As the table returns them, so that an unchanged person compares equal.
    merged.sort_by_key(|row| rows.iter().position(|old| old.name == row.name));
    merged
}

fn contact_row(name: Option<&str>, seen: &[i64], named: &[i64], now: i64) -> Option<ContactRow> {
    Some(ContactRow {
        name: name.map(str::to_owned),
        seen: SeenTimes::of(seen, now)?,
        named: SeenTimes::of(named, now),
    })
}

/// Inserts (or refreshes) a locally composed row, refusing a href the
/// server already owns. Runs inside the caller's transaction.
fn insert_local_row_tx(
    tx: &Connection,
    calendar: CalendarId,
    href: &str,
    uid: &str,
    raw: &[u8],
) -> Result<(), StoreError> {
    let server_origin: Option<bool> = tx
        .query_row(
            "SELECT origin = 'server' FROM resources
             WHERE calendar_id = ?1 AND href = ?2",
            params![calendar.0, href],
            |row| row.get::<_, bool>(0),
        )
        .optional()?;
    if server_origin == Some(true) {
        return Err(StoreError::NotALocalRow(format!(
            "{href} has a server copy; a local compose cannot overwrite it"
        )));
    }
    tx.execute(
        "INSERT INTO resources (calendar_id, href, uid, etag, raw, origin)
         VALUES (?1, ?2, ?3, NULL, ?4, 'local')
         ON CONFLICT (calendar_id, href) DO UPDATE
         SET uid = excluded.uid, raw = excluded.raw, deleted_at = NULL,
             version = resources.version + 1",
        params![calendar.0, href, uid, raw],
    )?;
    learn_contacts(tx, calendar, raw)
}

/// Hides the row at `href` again, just written from the server's copy, while
/// a change that takes it away still waits.
fn keep_deleted_tx(
    tx: &Transaction<'_>,
    calendar: CalendarId,
    href: &str,
) -> Result<(), StoreError> {
    tx.execute(
        "UPDATE resources SET deleted_at = ?3
          WHERE calendar_id = ?1 AND href = ?2
            AND EXISTS(SELECT 1 FROM pending_changes
              WHERE calendar_id = ?1 AND state = 'pending'
                AND (href = ?2 AND kind IN ('delete', 'move')
                  OR kind = 'rejoin' AND json_extract(intent, '$.href') = ?2))",
        params![calendar.0, href, Timestamp::now().as_second()],
    )?;
    Ok(())
}

/// A change that settled: the Undo queued behind it, and what it replaced.
type Settled = (Option<ChangeId>, Option<Replaced>);

/// Removes a settled change at the revision that was sent, and corrects the
/// reversal behind it. The answer is that reversal and what the change
/// replaced, or `None` when that revision no longer stands.
fn settle_change_tx(
    tx: &Connection,
    change: ChangeId,
    revision: u32,
) -> Result<Option<Settled>, StoreError> {
    let removed = tx
        .query_row(
            "DELETE FROM pending_changes WHERE seq = ?1 AND revision = ?2
             RETURNING replaced",
            params![change.0, i64::from(revision)],
            |row| row.get::<_, Option<String>>(0),
        )
        .optional()?;
    let Some(replaced) = removed else {
        return Ok(None);
    };
    let replaced: Option<Replaced> = replaced
        .map(|text| serde_json::from_str(&text))
        .transpose()?;
    let reversal = correct_reversal_tx(tx, change, replaced.as_ref())?;
    Ok(Some((reversal, replaced)))
}

/// Tells the queued Undo of a settled change what that change really
/// replaced, in the transaction that settles it: from then on the server no
/// longer says. The answer is that Undo.
fn correct_reversal_tx(
    tx: &Connection,
    change: ChangeId,
    replaced: Option<&Replaced>,
) -> Result<Option<ChangeId>, StoreError> {
    let reversal = tx
        .query_row(
            "UPDATE pending_changes SET reverses = NULL WHERE reverses = ?1
             RETURNING seq, calendar_id, href, kind, intent",
            [change.0],
            |row| {
                Ok((
                    row.get::<_, i64>(0)?,
                    row.get::<_, i64>(1)?,
                    row.get::<_, String>(2)?,
                    row.get::<_, String>(3)?,
                    row.get::<_, String>(4)?,
                ))
            },
        )
        .optional()?;
    let Some((seq, calendar, href, kind, intent)) = reversal else {
        return Ok(None);
    };
    let reversal = Some(ChangeId(seq));
    let Some(replaced) = replaced else {
        return Ok(reversal);
    };
    let intent = Intent::from_stored(&kind, &serde_json::from_str(&intent)?);
    match (intent, replaced) {
        // The Event that goes back is composed already, at its destination.
        (
            Some(
                ref intent @ Intent::Move {
                    calendar_id,
                    ref href,
                    ..
                },
            ),
            Replaced::Moved { patch, after },
        ) => {
            if let Some(raw) = crate::undo::taken_back(patch, after) {
                tx.execute(
                    "UPDATE resources SET raw = ?3, version = version + 1, span_known = 0
                      WHERE calendar_id = ?1 AND href = ?2 AND origin = 'local'",
                    params![calendar_id, href, raw.as_bytes()],
                )?;
            }
            correct_intent_tx(tx, seq, intent.clone(), replaced)?;
        }
        // The restored Event is the row itself.
        (Some(Intent::Create { .. }), Replaced::Event(raw)) => {
            tx.execute(
                "UPDATE resources SET raw = ?3, version = version + 1, span_known = 0
                  WHERE calendar_id = ?1 AND href = ?2 AND origin = 'local'",
                params![calendar, href, crate::undo::brought_back(raw).as_bytes()],
            )?;
        }
        (Some(intent), replaced) => correct_intent_tx(tx, seq, intent, replaced)?,
        (None, _) => {}
    }
    Ok(reversal)
}

fn correct_intent_tx(
    tx: &Connection,
    seq: i64,
    intent: Intent,
    replaced: &Replaced,
) -> Result<(), StoreError> {
    if let Some(corrected) = crate::undo::corrected(intent, replaced) {
        tx.execute(
            "UPDATE pending_changes SET intent = ?2 WHERE seq = ?1",
            params![seq, corrected.to_stored().1.to_string()],
        )?;
    }
    Ok(())
}

/// Inserts one Pending change row inside the caller's transaction.
fn insert_change_tx(
    tx: &Connection,
    target: &Target,
    kind: &str,
    intent: &serde_json::Value,
) -> Result<ChangeId, StoreError> {
    tx.execute(
        "INSERT INTO pending_changes (calendar_id, href, recurrence_id, kind, intent)
         VALUES (?1, ?2, ?3, ?4, ?5)",
        params![
            target.calendar.0,
            target.href,
            target.recurrence_id,
            kind,
            intent.to_string()
        ],
    )?;
    Ok(ChangeId(tx.last_insert_rowid()))
}

fn apply_cancellation_tx(
    tx: &Connection,
    calendar: CalendarId,
    delete_rows: &[String],
    creates: &[(String, i64, serde_json::Value)],
    also_delete_change: Option<ChangeId>,
) -> Result<(), StoreError> {
    let calendar_gone: bool = tx
        .query_row(
            "SELECT gone FROM calendars WHERE id = ?1",
            [calendar.0],
            |row| row.get(0),
        )
        .optional()?
        .unwrap_or(false);
    for href in delete_rows {
        tx.execute(
            "DELETE FROM resources WHERE calendar_id = ?1 AND href = ?2",
            params![calendar.0, href],
        )?;
    }
    if let Some(change) = also_delete_change {
        tx.execute("DELETE FROM pending_changes WHERE seq = ?1", [change.0])?;
    }
    for (href, seq, payload) in creates {
        tx.execute(
            "INSERT INTO pending_changes
                     (seq, calendar_id, href, recurrence_id, kind, intent, state, conflict_reason)
                 VALUES (?1, ?2, ?3, '', 'create', ?4, ?5, ?6)",
            params![
                seq,
                calendar.0,
                href,
                payload.to_string(),
                if calendar_gone { "conflict" } else { "pending" },
                calendar_gone.then_some("calendar-gone"),
            ],
        )?;
    }
    purge_unreferenced_tombstones(tx)?;
    Ok(())
}

fn purge_unreferenced_tombstones(tx: &Connection) -> rusqlite::Result<()> {
    tx.execute(
        "DELETE FROM resources AS r WHERE deleted_at IS NOT NULL AND NOT EXISTS (
             SELECT 1 FROM pending_changes AS p
             WHERE p.calendar_id = r.calendar_id
               AND (p.href = r.href
                 OR p.kind = 'rejoin' AND json_extract(p.intent, '$.href') = r.href)
         )",
        [],
    )?;
    Ok(())
}

fn start(occurrence: &Occurrence, display: &TimeZone) -> Timestamp {
    match occurrence.when {
        crate::ical::When::Timed { start, .. } => start,
        crate::ical::When::AllDay { start, .. } => start
            .to_zoned_datetime(display.clone())
            .map_or(Timestamp::MIN, |zoned| zoned.timestamp()),
    }
}

/// Creates the file readable by its owner only, before SQLite opens it:
/// SQLite gives its WAL and shared-memory files the same mode.
fn create_private(path: &Path) -> io::Result<()> {
    let mut options = fs::OpenOptions::new();
    options.write(true).create(true).truncate(false);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    let file = options.open(path)?;
    // An existing file keeps its mode on open; SQLite copies it to the WAL.
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        file.set_permissions(fs::Permissions::from_mode(0o600))?;
    }
    drop(file);
    Ok(())
}

fn check_integrity(conn: &Connection) -> Result<(), OpenError> {
    let verdict: String = conn.pragma_query_value(None, "integrity_check", |row| row.get(0))?;
    if verdict == "ok" {
        Ok(())
    } else {
        Err(OpenError::Corrupt(verdict))
    }
}

/// How many pre-migration backups are kept beside the store.
const BACKUPS_KEPT: usize = 3;

/// Copies the store to `<name>.<UTC time>.v<version>.bak` beside it, then
/// deletes all but the newest few such copies. The names sort by time.
fn back_up(conn: &Connection, path: &Path, version: usize) -> Result<(), OpenError> {
    let name = path
        .file_name()
        .and_then(|name| name.to_str())
        .ok_or_else(|| io::Error::other("the store's file name is not UTF-8"))?;
    let stamp = Timestamp::now().strftime("%Y%m%dT%H%M%S%NZ");
    let backup = path.with_file_name(format!("{name}.{stamp}.v{version}.bak"));
    let target = backup
        .to_str()
        .ok_or_else(|| io::Error::other("the backup path is not UTF-8"))?;
    create_private(&backup)?;
    if let Err(err) = conn.execute("VACUUM INTO ?1", [target]) {
        // An empty file left behind would count as the newest backup.
        let _ = fs::remove_file(&backup);
        return Err(err.into());
    }

    let dir = backup.parent().unwrap_or(Path::new("."));
    let mut old: Vec<_> = fs::read_dir(dir)?
        .filter_map(|entry| entry.ok()?.file_name().into_string().ok())
        .filter(|file| is_backup_of(name, file))
        .collect();
    old.sort();
    for file in &old[..old.len().saturating_sub(BACKUPS_KEPT)] {
        fs::remove_file(dir.join(file))?;
    }
    Ok(())
}

/// Migrations run with foreign keys off, as SQLite's table-rebuild recipe
/// needs (with them on, dropping the old table would cascade); this checks
/// that each migration left every reference intact before it commits.
fn check_foreign_keys(tx: &Connection) -> Result<(), OpenError> {
    let broken: bool = tx.prepare("PRAGMA foreign_key_check")?.exists([])?;
    if broken {
        return Err(OpenError::Sqlite(rusqlite::Error::SqliteFailure(
            rusqlite::ffi::Error::new(rusqlite::ffi::SQLITE_CONSTRAINT_FOREIGNKEY),
            Some("a migration broke a foreign key".into()),
        )));
    }
    Ok(())
}

/// Whether `file` is named like one of `back_up`'s copies of `name`:
/// `<name>.<YYYYMMDDTHHMMSS + 9 fraction digits>Z.v<version>.bak`.
fn is_backup_of(name: &str, file: &str) -> bool {
    let Some(rest) = file
        .strip_prefix(name)
        .and_then(|rest| rest.strip_prefix('.'))
        .and_then(|rest| rest.strip_suffix(".bak"))
    else {
        return false;
    };
    let Some((stamp, version)) = rest.split_once(".v") else {
        return false;
    };
    // Bytes, not str slices: a non-ASCII name must not split a character.
    let digits = |text: &[u8]| !text.is_empty() && text.iter().all(u8::is_ascii_digit);
    let stamp = stamp.as_bytes();
    stamp.len() == 25
        && digits(&stamp[..8])
        && stamp[8] == b'T'
        && digits(&stamp[9..24])
        && stamp[24] == b'Z'
        && digits(version.as_bytes())
}

/// One feed snapshot as rows to store: each `(href, uid, raw)`, whether
/// the snapshot was clean, and the validators it answered with.
pub struct FeedRows<'a> {
    pub resources: &'a [(String, String, Vec<u8>)],
    pub complete: bool,
    pub validators: &'a FeedValidators,
}

/// Inserts a Subscription's Calendar; `None` when the URL is taken.
fn insert_subscription(
    tx: &Connection,
    url: &str,
    kind: SubscriptionKind,
    display_name: &str,
    display_name_override: Option<&str>,
) -> Result<Option<CalendarId>, StoreError> {
    let taken: bool = tx.query_row(
        "SELECT EXISTS (SELECT 1 FROM calendars WHERE subscription_url = ?1)",
        [url],
        |row| row.get(0),
    )?;
    if taken {
        return Ok(None);
    }
    let color = first_unused_color(tx)?;
    let name = display_name_override.filter(|name| !name.is_empty());
    tx.execute(
        "INSERT INTO calendars (subscription_url, subscription_kind, href, display_name,
                                read_only, color, display_name_override)
         VALUES (?1, ?2, '', ?3, 1, ?4, ?5)",
        params![url, kind.as_str(), display_name, color, name],
    )?;
    Ok(Some(CalendarId(tx.last_insert_rowid())))
}

/// Stores a feed snapshot's rows and validators; see
/// [`Store::apply_feed_snapshot`]. Returns `(changed, removed)`.
fn write_feed_snapshot(
    tx: &Connection,
    calendar: CalendarId,
    rows: &FeedRows<'_>,
) -> Result<(u32, u32), StoreError> {
    let mut changed = 0;
    for (href, uid, raw) in rows.resources {
        let stored = tx.execute(
            "INSERT INTO resources (calendar_id, href, uid, etag, raw, origin)
             VALUES (?1, ?2, ?3, NULL, ?4, 'server')
             ON CONFLICT (calendar_id, href) DO UPDATE
             SET uid = excluded.uid, raw = excluded.raw, deleted_at = NULL,
                 version = resources.version + 1
             WHERE resources.raw IS NOT excluded.raw OR resources.deleted_at IS NOT NULL",
            params![calendar.0, href, uid, raw],
        )?;
        if stored > 0 {
            learn_contacts(tx, calendar, raw)?;
        }
        changed += stored as u32;
    }
    let mut removed = 0;
    if rows.complete {
        let kept: HashSet<&str> = rows
            .resources
            .iter()
            .map(|(href, _, _)| href.as_str())
            .collect();
        let stored: Vec<String> = {
            let mut stmt = tx.prepare("SELECT href FROM resources WHERE calendar_id = ?1")?;
            let listed = stmt.query_map([calendar.0], |row| row.get(0))?;
            listed.collect::<Result<_, _>>()?
        };
        for href in stored.iter().filter(|href| !kept.contains(href.as_str())) {
            removed += tx.execute(
                "DELETE FROM resources WHERE calendar_id = ?1 AND href = ?2",
                params![calendar.0, href],
            )? as u32;
        }
    }
    tx.execute(
        "INSERT INTO calendar_sync (calendar_id, feed_etag, feed_last_modified)
         VALUES (?1, ?2, ?3)
         ON CONFLICT (calendar_id) DO UPDATE
         SET feed_etag = excluded.feed_etag,
             feed_last_modified = excluded.feed_last_modified",
        // Validators vouch for the whole body: after an unclean
        // snapshot they would answer 304 and freeze what was skipped.
        params![
            calendar.0,
            rows.validators.etag.as_deref().filter(|_| rows.complete),
            rows.validators
                .last_modified
                .as_deref()
                .filter(|_| rows.complete)
        ],
    )?;
    Ok((changed, removed))
}

/// See [`Store::set_subscription_name`].
fn write_subscription_name(
    conn: &Connection,
    calendar: CalendarId,
    name: &str,
) -> Result<(), StoreError> {
    conn.execute(
        "UPDATE calendars SET display_name = ?2
         WHERE id = ?1 AND subscription_url IS NOT NULL AND NOT disabled
           AND display_name <> ?2",
        params![calendar.0, name],
    )?;
    Ok(())
}

/// See [`Store::record_subscription_refresh`].
fn write_subscription_refresh(
    conn: &Connection,
    calendar: CalendarId,
    now: Timestamp,
    error: Option<&str>,
) -> Result<(), StoreError> {
    conn.execute(
        // A Subscription removed while it refreshed records nothing.
        "INSERT INTO calendar_sync (calendar_id, last_refresh, last_error)
         SELECT ?1, CASE WHEN ?3 IS NULL THEN ?2 END, ?3
          WHERE EXISTS (SELECT 1 FROM calendars WHERE id = ?1)
         ON CONFLICT (calendar_id) DO UPDATE
         SET last_refresh = CASE WHEN ?3 IS NULL THEN ?2 ELSE last_refresh END,
             last_error = ?3",
        params![calendar.0, now.as_second(), error],
    )?;
    Ok(())
}

/// The colour a newly inserted Calendar receives: the first palette colour
/// no Calendar uses yet, cycling by Calendar count once all are in use.
fn first_unused_color(conn: &Connection) -> Result<&'static str, StoreError> {
    let mut stmt = conn.prepare("SELECT color FROM calendars")?;
    let used = stmt
        .query_map([], |row| row.get::<_, String>(0))?
        .collect::<Result<Vec<_>, _>>()?;
    Ok(CALENDAR_COLORS
        .iter()
        .find(|color| !used.iter().any(|u| u == *color))
        .copied()
        .unwrap_or(CALENDAR_COLORS[used.len() % CALENDAR_COLORS.len()]))
}

/// The Calendar columns `calendar_from_row` reads, the default flag derived
/// from the singleton row included, so every listing answers the same.
const CALENDAR_COLUMNS: &str = "id, account_id, href, display_name, gone, read_only, color, hidden, disabled, display_name_override, default_reminder,
     id IN (SELECT calendar_id FROM default_calendar),
     subscription_url, subscription_kind,
     (SELECT last_refresh FROM calendar_sync WHERE calendar_id = calendars.id),
     (SELECT last_error FROM calendar_sync WHERE calendar_id = calendars.id),
     calendar_reminder_timed, calendar_reminder_all_day, source_reminders_silenced";

fn calendar_from_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<StoredCalendar> {
    let subscription = match row.get::<_, Option<String>>(12)? {
        Some(url) => {
            let kind: String = row.get(13)?;
            let last_refresh: Option<i64> = row.get(14)?;
            Some(StoredSubscription {
                url,
                kind: SubscriptionKind::from_stored(&kind).ok_or_else(|| {
                    rusqlite::Error::FromSqlConversionFailure(
                        13,
                        rusqlite::types::Type::Text,
                        format!("unknown Subscription kind {kind:?}").into(),
                    )
                })?,
                last_refresh: last_refresh.and_then(|at| Timestamp::from_second(at).ok()),
                last_error: row.get(15)?,
            })
        }
        None => None,
    };
    Ok(StoredCalendar {
        id: CalendarId(row.get(0)?),
        account: row.get::<_, Option<i64>>(1)?.map(AccountId),
        subscription,
        href: row.get(2)?,
        display_name: row.get(3)?,
        gone: row.get(4)?,
        read_only: row.get(5)?,
        color: row.get(6)?,
        hidden: row.get(7)?,
        disabled: row.get(8)?,
        display_name_override: row.get(9)?,
        default_reminder: row.get(10)?,
        calendar_reminder: CalendarReminder {
            timed: row.get(16)?,
            all_day: row.get(17)?,
            silenced: row.get::<_, i64>(18)? != 0,
        },
        is_default: row.get(11)?,
    })
}

/// Runs each missing migration in its own transaction. Each takes the write
/// lock first and reads the version under it, so a concurrent open waits and
/// then finds the work done instead of running a migration twice.
fn migrate(conn: &mut Connection, migrations: &[&str]) -> Result<(), OpenError> {
    loop {
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let version = user_version(&tx)?;
        let Some(sql) = migrations.get(version) else {
            return Ok(());
        };
        tx.execute_batch(sql)?;
        check_foreign_keys(&tx)?;
        set_user_version(&tx, version + 1)?;
        tx.commit()?;
    }
}

/// Reads a stored address list; an unreadable one counts as none.
fn addresses(text: String) -> Vec<String> {
    serde_json::from_str(&text).unwrap_or_default()
}

fn user_version(conn: &Connection) -> rusqlite::Result<usize> {
    let version: i64 = conn.pragma_query_value(None, "user_version", |row| row.get(0))?;
    Ok(usize::try_from(version).unwrap_or(usize::MAX))
}

fn set_user_version(tx: &Connection, version: usize) -> rusqlite::Result<()> {
    tx.pragma_update(None, "user_version", version as i64)
}

/// Why the store could not be opened.
#[derive(Debug)]
pub enum OpenError {
    Io(io::Error),
    Sqlite(rusqlite::Error),
    /// The file is not a readable SQLite database. It is left untouched.
    Corrupt(String),
    /// A newer tca wrote this store. It is left untouched.
    NewerSchema {
        found: usize,
        supported: usize,
    },
}

impl From<io::Error> for OpenError {
    fn from(err: io::Error) -> Self {
        Self::Io(err)
    }
}

impl From<rusqlite::Error> for OpenError {
    fn from(err: rusqlite::Error) -> Self {
        use rusqlite::ErrorCode::{DatabaseCorrupt, NotADatabase};
        match err.sqlite_error_code() {
            Some(NotADatabase | DatabaseCorrupt) => Self::Corrupt(err.to_string()),
            _ => Self::Sqlite(err),
        }
    }
}

impl fmt::Display for OpenError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(err) => write!(f, "cannot open the local store: {err}"),
            Self::Sqlite(err) => write!(f, "cannot open the local store: {err}"),
            Self::Corrupt(why) => {
                write!(f, "the local store is damaged ({why}); it was left as is")
            }
            Self::NewerSchema { found, supported } => write!(
                f,
                "the local store was written by a newer tca (schema {found}, this one reads up to {supported}); it was left as is"
            ),
        }
    }
}

impl std::error::Error for OpenError {}

/// Why a store operation failed.
#[derive(Debug)]
pub enum StoreError {
    Sqlite(rusqlite::Error),
    /// A stored intent is not valid JSON.
    Intent(serde_json::Error),
    /// A resource's bytes are not an Event tca can read.
    Parse(ParseError),
    /// An operation asked for a locally composed row and found one the
    /// server has already confirmed.
    NotALocalRow(String),
}

impl From<rusqlite::Error> for StoreError {
    fn from(err: rusqlite::Error) -> Self {
        Self::Sqlite(err)
    }
}

impl From<rusqlite::types::FromSqlError> for StoreError {
    fn from(err: rusqlite::types::FromSqlError) -> Self {
        Self::Sqlite(err.into())
    }
}

impl From<serde_json::Error> for StoreError {
    fn from(err: serde_json::Error) -> Self {
        Self::Intent(err)
    }
}

impl From<ParseError> for StoreError {
    fn from(err: ParseError) -> Self {
        Self::Parse(err)
    }
}

impl fmt::Display for StoreError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Sqlite(err) => write!(f, "local store: {err}"),
            Self::Parse(err) => write!(f, "local store: {err}"),
            Self::Intent(err) => write!(f, "local store: unreadable Pending change: {err}"),
            Self::NotALocalRow(why) => write!(f, "local store: {why}"),
        }
    }
}

impl std::error::Error for StoreError {}

fn now_ms() -> i64 {
    Timestamp::now().as_millisecond()
}

/// How far back and ahead the Reminder projection is materialised (#265):
/// the planner's startup catch-up spans a year, and ticks look ahead. The
/// retention keeps a day past that catch-up, so the exact-edge window it
/// asks for (computed a moment before the query) stays inside it instead of
/// falling back to expanding every Event.
const REMINDER_RETENTION: i64 = 367 * 86_400;
const REMINDER_HORIZON: i64 = 366 * 86_400;

/// How many resources one read rebuilds: enough to make progress on a bulk
/// import, few enough not to hold the store for the whole projection.
const REMINDER_BUILD_BUDGET: usize = 32;

/// How far a zone offset can move a wall clock from UTC, and then some:
/// Floating and All-day firings are searched this much wider before being
/// resolved in the Display zone. The same margin the iCalendar expansion
/// uses for its own clock walks.
const REMINDER_CLOCK_SLACK: i64 = 48 * 60 * 60;

impl Sanitized for StoreError {
    fn kind(&self) -> &'static str {
        match self {
            Self::Sqlite(_) => "store_sqlite",
            Self::Intent(_) => "store_intent",
            Self::Parse(_) => "store_parse",
            Self::NotALocalRow(_) => "store_row",
        }
    }
}

impl Sanitized for OpenError {
    fn kind(&self) -> &'static str {
        match self {
            Self::Io(_) => "store_io",
            Self::Sqlite(_) => "store_sqlite",
            Self::Corrupt(_) => "store_corrupt",
            Self::NewerSchema { .. } => "store_newer_schema",
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_non_ascii_name_is_not_taken_for_a_backup() {
        assert!(is_backup_of(
            "tca.db",
            "tca.db.20261213T205533249869714Z.v1.bak"
        ));
        // 'é' is two bytes, spanning byte 8 where the 'T' belongs.
        assert!(!is_backup_of(
            "tca.db",
            "tca.db.1234567é205533249869714Z.v1.bak"
        ));
    }

    const V1: &str = "CREATE TABLE notes (body TEXT NOT NULL) STRICT;";

    fn backups(dir: &Path) -> Vec<std::path::PathBuf> {
        let mut found: Vec<_> = fs::read_dir(dir)
            .unwrap()
            .map(|entry| entry.unwrap().path())
            .filter(|path| path.extension().is_some_and(|ext| ext == "bak"))
            .collect();
        found.sort();
        found
    }

    const EVENT: &[u8] = b"BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//tca//tests//EN\r\n\
BEGIN:VEVENT\r\nUID:a@tca\r\nDTSTAMP:20261201T000000Z\r\nDTSTART:20261214T090000Z\r\n\
DTEND:20261214T091500Z\r\nSUMMARY:Standup\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n";

    fn add_account_at(store: &Store, email_address: &str) -> AccountId {
        store
            .add_account(&NewAccount {
                base_url: "https://dav.example.org/".into(),
                username: "me".into(),
                email_address: email_address.into(),
            })
            .unwrap()
    }

    fn store_with_a_pending_change(path: &Path) -> Store {
        let store = Store::open(path).unwrap();
        let account = add_account_at(&store, "me@example.org");
        let cal = store.add_calendar(account, "/cal/", "Work").unwrap();
        store
            .conn
            .execute(
                "INSERT INTO resources (calendar_id, href, uid, raw)
                 VALUES (?1, '/cal/a.ics', ?2, ?3)",
                params![cal.0, EventResource::parse(EVENT).unwrap().uid(), EVENT],
            )
            .unwrap();
        let target = Target {
            calendar: cal,
            href: "/cal/a.ics".into(),
            recurrence_id: String::new(),
        };
        store
            .queue_change(&target, "retitle", &serde_json::json!({"v": 1}))
            .unwrap();
        store
    }

    #[test]
    fn a_range_read_indexes_search_spans_once_and_skips_the_rest() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(&dir.path().join("tca.db")).unwrap();
        let account = add_account_at(&store, "me@example.org");
        store
            .conn
            .execute(
                "INSERT INTO calendars (account_id, href, display_name)
                 VALUES (?1, '/cal/', 'Work')",
                params![account.0],
            )
            .unwrap();
        let cal = CalendarId(store.conn.last_insert_rowid());
        let far = b"BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//tca//tests//EN\r\n\
BEGIN:VEVENT\r\nUID:far@tca\r\nDTSTAMP:20261201T000000Z\r\n\
DTSTART:20270214T090000Z\r\nDTEND:20270214T091500Z\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n";
        store
            .record_server_copy(cal, "/cal/near.ics", None, EVENT)
            .unwrap();
        store
            .record_server_copy(cal, "/cal/far.ics", None, far)
            .unwrap();
        let window = "2026-12-14T00:00:00Z".parse::<Timestamp>().unwrap()
            .."2026-12-21T00:00:00Z".parse::<Timestamp>().unwrap();
        let hrefs = |events: Vec<LocalEvent>| -> Vec<String> {
            events.into_iter().map(|event| event.href).collect()
        };
        // Unknown spans are read once, both of them.
        assert_eq!(
            hrefs(store.local_events_in(window.clone()).unwrap()),
            ["/cal/far.ics", "/cal/near.ics"]
        );
        let known: i64 = store
            .conn
            .query_row(
                "SELECT COUNT(*) FROM resources WHERE span_known = 1",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(known, 2);
        // Now the far one is skipped by its span.
        assert_eq!(
            hrefs(store.local_events_in(window.clone()).unwrap()),
            ["/cal/near.ics"]
        );
        // New bytes make the span stale, so the next read reindexes it.
        store
            .record_server_copy(cal, "/cal/near.ics", None, far)
            .unwrap();
        assert_eq!(
            store
                .conn
                .query_row(
                    "SELECT span_known FROM resources WHERE href = '/cal/near.ics'",
                    [],
                    |row| row.get::<_, i64>(0)
                )
                .unwrap(),
            0
        );
        assert!(store.local_events_in(window.clone()).unwrap().len() <= 2);
        assert!(hrefs(store.local_events_in(window).unwrap()).is_empty());
    }

    #[test]
    fn a_reminder_projection_is_built_and_dropped_with_its_raw() {
        let dir = tempfile::tempdir().unwrap();
        let mut store = Store::open(&dir.path().join("tca.db")).unwrap();
        let account = add_account_at(&store, "me@example.org");
        store
            .conn
            .execute(
                "INSERT INTO calendars (account_id, href, display_name)
                 VALUES (?1, '/cal/', 'Work')",
                params![account.0],
            )
            .unwrap();
        let cal = CalendarId(store.conn.last_insert_rowid());
        // Anchored to now: the projection only answers within its horizon.
        let start = Timestamp::now();
        let end = start
            .saturating_add(jiff::SignedDuration::from_secs(900))
            .unwrap();
        let stamp = |at: Timestamp| at.strftime("%Y%m%dT%H%M%SZ").to_string();
        let with_alarm = format!(
            "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//tca//tests//EN\r\n\
BEGIN:VEVENT\r\nUID:alarm@tca\r\nDTSTAMP:{}\r\n\
DTSTART:{}\r\nDTEND:{}\r\n\
BEGIN:VALARM\r\nACTION:DISPLAY\r\nTRIGGER:-PT10M\r\nDESCRIPTION:Soon\r\nEND:VALARM\r\n\
END:VEVENT\r\nEND:VCALENDAR\r\n",
            stamp(start),
            stamp(start),
            stamp(end)
        );
        store
            .record_server_copy(cal, "/cal/alarm.ics", None, with_alarm.as_bytes())
            .unwrap();
        let from = start
            .saturating_sub(jiff::SignedDuration::from_secs(15 * 60))
            .unwrap();
        let to = start
            .saturating_sub(jiff::SignedDuration::from_secs(5 * 60))
            .unwrap();
        let zone = TimeZone::UTC;
        let rows = store
            .reminder_projection(from, to, &zone)
            .unwrap()
            .expect("the projection answers");
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].uid, "alarm@tca");
        assert_eq!(rows[0].trigger_at, start.as_second() - 10 * 60);

        // New raw bytes drop the firing and the stamp; the next query rebuilds.
        let without_alarm = with_alarm.replace(
            "BEGIN:VALARM\r\nACTION:DISPLAY\r\nTRIGGER:-PT10M\r\nDESCRIPTION:Soon\r\nEND:VALARM\r\n",
            "",
        );
        store
            .record_server_copy(cal, "/cal/alarm.ics", None, without_alarm.as_bytes())
            .unwrap();
        let rows = store
            .reminder_projection(from, to, &zone)
            .unwrap()
            .expect("the projection answers");
        assert!(rows.is_empty());

        // A tombstoned resource's rows are not the week's, even if kept.
        store.tombstone(cal, "/cal/alarm.ics").unwrap();
        let rows = store
            .reminder_projection(from, to, &zone)
            .unwrap()
            .expect("the projection answers");
        assert!(rows.is_empty());
    }

    #[test]
    fn the_projection_answers_the_startup_catch_up_window() {
        // The planner asks for exactly the last 366 days at startup, a
        // moment before the query runs: that window must stay inside the
        // retention, or every startup expands the whole store instead.
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(&dir.path().join("tca.db")).unwrap();
        let now = Timestamp::now();
        let from = now - jiff::SignedDuration::from_secs(366 * 86_400);
        let zone = TimeZone::UTC;
        assert!(
            store
                .reminder_projection(from, now, &zone)
                .unwrap()
                .is_some()
        );
        // Further back is still outside: the retention keeps bounding it.
        let older = from - jiff::SignedDuration::from_secs(2 * 86_400);
        assert!(
            store
                .reminder_projection(older, now, &zone)
                .unwrap()
                .is_none()
        );
    }

    #[test]
    fn contacts_are_filled_once_from_resources_stored_before_them() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("tca.db");
        let store = Store::open(&path).unwrap();
        let account = add_account_at(&store, "me@example.org");
        let cal = store.add_calendar(account, "/cal/", "Work").unwrap();
        let event = |uid: &str, who: &str| {
            format!(
                "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//tca//tests//EN\r\n\
                 BEGIN:VEVENT\r\nUID:{uid}\r\nDTSTAMP:20260101T000000Z\r\n\
                 DTSTART:20260301T100000Z\r\nATTENDEE:mailto:{who}@example.org\r\n\
                 END:VEVENT\r\nEND:VCALENDAR\r\n"
            )
        };
        let insert = |store: &Store, uid: &str, raw: &[u8]| {
            store
                .conn
                .execute(
                    "INSERT INTO resources (calendar_id, href, uid, raw) VALUES (?1, ?2, ?2, ?3)",
                    params![cal.0, uid, raw],
                )
                .unwrap();
        };
        insert(&store, "old", event("old", "ann").as_bytes());
        insert(&store, "broken", b"\0");
        drop(store);

        let store = Store::open(&path).unwrap();
        let now = "2026-12-14T12:00:00Z".parse().unwrap();
        let people = |store: &Store| -> Vec<String> {
            let found = store.attendee_suggestions(cal, now).unwrap();
            found.into_iter().map(|person| person.address).collect()
        };
        assert_eq!(people(&store), ["ann@example.org"]);
        // Behind the store's back, so only another fill could find it.
        insert(&store, "unseen", event("unseen", "bob").as_bytes());
        assert_eq!(people(&store), ["ann@example.org"]);
        // An Event stored the usual way is learned without one, and removing
        // the Event forgets nobody.
        store
            .record_server_copy(cal, "/cal/new.ics", None, event("new", "cat").as_bytes())
            .unwrap();
        store.conn.execute("DELETE FROM resources", []).unwrap();
        assert_eq!(people(&store), ["ann@example.org", "cat@example.org"]);
    }

    /// A one-hour Event's resource, starting at `start` (UTC), with one
    /// attendee as `attendee` spells its property.
    fn meeting(uid: &str, start: &str, attendee: &str) -> String {
        format!(
            "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//tca//tests//EN\r\n\
             BEGIN:VEVENT\r\nUID:{uid}\r\nDTSTAMP:20250101T000000Z\r\n\
             DTSTART:{start}\r\nDURATION:PT1H\r\n{attendee}\r\n\
             END:VEVENT\r\nEND:VCALENDAR\r\n"
        )
    }

    fn meet(store: &Store, cal: CalendarId, uid: &str, start: &str, attendee: &str) {
        let raw = meeting(uid, start, attendee);
        store
            .record_server_copy(cal, &format!("/cal/{uid}.ics"), None, raw.as_bytes())
            .unwrap();
    }

    /// The learned rows as `(address, name)`.
    fn learned(store: &Store, cal: CalendarId) -> Vec<(String, Option<String>)> {
        store
            .conn
            .prepare(
                "SELECT address, name FROM learned_contacts
                  WHERE calendar_id = ?1 ORDER BY address, name",
            )
            .unwrap()
            .query_map([cal.0], |row| Ok((row.get(0)?, row.get(1)?)))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap()
    }

    /// The people suggested at `now`, as `(address, name)`.
    fn suggested(store: &Store, cal: CalendarId, now: &str) -> Vec<(String, Option<String>)> {
        let found = store.attendee_suggestions(cal, now.parse().unwrap());
        let people = found.unwrap().into_iter();
        people.map(|one| (one.address, one.name)).collect()
    }

    fn person(address: &str, name: Option<&str>) -> (String, Option<String>) {
        (address.to_owned(), name.map(str::to_owned))
    }

    #[test]
    fn a_person_is_learned_once_per_address_and_name() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(&dir.path().join("tca.db")).unwrap();
        let account = add_account_at(&store, "me@example.org");
        let cal = store.add_calendar(account, "/cal/", "Work").unwrap();
        let ann = "ATTENDEE;CN=Ann:mailto:Ann@example.org";

        meet(
            &store,
            cal,
            "a",
            "20250101T100000Z",
            "ATTENDEE:mailto:Ann@example.org",
        );
        meet(
            &store,
            cal,
            "b",
            "20250201T100000Z",
            "ATTENDEE:mailto:ann@example.org",
        );
        assert_eq!(learned(&store, cal), [person("Ann@example.org", None)]);

        // A name takes over what was learned without one.
        meet(&store, cal, "c", "20250115T100000Z", ann);
        meet(
            &store,
            cal,
            "d",
            "20250301T100000Z",
            &ann.replace("Ann@", "ANN@"),
        );
        meet(
            &store,
            cal,
            "e",
            "20250401T100000Z",
            "ATTENDEE:mailto:ann@example.org",
        );
        let echoed = "ATTENDEE;CN=ANN@example.org:mailto:ann@example.org";
        meet(&store, cal, "f", "20250501T100000Z", echoed);
        assert_eq!(
            learned(&store, cal),
            [person("Ann@example.org", Some("Ann"))]
        );

        let renamed = "ATTENDEE;CN=Ann Lee:mailto:ann@example.org";
        meet(&store, cal, "g", "20250601T100000Z", renamed);
        assert_eq!(
            learned(&store, cal),
            [
                person("Ann@example.org", Some("Ann")),
                person("Ann@example.org", Some("Ann Lee")),
            ]
        );
        // The same Event with its name corrected leaves no trace of the old.
        meet(
            &store,
            cal,
            "g",
            "20250601T100000Z",
            &renamed.replace("Lee", "Li"),
        );
        assert_eq!(
            learned(&store, cal),
            [
                person("Ann@example.org", Some("Ann")),
                person("Ann@example.org", Some("Ann Li")),
            ]
        );
        assert_eq!(
            suggested(&store, cal, "2025-07-01T00:00:00Z"),
            [person("Ann@example.org", Some("Ann Li"))]
        );
    }

    #[test]
    fn the_latest_name_is_suggested_whatever_order_events_arrive_in() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(&dir.path().join("tca.db")).unwrap();
        let account = add_account_at(&store, "me@example.org");
        let events = [
            ("20250101T100000Z", "ATTENDEE;CN=Ann:mailto:ann@example.org"),
            (
                "20250601T100000Z",
                "ATTENDEE;CN=Ann Lee:mailto:ann@example.org",
            ),
            ("20251201T100000Z", "ATTENDEE:mailto:ann@example.org"),
            ("20250901T100000Z", "ATTENDEE;CN=Bob:mailto:bob@example.org"),
        ];
        for order in [
            [0, 1, 2, 3],
            [0, 2, 1, 3],
            [2, 0, 1, 3],
            [2, 1, 0, 3],
            [3, 1, 2, 0],
        ] {
            let cal = store
                .add_calendar(account, &format!("/{order:?}/"), "Work")
                .unwrap();
            for index in order {
                let (start, attendee) = events[index];
                meet(&store, cal, &index.to_string(), start, attendee);
            }
            assert_eq!(
                suggested(&store, cal, "2026-01-01T00:00:00Z"),
                [
                    person("ann@example.org", Some("Ann Lee")),
                    person("bob@example.org", Some("Bob")),
                ],
                "{order:?}"
            );
        }
    }

    /// A Store that was given Ann's Events in turn, each as `(uid, day, name)`.
    fn ann_after(
        sightings: &[(&str, &str, Option<&str>)],
    ) -> (tempfile::TempDir, Store, CalendarId) {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(&dir.path().join("tca.db")).unwrap();
        let account = add_account_at(&store, "me@example.org");
        let cal = store.add_calendar(account, "/cal/", "Work").unwrap();
        for (uid, day, name) in sightings {
            let name = name.map(|name| format!(";CN={name}")).unwrap_or_default();
            let attendee = format!("ATTENDEE{name}:mailto:ann@example.org");
            meet(&store, cal, uid, &format!("{day}T100000Z"), &attendee);
        }
        (dir, store, cal)
    }

    #[test]
    fn naming_the_people_of_nameless_events_keeps_a_name_given_between_them() {
        let (_dir, store, cal) = ann_after(&[
            ("named", "20250301", Some("Ann")),
            ("n1", "20250101", None),
            ("n2", "20250601", None),
            ("n1", "20250101", Some("Bea")),
            ("n2", "20250601", Some("Bea")),
        ]);
        let ann = |name| person("ann@example.org", Some(name));
        assert_eq!(learned(&store, cal), [ann("Ann"), ann("Bea")]);
        assert_eq!(suggested(&store, cal, "2026-01-01T00:00:00Z"), [ann("Bea")]);
        assert_eq!(suggested(&store, cal, "2025-04-01T00:00:00Z"), [ann("Ann")]);
    }

    #[test]
    fn a_plan_by_an_older_name_renames_nobody_until_it_starts() {
        let (_dir, store, cal) = ann_after(&[
            ("a", "20250101", Some("Ann")),
            ("b", "20250301", None),
            ("c", "20250201", Some("Ann Lee")),
            ("plan", "29990101", Some("Ann")),
        ]);
        let ann = |name| person("ann@example.org", Some(name));
        assert_eq!(
            suggested(&store, cal, "2026-01-01T00:00:00Z"),
            [ann("Ann Lee")]
        );
        assert_eq!(suggested(&store, cal, "2999-02-01T00:00:00Z"), [ann("Ann")]);
    }

    #[test]
    fn a_name_corrected_on_a_plan_is_forgotten() {
        let (_dir, store, cal) = ann_after(&[
            ("a", "20250101", None),
            ("plan", "29990101", Some("Anm")),
            ("plan", "29990101", Some("Ann")),
        ]);
        let ann = |name| person("ann@example.org", name);
        assert_eq!(learned(&store, cal), [ann(Some("Ann"))]);
        // Nobody has named Ann yet.
        assert_eq!(suggested(&store, cal, "2026-01-01T00:00:00Z"), [ann(None)]);
        assert_eq!(
            suggested(&store, cal, "2999-02-01T00:00:00Z"),
            [ann(Some("Ann"))]
        );
    }

    #[test]
    fn a_started_plan_that_names_someone_counts_beside_a_later_nameless_one() {
        // Whether an older meeting is synced after the plan started.
        for synced in [false, true] {
            let dir = tempfile::tempdir().unwrap();
            let store = Store::open(&dir.path().join("tca.db")).unwrap();
            let account = add_account_at(&store, "me@example.org");
            let cal = store.add_calendar(account, "/cal/", "Work").unwrap();
            let note = |address: &str, name: Option<&str>, at: i64, now: i64| {
                let people = [LearnedContact {
                    address: address.to_owned(),
                    name: name.map(str::to_owned),
                }];
                note_contacts(&store.conn, cal, &people, at, now).unwrap();
            };
            note("ann@example.org", Some("Ann"), 1, 2);
            note("ann@example.org", Some("Ann"), 10, 2);
            note("ann@example.org", None, 20, 2);
            note("bob@example.org", Some("Bob"), 8, 9);
            if synced {
                note("ann@example.org", Some("Ann"), 5, 11);
            }
            let ann = person("ann@example.org", Some("Ann"));
            let bob = person("bob@example.org", Some("Bob"));
            assert_eq!(
                suggested(&store, cal, "1970-01-01T00:00:09Z"),
                [bob.clone(), ann.clone()],
                "synced: {synced}"
            );
            assert_eq!(
                suggested(&store, cal, "1970-01-01T00:00:11Z"),
                [ann, bob],
                "synced: {synced}"
            );
        }
    }

    #[test]
    fn the_schema_refuses_a_contact_learned_twice_or_named_by_its_address() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(&dir.path().join("tca.db")).unwrap();
        let account = add_account_at(&store, "me@example.org");
        let cal = store.add_calendar(account, "/cal/", "Work").unwrap();
        let other = store.add_calendar(account, "/other/", "Other").unwrap();
        let insert = |cal: CalendarId, address: &str, name: Option<&str>| {
            store.conn.execute(
                "INSERT INTO learned_contacts
                     (calendar_id, address, name, first_at, reached_at, last_at,
                      named_first_at, named_reached_at, named_last_at)
                 VALUES (?1, ?2, ?3, 1, 1, 1, ?4, ?4, ?4)",
                params![cal.0, address, name, name.map(|_| 1)],
            )
        };
        insert(cal, "ann@example.org", Some("Ann")).unwrap();
        insert(cal, "bob@example.org", None).unwrap();
        insert(other, "ann@example.org", Some("Ann")).unwrap();
        assert!(insert(cal, "ANN@example.org", Some("Ann")).is_err());
        assert!(insert(cal, "BOB@example.org", None).is_err());
        assert!(insert(cal, "cat@example.org", Some("Cat@example.org")).is_err());
    }

    #[test]
    fn contacts_learned_by_version_1_are_merged_per_address_and_name() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("tca.db");
        let store = Store::open_with(&path, &MIGRATIONS[..1]).unwrap();
        let account = add_account_at(&store, "me@example.org");
        let cal = store.add_calendar(account, "/cal/", "Work").unwrap();
        let other = store.add_calendar(account, "/other/", "Other").unwrap();
        store
            .conn
            .execute("UPDATE calendars SET contacts_filled = 1", [])
            .unwrap();
        let at = |time: &str| time.parse::<Timestamp>().unwrap().as_second();
        for (cal, address, time, name) in [
            // Met by one name, then by another, then invited without any.
            (cal, "Ann@example.org", "2025-01-01T10:00:00Z", Some("Ann")),
            (cal, "Ann@example.org", "2025-01-02T10:00:00Z", Some("Ann")),
            (
                cal,
                "Ann@example.org",
                "2025-02-01T10:00:00Z",
                Some("Ann Lee"),
            ),
            (cal, "ann@example.org", "2025-06-01T10:00:00Z", None),
            (cal, "bob@example.org", "2025-03-01T10:00:00Z", Some("Bob")),
            (
                cal,
                "bob@example.org",
                "2025-04-01T10:00:00Z",
                Some("BOB@example.org"),
            ),
            // Planned far ahead, which must not hide the meeting in May.
            (cal, "bob@example.org", "2025-05-01T10:00:00Z", Some("Bob")),
            (cal, "bob@example.org", "2999-01-01T10:00:00Z", Some("Bob")),
            (cal, "cat@example.org", "2025-01-01T10:00:00Z", None),
            (
                cal,
                "cat@example.org",
                "2025-04-15T10:00:00Z",
                Some("cat@example.org"),
            ),
            (cal, "dan@example.org", "2025-01-05T10:00:00Z", Some(" ")),
            // Named by a plan alone, and known from a plan alone.
            (other, "eve@example.org", "2025-02-01T10:00:00Z", None),
            (
                other,
                "eve@example.org",
                "2999-01-01T10:00:00Z",
                Some("Eve"),
            ),
            (
                other,
                "fay@example.org",
                "2999-01-02T10:00:00Z",
                Some("Fay"),
            ),
            (other, "ann@example.org", "2025-01-01T10:00:00Z", None),
        ] {
            store
                .conn
                .execute(
                    "INSERT INTO learned_contacts (calendar_id, address, at, name)
                     VALUES (?1, ?2, ?3, ?4)",
                    params![cal.0, address, at(time), name],
                )
                .unwrap();
        }
        drop(store);

        let store = Store::open(&path).unwrap();
        assert_eq!(
            learned(&store, cal),
            [
                person("Ann@example.org", Some("Ann")),
                person("Ann@example.org", Some("Ann Lee")),
                person("bob@example.org", Some("Bob")),
                person("cat@example.org", None),
                person("dan@example.org", None),
            ]
        );
        let eve = |name| person("eve@example.org", name);
        let fay = person("fay@example.org", Some("Fay"));
        let nameless = person("ann@example.org", None);
        assert_eq!(
            learned(&store, other),
            [nameless.clone(), eve(Some("Eve")), fay.clone()]
        );
        assert_eq!(
            suggested(&store, other, "2026-01-01T00:00:00Z"),
            [eve(None), nameless.clone()]
        );
        assert_eq!(
            suggested(&store, other, "2999-02-01T00:00:00Z"),
            [fay, eve(Some("Eve")), nameless]
        );
        let ann = person("Ann@example.org", Some("Ann Lee"));
        let bob = person("bob@example.org", Some("Bob"));
        let cat = person("cat@example.org", None);
        let dan = person("dan@example.org", None);
        assert_eq!(
            suggested(&store, cal, "2026-01-01T00:00:00Z"),
            [ann.clone(), bob.clone(), cat.clone(), dan.clone()]
        );
        assert_eq!(
            suggested(&store, cal, "2999-02-01T00:00:00Z"),
            [bob, ann, cat, dan]
        );
        let backups = fs::read_dir(dir.path())
            .unwrap()
            .filter(|entry| {
                let name = entry.as_ref().unwrap().file_name();
                !name.to_string_lossy().starts_with("tca.db-") && name != "tca.db"
            })
            .count();
        assert_eq!(backups, 1);
    }

    /// Edits the contact at `address` to `new_address` and `name`.
    fn edit(store: &Store, cal: CalendarId, address: &str, new_address: &str, name: Option<&str>) {
        let edited = LearnedContact {
            address: new_address.to_owned(),
            name: name.map(str::to_owned),
        };
        let done = store.edit_learned_contact(cal, address, &edited).unwrap();
        assert_eq!(done, ContactEditOutcome::Saved);
    }

    /// The contacts as the user sees them, as `(address, name, edited)`.
    fn shown(store: &Store) -> Vec<(String, Option<String>, bool)> {
        let found = store.learned_contacts(Timestamp::now()).unwrap();
        let contacts = found.into_iter();
        contacts
            .map(|one| (one.address, one.name, one.edited))
            .collect()
    }

    #[test]
    fn contacts_of_version_3_are_kept_as_not_edited() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("tca.db");
        let store = Store::open_with(&path, &MIGRATIONS[..3]).unwrap();
        let account = add_account_at(&store, "me@example.org");
        let cal = store.add_calendar(account, "/cal/", "Work").unwrap();
        store
            .conn
            .execute(
                "INSERT INTO learned_contacts
                     (calendar_id, address, name, first_at, reached_at, last_at,
                      named_first_at, named_reached_at, named_last_at)
                 VALUES (?1, 'ann@example.org', 'Ann', 1, 1, 1, 1, 1, 1)",
                [cal.0],
            )
            .unwrap();
        drop(store);

        let store = Store::open(&path).unwrap();
        let ann = ("ann@example.org".to_owned(), Some("Ann".to_owned()), false);
        assert_eq!(shown(&store), [ann]);
        let backups = fs::read_dir(dir.path())
            .unwrap()
            .filter(|entry| {
                let name = entry.as_ref().unwrap().file_name();
                !name.to_string_lossy().starts_with("tca.db-") && name != "tca.db"
            })
            .count();
        assert_eq!(backups, 1);
    }

    #[test]
    fn an_edit_outlives_its_event_a_restart_and_another_fill() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("tca.db");
        let store = Store::open(&path).unwrap();
        let account = add_account_at(&store, "me@example.org");
        let cal = store.add_calendar(account, "/cal/", "Work").unwrap();
        let ann = "ATTENDEE;CN=Ann:mailto:ann@example.org";
        meet(&store, cal, "a", "20260301T100000Z", ann);
        edit(&store, cal, "ann@example.org", "new@example.org", None);
        store.conn.execute("DELETE FROM resources", []).unwrap();
        // Behind the store's back, so only the fill finds them.
        for (uid, who) in [("old", "ann"), ("new", "new"), ("bob", "bob")] {
            let attendee = format!("ATTENDEE;CN=Filled:mailto:{who}@example.org");
            let raw = meeting(uid, "20260601T100000Z", &attendee);
            store
                .conn
                .execute(
                    "INSERT INTO resources (calendar_id, href, uid, raw) VALUES (?1, ?2, ?2, ?3)",
                    params![cal.0, uid, raw.as_bytes()],
                )
                .unwrap();
        }
        store
            .conn
            .execute("UPDATE calendars SET contacts_filled = 0", [])
            .unwrap();
        drop(store);

        let store = Store::open(&path).unwrap();
        assert_eq!(
            suggested(&store, cal, "2026-12-14T12:00:00Z"),
            [
                person("bob@example.org", Some("Filled")),
                person("new@example.org", None),
            ]
        );
        assert_eq!(
            learned(&store, cal),
            [
                person("ann@example.org", Some("Ann")),
                person("bob@example.org", Some("Filled")),
            ]
        );
    }

    #[test]
    fn filling_contacts_leaves_out_the_users_own_addresses() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(&dir.path().join("tca.db")).unwrap();
        let account = add_account_at(&store, "me@example.org");
        let cal = store.add_calendar(account, "/cal/", "Work").unwrap();
        let people = "ORGANIZER:mailto:ME@example.org\r\nATTENDEE:mailto:ann@example.org";
        store
            .conn
            .execute(
                "INSERT INTO resources (calendar_id, href, uid, raw) VALUES (?1, 'a', 'a', ?2)",
                params![cal.0, meeting("a", "20260601T100000Z", people).as_bytes()],
            )
            .unwrap();
        assert_eq!(shown(&store), [("ann@example.org".to_owned(), None, false)]);
        assert_eq!(learned(&store, cal), [person("ann@example.org", None)]);
    }

    #[test]
    fn old_rows_of_the_users_own_addresses_are_removed_for_good() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("tca.db");
        let store = Store::open(&path).unwrap();
        let account = add_account_at(&store, " MAILTO:Me@example.org ");
        let cal = store.add_calendar(account, "/cal/", "Work").unwrap();
        for who in ["ann", "bob"] {
            let attendee = format!("ATTENDEE:mailto:{who}@example.org");
            meet(&store, cal, who, "20260601T100000Z", &attendee);
        }
        // As versions that learned the user left them.
        store
            .conn
            .execute_batch(
                "UPDATE calendars SET contacts_filled = 1;
                 INSERT INTO learned_contacts
                        (calendar_id, address, name, first_at, reached_at, last_at)
                 SELECT id, 'ME@example.org', NULL, 1, 1, 1 FROM calendars;
                 INSERT INTO learned_contact_edits (calendar_id, learned_address, address, name)
                 SELECT id, 'me@example.org', 'x@example.org', NULL FROM calendars
                 UNION ALL
                 SELECT id, 'ann@example.org', 'me@example.org', NULL FROM calendars;
                 INSERT INTO forgotten_contacts (calendar_id, address)
                 SELECT id, 'me@example.org' FROM calendars;",
            )
            .unwrap();
        drop(store);

        let count = |store: &Store, table: &str| -> i64 {
            let sql = format!("SELECT count(*) FROM {table}");
            store.conn.query_row(&sql, [], |row| row.get(0)).unwrap()
        };
        let others = [
            person("ann@example.org", None),
            person("bob@example.org", None),
        ];
        // Opened again, and cleaned again, nothing more changes.
        for _ in 0..2 {
            let store = Store::open(&path).unwrap();
            assert_eq!(suggested(&store, cal, "2026-12-14T12:00:00Z"), others);
            assert_eq!(learned(&store, cal), others);
            assert_eq!(count(&store, "learned_contact_edits"), 0);
            assert_eq!(count(&store, "forgotten_contacts"), 1);
        }
    }

    #[test]
    fn saving_the_users_addresses_removes_their_contacts_at_once() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(&dir.path().join("tca.db")).unwrap();
        let account = add_account_at(&store, "me@example.org");
        let cal = store.add_calendar(account, "/cal/", "Work").unwrap();
        for who in ["ann", "bob", "cat"] {
            let attendee = format!("ATTENDEE:mailto:{who}@example.org");
            meet(&store, cal, who, "20260601T100000Z", &attendee);
        }
        let own = [" mailto:ANN@example.org ".to_owned(), " ".to_owned()];
        store.set_account_user_addresses(account, &own).unwrap();
        assert_eq!(
            learned(&store, cal),
            [
                person("bob@example.org", None),
                person("cat@example.org", None)
            ]
        );
        let own = ["Bob@example.org".to_owned()];
        store.set_account_alias_addresses(account, &own).unwrap();
        assert_eq!(learned(&store, cal), [person("cat@example.org", None)]);
    }

    #[test]
    fn the_schema_refuses_a_second_edit_and_a_shown_address_twice() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(&dir.path().join("tca.db")).unwrap();
        let account = add_account_at(&store, "me@example.org");
        let cal = store.add_calendar(account, "/cal/", "Work").unwrap();
        let other = store.add_calendar(account, "/other/", "Other").unwrap();
        let insert = |cal: CalendarId, learned: &str, address: &str, name: &str| {
            store.conn.execute(
                "INSERT INTO learned_contact_edits (calendar_id, learned_address, address, name)
                 VALUES (?1, ?2, ?3, ?4)",
                params![cal.0, learned, address, name],
            )
        };
        insert(cal, "ann@example.org", "new@example.org", "Ann").unwrap();
        insert(other, "ann@example.org", "new@example.org", "Ann").unwrap();
        assert!(insert(cal, "ANN@example.org", "cat@example.org", "Ann").is_err());
        assert!(insert(cal, "bob@example.org", "NEW@example.org", "Bob").is_err());
        assert!(insert(cal, "bob@example.org", "rob@example.org", "Rob@example.org").is_err());
    }

    #[test]
    fn edits_go_with_their_calendar_or_account() {
        let dir = tempfile::tempdir().unwrap();
        let mut store = Store::open(&dir.path().join("tca.db")).unwrap();
        let ann = "ATTENDEE;CN=Ann:mailto:ann@example.org";
        let mut kept = vec![];
        for who in ["one", "two"] {
            let account = add_account_at(&store, &format!("{who}@example.org"));
            let cal = store.add_calendar(account, "/cal/", "Work").unwrap();
            meet(&store, cal, who, "20260301T100000Z", ann);
            edit(&store, cal, "ann@example.org", "new@example.org", None);
            kept.push((account, cal));
        }
        let edits = |store: &Store| -> Vec<i64> {
            let mut stmt = store
                .conn
                .prepare("SELECT calendar_id FROM learned_contact_edits")
                .unwrap();
            let rows = stmt.query_map([], |row| row.get(0)).unwrap();
            rows.collect::<Result<_, _>>().unwrap()
        };
        store.remove_account(kept[0].0).unwrap();
        assert_eq!(edits(&store), [kept[1].1.0]);
        store
            .conn
            .execute("DELETE FROM calendars WHERE id = ?1", [kept[1].1.0])
            .unwrap();
        assert_eq!(edits(&store), Vec::<i64>::new());
        assert_eq!(shown(&store), []);
    }

    #[test]
    fn removing_a_calendar_removes_only_its_contacts() {
        let dir = tempfile::tempdir().unwrap();
        let mut store = Store::open(&dir.path().join("tca.db")).unwrap();
        let mut cals = vec![];
        for who in ["ann", "bob"] {
            let account = add_account_at(&store, &format!("{who}-owner@example.org"));
            let cal = store.add_calendar(account, "/cal/", "Work").unwrap();
            let raw = format!(
                "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//tca//tests//EN\r\n\
                 BEGIN:VEVENT\r\nUID:{who}\r\nDTSTAMP:20260101T000000Z\r\n\
                 DTSTART:20260301T100000Z\r\nATTENDEE:mailto:{who}@example.org\r\n\
                 END:VEVENT\r\nEND:VCALENDAR\r\n"
            );
            store
                .record_server_copy(cal, "/cal/a.ics", None, raw.as_bytes())
                .unwrap();
            cals.push((account, cal));
        }
        store.remove_account(cals[0].0).unwrap();
        let left: Vec<(i64, String)> = store
            .conn
            .prepare("SELECT calendar_id, address FROM learned_contacts")
            .unwrap()
            .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap();
        assert_eq!(left, [(cals[1].1.0, "bob@example.org".to_owned())]);
    }

    #[test]
    fn an_unreadable_resource_does_not_disable_the_projection() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(&dir.path().join("tca.db")).unwrap();
        let account = add_account_at(&store, "me@example.org");
        store
            .conn
            .execute(
                "INSERT INTO calendars (account_id, href, display_name)
                 VALUES (?1, '/cal/', 'Work')",
                params![account.0],
            )
            .unwrap();
        let cal = CalendarId(store.conn.last_insert_rowid());
        store
            .conn
            .execute(
                "INSERT INTO resources (calendar_id, href, uid, raw)
                 VALUES (?1, '/cal/broken.ics', 'broken', X'00')",
                params![cal.0],
            )
            .unwrap();
        let now = Timestamp::now();
        let rows = store
            .reminder_projection(
                now.saturating_sub(jiff::SignedDuration::from_secs(60))
                    .unwrap(),
                now.saturating_add(jiff::SignedDuration::from_secs(60))
                    .unwrap(),
                &TimeZone::UTC,
            )
            .unwrap()
            .expect("the unreadable resource is stamped, not retried forever");
        assert!(rows.is_empty());
    }

    #[test]
    fn a_midnight_timed_firing_keeps_its_occurrence_span() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(&dir.path().join("tca.db")).unwrap();
        let account = add_account_at(&store, "me@example.org");
        store
            .conn
            .execute(
                "INSERT INTO calendars (account_id, href, display_name)
                 VALUES (?1, '/cal/', 'Work')",
                params![account.0],
            )
            .unwrap();
        let cal = CalendarId(store.conn.last_insert_rowid());
        let midnight = format!("{}T000000Z", Timestamp::now().strftime("%Y%m%d"))
            .parse::<Timestamp>()
            .unwrap();
        let end = midnight
            .saturating_add(jiff::SignedDuration::from_secs(3600))
            .unwrap();
        let stamp = |at: Timestamp| at.strftime("%Y%m%dT%H%M%SZ").to_string();
        let raw = format!(
            "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//tca//tests//EN\r\n\
BEGIN:VEVENT\r\nUID:midnight@tca\r\nDTSTAMP:{}\r\n\
DTSTART:{}\r\nDTEND:{}\r\n\
BEGIN:VALARM\r\nACTION:DISPLAY\r\nTRIGGER:-PT10M\r\nDESCRIPTION:Soon\r\nEND:VALARM\r\n\
END:VEVENT\r\nEND:VCALENDAR\r\n",
            stamp(midnight),
            stamp(midnight),
            stamp(end)
        );
        store
            .record_server_copy(cal, "/cal/midnight.ics", None, raw.as_bytes())
            .unwrap();
        let rows = store
            .reminder_projection(
                midnight
                    .saturating_sub(jiff::SignedDuration::from_secs(900))
                    .unwrap(),
                midnight
                    .saturating_add(jiff::SignedDuration::from_secs(300))
                    .unwrap(),
                &TimeZone::UTC,
            )
            .unwrap()
            .expect("the projection answers");
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].start_at, Some(midnight.as_second()));
        assert_eq!(rows[0].end_at, Some(end.as_second()));
    }

    /// A Store with one Event per `(name, times)`, each with a Reminder at
    /// its start. `times` are its DTSTART, DURATION and RRULE lines.
    fn store_with_reminders(path: &Path, events: &[(&str, String)]) -> Store {
        let store = Store::open(path).unwrap();
        let account = add_account_at(&store, "me@example.org");
        let cal = store.add_calendar(account, "/cal/", "Work").unwrap();
        for (name, times) in events {
            let raw = format!(
                "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//tca//tests//EN\r\n\
                 BEGIN:VEVENT\r\nUID:{name}\r\nDTSTAMP:20261201T000000Z\r\n{times}\
                 BEGIN:VALARM\r\nACTION:DISPLAY\r\nTRIGGER:PT0S\r\nDESCRIPTION:Now\r\n\
                 END:VALARM\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n"
            );
            store
                .record_server_copy(cal, &format!("/cal/{name}.ics"), None, raw.as_bytes())
                .unwrap();
        }
        store
    }

    /// A Store with a daily Event whose Reminders were built ten days ago,
    /// with nothing changed since: they end ten days earlier.
    fn store_with_an_aged_reminder_window(path: &Path) -> Store {
        let now = Timestamp::now();
        let start = now.strftime("%Y%m%dT%H%M%SZ");
        let store = store_with_reminders(
            path,
            &[(
                "daily",
                format!("DTSTART:{start}\r\nDURATION:PT5M\r\nRRULE:FREQ=DAILY\r\n"),
            )],
        );
        assert_eq!(reminders_in_a_year(&store).unwrap(), 1);
        let built = now.as_second() - 10 * 86_400;
        store
            .conn
            .execute_batch(&format!(
                "UPDATE reminder_projection_state SET built_at = {built};
                 DELETE FROM reminder_firings WHERE trigger_at >= {};",
                built + REMINDER_HORIZON
            ))
            .unwrap();
        store
    }

    /// How many Reminders are due on the last day of the year ahead.
    fn reminders_in_a_year(store: &Store) -> Result<usize, StoreError> {
        let day = jiff::SignedDuration::from_secs(86_400);
        let now = Timestamp::now();
        let firings =
            store.reminder_projection(now + day * 364, now + day * 365, &TimeZone::UTC)?;
        Ok(firings.expect("the projection answers").len())
    }

    #[test]
    fn an_idle_store_moves_its_reminder_window_forward() {
        let dir = tempfile::tempdir().unwrap();
        let store = store_with_an_aged_reminder_window(&dir.path().join("tca.db"));
        assert_eq!(
            reminders_in_a_year(&store).unwrap(),
            1,
            "rebuilt up to the new edge"
        );
    }

    /// Moved without marking the Events, the window would claim Reminders
    /// that were never built.
    #[test]
    fn a_reminder_window_that_could_not_mark_its_events_does_not_move() {
        let dir = tempfile::tempdir().unwrap();
        let store = store_with_an_aged_reminder_window(&dir.path().join("tca.db"));
        store
            .conn
            .execute_batch(
                "CREATE TRIGGER fail BEFORE UPDATE OF reminder_known ON resources
                 BEGIN SELECT RAISE(ABORT, 'disk full'); END;",
            )
            .unwrap();
        reminders_in_a_year(&store).unwrap_err();
        store.conn.execute_batch("DROP TRIGGER fail").unwrap();
        assert_eq!(reminders_in_a_year(&store).unwrap(), 1);
    }

    #[test]
    fn an_event_deleted_while_the_reminder_window_moved_comes_back_with_its_reminders() {
        let dir = tempfile::tempdir().unwrap();
        let store = store_with_an_aged_reminder_window(&dir.path().join("tca.db"));
        store
            .conn
            .execute("UPDATE resources SET deleted_at = unixepoch()", [])
            .unwrap();
        assert_eq!(reminders_in_a_year(&store).unwrap(), 0);
        store
            .conn
            .execute("UPDATE resources SET deleted_at = NULL", [])
            .unwrap();
        assert_eq!(reminders_in_a_year(&store).unwrap(), 1);
    }

    #[test]
    fn a_floating_reminder_fires_only_in_the_window_its_zone_puts_it_in() {
        let hour = jiff::SignedDuration::from_secs(3_600);
        let now = Timestamp::now();
        let zone = TimeZone::fixed(jiff::tz::offset(5));
        // Floating: the wall clock five hours ahead of UTC reads these.
        let floating = |at: Timestamp| {
            let wall = zone.to_datetime(at).strftime("%Y%m%dT%H%M%S").to_string();
            format!("DTSTART:{wall}\r\nDURATION:PT5M\r\n")
        };
        let dir = tempfile::tempdir().unwrap();
        let store = store_with_reminders(
            &dir.path().join("tca.db"),
            &[
                ("before", floating(now - hour)),
                ("inside", floating(now + hour)),
                ("after", floating(now + hour * 3)),
            ],
        );
        let found = store
            .reminder_projection(now, now + hour * 2, &zone)
            .unwrap()
            .expect("the projection answers");
        let found: Vec<(&str, i64)> = found
            .iter()
            .map(|firing| (firing.uid.as_str(), firing.trigger_at))
            .collect();
        assert_eq!(found, [("inside", (now + hour).as_second())]);
    }

    #[test]
    fn a_reminder_rebuild_is_bounded_per_read() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(&dir.path().join("tca.db")).unwrap();
        let account = add_account_at(&store, "me@example.org");
        store
            .conn
            .execute(
                "INSERT INTO calendars (account_id, href, display_name)
                 VALUES (?1, '/cal/', 'Work')",
                params![account.0],
            )
            .unwrap();
        let cal = CalendarId(store.conn.last_insert_rowid());
        let start = Timestamp::now();
        let end = start
            .saturating_add(jiff::SignedDuration::from_secs(900))
            .unwrap();
        let stamp = |at: Timestamp| at.strftime("%Y%m%dT%H%M%SZ").to_string();
        for index in 0..33 {
            let raw = format!(
                "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//tca//tests//EN\r\n\
BEGIN:VEVENT\r\nUID:event{index}@tca\r\nDTSTAMP:{}\r\n\
DTSTART:{}\r\nDTEND:{}\r\n\
BEGIN:VALARM\r\nACTION:DISPLAY\r\nTRIGGER:-PT10M\r\nDESCRIPTION:Soon\r\nEND:VALARM\r\n\
END:VEVENT\r\nEND:VCALENDAR\r\n",
                stamp(start),
                stamp(start),
                stamp(end)
            );
            store
                .record_server_copy(cal, &format!("/cal/{index}.ics"), None, raw.as_bytes())
                .unwrap();
        }
        let from = start
            .saturating_sub(jiff::SignedDuration::from_secs(15 * 60))
            .unwrap();
        let to = start
            .saturating_sub(jiff::SignedDuration::from_secs(5 * 60))
            .unwrap();
        // One read rebuilds only its budget, so it cannot answer yet.
        assert!(
            store
                .reminder_projection(from, to, &TimeZone::UTC)
                .unwrap()
                .is_none()
        );
        // The next continues from what the first stamped.
        let rows = store
            .reminder_projection(from, to, &TimeZone::UTC)
            .unwrap()
            .expect("the projection answers");
        assert_eq!(rows.len(), 33);
    }

    #[test]
    fn a_resource_the_parser_no_longer_reads_does_not_hide_the_others() {
        let dir = tempfile::tempdir().unwrap();
        let store = store_with_a_pending_change(&dir.path().join("tca.db"));
        store
            .conn
            .execute(
                "INSERT INTO resources (calendar_id, href, uid, raw)
                 SELECT calendar_id, '/cal/broken.ics', 'broken', X'00' FROM resources",
                [],
            )
            .unwrap();
        let window =
            "2026-12-14T00:00:00Z".parse().unwrap().."2026-12-15T00:00:00Z".parse().unwrap();
        let found = store.occurrences(window, &TimeZone::UTC).unwrap();
        assert_eq!(found.len(), 1);
    }

    #[test]
    fn a_connection_that_read_an_old_version_does_not_migrate_twice() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("tca.db");
        drop(Store::open_with(&path, &[V1]).unwrap());
        let migrations = [V1, "INSERT INTO notes VALUES ('once');"];
        // A second open that found the old version before the first committed.
        let mut late = Connection::open(&path).unwrap();
        assert_eq!(user_version(&late).unwrap(), 1);
        let store = Store::open_with(&path, &migrations).unwrap();
        migrate(&mut late, &migrations).unwrap();
        let notes: i64 = store
            .conn
            .query_row("SELECT count(*) FROM notes", [], |row| row.get(0))
            .unwrap();
        assert_eq!(notes, 1);
    }

    #[test]
    fn rebuilding_a_table_in_a_migration_keeps_the_rows_that_refer_to_it() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("tca.db");
        let tables = "CREATE TABLE notes (id INTEGER PRIMARY KEY, body TEXT) STRICT;
            CREATE TABLE tags (
                note INTEGER NOT NULL REFERENCES notes (id) ON DELETE CASCADE,
                tag  TEXT NOT NULL
            ) STRICT;";
        let store = Store::open_with(&path, &[tables]).unwrap();
        store
            .conn
            .execute_batch(
                "INSERT INTO notes VALUES (1, 'x'); INSERT INTO tags VALUES (1, 'kept');",
            )
            .unwrap();
        drop(store);
        // SQLite's documented way to change a table: build a new one, copy,
        // drop the old one, rename.
        let rebuild = "CREATE TABLE notes_new (id INTEGER PRIMARY KEY, body TEXT NOT NULL) STRICT;
            INSERT INTO notes_new SELECT * FROM notes;
            DROP TABLE notes;
            ALTER TABLE notes_new RENAME TO notes;";
        let store = Store::open_with(&path, &[tables, rebuild]).unwrap();
        let tag: String = store
            .conn
            .query_row(
                "SELECT tag FROM tags JOIN notes ON notes.id = note",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(tag, "kept");
    }

    #[test]
    fn a_migration_that_breaks_a_reference_is_undone() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("tca.db");
        let tables = "CREATE TABLE notes (id INTEGER PRIMARY KEY) STRICT;
            CREATE TABLE tags (note INTEGER NOT NULL REFERENCES notes (id)) STRICT;
            INSERT INTO notes VALUES (1);
            INSERT INTO tags VALUES (1);";
        drop(Store::open_with(&path, &[tables]).unwrap());
        assert!(Store::open_with(&path, &[tables, "DELETE FROM notes;"]).is_err());
        let store = Store::open_with(&path, &[tables]).unwrap();
        let notes: i64 = store
            .conn
            .query_row("SELECT count(*) FROM notes", [], |row| row.get(0))
            .unwrap();
        assert_eq!(notes, 1);
    }

    #[test]
    fn an_upgrade_backs_up_the_old_store_first_and_keeps_the_last_three() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("tca.db");
        let fresh = Store::open_with(&path, &[V1]).unwrap();
        fresh
            .conn
            .execute("INSERT INTO notes VALUES ('irreplaceable')", [])
            .unwrap();
        drop(fresh);
        assert!(
            backups(dir.path()).is_empty(),
            "a new store needs no backup"
        );
        let users_own = dir.path().join("tca.db.0-manual.bak");
        fs::write(&users_own, "mine").unwrap();

        let mut migrations = vec![V1];
        let upgrades = [
            "CREATE TABLE a (x)",
            "CREATE TABLE b (x)",
            "CREATE TABLE c (x)",
            "CREATE TABLE d (x)",
        ];
        for upgrade in upgrades {
            migrations.push(upgrade);
            drop(Store::open_with(&path, &migrations).unwrap());
        }

        assert!(users_own.exists(), "only tca's own backups are pruned");
        fs::remove_file(&users_own).unwrap();
        let kept = backups(dir.path());
        assert_eq!(kept.len(), 3, "{kept:?}");
        #[cfg(unix)]
        for backup in &kept {
            use std::os::unix::fs::PermissionsExt;
            let mode = fs::metadata(backup).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o600, "{}", backup.display());
        }
        let oldest_kept = Connection::open(&kept[0]).unwrap();
        assert_eq!(user_version(&oldest_kept).unwrap(), 2);
        let note: String = oldest_kept
            .query_row("SELECT body FROM notes", [], |row| row.get(0))
            .unwrap();
        assert_eq!(note, "irreplaceable");
    }

    // ---- The Reminder projection's stamps (#328) ----

    /// An Event starting an hour from now, with an alarm ten minutes before.
    fn alarm_event() -> String {
        let start = Timestamp::now()
            .saturating_add(jiff::SignedDuration::from_secs(3600))
            .unwrap();
        let end = start
            .saturating_add(jiff::SignedDuration::from_secs(1800))
            .unwrap();
        let stamp = |at: Timestamp| at.strftime("%Y%m%dT%H%M%SZ").to_string();
        format!(
            "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//tca//tests//EN\r\n\
BEGIN:VEVENT\r\nUID:a@tca\r\nDTSTAMP:{}\r\n\
DTSTART:{}\r\nDTEND:{}\r\nSUMMARY:Standup\r\n\
BEGIN:VALARM\r\nACTION:DISPLAY\r\nTRIGGER:-PT10M\r\nDESCRIPTION:Soon\r\nEND:VALARM\r\n\
END:VEVENT\r\nEND:VCALENDAR\r\n",
            stamp(start),
            stamp(start),
            stamp(end)
        )
    }

    /// A store with one Calendar holding an Event whose alarm is due now.
    fn alarm_store() -> (tempfile::TempDir, Store, CalendarId) {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(&dir.path().join("tca.db")).unwrap();
        let account = add_account_at(&store, "me@example.org");
        let cal = store.add_calendar(account, "/cal/", "Work").unwrap();
        store
            .record_server_copy(cal, "/cal/a.ics", None, alarm_event().as_bytes())
            .unwrap();
        (dir, store, cal)
    }

    /// The projected firings over the hours around now, as `(uid, title)`:
    /// `None` when the projection fell back instead of answering.
    fn projected(store: &Store) -> Option<Vec<(String, String)>> {
        let now = Timestamp::now();
        // A window around the alarm, ending before the Event does: a Reminder
        // whose Event already ended is not due.
        let from = now
            .saturating_add(jiff::SignedDuration::from_secs(40 * 60))
            .unwrap();
        let to = now
            .saturating_add(jiff::SignedDuration::from_secs(70 * 60))
            .unwrap();
        store
            .reminder_projection(from, to, &TimeZone::UTC)
            .unwrap()
            .map(|rows| rows.into_iter().map(|row| (row.uid, row.title)).collect())
    }

    fn reopen(dir: &tempfile::TempDir, store: Store) -> Store {
        drop(store);
        Store::open(&dir.path().join("tca.db")).unwrap()
    }

    #[test]
    fn a_projection_follows_a_server_copy_across_a_reopen() {
        let (dir, store, cal) = alarm_store();
        assert_eq!(
            projected(&store),
            Some(vec![("a@tca".into(), "Standup".into())])
        );
        store
            .record_server_copy(cal, "/cal/a.ics", None, EVENT)
            .unwrap();
        let store = reopen(&dir, store);
        assert_eq!(projected(&store), Some(vec![]));
    }

    #[test]
    fn a_projection_follows_a_local_copy_across_a_reopen() {
        let (dir, store, cal) = alarm_store();
        store
            .record_local_copy(cal, "/cal/local.ics", alarm_event().as_bytes())
            .unwrap();
        let store = reopen(&dir, store);
        assert_eq!(projected(&store).unwrap().len(), 2);
    }

    #[test]
    fn a_projection_follows_a_queued_amended_and_removed_change_across_a_reopen() {
        let (dir, store, cal) = alarm_store();
        let target = Target {
            calendar: cal,
            href: "/cal/a.ics".into(),
            recurrence_id: String::new(),
        };
        let queued = |summary: &str| serde_json::json!({"v": 1, "summary": summary});
        let change = store
            .queue_change(&target, "retitle", &queued("Queued"))
            .unwrap();
        let store = reopen(&dir, store);
        assert_eq!(
            projected(&store),
            Some(vec![("a@tca".into(), "Queued".into())])
        );
        store
            .queue_change_amending(&target, "retitle", &queued("Amended"))
            .unwrap();
        let mut store = reopen(&dir, store);
        assert_eq!(
            projected(&store),
            Some(vec![("a@tca".into(), "Amended".into())])
        );
        store.remove_change(change).unwrap();
        let store = reopen(&dir, store);
        assert_eq!(
            projected(&store),
            Some(vec![("a@tca".into(), "Standup".into())])
        );
    }

    #[test]
    fn a_projection_follows_a_tombstone_and_a_calendar_deletion_across_a_reopen() {
        let (dir, store, cal) = alarm_store();
        let mut store = store;
        store.tombstone(cal, "/cal/a.ics").unwrap();
        let mut store = reopen(&dir, store);
        assert_eq!(projected(&store), Some(vec![]));
        store.mark_calendar_gone(cal).unwrap();
        store.remove_gone_calendar(cal).unwrap();
        let store = reopen(&dir, store);
        assert_eq!(projected(&store), Some(vec![]));
    }

    #[test]
    fn a_reminder_projection_rebuild_keeps_raw_changes_actions_and_answers() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("tca.db");
        let raw = alarm_event();
        let now = Timestamp::now();
        // A window around the alarm, ending before the Event does: a Reminder
        // whose Event already ended is not due.
        let from = now
            .saturating_add(jiff::SignedDuration::from_secs(40 * 60))
            .unwrap();
        let to = now
            .saturating_add(jiff::SignedDuration::from_secs(70 * 60))
            .unwrap();
        let window = |store: &Store| {
            crate::contract::get_due_reminders(
                store,
                &from.strftime("%Y-%m-%dT%H:%M:%SZ").to_string(),
                &to.strftime("%Y-%m-%dT%H:%M:%SZ").to_string(),
                "UTC",
            )
            .unwrap()
        };
        let before = {
            let store = Store::open(&path).unwrap();
            let account = add_account_at(&store, "me@example.org");
            let cal = store.add_calendar(account, "/cal/", "Work").unwrap();
            store
                .record_server_copy(cal, "/cal/a.ics", None, raw.as_bytes())
                .unwrap();
            let target = Target {
                calendar: cal,
                href: "/cal/a.ics".into(),
                recurrence_id: String::new(),
            };
            store
                .queue_change(
                    &target,
                    "retitle",
                    &serde_json::json!({"v": 1, "summary": "Queued"}),
                )
                .unwrap();
            store
                .set_reminder_action(
                    cal,
                    "other@tca",
                    "",
                    from.as_second(),
                    "snooze",
                    Some(to.as_second()),
                )
                .unwrap();
            // The projection is a cache: emptied, this answers by expansion.
            store
                .conn
                .execute("DELETE FROM reminder_firings", [])
                .unwrap();
            store
                .conn
                .execute("UPDATE resources SET reminder_known = 0", [])
                .unwrap();
            window(&store)
        };
        let store = Store::open(&path).unwrap();
        let after = window(&store);
        assert_eq!(before, after);
        // A second read rebuilds nothing and answers the same.
        assert_eq!(window(&store), after);
        // Dropping the projection forces a real rebuild: still the same.
        store
            .conn
            .execute("DELETE FROM reminder_firings", [])
            .unwrap();
        store
            .conn
            .execute("UPDATE resources SET reminder_known = 0", [])
            .unwrap();
        assert_eq!(window(&store), after);
        assert_eq!(store.pending_changes().unwrap().len(), 1);
        assert_eq!(store.reminder_actions().unwrap().len(), 1);
        let cal = CalendarId::from_raw(after[0].calendar_id);
        assert_eq!(
            store.server_copy(cal, "/cal/a.ics").unwrap().unwrap().raw,
            raw.as_bytes()
        );
    }

    /// Gives `calendar` a resource, sync state and cached Time entry `entry`.
    fn add_children(store: &Store, calendar: CalendarId, entry: i64) {
        store
            .conn
            .execute_batch(&format!(
                "INSERT INTO resources (calendar_id, href, uid, raw)
                     VALUES ({c}, 'a.ics', 'a', X'00');
                 INSERT INTO calendar_sync (calendar_id, sync_token) VALUES ({c}, 't');
                 INSERT INTO time_entries (id, since, until, customer, service, billable)
                     VALUES ({entry}, 0, 1, 'Acme', 'Dev', 0);",
                c = calendar.0
            ))
            .unwrap();
    }

    /// How many resource and sync-state rows `calendar` has.
    fn children(store: &Store, calendar: CalendarId) -> [i64; 2] {
        ["resources", "calendar_sync"].map(|table| {
            store
                .conn
                .query_row(
                    &format!("SELECT count(*) FROM {table} WHERE calendar_id = ?1"),
                    [calendar.0],
                    |row| row.get(0),
                )
                .unwrap()
        })
    }

    #[test]
    fn a_calendar_has_exactly_one_source() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(&dir.path().join("tca.db")).unwrap();
        let account = add_account_at(&store, "me@example.org");
        let neither = store.conn.execute(
            "INSERT INTO calendars (href, display_name) VALUES ('', 'x')",
            [],
        );
        assert!(neither.is_err());
        let both = store.conn.execute(
            "INSERT INTO calendars (account_id, subscription_url, subscription_kind, href,
                                    display_name, read_only)
             VALUES (?1, 'https://example.org/a.ics', 'feed', '', 'x', 1)",
            [account.0],
        );
        assert!(both.is_err());
    }

    #[test]
    fn a_feed_whose_first_events_fail_to_store_leaves_its_url_free() {
        let dir = tempfile::tempdir().unwrap();
        let mut store = Store::open(&dir.path().join("tca.db")).unwrap();
        let url = "https://example.org/holidays.ics";
        let resources = [(
            "a@feed.ics".to_owned(),
            "a@feed".to_owned(),
            b"BEGIN:VCALENDAR".to_vec(),
        )];
        let rows = FeedRows {
            resources: &resources,
            complete: true,
            validators: &FeedValidators::default(),
        };
        // The Calendar row is written first; its Events then fail.
        store
            .conn
            .execute_batch(
                "CREATE TEMP TRIGGER refuse BEFORE INSERT ON resources
                 BEGIN SELECT RAISE(ABORT, 'the disk is full'); END",
            )
            .unwrap();
        assert!(
            store
                .add_feed_subscription(url, "Holidays", None, &rows, Timestamp::UNIX_EPOCH)
                .is_err()
        );
        assert_eq!(store.subscription_calendar(url).unwrap(), None);
        store.conn.execute_batch("DROP TRIGGER refuse").unwrap();
        let id = store
            .add_feed_subscription(url, "Holidays", None, &rows, Timestamp::UNIX_EPOCH)
            .unwrap();
        assert!(id.is_some());
    }

    #[test]
    fn a_feed_name_that_fails_to_store_leaves_its_snapshot_unapplied() {
        let dir = tempfile::tempdir().unwrap();
        let mut store = Store::open(&dir.path().join("tca.db")).unwrap();
        let empty = FeedRows {
            resources: &[],
            complete: true,
            validators: &FeedValidators::default(),
        };
        let id = store
            .add_feed_subscription(
                "https://example.org/holidays.ics",
                "Holidays",
                None,
                &empty,
                Timestamp::UNIX_EPOCH,
            )
            .unwrap()
            .unwrap();
        let resources = [(
            "a@feed.ics".to_owned(),
            "a@feed".to_owned(),
            b"BEGIN:VCALENDAR".to_vec(),
        )];
        let validators = FeedValidators {
            etag: Some("\"v2\"".into()),
            last_modified: None,
        };
        store
            .conn
            .execute_batch(
                "CREATE TEMP TRIGGER refuse BEFORE UPDATE OF display_name ON calendars
                 BEGIN SELECT RAISE(ABORT, 'the disk is full'); END",
            )
            .unwrap();
        assert!(
            store
                .apply_feed_snapshot(id, &resources, true, &validators, Some("Days off"))
                .is_err()
        );
        // Neither the Events nor the validators landed, so the next
        // refresh fetches the body again rather than getting a 304.
        let stored: i64 = store
            .conn
            .query_row(
                "SELECT count(*) FROM resources WHERE calendar_id = ?1",
                [id.0],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(stored, 0);
        assert_eq!(
            store.feed_validators(id).unwrap(),
            FeedValidators::default()
        );
    }

    #[test]
    fn a_subscription_url_is_subscribed_once_and_stays_read_only() {
        let dir = tempfile::tempdir().unwrap();
        let mut store = Store::open(&dir.path().join("tca.db")).unwrap();
        let url = "https://example.org/holidays.ics";
        let id = store
            .add_subscription(url, SubscriptionKind::Feed, "Holidays", None)
            .unwrap()
            .unwrap();
        assert_eq!(
            store
                .add_subscription(url, SubscriptionKind::Feed, "Again", None)
                .unwrap(),
            None
        );
        let calendar = store.calendar(id).unwrap().unwrap();
        assert_eq!(calendar.account, None);
        assert!(calendar.read_only);
        let subscription = calendar.subscription.unwrap();
        assert_eq!(subscription.url, url);
        assert_eq!(subscription.kind, SubscriptionKind::Feed);
        assert!(!store.set_calendar_read_only(id, false).unwrap());
        assert!(store.calendar(id).unwrap().unwrap().read_only);
        add_children(&store, id, 1);
        assert!(store.remove_subscription(id).unwrap());
        assert!(store.calendar(id).unwrap().is_none());
        // Its Events and sync state go with it.
        assert_eq!(children(&store, id), [0, 0]);
    }

    #[test]
    fn a_calendar_reminder_change_or_read_only_flip_invalidates_only_that_calendar() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(&dir.path().join("tca.db")).unwrap();
        let account = add_account_at(&store, "me@example.org");
        let mut calendars = Vec::new();
        for href in ["/cal/one/", "/cal/two/"] {
            store
                .conn
                .execute(
                    "INSERT INTO calendars (account_id, href, display_name)
                     VALUES (?1, ?2, 'Calendar')",
                    params![account.0, href],
                )
                .unwrap();
            let cal = CalendarId(store.conn.last_insert_rowid());
            store
                .conn
                .execute(
                    "INSERT INTO resources (calendar_id, href, uid, raw, reminder_known)
                     VALUES (?1, 'e.ics', 'event@tca', x'00', 1)",
                    [cal.0],
                )
                .unwrap();
            store
                .conn
                .execute(
                    "INSERT INTO reminder_firings
                     (calendar_id, href, uid, recurrence_id, trigger_at, title, cancelled)
                     VALUES (?1, 'e.ics', 'event@tca', '', 0, 'Event', 0)",
                    [cal.0],
                )
                .unwrap();
            calendars.push(cal);
        }
        let known = |cal: CalendarId| -> i64 {
            store
                .conn
                .query_row(
                    "SELECT reminder_known FROM resources WHERE calendar_id = ?1",
                    [cal.0],
                    |row| row.get(0),
                )
                .unwrap()
        };
        let firings = |cal: CalendarId| -> i64 {
            store
                .conn
                .query_row(
                    "SELECT count(*) FROM reminder_firings WHERE calendar_id = ?1",
                    [cal.0],
                    |row| row.get(0),
                )
                .unwrap()
        };

        // A setting change re-projects just its Calendar.
        assert!(
            store
                .set_calendar_reminder(
                    calendars[0],
                    CalendarReminder {
                        timed: Some(15),
                        ..CalendarReminder::default()
                    }
                )
                .unwrap()
        );
        assert_eq!(known(calendars[0]), 0);
        assert_eq!(firings(calendars[0]), 0);
        assert_eq!(known(calendars[1]), 1);
        assert_eq!(firings(calendars[1]), 1);

        // A real read-only flip through discovery does the same.
        store
            .conn
            .execute(
                "UPDATE resources SET reminder_known = 1 WHERE calendar_id = ?1",
                [calendars[0].0],
            )
            .unwrap();
        store
            .refresh_calendar(account, "/cal/one/", "Calendar", true)
            .unwrap();
        assert_eq!(known(calendars[0]), 0);

        // An unchanged flag invalidates nothing.
        store
            .conn
            .execute(
                "UPDATE resources SET reminder_known = 1 WHERE calendar_id = ?1",
                [calendars[0].0],
            )
            .unwrap();
        store
            .refresh_calendar(account, "/cal/one/", "Renamed", true)
            .unwrap();
        assert_eq!(known(calendars[0]), 1);
    }
}

#[cfg(test)]
mod coverage_tests {
    use super::*;
    use crate::ical::EventResource;

    const ICS: &str = "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//tca//tests//EN\r\n\
        BEGIN:VEVENT\r\nUID:store@tca\r\nDTSTAMP:20261201T000000Z\r\n\
        DTSTART:20261214T100000Z\r\nDTEND:20261214T110000Z\r\nSUMMARY:Store\r\n\
        END:VEVENT\r\nEND:VCALENDAR\r\n";

    fn seeded() -> (tempfile::TempDir, Store, CalendarId) {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(&dir.path().join("tca.db")).unwrap();
        let account = store
            .add_account(&NewAccount {
                base_url: "https://dav.example.org/".into(),
                username: "me@example.org".into(),
                email_address: "me@example.org".into(),
            })
            .unwrap();
        let calendar = store.add_calendar(account, "/cal/", "Work").unwrap();
        (dir, store, calendar)
    }

    #[test]
    fn error_descriptions_and_subscription_kinds_cover_every_variant() {
        let open_errors = [
            OpenError::Corrupt("bad".into()),
            OpenError::NewerSchema {
                found: 3,
                supported: 2,
            },
            OpenError::Io(std::io::Error::other("io")),
            OpenError::from(rusqlite::Error::InvalidQuery),
        ];
        for error in &open_errors {
            assert!(!error.to_string().is_empty());
        }
        let store_errors = [
            StoreError::Sqlite(rusqlite::Error::InvalidQuery),
            StoreError::Intent(serde_json::from_str::<serde_json::Value>("{").unwrap_err()),
            StoreError::Parse(EventResource::parse(b"bad").unwrap_err()),
            StoreError::NotALocalRow("why".into()),
        ];
        for error in &store_errors {
            assert!(!error.to_string().is_empty());
        }

        assert_eq!(SubscriptionKind::Feed.as_str(), "feed");
        assert_eq!(SubscriptionKind::CalDav.as_str(), "caldav");
        assert_eq!(
            SubscriptionKind::from_stored("feed"),
            Some(SubscriptionKind::Feed)
        );
        assert_eq!(
            SubscriptionKind::from_stored("caldav"),
            Some(SubscriptionKind::CalDav)
        );
        assert_eq!(SubscriptionKind::from_stored("bogus"), None);
    }

    #[test]
    fn saving_a_split_tail_refuses_missing_wrong_revision_and_wrong_phase() {
        let (_dir, mut store, calendar) = seeded();
        let target = Target {
            calendar,
            href: "/cal/head.ics".into(),
            recurrence_id: String::new(),
        };
        let tail = ICS.replace("store@tca", "tail@tca");
        assert_eq!(
            store
                .save_split_tail_attempt(
                    ChangeId(999),
                    "none",
                    1,
                    &serde_json::json!({"phase": "attempted"}),
                    calendar,
                    "/cal/tail.ics",
                    tail.as_bytes(),
                )
                .unwrap(),
            None
        );

        let change = store
            .queue_local_row(
                calendar,
                "/cal/head.ics",
                ICS.as_bytes(),
                &target,
                "split",
                &serde_json::json!({"v": 1}),
            )
            .unwrap();
        assert_eq!(
            store
                .save_split_tail_attempt(
                    change,
                    "none",
                    99,
                    &serde_json::json!({"phase": "attempted"}),
                    calendar,
                    "/cal/tail.ics",
                    tail.as_bytes(),
                )
                .unwrap(),
            None
        );
        assert_eq!(
            store
                .save_split_tail_attempt(
                    change,
                    "attempted",
                    1,
                    &serde_json::json!({"phase": "attempted"}),
                    calendar,
                    "/cal/tail.ics",
                    tail.as_bytes(),
                )
                .unwrap(),
            None
        );

        // An old stored intent with only `truncated: true` reads as attempted.
        store
            .set_intent(change, &serde_json::json!({"truncated": true}))
            .unwrap();
        let revision = store
            .pending_changes()
            .unwrap()
            .into_iter()
            .find(|one| one.id == change)
            .unwrap()
            .revision;
        assert_eq!(
            store
                .save_split_tail_attempt(
                    change,
                    "attempted",
                    revision,
                    &serde_json::json!({"phase": "attempted"}),
                    calendar,
                    "/cal/tail.ics",
                    tail.as_bytes(),
                )
                .unwrap(),
            Some(revision + 1)
        );

        // Unparsable intent falls back to the none phase.
        store
            .conn
            .execute(
                "UPDATE pending_changes SET intent = 'not json' WHERE seq = ?1",
                [change.0],
            )
            .unwrap();
        assert_eq!(
            store
                .save_split_tail_attempt(
                    change,
                    "none",
                    revision + 1,
                    &serde_json::json!({"phase": "none"}),
                    calendar,
                    "/cal/tail.ics",
                    tail.as_bytes(),
                )
                .unwrap(),
            Some(revision + 2)
        );
    }

    #[test]
    fn an_invalid_sync_state_timestamp_is_a_store_error() {
        let (_dir, store, calendar) = seeded();
        store
            .conn
            .execute(
                "INSERT INTO calendar_sync (calendar_id, sync_token, ctag, last_reconcile)
                 VALUES (?1, NULL, NULL, ?2)",
                params![calendar.0, i64::MIN],
            )
            .unwrap();
        assert!(store.sync_state(calendar).is_err());
    }

    #[test]
    fn an_unknown_subscription_kind_or_bad_refresh_time_is_read_safely() {
        let (_dir, mut store, _calendar) = seeded();
        let feed = store
            .add_subscription(
                "https://example.org/feed.ics",
                SubscriptionKind::Feed,
                "Feed",
                None,
            )
            .unwrap()
            .unwrap();
        store
            .conn
            .execute(
                "UPDATE calendar_sync SET last_refresh = ?2 WHERE calendar_id = ?1",
                params![feed.0, i64::MIN],
            )
            .unwrap();
        let read = store.calendar(feed).unwrap().unwrap();
        assert_eq!(read.subscription.unwrap().last_refresh, None);

        store
            .conn
            .execute_batch("PRAGMA ignore_check_constraints = ON;")
            .unwrap();
        store
            .conn
            .execute(
                "UPDATE calendars SET subscription_kind = 'bogus' WHERE id = ?1",
                [feed.0],
            )
            .unwrap();
        assert!(store.calendar(feed).is_err());
    }

    #[test]
    fn error_metadata_covers_every_open_and_store_variant() {
        let open_errors = [
            OpenError::Corrupt("bad".into()),
            OpenError::NewerSchema {
                found: 9,
                supported: 6,
            },
            OpenError::Io(std::io::Error::other("io")),
            OpenError::from(rusqlite::Error::InvalidQuery),
        ];
        for error in &open_errors {
            assert!(!error.to_string().is_empty());
            assert!(!Sanitized::kind(error).is_empty());
        }
        let store_errors = [
            StoreError::Sqlite(rusqlite::Error::InvalidQuery),
            StoreError::Intent(serde_json::from_str::<serde_json::Value>("{").unwrap_err()),
            StoreError::Parse(EventResource::parse(b"bad").unwrap_err()),
            StoreError::NotALocalRow("row".into()),
        ];
        for error in &store_errors {
            assert!(!error.to_string().is_empty());
            assert!(!Sanitized::kind(error).is_empty());
        }
        let _: StoreError = rusqlite::types::FromSqlError::InvalidType.into();
    }

    #[test]
    fn change_counts_include_conflicted_and_reverted_changes() {
        let (_dir, mut store, calendar) = seeded();
        let target = Target {
            calendar,
            href: "/cal/head.ics".into(),
            recurrence_id: String::new(),
        };
        let change = store
            .queue_local_row(
                calendar,
                "/cal/head.ics",
                ICS.as_bytes(),
                &target,
                "edit",
                &serde_json::json!({"v": 1}),
            )
            .unwrap();
        store.mark_conflict(change, "rejected-409").unwrap();
        let counts = store.change_counts(AccountId::from_raw(1)).unwrap();
        assert_eq!(counts.conflict, 1);
        assert_eq!(counts.reverted, 0);
        store.mark_reverted(change).unwrap();
        let counts = store.change_counts(AccountId::from_raw(1)).unwrap();
        assert_eq!(counts.conflict, 0);
        assert_eq!(counts.reverted, 1);
    }
}
