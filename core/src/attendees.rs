// Copyright 2026 hrzlgnm
// SPDX-License-Identifier: MIT

//! Attendees across the contract seam: reads the list the UI sends into the
//! attendee edits a Pending change replays, and what the server wrote back
//! about each delivery.

use serde::{Deserialize, Serialize};

use jiff::Timestamp;

use crate::{
    contract::{ApiError, ErrorKind, Partstat},
    ical::{AttendeeChange, AttendeeRole, Party, People, bare_address},
    logging::{Category, Field, Level, Operation, Record},
    store::{CalendarId, LearnedContact, Store},
    views,
};

/// An attendee as the user lists them.
#[derive(specta::Type, Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AttendeeInput {
    pub address: String,
    /// `null` leaves the name the Event has for them, if any.
    #[serde(default)]
    pub name: Option<String>,
    pub role: AttendeeRole,
}

/// A change of the attendee list: what the user saw, and what they want.
#[derive(specta::Type, Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AttendeesEdit {
    pub before: Vec<AttendeeInput>,
    pub after: Vec<AttendeeInput>,
}

/// The first status code of a `SCHEDULE-STATUS`, which may be a quoted,
/// comma-separated list of them (RFC 6638 §7.3).
pub(crate) fn schedule_code(status: &str) -> &str {
    status
        .trim()
        .trim_matches('"')
        .split(',')
        .next()
        .unwrap_or_default()
        .trim()
}

/// How far the server got with an attendee's Invitation.
#[derive(specta::Type, Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum DeliveryState {
    Pending,
    Sent,
    Delivered,
    Failed,
}

impl DeliveryState {
    /// Reads a `SCHEDULE-STATUS` (RFC 6638 §3.2.9); `None` when the server
    /// wrote none, or one that says nothing about delivery.
    pub(crate) fn of(status: Option<&str>) -> Option<Self> {
        match schedule_code(status?) {
            "1.0" => Some(Self::Pending),
            "1.1" => Some(Self::Sent),
            // The rest of iTIP's 2.x reports a request the server changed
            // or ignored parts of, which is no word on delivery.
            "1.2" | "2.0" => Some(Self::Delivered),
            code if code.starts_with(['3', '5']) => Some(Self::Failed),
            _ => None,
        }
    }
}

/// The user as someone who invites others.
pub(crate) struct Inviter<'a> {
    /// Their addresses, the primary first.
    pub(crate) me: &'a [String],
    /// Whether their server delivers Invitations.
    pub(crate) schedules: bool,
}

/// Whether the server reports a failed delivery that is `me`'s to repair: of
/// any Invitation to a meeting they organize, or of their own Reply.
pub(crate) fn delivery_failed(people: &People, me: &[String]) -> bool {
    let Some(organizer) = &people.organizer else {
        return false;
    };
    let failed = |party: &Party| {
        DeliveryState::of(party.schedule_status.as_deref()) == Some(DeliveryState::Failed)
    };
    if organizer.is_me(me) {
        people.attendees.iter().any(failed)
    } else {
        people.me(me).is_some_and(|mine| {
            !matches!(
                views::partstat(mine.partstat.as_deref()),
                Partstat::NeedsAction
            )
        }) && failed(organizer)
    }
}

/// The failed delivery of `me`'s own Reply, on the component written as
/// `written`, told apart from others by the answer and the reported status;
/// `None` when it did not fail.
pub(crate) fn reply_failure(people: &People, me: &[String], written: &str) -> Option<String> {
    let organizer = people.organizer.as_ref()?;
    if organizer.is_me(me) || !delivery_failed(people, me) {
        return None;
    }
    let answer = people.me(me)?.partstat.as_deref().unwrap_or_default();
    let status = organizer.schedule_status.as_deref().unwrap_or_default();
    Some(format!("{written}/{answer}/{status}"))
}

/// The edits that turn the attendees the user saw into the ones they want,
/// and the user's address when the Event needs them as its organizer. Only
/// what the user changed is an edit, so attendees that came or went
/// meanwhile stay as they are (ADR 0005).
pub(crate) fn edits(
    edit: &AttendeesEdit,
    organizer: Option<&Party>,
    inviter: &Inviter<'_>,
) -> Result<(Option<String>, Vec<AttendeeChange>), ApiError> {
    let before = tidied(&edit.before);
    let after = tidied(&edit.after);
    let mut changes: Vec<_> = before
        .iter()
        .filter(|was| !after.iter().any(|one| same(&one.address, &was.address)))
        .map(|was| AttendeeChange::Remove {
            address: was.address.clone(),
        })
        .collect();
    let mut adds = false;
    for one in after {
        let Some(was) = before.iter().find(|was| same(&was.address, &one.address)) else {
            check(&one)?;
            adds = true;
            changes.push(AttendeeChange::Add {
                address: one.address,
                name: one.name,
                role: one.role,
            });
            continue;
        };
        let name = one.name.filter(|name| was.name.as_ref() != Some(name));
        let role = Some(one.role).filter(|role| was.role != *role);
        check_name(name.as_deref())?;
        if name.is_some() || role.is_some() {
            changes.push(AttendeeChange::Update {
                address: one.address,
                name,
                role,
            });
        }
    }
    if adds && !inviter.schedules {
        return Err(ApiError::new(
            ErrorKind::ReadOnly,
            "this server has no CalDAV scheduling, so nobody would get an Invitation",
        ));
    }
    let organizer = match organizer {
        _ if !adds => None,
        // Named even where the Event has it: the server's copy may have lost
        // it by the time this is sent.
        Some(organizer) if organizer.is_me(inviter.me) => Some(organizer.address.clone()),
        Some(_) => {
            return Err(ApiError::new(
                ErrorKind::ReadOnly,
                "only its organizer can add attendees to this Event",
            ));
        }
        None => Some(inviter.me.first().cloned().ok_or_else(|| {
            ApiError::new(
                ErrorKind::ReadOnly,
                "tca doesn't know your address in this Account, so it can't invite anyone; \
                 set the Account's email address",
            )
        })?),
    };
    Ok((organizer, changes))
}

