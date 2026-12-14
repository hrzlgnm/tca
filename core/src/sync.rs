// Copyright 2026 hrzlgnm
// SPDX-License-Identifier: MIT

//! The CalDAV sync engine (issue #32): `sync-collection` per Calendar, backed
//! by a daily full ETag reconcile (ADR 0004).
//!
//! Nextcloud and SOGo accept stale sync tokens without error and return a
//! partial change list, and SOGo's `getctag` ticks in whole seconds, so the
//! reconcile is what catches silently missed deletions. A resource missing
//! from the reconcile listing is only forgotten when the sync run reported
//! it deleted or a GET answers 404: SOGo's DAV time window hides Events
//! without deleting them.
//!
//! The store is locked only to read and write it, never while waiting on the
//! server. Tombstoned resources are left alone: the Pending changes that keep
//! them are replayed by their own slice, which re-checks ETags itself.

use std::{
    collections::{HashMap, HashSet},
    fmt,
    sync::{Mutex, MutexGuard},
};

use jiff::Timestamp;
use reqwest::blocking::Client;
use url::Url;

use crate::{
    account::checked_url,
    dav::{self, DavError, Login},
    ical::is_task_only,
    store::{AccountId, CalendarId, Store, StoreError, StoredCalendar, SyncState},
};

/// How often the full ETag reconcile runs even when `sync-collection`
/// reports nothing.
const FULL_RECONCILE_EVERY_SECS: i64 = 24 * 60 * 60;

/// The login one sync run uses: the Account's URL and user name from the
/// store, the password from the keyring, gathered by the caller for every run.
pub struct Credentials {
    pub account: AccountId,
    pub base_url: String,
    pub username: String,
    pub password: String,
}

/// What one Calendar's sync did.
pub struct SyncReport {
    pub calendar: CalendarId,
    pub fetched: u32,
    pub removed: u32,
    /// Whether the full ETag reconcile ran this time.
    pub reconciled: bool,
}

#[derive(Debug)]
pub enum SyncError {
    /// The server refused the login (401); the caller marks needs login.
    Unauthorized,
    /// An `If-Match` failed (412): fetch the fresh copy and replay onto it.
    PreconditionFailed,
    /// A create found the href taken (412, or SOGo's 405).
    AlreadyExists,
    /// The server forbade the write (403): the Calendar is read-only, or a
    /// trashed href refuses the second delete. The replay decides.
    Forbidden,
    /// The resource is gone (404).
    NotFound,
    /// The Account or Calendar URLs don't join; setup data, not the server.
    Setup(String),
    /// The server failed, or answered something unusable.
    Server(String),
    Store(StoreError),
}

impl fmt::Display for SyncError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Unauthorized => f.write_str("the server refused the login"),
            Self::PreconditionFailed => {
                f.write_str("the server copy changed meanwhile; replay onto the fresh copy")
            }
            Self::AlreadyExists => f.write_str("the server already has a resource there"),
            Self::Forbidden => f.write_str(
                "the server forbade the write: read-only, or a trashed href refusing its second delete",
            ),
            Self::NotFound => f.write_str("the server no longer has the resource"),
            Self::Setup(what) => write!(f, "cannot sync: {what}"),
            Self::Server(what) => write!(f, "the server failed: {what}"),
            Self::Store(err) => write!(f, "{err}"),
        }
    }
}

impl std::error::Error for SyncError {}

impl From<StoreError> for SyncError {
    fn from(err: StoreError) -> Self {
        Self::Store(err)
    }
}

impl From<DavError> for SyncError {
    fn from(err: DavError) -> Self {
        match err {
            DavError::Unauthorized => Self::Unauthorized,
            DavError::PreconditionFailed => Self::PreconditionFailed,
            DavError::AlreadyExists => Self::AlreadyExists,
            DavError::Forbidden => Self::Forbidden,
            DavError::NotFound => Self::NotFound,
            other => Self::Server(other.to_string()),
        }
    }
}

