// Copyright 2026 hrzlgnm
// SPDX-License-Identifier: MIT

//! The DAV adapter over the HTTP fake: multistatus bodies, ETags and
//! sync-collection reports, so a test says what the server means instead
//! of hand-writing XML.

/// Wraps `responses` in a multistatus body.
pub fn multistatus(responses: &str) -> String {
    format!(
        "<?xml version=\"1.0\"?>\n<d:multistatus xmlns:d=\"DAV:\" xmlns:cs=\"http://calendarserver.org/ns/\" xmlns:c=\"urn:ietf:params:xml:ns:caldav\">\n{responses}</d:multistatus>"
    )
}

/// One `<d:response>` for `href` holding `inner`.
pub fn response(href: &str, inner: &str) -> String {
    format!(
        "<d:response><d:href>{}</d:href>{inner}</d:response>\n",
        xml_text(href)
    )
}

/// A `<d:propstat>` answering `status` with the properties in `props`.
pub fn propstat(props: &str, status: &str) -> String {
    format!(
        "<d:propstat><d:prop>{props}</d:prop><d:status>HTTP/1.1 {status}</d:status></d:propstat>"
    )
}

/// A `<d:getetag>` property, quoted as servers send it.
pub fn etag(value: &str) -> String {
    format!("<d:getetag>\"{}\"</d:getetag>", xml_text(value))
}

/// A calendar-data property carrying `ics`, escaped as XML text.
pub fn calendar_data(ics: &str) -> String {
    format!("<c:calendar-data>{}</c:calendar-data>", xml_text(ics))
}

/// Escapes text for an XML text node.
fn xml_text(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

/// A collection response with a display name and a CTag.
pub fn collection(href: &str, name: &str, ctag: &str) -> String {
    response(
        href,
        &propstat(
            &format!(
                "<d:resourcetype><d:collection/></d:resourcetype><d:displayname>{}</d:displayname><cs:getctag>\"{}\"</cs:getctag>",
                xml_text(name),
                xml_text(ctag)
            ),
            "200 OK",
        ),
    )
}

/// A resource response with its ETag.
pub fn resource(href: &str, etag_value: &str) -> String {
    response(href, &propstat(&etag(etag_value), "200 OK"))
}

/// A sync-collection report: `changed` resources with their ETags, the
/// `deleted` ones as bare 404 responses, and the next sync token.
pub fn sync_report(token: &str, changed: &[(&str, &str)], deleted: &[&str]) -> String {
    let mut responses = String::new();
    for (href, etag_value) in changed {
        responses.push_str(&resource(href, etag_value));
    }
    for href in deleted {
        responses.push_str(&response(
            href,
            "<d:status>HTTP/1.1 404 Not Found</d:status>",
        ));
    }
    responses.push_str(&format!("<d:sync-token>{}</d:sync-token>", xml_text(token)));
    multistatus(&responses)
}
