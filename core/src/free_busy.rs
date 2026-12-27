// Copyright 2026 hrzlgnm
// SPDX-License-Identifier: MIT

//! Finding a time when the attendees are free (issue #574): a `VFREEBUSY`
//! query over CalDAV scheduling (RFC 6638 §5) plus the user's own Events.
//!
//! The server's answer is untrusted input: periods are clipped to the asked
//! range, merged and capped, and anything unreadable is "unknown", never
//! free. Nothing is stored: other people's busy times go stale at once, so
//! they live only as long as the answer.
//!
//! The answer is read narrowly by hand rather than through the Event seam: a
//! VFREEBUSY reply is not an Event resource, and its body is another server's
//! untrusted text, XML or iCalendar.

use std::{ops::Range, sync::Mutex};

use jiff::{Timestamp, tz::TimeZone};
use url::Url;

use crate::{
    account::account_addresses,
    api::ApiError,
    attendees::{AttendeeInput, same_address},
    contract::{AttendeeAvailability, BusyPeriod, CalendarRangeQuery, FreeBusyView},
    dav::{self, DavError, Login as DavLogin},
    http,
    ical::EventTransparency,
    mutex::lock,
    store::{CalendarId, Store, StoredAccount},
};

/// The CalDAV XML namespace.
const CALDAV: &str = "urn:ietf:params:xml:ns:caldav";

/// The longest range one query may span, in seconds: the server is asked
/// about no more, so a wild range can't turn into a wild answer.
const MAX_RANGE_SECS: i64 = 31 * 24 * 60 * 60;

/// How many busy periods one attendee may show: an answer longer than this
/// is capped, and said to be.
const MAX_PERIODS: usize = 200;

/// A login for the schedule outbox.
pub struct Login {
    pub username: String,
    pub password: String,
}

/// Asks the Account's server when the attendees are free, and adds the
/// user's own busy time from the Events tca has.
///
/// `from`/`to` are wall clock in `display_zone` (`YYYY-MM-DDTHH:MM`). The
/// server's answer, the login or the outbox may be missing: the view then
/// says why, and every attendee is unknown rather than free. Only a bad
/// range is an error.
#[allow(clippy::too_many_arguments)]
pub fn query(
    store: &Mutex<Store>,
    login: Option<&Login>,
    calendar: CalendarId,
    attendees: &[AttendeeInput],
    from: &str,
    to: &str,
    display_zone: &str,
    exclude: Option<&crate::contract::OccurrenceId>,
) -> Result<FreeBusyView, ApiError> {
    let display = crate::api::display_zone(display_zone)?;
    let instant = |text: &str| {
        text.parse::<jiff::civil::DateTime>()
            .map_err(|_| ApiError::validation(format!("{text:?} is not a YYYY-MM-DDTHH:MM time")))
            .and_then(|at| {
                at.to_zoned_datetime(display.clone())
                    .map_err(|err| ApiError::validation(err.to_string()))
            })
            .map(|at| at.timestamp())
    };
    let from_at = instant(from)?;
    let to_at = instant(to)?;
    if to_at <= from_at {
        return Err(ApiError::validation("the range ends before it starts"));
    }
    if to_at.as_second() - from_at.as_second() > MAX_RANGE_SECS {
        return Err(ApiError::validation(
            "a free/busy range spans at most 31 days",
        ));
    }
    let (outbox, organizer, own, base_url) = {
        let store = lock(store);
        let calendar = store
            .calendar(calendar)?
            .ok_or_else(|| ApiError::not_found("that Calendar no longer exists"))?;
        let account = match calendar.account {
            Some(id) => store
                .accounts()?
                .into_iter()
                .find(|account| account.id == id),
            None => None,
        };
        let organizer = account.as_ref().and_then(organizer_address);
        let outbox = account
            .as_ref()
            .and_then(|account| account.outbox_url.clone());
        let base_url = account
            .as_ref()
            .map(|account| account.account.base_url.clone());
        let own = own_busy(&store, from_at..to_at, &display, display_zone, exclude)?;
        (outbox, organizer, own, base_url)
    };

    let people = asked(attendees);
    let mut view = FreeBusyView {
        // The own row is local, trusted data: never silently capped.
        own: periods_view(&own, from_at.as_second()..to_at.as_second(), &display, None).0,
        attendees: vec![],
        from: from.to_owned(),
        to: to.to_owned(),
        unavailable: None,
    };
    if people.is_empty() {
        return Ok(view);
    }
    // Why the server can't be asked, if it can't.
    let reason = if outbox.is_none() {
        Some("this Account's server can't schedule, so it can't tell when others are free")
    } else if organizer.is_none() {
        Some("tca doesn't know your address in this Account, so it can't ask the server")
    } else if login.is_none() {
        Some("log in to this Account again to ask when others are free")
    } else {
        None
    };
    if let Some(reason) = reason {
        unavailable(&mut view, people, reason);
        return Ok(view);
    }
    let (outbox, organizer, login) = (outbox.unwrap(), organizer.unwrap(), login.unwrap());
    // The password goes only where the Account's own server is: the outbox
    // came from the server, and is never trusted to name another origin.
    let stored = Url::parse(&outbox).ok();
    let own_server = base_url.as_deref().and_then(|base| Url::parse(base).ok());
    let url = match (stored, own_server) {
        (Some(url), Some(base)) if url.origin() == base.origin() => url,
        _ => {
            unavailable(
                &mut view,
                people,
                "the stored scheduling address is not this Account's server",
            );
            return Ok(view);
        }
    };
    let addresses: Vec<String> = people
        .iter()
        .map(|one| one.address.clone())
        .filter(|one| safe_address(one))
        .collect();
    let request = request(
        &organizer,
        &addresses,
        from_at.as_second(),
        to_at.as_second(),
    );
    let answer = dav::post_free_busy(
        &http::client(),
        &url,
        &DavLogin {
            username: &login.username,
            password: &login.password,
        },
        &request,
    );
    let body = match answer {
        Ok(body) => body,
        Err(err) => {
            let reason = match err {
                DavError::Unauthorized => "the server refused the login".to_owned(),
                DavError::Http(_) => "the server didn't answer (offline or timed out)".to_owned(),
                other => other.to_string(),
            };
            unavailable(&mut view, people, &reason);
            return Ok(view);
        }
    };
    let mut answers = read_answer(&body, &addresses).into_iter();
    view.attendees = people
        .into_iter()
        .map(|one| {
            // An address the request could not carry was never asked:
            // never read the reply as its answer.
            let answer = if safe_address(&one.address) {
                answers.next().unwrap_or_else(|| {
                    Answer::unknown("the server gave no answer for this attendee")
                })
            } else {
                Answer::unknown("the address can't be asked as it is")
            };
            let (busy, too_many) = periods_view(
                &answer.busy,
                from_at.as_second()..to_at.as_second(),
                &display,
                Some(MAX_PERIODS),
            );
            AttendeeAvailability {
                address: one.address,
                name: one.name,
                busy,
                unknown: answer.unknown.or_else(|| {
                    too_many.then(|| "too many busy times to show them all".to_owned())
                }),
                required: one.required,
            }
        })
        .collect();
    Ok(view)
}

/// Marks everyone as unknown for `reason`: nothing the server couldn't say
/// ever reads as free.
fn unavailable(view: &mut FreeBusyView, people: Vec<Asked>, reason: &str) {
    view.unavailable = Some(reason.to_owned());
    view.attendees = people
        .into_iter()
        .map(|one| AttendeeAvailability {
            address: one.address,
            name: one.name,
            busy: vec![],
            unknown: Some(reason.to_owned()),
            required: one.required,
        })
        .collect();
}

/// One attendee to ask about, deduplicated by address.
struct Asked {
    address: String,
    name: Option<String>,
    /// Required attendees decide a common free time; optional ones don't.
    required: bool,
}

