// Copyright 2026 hrzlgnm
// SPDX-License-Identifier: MIT

//! The CalDAV calls account setup needs (RFC 4791, RFC 5397, RFC 6764):
//! PROPFIND with redirects followed by hand, so every hop passes the same
//! TLS rule as the URL typed in.

use std::{collections::HashMap, fmt};

use reqwest::{
    Method, StatusCode,
    blocking::{Client, Response},
    header::{CONTENT_TYPE, ETAG, LOCATION},
};
use url::Url;

use crate::{
    account::checked_url,
    logging::{self, Category, Field, Level, Operation, Sanitized},
};

const DAV: &str = "DAV:";
const CALDAV: &str = "urn:ietf:params:xml:ns:caldav";
const MAX_REDIRECTS: usize = 5;

pub(crate) struct Login<'a> {
    pub username: &'a str,
    pub password: &'a str,
}

#[derive(Debug)]
pub(crate) enum DavError {
    /// The server refused the login (401).
    Unauthorized,
    /// The sync token is unknown or expired (403 on `sync-collection`):
    /// answer with a full reconcile, not a failure.
    StaleSyncToken,
    /// An `If-Match` failed (412): the server copy moved. The caller replays
    /// onto the fresh copy.
    PreconditionFailed,
    /// The server has no `sync-collection` (405/501/400 on REPORT): change
    /// detection falls back to `getctag` plus the full reconcile.
    SyncUnsupported,
    /// The server forbade the write (403): the Calendar is read-only, or a
    /// trashed href refuses the second delete. The replay decides.
    Forbidden,
    /// The server refused to let tca read the Calendar (403).
    ReadForbidden,
    /// A create found the href taken (412, or SOGo's 405).
    AlreadyExists,
    /// The resource is gone (404).
    NotFound,
    /// The server refused the write with another client-error status
    /// (400/409/422…): the status travels with it, for the replay's
    /// `Rejected by server: ⟨status⟩` Conflict.
    Rejected(u16),
    /// A redirect led somewhere the TLS rule forbids, or nowhere usable.
    BadRedirect(String),
    Http(reqwest::Error),
    /// Any other status, or a body that is no multistatus.
    Unexpected(String),
}

impl fmt::Display for DavError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Unauthorized => f.write_str("the server refused the login"),
            Self::StaleSyncToken => {
                f.write_str("the server refused to list the Calendar's changes")
            }
            Self::PreconditionFailed => {
                f.write_str("the server copy changed meanwhile; replay onto the fresh copy")
            }
            Self::SyncUnsupported => {
                f.write_str("the server has no sync-collection")
            }
            Self::AlreadyExists => f.write_str("the server already has a resource there"),
            Self::Forbidden => f.write_str(
                "the server forbade the write: read-only, or a trashed href refusing its second delete",
            ),
            Self::ReadForbidden => f.write_str("the server does not let tca read the Calendar"),
            Self::NotFound => f.write_str("the server no longer has the resource"),
            Self::Rejected(status) => write!(f, "the server rejected the write ({status})"),
            Self::BadRedirect(to) => write!(f, "redirected to {to}, which is not allowed"),
            Self::Http(err) => write!(f, "{err}"),
            Self::Unexpected(what) => f.write_str(what),
        }
    }
}

impl From<reqwest::Error> for DavError {
    fn from(err: reqwest::Error) -> Self {
        Self::Http(err.without_url())
    }
}

/// Sends a PROPFIND, following redirects; returns the URL that answered.
const XML: &str = "application/xml; charset=utf-8";

fn propfind(
    client: &Client,
    url: &Url,
    depth: u8,
    body: &'static str,
    login: Option<&Login<'_>>,
) -> Result<(Url, Response), DavError> {
    let sent = exchange(
        client,
        Method::from_bytes(b"PROPFIND").expect("a valid method"),
        url,
        Some(depth),
        Some(XML),
        Some(body.as_bytes().to_vec()),
        &[],
        login,
    )?;
    Ok((sent.answering, sent.response))
}

const PRINCIPAL: &str = r#"<?xml version="1.0" encoding="utf-8"?>
<d:propfind xmlns:d="DAV:"><d:prop><d:current-user-principal/></d:prop></d:propfind>"#;

const HOME_SET: &str = r#"<?xml version="1.0" encoding="utf-8"?>
<d:propfind xmlns:d="DAV:" xmlns:c="urn:ietf:params:xml:ns:caldav"><d:prop><c:calendar-home-set/><c:calendar-user-address-set/><c:schedule-inbox-URL/><c:schedule-outbox-URL/></d:prop></d:propfind>"#;

const CALENDARS: &str = r#"<?xml version="1.0" encoding="utf-8"?>
<d:propfind xmlns:d="DAV:" xmlns:c="urn:ietf:params:xml:ns:caldav"><d:prop><d:resourcetype/><d:displayname/><c:supported-calendar-component-set/><d:current-user-privilege-set/></d:prop></d:propfind>"#;

/// Follows one redirect with discovery's rules: never downgrade, never carry
/// the password to another server, never leave the TLS rule.
fn redirect_to(current: &Url, location: &str, login: Option<&Login<'_>>) -> Result<Url, DavError> {
    let next = current
        .join(location)
        .map_err(|_| DavError::BadRedirect(location.to_owned()))?;
    // Never downgrade, and never leave this machine over plain http.
    if current.scheme() == "https" && next.scheme() != "https" {
        return Err(DavError::BadRedirect(next.to_string()));
    }
    // The password goes only to the origin it was typed in for.
    if login.is_some() && next.origin() != current.origin() {
        return Err(DavError::BadRedirect(next.to_string()));
    }
    checked_url(next.as_str()).map_err(|_| DavError::BadRedirect(next.to_string()))
}

/// What a request came back with: the URL that answered, and the URL the
/// resource lives at — and whether a 303 receipt was visited on the way.
/// Once a 303 starts the receipt chain, the resource stays where the 303
/// answered: later receipt redirects never move it.
struct Exchange {
    answering: Url,
    resource: Url,
    receipt: bool,
    response: Response,
}

/// Sends a request with an optional login, following redirects; returns
/// what came back. PROPFIND and REPORT always say what they are, because
/// SOGo answers some headerless requests with allprop.
#[allow(clippy::too_many_arguments)]
fn exchange(
    client: &Client,
    method: Method,
    url: &Url,
    depth: Option<u8>,
    content_type: Option<&'static str>,
    body: Option<Vec<u8>>,
    headers: &[(&str, &str)],
    login: Option<&Login<'_>>,
) -> Result<Exchange, DavError> {
    let mut url = url.clone();
    // Where the resource lives: a 303 names a receipt or status resource
    // instead, so the resource stays at the URL that answered 303 — and
    // stays there through the whole receipt chain.
    let mut resource = url.clone();
    let mut receipt = false;
    let mut method = method;
    let mut content_type = content_type;
    let mut body = body;
    let mut headers = headers;
    for _ in 0..=MAX_REDIRECTS {
        let mut request = client.request(method.clone(), url.clone());
        if let Some(depth) = depth {
            request = request.header("Depth", depth.to_string());
        }
        if let Some(content_type) = content_type {
            request = request.header(CONTENT_TYPE, content_type);
        }
        if let Some(body) = &body {
            request = request.body(body.clone());
        }
        for (name, value) in headers {
            request = request.header(*name, *value);
        }
        if let Some(login) = login {
            request = request.basic_auth(login.username, Some(login.password));
        }
        let response = request.send()?;
        // 304 is a 3xx without a Location: a final answer to a
        // conditional GET, not a redirect.
        if !response.status().is_redirection() || response.status() == StatusCode::NOT_MODIFIED {
            return Ok(Exchange {
                answering: url,
                resource,
                receipt,
                response,
            });
        }
        let location = response
            .headers()
            .get(LOCATION)
            .and_then(|value| value.to_str().ok())
            .ok_or_else(|| DavError::BadRedirect("nowhere".into()))?;
        if response.status() == StatusCode::SEE_OTHER {
            // A 303 names a receipt or status resource, not the mutation's
            // target: follow it with a plain GET, never the PUT or DELETE,
            // its body or its preconditions. From here the receipt chain
            // never moves the resource again.
            receipt = true;
            method = Method::GET;
            content_type = None;
            body = None;
            headers = &[];
        }
        url = redirect_to(&url, location, login)?;
        if !receipt {
            resource = url.clone();
        }
    }
    Err(DavError::Unexpected("too many redirects".into()))
}

/// Checks, without a login, that a WebDAV server answers at `url`; returns
/// the URL it answered at once redirects were followed.
pub(crate) fn probe(client: &Client, url: &Url) -> Result<Url, DavError> {
    logging::outcome(
        Category::Discovery,
        Operation::DISCOVERY,
        Level::Debug,
        || probe_inner(client, url),
        |_| Vec::new(),
    )
}

fn probe_inner(client: &Client, url: &Url) -> Result<Url, DavError> {
    let (url, response) = propfind(client, url, 0, PRINCIPAL, None)?;
    match response.status() {
        // A server that wants a login before it says anything is the normal case.
        StatusCode::UNAUTHORIZED | StatusCode::MULTI_STATUS => Ok(url),
        status => Err(DavError::Unexpected(format!(
            "the server answered {status}"
        ))),
    }
}

/// A Calendar the server offers for Events.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct RemoteCalendar {
    pub href: String,
    pub display_name: String,
    /// See [`Probe::read_only`].
    pub read_only: bool,
}

/// What principal discovery found: the Account's Event Calendars, and the
/// addresses the principal gives for the user.
#[derive(Debug)]
pub(crate) struct Discovery {
    pub calendars: Vec<RemoteCalendar>,
    /// The `mailto:` entries of the principal's `calendar-user-address-set`,
    /// as it wrote them and in its order: the first is the user's primary
    /// address. Servers also list URLs there (Nextcloud its base URL), which
    /// name no address the user could be an attendee by. `None` when the
    /// server failed to give the property, which tells nothing: the stored
    /// addresses stay.
    pub user_addresses: Option<Vec<String>>,
    /// Whether the principal offers CalDAV scheduling (RFC 6638): both a
    /// `schedule-inbox-URL` and a `schedule-outbox-URL`. Without them a
    /// Reply could never reach an organizer, so tca doesn't pretend it did.
    pub scheduling_available: bool,
    /// The `schedule-outbox-URL`, resolved against the principal: where a
    /// free/busy request is posted. `None` when the server names none.
    pub outbox_url: Option<String>,
}

/// Logs in at `url` and lists the Account's Event Calendars:
/// current-user-principal → calendar-home-set → its calendar collections,
/// reading the user's own addresses from the principal on the way.
/// The principal's schedule outbox, resolved against it; an href tca can't
/// use is no outbox.
fn outbox_in(principal: &Url, body: &str) -> Result<Option<String>, DavError> {
    Ok(hrefs_in(body, CALDAV, "schedule-outbox-URL")?
        .first()
        .and_then(|href| join(principal, href).ok())
        .map(|url| url.to_string()))
}

