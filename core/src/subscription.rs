// Copyright 2026 hrzlgnm
// SPDX-License-Identifier: MIT

//! Subscriptions (issue #366): public calendars tca follows by URL, with no
//! Account, login or keyring entry. Each owns exactly one read-only Calendar
//! and is either an iCalendar feed or a public CalDAV collection.
//!
//! A feed refresh is a conditional GET whose body replaces the Calendar's
//! Events as a snapshot; a public CalDAV refresh reuses the sync engine's
//! pull half without a login. Nothing is ever written to the source.
//!
//! A feed URL may be a secret capability: messages name the host only, and
//! the URL is never logged.

use std::{fmt, sync::Mutex};

use jiff::Timestamp;
use reqwest::blocking::Client;
use url::Url;

use crate::{
    account::{SetupError, checked_url},
    contract::{ApiError, ErrorKind},
    dav::{self, DavCollection, DavError, FeedAnswer},
    ical::{FeedSnapshot, SnapshotError, feed_snapshot},
    logging::Sanitized,
    mutex::lock,
    store::{
        CalendarId, FeedRows, FeedValidators, Store, StoreError, StoredCalendar, SubscriptionKind,
    },
    sync::{Sync, SyncError, exclusive},
};

/// Why a Subscription could not be previewed, added, removed or refreshed.
/// Every message names the host at most, never the URL.
#[derive(Debug)]
pub enum SubscriptionError {
    /// Not a URL tca can follow.
    InvalidUrl,
    /// Plain http to another machine.
    Insecure {
        host: String,
    },
    /// A user name or password in the URL; it is not repeated.
    CredentialsInUrl,
    /// The source wants a login (401/403): add it as an Account instead.
    NeedsLogin {
        host: String,
    },
    /// Neither a readable iCalendar document nor a CalDAV Calendar.
    NotACalendar {
        host: String,
        what: String,
    },
    /// A CalDAV home or principal: the URL must name one Calendar.
    NotOneCalendar {
        host: String,
    },
    /// A calendar message (`METHOD:CANCEL`…), never a whole calendar.
    Message {
        host: String,
        method: String,
    },
    /// That URL is already a Subscription.
    AlreadySubscribed,
    /// The source could not be reached or answered with a failure.
    Unreachable {
        host: String,
        why: String,
    },
    /// The Calendar is no Subscription, or no longer exists.
    UnknownSubscription,
    Store(StoreError),
}

impl fmt::Display for SubscriptionError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidUrl => f.write_str(
                "that is not a calendar URL: paste an https://, webcal:// or webcals:// link",
            ),
            Self::Insecure { host } => write!(
                f,
                "{host} is reached over plain http; only https is allowed, except to this computer"
            ),
            Self::CredentialsInUrl => f.write_str(
                "the URL contains a user name or password; a calendar that needs a login is \
                 added as an Account",
            ),
            Self::NeedsLogin { host } => write!(
                f,
                "this calendar on {host} needs a login; add it as an Account"
            ),
            Self::NotACalendar { host, what } => {
                write!(f, "{host} answered with {what}, not a calendar")
            }
            Self::NotOneCalendar { host } => write!(
                f,
                "that URL on {host} holds more than one calendar; name one calendar"
            ),
            Self::Message { host, method } => write!(
                f,
                "{host} sent a calendar message ({method}), not a calendar"
            ),
            Self::AlreadySubscribed => f.write_str("you are already subscribed to this calendar"),
            Self::Unreachable { host, why } => write!(f, "{host} could not be refreshed: {why}"),
            Self::UnknownSubscription => f.write_str("that Subscription no longer exists"),
            Self::Store(err) => write!(f, "{err}"),
        }
    }
}

impl std::error::Error for SubscriptionError {}