fn asked(attendees: &[AttendeeInput]) -> Vec<Asked> {
    use crate::ical::AttendeeRole;
    let mut found: Vec<Asked> = vec![];
    for one in attendees {
        let address = bare(&one.address).trim().to_owned();
        if address.is_empty() {
            continue;
        }
        let required = matches!(one.role, AttendeeRole::Required | AttendeeRole::Chair);
        let name = one.name.clone().filter(|name| !name.trim().is_empty());
        if let Some(seen) = found
            .iter_mut()
            .find(|seen| same_address(&seen.address, &address))
        {
            // A later entry for the same address still counts: Required
            // must upgrade the row, or the common-time search would treat
            // a busy required attendee as optional.
            seen.required |= required;
            if seen.name.is_none() {
                seen.name = name;
            }
            continue;
        }
        found.push(Asked {
            address,
            name,
            required,
        });
    }
    found
}

/// The user's own busy time in `window`, from every Calendar that isn't
/// disabled: free, cancelled and declined Events don't count.
fn own_busy(
    store: &Store,
    window: Range<Timestamp>,
    display: &TimeZone,
    display_zone: &str,
    exclude: Option<&crate::contract::OccurrenceId>,
) -> Result<Vec<(i64, i64)>, ApiError> {
    let calendars: Vec<i64> = store
        .all_calendars()?
        .into_iter()
        .filter(|calendar| !calendar.disabled && !calendar.gone)
        .map(|calendar| calendar.id.raw())
        .collect();
    if calendars.is_empty() {
        return Ok(vec![]);
    }
    let day = |at: Timestamp| at.to_zoned_datetime(display.clone()).date().to_string();
    let range = crate::contract::get_calendar_range(
        store,
        &CalendarRangeQuery {
            from_date: day(window.start),
            to_date: day(window.end),
            calendar_ids: calendars,
            display_zone: display_zone.to_owned(),
        },
    )?;
    let mut busy = vec![];
    for one in range.occurrences {
        // The Event being planned doesn't block itself.
        if exclude.is_some_and(|exclude| {
            exclude.calendar_id == one.id.calendar_id
                && exclude.uid == one.id.uid
                && exclude.recurrence_id == one.id.recurrence_id
        }) {
            continue;
        }
        if one.cancelled || one.declined || one.transparency != EventTransparency::Busy {
            continue;
        }
        let (Some(start), Some(end)) = (
            moment_second(&one.start, display),
            moment_second(&one.end, display),
        ) else {
            continue;
        };
        if let Some(clipped) = clip(start, end, &window) {
            busy.push(clipped);
        }
    }
    Ok(merge(busy))
}

/// An Occurrence endpoint as UTC seconds, All-day dates read at midnight
/// of the Display zone.
fn moment_second(moment: &crate::contract::Moment, display: &TimeZone) -> Option<i64> {
    match moment {
        crate::contract::Moment::Timed(one) => one
            .instant_utc
            .parse::<Timestamp>()
            .ok()
            .map(|at| at.as_second()),
        crate::contract::Moment::Date(date) => date
            .parse::<jiff::civil::Date>()
            .ok()
            .and_then(|date| date.to_zoned_datetime(display.clone()).ok())
            .map(|at| at.timestamp().as_second()),
    }
}

fn clip(start: i64, end: i64, window: &Range<Timestamp>) -> Option<(i64, i64)> {
    let start = start.max(window.start.as_second());
    let end = end.min(window.end.as_second());
    (end > start).then_some((start, end))
}

/// Overlapping and touching periods as one, in order.
fn merge(mut periods: Vec<(i64, i64)>) -> Vec<(i64, i64)> {
    periods.sort_unstable();
    let mut merged: Vec<(i64, i64)> = vec![];
    for (start, end) in periods {
        match merged.last_mut() {
            Some(last) if start <= last.1 => last.1 = last.1.max(end),
            _ => merged.push((start, end)),
        }
    }
    merged
}

/// The periods as the UI shows them, clipped to `window`, merged and capped
/// at `cap` when one is given; the flag says the cap cut some. Capping here,
/// not on the raw answer, keeps out-of-range noise from hiding a real period.
fn periods_view(
    periods: &[(i64, i64)],
    window: Range<i64>,
    display: &TimeZone,
    cap: Option<usize>,
) -> (Vec<BusyPeriod>, bool) {
    let window = Timestamp::from_second(window.start)
        .ok()
        .zip(Timestamp::from_second(window.end).ok())
        .map(|(start, end)| start..end);
    let Some(window) = window else {
        return (vec![], false);
    };
    let clipped: Vec<(i64, i64)> = periods
        .iter()
        .filter_map(|(start, end)| clip(*start, *end, &window))
        .collect();
    let merged = merge(clipped);
    let too_many = cap.is_some_and(|cap| merged.len() > cap);
    let shown = merged
        .into_iter()
        .take(cap.unwrap_or(usize::MAX))
        .map(|(start, end)| BusyPeriod {
            start: wall(start, display),
            end: wall(end, display),
            start_utc: instant(start),
            end_utc: instant(end),
        })
        .collect();
    (shown, too_many)
}

/// `at` as an RFC 3339 UTC instant.
fn instant(at: i64) -> String {
    Timestamp::from_second(at)
        .map(|at| at.strftime("%Y-%m-%dT%H:%M:%SZ").to_string())
        .unwrap_or_default()
}

/// `at` as wall clock in `display`: `YYYY-MM-DDTHH:MM`.
fn wall(at: i64, display: &TimeZone) -> String {
    Timestamp::from_second(at)
        .map(|at| {
            at.to_zoned_datetime(display.clone())
                .strftime("%Y-%m-%dT%H:%M")
                .to_string()
        })
        .unwrap_or_default()
}

/// The iTIP `VFREEBUSY` request: one query names everyone asked about.
fn request(organizer: &str, attendees: &[String], from: i64, to: i64) -> String {
    let mut lines = String::from(
        "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//tca//tca//EN\r\nMETHOD:REQUEST\r\n\
         BEGIN:VFREEBUSY\r\n",
    );
    lines.push_str(&format!("UID:{}@tca\r\n", crate::contract::fresh_name()));
    lines.push_str(&format!(
        "DTSTAMP:{}\r\n",
        utc_ical(Timestamp::now().as_second())
    ));
    lines.push_str(&format!("DTSTART:{}\r\n", utc_ical(from)));
    lines.push_str(&format!("DTEND:{}\r\n", utc_ical(to)));
    lines.push_str(&format!("ORGANIZER:{}\r\n", address(organizer)));
    for attendee in attendees.iter().filter(|one| safe_address(one)) {
        lines.push_str(&format!("ATTENDEE:{}\r\n", address(attendee)));
    }
    lines.push_str("END:VFREEBUSY\r\nEND:VCALENDAR\r\n");
    lines
}

fn utc_ical(at: i64) -> String {
    Timestamp::from_second(at)
        .map(|at| at.strftime("%Y%m%dT%H%M%SZ").to_string())
        .unwrap_or_default()
}

fn address(address: &str) -> String {
    if address
        .get(..7)
        .is_some_and(|scheme| scheme.eq_ignore_ascii_case("mailto:"))
    {
        address.trim().to_owned()
    } else {
        format!("mailto:{}", address.trim())
    }
}

fn bare(address: &str) -> &str {
    crate::ical::bare_address(address.trim())
}

/// Whether an address can go on an iCalendar line as it is: a control
/// character (a line break above all) would inject another property, and a
/// separator or space would end the address early.
fn safe_address(address: &str) -> bool {
    let address = bare(address);
    !address.is_empty()
        && !address.chars().any(|ch| {
            ch.is_control() || ch.is_whitespace() || matches!(ch, ':' | ';' | ',' | '<' | '>' | '"')
        })
}

/// The address the iTIP request names as organizer: the first of the
/// [`account_addresses`] the request can carry. An address it cannot carry is
/// skipped; when that leaves none of the principal's, the Account's email
/// address goes before the aliases the user added.
fn organizer_address(account: &StoredAccount) -> Option<String> {
    let known = account_addresses(account);
    let (principal, rest) = known.split_at(account.user_addresses.len());
    principal
        .iter()
        .chain([&account.account.email_address])
        .chain(rest)
        .find(|address| safe_address(address))
        .cloned()
}

/// One attendee's answer: busy periods, or why nothing is known.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct Answer {
    busy: Vec<(i64, i64)>,
    unknown: Option<String>,
}