pub(crate) fn calendars(
    client: &Client,
    url: &Url,
    login: &Login<'_>,
) -> Result<Discovery, DavError> {
    logging::outcome(
        Category::Discovery,
        Operation::DISCOVERY,
        Level::Debug,
        || calendars_inner(client, url, login),
        |found| {
            vec![
                Field::Count("calendars", found.calendars.len() as u64),
                Field::Count(
                    "user_addresses",
                    found.user_addresses.as_ref().map_or(0, Vec::len) as u64,
                ),
                Field::Flag("scheduling", found.scheduling_available),
            ]
        },
    )
}

fn calendars_inner(client: &Client, url: &Url, login: &Login<'_>) -> Result<Discovery, DavError> {
    let (url, body) = multistatus(client, url, 0, PRINCIPAL, login)?;
    let principal = href_in(&body, DAV, "current-user-principal")?
        .map(|href| join(&url, &href))
        .transpose()?
        .unwrap_or(url);
    let (principal, body) = multistatus(client, &principal, 0, HOME_SET, login)?;
    let addresses = hrefs_in(&body, CALDAV, "calendar-user-address-set")?
        .into_iter()
        .filter(|href| {
            href.get(..7)
                .is_some_and(|scheme| scheme.eq_ignore_ascii_case("mailto:"))
                // An empty `mailto:` names no address: kept, it would look
                // like an identity and hide the Account email fallback.
                && href.get(7..).is_some_and(|address| !address.is_empty())
        })
        .collect();
    let user_addresses =
        (!property_failed(&body, CALDAV, "calendar-user-address-set")?).then_some(addresses);
    // Implicit scheduling needs both ends: the inbox receives Invitations
    // and Replies, the outbox delivers them. A server with neither (Radicale)
    // can't carry a Reply, so the UI disables it instead of queueing a write
    // that delivers nothing.
    // An outbox tca can't use (another origin, a bad href) is no
    // scheduling metadata: it must not fail the whole discovery.
    let outbox_url = outbox_in(&principal, &body)?;
    let scheduling_available =
        !hrefs_in(&body, CALDAV, "schedule-inbox-URL")?.is_empty() && outbox_url.is_some();
    // RFC 4791 6.2.1: calendar-home-set holds any number of hrefs, e.g. a
    // personal and a team home; read them all, each on this server.
    let mut homes = hrefs_in(&body, CALDAV, "calendar-home-set")?
        .iter()
        .map(|href| join(&principal, href))
        .collect::<Result<Vec<_>, _>>()?;
    homes.dedup();
    if homes.is_empty() {
        homes.push(principal);
    }
    let mut found: Vec<RemoteCalendar> = Vec::new();
    for home in &homes {
        let (_, body) = multistatus(client, home, 1, CALENDARS, login)?;
        for mut calendar in event_calendars(&body)? {
            // One spelling per Calendar: a server may give it as a full URL in
            // one home and as a path in another. Elsewhere is refused.
            calendar.href = join(home, &calendar.href)?.path().to_owned();
            if !found.iter().any(|seen| seen.href == calendar.href) {
                found.push(calendar);
            }
        }
    }
    Ok(Discovery {
        calendars: found,
        user_addresses,
        scheduling_available,
        outbox_url,
    })
}

fn multistatus(
    client: &Client,
    url: &Url,
    depth: u8,
    body: &'static str,
    login: &Login<'_>,
) -> Result<(Url, String), DavError> {
    let (url, response) = propfind(client, url, depth, body, Some(login))?;
    match response.status() {
        StatusCode::MULTI_STATUS => Ok((url, response.text()?)),
        StatusCode::UNAUTHORIZED => Err(DavError::Unauthorized),
        status => Err(DavError::Unexpected(format!(
            "the server answered {status}"
        ))),
    }
}

const CS: &str = "http://calendarserver.org/ns/";

const PRIVILEGES: &str = r#"<?xml version="1.0" encoding="utf-8"?>
<d:propfind xmlns:d="DAV:"><d:prop><d:current-user-privilege-set/></d:prop></d:propfind>"#;

const CTAG: &str = r#"<?xml version="1.0" encoding="utf-8"?>
<d:propfind xmlns:d="DAV:" xmlns:cs="http://calendarserver.org/ns/"><d:prop><cs:getctag/></d:prop></d:propfind>"#;

const ETAGS: &str = r#"<?xml version="1.0" encoding="utf-8"?>
<d:propfind xmlns:d="DAV:"><d:prop><d:getetag/></d:prop></d:propfind>"#;

/// Whether the user's `current-user-privilege-set` (RFC 3744) on the Calendar
/// grants no write. A server that doesn't report it leaves the Calendar
/// writable.
pub(crate) fn calendar_read_only(
    client: &Client,
    url: &Url,
    login: Option<&Login<'_>>,
) -> Result<bool, DavError> {
    read_only_answer(&calendar_props(client, url, PRIVILEGES, login)?)
}

/// The Calendar's `getctag`, when the server keeps one. Only for servers
/// without `sync-collection`: on SOGo it can take seconds.
pub(crate) fn calendar_ctag(
    client: &Client,
    url: &Url,
    login: Option<&Login<'_>>,
) -> Result<Option<String>, DavError> {
    let body = calendar_props(client, url, CTAG, login)?;
    let doc = parse(&body)?;
    Ok(responses(&doc).find_map(|response| prop_text(response, CS, "getctag")))
}

/// The body of a Depth-0 PROPFIND on a Calendar.
fn calendar_props(
    client: &Client,
    url: &Url,
    props: &'static str,
    login: Option<&Login<'_>>,
) -> Result<String, DavError> {
    let (_, response) = propfind(client, url, 0, props, login)?;
    match response.status() {
        StatusCode::MULTI_STATUS => Ok(response.text()?),
        StatusCode::UNAUTHORIZED => Err(DavError::Unauthorized),
        StatusCode::FORBIDDEN => Err(DavError::ReadForbidden),
        StatusCode::NOT_FOUND => Err(DavError::NotFound),
        status => Err(DavError::Unexpected(format!(
            "the server answered {status}"
        ))),
    }
}

/// Broken XML is an error, not "no privileges reported": nothing may be
/// pushed to a Calendar whose privileges couldn't be read.
fn read_only_answer(body: &str) -> Result<bool, DavError> {
    let doc = parse(body)?;
    Ok(responses(&doc).any(|response| read_only_in(&ok_props(response))))
}

fn responses<'a, 'input>(
    doc: &'a roxmltree::Document<'input>,
) -> impl Iterator<Item = roxmltree::Node<'a, 'input>> {
    doc.descendants()
        .filter(|node| node.has_tag_name((DAV, "response")))
}

/// Whether a reported `current-user-privilege-set` grants less than every
/// write tca makes: changing (`write-content`), creating (`bind`) and
/// deleting (`unbind`) Events, granted together or through the aggregates
/// `write` or `all` (RFC 3744). Anything less is read-only. No set, or one
/// only in a failed propstat, says nothing, so the Calendar stays writable.
fn read_only_in(props: &[roxmltree::Node<'_, '_>]) -> bool {
    props
        .iter()
        .find_map(|prop| child(*prop, (DAV, "current-user-privilege-set")))
        .is_some_and(|set| {
            let granted: Vec<&str> = set
                .children()
                .filter(|node| node.has_tag_name((DAV, "privilege")))
                .flat_map(|privilege| privilege.children())
                .filter(|node| node.tag_name().namespace() == Some(DAV))
                .map(|node| node.tag_name().name())
                .collect();
            let has = |name: &str| granted.contains(&name);
            let writable = has("all")
                || has("write")
                || (has("write-content") && has("bind") && has("unbind"));
            !writable
        })
}

/// What a feed GET came back with.
#[derive(Debug)]
pub(crate) enum FeedAnswer {
    /// 304: the stored copy is current.
    NotModified,
    /// 200: the body, with what describes it.
    Body {
        raw: Vec<u8>,
        content_type: Option<String>,
        etag: Option<String>,
        last_modified: Option<String>,
    },
}

/// GETs a public feed without credentials, asking for `text/calendar`,
/// conditionally when validators are known. Redirects follow the TLS rule.
pub(crate) fn fetch_feed(
    client: &Client,
    url: &Url,
    etag: Option<&str>,
    last_modified: Option<&str>,
) -> Result<FeedAnswer, DavError> {
    let mut headers = vec![("Accept", "text/calendar, */*;q=0.1")];
    if let Some(etag) = etag {
        headers.push(("If-None-Match", etag));
    }
    if let Some(last_modified) = last_modified {
        headers.push(("If-Modified-Since", last_modified));
    }
    let sent = exchange(client, Method::GET, url, None, None, None, &headers, None)?;
    let response = sent.response;
    let header = |name| {
        response
            .headers()
            .get(name)
            .and_then(|value| value.to_str().ok())
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(str::to_owned)
    };
    match response.status() {
        StatusCode::OK => {
            let content_type = header(CONTENT_TYPE);
            let etag = header(ETAG);
            let last_modified = header(reqwest::header::LAST_MODIFIED);
            Ok(FeedAnswer::Body {
                raw: response.bytes()?.to_vec(),
                content_type,
                etag,
                last_modified,
            })
        }
        StatusCode::NOT_MODIFIED => Ok(FeedAnswer::NotModified),
        StatusCode::UNAUTHORIZED => Err(DavError::Unauthorized),
        StatusCode::FORBIDDEN => Err(DavError::ReadForbidden),
        StatusCode::NOT_FOUND | StatusCode::GONE => Err(DavError::NotFound),
        status => Err(DavError::Unexpected(format!(
            "the server answered {status}"
        ))),
    }
}

const SUBSCRIPTION_PROBE: &str = r#"<?xml version="1.0" encoding="utf-8"?>
<d:propfind xmlns:d="DAV:"><d:prop><d:resourcetype/><d:displayname/><d:current-user-privilege-set/></d:prop></d:propfind>"#;

/// What a Depth-0 PROPFIND says a public URL is.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum DavCollection {
    /// A calendar collection, with its `DAV:displayname` if any.
    Calendar { name: Option<String> },
    /// A WebDAV collection or principal that is not one calendar: a
    /// calendar home, say.
    NotOneCalendar,
    /// Not WebDAV at all, or a plain resource rather than a collection.
    NotDav,
}

