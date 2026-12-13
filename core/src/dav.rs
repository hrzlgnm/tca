// Copyright 2026 hrzlgnm
// SPDX-License-Identifier: MIT

//! The CalDAV calls account setup needs (RFC 4791, RFC 5397, RFC 6764):
//! PROPFIND with redirects followed by hand, so every hop passes the same
//! TLS rule as the URL typed in.

use std::{fmt, time::Duration};

use reqwest::{
    Method, StatusCode,
    blocking::{Client, Response},
    header::{CONTENT_TYPE, LOCATION},
};
use url::Url;

use crate::account::checked_url;

const DAV: &str = "DAV:";
const CALDAV: &str = "urn:ietf:params:xml:ns:caldav";
const MAX_REDIRECTS: usize = 5;

/// An HTTP client for one server: strict TLS, no automatic redirects.
pub(crate) fn client() -> Client {
    Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .connect_timeout(Duration::from_secs(10))
        .timeout(Duration::from_secs(30))
        .build()
        .expect("the TLS backend initialises")
}

pub(crate) struct Login<'a> {
    pub username: &'a str,
    pub password: &'a str,
}

#[derive(Debug)]
pub(crate) enum DavError {
    /// The server refused the login (401).
    Unauthorized,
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
fn propfind(
    client: &Client,
    url: &Url,
    depth: u8,
    body: &'static str,
    login: Option<&Login<'_>>,
) -> Result<(Url, Response), DavError> {
    let mut url = url.clone();
    for _ in 0..=MAX_REDIRECTS {
        let mut request = client
            .request(
                Method::from_bytes(b"PROPFIND").expect("a valid method"),
                url.clone(),
            )
            .header("Depth", depth.to_string())
            .header(CONTENT_TYPE, "application/xml; charset=utf-8")
            .body(body);
        if let Some(login) = login {
            request = request.basic_auth(login.username, Some(login.password));
        }
        let response = request.send()?;
        if !response.status().is_redirection() {
            return Ok((url, response));
        }
        let location = response
            .headers()
            .get(LOCATION)
            .and_then(|value| value.to_str().ok())
            .ok_or_else(|| DavError::BadRedirect("nowhere".into()))?;
        let next = url
            .join(location)
            .map_err(|_| DavError::BadRedirect(location.to_owned()))?;
        // Never downgrade, and never leave this machine over plain http.
        if url.scheme() == "https" && next.scheme() != "https" {
            return Err(DavError::BadRedirect(next.to_string()));
        }
        // The password goes only to the origin it was typed in for.
        if login.is_some() && next.origin() != url.origin() {
            return Err(DavError::BadRedirect(next.to_string()));
        }
        url = checked_url(next.as_str()).map_err(|_| DavError::BadRedirect(next.to_string()))?;
    }
    Err(DavError::Unexpected("too many redirects".into()))
}

const PRINCIPAL: &str = r#"<?xml version="1.0" encoding="utf-8"?>
<d:propfind xmlns:d="DAV:"><d:prop><d:current-user-principal/></d:prop></d:propfind>"#;

const HOME_SET: &str = r#"<?xml version="1.0" encoding="utf-8"?>
<d:propfind xmlns:d="DAV:" xmlns:c="urn:ietf:params:xml:ns:caldav"><d:prop><c:calendar-home-set/></d:prop></d:propfind>"#;

const CALENDARS: &str = r#"<?xml version="1.0" encoding="utf-8"?>
<d:propfind xmlns:d="DAV:" xmlns:c="urn:ietf:params:xml:ns:caldav"><d:prop><d:resourcetype/><d:displayname/><c:supported-calendar-component-set/></d:prop></d:propfind>"#;

/// Checks, without a login, that a WebDAV server answers at `url`; returns
/// the URL it answered at once redirects were followed.
pub(crate) fn probe(client: &Client, url: &Url) -> Result<Url, DavError> {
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
}

/// Logs in at `url` and lists the Account's Event Calendars:
/// current-user-principal → calendar-home-set → its calendar collections.
pub(crate) fn calendars(
    client: &Client,
    url: &Url,
    login: &Login<'_>,
) -> Result<Vec<RemoteCalendar>, DavError> {
    let (url, body) = multistatus(client, url, 0, PRINCIPAL, login)?;
    let principal = href_in(&body, DAV, "current-user-principal")?
        .map(|href| join(&url, &href))
        .transpose()?
        .unwrap_or(url);
    let (principal, body) = multistatus(client, &principal, 0, HOME_SET, login)?;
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
    Ok(found)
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
        .map_err(|err| DavError::Unexpected(format!("the server sent broken XML: {err}")))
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

/// Calendar collections that take VEVENTs (or don't say what they take).
fn event_calendars(body: &str) -> Result<Vec<RemoteCalendar>, DavError> {
    let doc = parse(body)?;
    let found = doc
        .descendants()
        .filter(|node| node.has_tag_name((DAV, "response")))
        .filter_map(|response| {
            let href = child(response, (DAV, "href"))?.text()?.trim().to_owned();
            let props: Vec<_> = response
                .descendants()
                .filter(|node| node.has_tag_name((DAV, "propstat")))
                .filter(|propstat| {
                    child(*propstat, (DAV, "status"))
                        .and_then(|status| status.text())
                        .is_some_and(|status| status.contains(" 200"))
                })
                .filter_map(|propstat| child(propstat, (DAV, "prop")))
                .collect();
            let has = |name: (&str, &str)| props.iter().find_map(|prop| child(*prop, name));
            let is_calendar = has((DAV, "resourcetype"))
                .is_some_and(|kind| child(kind, (CALDAV, "calendar")).is_some());
            let takes_events =
                has((CALDAV, "supported-calendar-component-set")).is_none_or(|set| {
                    set.children().any(|comp| {
                        comp.has_tag_name((CALDAV, "comp"))
                            && comp.attribute("name") == Some("VEVENT")
                    })
                });
            (is_calendar && takes_events).then(|| {
                let display_name = has((DAV, "displayname"))
                    .and_then(|name| name.text())
                    .map(str::trim)
                    .filter(|name| !name.is_empty())
                    .map_or_else(|| last_segment(&href), str::to_owned);
                RemoteCalendar { href, display_name }
            })
        })
        .collect();
    Ok(found)
}

fn child<'a, 'input>(
    node: roxmltree::Node<'a, 'input>,
    name: (&str, &str),
) -> Option<roxmltree::Node<'a, 'input>> {
    node.children().find(|child| child.has_tag_name(name))
}

fn last_segment(href: &str) -> String {
    href.trim_end_matches('/')
        .rsplit('/')
        .next()
        .unwrap_or(href)
        .to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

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
                    display_name: "Work".into()
                },
                RemoteCalendar {
                    href: "/cal/me/home/".into(),
                    display_name: "home".into()
                },
            ]
        );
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
                              <d:href>/me/</d:href><d:href>/team/</d:href></c:calendar-home-set></d:prop>\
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
        let names: Vec<_> = calendars(&client(), &url, &login)
            .unwrap()
            .into_iter()
            .map(|cal| cal.display_name)
            .collect();
        assert_eq!(names, ["Work", "Ops"]);
    }
}