impl Answer {
    fn unknown(reason: impl Into<String>) -> Self {
        Self {
            busy: vec![],
            unknown: Some(reason.into()),
        }
    }
}

/// One `VFREEBUSY` component's answer: the attendee addresses it names (empty
/// when it names none) and the one busy list they share. The list is kept
/// once, however many attendees the component names.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct Component {
    who: Vec<String>,
    answer: Answer,
}

/// Reads whatever the server answered, one [`Answer`] per asked address and
/// in that order. It may be an XML `schedule-response` (RFC 6638 §5.2) or a
/// bare iCalendar `VFREEBUSY` reply; whatever it is, it is not trusted.
fn read_answer(body: &str, asked: &[String]) -> Vec<Answer> {
    let mut found: Vec<Component> = vec![];
    if body.trim_start().starts_with('<')
        && let Ok(document) = roxmltree::Document::parse(body)
    {
        for node in document.descendants().filter(|node| {
            node.is_element()
                && node.tag_name().name() == "response"
                && node.tag_name().namespace() == Some(CALDAV)
        }) {
            let child = |name: &str| {
                node.children()
                    .find(|child| {
                        child.is_element()
                            && child.tag_name().name() == name
                            && child.tag_name().namespace() == Some(CALDAV)
                    })
                    .and_then(|child| child.text())
            };
            // <recipient><href>mailto:…</href></recipient>: the address is
            // the href's text, not the element's own.
            let recipient = node
                .children()
                .find(|child| {
                    child.is_element()
                        && child.tag_name().name() == "recipient"
                        && child.tag_name().namespace() == Some(CALDAV)
                })
                .and_then(|recipient| {
                    recipient
                        .children()
                        .find(|child| child.is_element() && child.tag_name().name() == "href")
                        .and_then(|href| href.text())
                })
                .map(str::to_owned);
            let status = child("request-status")
                .map(str::trim)
                .unwrap_or_default()
                .to_owned();
            let data = child("calendar-data");
            // Only a successful status vouches for the data; a missing one is
            // no success either.
            if !status.starts_with('2') {
                let reason = if status.is_empty() {
                    "the server sent no request status".to_owned()
                } else {
                    format!("the server answered {status}")
                };
                found.push(Component {
                    who: recipient.iter().cloned().collect(),
                    answer: Answer::unknown(reason),
                });
                continue;
            }
            match data {
                Some(data) => {
                    let components = calendar_answers(data);
                    if components.is_empty() {
                        found.push(Component {
                            who: recipient.iter().cloned().collect(),
                            answer: Answer::unknown("the server sent no busy times"),
                        });
                    }
                    for mut component in components {
                        match &recipient {
                            Some(recipient) => {
                                // The status was checked for this recipient: the
                                // embedded iCalendar may never claim another:
                                // only the recipient's status was checked, so
                                // only the recipient gets this answer.
                                if component.who.is_empty()
                                    || component.who.iter().any(|who| same_address(who, recipient))
                                {
                                    component.who = vec![recipient.clone()];
                                } else {
                                    component.who = vec![recipient.clone()];
                                    component.answer = Answer::unknown(
                                        "the server's answer names another attendee",
                                    );
                                }
                            }
                            // No recipient binds the status to anyone: the
                            // attendee the embedded iCalendar names is not
                            // vouched for. Read it as unknown, never as that
                            // attendee's answer or as a free answer for
                            // whoever was asked.
                            None => {
                                if !component.who.is_empty() {
                                    component.who.clear();
                                    component.answer = Answer::unknown(
                                        "the server's answer names an attendee no recipient vouches for",
                                    );
                                }
                            }
                        }
                        found.push(component);
                    }
                }
                None => found.push(Component {
                    who: recipient.iter().cloned().collect(),
                    answer: Answer::unknown("the server sent no calendar data"),
                }),
            }
        }
    }
    // A bare iCalendar reply is read as itself; an XML body that named no
    // CalDAV response must not slip its embedded text past the status check.
    if found.is_empty() && !body.trim_start().starts_with('<') {
        found.extend(calendar_answers(body));
    }
    asked
        .iter()
        .map(|address| {
            let explicit: Vec<&Component> = found
                .iter()
                .filter(|one| one.who.iter().any(|who| same_address(who, address)))
                .collect();
            let entries: Vec<&Component> = if !explicit.is_empty() {
                explicit
            } else if asked.len() == 1 {
                // One unnamed reply can only be about the one address asked.
                found.iter().filter(|one| one.who.is_empty()).collect()
            } else {
                // Several were asked and the reply named none of them:
                // guessing would put one attendee's busy time on another.
                vec![]
            };
            let answered = !entries.is_empty();
            let mut busy = vec![];
            let mut unknown = None;
            for one in entries {
                busy.extend(one.answer.busy.iter().copied());
                if unknown.is_none() {
                    unknown.clone_from(&one.answer.unknown);
                }
            }
            if !answered && busy.is_empty() && unknown.is_none() {
                unknown = Some("the server gave no answer for this attendee".to_owned());
            }
            Answer {
                busy: merge(busy),
                unknown,
            }
        })
        .collect()
}

/// The `VFREEBUSY` components of an iCalendar text, each with the attendees
/// it names and its busy periods.
fn calendar_answers(text: &str) -> Vec<Component> {
    let mut found: Vec<Component> = vec![];
    let mut in_freebusy = false;
    let mut attendees: Vec<String> = vec![];
    let mut periods: Vec<(i64, i64)> = vec![];
    let mut unreadable = false;
    for line in unfolded(text) {
        let Some((head, value)) = line.split_once(':') else {
            // A line with no colon is no property. Inside a VFREEBUSY a
            // malformed FREEBUSY still hides busy time: keep it unreadable.
            if in_freebusy
                && line
                    .split(';')
                    .next()
                    .is_some_and(|name| name.trim().eq_ignore_ascii_case("FREEBUSY"))
            {
                unreadable = true;
            }
            continue;
        };
        let name = head.split(';').next().unwrap_or(head).trim();
        if name.eq_ignore_ascii_case("BEGIN") && value.trim().eq_ignore_ascii_case("VFREEBUSY") {
            // A nested component is no VFREEBUSY either: close the open one
            // first, so its busy periods are never dropped. It never ended,
            // so what was read is kept but never read as complete.
            if in_freebusy {
                push_truncated(&mut found, &attendees, &mut periods);
            }
            in_freebusy = true;
            attendees.clear();
            unreadable = false;
        } else if name.eq_ignore_ascii_case("END")
            && value.trim().eq_ignore_ascii_case("VFREEBUSY")
            && in_freebusy
        {
            found.push(component(&attendees, &mut periods, unreadable));
            in_freebusy = false;
        } else if in_freebusy && name.eq_ignore_ascii_case("ATTENDEE") {
            attendees.push(value.trim().to_owned());
        } else if in_freebusy && name.eq_ignore_ascii_case("FREEBUSY") {
            let (read, failed) = read_periods(head, value);
            periods.extend(read);
            unreadable |= failed;
        }
    }
    if in_freebusy {
        // The body ended inside a component: its remaining busy time is
        // missing, so the part that was read is not a complete answer.
        push_truncated(&mut found, &attendees, &mut periods);
    }
    found
}

/// Closes the open accumulators as a component whose rest is missing: what
/// was read is kept, but it is never taken for a complete free answer.
fn push_truncated(found: &mut Vec<Component>, attendees: &[String], periods: &mut Vec<(i64, i64)>) {
    let mut open = component(attendees, periods, true);
    open.answer.unknown = Some("the server sent a truncated busy time".to_owned());
    found.push(open);
}

/// The component the open accumulators hold: the deduplicated attendees and
/// one shared answer.
fn component(attendees: &[String], periods: &mut Vec<(i64, i64)>, unreadable: bool) -> Component {
    let mut who: Vec<String> = vec![];
    for attendee in attendees {
        if !who.iter().any(|seen| same_address(seen, attendee)) {
            who.push(attendee.clone());
        }
    }
    Component {
        who,
        answer: Answer {
            busy: std::mem::take(periods),
            unknown: unreadable.then(|| "the server sent busy times tca can't read".to_owned()),
        },
    }
}