/// A Subscription's refusals in the contract's one vocabulary: the kind is
/// what a consumer branches on, the message keeps the specific (and the
/// host, never the URL).
impl From<SubscriptionError> for ApiError {
    fn from(err: SubscriptionError) -> Self {
        let kind = match &err {
            SubscriptionError::InvalidUrl
            | SubscriptionError::Insecure { .. }
            | SubscriptionError::CredentialsInUrl
            | SubscriptionError::NotACalendar { .. }
            | SubscriptionError::NotOneCalendar { .. }
            | SubscriptionError::Message { .. }
            | SubscriptionError::AlreadySubscribed => ErrorKind::Validation,
            SubscriptionError::NeedsLogin { .. } => ErrorKind::NeedsLogin,
            SubscriptionError::Unreachable { .. } => ErrorKind::Network,
            SubscriptionError::UnknownSubscription => ErrorKind::NotFound,
            SubscriptionError::Store(_) => ErrorKind::Internal,
        };
        ApiError::new(kind, err.to_string())
    }
}

impl From<StoreError> for SubscriptionError {
    fn from(err: StoreError) -> Self {
        Self::Store(err)
    }
}

/// What a URL turned out to be, before anything is saved.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Preview {
    /// The normalized URL that will be the Subscription's identity.
    pub url: String,
    pub kind: SubscriptionKind,
    /// The name the source publishes, or one made from the URL.
    pub name: String,
    /// How many Events a feed holds; `None` for a CalDAV collection,
    /// which is not counted.
    pub events: Option<u32>,
}

/// A Subscription just added.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Added {
    pub calendar: CalendarId,
    pub kind: SubscriptionKind,
    pub name: String,
}

/// What one refresh did.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Refreshed {
    /// Resources stored or replaced.
    pub changed: u32,
    /// Resources forgotten.
    pub removed: u32,
}

/// What [`Subscriptions::inspect`] found at a URL.
enum Found {
    Feed {
        snapshot: FeedSnapshot,
        validators: FeedValidators,
    },
    CalDav {
        name: Option<String>,
    },
}

/// Previews, adds, removes and refreshes Subscriptions.
pub struct Subscriptions {
    client: Client,
    engine: Sync,
}

impl Default for Subscriptions {
    fn default() -> Self {
        Self::new()
    }
}

impl Subscriptions {
    pub fn new() -> Self {
        Self {
            client: crate::http::client(),
            engine: Sync::new(),
        }
    }

    /// Says what `url` is without saving anything.
    pub fn preview(&self, store: &Mutex<Store>, url: &str) -> Result<Preview, SubscriptionError> {
        let url = normalized_url(url)?;
        if lock(store).subscription_calendar(url.as_str())?.is_some() {
            return Err(SubscriptionError::AlreadySubscribed);
        }
        let found = self.inspect(&url)?;
        Ok(match found {
            Found::Feed { snapshot, .. } => Preview {
                name: snapshot.name.clone().unwrap_or_else(|| fallback_name(&url)),
                events: Some(snapshot.events.len() as u32),
                kind: SubscriptionKind::Feed,
                url: url.into(),
            },
            Found::CalDav { name } => Preview {
                name: name.unwrap_or_else(|| fallback_name(&url)),
                events: None,
                kind: SubscriptionKind::CalDav,
                url: url.into(),
            },
        })
    }