/// Asks, without credentials, whether `url` names one CalDAV calendar.
pub(crate) fn subscription_probe(client: &Client, url: &Url) -> Result<DavCollection, DavError> {
    let (_, response) = propfind(client, url, 0, SUBSCRIPTION_PROBE, None)?;
    match response.status() {
        StatusCode::MULTI_STATUS => {
            let body = response.text()?;
            let Ok(doc) = roxmltree::Document::parse(&body) else {
                return Ok(DavCollection::NotDav);
            };
            let Some(response) = doc
                .descendants()
                .find(|node| node.has_tag_name((DAV, "response")))
            else {
                return Ok(DavCollection::NotDav);
            };
            let props = ok_props(response);
            let types: Vec<(Option<&str>, &str)> = props
                .iter()
                .filter_map(|prop| child(*prop, (DAV, "resourcetype")))
                .flat_map(|kind| kind.children())
                .filter(|node| node.is_element())
                .map(|node| (node.tag_name().namespace(), node.tag_name().name()))
                .collect();
            if types.contains(&(Some(CALDAV), "calendar")) {
                return Ok(DavCollection::Calendar {
                    name: prop_text(response, DAV, "displayname"),
                });
            }
            // An empty `resourcetype` is a plain resource, not a
            // collection or principal that might hold calendars.
            if types.is_empty() {
                return Ok(DavCollection::NotDav);
            }
            Ok(DavCollection::NotOneCalendar)
        }
        StatusCode::UNAUTHORIZED => Err(DavError::Unauthorized),
        StatusCode::FORBIDDEN => Err(DavError::ReadForbidden),
        _ => Ok(DavCollection::NotDav),
    }
}

/// A `sync-collection` delta: what changed on the server since `token`, or
/// everything when `token` is `None` (the first sync). A 403 means the token
/// went stale: answer with a full reconcile instead of failing.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum SyncChange {
    Changed { href: String, etag: Option<String> },
    Deleted { href: String },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct SyncDelta {
    pub token: String,
    pub changes: Vec<SyncChange>,
}

pub(crate) fn sync_collection(
    client: &Client,
    url: &Url,
    login: Option<&Login<'_>>,
    token: Option<&str>,
) -> Result<(Url, SyncDelta), DavError> {
    // RFC 6578 wants the element even for the first sync, when it is
    // empty; some servers answer a missing one with 400, which would look
    // like no sync-collection support and lose the resume token.
    let resumes = token.is_some();
    let token = token.map_or_else(
        || "<d:sync-token/>".to_owned(),
        |token| {
            format!(
                "<d:sync-token>{}</d:sync-token>",
                token.replace('&', "&amp;").replace('<', "&lt;")
            )
        },
    );
    let report = format!(
        "<?xml version=\"1.0\" encoding=\"utf-8\"?>\n\
         <d:sync-collection xmlns:d=\"DAV:\">{token}\
         <d:sync-level>1</d:sync-level>\
         <d:prop><d:getetag/></d:prop></d:sync-collection>",
    );
    let sent = exchange(
        client,
        Method::from_bytes(b"REPORT").expect("a valid method"),
        url,
        None,
        Some(XML),
        Some(report.into_bytes()),
        &[],
        login,
    )?;
    match sent.response.status() {
        StatusCode::MULTI_STATUS => {
            let mut report = sync_report(&sent.response.text()?)?;
            // A truncated answer (RFC 6578 3.6) lists the collection itself
            // with 507 as a continuation marker. No v1 server truncates, so
            // paging is out of scope — but the marker must never be fetched
            // as a member either. Compared against the collection that
            // answered, like the ETag listing skip.
            let here = sent.answering.path().trim_end_matches('/');
            report.changes.retain(|change| {
                let href = match change {
                    SyncChange::Changed { href, .. } | SyncChange::Deleted { href } => {
                        href.as_str()
                    }
                };
                path_of(&sent.answering, href).trim_end_matches('/') != here
            });
            Ok((sent.answering, report))
        }
        StatusCode::UNAUTHORIZED => Err(DavError::Unauthorized),
        StatusCode::NOT_FOUND => Err(DavError::NotFound),
        // Without a token there is none to be stale: the user may not read.
        StatusCode::FORBIDDEN if !resumes => Err(DavError::ReadForbidden),
        StatusCode::FORBIDDEN => Err(DavError::StaleSyncToken),
        StatusCode::METHOD_NOT_ALLOWED | StatusCode::NOT_IMPLEMENTED | StatusCode::BAD_REQUEST => {
            Err(DavError::SyncUnsupported)
        }
        status => Err(DavError::Unexpected(format!(
            "the server answered {status}"
        ))),
    }
}

fn sync_report(body: &str) -> Result<SyncDelta, DavError> {
    let doc = parse(body)?;
    let token = doc
        .descendants()
        .find(|node| node.has_tag_name((DAV, "sync-token")))
        .and_then(|node| node.text())
        .map(|text| text.trim().to_owned())
        .filter(|token| !token.is_empty())
        .ok_or_else(|| DavError::Unexpected("the sync report has no sync token".into()))?;
    let mut changes = Vec::new();
    for response in doc
        .descendants()
        .filter(|node| node.has_tag_name((DAV, "response")))
    {
        let Some(href) = child(response, (DAV, "href"))
            .and_then(|href| href.text())
            .map(|text| text.trim().to_owned())
            .filter(|href| !href.is_empty())
        else {
            continue;
        };
        let gone = response
            .children()
            .filter(|node| node.has_tag_name((DAV, "status")))
            .filter_map(|node| node.text())
            .any(|status| status.contains(" 404"));
        if gone {
            changes.push(SyncChange::Deleted { href });
            continue;
        }
        let etag = prop_text(response, DAV, "getetag");
        changes.push(SyncChange::Changed { href, etag });
    }
    Ok(SyncDelta { token, changes })
}

/// A Calendar's members: each href with its ETag, if the server gave one.
pub(crate) type EtagListing = Vec<(String, Option<String>)>;

/// The paths of the Calendar's Events with `uid`.
pub(crate) fn paths_with_uid(
    client: &Client,
    url: &Url,
    login: &Login<'_>,
    uid: &str,
) -> Result<Vec<String>, DavError> {
    let uid = uid
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;");
    let report = format!(
        "<?xml version=\"1.0\" encoding=\"utf-8\"?>\n\
         <c:calendar-query xmlns:d=\"DAV:\" xmlns:c=\"urn:ietf:params:xml:ns:caldav\">\
         <d:prop><d:getetag/></d:prop>\
         <c:filter><c:comp-filter name=\"VCALENDAR\"><c:comp-filter name=\"VEVENT\">\
         <c:prop-filter name=\"UID\"><c:text-match collation=\"i;octet\">{uid}</c:text-match>\
         </c:prop-filter></c:comp-filter></c:comp-filter></c:filter></c:calendar-query>"
    );
    let sent = exchange(
        client,
        Method::from_bytes(b"REPORT").expect("a valid method"),
        url,
        Some(1),
        Some(XML),
        Some(report.into_bytes()),
        &[],
        Some(login),
    )?;
    match sent.response.status() {
        StatusCode::MULTI_STATUS => Ok(etag_listing(&sent.answering, &sent.response.text()?)?
            .into_iter()
            .map(|(href, _)| href)
            .collect()),
        StatusCode::UNAUTHORIZED => Err(DavError::Unauthorized),
        StatusCode::NOT_FOUND => Err(DavError::NotFound),
        status => Err(DavError::Unexpected(format!(
            "the server answered {status}"
        ))),
    }
}

/// Every resource's href and ETag in the Calendar, Depth 1, with the
/// collection URL that answered. The Calendar itself answers too; it is
/// skipped by path, so only its children return.
pub(crate) fn etags(
    client: &Client,
    url: &Url,
    login: Option<&Login<'_>>,
) -> Result<(Url, EtagListing), DavError> {
    // The URL that answered, not the one asked: a redirect may have moved
    // the request, even to another origin when there is no login, and the
    // answering collection is what the listing names.
    let (url, response) = propfind(client, url, 1, ETAGS, login)?;
    match response.status() {
        StatusCode::MULTI_STATUS => Ok((url.clone(), etag_listing(&url, &response.text()?)?)),
        StatusCode::UNAUTHORIZED => Err(DavError::Unauthorized),
        StatusCode::NOT_FOUND => Err(DavError::NotFound),
        status => Err(DavError::Unexpected(format!(
            "the server answered {status}"
        ))),
    }
}

fn etag_listing(calendar: &Url, body: &str) -> Result<EtagListing, DavError> {
    let doc = parse(body)?;
    let here = calendar.path().trim_end_matches('/');
    let mut found = Vec::new();
    for response in doc
        .descendants()
        .filter(|node| node.has_tag_name((DAV, "response")))
    {
        let Some(href) = child(response, (DAV, "href"))
            .and_then(|href| href.text())
            .map(|text| path_of(calendar, text.trim()))
        else {
            continue;
        };
        if href.trim_end_matches('/') == here {
            continue;
        }
        found.push((href, prop_text(response, DAV, "getetag")));
    }
    Ok(found)
}

/// The path the href names on this server: absolute hrefs resolve against
/// the Calendar; anything unresolvable stays as sent.
fn path_of(calendar: &Url, href: &str) -> String {
    calendar
        .join(href)
        .ok()
        .filter(|url| url.origin() == calendar.origin())
        .map(|url| url.path().to_owned())
        .unwrap_or_else(|| href.to_owned())
}

/// A resource as fetched: its exact bytes and the ETag the server sent, if any.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Resource {
    pub raw: Vec<u8>,
    pub etag: Option<String>,
    /// The ETag the PUT itself answered with, when the write was
    /// directly confirmed: the validator attributable to that write,
    /// as opposed to whatever a later edit may have stored since.
    pub put_etag: Option<String>,
    /// Whether the PUT that produced this copy was directly confirmed
    /// (a direct 2xx, not a receipt-chain answer): an unconfirmed
    /// read-back may simply be the pre-write copy.
    pub confirmed: bool,
}

impl Resource {
    /// Whether this read-back is the version the PUT wrote: another client
    /// may have written a later one before it was read.
    pub(crate) fn is_what_the_put_wrote(&self) -> bool {
        self.put_etag.is_some() && self.put_etag == self.etag
    }
}

/// GETs a resource; `None` means the server no longer has it.
pub(crate) fn get(
    client: &Client,
    url: &Url,
    login: Option<&Login<'_>>,
) -> Result<Option<Resource>, DavError> {
    let sent = exchange(client, Method::GET, url, None, None, None, &[], login)?;
    let response = sent.response;
    match response.status() {
        StatusCode::OK => {
            let etag = response
                .headers()
                .get(ETAG)
                .and_then(|value| value.to_str().ok())
                .map(str::trim)
                .filter(|etag| !etag.is_empty())
                .map(str::to_owned);
            Ok(Some(Resource {
                raw: response.bytes()?.to_vec(),
                etag,
                put_etag: None,
                confirmed: true,
            }))
        }
        StatusCode::NOT_FOUND => Ok(None),
        StatusCode::UNAUTHORIZED => Err(DavError::Unauthorized),
        status => Err(DavError::Unexpected(format!(
            "the server answered {status}"
        ))),
    }
}