/// One FREEBUSY line's periods, FBTYPE aside: FREE is no busy time, and an
/// unknown type is busy (the safe reading). The flag says a period was
/// unreadable, so the answer is not fully known.
fn read_periods(head: &str, value: &str) -> (Vec<(i64, i64)>, bool) {
    let free = head.split(';').skip(1).any(|param| {
        param.split_once('=').is_some_and(|(name, value)| {
            name.trim().eq_ignore_ascii_case("FBTYPE")
                && value.trim().trim_matches('"').eq_ignore_ascii_case("FREE")
        })
    });
    if free {
        return (vec![], false);
    }
    let mut periods = vec![];
    let mut failed = false;
    for period in value.split(',') {
        let Some((start, end)) = period.trim().split_once('/') else {
            failed = true;
            continue;
        };
        let Some(start) = ical_utc(start) else {
            failed = true;
            continue;
        };
        let end = if end.trim().starts_with('P') {
            duration(end).and_then(|length| start.checked_add(length))
        } else {
            ical_utc(end)
        };
        match end {
            Some(end) if end > start => periods.push((start, end)),
            // A period that doesn't move forward is unreadable data, not
            // free time.
            Some(_) | None => failed = true,
        }
    }
    (periods, failed)
}

/// A UTC iCalendar date-time (`YYYYMMDDTHHMMSSZ`, the `Z` required by
/// RFC 5545 for PERIOD in FREEBUSY but tolerated absent) as Unix seconds.
fn ical_utc(text: &str) -> Option<i64> {
    let text = text.trim().trim_end_matches('Z');
    if text.len() != 15 || text.as_bytes().get(8) != Some(&b'T') {
        return None;
    }
    let number = |range: std::ops::Range<usize>| text.get(range)?.parse::<i64>().ok();
    let date = jiff::civil::Date::new(
        number(0..4)? as i16,
        number(4..6)? as i8,
        number(6..8)? as i8,
    )
    .ok()?;
    // Fallible: the clock fields are another server's text.
    let at = jiff::civil::DateTime::new(
        date.year(),
        date.month(),
        date.day(),
        number(9..11)? as i8,
        number(11..13)? as i8,
        number(13..15)? as i8,
        0,
    )
    .ok()?;
    at.to_zoned_datetime(TimeZone::UTC)
        .ok()
        .map(|at| at.timestamp().as_second())
}

/// An iCalendar duration (`P1W`, `P1DT2H`) in seconds.
fn duration(text: &str) -> Option<i64> {
    let mut total = 0i64;
    let mut number = String::new();
    let mut in_time = false;
    for ch in text.trim().strip_prefix('P')?.chars() {
        match ch {
            'T' => {
                in_time = true;
                continue;
            }
            digit if digit.is_ascii_digit() => {
                number.push(digit);
                continue;
            }
            _ => {}
        }
        let count: i64 = number.parse().ok()?;
        number.clear();
        let seconds = match ch {
            'W' => count.checked_mul(7 * 86_400)?,
            'D' => count.checked_mul(86_400)?,
            'H' if in_time => count.checked_mul(3_600)?,
            'M' if in_time => count.checked_mul(60)?,
            'S' if in_time => count,
            _ => return None,
        };
        total = total.checked_add(seconds)?;
    }
    // A trailing number with no unit is no duration.
    number.is_empty().then_some(total)
}