    /// Checks `url` again (a preview is never trusted as saved state) and
    /// saves the Subscription with its Calendar. `display_name`, when not
    /// blank, becomes the Calendar's Display name override. A feed's Events
    /// are stored at once; a CalDAV collection is pulled by the first
    /// refresh. A failed check saves nothing.
    pub fn add(
        &self,
        store: &Mutex<Store>,
        url: &str,
        display_name: Option<&str>,
        now: Timestamp,
    ) -> Result<Added, SubscriptionError> {
        let url = normalized_url(url)?;
        if lock(store).subscription_calendar(url.as_str())?.is_some() {
            return Err(SubscriptionError::AlreadySubscribed);
        }
        let found = self.inspect(&url)?;
        let override_name = display_name.map(str::trim).filter(|name| !name.is_empty());
        let (kind, source_name) = match &found {
            Found::Feed { snapshot, .. } => (SubscriptionKind::Feed, snapshot.name.clone()),
            Found::CalDav { name } => (SubscriptionKind::CalDav, name.clone()),
        };
        let source_name = source_name.unwrap_or_else(|| fallback_name(&url));
        // A feed is saved with its first Events in one transaction, so a
        // failed add leaves no row behind and the URL free to retry.
        let calendar = match found {
            Found::Feed {
                snapshot,
                validators,
            } => lock(store).add_feed_subscription(
                url.as_str(),
                &source_name,
                override_name,
                &FeedRows {
                    resources: &feed_resources(&snapshot),
                    complete: snapshot.complete,
                    validators: &validators,
                },
                now,
            )?,
            Found::CalDav { .. } => {
                lock(store).add_subscription(url.as_str(), kind, &source_name, override_name)?
            }
        }
        .ok_or(SubscriptionError::AlreadySubscribed)?;
        Ok(Added {
            calendar,
            kind,
            name: override_name.map_or(source_name, str::to_owned),
        })
    }

    /// Removes a Subscription with its Calendar and Events. Booked Time
    /// entries stay in the Time tracker.
    pub fn remove(
        &self,
        store: &Mutex<Store>,
        calendar: CalendarId,
    ) -> Result<(), SubscriptionError> {
        if lock(store).remove_subscription(calendar)? {
            Ok(())
        } else {
            Err(SubscriptionError::UnknownSubscription)
        }
    }

    /// Refreshes one Subscription under its Calendar's sync lock, and
    /// records the outcome. A failed feed refresh keeps every stored Event;
    /// a CalDAV pull that fails partway keeps the changes it had already
    /// applied, and the next refresh applies them again (ADR 0017). A
    /// disabled Subscription is skipped, and one Disabled during its
    /// refresh stores nothing more.
    pub fn refresh(
        &self,
        store: &Mutex<Store>,
        calendar: CalendarId,
        now: Timestamp,
    ) -> Result<Refreshed, SubscriptionError> {
        self.refresh_with(store, calendar, now, false)
    }

    /// [`refresh`](Self::refresh), and with `force_reconcile` a CalDAV
    /// collection is listed in full whatever its ctag says, as on app
    /// start (ADR 0004). A feed's request is conditional either way.
    pub fn refresh_with(
        &self,
        store: &Mutex<Store>,
        calendar: CalendarId,
        now: Timestamp,
        force_reconcile: bool,
    ) -> Result<Refreshed, SubscriptionError> {
        exclusive(store, calendar, now, |now| {
            let stored = lock(store)
                .calendar(calendar)?
                .filter(|stored| stored.subscription.is_some())
                .ok_or(SubscriptionError::UnknownSubscription)?;
            if stored.disabled {
                return Ok(Refreshed::default());
            }
            let outcome = self.refresh_now(store, &stored, now, force_reconcile);
            let message = outcome.as_ref().err().map(ToString::to_string);
            // Disabled meanwhile: a dormant Calendar's status stays as it was.
            let guard = lock(store);
            if still_eligible(&guard, calendar)? {
                guard.record_subscription_refresh(calendar, now, message.as_deref())?;
            }
            outcome
        })
    }