/// A resource as fetched from the server: its exact stored bytes and the
/// ETag the server sent, if any.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Resource {
    pub raw: Vec<u8>,
    pub etag: Option<String>,
}

impl From<dav::Fetched> for Resource {
    fn from(fetched: dav::Fetched) -> Self {
        Self {
            raw: fetched.raw,
            etag: fetched.etag,
        }
    }
}

/// The sync engine: one blocking client per instance, reused across runs.
pub struct Sync {
    client: Client,
}

impl Sync {
    pub fn new() -> Self {
        Self {
            client: dav::client(),
        }
    }

    /// Syncs every Calendar of the Account: the `sync-collection` delta,
    /// then the full ETag reconcile when it is due or the ctag moved.
    /// `force_reconcile` runs the reconcile regardless: the tray passes it
    /// on app start, when ADR 0004 wants a full listing even with a fresh
    /// checkpoint.
    pub fn sync_account(
        &self,
        store: &Mutex<Store>,
        creds: &Credentials,
        now: Timestamp,
        force_reconcile: bool,
    ) -> Result<Vec<SyncReport>, SyncError> {
        let base = checked_url(&creds.base_url).map_err(|err| SyncError::Setup(err.to_string()))?;
        let calendars = lock(store).calendars(creds.account)?;
        calendars
            .iter()
            .map(|calendar| self.sync_calendar(store, creds, &base, calendar, now, force_reconcile))
            .collect()
    }

    fn sync_calendar(
        &self,
        store: &Mutex<Store>,
        creds: &Credentials,
        base: &Url,
        calendar: &StoredCalendar,
        now: Timestamp,
        force_reconcile: bool,
    ) -> Result<SyncReport, SyncError> {
        let url = calendar_url(base, &calendar.href)?;
        let login = login(creds);
        let ctag = dav::ctag(&self.client, &url, &login)?;
        let state = lock(store).sync_state(calendar.id)?;
        let full_due = state.last_reconcile.is_none_or(|last| {
            // A checkpoint in the future means the clock moved backward:
            // reconcile rather than postponing a day past the interval.
            now < last || now.as_second() - last.as_second() >= FULL_RECONCILE_EVERY_SECS
        });

        let mut fetched = 0;
        let mut removed = 0;
        let mut reconciled = false;
        let (token, ctag) =
            match dav::sync_collection(&self.client, &url, &login, state.sync_token.as_deref()) {
                Ok((url, report)) => {
                    // The answering URL: after a redirect, relative hrefs
                    // resolve against the collection that answered, not the
                    // one that was asked.
                    let deleted = deleted_hrefs(&url, &report.changes);
                    let (f, r) = self.apply(store, &url, &login, calendar.id, &report.changes)?;
                    fetched += f;
                    removed += r;
                    if force_reconcile || full_due || ctag != state.ctag {
                        let (f, r) = self.reconcile(store, &url, &login, calendar.id, &deleted)?;
                        fetched += f;
                        removed += r;
                        reconciled = true;
                    }
                    (Some(report.token), ctag)
                }
                Err(DavError::StaleSyncToken) => {
                    // Only Radicale says so; the others silently return a partial
                    // list. A tokenless report lists everything present, but a
                    // stored href it omits is only confirmed by the reconcile.
                    let (url, report) = dav::sync_collection(&self.client, &url, &login, None)?;
                    let deleted = deleted_hrefs(&url, &report.changes);
                    let (f, r) = self.apply(store, &url, &login, calendar.id, &report.changes)?;
                    fetched += f;
                    removed += r;
                    let (f, r) = self.reconcile(store, &url, &login, calendar.id, &deleted)?;
                    fetched += f;
                    removed += r;
                    reconciled = true;
                    (Some(report.token), dav::ctag(&self.client, &url, &login)?)
                }
                Err(DavError::SyncUnsupported) => {
                    // No `sync-collection` on this server: the ctag gates a full
                    // reconcile, which is all the change detection there is.
                    if force_reconcile || full_due || ctag != state.ctag {
                        let (f, r) =
                            self.reconcile(store, &url, &login, calendar.id, &HashSet::new())?;
                        fetched += f;
                        removed += r;
                        reconciled = true;
                    }
                    (None, ctag)
                }
                Err(other) => return Err(other.into()),
            };
        // Another run may have completed while this one waited on the
        // server: save only when the checkpoint is still the one this run
        // started from, so a slower run never rolls back a newer token.
        // The copies this run fetched stay stored either way.
        if lock(store).sync_state(calendar.id)? == state {
            lock(store).set_sync_state(
                calendar.id,
                &SyncState {
                    sync_token: token,
                    ctag,
                    last_reconcile: if reconciled {
                        Some(now)
                    } else {
                        state.last_reconcile
                    },
                },
            )?;
        }
        Ok(SyncReport {
            calendar: calendar.id,
            fetched,
            removed,
            reconciled,
        })
    }