/// Folds iCalendar line continuations into whole lines.
fn unfolded(text: &str) -> Vec<String> {
    let mut lines: Vec<String> = vec![];
    for line in text.replace("\r\n", "\n").replace('\r', "\n").split('\n') {
        if (line.starts_with(' ') || line.starts_with('\t')) && !lines.is_empty() {
            lines.last_mut().expect("not empty").push_str(&line[1..]);
        } else {
            lines.push(line.to_owned());
        }
    }
    lines
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::NewAccount;

    fn asked(addresses: &[&str]) -> Vec<String> {
        addresses.iter().map(|one| (*one).to_owned()).collect()
    }

    #[test]
    fn a_request_names_the_organizer_and_everyone_asked_about() {
        let request = request(
            "me@example.org",
            &asked(&["one@example.org", "mailto:two@example.org"]),
            1_700_000_000,
            1_700_003_600,
        );
        assert!(request.starts_with("BEGIN:VCALENDAR\r\n"));
        assert!(request.contains("METHOD:REQUEST\r\n"));
        assert!(
            request.contains("DTSTART:20231114T221320Z\r\n"),
            "{request}"
        );
        assert!(request.contains("DTEND:20231114T231320Z\r\n"), "{request}");
        assert!(request.contains("ORGANIZER:mailto:me@example.org\r\n"));
        assert!(request.contains("ATTENDEE:mailto:one@example.org\r\n"));
        assert!(request.contains("ATTENDEE:mailto:two@example.org\r\n"));
        assert!(request.ends_with("END:VFREEBUSY\r\nEND:VCALENDAR\r\n"));
    }

    #[test]
    fn a_plain_freebusy_reply_is_read_per_attendee() {
        let body = "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//tca//tests//EN\r\n\
                    METHOD:REPLY\r\nBEGIN:VFREEBUSY\r\nUID:u@tca\r\n\
                    DTSTAMP:20261201T000000Z\r\nDTSTART:20261214T090000Z\r\n\
                    DTEND:20261214T170000Z\r\nATTENDEE:mailto:one@example.org\r\n\
                    FREEBUSY;FBTYPE=BUSY:20261214T100000Z/20261214T110000Z,\r\n 20261214T120000Z/PT30M\r\n\
                    FREEBUSY;FBTYPE=FREE:20261214T140000Z/20261214T150000Z\r\n\
                    FREEBUSY;FBTYPE=BUSY-TENTATIVE:20261214T160000Z/20261214T163000Z\r\n\
                    END:VFREEBUSY\r\nEND:VCALENDAR\r\n";
        let answers = read_answer(body, &asked(&["one@example.org", "two@example.org"]));
        assert_eq!(
            answers[0].busy,
            merge(vec![
                (
                    ical_utc("20261214T100000Z").unwrap(),
                    ical_utc("20261214T110000Z").unwrap()
                ),
                (
                    ical_utc("20261214T120000Z").unwrap(),
                    ical_utc("20261214T123000Z").unwrap()
                ),
                // Tentative still blocks; FREE does not.
                (
                    ical_utc("20261214T160000Z").unwrap(),
                    ical_utc("20261214T163000Z").unwrap()
                ),
            ])
        );
        assert_eq!(answers[0].unknown, None);
        // Who wasn't named is unknown, never free.
        assert!(answers[1].busy.is_empty());
        assert_eq!(
            answers[1].unknown.as_deref(),
            Some("the server gave no answer for this attendee")
        );
    }

    #[test]
    fn an_xml_schedule_response_is_read_and_failures_are_unknown() {
        let body = "<?xml version=\"1.0\"?><D:multistatus xmlns:D=\"DAV:\" \
                    xmlns:C=\"urn:ietf:params:xml:ns:caldav\"><C:schedule-response>\
                    <C:response><C:recipient><D:href>mailto:one@example.org</D:href></C:recipient>\
                    <C:request-status>2.0;Success</C:request-status>\
                    <C:calendar-data>BEGIN:VCALENDAR\r\nMETHOD:REPLY\r\nBEGIN:VFREEBUSY\r\n\
                    ATTENDEE:mailto:one@example.org\r\n\
                    FREEBUSY:20261214T100000Z/20261214T110000Z\r\n\
                    END:VFREEBUSY\r\nEND:VCALENDAR\r\n</C:calendar-data></C:response>\
                    <C:response><C:recipient><D:href>mailto:two@example.org</D:href></C:recipient>\
                    <C:request-status>5.1;Service unavailable</C:request-status>\
                    </C:response></C:schedule-response></D:multistatus>";
        let answers = read_answer(
            body,
            &asked(&["one@example.org", "two@example.org", "three@example.org"]),
        );
        assert_eq!(
            answers[0].busy,
            vec![(
                ical_utc("20261214T100000Z").unwrap(),
                ical_utc("20261214T110000Z").unwrap()
            )]
        );
        assert_eq!(answers[0].unknown, None);
        assert!(answers[1].busy.is_empty());
        // The failure is attributed to its own recipient only.
        assert_eq!(
            answers[1].unknown.as_deref(),
            Some("the server answered 5.1;Service unavailable")
        );
        assert_eq!(
            answers[2].unknown.as_deref(),
            Some("the server gave no answer for this attendee")
        );
    }

    #[test]
    fn an_answer_without_freebusy_lines_is_free() {
        // A 2.0 answer naming the attendee with no FREEBUSY lines is an
        // answer of no busy time, not a missing one.
        let body = "BEGIN:VCALENDAR\r\nMETHOD:REPLY\r\nBEGIN:VFREEBUSY\r\n\
                    ATTENDEE:mailto:one@example.org\r\n\
                    END:VFREEBUSY\r\nEND:VCALENDAR\r\n";
        let answers = read_answer(body, &asked(&["one@example.org"]));
        assert!(answers[0].busy.is_empty());
        assert_eq!(answers[0].unknown, None);
    }

    #[test]
    fn the_cap_counts_only_periods_inside_the_window() {
        let display = TimeZone::UTC;
        let window = ical_utc("20261216T000000Z").unwrap()..ical_utc("20261217T000000Z").unwrap();
        // More periods than the cap, all outside the window: nothing shown,
        // nothing cut.
        let outside: Vec<(i64, i64)> = (0..300)
            .map(|i| {
                let start = ical_utc("20261220T000000Z").unwrap() + i;
                (start, start + 1)
            })
            .collect();
        assert_eq!(
            periods_view(&outside, window.clone(), &display, Some(MAX_PERIODS)),
            (vec![], false)
        );
        // More inside: capped, and said to be.
        let inside: Vec<(i64, i64)> = (0..300)
            .map(|i| {
                let start = window.start + i * 60;
                (start, start + 30)
            })
            .collect();
        let (shown, too_many) = periods_view(&inside, window.clone(), &display, Some(MAX_PERIODS));
        assert_eq!(shown.len(), MAX_PERIODS);
        assert!(too_many);
        // The own row asks for no cap: every local period is kept.
        let (shown, too_many) = periods_view(&inside, window, &display, None);
        assert_eq!(shown.len(), 300);
        assert!(!too_many);
    }

    #[test]
    fn an_unnamed_reply_is_not_copied_to_every_attendee() {
        let body = "BEGIN:VCALENDAR\r\nMETHOD:REPLY\r\nBEGIN:VFREEBUSY\r\n\
                    FREEBUSY:20261214T100000Z/20261214T110000Z\r\n\
                    END:VFREEBUSY\r\nEND:VCALENDAR\r\n";
        let answers = read_answer(body, &asked(&["one@example.org", "two@example.org"]));
        for answer in &answers {
            assert!(answer.busy.is_empty(), "{answer:?}");
            assert_eq!(
                answer.unknown.as_deref(),
                Some("the server gave no answer for this attendee")
            );
        }
        // With one address asked, the unnamed reply is plainly its own.
        let answers = read_answer(body, &asked(&["one@example.org"]));
        assert_eq!(
            answers[0].busy,
            vec![(
                ical_utc("20261214T100000Z").unwrap(),
                ical_utc("20261214T110000Z").unwrap()
            )]
        );
    }

    #[test]
    fn malformed_periods_are_dropped_and_the_range_is_not_trusted() {
        let body = "BEGIN:VCALENDAR\r\nBEGIN:VFREEBUSY\r\n\
                    ATTENDEE:mailto:one@example.org\r\n\
                    FREEBUSY:not a period,garbage/PT1H,\
                    20261214T100000Z/20261214T090000Z,20261214T100000Z/PT1H\r\n\
                    END:VFREEBUSY\r\nEND:VCALENDAR\r\n";
        let answers = read_answer(body, &asked(&["one@example.org"]));
        // The backwards period is unreadable, the good one kept.
        assert_eq!(
            answers[0].busy,
            vec![(
                ical_utc("20261214T100000Z").unwrap(),
                ical_utc("20261214T110000Z").unwrap()
            )]
        );
    }

    #[test]
    fn own_busy_counts_busy_events_only() {
        use crate::store::{NewAccount, Store};
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(&dir.path().join("tca.db")).unwrap();
        let account = store
            .add_account(&NewAccount {
                base_url: "https://dav.example.org/".into(),
                username: "me@example.org".into(),
                email_address: "me@example.org".into(),
            })
            .unwrap();
        let calendar = store
            .add_calendar(account, "/dav/calendars/me/work/", "Work")
            .unwrap();
        let event = |uid: &str, start: &str, end: &str, extra: &str| {
            format!(
                "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nBEGIN:VEVENT\r\nUID:{uid}@tca\r\n\
                 DTSTAMP:20261201T000000Z\r\nDTSTART:{start}\r\nDTEND:{end}\r\n\
                 SUMMARY:{uid}\r\n{extra}END:VEVENT\r\nEND:VCALENDAR\r\n"
            )
        };
        for (name, raw) in [
            (
                "busy",
                event("busy", "20261216T090000Z", "20261216T100000Z", ""),
            ),
            (
                "free",
                event(
                    "free",
                    "20261216T100000Z",
                    "20261216T110000Z",
                    "TRANSP:TRANSPARENT\r\n",
                ),
            ),
            (
                "cancelled",
                event(
                    "cancelled",
                    "20261216T110000Z",
                    "20261216T120000Z",
                    "STATUS:CANCELLED\r\n",
                ),
            ),
            (
                "declined",
                event(
                    "declined",
                    "20261216T120000Z",
                    "20261216T130000Z",
                    "ORGANIZER:mailto:boss@example.org\r\n\
                     ATTENDEE;PARTSTAT=DECLINED:mailto:me@example.org\r\n",
                ),
            ),
            (
                "all-day",
                "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nBEGIN:VEVENT\r\nUID:all-day@tca\r\n\
                 DTSTAMP:20261201T000000Z\r\nDTSTART;VALUE=DATE:20261217\r\n\
                 DTEND;VALUE=DATE:20261218\r\nSUMMARY:Trip\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n"
                    .to_owned(),
            ),
        ] {
            store
                .record_server_copy(
                    calendar,
                    &format!("/dav/calendars/me/work/{name}.ics"),
                    None,
                    raw.as_bytes(),
                )
                .unwrap();
        }
        let display = TimeZone::UTC;
        let window = || {
            "2026-12-16T00:00"
                .parse::<jiff::civil::DateTime>()
                .unwrap()
                .to_zoned_datetime(display.clone())
                .unwrap()
                .timestamp()
                .."2026-12-17T00:00"
                    .parse::<jiff::civil::DateTime>()
                    .unwrap()
                    .to_zoned_datetime(display.clone())
                    .unwrap()
                    .timestamp()
        };
        let busy = own_busy(&store, window(), &display, "UTC", None).unwrap();
        assert_eq!(busy.len(), 1, "{busy:?}");
        assert_eq!(
            busy[0],
            (
                ical_utc("20261216T090000Z").unwrap(),
                ical_utc("20261216T100000Z").unwrap()
            )
        );

        // A Disabled Calendar is dormant: its Events are no busy time.
        store.set_calendar_disabled(calendar, true).unwrap();
        assert_eq!(
            own_busy(&store, window(), &display, "UTC", None).unwrap(),
            vec![]
        );
    }

    /// The organizer named for an Account with these addresses.
    fn organizer(server: &[&str], email: &str, aliases: &[&str]) -> Option<String> {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(&dir.path().join("tca.db")).unwrap();
        let id = store
            .add_account(&NewAccount {
                base_url: "https://dav.example.org/".into(),
                username: "me".into(),
                email_address: email.into(),
            })
            .unwrap();
        let owned = |list: &[&str]| list.iter().map(|&one| one.into()).collect::<Vec<_>>();
        store
            .set_account_user_addresses(id, &owned(server))
            .unwrap();
        crate::account::set_alias_addresses(&store, id, &owned(aliases)).unwrap();
        organizer_address(&store.accounts().unwrap()[0])
    }

    #[test]
    fn an_unsafe_organizer_address_falls_back_to_the_next_one() {
        let evil = "ann@example.org\r\nATTENDEE:mailto:evil@example.org";
        // The first address can't be carried: the next one can.
        assert_eq!(
            organizer(&[evil, "second@example.org"], "me@example.org", &[]).as_deref(),
            Some("second@example.org")
        );
        // No usable principal address: the email address is tried.
        assert_eq!(
            organizer(&[evil], "me@example.org", &[]).as_deref(),
            Some("me@example.org")
        );
        // Neither can be carried: nothing is asked, rather than a broken line.
        assert_eq!(organizer(&[evil], "not an address", &[]), None);
    }

    #[test]
    fn a_manual_alias_is_the_organizer_when_no_other_address_can_be() {
        let alias = &["alias@example.org"];
        for email in ["", "not an address"] {
            assert_eq!(
                organizer(&[], email, alias).as_deref(),
                Some("alias@example.org")
            );
        }
        assert_eq!(
            organizer(&[], "me@example.org", alias).as_deref(),
            Some("me@example.org")
        );
        assert_eq!(
            organizer(&["mailto:first@example.org"], "me@example.org", alias).as_deref(),
            Some("mailto:first@example.org")
        );
        // The email address still comes first when the server's can't be used.
        assert_eq!(
            organizer(&["urn:uuid:1"], "me@example.org", alias).as_deref(),
            Some("me@example.org")
        );
    }

    #[test]
    fn an_address_with_a_line_break_never_reaches_the_request() {
        let evil = "ann@example.org\r\nATTENDEE:mailto:evil@example.org";
        assert!(!safe_address(evil));
        let request = request(
            "me@example.org",
            &[evil.to_owned(), "bob@example.org".to_owned()],
            1_700_000_000,
            1_700_003_600,
        );
        assert!(!request.contains("evil@example.org"), "{request}");
        assert!(request.contains("ATTENDEE:mailto:bob@example.org\r\n"));
    }

    #[test]
    fn an_outbox_on_another_origin_is_refused_and_a_missing_one_is_explained() {
        use crate::{
            attendees::AttendeeInput,
            ical::AttendeeRole,
            store::{NewAccount, Store},
        };
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(&dir.path().join("tca.db")).unwrap();
        let account = store
            .add_account(&NewAccount {
                base_url: "https://dav.example.org/".into(),
                username: "me@example.org".into(),
                email_address: "me@example.org".into(),
            })
            .unwrap();
        let calendar = store
            .add_calendar(account, "/dav/calendars/me/work/", "Work")
            .unwrap();
        let store = Mutex::new(store);
        let attendees = [AttendeeInput {
            address: "ann@example.org".into(),
            name: None,
            role: AttendeeRole::Required,
        }];
        let login = Login {
            username: "me".into(),
            password: "secret".into(),
        };
        let ask = |store: &Mutex<Store>| {
            query(
                store,
                Some(&login),
                calendar,
                &attendees,
                "2026-12-16T09:00",
                "2026-12-16T10:00",
                "UTC",
                None,
            )
            .unwrap()
        };
        // The outbox came from the server: another origin gets no password.
        lock(&store)
            .set_account_outbox_url(account, Some("https://evil.example.net/outbox/"))
            .unwrap();
        let view = ask(&store);
        assert_eq!(
            view.unavailable.as_deref(),
            Some("the stored scheduling address is not this Account's server")
        );
        assert_eq!(
            view.attendees[0].unknown.as_deref(),
            view.unavailable.as_deref()
        );
        // Without one, the reason is the server's lack of scheduling.
        lock(&store).set_account_outbox_url(account, None).unwrap();
        let view = ask(&store);
        assert!(
            view.unavailable
                .as_deref()
                .unwrap()
                .contains("can't schedule"),
            "{:?}",
            view.unavailable
        );
    }

    #[test]
    fn a_query_posts_to_the_outbox_and_reads_the_reply() {
        use crate::{
            attendees::AttendeeInput,
            ical::AttendeeRole,
            store::{NewAccount, Store},
        };
        use std::{
            io::{Read, Write},
            net::TcpListener,
            sync::Arc,
            thread,
        };
        let server = TcpListener::bind("127.0.0.1:0").unwrap();
        let base = format!("http://{}/", server.local_addr().unwrap());
        let seen = Arc::new(Mutex::new(String::new()));
        let seen_in_server = Arc::clone(&seen);
        thread::spawn(move || {
            let Ok((mut conn, _)) = server.accept() else {
                return;
            };
            let mut request = [0; 8192];
            let n = conn.read(&mut request).unwrap_or(0);
            seen_in_server
                .lock()
                .unwrap()
                .push_str(&String::from_utf8_lossy(&request[..n]));
            let body = "BEGIN:VCALENDAR\r\nMETHOD:REPLY\r\nBEGIN:VFREEBUSY\r\n\
                        ATTENDEE:mailto:ann@example.org\r\n\
                        FREEBUSY:20261216T100000Z/20261216T110000Z\r\n\
                        END:VFREEBUSY\r\nEND:VCALENDAR\r\n";
            let response = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: text/calendar\r\n\
                 Content-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            let _ = conn.write_all(response.as_bytes());
        });
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(&dir.path().join("tca.db")).unwrap();
        let account = store
            .add_account(&NewAccount {
                base_url: base.clone(),
                username: "me@example.org".into(),
                email_address: "me@example.org".into(),
            })
            .unwrap();
        let calendar = store
            .add_calendar(account, "/dav/calendars/me/work/", "Work")
            .unwrap();
        store
            .set_account_outbox_url(account, Some(&format!("{base}outbox/")))
            .unwrap();
        let store = Mutex::new(store);
        let attendees = [AttendeeInput {
            address: "ann@example.org".into(),
            name: Some("Ann".into()),
            role: AttendeeRole::Required,
        }];
        let view = query(
            &store,
            Some(&Login {
                username: "me".into(),
                password: "secret".into(),
            }),
            calendar,
            &attendees,
            "2026-12-16T08:00",
            "2026-12-16T12:00",
            "UTC",
            None,
        )
        .unwrap();
        assert_eq!(view.unavailable, None);
        assert_eq!(
            view.attendees[0].busy,
            [crate::contract::BusyPeriod {
                start: "2026-12-16T10:00".into(),
                end: "2026-12-16T11:00".into(),
                start_utc: "2026-12-16T10:00:00Z".into(),
                end_utc: "2026-12-16T11:00:00Z".into(),
            }],
            "{view:?}"
        );
        let request = seen.lock().unwrap().clone();
        assert!(request.starts_with("POST /outbox/ HTTP/1.1"), "{request}");
        assert!(
            request
                .to_ascii_lowercase()
                .contains("authorization: basic"),
            "{request}"
        );
        assert!(request.contains("BEGIN:VFREEBUSY"), "{request}");
        assert!(
            request.contains("ATTENDEE:mailto:ann@example.org"),
            "{request}"
        );
        assert!(
            request.contains("ORGANIZER:mailto:me@example.org"),
            "{request}"
        );
    }

    #[test]
    fn wall_clock_is_right_across_a_dst_change() {
        let berlin = TimeZone::get("Europe/Berlin").unwrap();
        // Falling back on 2026-10-25: 02:30 happens twice, at 00:30Z and
        // 01:30Z; 02:30Z is already 03:30 local.
        assert_eq!(
            wall(ical_utc("20261025T003000Z").unwrap(), &berlin),
            "2026-10-25T02:30"
        );
        assert_eq!(
            wall(ical_utc("20261025T013000Z").unwrap(), &berlin),
            "2026-10-25T02:30"
        );
        assert_eq!(
            wall(ical_utc("20261025T023000Z").unwrap(), &berlin),
            "2026-10-25T03:30"
        );
    }

    #[test]
    fn an_unreadable_period_is_unknown_and_valid_ones_stay() {
        let body = "BEGIN:VCALENDAR\r\nBEGIN:VFREEBUSY\r\n\
                    ATTENDEE:mailto:one@example.org\r\n\
                    FREEBUSY:not a period,20261214T100000Z/20261214T110000Z\r\n\
                    END:VFREEBUSY\r\nEND:VCALENDAR\r\n";
        let answers = read_answer(body, &asked(&["one@example.org"]));
        assert_eq!(
            answers[0].busy,
            vec![(
                ical_utc("20261214T100000Z").unwrap(),
                ical_utc("20261214T110000Z").unwrap()
            )]
        );
        assert_eq!(
            answers[0].unknown.as_deref(),
            Some("the server sent busy times tca can't read")
        );
        // A component with no FREEBUSY at all is still a known free answer.
        let body = "BEGIN:VCALENDAR\r\nBEGIN:VFREEBUSY\r\n\
                    ATTENDEE:mailto:one@example.org\r\nEND:VFREEBUSY\r\nEND:VCALENDAR\r\n";
        assert_eq!(
            read_answer(body, &asked(&["one@example.org"]))[0].unknown,
            None
        );
    }

    #[test]
    fn a_later_required_entry_upgrades_a_duplicate() {
        use crate::ical::AttendeeRole;
        let attendees = [
            AttendeeInput {
                address: "ann@example.org".into(),
                name: None,
                role: AttendeeRole::Optional,
            },
            AttendeeInput {
                address: "mailto:ann@example.org".into(),
                name: Some("Ann".into()),
                role: AttendeeRole::Required,
            },
        ];
        let found = super::asked(&attendees);
        assert_eq!(found.len(), 1);
        // The second entry counts: a busy required attendee must block.
        assert!(found[0].required);
        assert_eq!(found[0].name.as_deref(), Some("Ann"));
    }

    #[test]
    fn a_malformed_freebusy_line_is_unreadable_not_free() {
        let body = "BEGIN:VCALENDAR\r\nBEGIN:VFREEBUSY\r\n\
                    ATTENDEE:mailto:one@example.org\r\n\
                    FREEBUSY\r\n\
                    END:VFREEBUSY\r\nEND:VCALENDAR\r\n";
        let answers = read_answer(body, &asked(&["one@example.org"]));
        assert!(answers[0].busy.is_empty());
        assert_eq!(
            answers[0].unknown.as_deref(),
            Some("the server sent busy times tca can't read")
        );
    }

    #[test]
    fn a_truncated_freebusy_is_unknown_not_dropped() {
        let body = "BEGIN:VCALENDAR\r\nBEGIN:VFREEBUSY\r\n\
                    ATTENDEE:mailto:one@example.org\r\n\
                    FREEBUSY:20261214T100000Z/20261214T110000Z\r\n";
        let answers = read_answer(body, &asked(&["one@example.org"]));
        assert_eq!(answers[0].busy.len(), 1);
        assert_eq!(
            answers[0].unknown.as_deref(),
            Some("the server sent a truncated busy time")
        );
    }

    #[test]
    fn a_nested_freebusy_keeps_the_open_one_unknown() {
        let body = "BEGIN:VCALENDAR\r\nBEGIN:VFREEBUSY\r\n\
                    ATTENDEE:mailto:one@example.org\r\n\
                    FREEBUSY:20261214T100000Z/20261214T110000Z\r\n\
                    BEGIN:VFREEBUSY\r\n\
                    FREEBUSY:20261214T120000Z/20261214T130000Z\r\n\
                    END:VFREEBUSY\r\nEND:VCALENDAR\r\n";
        let answers = read_answer(body, &asked(&["one@example.org"]));
        // The first component never ended: its attendee is not shown as free.
        assert_eq!(answers[0].busy.len(), 1);
        assert_eq!(
            answers[0].unknown.as_deref(),
            Some("the server sent a truncated busy time")
        );
    }

    #[test]
    fn an_embedded_attendee_never_overrides_the_recipient() {
        let body = "<?xml version=\"1.0\"?><D:multistatus xmlns:D=\"DAV:\" \
                    xmlns:C=\"urn:ietf:params:xml:ns:caldav\"><C:schedule-response>\
                    <C:response><C:recipient><D:href>mailto:one@example.org</D:href></C:recipient>\
                    <C:request-status>2.0;Success</C:request-status>\
                    <C:calendar-data>BEGIN:VCALENDAR\r\nBEGIN:VFREEBUSY\r\n\
                    ATTENDEE:mailto:two@example.org\r\n\
                    FREEBUSY:20261214T100000Z/20261214T110000Z\r\n\
                    END:VFREEBUSY\r\nEND:VCALENDAR\r\n</C:calendar-data></C:response>\
                    </C:schedule-response></D:multistatus>";
        let answers = read_answer(body, &asked(&["one@example.org", "two@example.org"]));
        // The status was checked for one, so two gets nothing from it.
        assert!(answers[0].busy.is_empty());
        assert_eq!(
            answers[0].unknown.as_deref(),
            Some("the server's answer names another attendee")
        );
        assert!(answers[1].busy.is_empty());

        // Naming the recipient among others doesn't confirm the others.
        let body = body.replace(
            "ATTENDEE:mailto:two@example.org",
            "ATTENDEE:mailto:one@example.org\r\nATTENDEE:mailto:two@example.org",
        );
        let answers = read_answer(&body, &asked(&["one@example.org", "two@example.org"]));
        assert_eq!(
            answers[0].busy,
            vec![(
                ical_utc("20261214T100000Z").unwrap(),
                ical_utc("20261214T110000Z").unwrap()
            )]
        );
        assert_eq!(answers[0].unknown, None);
        assert!(answers[1].busy.is_empty());
        assert!(answers[1].unknown.is_some());
    }

    #[test]
    fn an_embedded_attendee_without_a_recipient_is_not_vouched_for() {
        let body = "<?xml version=\"1.0\"?><D:multistatus xmlns:D=\"DAV:\" \
                    xmlns:C=\"urn:ietf:params:xml:ns:caldav\"><C:schedule-response>\
                    <C:response>\
                    <C:request-status>2.0;Success</C:request-status>\
                    <C:calendar-data>BEGIN:VCALENDAR\r\nBEGIN:VFREEBUSY\r\n\
                    ATTENDEE:mailto:two@example.org\r\n\
                    FREEBUSY:20261214T100000Z/20261214T110000Z\r\n\
                    END:VFREEBUSY\r\nEND:VCALENDAR\r\n</C:calendar-data></C:response>\
                    </C:schedule-response></D:multistatus>";
        let answers = read_answer(body, &asked(&["one@example.org", "two@example.org"]));
        // No recipient binds the status to two: its embedded name is no answer.
        assert!(answers[0].busy.is_empty());
        assert!(answers[1].busy.is_empty());
        assert!(answers[1].unknown.is_some());
        // Nor is it the named attendee's answer, even when that one alone was asked.
        let answers = read_answer(body, &asked(&["two@example.org"]));
        assert!(answers[0].busy.is_empty());
        assert!(answers[0].unknown.is_some());
        // An unnamed reply is still read as the one address asked.
        let unnamed = body.replace("ATTENDEE:mailto:two@example.org\r\n", "");
        let answers = read_answer(&unnamed, &asked(&["two@example.org"]));
        assert_eq!(answers[0].busy.len(), 1);
    }

    #[test]
    fn an_address_the_request_cannot_carry_is_never_read_as_answered() {
        use crate::{
            attendees::AttendeeInput,
            ical::AttendeeRole,
            store::{NewAccount, Store},
        };
        use std::{
            io::{Read, Write},
            net::TcpListener,
            thread,
        };
        let server = TcpListener::bind("127.0.0.1:0").unwrap();
        let base = format!("http://{}/", server.local_addr().unwrap());
        thread::spawn(move || {
            let Ok((mut conn, _)) = server.accept() else {
                return;
            };
            let mut request = [0; 8192];
            let _ = conn.read(&mut request);
            // An unnamed, empty answer: it reads as free for whoever was
            // asked, but the only attendee could not be asked.
            let body = "BEGIN:VCALENDAR\r\nMETHOD:REPLY\r\nBEGIN:VFREEBUSY\r\n\
                        END:VFREEBUSY\r\nEND:VCALENDAR\r\n";
            let response = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: text/calendar\r\n\
                 Content-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            let _ = conn.write_all(response.as_bytes());
        });
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(&dir.path().join("tca.db")).unwrap();
        let account = store
            .add_account(&NewAccount {
                base_url: base.clone(),
                username: "me@example.org".into(),
                email_address: "me@example.org".into(),
            })
            .unwrap();
        let calendar = store
            .add_calendar(account, "/dav/calendars/me/work/", "Work")
            .unwrap();
        store
            .set_account_outbox_url(account, Some(&format!("{base}outbox/")))
            .unwrap();
        let store = Mutex::new(store);
        let attendees = [AttendeeInput {
            address: "ann@example.org\r\nATTENDEE:mailto:evil@example.org".into(),
            name: None,
            role: AttendeeRole::Required,
        }];
        let view = query(
            &store,
            Some(&Login {
                username: "me".into(),
                password: "secret".into(),
            }),
            calendar,
            &attendees,
            "2026-12-16T08:00",
            "2026-12-16T12:00",
            "UTC",
            None,
        )
        .unwrap();
        assert!(view.attendees[0].busy.is_empty());
        assert_eq!(
            view.attendees[0].unknown.as_deref(),
            Some("the address can't be asked as it is")
        );
    }

    #[test]
    fn an_xml_answer_needs_a_successful_status() {
        let body = |status: &str, data: &str| {
            format!(
                "<?xml version=\"1.0\"?><D:multistatus xmlns:D=\"DAV:\" \
                 xmlns:C=\"urn:ietf:params:xml:ns:caldav\"><C:schedule-response>\
                 <C:response><C:recipient><D:href>mailto:one@example.org</D:href></C:recipient>\
                 {status}<C:calendar-data>{data}</C:calendar-data></C:response>\
                 </C:schedule-response></D:multistatus>"
            )
        };
        let data = "BEGIN:VCALENDAR\r\nBEGIN:VFREEBUSY\r\n\
                    ATTENDEE:mailto:one@example.org\r\nEND:VFREEBUSY\r\nEND:VCALENDAR\r\n";
        // No request-status: the empty busy list is not a known free answer.
        let answers = read_answer(&body("", data), &asked(&["one@example.org"]));
        assert_eq!(
            answers[0].unknown.as_deref(),
            Some("the server sent no request status")
        );
        // A failed status is unknown too, even with data.
        let answers = read_answer(
            &body("<C:request-status>5.0;Fail</C:request-status>", data),
            &asked(&["one@example.org"]),
        );
        assert_eq!(
            answers[0].unknown.as_deref(),
            Some("the server answered 5.0;Fail")
        );
        // An XML body with no CalDAV response at all does not fall back to
        // reading embedded iCalendar text.
        let answers = read_answer(
            &format!("<D:multistatus xmlns:D=\"DAV:\">{data}</D:multistatus>"),
            &asked(&["one@example.org"]),
        );
        assert!(answers[0].busy.is_empty());
        assert_eq!(
            answers[0].unknown.as_deref(),
            Some("the server gave no answer for this attendee")
        );
    }

    #[test]
    fn a_nested_freebusy_component_does_not_discard_the_open_one() {
        let body = "BEGIN:VCALENDAR\r\nBEGIN:VFREEBUSY\r\n\
                    ATTENDEE:mailto:one@example.org\r\n\
                    FREEBUSY:20261214T100000Z/20261214T110000Z\r\n\
                    BEGIN:VFREEBUSY\r\nEND:VFREEBUSY\r\nEND:VFREEBUSY\r\nEND:VCALENDAR\r\n";
        let answers = read_answer(body, &asked(&["one@example.org"]));
        assert_eq!(
            answers[0].busy,
            vec![(
                ical_utc("20261214T100000Z").unwrap(),
                ical_utc("20261214T110000Z").unwrap()
            )]
        );
    }

    #[test]
    fn a_clock_field_out_of_range_is_no_time_not_a_panic() {
        assert_eq!(ical_utc("20261216T990000Z"), None);
        assert_eq!(ical_utc("20261216T106000Z"), None);
        assert!(ical_utc("20261216T235959Z").is_some());
    }

    #[test]
    fn a_duration_reads_weeks_days_and_time() {
        assert_eq!(duration("PT1H30M"), Some(5_400));
        assert_eq!(duration("P1D"), Some(86_400));
        assert_eq!(duration("P1W"), Some(7 * 86_400));
        assert_eq!(duration("P1DT2H"), Some(93_600));
        assert_eq!(duration("nonsense"), None);
        // Untrusted: an absurd count is no duration, never an overflow.
        assert_eq!(duration("P999999999999999999W"), None);
    }
}