    fn refresh_now(
        &self,
        store: &Mutex<Store>,
        calendar: &StoredCalendar,
        now: Timestamp,
        force_reconcile: bool,
    ) -> Result<Refreshed, SubscriptionError> {
        let subscription = calendar
            .subscription
            .as_ref()
            .ok_or(SubscriptionError::UnknownSubscription)?;
        let url = Url::parse(&subscription.url).map_err(|_| SubscriptionError::InvalidUrl)?;
        let host = host_of(&url);
        match subscription.kind {
            SubscriptionKind::Feed => {
                let known = lock(store).feed_validators(calendar.id)?;
                let answer = dav::fetch_feed(
                    &self.client,
                    &url,
                    known.etag.as_deref(),
                    known.last_modified.as_deref(),
                )
                .map_err(|err| dav_failure(&host, err))?;
                let FeedAnswer::Body {
                    raw,
                    content_type,
                    etag,
                    last_modified,
                } = answer
                else {
                    return Ok(Refreshed::default());
                };
                let snapshot = read_snapshot(&host, &raw, content_type.as_deref())?;
                let resources = feed_resources(&snapshot);
                let mut guard = lock(store);
                // Disabled while the feed answered: neither its Events nor
                // its name change. The store checks the Events again.
                if !still_eligible(&guard, calendar.id)? {
                    return Ok(Refreshed::default());
                }
                let (changed, removed) = guard.apply_feed_snapshot(
                    calendar.id,
                    &resources,
                    snapshot.complete,
                    &FeedValidators {
                        etag,
                        last_modified,
                    },
                    snapshot.name.as_deref(),
                )?;
                Ok(Refreshed { changed, removed })
            }
            SubscriptionKind::CalDav => {
                let probe = dav::calendar_probe(&self.client, &url, None)
                    .map_err(|err| dav_failure(&host, err))?;
                // Disabled or removed while the server answered: this run
                // asks and stores nothing more, like an Account's pull.
                if !still_eligible(&lock(store), calendar.id)? {
                    return Ok(Refreshed::default());
                }
                if let Some(name) = probe_name(&self.client, &url) {
                    lock(store).set_subscription_name(calendar.id, &name)?;
                }
                if !still_eligible(&lock(store), calendar.id)? {
                    return Ok(Refreshed::default());
                }
                match self.engine.sync_calendar(
                    store,
                    None,
                    &url,
                    calendar,
                    probe.ctag,
                    now,
                    force_reconcile,
                ) {
                    Ok(report) => Ok(Refreshed {
                        changed: report.fetched,
                        removed: report.removed,
                    }),
                    // Disabled while it was pulled: it stopped before its
                    // next write, which is no failure.
                    Err(SyncError::Dormant) => Ok(Refreshed::default()),
                    Err(err) => Err(sync_failure(&host, err)),
                }
            }
        }
    }

    /// Fetches `url` without credentials: a readable iCalendar body is a
    /// feed; otherwise a Depth-0 PROPFIND looks for one CalDAV Calendar.
    fn inspect(&self, url: &Url) -> Result<Found, SubscriptionError> {
        let host = host_of(url);
        // A refused GET still gets the probe: some servers forbid GET on a
        // public collection yet answer its PROPFIND without a login.
        let mut refused = false;
        let what = match dav::fetch_feed(&self.client, url, None, None) {
            Ok(FeedAnswer::Body {
                raw,
                content_type,
                etag,
                last_modified,
            }) => match feed_snapshot(&raw) {
                Ok(snapshot) => {
                    return Ok(Found::Feed {
                        snapshot,
                        validators: FeedValidators {
                            etag,
                            last_modified,
                        },
                    });
                }
                Err(SnapshotError::Message(method)) => {
                    return Err(SubscriptionError::Message {
                        host,
                        method: method_name(&method),
                    });
                }
                Err(SnapshotError::NotCalendar(_)) => describe(content_type.as_deref()),
            },
            Ok(FeedAnswer::NotModified) => "an empty answer".to_owned(),
            Err(DavError::Unauthorized | DavError::ReadForbidden) => {
                refused = true;
                String::new()
            }
            Err(DavError::NotFound) => "nothing there (404)".to_owned(),
            Err(DavError::Unexpected(status)) => status,
            Err(err) => return Err(dav_failure(&host, err)),
        };
        match dav::subscription_probe(&self.client, url) {
            Ok(DavCollection::Calendar { name }) => Ok(Found::CalDav { name }),
            Ok(DavCollection::NotOneCalendar) => Err(SubscriptionError::NotOneCalendar { host }),
            Err(DavError::Unauthorized | DavError::ReadForbidden) => {
                Err(SubscriptionError::NeedsLogin { host })
            }
            Ok(DavCollection::NotDav) | Err(_) if refused => {
                Err(SubscriptionError::NeedsLogin { host })
            }
            Ok(DavCollection::NotDav) | Err(_) => {
                Err(SubscriptionError::NotACalendar { host, what })
            }
        }
    }
}

