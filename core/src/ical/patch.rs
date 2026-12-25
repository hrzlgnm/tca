// Copyright 2026 hrzlgnm
// SPDX-License-Identifier: MIT

//! What one action changed in an Event, field by field, with the value on
//! either side (ADR 0026). Read forwards it repeats the action, backwards it
//! reverses it; either way each field is only written while it still holds
//! the value the patch expects.

use serde::{Deserialize, Serialize};

use super::{EventResource, IcalCst, IcalItem, is_component, is_vevent};

/// Fields the server or the scheduling rules maintain: a change to one is
/// no change the user would call one.
const MAINTAINED: [&str; 4] = ["DTSTAMP", "CREATED", "LAST-MODIFIED", "SEQUENCE"];

/// Times, zone, all-day state and the repeat rule are one field: restoring
/// only some of them could make an Event nobody made.
const WHEN: &str = "when";
const PEOPLE: &str = "people";
const REMINDERS: &str = "reminders";

/// One field's value before and after an action, as its content lines.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
struct Field {
    name: String,
    before: Vec<String>,
    after: Vec<String>,
}

/// What an action changed in an Event's Primary.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Patch {
    fields: Vec<Field>,
}

/// A field no longer holds the value the patch expects.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Clash;

impl Patch {
    /// What turned `before` into `after`.
    pub fn between(before: &EventResource, after: &EventResource) -> Self {
        let (before, after) = (fields_of(before), fields_of(after));
        let value = |fields: &[(String, Vec<String>)], name: &str| {
            fields
                .iter()
                .find(|(field, _)| field == name)
                .map(|(_, lines)| lines.clone())
                .unwrap_or_default()
        };
        let mut names: Vec<&String> = before.iter().map(|(name, _)| name).collect();
        names.extend(after.iter().map(|(name, _)| name));
        let mut fields: Vec<Field> = Vec::new();
        for name in names {
            if fields.iter().any(|field| &field.name == name) {
                continue;
            }
            let (was, is) = (value(&before, name), value(&after, name));
            if !same(&was, &is) {
                fields.push(Field {
                    name: name.clone(),
                    before: was,
                    after: is,
                });
            }
        }
        Self { fields }
    }

    pub fn is_empty(&self) -> bool {
        self.fields.is_empty()
    }

    /// The patch that takes this one back.
    pub fn reversed(&self) -> Self {
        Self {
            fields: self
                .fields
                .iter()
                .map(|field| Field {
                    name: field.name.clone(),
                    before: field.after.clone(),
                    after: field.before.clone(),
                })
                .collect(),
        }
    }

    /// The same fields with what `event` holds now as their value after:
    /// a server may rewrite what it is sent.
    pub fn landed_as(&self, event: &EventResource) -> Self {
        self.with(event, |field, now| field.after = now)
    }

    /// The same fields with what `event` holds now as their value before.
    pub fn starting_from(&self, event: &EventResource) -> Self {
        self.with(event, |field, now| field.before = now)
    }

    fn with(&self, event: &EventResource, set: impl Fn(&mut Field, Vec<String>)) -> Self {
        let mut patch = self.clone();
        for field in &mut patch.fields {
            let now = value_in(event, &field.name);
            set(field, now);
        }
        patch
    }

    /// What an edit replaced, when an earlier attempt of it replaced
    /// `earlier`: `self` is only what this attempt has left to write to `now`.
    /// A field that still holds what the earlier one wrote keeps the value
    /// from before that; any other was written by somebody else since.
    pub fn resuming(&self, earlier: &Self, now: &EventResource) -> Self {
        let mut fields: Vec<Field> = earlier
            .fields
            .iter()
            .filter(|field| same(&value_in(now, &field.name), &field.after))
            .cloned()
            .collect();
        for field in &self.fields {
            match fields.iter_mut().find(|kept| kept.name == field.name) {
                Some(kept) => kept.after.clone_from(&field.after),
                None => fields.push(field.clone()),
            }
        }
        Self { fields }
    }

    /// What of this unanswered attempt still counts once `now` was seen: a
    /// field that holds neither its value from before nor the one written
    /// was set by somebody else since.
    pub fn unless_overtaken(&self, now: &EventResource) -> Self {
        let mut patch = self.clone();
        patch.fields.retain(|field| {
            let held = value_in(now, &field.name);
            same(&held, &field.before) || same(&held, &field.after)
        });
        patch
    }