    /// Applies one `sync-collection` answer: changed resources are GETs and
    /// stored, deleted ones forgotten. Tombstoned resources are skipped when
    /// listed as changed; their Pending changes own them until replay.
    fn apply(
        &self,
        store: &Mutex<Store>,
        url: &Url,
        login: &Login<'_>,
        calendar: CalendarId,
        changes: &[dav::SyncChange],
    ) -> Result<(u32, u32), SyncError> {
        let mut fetched = 0;
        let mut removed = 0;
        for change in changes {
            match change {
                dav::SyncChange::Changed { href, etag } => {
                    let path = resource_path(url, href)?;
                    let stored = lock(store).server_copy(calendar, &path)?;
                    match stored {
                        // A stored ETag that matches a reported one is
                        // current. A missing ETag on either side proves
                        // nothing — Nextcloud drops ETags whenever it
                        // rewrites the body — so it is fetched, never
                        // skipped.
                        Some(known)
                            if !known.deleted && known.etag.is_some() && known.etag == *etag =>
                        {
                            continue;
                        }
                        Some(known) if known.deleted => continue,
                        _ => {}
                    }
                    match dav::get(&self.client, &resource_url(url, &path)?, login)? {
                        Some(found) => match store_fetched(store, calendar, &path, &found)? {
                            Stored::Fetched => fetched += 1,
                            Stored::SkippedTask => {}
                            // The task retired an Event that lived at this
                            // href: the Occurrence views lose one.
                            Stored::RetiredEvent => removed += 1,
                        },
                        None => {
                            lock(store).record_server_deletion(calendar, &path)?;
                            removed += 1;
                        }
                    }
                }
                dav::SyncChange::Deleted { href } => {
                    let path = resource_path(url, href)?;
                    // A tombstone is already gone: re-reporting it rewrites
                    // nothing and counts nothing.
                    if lock(store)
                        .server_copy(calendar, &path)?
                        .is_some_and(|known| !known.deleted)
                    {
                        lock(store).record_server_deletion(calendar, &path)?;
                        removed += 1;
                    }
                }
            }
        }
        Ok((fetched, removed))
    }