/// Trims, parses and normalizes a pasted URL: `webcal://` and `webcals://`
/// become `https://`, the fragment is dropped, scheme and host are
/// normalized by the parser, and the query is kept exactly. The TLS rule
/// of Account setup applies, and a URL with credentials is refused without
/// repeating it.
pub fn normalized_url(text: &str) -> Result<Url, SubscriptionError> {
    let text = text.trim();
    let text = ["webcal://", "webcals://"]
        .iter()
        .find_map(|scheme| {
            text.get(..scheme.len())
                .filter(|head| head.eq_ignore_ascii_case(scheme))
                .map(|_| format!("https://{}", &text[scheme.len()..]))
        })
        .unwrap_or_else(|| text.to_owned());
    checked_url(&text).map_err(|err| match err {
        SetupError::CredentialsInUrl => SubscriptionError::CredentialsInUrl,
        SetupError::Insecure(_) => SubscriptionError::Insecure {
            host: Url::parse(&text)
                .ok()
                .as_ref()
                .map(host_of)
                .unwrap_or_default(),
        },
        _ => SubscriptionError::InvalidUrl,
    })
}

/// A feed body as a snapshot, or why it is none.
fn read_snapshot(
    host: &str,
    raw: &[u8],
    content_type: Option<&str>,
) -> Result<FeedSnapshot, SubscriptionError> {
    feed_snapshot(raw).map_err(|err| match err {
        SnapshotError::Message(method) => SubscriptionError::Message {
            host: host.to_owned(),
            method: method_name(&method),
        },
        SnapshotError::NotCalendar(_) => SubscriptionError::NotACalendar {
            host: host.to_owned(),
            what: describe(content_type),
        },
    })
}

/// Each snapshot Event as a stored resource: a stable synthetic href from
/// its UID, the UID, and its bytes.
fn feed_resources(snapshot: &FeedSnapshot) -> Vec<(String, String, Vec<u8>)> {
    snapshot
        .events
        .iter()
        .map(|event| {
            let uid = event.uid().to_owned();
            let href = format!(
                "feed/{}.ics",
                url::form_urlencoded::byte_serialize(uid.as_bytes()).collect::<String>()
            );
            (href, uid, event.to_bytes())
        })
        .collect()
}

/// A public CalDAV collection's `DAV:displayname`, when it answers.
fn probe_name(client: &Client, url: &Url) -> Option<String> {
    match dav::subscription_probe(client, url) {
        Ok(DavCollection::Calendar { name }) => name,
        _ => None,
    }
}

/// What answered instead of a calendar, from its content type.
fn describe(content_type: Option<&str>) -> String {
    let essence = content_type
        .and_then(|value| value.split(';').next())
        .map(|value| value.trim().to_ascii_lowercase())
        .unwrap_or_default();
    match essence.as_str() {
        "text/html" | "application/xhtml+xml" => "an HTML page".to_owned(),
        "" => "something unreadable".to_owned(),
        "text/calendar" => "an unreadable calendar file".to_owned(),
        // Only a media type is named (RFC 6838 4.2): any other header text
        // is the publisher's and may carry the secret URL.
        other if media_type(other) => format!("{other} content"),
        _ => "something unreadable".to_owned(),
    }
}