/// Fetches the resources at `paths` with one `calendar-multiget` (RFC 4791
/// 7.9), each under the path that was asked for. Only a copy with a body and
/// an ETag is returned: any other answer, a 404 included, leaves its path out,
/// for the caller to settle with a [`get`].
pub(crate) fn multiget(
    client: &Client,
    url: &Url,
    login: Option<&Login<'_>>,
    paths: &[String],
) -> Result<HashMap<String, Resource>, DavError> {
    let hrefs: String = paths
        .iter()
        .map(|path| {
            format!(
                "<d:href>{}</d:href>",
                path.replace('&', "&amp;").replace('<', "&lt;")
            )
        })
        .collect();
    let report = format!(
        "<?xml version=\"1.0\" encoding=\"utf-8\"?>\n\
         <c:calendar-multiget xmlns:d=\"DAV:\" xmlns:c=\"urn:ietf:params:xml:ns:caldav\">\
         <d:prop><d:getetag/><c:calendar-data/></d:prop>{hrefs}</c:calendar-multiget>"
    );
    let sent = exchange(
        client,
        Method::from_bytes(b"REPORT").expect("a valid method"),
        url,
        None,
        Some(XML),
        Some(report.into_bytes()),
        &[],
        login,
    )?;
    match sent.response.status() {
        StatusCode::MULTI_STATUS => multiget_copies(&sent.answering, &sent.response.text()?, paths),
        StatusCode::UNAUTHORIZED => Err(DavError::Unauthorized),
        status => Err(DavError::Unexpected(format!(
            "the server answered {status}"
        ))),
    }
}

fn multiget_copies(
    calendar: &Url,
    body: &str,
    paths: &[String],
) -> Result<HashMap<String, Resource>, DavError> {
    let doc = parse(body)?;
    let asked: HashMap<Vec<u8>, &String> = paths
        .iter()
        .map(|path| (unescaped_path(path), path))
        .collect();
    let mut found = HashMap::new();
    for response in doc
        .descendants()
        .filter(|node| node.has_tag_name((DAV, "response")))
    {
        let Some(path) = child(response, (DAV, "href"))
            .and_then(|href| href.text())
            .and_then(|href| calendar.join(href.trim()).ok())
            .filter(|href| href.origin() == calendar.origin())
            .and_then(|href| asked.get(&unescaped_path(href.path())).copied())
        else {
            continue;
        };
        // Not `prop_text`: it trims, and these are the Event's own bytes.
        let raw = ok_props(response)
            .into_iter()
            .find_map(|prop| child(prop, (CALDAV, "calendar-data")))
            .and_then(|data| data.text())
            .filter(|text| !text.trim().is_empty());
        let (Some(raw), Some(etag)) = (raw, prop_text(response, DAV, "getetag")) else {
            continue;
        };
        found.insert(
            path.clone(),
            Resource {
                raw: with_crlf(raw).into_bytes(),
                etag: Some(etag),
                put_etag: None,
                confirmed: true,
            },
        );
    }
    Ok(found)
}

/// Restores the line endings XML took: a parser reads CRLF as LF, and SOGo
/// leaves the CR out of `calendar-data` itself.
fn with_crlf(text: &str) -> String {
    text.replace("\r\n", "\n").replace('\n', "\r\n")
}

/// The bytes a URL path stands for, so that two percent-encodings of one
/// path compare equal. An encoded slash stays encoded: it is no separator.
fn unescaped_path(path: &str) -> Vec<u8> {
    let bytes = path.as_bytes();
    let digit = |at: usize| {
        bytes
            .get(at)
            .and_then(|byte| char::from(*byte).to_digit(16))
            .and_then(|digit| u8::try_from(digit).ok())
    };
    let mut plain = Vec::with_capacity(bytes.len());
    let mut at = 0;
    while at < bytes.len() {
        let escaped = (bytes[at] == b'%')
            .then(|| Some(digit(at + 1)? << 4 | digit(at + 2)?))
            .flatten();
        match escaped {
            Some(b'/') => plain.extend_from_slice(b"%2F"),
            Some(byte) => plain.push(byte),
            None => {
                plain.push(bytes[at]);
                at += 1;
                continue;
            }
        }
        at += 3;
    }
    plain
}

const CALENDAR_DATA: &str = "text/calendar; charset=utf-8";

/// PUTs a resource and GETs back what the server stored: servers rewrite
/// bodies (SOGo injects a VTIMEZONE, Radicale reorders properties) and
/// Nextcloud drops the ETag whenever it does, so the PUT's answer is never
/// the stored copy. `etag` is the `If-Match` precondition; `None` overwrites
/// unconditionally.
/// PUTs a resource without reading it back: the caller wants the PUT's
/// own answer separated from the follow-up GET's, because a 2xx PUT
/// followed by a failed GET is a landed write with an unreadable
/// confirmation — a state the Split truncate must tell apart from a
/// rejection that never landed.
pub(crate) fn put_only(
    client: &Client,
    url: &Url,
    login: &Login<'_>,
    body: &[u8],
    etag: Option<&str>,
) -> Result<PutOutcome, DavError> {
    put(client, url, login, body, etag, false)
}

/// What a PUT-only write established: whether its answer proves the
/// mutation landed, and the URL that accepted it. A direct 2xx proves
/// the write; a receipt-chain answer (logged as a tolerated 404, or a
/// receipt's own 200) proves only that reading the target is permitted
/// to decide — the mutation itself stays uncertain until read back.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct PutOutcome {
    pub url: Url,
    pub confirmed: bool,
    /// The ETag the PUT response carried, when directly confirmed.
    pub etag: Option<String>,
}

pub(crate) fn put_then_get(
    client: &Client,
    url: &Url,
    login: &Login<'_>,
    body: &[u8],
    etag: Option<&str>,
) -> Result<Resource, DavError> {
    let outcome = put(client, url, login, body, etag, false)?;
    let mut fetched = get(client, &outcome.url, Some(login))?
        .ok_or_else(|| DavError::Unexpected("the resource vanished right after its PUT".into()))?;
    fetched.put_etag = outcome.etag;
    fetched.confirmed = outcome.confirmed;
    Ok(fetched)
}

/// PUTs a resource that must not exist yet (`If-None-Match: *`) and GETs back
/// what the server stored. A collision answers 412, or 405 on SOGo.
pub(crate) fn create_then_get(
    client: &Client,
    url: &Url,
    login: &Login<'_>,
    body: &[u8],
) -> Result<Resource, DavError> {
    let outcome = put(client, url, login, body, None, true)?;
    let mut fetched = get(client, &outcome.url, Some(login))?
        .ok_or_else(|| DavError::Unexpected("the resource vanished right after its PUT".into()))?;
    fetched.put_etag = outcome.etag;
    fetched.confirmed = outcome.confirmed;
    Ok(fetched)
}

fn put(
    client: &Client,
    url: &Url,
    login: &Login<'_>,
    body: &[u8],
    etag: Option<&str>,
    create: bool,
) -> Result<PutOutcome, DavError> {
    let precondition = create
        .then_some(("If-None-Match", "*"))
        .or_else(|| etag.map(|etag| ("If-Match", etag)));
    let sent = exchange(
        client,
        Method::PUT,
        url,
        None,
        Some(CALENDAR_DATA),
        Some(body.to_vec()),
        precondition.as_slice(),
        Some(login),
    )?;
    // Read back from where the resource lives: a 303 names a receipt or
    // status resource instead, and its bytes are not the stored copy.
    let (url, response) = (sent.resource, sent.response);
    let put_etag = response
        .headers()
        .get(ETAG)
        .and_then(|value| value.to_str().ok())
        .map(str::trim)
        .filter(|etag| !etag.is_empty())
        .map(str::to_owned);
    match response.status() {
        // A direct answer confirms the write; a receipt-chain answer
        // (even a 2xx from the receipt itself) does not establish the
        // mutation — only reading the target back decides it.
        StatusCode::OK | StatusCode::CREATED | StatusCode::NO_CONTENT => Ok(PutOutcome {
            url,
            confirmed: !sent.receipt,
            etag: if sent.receipt { None } else { put_etag },
        }),
        // Any other answer from the receipt chain says nothing about
        // the mutation itself — a receipt 412 did not reject the PUT,
        // a receipt 401 is not the target refusing. Uncertain: only
        // reading the target back decides, never an error mapping.
        _ if sent.receipt => Ok(PutOutcome {
            url,
            confirmed: false,
            etag: None,
        }),
        StatusCode::UNAUTHORIZED => Err(DavError::Unauthorized),
        StatusCode::FORBIDDEN => Err(DavError::Forbidden),
        // A 404 from the receipt chain says the receipt vanished, not that
        // the resource did: read back from the resource and let its answer
        // decide.
        StatusCode::NOT_FOUND => Err(DavError::NotFound),
        StatusCode::PRECONDITION_FAILED => Err(if create {
            DavError::AlreadyExists
        } else {
            DavError::PreconditionFailed
        }),
        StatusCode::METHOD_NOT_ALLOWED if create => Err(DavError::AlreadyExists),
        status if status.is_client_error() => Err(DavError::Rejected(status.as_u16())),
        status => Err(DavError::Unexpected(format!(
            "the server answered {status}"
        ))),
    }
}

/// Posts an iTIP free/busy request to the schedule outbox (RFC 6638 §5)
/// and returns the server's raw answer: the caller parses it as untrusted
/// input. The answer is capped: it is another server's text.
pub(crate) fn post_free_busy(
    client: &Client,
    outbox: &Url,
    login: &Login<'_>,
    request: &str,
) -> Result<String, DavError> {
    let exchange = exchange(
        client,
        Method::POST,
        outbox,
        None,
        Some("text/calendar; charset=utf-8"),
        Some(request.as_bytes().to_vec()),
        &[],
        Some(login),
    )?;
    let status = exchange.response.status();
    if status == StatusCode::UNAUTHORIZED {
        return Err(DavError::Unauthorized);
    }
    if !status.is_success() {
        return Err(DavError::Unexpected(format!(
            "the server answered {status}"
        )));
    }
    use std::io::Read;
    const MAX_ANSWER: u64 = 1024 * 1024;
    let mut body = Vec::new();
    exchange
        .response
        .take(MAX_ANSWER + 1)
        .read_to_end(&mut body)
        .map_err(|err| DavError::Unexpected(err.to_string()))?;
    if body.len() as u64 > MAX_ANSWER {
        return Err(DavError::Unexpected(
            "the server's free/busy answer is too large".into(),
        ));
    }
    Ok(String::from_utf8_lossy(&body).into_owned())
}

/// Deletes a resource. `etag` is the `If-Match` precondition; SOGo ignores it
/// and deletes anyway, so the caller re-checks the ETag before deleting
/// (Nextcloud and Radicale honour it).
pub(crate) fn delete(
    client: &Client,
    url: &Url,
    login: &Login<'_>,
    etag: Option<&str>,
) -> Result<DeleteOutcome, DavError> {
    let precondition = etag.map(|etag| ("If-Match", etag));
    let sent = exchange(
        client,
        Method::DELETE,
        url,
        None,
        None,
        None,
        precondition.as_slice(),
        Some(login),
    )?;
    let response = sent.response;
    match response.status() {
        StatusCode::OK | StatusCode::NO_CONTENT => Ok(DeleteOutcome {
            confirmed: !sent.receipt,
            resource: sent.resource,
        }),
        // Any other receipt-chain answer (409, 412, …) says nothing
        // about the target: uncertain, never a rejection verdict. A
        // direct DELETE keeps its exact mapping below. The effective
        // target rides along: a redirect may have moved the resource,
        // and the read-back must ask about the URL that was deleted,
        // not the original href (nor the receipt's).
        _ if sent.receipt => Ok(DeleteOutcome {
            confirmed: false,
            resource: sent.resource,
        }),
        StatusCode::UNAUTHORIZED => Err(DavError::Unauthorized),
        StatusCode::FORBIDDEN => Err(DavError::Forbidden),
        StatusCode::NOT_FOUND => Err(DavError::NotFound),
        StatusCode::PRECONDITION_FAILED => Err(DavError::PreconditionFailed),
        status if status.is_client_error() => Err(DavError::Rejected(status.as_u16())),
        status => Err(DavError::Unexpected(format!(
            "the server answered {status}"
        ))),
    }
}