    /// The full reconcile: diff a Depth-1 ETag listing against the store,
    /// fetch what moved, and forget what the server confirms gone. A stored
    /// href missing from the listing but answering its GET is windowed out,
    /// not deleted: its fresh copy is stored.
    fn reconcile(
        &self,
        store: &Mutex<Store>,
        url: &Url,
        login: &Login<'_>,
        calendar: CalendarId,
        reported_deleted: &HashSet<String>,
    ) -> Result<(u32, u32), SyncError> {
        let listing: HashMap<String, Option<String>> = dav::etags(&self.client, url, login)?
            .into_iter()
            .map(|(href, etag)| resource_path(url, &href).map(|path| (path, etag)))
            .collect::<Result<_, _>>()?;
        let stored: HashMap<String, Option<String>> =
            lock(store).resource_etags(calendar)?.into_iter().collect();
        let mut fetched = 0;
        let mut removed = 0;
        for (path, etag) in &listing {
            // Equal ETags mean current; a missing ETag on either side
            // proves nothing, so it is fetched, never skipped.
            let current = match (stored.get(path), etag) {
                (Some(Some(known)), Some(listed)) => known == listed,
                _ => false,
            };
            if current {
                continue;
            }
            // A tombstoned resource stays dead: its Pending change owns it
            // until replay, even when the server still lists it.
            if lock(store)
                .server_copy(calendar, path)?
                .is_some_and(|known| known.deleted)
            {
                continue;
            }
            match dav::get(&self.client, &resource_url(url, path)?, login)? {
                Some(found) => match store_fetched(store, calendar, path, &found)? {
                    Stored::Fetched => fetched += 1,
                    Stored::SkippedTask => {}
                    Stored::RetiredEvent => removed += 1,
                },
                None => {
                    lock(store).record_server_deletion(calendar, path)?;
                    removed += 1;
                }
            }
        }
        for path in stored.keys() {
            if listing.contains_key(path) {
                continue;
            }
            if reported_deleted.contains(path) {
                lock(store).record_server_deletion(calendar, path)?;
                removed += 1;
            } else {
                match dav::get(&self.client, &resource_url(url, path)?, login)? {
                    None => {
                        lock(store).record_server_deletion(calendar, path)?;
                        removed += 1;
                    }
                    Some(found) => match store_fetched(store, calendar, path, &found)? {
                        Stored::Fetched => fetched += 1,
                        Stored::SkippedTask => {}
                        Stored::RetiredEvent => removed += 1,
                    },
                }
            }
        }
        Ok((fetched, removed))
    }
}

impl Default for Sync {
    fn default() -> Self {
        Self::new()
    }
}

/// One login for direct resource calls; borrowed from [`Credentials`].
fn login(creds: &Credentials) -> Login<'_> {
    Login {
        username: &creds.username,
        password: &creds.password,
    }
}

/// The URL must belong to the Account: the password goes only to the origin
/// it was typed in for. The sync's own URLs are built origin-checked, but
/// these methods take any URL from their caller.
fn check_origin(creds: &Credentials, url: &Url) -> Result<(), SyncError> {
    let base = checked_url(&creds.base_url).map_err(|err| SyncError::Setup(err.to_string()))?;
    if url.origin() != base.origin() {
        return Err(SyncError::Setup(
            "the resource URL is on another server".into(),
        ));
    }
    Ok(())
}

impl Sync {
    /// GETs a resource; `None` means the server no longer has it. The replay
    /// re-checks ETags through this before every write and delete.
    pub fn read_resource(
        &self,
        creds: &Credentials,
        url: &Url,
    ) -> Result<Option<Resource>, SyncError> {
        check_origin(creds, url)?;
        Ok(dav::get(&self.client, url, &login(creds))?.map(Resource::from))
    }

    /// PUTs a resource and returns what the server stored: the body is
    /// always GET back, because servers rewrite it. `etag` is the `If-Match`
    /// precondition; `None` overwrites unconditionally.
    pub fn write_resource(
        &self,
        creds: &Credentials,
        url: &Url,
        body: &[u8],
        etag: Option<&str>,
    ) -> Result<Resource, SyncError> {
        check_origin(creds, url)?;
        Ok(dav::put_then_get(&self.client, url, &login(creds), body, etag)?.into())
    }

    /// PUTs a resource that must not exist yet (`If-None-Match: *`) and
    /// returns what the server stored. A collision is [`SyncError::AlreadyExists`].
    /// Hrefs are never reused: Nextcloud's trashbin makes a second delete of
    /// the same href fail, so every created resource gets a fresh href.
    pub fn create_resource(
        &self,
        creds: &Credentials,
        url: &Url,
        body: &[u8],
    ) -> Result<Resource, SyncError> {
        check_origin(creds, url)?;
        Ok(dav::create_then_get(&self.client, url, &login(creds), body)?.into())
    }