    /// Whether `event` already holds every value this patch writes.
    pub fn stands_in(&self, event: &EventResource) -> bool {
        self.fields
            .iter()
            .all(|field| same(&value_in(event, &field.name), &field.after))
    }

    /// Whether this touches the Reminders and nothing else: those are the
    /// user's own, whoever organizes the Event.
    pub(crate) fn only_reminders(&self) -> bool {
        !self.is_empty() && self.fields.iter().all(|field| field.name == REMINDERS)
    }

    /// Writes every field, or none: one that holds neither the value
    /// expected nor the one to write was changed by somebody else.
    pub(crate) fn apply(&self, event: &mut EventResource) -> Result<(), Clash> {
        let mut missing = Vec::new();
        for field in &self.fields {
            let now = value_in(event, &field.name);
            if same(&now, &field.after) {
                continue;
            }
            if !same(&now, &field.before) {
                return Err(Clash);
            }
            missing.push(field);
        }
        // All read before the first is written: one that can't be read must
        // not leave the others behind.
        let lines = missing
            .iter()
            .map(|field| parsed(&field.after).ok_or(Clash))
            .collect::<Result<Vec<_>, _>>()?;
        for (field, lines) in missing.iter().zip(lines) {
            write_field(event.primary_mut(), &field.name, lines);
        }
        if missing.iter().any(|field| field.name == WHEN) {
            event.define_zones();
        }
        Ok(())
    }
}

impl EventResource {
    /// Whether the user would call both the same Event: every field equal
    /// but those the server or the scheduling rules maintain. A zone counts
    /// by the times it gives, for a server may spell its definition anew.
    pub fn same_content(&self, other: &Self) -> bool {
        self.uid() == other.uid() && self.times() == other.times() && whole(self) == whole(other)
    }
}

/// Every VEVENT's fields, sorted: their order is no content.
fn whole(event: &EventResource) -> Vec<Vec<(String, Vec<String>)>> {
    let mut all: Vec<_> = event
        .vevents()
        .map(|component| {
            let mut fields = component_fields(component);
            fields.iter_mut().for_each(|(_, lines)| lines.sort());
            fields.sort();
            fields
        })
        .collect();
    all.sort();
    all
}

fn fields_of(event: &EventResource) -> Vec<(String, Vec<String>)> {
    event.edited().map(component_fields).unwrap_or_default()
}

fn value_in(event: &EventResource, name: &str) -> Vec<String> {
    fields_of(event)
        .into_iter()
        .find(|(field, _)| field == name)
        .map(|(_, lines)| lines)
        .unwrap_or_default()
}

/// Whether two values are the same whatever order their lines are in.
fn same(a: &[String], b: &[String]) -> bool {
    let sorted = |lines: &[String]| {
        let mut lines = lines.to_vec();
        lines.sort();
        lines
    };
    sorted(a) == sorted(b)
}

/// The field a property line belongs to, or `None` for one that is no
/// content of the user's.
fn field_name(property: &str) -> Option<String> {
    let name = property.to_ascii_uppercase();
    if MAINTAINED.contains(&name.as_str()) {
        return None;
    }
    Some(match name.as_str() {
        "DTSTART" | "DTEND" | "DURATION" | "RRULE" | "RDATE" | "EXDATE" => WHEN.into(),
        "ORGANIZER" | "ATTENDEE" => PEOPLE.into(),
        _ => name,
    })
}

/// A VEVENT's fields in the order it first writes them.
fn component_fields(component: &IcalCst<'static>) -> Vec<(String, Vec<String>)> {
    let mut fields: Vec<(String, Vec<String>)> = Vec::new();
    let mut add = |name: String, line: String| match fields.iter_mut().find(|(it, _)| *it == name) {
        Some((_, lines)) => lines.push(line),
        None => fields.push((name, vec![line])),
    };
    for item in &component.items {
        match item {
            IcalItem::Prop(line) => {
                if let Some(name) = field_name(line.name.get()) {
                    add(name, written(line));
                }
            }
            IcalItem::Component(child) => {
                let text = nested(child);
                let name = if is_component(child, "VALARM") {
                    REMINDERS.to_owned()
                } else {
                    child
                        .begin
                        .as_ref()
                        .map(|begin| begin.raw_value_str().trim().to_ascii_uppercase())
                        .unwrap_or_default()
                };
                add(name, text);
            }
            IcalItem::Opaque(_) => {}
        }
    }
    fields
}