fn media_type(essence: &str) -> bool {
    let name = |part: &str| {
        (1..=64).contains(&part.len())
            && part
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || "!#$&-^_.+".contains(c))
    };
    essence
        .split_once('/')
        .is_some_and(|(kind, subtype)| name(kind) && name(subtype))
}

/// A `METHOD` value as errors may name it: an iTIP method token (RFC 5546),
/// or nothing of the publisher's text when it is no such token.
fn method_name(method: &str) -> String {
    let token = (1..=32).contains(&method.len())
        && method
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-');
    if token {
        method.to_owned()
    } else {
        "an unknown method".to_owned()
    }
}

/// The name a source without one gets: its host and last path segment.
fn fallback_name(url: &Url) -> String {
    let host = host_of(url);
    let segment = url
        .path_segments()
        .and_then(|mut segments| segments.rfind(|segment| !segment.is_empty()))
        .map(|segment| {
            url::form_urlencoded::parse(format!("x={segment}").as_bytes())
                .next()
                .map(|(_, value)| value.into_owned())
                .unwrap_or_else(|| segment.to_owned())
        });
    match segment {
        Some(segment) => format!("{host} {segment}"),
        None => host,
    }
}

/// Whether the Calendar is still there and enabled, read now.
fn still_eligible(store: &Store, calendar: CalendarId) -> Result<bool, SubscriptionError> {
    Ok(store
        .calendar(calendar)?
        .is_some_and(|current| !current.gone && !current.disabled))
}

fn host_of(url: &Url) -> String {
    url.host_str().unwrap_or_default().to_owned()
}

/// A transport failure, phrased without the URL.
fn dav_failure(host: &str, err: DavError) -> SubscriptionError {
    let host = host.to_owned();
    match err {
        DavError::Unauthorized | DavError::ReadForbidden => SubscriptionError::NeedsLogin { host },
        DavError::NotFound => SubscriptionError::Unreachable {
            host,
            why: "the calendar is no longer there (404)".into(),
        },
        DavError::BadRedirect(_) => SubscriptionError::Unreachable {
            host,
            why: "it redirected somewhere tca does not follow".into(),
        },
        DavError::Http(err) => SubscriptionError::Unreachable {
            host,
            why: err.to_string(),
        },
        DavError::Unexpected(why) => SubscriptionError::Unreachable { host, why },
        other => SubscriptionError::Unreachable {
            host,
            why: other.to_string(),
        },
    }
}

/// A pull failure, phrased without the URL or any href.
fn sync_failure(host: &str, err: SyncError) -> SubscriptionError {
    let host = host.to_owned();
    match err {
        SyncError::Unauthorized | SyncError::ReadForbidden => {
            SubscriptionError::NeedsLogin { host }
        }
        SyncError::NotFound => SubscriptionError::Unreachable {
            host,
            why: "the calendar is no longer there (404)".into(),
        },
        SyncError::Store(err) => SubscriptionError::Store(err),
        SyncError::Setup(_) => SubscriptionError::Unreachable {
            host,
            why: "it listed an Event tca can't resolve".into(),
        },
        SyncError::Server(why) if why.starts_with("redirected to") => {
            SubscriptionError::Unreachable {
                host,
                why: "it redirected somewhere tca does not follow".into(),
            }
        }
        other => SubscriptionError::Unreachable {
            host,
            why: other.to_string(),
        },
    }
}