/// What a DELETE established: a direct 2xx proves the deletion; a
/// receipt-chain answer leaves it uncertain until the target is read.
/// `resource` is the effective target after redirects (never the
/// receipt URL), for that read-back.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct DeleteOutcome {
    pub confirmed: bool,
    pub resource: Url,
}

fn join(base: &Url, href: &str) -> Result<Url, DavError> {
    let url = base
        .join(href)
        .map_err(|_| DavError::Unexpected(format!("an unusable href {href}")))?;
    if url.origin() != base.origin() {
        // Following a principal elsewhere would send the password there.
        return Err(DavError::Unexpected(format!("{url} is on another server")));
    }
    Ok(url)
}

fn parse(body: &str) -> Result<roxmltree::Document<'_>, DavError> {
    roxmltree::Document::parse(body)
        // Only the position: the parser's message quotes element and
        // prefix names the server chose, which may echo a secret URL.
        .map_err(|err| DavError::Unexpected(format!("the server sent broken XML at {}", err.pos())))
}

/// The `href` inside the first found `<ns:name>` property, if any.
fn href_in(body: &str, ns: &str, name: &str) -> Result<Option<String>, DavError> {
    Ok(hrefs_in(body, ns, name)?.into_iter().next())
}

/// Every `DAV:href` inside the `ns:name` properties of a multistatus body.
fn hrefs_in(body: &str, ns: &str, name: &str) -> Result<Vec<String>, DavError> {
    let doc = parse(body)?;
    Ok(doc
        .descendants()
        .filter(|node| node.has_tag_name((ns, name)))
        .flat_map(|node| node.children())
        .filter(|node| node.has_tag_name((DAV, "href")))
        .filter_map(|node| node.text())
        .map(|text| text.trim().to_owned())
        .collect())
}

/// Whether the server reports an error for an `ns:name` property of a
/// multistatus body, other than that there is none (404).
fn property_failed(body: &str, ns: &str, name: &str) -> Result<bool, DavError> {
    let doc = parse(body)?;
    Ok(doc
        .descendants()
        .filter(|node| node.has_tag_name((ns, name)))
        .filter_map(|node| {
            node.ancestors()
                .find(|above| above.has_tag_name((DAV, "propstat")))
        })
        .filter_map(|propstat| child(propstat, (DAV, "status"))?.text())
        .any(|status| !status.contains(" 200") && !status.contains(" 404")))
}

/// Calendar collections that take VEVENTs (or don't say what they take).
fn event_calendars(body: &str) -> Result<Vec<RemoteCalendar>, DavError> {
    let doc = parse(body)?;
    let mut found = Vec::new();
    for response in doc
        .descendants()
        .filter(|node| node.has_tag_name((DAV, "response")))
    {
        let Some(href) = child(response, (DAV, "href"))
            .and_then(|href| href.text())
            .map(|text| text.trim().to_owned())
        else {
            continue;
        };
        let propstats: Vec<_> = response
            .descendants()
            .filter(|node| node.has_tag_name((DAV, "propstat")))
            .collect();
        let statuses: Vec<String> = propstats
            .iter()
            .filter_map(|propstat| {
                child(*propstat, (DAV, "status"))
                    .and_then(|status| status.text().map(str::to_owned))
            })
            .collect();
        // A response with no successful propstat is incomplete discovery, not
        // evidence that its Calendar is gone. Preserve the stored list by
        // failing the whole refresh instead of retiring Calendars from it.
        if !statuses.iter().any(|status| status.contains(" 200")) {
            return Err(DavError::Unexpected(format!(
                "the calendar discovery response for {href} failed: {}",
                statuses.join(", ")
            )));
        }
        let props = ok_props(response);
        let has = |name: (&str, &str)| props.iter().find_map(|prop| child(*prop, name));
        let is_calendar = has((DAV, "resourcetype"))
            .is_some_and(|kind| child(kind, (CALDAV, "calendar")).is_some());
        let takes_events = has((CALDAV, "supported-calendar-component-set")).is_none_or(|set| {
            set.children().any(|comp| {
                comp.has_tag_name((CALDAV, "comp")) && comp.attribute("name") == Some("VEVENT")
            })
        });
        if is_calendar && takes_events {
            let display_name = has((DAV, "displayname"))
                .and_then(|name| name.text())
                .map(str::trim)
                .filter(|name| !name.is_empty())
                .map_or_else(|| last_segment(&href), str::to_owned);
            let read_only = read_only_in(&props);
            found.push(RemoteCalendar {
                href,
                display_name,
                read_only,
            });
        }
    }
    Ok(found)
}

fn child<'a, 'input>(
    node: roxmltree::Node<'a, 'input>,
    name: (&str, &str),
) -> Option<roxmltree::Node<'a, 'input>> {
    node.children().find(|child| child.has_tag_name(name))
}

/// The `<prop>`s of a `response`'s 200 `propstat`s.
fn ok_props<'a, 'input>(response: roxmltree::Node<'a, 'input>) -> Vec<roxmltree::Node<'a, 'input>> {
    response
        .descendants()
        .filter(|node| node.has_tag_name((DAV, "propstat")))
        .filter(|propstat| {
            child(*propstat, (DAV, "status"))
                .and_then(|status| status.text())
                .is_some_and(|status| status.contains(" 200"))
        })
        .filter_map(|propstat| child(propstat, (DAV, "prop")))
        .collect()
}

/// The text of the first `<ns:name>` in a 200 `propstat` of a `response`,
/// if any.
fn prop_text(response: roxmltree::Node<'_, '_>, ns: &str, name: &str) -> Option<String> {
    ok_props(response)
        .into_iter()
        .flat_map(|prop| prop.children())
        .find(|node| node.has_tag_name((ns, name)))
        .and_then(|node| node.text())
        .map(|text| text.trim().to_owned())
        .filter(|text| !text.is_empty())
}

fn last_segment(href: &str) -> String {
    href.trim_end_matches('/')
        .rsplit('/')
        .next()
        .unwrap_or(href)
        .to_owned()
}