/// Remembers whom a saved edit added, so attendee suggestions offer them
/// first. Called once the edit is queued: failing here must not make the
/// saved edit look refused, so it only costs the suggestion.
pub(crate) fn remember_invited(store: &Store, calendar: CalendarId, changes: &[AttendeeChange]) {
    let added: Vec<_> = changes
        .iter()
        .filter_map(|change| match change {
            AttendeeChange::Add { address, name, .. } => Some(LearnedContact {
                address: address.clone(),
                name: name.clone(),
            }),
            _ => None,
        })
        .collect();
    if added.is_empty() {
        return;
    }
    if let Err(err) = store.record_invited(calendar, &added, Timestamp::now()) {
        Record::new(Level::Warn, Category::Store, Operation::MUTATION)
            .with_error(&err)
            .field(Field::Id("calendar", calendar.raw()))
            .field(Field::Count("invited", added.len() as u64))
            .emit();
    }
}

/// The list with bare addresses, blank names dropped, and each address once.
fn tidied(list: &[AttendeeInput]) -> Vec<AttendeeInput> {
    let mut found: Vec<AttendeeInput> = vec![];
    for one in list {
        let address = bare_address(one.address.trim());
        if !found.iter().any(|seen| same(&seen.address, address)) {
            let name = one.name.as_deref().map(str::trim).filter(|n| !n.is_empty());
            found.push(AttendeeInput {
                address: address.to_owned(),
                name: name.map(str::to_owned),
                role: one.role,
            });
        }
    }
    found
}

/// Whether the bare `address` is an email address: exactly one `@`, something
/// on both sides, and nothing iCalendar or a URL would trip over. The one rule
/// for Account setup, alias addresses and attendees; it asks no DNS and needs
/// no dot in the domain.
pub(crate) fn is_email_address(address: &str) -> bool {
    address
        .split_once('@')
        .is_some_and(|(user, host)| !user.is_empty() && !host.is_empty() && !host.contains('@'))
        && !address.contains(|c: char| c.is_whitespace() || c.is_control() || "/<>\",;".contains(c))
}

/// Whether `name` can name the contact at `address`: a replacement character
/// marks a name some other program garbled, and some write the address as the
/// name. The one rule for learning a name and for editing it.
pub(crate) fn is_contact_name(name: &str, address: &str) -> bool {
    !name.contains(|c: char| c.is_control() || c == char::REPLACEMENT_CHARACTER)
        && !same(name, address)
}

/// A learned contact as the user edited it: trimmed, the address bare and a
/// blank name none.
pub(crate) fn edited_contact(
    address: &str,
    name: Option<&str>,
) -> Result<LearnedContact, ApiError> {
    let address = bare_address(address.trim()).trim();
    if !is_email_address(address) {
        return Err(ApiError::validation(format!(
            "{address:?} is not an email address"
        )));
    }
    let name = name.map(str::trim).filter(|name| !name.is_empty());
    if name.is_some_and(|name| !is_contact_name(name, address)) {
        return Err(ApiError::validation(
            "a contact's name can't be its email address or contain control or \
             replacement characters",
        ));
    }
    Ok(LearnedContact {
        address: address.to_owned(),
        name: name.map(str::to_owned),
    })
}

/// Refuses someone who can't be invited. Only for those the user adds: a
/// room another client wrote by its URN may stay.
fn check(one: &AttendeeInput) -> Result<(), ApiError> {
    if !is_email_address(&one.address) {
        return Err(ApiError::validation(format!(
            "{:?} is not an email address",
            one.address
        )));
    }
    check_name(one.name.as_deref())
}

/// Refuses a name iCalendar can't carry, for anyone added or renamed.
fn check_name(name: Option<&str>) -> Result<(), ApiError> {
    if name.is_some_and(|name| name.contains(char::is_control)) {
        return Err(ApiError::validation(
            "an attendee's name can't contain control characters",
        ));
    }
    Ok(())
}

pub(crate) fn same(one: &str, other: &str) -> bool {
    one.eq_ignore_ascii_case(other)
}

/// Whether two addresses are one, ignoring case, `mailto:` and the space
/// around.
pub(crate) fn same_address(one: &str, other: &str) -> bool {
    same(bare_address(one.trim()), bare_address(other.trim()))
}