#[cfg(test)]
mod coverage_tests {
    use super::*;
    use crate::store::{AccountId, NewAccount, Store};
    use std::sync::Mutex;

    fn fixture(email: &str) -> (tempfile::TempDir, Mutex<Store>, CalendarId, AccountId) {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(&dir.path().join("tca.db")).unwrap();
        let account = store
            .add_account(&NewAccount {
                base_url: "https://dav.example.org/".into(),
                username: "me".into(),
                email_address: email.into(),
            })
            .unwrap();
        let calendar = store.add_calendar(account, "/cal/", "Work").unwrap();
        (dir, Mutex::new(store), calendar, account)
    }

    #[test]
    fn query_validates_the_range_and_calendar_before_asking_anyone() {
        let (_dir, store, calendar, _account) = fixture("me@example.org");
        let attendees = [];
        for (from, to) in [
            ("bad", "2026-12-16T10:00"),
            ("2026-12-16T09:00", "bad"),
            ("2026-12-16T10:00", "2026-12-16T09:00"),
            ("2026-11-01T00:00", "2026-12-16T00:00"),
        ] {
            let err = query(&store, None, calendar, &attendees, from, to, "UTC", None).unwrap_err();
            assert_eq!(err.kind, crate::api::ErrorKind::Validation, "{from}..{to}");
        }
        let participation = query(
            &store,
            None,
            CalendarId::from_raw(999),
            &attendees,
            "2026-12-16T09:00",
            "2026-12-16T10:00",
            "UTC",
            None,
        )
        .unwrap_err();
        assert_eq!(participation.kind, crate::api::ErrorKind::NotFound);
    }