impl Sanitized for SubscriptionError {
    fn kind(&self) -> &'static str {
        match self {
            Self::InvalidUrl => "invalid_url",
            Self::Insecure { .. } => "insecure",
            Self::CredentialsInUrl => "credentials_in_url",
            Self::NeedsLogin { .. } => "needs_login",
            Self::NotACalendar { .. } => "not_a_calendar",
            Self::NotOneCalendar { .. } => "not_one_calendar",
            Self::Message { .. } => "message",
            Self::AlreadySubscribed => "already_subscribed",
            Self::Unreachable { .. } => "unreachable",
            Self::UnknownSubscription => "unknown_subscription",
            Self::Store(_) => "store",
        }
    }

    fn status(&self) -> Option<u16> {
        // NeedsLogin covers a 401 and a 403 alike, so it names no status.
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn webcal_and_its_https_form_are_the_same_url_and_the_query_is_kept() {
        let webcal = normalized_url("  webcal://Example.ORG/a/cal.ics?token=AbC#frag ").unwrap();
        let https = normalized_url("https://example.org/a/cal.ics?token=AbC").unwrap();
        assert_eq!(webcal, https);
        assert_eq!(webcal.as_str(), "https://example.org/a/cal.ics?token=AbC");
        assert_eq!(
            normalized_url("WEBCALS://example.org/x.ics")
                .unwrap()
                .as_str(),
            "https://example.org/x.ics"
        );
    }

    #[test]
    fn credentials_and_remote_http_are_refused_without_echoing_the_url() {
        let err = normalized_url("https://me:s3cret@example.org/cal.ics").unwrap_err();
        assert!(matches!(err, SubscriptionError::CredentialsInUrl));
        assert!(!err.to_string().contains("s3cret"));
        let err = normalized_url("http://example.org/cal.ics?token=hush").unwrap_err();
        assert!(matches!(err, SubscriptionError::Insecure { .. }));
        assert!(err.to_string().contains("example.org"));
        assert!(!err.to_string().contains("hush"));
        assert!(normalized_url("http://127.0.0.1:8080/cal.ics").is_ok());
        assert!(matches!(
            normalized_url("not a url"),
            Err(SubscriptionError::InvalidUrl)
        ));
    }

    #[test]
    fn subscription_refusals_collapse_into_the_contract_kinds() {
        let kind = |err| ApiError::from(err).kind;
        assert_eq!(
            kind(SubscriptionError::AlreadySubscribed),
            ErrorKind::Validation
        );
        assert_eq!(
            kind(SubscriptionError::NeedsLogin {
                host: "example.org".into()
            }),
            ErrorKind::NeedsLogin
        );
        assert_eq!(
            kind(SubscriptionError::Unreachable {
                host: "example.org".into(),
                why: "timeout".into()
            }),
            ErrorKind::Network
        );
        assert_eq!(
            kind(SubscriptionError::UnknownSubscription),
            ErrorKind::NotFound
        );
    }
}

#[cfg(test)]
mod coverage_tests {
    use super::*;

    #[test]
    fn subscription_errors_describe_and_collapse_into_contract_kinds() {
        let errors = [
            SubscriptionError::InvalidUrl,
            SubscriptionError::Insecure {
                host: "example.org".into(),
            },
            SubscriptionError::CredentialsInUrl,
            SubscriptionError::NeedsLogin {
                host: "example.org".into(),
            },
            SubscriptionError::NotACalendar {
                host: "example.org".into(),
                what: "an HTML page".into(),
            },
            SubscriptionError::NotOneCalendar {
                host: "example.org".into(),
            },
            SubscriptionError::Message {
                host: "example.org".into(),
                method: "CANCEL".into(),
            },
            SubscriptionError::AlreadySubscribed,
            SubscriptionError::Unreachable {
                host: "example.org".into(),
                why: "down".into(),
            },
            SubscriptionError::UnknownSubscription,
            SubscriptionError::Store(StoreError::NotALocalRow("x".into())),
        ];
        for error in &errors {
            assert!(!error.to_string().is_empty());
            assert!(!Sanitized::kind(error).is_empty());
            let converted = ApiError::from(match error {
                SubscriptionError::InvalidUrl => SubscriptionError::InvalidUrl,
                SubscriptionError::Insecure { host } => {
                    SubscriptionError::Insecure { host: host.clone() }
                }
                SubscriptionError::CredentialsInUrl => SubscriptionError::CredentialsInUrl,
                SubscriptionError::NeedsLogin { host } => {
                    SubscriptionError::NeedsLogin { host: host.clone() }
                }
                SubscriptionError::NotACalendar { host, what } => SubscriptionError::NotACalendar {
                    host: host.clone(),
                    what: what.clone(),
                },
                SubscriptionError::NotOneCalendar { host } => {
                    SubscriptionError::NotOneCalendar { host: host.clone() }
                }
                SubscriptionError::Message { host, method } => SubscriptionError::Message {
                    host: host.clone(),
                    method: method.clone(),
                },
                SubscriptionError::AlreadySubscribed => SubscriptionError::AlreadySubscribed,
                SubscriptionError::Unreachable { host, why } => SubscriptionError::Unreachable {
                    host: host.clone(),
                    why: why.clone(),
                },
                SubscriptionError::UnknownSubscription => SubscriptionError::UnknownSubscription,
                SubscriptionError::Store(err) => {
                    SubscriptionError::Store(StoreError::NotALocalRow(err.to_string()))
                }
            });
            assert!(!converted.message.is_empty());
        }
        assert_eq!(
            ApiError::from(SubscriptionError::Store(StoreError::NotALocalRow(
                "x".into()
            )))
            .kind,
            ErrorKind::Internal
        );
        let _ = Subscriptions::default();
    }