/// A property as one unfolded line, its parameters in a fixed order and
/// without the server's delivery marks. A plain TRANSP or CLASS default
/// stays as written: tca writes and removes those lines itself.
fn written(line: &super::IcalLine<'_>) -> String {
    let mut params: Vec<String> = line
        .params
        .iter()
        .filter(|param| {
            !["SCHEDULE-STATUS", "SCHEDULE-FORCE-SEND"]
                .iter()
                .any(|mark| param.name.get().eq_ignore_ascii_case(mark))
        })
        .map(|param| unfolded(&param.to_string()))
        .collect();
    params.sort();
    let mut text = line.name.get().to_ascii_uppercase();
    for param in params {
        text.push(';');
        text.push_str(param.trim_start_matches(';'));
    }
    text.push(':');
    text.push_str(&unfolded(&line.raw_value_str()));
    text
}

/// A nested component as one string of its unfolded lines.
fn nested(component: &IcalCst<'_>) -> String {
    let kind = component
        .begin
        .as_ref()
        .map(|begin| begin.raw_value_str().trim().to_ascii_uppercase())
        .unwrap_or_default();
    let mut text = format!("BEGIN:{kind}\r\n");
    for item in &component.items {
        match item {
            IcalItem::Prop(line) => {
                text.push_str(&written(line));
                text.push_str("\r\n");
            }
            IcalItem::Component(child) => {
                text.push_str(&nested(child));
                text.push_str("\r\n");
            }
            IcalItem::Opaque(_) => {}
        }
    }
    text.push_str(&format!("END:{kind}"));
    text
}

fn unfolded(text: &str) -> String {
    text.replace("\r\n ", "")
        .replace("\r\n\t", "")
        .replace("\n ", "")
        .replace("\n\t", "")
        .trim_end_matches(['\r', '\n'])
        .to_owned()
}

/// A field's stored lines as items to write into a component.
fn parsed(lines: &[String]) -> Option<Vec<IcalItem<'static>>> {
    if lines.is_empty() {
        return Some(vec![]);
    }
    let raw = format!(
        "BEGIN:VCALENDAR\r\nBEGIN:VEVENT\r\n{}\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n",
        lines.join("\r\n")
    );
    let calendar = IcalCst::parse(raw.as_bytes()).ok()?;
    calendar.items.into_iter().find_map(|item| match item {
        IcalItem::Component(event) if is_vevent(&event) => Some(event.into_static().items),
        _ => None,
    })
}