impl Sanitized for DavError {
    fn kind(&self) -> &'static str {
        match self {
            Self::Unauthorized => "unauthorized",
            Self::StaleSyncToken => "stale_sync_token",
            Self::PreconditionFailed => "precondition_failed",
            Self::SyncUnsupported => "sync_unsupported",
            Self::Forbidden | Self::ReadForbidden => "forbidden",
            Self::AlreadyExists => "already_exists",
            Self::NotFound => "not_found",
            Self::Rejected(_) => "rejected",
            Self::BadRedirect(_) => "bad_redirect",
            Self::Http(_) => "http",
            Self::Unexpected(_) => "unexpected",
        }
    }

    fn status(&self) -> Option<u16> {
        match self {
            Self::Unauthorized => Some(401),
            Self::StaleSyncToken | Self::Forbidden | Self::ReadForbidden => Some(403),
            Self::PreconditionFailed => Some(412),
            Self::NotFound => Some(404),
            Self::Rejected(status) => Some(*status),
            Self::Http(error) => error.status().map(|status| status.as_u16()),
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::http::client;

    /// Whether `raw` holds a complete request: the headers plus exactly the
    /// body they promise.
    fn content_received(raw: &[u8]) -> bool {
        let text = String::from_utf8_lossy(raw);
        let Some(end) = text.find("\r\n\r\n") else {
            return false;
        };
        let headers = &text[..end];
        let Some(length) = headers.lines().find_map(|line| {
            line.strip_prefix("Content-Length:")
                .or_else(|| line.strip_prefix("content-length:"))
                .and_then(|value| value.trim().parse::<usize>().ok())
        }) else {
            return true;
        };
        raw.len() >= end + 4 + length
    }

    /// Serves one canned response, records the raw request, and returns the
    /// URL to talk to plus the recorded request.
    fn serve_once(
        response_body: &'static str,
        status: &'static str,
    ) -> (Url, std::sync::mpsc::Receiver<String>) {
        use std::{
            io::{Read, Write},
            net::TcpListener,
            sync::mpsc,
            thread,
            time::Duration,
        };

        let server = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = Url::parse(&format!("http://{}/cal/", server.local_addr().unwrap())).unwrap();
        let (sent_request, received_request) = mpsc::channel();
        thread::spawn(move || {
            let (mut conn, _) = server.accept().unwrap();
            conn.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
            let mut raw = Vec::new();
            let mut buf = [0; 4096];
            // Read the headers, then exactly the body the headers promise.
            loop {
                let n = conn.read(&mut buf).unwrap_or(0);
                raw.extend_from_slice(&buf[..n]);
                if n == 0 || content_received(&raw) {
                    break;
                }
            }
            let _ = sent_request.send(String::from_utf8_lossy(&raw).into_owned());
            let body = format!(
                "HTTP/1.1 {status}\r\nContent-Type: application/xml\r\nContent-Length: {}\r\n\
                 Connection: close\r\n\r\n{response_body}",
                response_body.len()
            );
            let _ = conn.write_all(body.as_bytes());
        });
        (url, received_request)
    }

    const CHANGES: &str = r#"<?xml version="1.0"?>
<d:multistatus xmlns:d="DAV:" xmlns:c="urn:ietf:params:xml:ns:caldav">
  <d:response><d:href>/cal/a.ics</d:href><d:propstat><d:prop>
   <d:getetag>"1"</d:getetag></d:prop>
   <d:status>HTTP/1.1 200 OK</d:status></d:propstat></d:response>
  <d:response><d:href>/cal/gone.ics</d:href>
   <d:status>HTTP/1.1 404 Not Found</d:status></d:response>
  <d:sync-token>tok2</d:sync-token>
</d:multistatus>"#;

    #[test]
    fn sync_collection_sends_the_stored_token_and_reports_changed_deleted_and_the_new_token() {
        let (url, request) = serve_once(CHANGES, "207 Multi-Status");
        let login = Login {
            username: "me",
            password: "secret",
        };
        let (_, report) = sync_collection(&client(), &url, Some(&login), Some("tok1")).unwrap();
        let sent = request
            .recv_timeout(std::time::Duration::from_secs(5))
            .unwrap();
        assert!(sent.contains("sync-collection"), "{sent}");
        assert!(sent.contains("tok1"), "{sent}");
        // The REPORT asks for ETags only, which every server answers. A
        // calendar-query would need a nested VEVENT comp-filter on SOGo.
        assert!(sent.contains("getetag"), "{sent}");
        assert_eq!(report.token, "tok2");
        assert_eq!(
            report.changes,
            [
                SyncChange::Changed {
                    href: "/cal/a.ics".into(),
                    etag: Some("\"1\"".into()),
                },
                SyncChange::Deleted {
                    href: "/cal/gone.ics".into(),
                },
            ]
        );
    }

    #[test]
    fn sync_collection_without_a_token_lists_everything_for_the_first_sync() {
        let (url, request) = serve_once(CHANGES, "207 Multi-Status");
        let login = Login {
            username: "me",
            password: "secret",
        };
        let (_, report) = sync_collection(&client(), &url, Some(&login), None).unwrap();
        let sent = request
            .recv_timeout(std::time::Duration::from_secs(5))
            .unwrap();
        assert!(sent.contains("sync-collection"), "{sent}");
        // RFC 6578 wants the element even when it is empty; a missing one
        // can read as no sync-collection support and lose the resume token.
        assert!(sent.contains("<d:sync-token/>"), "{sent}");
        assert_eq!(report.token, "tok2");
        assert_eq!(report.changes.len(), 2);
    }

    #[test]
    fn a_rejected_sync_token_is_a_resync_not_a_failure() {
        let (url, _) = serve_once("", "403 Forbidden");
        let login = Login {
            username: "me",
            password: "secret",
        };
        assert!(matches!(
            sync_collection(&client(), &url, Some(&login), Some("stale")),
            Err(DavError::StaleSyncToken)
        ));
    }

    #[test]
    fn privileges_granting_every_write_mean_writable_and_anything_less_read_only() {
        let granting = |privilege: &str| {
            format!(
                r#"<?xml version="1.0"?>
<d:multistatus xmlns:d="DAV:" xmlns:c="urn:ietf:params:xml:ns:caldav">
 <d:response><d:href>/cal/me/shared/</d:href><d:propstat><d:prop>
  <d:resourcetype><d:collection/><c:calendar/></d:resourcetype>
  <d:current-user-privilege-set>
   <d:privilege><d:read/></d:privilege>{privilege}
  </d:current-user-privilege-set>
 </d:prop><d:status>HTTP/1.1 200 OK</d:status></d:propstat></d:response>
</d:multistatus>"#
            )
        };
        for writable in [
            "<d:privilege><d:write/></d:privilege>",
            "<d:privilege><d:all/></d:privilege>",
            "<d:privilege><d:write-content/></d:privilege>\
             <d:privilege><d:bind/></d:privilege><d:privilege><d:unbind/></d:privilege>",
        ] {
            let found = event_calendars(&granting(writable)).unwrap();
            assert!(!found[0].read_only, "{writable}");
        }
        for read_only in [
            "<d:privilege><c:read-free-busy/></d:privilege>",
            // Changing but not creating or deleting (SOGo can grant this).
            "<d:privilege><d:write-content/></d:privilege>",
            "<d:privilege><d:write-content/></d:privilege><d:privilege><d:bind/></d:privilege>",
            "<d:privilege><d:bind/></d:privilege><d:privilege><d:unbind/></d:privilege>",
        ] {
            let found = event_calendars(&granting(read_only)).unwrap();
            assert!(found[0].read_only, "{read_only}");
        }
    }

    #[test]
    fn missing_or_unreported_privileges_mean_writable() {
        let body = r#"<?xml version="1.0"?>
<d:multistatus xmlns:d="DAV:" xmlns:c="urn:ietf:params:xml:ns:caldav">
 <d:response><d:href>/cal/me/work/</d:href>
  <d:propstat><d:prop><d:resourcetype><d:collection/><c:calendar/></d:resourcetype></d:prop>
  <d:status>HTTP/1.1 200 OK</d:status></d:propstat>
  <d:propstat><d:prop><d:current-user-privilege-set/></d:prop>
  <d:status>HTTP/1.1 404 Not Found</d:status></d:propstat></d:response>
 <d:response><d:href>/cal/me/home/</d:href>
  <d:propstat><d:prop><d:resourcetype><d:collection/><c:calendar/></d:resourcetype></d:prop>
  <d:status>HTTP/1.1 200 OK</d:status></d:propstat></d:response>
</d:multistatus>"#;
        let found = event_calendars(body).unwrap();
        assert_eq!(found.len(), 2);
        assert!(found.iter().all(|calendar| !calendar.read_only));
    }

    #[test]
    fn the_privileges_alone_tell_a_read_only_calendar() {
        let body = r#"<?xml version="1.0"?>
<d:multistatus xmlns:d="DAV:" xmlns:cs="http://calendarserver.org/ns/">
  <d:response><d:href>/cal/</d:href><d:propstat><d:prop>
   <d:current-user-privilege-set><d:privilege><d:read/></d:privilege></d:current-user-privilege-set>
  </d:prop><d:status>HTTP/1.1 200 OK</d:status></d:propstat></d:response>
</d:multistatus>"#;
        let (url, request) = serve_once(body, "207 Multi-Status");
        let login = Login {
            username: "me",
            password: "secret",
        };
        assert!(calendar_read_only(&client(), &url, Some(&login)).unwrap());
        let sent = request
            .recv_timeout(std::time::Duration::from_secs(5))
            .unwrap();
        assert!(sent.contains("current-user-privilege-set"), "{sent}");
        assert!(!sent.contains("getctag"), "{sent}");
    }

    #[test]
    fn a_privilege_reply_with_broken_xml_is_an_error() {
        assert!(matches!(
            read_only_answer("<d:multistatus xmlns:d=\"DAV:\"><d:response>"),
            Err(DavError::Unexpected(_))
        ));
    }

    #[test]
    fn ctag_reads_the_calendarserver_ctag_and_absent_means_unsupported() {
        let body = r#"<?xml version="1.0"?>
<d:multistatus xmlns:d="DAV:" xmlns:cs="http://calendarserver.org/ns/">
  <d:response><d:href>/cal/</d:href><d:propstat><d:prop>
   <cs:getctag>"v1"</cs:getctag></d:prop>
   <d:status>HTTP/1.1 200 OK</d:status></d:propstat></d:response>
</d:multistatus>"#;
        let (url, request) = serve_once(body, "207 Multi-Status");
        let login = Login {
            username: "me",
            password: "secret",
        };
        assert_eq!(
            calendar_ctag(&client(), &url, Some(&login)).unwrap(),
            Some("\"v1\"".to_owned())
        );
        let sent = request
            .recv_timeout(std::time::Duration::from_secs(5))
            .unwrap();
        assert!(sent.contains("getctag"), "{sent}");

        let missing = body.replace("<cs:getctag>\"v1\"</cs:getctag>", "");
        let (url, _) = serve_once(Box::leak(missing.into_boxed_str()), "207 Multi-Status");
        assert_eq!(calendar_ctag(&client(), &url, Some(&login)).unwrap(), None);
    }

    #[test]
    fn collection_reads_map_404_to_not_found() {
        let login = Login {
            username: "me",
            password: "secret",
        };
        let (url, _) = serve_once("", "404 Not Found");
        assert!(matches!(
            calendar_read_only(&client(), &url, Some(&login)),
            Err(DavError::NotFound)
        ));
        let (url, _) = serve_once("", "404 Not Found");
        assert!(matches!(
            sync_collection(&client(), &url, Some(&login), None),
            Err(DavError::NotFound)
        ));
        let (url, _) = serve_once("", "404 Not Found");
        assert!(matches!(
            etags(&client(), &url, Some(&login)),
            Err(DavError::NotFound)
        ));
    }

    #[test]
    fn an_etag_listing_skips_the_calendar_itself() {
        let body = r#"<?xml version="1.0"?>
<d:multistatus xmlns:d="DAV:">
  <d:response><d:href>/cal/</d:href><d:propstat><d:prop>
   <d:resourcetype><d:collection/></d:resourcetype></d:prop>
   <d:status>HTTP/1.1 200 OK</d:status></d:propstat></d:response>
  <d:response><d:href>/cal/a.ics</d:href><d:propstat><d:prop>
   <d:getetag>"1"</d:getetag></d:prop>
   <d:status>HTTP/1.1 200 OK</d:status></d:propstat></d:response>
</d:multistatus>"#;
        let (url, _) = serve_once(Box::leak(body.into()), "207 Multi-Status");
        let login = Login {
            username: "me",
            password: "secret",
        };
        assert_eq!(
            etags(&client(), &url, Some(&login)).unwrap().1,
            [("/cal/a.ics".to_owned(), Some("\"1\"".to_owned()))]
        );
    }

    /// Serves each canned response in order, then sends every raw request it
    /// saw. For calls that make more than one request, like PUT-then-GET.
    type Canned = (
        &'static str,
        &'static str,
        Vec<(&'static str, &'static str)>,
    );

    fn serve_queue(
        responses: Vec<Canned>,
        requests: usize,
    ) -> (Url, std::sync::mpsc::Receiver<Vec<String>>) {
        use std::{
            io::{Read, Write},
            net::TcpListener,
            sync::mpsc,
            thread,
            time::Duration,
        };

        let server = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = Url::parse(&format!(
            "http://{}/cal/a.ics",
            server.local_addr().unwrap()
        ))
        .unwrap();
        let (sent_requests, received_requests) = mpsc::channel();
        thread::spawn(move || {
            let mut seen = Vec::new();
            for (status, response_body, headers) in responses {
                let (mut conn, _) = server.accept().unwrap();
                conn.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
                let mut raw = Vec::new();
                let mut buf = [0; 4096];
                // Read the headers, then exactly the body the headers
                // promise: one read can end mid-header on loopback too.
                loop {
                    let n = conn.read(&mut buf).unwrap_or(0);
                    raw.extend_from_slice(&buf[..n]);
                    if n == 0 || content_received(&raw) {
                        break;
                    }
                }
                seen.push(String::from_utf8_lossy(&raw).into_owned());
                let mut head = format!(
                    "HTTP/1.1 {status}\r\nContent-Length: {}\r\n",
                    response_body.len()
                );
                for (name, value) in headers {
                    head.push_str(&format!("{name}: {value}\r\n"));
                }
                head.push_str("Connection: close\r\n\r\n");
                let _ = conn.write_all(head.as_bytes());
                let _ = conn.write_all(response_body.as_bytes());
            }
            let _ = sent_requests.send(seen);
        });
        assert!(requests > 0);
        (url, received_requests)
    }

    const EVENT: &[u8] = b"BEGIN:VCALENDAR\r\nVERSION:2.0\r\nBEGIN:VEVENT\r\nUID:a\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n";

    #[test]
    fn a_303_after_a_put_is_followed_with_a_plain_get() {
        // A 303 names a receipt or status resource, not the mutation's
        // target: the follow-up must not resend the PUT, its body or its
        // preconditions there.
        let (url, requests) = serve_queue(
            vec![
                ("303 See Other", "", vec![("Location", "/cal/receipt")]),
                ("200 OK", "stored", vec![("ETag", "\"2\"")]),
                ("200 OK", "stored", vec![("ETag", "\"2\"")]),
            ],
            3,
        );
        let login = Login {
            username: "me",
            password: "secret",
        };
        let fetched = put_then_get(&client(), &url, &login, EVENT, Some("\"1\"")).unwrap();
        assert_eq!(fetched.raw, b"stored");
        let seen = requests
            .recv_timeout(std::time::Duration::from_secs(5))
            .unwrap();
        assert_eq!(seen.len(), 3);
        assert!(seen[0].starts_with("PUT /cal/a.ics"), "{}", seen[0]);
        // The redirect follow-up GETs the receipt, and the readback GETs
        // the resource itself: neither resends the PUT, its body or its
        // preconditions, and the stored copy never comes from the receipt.
        assert!(seen[1].starts_with("GET /cal/receipt"), "{}", seen[1]);
        assert!(seen[2].starts_with("GET /cal/a.ics"), "{}", seen[2]);
        assert!(
            seen[1..]
                .iter()
                .all(|request| !request.contains("if-match"))
        );
    }

    #[test]
    fn a_put_reads_back_from_the_url_that_accepted_it() {
        // A PUT redirected to a canonical URL must GET there, not from the
        // original URL, which may no longer serve the resource at all.
        let (url, requests) = serve_queue(
            vec![
                (
                    "301 Moved Permanently",
                    "",
                    vec![("Location", "/cal/canon.ics")],
                ),
                ("204 No Content", "", vec![]),
                ("200 OK", "server copy", vec![("ETag", "\"2\"")]),
            ],
            3,
        );
        let login = Login {
            username: "me",
            password: "secret",
        };
        let fetched = put_then_get(&client(), &url, &login, EVENT, Some("\"1\"")).unwrap();
        assert_eq!(fetched.raw, b"server copy");
        let seen = requests
            .recv_timeout(std::time::Duration::from_secs(5))
            .unwrap();
        assert_eq!(seen.len(), 3);
        assert!(seen[0].starts_with("PUT /cal/a.ics"), "{}", seen[0]);
        assert!(seen[1].starts_with("PUT /cal/canon.ics"), "{}", seen[1]);
        assert!(seen[2].starts_with("GET /cal/canon.ics"), "{}", seen[2]);
    }

    #[test]
    fn a_receipt_redirect_chain_never_moves_the_resource() {
        // 303 to a receipt that itself redirects: the readback still targets
        // the resource, never the end of the receipt chain.
        let (url, requests) = serve_queue(
            vec![
                ("303 See Other", "", vec![("Location", "/cal/receipt")]),
                (
                    "301 Moved Permanently",
                    "",
                    vec![("Location", "/cal/receipt/final")],
                ),
                ("200 OK", "receipt", vec![]),
                ("200 OK", "stored", vec![("ETag", "\"2\"")]),
            ],
            4,
        );
        let login = Login {
            username: "me",
            password: "secret",
        };
        let fetched = put_then_get(&client(), &url, &login, EVENT, Some("\"1\"")).unwrap();
        assert_eq!(fetched.raw, b"stored");
        let seen = requests
            .recv_timeout(std::time::Duration::from_secs(5))
            .unwrap();
        assert_eq!(seen.len(), 4);
        assert!(seen[0].starts_with("PUT /cal/a.ics"), "{}", seen[0]);
        assert!(seen[1].starts_with("GET /cal/receipt"), "{}", seen[1]);
        assert!(seen[2].starts_with("GET /cal/receipt/final"), "{}", seen[2]);
        assert!(seen[3].starts_with("GET /cal/a.ics"), "{}", seen[3]);
    }

    #[test]
    fn a_missing_receipt_still_reads_back_from_the_resource() {
        // The receipt is its own resource: its 404 says nothing about the
        // stored copy, so the readback decides.
        let (url, requests) = serve_queue(
            vec![
                ("303 See Other", "", vec![("Location", "/cal/receipt")]),
                ("404 Not Found", "", vec![]),
                ("200 OK", "stored", vec![("ETag", "\"2\"")]),
            ],
            3,
        );
        let login = Login {
            username: "me",
            password: "secret",
        };
        let fetched = put_then_get(&client(), &url, &login, EVENT, Some("\"1\"")).unwrap();
        assert_eq!(fetched.raw, b"stored");
        let seen = requests
            .recv_timeout(std::time::Duration::from_secs(5))
            .unwrap();
        assert_eq!(seen.len(), 3);
        assert!(seen[0].starts_with("PUT /cal/a.ics"), "{}", seen[0]);
        assert!(seen[1].starts_with("GET /cal/receipt"), "{}", seen[1]);
        assert!(seen[2].starts_with("GET /cal/a.ics"), "{}", seen[2]);
    }

    #[test]
    fn a_redirected_delete_receipt_keeps_the_effective_target() {
        // DELETE /cal/a.ics 301 -> /canonical.ics (method preserved),
        // DELETE there 303 -> receipt, receipt 409: Uncertain, and the
        // outcome's resource is the canonical target — not the receipt
        // URL, not the original href — for the caller's read-back.
        let (url, requests) = serve_queue(
            vec![
                (
                    "301 Moved Permanently",
                    "",
                    vec![("Location", "/cal/canonical.ics")],
                ),
                ("303 See Other", "", vec![("Location", "/cal/receipt")]),
                ("409 Conflict", "", vec![]),
            ],
            3,
        );
        let login = Login {
            username: "me",
            password: "secret",
        };
        let outcome = delete(&client(), &url, &login, Some("\"1\"")).unwrap();
        assert!(!outcome.confirmed);
        assert_eq!(
            outcome.resource.path(),
            "/cal/canonical.ics",
            "the effective target, not the receipt or the original href"
        );
        let seen = requests
            .recv_timeout(std::time::Duration::from_secs(5))
            .unwrap();
        assert_eq!(seen.len(), 3);
        assert!(
            seen[1].starts_with("DELETE /cal/canonical.ics"),
            "{}",
            seen[1]
        );
        assert!(seen[2].starts_with("GET /cal/receipt"), "{}", seen[2]);
    }

    #[test]
    fn a_receipt_conflict_after_delete_is_uncertain_not_rejected() {
        // DELETE answers 303, the receipt GET answers 409: the receipt
        // says nothing about the target, so the outcome is Uncertain —
        // never a permanent Rejected verdict on the Delete.
        let (url, requests) = serve_queue(
            vec![
                ("303 See Other", "", vec![("Location", "/cal/receipt")]),
                ("409 Conflict", "", vec![]),
            ],
            2,
        );
        let login = Login {
            username: "me",
            password: "secret",
        };
        let outcome = delete(&client(), &url, &login, Some("\"1\"")).unwrap();
        assert!(!outcome.confirmed);
        let seen = requests
            .recv_timeout(std::time::Duration::from_secs(5))
            .unwrap();
        assert_eq!(seen.len(), 2);
        assert!(seen[0].starts_with("DELETE "), "{}", seen[0]);
        assert!(seen[1].starts_with("GET /cal/receipt"), "{}", seen[1]);
    }

    #[test]
    fn a_put_sends_if_match_and_the_stored_copy_is_what_the_get_brings_back() {
        // SOGo answers 204 with an ETag yet rewrites the body, so the stored
        // copy always comes from the GET that follows, never from the PUT.
        let (url, requests) = serve_queue(
            vec![
                ("204 No Content", "", vec![("ETag", "\"1\"")]),
                ("200 OK", "rewritten by the server", vec![("ETag", "\"2\"")]),
            ],
            2,
        );
        let login = Login {
            username: "me",
            password: "secret",
        };
        let fetched = put_then_get(&client(), &url, &login, EVENT, Some("\"1\"")).unwrap();
        assert_eq!(fetched.raw, b"rewritten by the server");
        assert_eq!(fetched.etag.as_deref(), Some("\"2\""));
        let seen = requests
            .recv_timeout(std::time::Duration::from_secs(5))
            .unwrap();
        assert_eq!(seen.len(), 2);
        assert!(seen[0].starts_with("PUT "), "{}", seen[0]);
        assert!(seen[0].contains("if-match: \"1\""), "{}", seen[0]);
        assert!(seen[0].contains("text/calendar"), "{}", seen[0]);
        assert!(seen[1].starts_with("GET "), "{}", seen[1]);
        assert!(!seen[1].contains("if-match"), "{}", seen[1]);
    }

    #[test]
    fn a_put_without_an_etag_is_an_unconditional_overwrite() {
        let (url, requests) = serve_queue(
            vec![
                ("204 No Content", "", vec![]),
                ("200 OK", "server copy", vec![]),
            ],
            2,
        );
        let login = Login {
            username: "me",
            password: "secret",
        };
        let fetched = put_then_get(&client(), &url, &login, EVENT, None).unwrap();
        assert_eq!(fetched.raw, b"server copy");
        // Nextcloud drops the ETag whenever it rewrites the body: no ETag
        // anywhere is fine, the GET's copy is still what gets stored.
        assert_eq!(fetched.etag, None);
        let seen = requests
            .recv_timeout(std::time::Duration::from_secs(5))
            .unwrap();
        assert!(!seen[0].contains("if-match"), "{}", seen[0]);
    }

    #[test]
    fn a_stale_if_match_is_a_precondition_failure() {
        let (url, _) = serve_queue(vec![("412 Precondition Failed", "", vec![])], 1);
        let login = Login {
            username: "me",
            password: "secret",
        };
        assert!(matches!(
            put_then_get(&client(), &url, &login, EVENT, Some("\"stale\"")),
            Err(DavError::PreconditionFailed)
        ));
    }

    #[test]
    fn a_create_sends_if_none_match_and_a_collision_is_already_exists() {
        for status in ["412 Precondition Failed", "405 Method Not Allowed"] {
            // SOGo answers 405 where Nextcloud and Radicale answer 412.
            let (url, requests) = serve_queue(
                vec![
                    ("201 Created", "", vec![("ETag", "\"1\"")]),
                    ("200 OK", "server copy", vec![("ETag", "\"1\"")]),
                ],
                2,
            );
            let login = Login {
                username: "me",
                password: "secret",
            };
            let fetched = create_then_get(&client(), &url, &login, EVENT).unwrap();
            assert_eq!(fetched.etag.as_deref(), Some("\"1\""));
            let seen = requests
                .recv_timeout(std::time::Duration::from_secs(5))
                .unwrap();
            assert!(seen[0].contains("if-none-match: *"), "{}", seen[0]);

            let (url, _) = serve_queue(vec![(status, "", vec![])], 1);
            assert!(
                matches!(
                    create_then_get(&client(), &url, &login, EVENT),
                    Err(DavError::AlreadyExists)
                ),
                "{status}"
            );
        }
    }

    #[test]
    fn a_delete_sends_if_match_and_missing_is_not_found() {
        let (url, requests) = serve_queue(vec![("204 No Content", "", vec![])], 1);
        let login = Login {
            username: "me",
            password: "secret",
        };
        // SOGo ignores If-Match on DELETE; sending it is still correct, and
        // a 204 is a deletion either way.
        delete(&client(), &url, &login, Some("\"1\"")).unwrap();
        let seen = requests
            .recv_timeout(std::time::Duration::from_secs(5))
            .unwrap();
        assert!(seen[0].starts_with("DELETE "), "{}", seen[0]);
        assert!(seen[0].contains("if-match: \"1\""), "{}", seen[0]);

        let (url, _) = serve_queue(vec![("404 Not Found", "", vec![])], 1);
        assert!(matches!(
            delete(&client(), &url, &login, Some("\"1\"")),
            Err(DavError::NotFound)
        ));
    }

    #[test]
    fn a_forbidden_write_is_neither_a_conflict_nor_gone() {
        // A read-only Calendar answers 403, and so does the second delete of
        // a href Nextcloud's trashbin keeps. The replay decides.
        let (url, _) = serve_queue(vec![("403 Forbidden", "", vec![])], 1);
        let login = Login {
            username: "me",
            password: "secret",
        };
        assert!(matches!(
            put_then_get(&client(), &url, &login, EVENT, Some("\"1\"")),
            Err(DavError::Forbidden)
        ));
        let (url, _) = serve_queue(vec![("403 Forbidden", "", vec![])], 1);
        assert!(matches!(
            delete(&client(), &url, &login, Some("\"1\"")),
            Err(DavError::Forbidden)
        ));
    }

    #[test]
    fn a_wrong_login_fails_writes_as_unauthorized() {
        let (url, _) = serve_queue(vec![("401 Unauthorized", "", vec![])], 1);
        let login = Login {
            username: "me",
            password: "wrong",
        };
        assert!(matches!(
            put_then_get(&client(), &url, &login, EVENT, Some("\"1\"")),
            Err(DavError::Unauthorized)
        ));
        let (url, _) = serve_queue(vec![("401 Unauthorized", "", vec![])], 1);
        assert!(matches!(
            delete(&client(), &url, &login, Some("\"1\"")),
            Err(DavError::Unauthorized)
        ));
    }

    #[test]
    fn only_event_calendars_are_listed_and_unnamed_ones_take_their_path() {
        let body = r#"<?xml version="1.0"?>
<d:multistatus xmlns:d="DAV:" xmlns:c="urn:ietf:params:xml:ns:caldav">
 <d:response><d:href>/cal/me/</d:href><d:propstat><d:prop>
  <d:resourcetype><d:collection/></d:resourcetype></d:prop>
  <d:status>HTTP/1.1 200 OK</d:status></d:propstat></d:response>
 <d:response><d:href>/cal/me/work/</d:href><d:propstat><d:prop>
  <d:resourcetype><d:collection/><c:calendar/></d:resourcetype>
  <d:displayname>Work</d:displayname>
  <c:supported-calendar-component-set><c:comp name="VEVENT"/><c:comp name="VTODO"/></c:supported-calendar-component-set>
 </d:prop><d:status>HTTP/1.1 200 OK</d:status></d:propstat></d:response>
 <d:response><d:href>/cal/me/tasks/</d:href><d:propstat><d:prop>
  <d:resourcetype><d:collection/><c:calendar/></d:resourcetype>
  <d:displayname>Tasks</d:displayname>
  <c:supported-calendar-component-set><c:comp name="VTODO"/></c:supported-calendar-component-set>
 </d:prop><d:status>HTTP/1.1 200 OK</d:status></d:propstat></d:response>
 <d:response><d:href>/cal/me/home/</d:href>
  <d:propstat><d:prop><d:resourcetype><d:collection/><c:calendar/></d:resourcetype></d:prop>
  <d:status>HTTP/1.1 200 OK</d:status></d:propstat>
  <d:propstat><d:prop><d:displayname/><c:supported-calendar-component-set/></d:prop>
  <d:status>HTTP/1.1 404 Not Found</d:status></d:propstat></d:response>
</d:multistatus>"#;
        assert_eq!(
            event_calendars(body).unwrap(),
            [
                RemoteCalendar {
                    href: "/cal/me/work/".into(),
                    display_name: "Work".into(),
                    read_only: false,
                },
                RemoteCalendar {
                    href: "/cal/me/home/".into(),
                    display_name: "home".into(),
                    read_only: false,
                },
            ]
        );
    }

    #[test]
    fn a_calendar_discovery_response_without_a_successful_propstat_fails_the_listing() {
        let body = r#"<?xml version="1.0"?>
<d:multistatus xmlns:d="DAV:" xmlns:c="urn:ietf:params:xml:ns:caldav">
 <d:response><d:href>/cal/me/work/</d:href><d:propstat><d:prop>
  <d:resourcetype><d:collection/><c:calendar/></d:resourcetype>
 </d:prop><d:status>HTTP/1.1 500 Internal Server Error</d:status></d:propstat></d:response>
</d:multistatus>"#;
        assert!(matches!(
            event_calendars(body),
            Err(DavError::Unexpected(_))
        ));
    }

    #[test]
    fn a_principal_on_another_server_is_not_followed() {
        let base = Url::parse("https://dav.example.org/").unwrap();
        assert!(join(&base, "/principals/me/").is_ok());
        assert!(join(&base, "https://evil.example/principals/me/").is_err());
    }

    #[test]
    fn a_login_is_never_redirected_to_another_server() {
        use std::{
            io::{Read, Write},
            net::TcpListener,
            thread,
        };

        let elsewhere = TcpListener::bind("127.0.0.1:0").unwrap();
        let elsewhere_url = format!("http://{}/dav/", elsewhere.local_addr().unwrap());
        elsewhere.set_nonblocking(true).unwrap();
        let first = TcpListener::bind("127.0.0.1:0").unwrap();
        let first_url = Url::parse(&format!("http://{}/", first.local_addr().unwrap())).unwrap();
        thread::spawn(move || {
            let (mut conn, _) = first.accept().unwrap();
            let mut request = [0; 4096];
            let _ = conn.read(&mut request);
            let response = format!(
                "HTTP/1.1 301 Moved Permanently\r\nLocation: {elsewhere_url}\r\n\
                 Content-Length: 0\r\nConnection: close\r\n\r\n"
            );
            conn.write_all(response.as_bytes()).unwrap();
        });

        let login = Login {
            username: "me",
            password: "secret",
        };
        let result = calendars(&client(), &first_url, &login);

        assert!(
            matches!(result, Err(DavError::BadRedirect(_))),
            "{result:?}"
        );
        assert!(
            elsewhere.accept().is_err(),
            "the other server was contacted"
        );
    }

    #[test]
    fn calendars_from_every_home_are_listed_once() {
        use std::{
            io::{Read, Write},
            net::TcpListener,
            thread,
        };

        fn calendar(href: &str, name: &str) -> String {
            format!(
                "<d:response><d:href>{href}</d:href><d:propstat><d:prop><d:resourcetype>\
                 <d:collection/><c:calendar/></d:resourcetype><d:displayname>{name}</d:displayname>\
                 </d:prop><d:status>HTTP/1.1 200 OK</d:status></d:propstat></d:response>"
            )
        }
        // A principal with a personal and a team home; the team home also
        // lists the personal calendar, as a full URL, which must appear once.
        let server = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = Url::parse(&format!("http://{}/", server.local_addr().unwrap())).unwrap();
        let absolute_work = url.join("/me/work/").unwrap().to_string();
        thread::spawn(move || {
            for conn in server.incoming() {
                let mut conn = conn.unwrap();
                let mut request = [0; 8192];
                let n = conn.read(&mut request).unwrap_or(0);
                let request = String::from_utf8_lossy(&request[..n]);
                let path = request.split_whitespace().nth(1).unwrap_or("/");
                let props = match path {
                    "/" => "<d:response><d:href>/</d:href><d:propstat><d:prop><d:current-user-principal>\
                            <d:href>/p/</d:href></d:current-user-principal></d:prop>\
                            <d:status>HTTP/1.1 200 OK</d:status></d:propstat></d:response>"
                        .to_owned(),
                    "/p/" => "<d:response><d:href>/p/</d:href><d:propstat><d:prop><c:calendar-home-set>\
                              <d:href>/me/</d:href><d:href>/team/</d:href></c:calendar-home-set>\
                              <c:calendar-user-address-set>\
                              <d:href>mailto:me@example.org</d:href>\
                              <d:href>mailto:</d:href>\
                              <d:href>/p/</d:href></c:calendar-user-address-set>\
                              <c:schedule-inbox-URL><d:href>/p/inbox/</d:href></c:schedule-inbox-URL>\
                              <c:schedule-outbox-URL><d:href>/p/outbox/</d:href></c:schedule-outbox-URL>\
                              </d:prop>\
                              <d:status>HTTP/1.1 200 OK</d:status></d:propstat></d:response>"
                        .to_owned(),
                    "/me/" => calendar("/me/work/", "Work"),
                    "/team/" => calendar("/team/ops/", "Ops") + &calendar(&absolute_work, "Work"),
                    _ => String::new(),
                };
                let body = format!(
                    "<?xml version=\"1.0\"?><d:multistatus xmlns:d=\"DAV:\" \
                     xmlns:c=\"urn:ietf:params:xml:ns:caldav\">{props}</d:multistatus>"
                );
                let response = format!(
                    "HTTP/1.1 207 Multi-Status\r\nContent-Type: application/xml\r\n\
                     Content-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = conn.write_all(response.as_bytes());
            }
        });

        let login = Login {
            username: "me",
            password: "secret",
        };
        let found = calendars(&client(), &url, &login).unwrap();
        let names: Vec<_> = found
            .calendars
            .into_iter()
            .map(|cal| cal.display_name)
            .collect();
        assert_eq!(names, ["Work", "Ops"]);
        assert_eq!(
            found.user_addresses.unwrap(),
            ["mailto:me@example.org"],
            "only the principal's non-empty mailto addresses are read"
        );
        assert!(
            found.scheduling_available,
            "a principal with an inbox and an outbox can schedule"
        );
        assert_eq!(
            found.outbox_url.as_deref(),
            Some(url.join("/p/outbox/").unwrap().as_str()),
            "the outbox is kept, resolved against the principal"
        );
    }

    #[test]
    fn an_unusable_outbox_is_no_outbox_not_a_discovery_failure() {
        let principal = Url::parse("https://dav.example.org/p/").unwrap();
        let body = |href: &str| {
            format!(
                "<?xml version=\"1.0\"?><d:multistatus xmlns:d=\"DAV:\" \
                 xmlns:c=\"urn:ietf:params:xml:ns:caldav\"><d:response><d:propstat><d:prop>\
                 <c:schedule-outbox-URL><d:href>{href}</d:href></c:schedule-outbox-URL>\
                 </d:prop></d:propstat></d:response></d:multistatus>"
            )
        };
        assert_eq!(
            outbox_in(&principal, &body("/p/outbox/")).unwrap(),
            Some("https://dav.example.org/p/outbox/".into())
        );
        // Another origin is refused as metadata: the calendars still list.
        assert_eq!(
            outbox_in(&principal, &body("https://evil.example.net/outbox/")).unwrap(),
            None
        );
    }
}