    #[test]
    fn content_type_and_fallback_names_never_leak_urls() {
        assert_eq!(describe(Some("text/html; charset=utf-8")), "an HTML page");
        assert_eq!(describe(Some("application/xhtml+xml")), "an HTML page");
        assert_eq!(
            describe(Some("text/calendar")),
            "an unreadable calendar file"
        );
        assert_eq!(
            describe(Some("application/json")),
            "application/json content"
        );
        assert_eq!(describe(None), "something unreadable");
        assert_eq!(describe(Some("not a media type")), "something unreadable");

        let url = Url::parse("https://Example.org/a/holidays.ics").unwrap();
        assert_eq!(fallback_name(&url), "example.org holidays.ics");
        let root = Url::parse("https://Example.org/").unwrap();
        assert_eq!(fallback_name(&root), "example.org");
        assert_eq!(method_name("CANCEL"), "CANCEL");
        assert_eq!(method_name("bad method"), "an unknown method");
    }

    #[test]
    fn dav_and_sync_failures_become_host_named_subscription_errors() {
        let dav = |err: DavError| dav_failure("example.org", err);
        assert!(matches!(
            dav(DavError::Unauthorized),
            SubscriptionError::NeedsLogin { .. }
        ));
        let not_found = dav(DavError::NotFound);
        assert!(not_found.to_string().contains("404"), "{not_found}");
        let redirect = dav(DavError::BadRedirect("https://elsewhere/".into()));
        assert!(redirect.to_string().contains("redirected"), "{redirect}");
        assert!(redirect.to_string().contains("example.org"), "{redirect}");
        let unexpected = dav(DavError::Unexpected("weird".into()));
        assert!(unexpected.to_string().contains("weird"), "{unexpected}");
        let other = dav(DavError::AlreadyExists);
        assert!(other.to_string().contains("example.org"), "{other}");

        let sync = |err: SyncError| sync_failure("example.org", err);
        assert!(matches!(
            sync(SyncError::Unauthorized),
            SubscriptionError::NeedsLogin { .. }
        ));
        assert!(matches!(
            sync(SyncError::Store(StoreError::NotALocalRow("x".into()))),
            SubscriptionError::Store(_)
        ));
        assert!(
            sync(SyncError::Setup("bad".into()))
                .to_string()
                .contains("resolve")
        );
        let redirect = sync(SyncError::Server("redirected to https://elsewhere/".into()));
        assert!(redirect.to_string().contains("redirected"), "{redirect}");
        let other = sync(SyncError::Server("boom".into()));
        assert!(other.to_string().contains("boom"), "{other}");
    }
}