    /// Deletes a resource. `etag` is the `If-Match` precondition, but SOGo
    /// ignores it and deletes anyway, so the replay re-checks the ETag
    /// through [`Sync::read_resource`] first.
    pub fn delete_resource(
        &self,
        creds: &Credentials,
        url: &Url,
        etag: Option<&str>,
    ) -> Result<(), SyncError> {
        check_origin(creds, url)?;
        Ok(dav::delete(&self.client, url, &login(creds), etag)?)
    }
}

fn lock(store: &Mutex<Store>) -> MutexGuard<'_, Store> {
    store
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// What became of a fetched copy.
enum Stored {
    Fetched,
    SkippedTask,
    RetiredEvent,
}

/// Stores a fetched copy. A recognized non-Event resource — a VTODO in a
/// mixed Calendar — is skipped: not stored, not counted, never fatal, so
/// one task can never wedge the Calendar's sync. Anything else that does
/// not parse stays a failure. Classification uses the parser, never
/// substring search. A task that takes over an Event's href retires the
/// cached Event: the Occurrence views must not keep showing what the
/// href no longer serves.
fn store_fetched(
    store: &Mutex<Store>,
    calendar: CalendarId,
    path: &str,
    found: &dav::Fetched,
) -> Result<Stored, SyncError> {
    // The result is bound before matching: the guard the call holds must be
    // gone before the arms lock the store again.
    let stored = lock(store).record_server_copy(calendar, path, found.etag.as_deref(), &found.raw);
    match stored {
        Ok(()) => Ok(Stored::Fetched),
        Err(StoreError::Parse(_)) if is_task_only(&found.raw) => {
            if lock(store)
                .server_copy(calendar, path)?
                .is_some_and(|known| !known.deleted)
            {
                lock(store).record_server_deletion(calendar, path)?;
                return Ok(Stored::RetiredEvent);
            }
            Ok(Stored::SkippedTask)
        }
        Err(other) => Err(other.into()),
    }
}

/// The store spelling of every href a report lists as deleted. Hrefs that do
/// not resolve stay out: the reconcile confirms them by GET instead.
fn deleted_hrefs(url: &Url, changes: &[dav::SyncChange]) -> HashSet<String> {
    changes
        .iter()
        .filter_map(|change| match change {
            dav::SyncChange::Deleted { href } => resource_path(url, href).ok(),
            _ => None,
        })
        .collect()
}

/// The Calendar's URL: the stored href resolved against the Account's URL,
/// staying on the same server.
fn calendar_url(base: &Url, href: &str) -> Result<Url, SyncError> {
    let url = base
        .join(href)
        .map_err(|_| SyncError::Setup(format!("the Calendar href {href:?} does not resolve")))?;
    if url.origin() != base.origin() {
        return Err(SyncError::Setup(format!(
            "the Calendar href {href:?} is on another server"
        )));
    }
    Ok(url)
}

/// The store's spelling of a resource href: its path on this server. A path
/// starting with `//` is refused: joining it back would read it as a
/// network-path reference and swap the host under the account's password.
fn resource_path(calendar: &Url, href: &str) -> Result<String, SyncError> {
    let url = calendar
        .join(href)
        .map_err(|_| SyncError::Setup(format!("the resource href {href:?} does not resolve")))?;
    if url.origin() != calendar.origin() {
        return Err(SyncError::Setup(format!(
            "the resource href {href:?} is on another server"
        )));
    }
    let path = url.path().to_owned();
    if path.starts_with("//") {
        return Err(SyncError::Setup(format!(
            "the resource href {href:?} is not a path on this server"
        )));
    }
    Ok(path)
}

fn resource_url(calendar: &Url, path: &str) -> Result<Url, SyncError> {
    calendar
        .join(path)
        .map_err(|_| SyncError::Setup(format!("the resource path {path:?} does not resolve")))
}