    #[test]
    fn query_explains_missing_scheduling_address_or_login_and_merges_attendees() {
        use crate::attendees::AttendeeInput;
        use crate::ical::AttendeeRole;

        let (_dir, store, calendar, account) = fixture("me@example.org");
        let ann = AttendeeInput {
            address: "ann@example.org".into(),
            name: Some("Ann".into()),
            role: AttendeeRole::Optional,
        };
        let ann_required = AttendeeInput {
            address: "mailto:ANN@example.org".into(),
            name: None,
            role: AttendeeRole::Required,
        };
        let blank = AttendeeInput {
            address: "  ".into(),
            name: None,
            role: AttendeeRole::Required,
        };
        let ask = |login: Option<&Login>, attendees: &[AttendeeInput]| {
            query(
                &store,
                login,
                calendar,
                attendees,
                "2026-12-16T09:00",
                "2026-12-16T10:00",
                "UTC",
                None,
            )
            .unwrap()
        };

        let view = ask(None, &[ann.clone(), ann_required.clone(), blank]);
        assert_eq!(
            view.unavailable.as_deref(),
            Some("this Account's server can't schedule, so it can't tell when others are free")
        );
        assert_eq!(view.attendees.len(), 1);
        assert!(
            view.attendees[0].required,
            "a later Required entry upgrades the row"
        );
        assert_eq!(view.attendees[0].name.as_deref(), Some("Ann"));

        let no_address = fixture("not an address");
        no_address
            .1
            .lock()
            .unwrap()
            .set_account_outbox_url(no_address.3, Some("https://dav.example.org/outbox/"))
            .unwrap();
        let via_unknown = query(
            &no_address.1,
            None,
            no_address.2,
            std::slice::from_ref(&ann),
            "2026-12-16T09:00",
            "2026-12-16T10:00",
            "UTC",
            None,
        )
        .unwrap();
        assert_eq!(
            via_unknown.unavailable.as_deref(),
            Some("tca doesn't know your address in this Account, so it can't ask the server")
        );

        store
            .lock()
            .unwrap()
            .set_account_outbox_url(account, Some("https://dav.example.org/outbox/"))
            .unwrap();
        let no_login = ask(None, &[ann]);
        assert_eq!(
            no_login.unavailable.as_deref(),
            Some("log in to this Account again to ask when others are free")
        );
    }
}