/// Replaces a field's lines where the first of them stood, or before the
/// first nested component when it had none.
fn write_field(component: &mut IcalCst<'static>, name: &str, lines: Vec<IcalItem<'static>>) {
    let belongs = |item: &IcalItem<'static>| match item {
        IcalItem::Prop(line) => field_name(line.name.get()).is_some_and(|field| field == name),
        IcalItem::Component(child) => {
            if is_component(child, "VALARM") {
                name == REMINDERS
            } else {
                is_component(child, name)
            }
        }
        IcalItem::Opaque(_) => false,
    };
    let nested_from = component
        .items
        .iter()
        .position(|item| matches!(item, IcalItem::Component(_)))
        .unwrap_or(component.items.len());
    let at = component
        .items
        .iter()
        .position(belongs)
        .unwrap_or(nested_from);
    component.items.retain(|item| !belongs(item));
    let at = at.min(component.items.len());
    component.items.splice(at..at, lines);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ical::{Changes, Edit};

    const EVENT: &str = "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//tca//tests//EN\r\n\
        BEGIN:VEVENT\r\nUID:a@tca\r\nDTSTAMP:20261201T000000Z\r\n\
        DTSTART:20261214T090000Z\r\nDTEND:20261214T091500Z\r\nSUMMARY:Standup\r\n\
        LOCATION:Room 1\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n";

    fn event(raw: &str) -> EventResource {
        EventResource::parse(raw.as_bytes()).unwrap()
    }

    fn edited(event: &EventResource, changes: Changes) -> EventResource {
        let mut after = event.clone();
        after.try_apply(&Edit::Update(changes)).unwrap();
        after
    }

    #[test]
    fn reversing_a_patch_restores_only_what_the_edit_changed() {
        let before = event(EVENT);
        let after = edited(
            &before,
            Changes {
                summary: Some("Daily".into()),
                reminders: Some(vec![600]),
                ..Changes::default()
            },
        );
        let undo = Patch::between(&before, &after).reversed();
        let mut now = event(
            &String::from_utf8(after.to_bytes())
                .unwrap()
                .replace("Room 1", "Room 2"),
        );
        undo.apply(&mut now).unwrap();
        assert_eq!(now.summary().as_deref(), Some("Standup"));
        assert!(now.reminder_offsets("").is_empty());
        assert!(
            String::from_utf8(now.to_bytes())
                .unwrap()
                .contains("Room 2")
        );
    }

    #[test]
    fn one_clashing_field_writes_nothing() {
        let before = event(EVENT);
        let after = edited(
            &before,
            Changes {
                summary: Some("Daily".into()),
                location: Some("Room 9".into()),
                ..Changes::default()
            },
        );
        let undo = Patch::between(&before, &after).reversed();
        let mut now = event(
            &String::from_utf8(after.to_bytes())
                .unwrap()
                .replace("Daily", "Theirs"),
        );
        let untouched = now.to_bytes();
        assert_eq!(undo.apply(&mut now), Err(Clash));
        assert_eq!(now.to_bytes(), untouched);
    }

    #[test]
    fn a_value_that_cannot_be_read_writes_nothing() {
        let before = event(EVENT);
        let after = edited(
            &before,
            Changes {
                summary: Some("Daily".into()),
                location: Some("Room 9".into()),
                ..Changes::default()
            },
        );
        let mut undo = Patch::between(&before, &after).reversed();
        undo.fields.last_mut().unwrap().after = vec!["BEGIN:VALARM".into()];
        let mut now = after.clone();
        assert_eq!(undo.apply(&mut now), Err(Clash));
        assert_eq!(now.to_bytes(), after.to_bytes());
    }

    #[test]
    fn a_zone_that_moves_the_event_is_other_content_and_one_that_does_not_is_the_same() {
        let zoned = |offset: &str, name: &str| {
            event(
                &EVENT
                    .replace(
                        "DTSTART:20261214T090000Z",
                        "DTSTART;TZID=Own:20261214T090000",
                    )
                    .replace("DTEND:20261214T091500Z", "DTEND;TZID=Own:20261214T091500")
                    .replace(
                        "BEGIN:VEVENT",
                        &format!(
                            "BEGIN:VTIMEZONE\r\nTZID:Own\r\nBEGIN:STANDARD\r\n\
                             DTSTART:19700101T000000\r\nTZOFFSETFROM:{offset}\r\n\
                             TZOFFSETTO:{offset}\r\nTZNAME:{name}\r\nEND:STANDARD\r\n\
                             END:VTIMEZONE\r\nBEGIN:VEVENT"
                        ),
                    ),
            )
        };
        let one = zoned("+0100", "A");
        assert!(one.same_content(&zoned("+0100", "B")));
        assert!(!one.same_content(&zoned("+0200", "A")));
    }

    #[test]
    fn folding_parameter_order_and_server_fields_are_no_change() {
        let a = event(&EVENT.replace(
            "DTSTART:20261214T090000Z",
            "DTSTART;X-A=1;VALUE=DATE-TIME:20261214T090000Z",
        ));
        let b = event(
            &EVENT
                .replace(
                    "DTSTART:20261214T090000Z",
                    "DTSTART;VALUE=DATE-TIME;X-A=1:20261214T090000Z",
                )
                .replace("SUMMARY:Standup", "SUMMARY:Stan\r\n dup\r\nSEQUENCE:4")
                .replace("DTSTAMP:20261201", "DTSTAMP:20261202"),
        );
        assert!(Patch::between(&a, &b).is_empty());
        assert!(a.same_content(&b));
    }
}
