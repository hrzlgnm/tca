// Copyright 2026 hrzlgnm
// SPDX-License-Identifier: MIT

//! What one action changed in an Event, field by field, with the value on
//! either side (ADR 0026). Read forwards it repeats the action, backwards it
//! reverses it; either way each field is only written while it still holds
//! the value the patch expects.

use serde::{Deserialize, Serialize};

use super::{
    Changes, Clock, EventResource, IcalCst, IcalItem, IcalLine, PARTSTAT, RSVP, TZID, bare_address,
    has_recurrence_id, identity_of, is_component, is_vevent, prop_line, set_param, set_prop,
};

/// Fields the server or the scheduling rules maintain: a change to one is
/// no change the user would call one.
const MAINTAINED: [&str; 4] = ["DTSTAMP", "CREATED", "LAST-MODIFIED", "SEQUENCE"];

/// Times, zone, all-day state and the repeat rule are one field: restoring
/// only some of them could make an Event nobody made.
const WHEN: &str = "when";
/// Each excluded Occurrence is a field of its own, named by its whole line:
/// excluding one says nothing about the others.
const EXCLUDED: &str = "EXDATE";
/// An Override that only exists on one side of the change, as a whole.
const OVERRIDE: &str = "override";
const PEOPLE: &str = "people";
const REMINDERS: &str = "reminders";
/// The user's own marks: a change to them is no news to the attendees.
const OWN: [&str; 3] = [REMINDERS, "CATEGORIES", "TRANSP"];

/// One field's value before and after an action, as its content lines.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
struct Field {
    /// The Override it is in, by its RECURRENCE-ID line; the Primary if none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    at: Option<String>,
    name: String,
    before: Vec<String>,
    after: Vec<String>,
}

/// What an action changed in an Event: its Primary and its Overrides.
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
        let mut fields = changed(None, before.edited(), after.edited());
        let mut keys: Vec<String> = Vec::new();
        for key in before.override_keys().chain(after.override_keys()) {
            if !keys.contains(&key) {
                keys.push(key);
            }
        }
        for key in keys {
            let (was, is) = (before.override_at(&key), after.override_at(&key));
            if was.is_some() && is.is_some() {
                fields.extend(changed(Some(key), was, is));
            } else {
                fields.push(Field {
                    at: Some(key),
                    name: OVERRIDE.into(),
                    before: was.map(all_lines).unwrap_or_default(),
                    after: is.map(all_lines).unwrap_or_default(),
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
                    at: field.at.clone(),
                    name: field.name.clone(),
                    before: field.after.clone(),
                    after: field.before.clone(),
                })
                .collect(),
        }
    }

    /// The same fields with what `event` holds now as their value after:
    /// a server may rewrite what it is sent. One it spells so differently
    /// that it can't be found again stays as it was written.
    pub fn landed_as(&self, event: &EventResource) -> Self {
        let mut patch = self.respelled(event).unwrap_or_else(|Clash| self.clone());
        for field in &mut patch.fields {
            let named = field.name == OVERRIDE || field.name.starts_with(EXCLUDED);
            match value_in(event, field) {
                Some(now) if !(named && now.is_empty()) => field.after = now,
                _ => {}
            }
        }
        patch
    }

    /// What an edit replaced, when an earlier attempt of it replaced
    /// `earlier`: `self` is only what this attempt has left to write to `now`.
    /// A field that still holds what the earlier one wrote keeps the value
    /// from before that; any other was written by somebody else since.
    pub fn resuming(&self, earlier: &Self, now: &EventResource) -> Self {
        let earlier = earlier
            .respelled(now)
            .unwrap_or_else(|Clash| earlier.clone());
        let mut fields: Vec<Field> = earlier
            .fields
            .iter()
            .filter(|field| earlier.holds(now, field, &field.after) == Some(true))
            .cloned()
            .collect();
        for field in &self.fields {
            match fields
                .iter_mut()
                .find(|kept| kept.name == field.name && kept.at == field.at)
            {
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
        let patch = self.respelled(now).unwrap_or_else(|Clash| self.clone());
        let fields = patch
            .fields
            .iter()
            .filter(|field| {
                [&field.before, &field.after]
                    .into_iter()
                    .any(|value| patch.holds(now, field, value) == Some(true))
            })
            .cloned()
            .collect();
        Self { fields }
    }

    /// Whether `event` already holds every value this patch writes.
    pub fn stands_in(&self, event: &EventResource) -> bool {
        self.respelled(event).is_ok_and(|patch| {
            patch
                .fields
                .iter()
                .all(|field| patch.holds(event, field, &field.after) == Some(true))
        })
    }

    /// Whether `event` has every Occurrence this patch brings back, if maybe
    /// not as it wrote them: a server may rewrite an Override.
    pub(crate) fn is_back_in(&self, event: &EventResource) -> bool {
        self.respelled(event).is_ok_and(|patch| {
            patch.fields.iter().all(|field| {
                value_in(event, field).is_some_and(|now| {
                    let back = field.name == OVERRIDE && !field.after.is_empty();
                    same(&now, &field.after) || back && !now.is_empty()
                })
            })
        })
    }

    /// The same patch with each excluded Occurrence and each Override's time
    /// spelled as `event` has it: a server may write it in another zone. A
    /// clash if one to take out is not found, while `event` holds a time that
    /// can't be read.
    fn respelled(&self, event: &EventResource) -> Result<Self, Clash> {
        let mut patch = self.clone();
        for field in &mut patch.fields {
            if let Some(key) = &field.at {
                let there = event.override_keys().collect();
                match event.spelled_as(key, there) {
                    Ok(Some(now)) => {
                        // An Override as a whole names its time in its lines.
                        for line in field.before.iter_mut().chain(&mut field.after) {
                            if line == key {
                                line.clone_from(&now);
                            }
                        }
                        field.at = Some(now);
                    }
                    Ok(None) => {}
                    Err(Clash) if field.after.is_empty() => return Err(Clash),
                    Err(Clash) => {}
                }
                continue;
            }
            if !field.name.starts_with(EXCLUDED) {
                continue;
            }
            match event.excluded_as(&field.name) {
                Ok(Some(now)) => {
                    for side in [&mut field.before, &mut field.after] {
                        if !side.is_empty() {
                            *side = vec![now.clone()];
                        }
                    }
                    field.name = now;
                }
                Ok(None) => {}
                Err(Clash) if field.after.is_empty() => return Err(Clash),
                Err(Clash) => {}
            }
        }
        Ok(patch)
    }

    /// Whether this touches the Reminders and nothing else: those are the
    /// user's own, whoever organizes the Event.
    pub(crate) fn only_reminders(&self) -> bool {
        !self.is_empty() && self.fields.iter().all(|field| field.name == REMINDERS)
    }

    /// Writes every field, or none: one that holds neither the value
    /// expected nor the one to write was changed by somebody else.
    pub(crate) fn apply(&self, event: &mut EventResource) -> Result<(), Clash> {
        let patch = self.respelled(event)?;
        let mut missing = Vec::new();
        for field in &patch.fields {
            if patch.holds(event, field, &field.after).ok_or(Clash)? {
                continue;
            }
            if patch.holds(event, field, &field.before) != Some(true) {
                return Err(Clash);
            }
            missing.push(field);
        }
        if missing.iter().any(|field| field.moves_the_start()) && !patch.names_all_in(event) {
            return Err(Clash);
        }
        // All read before the first is written: one that can't be read must
        // not leave the others behind. The Override of a value that was just
        // read is there.
        let items = missing
            .iter()
            .map(|field| parsed(&field.after).ok_or(Clash))
            .collect::<Result<Vec<_>, _>>()?;
        // An Override that was cancelled asks its attendees anew.
        let returns = missing.iter().any(|field| field.replans());
        let was = event.clone();
        for (field, mut items) in missing.iter().zip(items) {
            if let Some(key) = &field.at
                && field.name == OVERRIDE
                && items.is_empty()
                && !returns
            {
                items = event.answered_since(key, &field.before);
            }
            let there = match &field.at {
                // Without an Override the Occurrence is the Series'.
                Some(key) => event.override_at(key).or_else(|| {
                    let series = event.edited().filter(|one| !has_recurrence_id(one));
                    series.filter(|_| !returns)
                }),
                None => event.edited(),
            };
            settle_answers(&mut items, there, returns);
            match &field.at {
                Some(key) if field.name == OVERRIDE => event.write_override(key, items),
                Some(key) => write_field(event.override_mut(key).ok_or(Clash)?, &field.name, items),
                None => write_field(event.primary_mut(), &field.name, items),
            }
        }
        if missing
            .iter()
            .any(|field| [WHEN, OVERRIDE].contains(&field.name.as_str()))
        {
            event.define_zones();
        }
        event.revised_since(&was);
        Ok(())
    }

    /// Whether `event` holds `value` for `field`, or `None` when the Override
    /// it is in is not there. An Override that only keeps an answer counts as
    /// none, unless this patch cancels or moves Occurrences.
    fn holds(&self, event: &EventResource, field: &Field, value: &[String]) -> Option<bool> {
        let none = |key| {
            field.name == OVERRIDE
                && value.is_empty()
                && !self.fields.iter().any(Field::replans)
                && event.only_answers(key)
        };
        Some(same(&value_in(event, field)?, value) || field.at.as_deref().is_some_and(none))
    }

    /// Whether every Override and excluded Occurrence of `event` is one this
    /// patch knows. Moving the Series under one it does not would leave that
    /// naming an Occurrence that no longer exists.
    fn names_all_in(&self, event: &EventResource) -> bool {
        let excluded = event
            .edited()
            .map(component_fields)
            .unwrap_or_default()
            .into_iter()
            .map(|(name, _)| name)
            .filter(|name| name.starts_with(EXCLUDED));
        event.override_keys().all(|key| {
            self.fields
                .iter()
                .any(|field| field.at.as_ref() == Some(&key))
        }) && excluded.into_iter().all(|name| {
            self.fields
                .iter()
                .any(|field| field.at.is_none() && field.name == name)
        })
    }
}

impl Field {
    /// Whether it changes which Occurrences there are, or when.
    fn replans(&self) -> bool {
        self.name == WHEN || self.name.starts_with(EXCLUDED)
    }

    /// Whether it changes the start that Overrides are counted from.
    fn moves_the_start(&self) -> bool {
        let start = |lines: &[String]| {
            lines
                .iter()
                .find(|line| line.starts_with("DTSTART"))
                .cloned()
        };
        self.at.is_none() && self.name == WHEN && start(&self.before) != start(&self.after)
    }
}

/// The RECURRENCE-ID line an Override is told by.
fn key_of(component: &IcalCst<'static>) -> Option<String> {
    prop_line(component, "RECURRENCE-ID").map(written)
}

impl EventResource {
    /// The Overrides beside the Event's Primary.
    fn overrides(&self) -> impl Iterator<Item = &IcalCst<'static>> {
        let primary = self.edited().map(std::ptr::from_ref);
        self.vevents().filter(move |component| {
            has_recurrence_id(component) && primary != Some(std::ptr::from_ref(*component))
        })
    }

    fn override_keys(&self) -> impl Iterator<Item = String> {
        self.overrides().filter_map(key_of)
    }

    fn override_at(&self, key: &str) -> Option<&IcalCst<'static>> {
        self.overrides()
            .find(|component| key_of(component).as_deref() == Some(key))
    }

    fn override_mut(&mut self, key: &str) -> Option<&mut IcalCst<'static>> {
        self.cst.items.iter_mut().find_map(|item| match item {
            IcalItem::Component(child)
                if is_vevent(child) && key_of(child).as_deref() == Some(key) =>
            {
                Some(&mut **child)
            }
            _ => None,
        })
    }

    /// Puts an Override's lines in place of those it has, or takes it out
    /// when there are none.
    fn write_override(&mut self, key: &str, mut items: Vec<IcalItem<'static>>) {
        let there = self.override_at(key).cloned();
        self.cst.items.retain(|item| {
            !matches!(item, IcalItem::Component(child)
                if is_vevent(child) && key_of(child).as_deref() == Some(key))
        });
        if items.is_empty() {
            return;
        }
        // Every VEVENT needs a DTSTAMP, and its revision unless that is the
        // first. No patch carries either.
        let mut component = there.unwrap_or_else(|| self.primary_mut().clone());
        let kept = ["DTSTAMP", "SEQUENCE"]
            .iter()
            .filter_map(|name| prop_line(&component, name).cloned());
        items.splice(0..0, kept.map(IcalItem::Prop).collect::<Vec<_>>());
        component.items = items;
        let last = self
            .cst
            .items
            .iter()
            .rposition(|item| matches!(item, IcalItem::Component(child) if is_vevent(child)))
            .map_or(self.cst.items.len(), |at| at + 1);
        self.cst
            .items
            .insert(last, IcalItem::Component(component.into()));
    }
}

impl EventResource {
    /// Gives each component of a Meeting that differs from `was` a later
    /// SEQUENCE than any it had: that is how attendees tell the update from
    /// what they have (RFC 5546 §2.1.4).
    fn revised_since(&mut self, was: &Self) {
        if !was.organizer_with_attendees() && !self.organizer_with_attendees() {
            return;
        }
        // One that has an Override on one side only is, on the other, what
        // the Series gives.
        let mut before: Vec<_> = was.vevents().map(shared).collect();
        before.extend(self.override_keys().filter_map(|key| was.given(&key)));
        let left = was.overrides().any(|gone| {
            key_of(gone).is_some_and(|key| {
                self.override_at(&key).is_none() && self.given(&key) != Some(shared(gone))
            })
        });
        let next = was.last_sequence().saturating_add(1).to_string();
        let primary = self.primary_mut();
        if left || !before.contains(&shared(primary)) {
            write_sequence(primary, &next);
        }
        for component in self.vevents_mut() {
            if has_recurrence_id(component) && !before.contains(&shared(component)) {
                write_sequence(component, &next);
            }
        }
    }

    /// What the attendees see of the Occurrence `key` names where the Series
    /// gives it, `None` if it does not or an Override stands there.
    fn given(&self, key: &str) -> Option<Fields> {
        if self.override_at(key).is_some() {
            return None;
        }
        self.generated(key).as_ref().map(shared)
    }

    /// The Override that changes nothing of what the Series gives for the
    /// Occurrence `key` names, whatever Override stands there.
    fn generated(&self, key: &str) -> Option<IcalCst<'static>> {
        let mut event = self.clone();
        event.write_override(key, Vec::new());
        let others = event.vevents().count();
        event
            .apply_override(key.rsplit(':').next()?, &Changes::default())
            .ok()?;
        let mut made = event.vevents().nth(others)?.clone();
        // Named as `key` does it: a server may write the time in another zone.
        let named = parsed(&[key.to_owned()])?.pop()?;
        let line = made.items.iter_mut().find(|item| {
            matches!(item, IcalItem::Prop(line)
                if line.name.get().eq_ignore_ascii_case("RECURRENCE-ID"))
        })?;
        *line = named;
        Some(made)
    }

    /// Whether the Override at `key` says nothing the Series does not, but
    /// for what its attendees answered.
    fn only_answers(&self, key: &str) -> bool {
        self.override_at(key).is_some_and(|there| {
            self.generated(key)
                .is_some_and(|made| content(&made) == content(there))
        })
    }

    /// What has to stay of the Override at `key` when it goes: attendees who
    /// answered for this Occurrence alone since it read `before`.
    fn answered_since(&self, key: &str, before: &[String]) -> Vec<IcalItem<'static>> {
        let (Some(there), Some(mut made)) = (self.override_at(key), self.generated(key)) else {
            return Vec::new();
        };
        let before = parsed(before).unwrap_or_default();
        let mut answered = false;
        for item in &mut made.items {
            let IcalItem::Prop(line) = item else { continue };
            if !is_attendee(line) {
                continue;
            }
            let who = address(line);
            if let (Some(now), Some(was)) = (attendee(&there.items, &who), attendee(&before, &who))
                && answer(now) != answer(was)
                && answer(now) != answer(line)
            {
                take_answer(line, now);
                answered = true;
            }
        }
        if answered {
            parsed(&all_lines(&made)).unwrap_or_default()
        } else {
            Vec::new()
        }
    }

    pub(crate) fn last_sequence(&self) -> u32 {
        self.vevents()
            .filter_map(|event| {
                let line = prop_line(event, "SEQUENCE")?;
                line.raw_value_str().trim().parse().ok()
            })
            .max()
            .unwrap_or(0)
    }

    fn vevents_mut(&mut self) -> impl Iterator<Item = &mut IcalCst<'static>> {
        self.cst.items.iter_mut().filter_map(|item| match item {
            IcalItem::Component(child) if is_vevent(child) => Some(&mut **child),
            _ => None,
        })
    }

    /// This Event as it goes back on a server that had it deleted. The
    /// cancellation of a Meeting ended its attendees' Replies, and was one
    /// revision itself: they are asked again, by a later one.
    pub(crate) fn brought_back(mut self) -> Self {
        if self.organizer_with_attendees() {
            let next = self.last_sequence().saturating_add(2).to_string();
            for component in self.vevents_mut() {
                settle_answers(&mut component.items, None, true);
                write_sequence(component, &next);
            }
        }
        self
    }

    /// Whether the user would call both the same Event: every field equal
    /// but those the server or the scheduling rules maintain. A zone counts
    /// by the times it gives, for a server may spell its definition anew.
    pub fn same_content(&self, other: &Self) -> bool {
        self.uid() == other.uid() && self.times() == other.times() && whole(self) == whole(other)
    }
}

fn write_sequence(component: &mut IcalCst<'static>, next: &str) {
    if prop_line(component, "SEQUENCE").is_none() {
        component.push_line(IcalLine::text("SEQUENCE", next.to_owned()));
    } else {
        set_prop(component, "SEQUENCE", next);
    }
}

fn is_attendee(line: &IcalLine<'_>) -> bool {
    line.name.get().eq_ignore_ascii_case("ATTENDEE")
}

fn address(line: &IcalLine<'_>) -> String {
    bare_address(line.raw_value_str().trim()).to_ascii_lowercase()
}

fn attendee<'a>(items: &'a [IcalItem<'static>], who: &str) -> Option<&'a IcalLine<'static>> {
    items.iter().find_map(|item| match item {
        IcalItem::Prop(line) if is_attendee(line) && address(line) == who => Some(line),
        _ => None,
    })
}

/// What an attendee's line says they answered.
fn answer(line: &IcalLine<'_>) -> Vec<String> {
    let params = line.params.iter();
    let mut answer: Vec<String> = params
        .filter(|param| is_answer(param.name.get()))
        .map(|param| param.to_string().to_ascii_uppercase())
        .collect();
    answer.sort();
    answer
}

fn take_answer(line: &mut IcalLine<'static>, from: &IcalLine<'static>) {
    line.params.retain(|param| !is_answer(param.name.get()));
    let answer = from.params.iter().filter(|one| is_answer(one.name.get()));
    line.params.extend(answer.cloned());
}

/// Gives the attendees in `items`, about to be written, the answers they
/// have in `there`, the component they go to. One that is not in it was
/// cancelled, and so was everybody if the whole component `returns`: those
/// have to answer again.
fn settle_answers(
    items: &mut [IcalItem<'static>],
    there: Option<&IcalCst<'static>>,
    returns: bool,
) {
    let organizer = items.iter().find_map(|item| match item {
        IcalItem::Prop(line) if line.name.get().eq_ignore_ascii_case("ORGANIZER") => {
            Some(address(line))
        }
        _ => None,
    });
    let Some(organizer) = organizer else { return };
    for item in items {
        let IcalItem::Prop(line) = item else { continue };
        if !is_attendee(line) || address(line) == organizer {
            continue;
        }
        if let Some(now) = there.and_then(|there| attendee(&there.items, &address(line))) {
            take_answer(line, now);
        } else if there.is_some() || returns {
            set_param::<PARTSTAT>(line, "NEEDS-ACTION");
            set_param::<RSVP>(line, "TRUE");
        }
    }
}

/// Whether a parameter says what an attendee answered: a server takes RSVP
/// away once they did.
fn is_answer(param: &str) -> bool {
    ["PARTSTAT", "RSVP"]
        .iter()
        .any(|answer| param.eq_ignore_ascii_case(answer))
}

/// A stored line as it is compared: what an attendee answered is not the
/// organizer's change.
fn compared(line: &str) -> String {
    if !line.starts_with("ATTENDEE") {
        return line.to_owned();
    }
    let Some(Some(IcalItem::Prop(mut parsed))) =
        parsed(&[line.to_owned()]).map(|items| items.into_iter().next())
    else {
        return line.to_owned();
    };
    parsed.params.retain(|param| !is_answer(param.name.get()));
    written(&parsed)
}

/// Every VEVENT's fields, sorted: their order is no content.
fn whole(event: &EventResource) -> Vec<Fields> {
    let mut all: Vec<_> = event.vevents().map(content).collect();
    all.sort();
    all
}

/// A VEVENT's fields as they are compared, sorted.
type Fields = Vec<(String, Vec<String>)>;

fn content(component: &IcalCst<'static>) -> Fields {
    let mut fields = component_fields(component);
    for (_, lines) in &mut fields {
        lines.iter_mut().for_each(|line| *line = compared(line));
        lines.sort();
    }
    fields.sort();
    fields
}

/// [`content`] without the user's own marks: what the attendees see.
fn shared(component: &IcalCst<'static>) -> Fields {
    let mut fields = content(component);
    fields.retain(|(name, _)| !OWN.contains(&name.as_str()));
    fields
}

/// The fields that differ between two states of one component.
fn changed(
    at: Option<String>,
    before: Option<&IcalCst<'static>>,
    after: Option<&IcalCst<'static>>,
) -> Vec<Field> {
    let before = before.map(component_fields).unwrap_or_default();
    let after = after.map(component_fields).unwrap_or_default();
    let mut fields: Vec<Field> = Vec::new();
    for (name, _) in before.iter().chain(&after) {
        if fields.iter().any(|field| field.name == *name) {
            continue;
        }
        let (was, is) = (value(&before, name), value(&after, name));
        if !same(&was, &is) {
            fields.push(Field {
                at: at.clone(),
                name: name.clone(),
                before: was,
                after: is,
            });
        }
    }
    fields
}

fn value(fields: &[(String, Vec<String>)], name: &str) -> Vec<String> {
    fields
        .iter()
        .find(|(field, _)| field == name)
        .map(|(_, lines)| lines.clone())
        .unwrap_or_default()
}

/// Every line of a component that is content of the user's.
fn all_lines(component: &IcalCst<'static>) -> Vec<String> {
    component_fields(component)
        .into_iter()
        .flat_map(|(_, lines)| lines)
        .collect()
}

/// What `event` holds for `field`, or `None` when the Override it is in is
/// not there.
fn value_in(event: &EventResource, field: &Field) -> Option<Vec<String>> {
    let component = match &field.at {
        None => event.edited(),
        Some(key) if field.name == OVERRIDE => {
            return Some(event.override_at(key).map(all_lines).unwrap_or_default());
        }
        Some(key) => event.override_at(key),
    }?;
    Some(value(&component_fields(component), &field.name))
}

/// Whether two values are the same whatever order their lines are in.
fn same(a: &[String], b: &[String]) -> bool {
    let sorted = |lines: &[String]| {
        let mut lines: Vec<String> = lines.iter().map(|line| compared(line)).collect();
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
        "DTSTART" | "DTEND" | "DURATION" | "RRULE" | "RDATE" => WHEN.into(),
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
                if line.name.get().eq_ignore_ascii_case(EXCLUDED) {
                    for one in excluded_in(line) {
                        add(one.clone(), one);
                    }
                } else if let Some(name) = field_name(line.name.get()) {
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
fn written(line: &IcalLine<'_>) -> String {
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
    let value = unfolded(&line.raw_value_str());
    if line.name.get().eq_ignore_ascii_case("RRULE") {
        // Servers reorder a rule's parts, which means nothing. Old readers
        // want FREQ first (RFC 5545 3.3.10).
        let mut parts: Vec<String> = value.split(';').map(str::to_ascii_uppercase).collect();
        parts.sort_by_key(|part| (!part.starts_with("FREQ="), part.clone()));
        text.push_str(&parts.join(";"));
    } else {
        text.push_str(&value);
    }
    text
}

impl EventResource {
    /// The line that excludes the Occurrence `line` does, if it is another
    /// one. A clash if there is none and one of them can't be read.
    fn excluded_as(&self, line: &str) -> Result<Option<String>, Clash> {
        let there = self
            .primary()
            .into_iter()
            .flat_map(|primary| &primary.items)
            .filter_map(|item| match item {
                IcalItem::Prop(line) if line.name.get().eq_ignore_ascii_case(EXCLUDED) => {
                    Some(excluded_in(line))
                }
                _ => None,
            })
            .flatten()
            .collect();
        self.spelled_as(line, there)
    }

    /// The line of `there` that names the Occurrence `line` does, if it is
    /// another one. A clash if there is none and one of them can't be read.
    fn spelled_as(&self, line: &str, there: Vec<String>) -> Result<Option<String>, Clash> {
        if there.is_empty() || there.iter().any(|one| one == line) {
            return Ok(None);
        }
        let at = line.rsplit(':').next().unwrap_or_default();
        let clock = self.clock_for(at).map_err(|_| Clash)?;
        let identity = |line: &str| named_identity(line, &clock);
        let want = identity(line).ok_or(Clash)?;
        if let Some(same) = there.iter().find(|one| identity(one) == Some(want)) {
            return Ok(Some(same.clone()));
        }
        if there.iter().any(|one| identity(one).is_none()) {
            return Err(Clash);
        }
        Ok(None)
    }
}

/// Which Occurrence a RECURRENCE-ID line, or an EXDATE line with one value,
/// names.
fn named_identity(line: &str, clock: &Clock) -> Option<super::IcalRecurDateTime> {
    parsed(&[line.to_owned()])?
        .iter()
        .find_map(|item| match item {
            IcalItem::Prop(line) => {
                let tzid = line.param::<TZID>().map(|tzid| tzid.into_owned());
                identity_of(line.raw_value_str().trim(), tzid.as_deref(), clock)
            }
            _ => None,
        })
}

/// An EXDATE as one line for each Occurrence it excludes.
fn excluded_in(line: &IcalLine<'_>) -> Vec<String> {
    let text = written(line);
    // Not the first colon: a quoted parameter may hold one.
    let values = unfolded(&line.raw_value_str());
    let name = text
        .strip_suffix(values.as_str())
        .and_then(|name| name.strip_suffix(':'))
        .unwrap_or(&text);
    values
        .split(',')
        .map(|one| format!("{name}:{}", one.trim()))
        .collect()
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
    if name.starts_with(EXCLUDED) {
        let kept: Vec<String> = component
            .items
            .iter()
            .filter_map(|item| match item {
                IcalItem::Prop(line) if line.name.get().eq_ignore_ascii_case(EXCLUDED) => {
                    Some(excluded_in(line))
                }
                _ => None,
            })
            .flatten()
            .filter(|one| one != name)
            .collect();
        let mut items = parsed(&kept).unwrap_or_default();
        items.extend(lines);
        let excludes = |item: &IcalItem<'static>| {
            matches!(item, IcalItem::Prop(line)
            if line.name.get().eq_ignore_ascii_case(EXCLUDED))
        };
        return write_items(component, excludes, items);
    }
    write_items(
        component,
        |item| match item {
            IcalItem::Prop(line) => field_name(line.name.get()).is_some_and(|field| field == name),
            IcalItem::Component(child) if is_component(child, "VALARM") => name == REMINDERS,
            IcalItem::Component(child) => is_component(child, name),
            IcalItem::Opaque(_) => false,
        },
        lines,
    );
}

/// Replaces the items that belong with `items`.
fn write_items(
    component: &mut IcalCst<'static>,
    belongs: impl Fn(&IcalItem<'static>) -> bool,
    items: Vec<IcalItem<'static>>,
) {
    let nested_from = component
        .items
        .iter()
        .position(|item| matches!(item, IcalItem::Component(_)))
        .unwrap_or(component.items.len());
    let at = component
        .items
        .iter()
        .position(&belongs)
        .unwrap_or(nested_from);
    component.items.retain(|item| !belongs(item));
    let at = at.min(component.items.len());
    component.items.splice(at..at, items);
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

    /// A daily Series in Berlin with `lines` in its Primary and `others`
    /// behind it.
    fn daily(lines: &str, others: &str) -> EventResource {
        event(&format!(
            "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//tca//tests//EN\r\nBEGIN:VEVENT\r\n\
             UID:s@tca\r\nDTSTAMP:20261201T000000Z\r\n\
             DTSTART;TZID=Europe/Berlin:20261214T090000\r\n\
             DTEND;TZID=Europe/Berlin:20261214T100000\r\nRRULE:FREQ=DAILY\r\n\
             SUMMARY:Standup\r\n{lines}END:VEVENT\r\n{others}END:VCALENDAR\r\n"
        ))
    }

    fn text(event: &EventResource) -> String {
        String::from_utf8(event.to_bytes()).unwrap()
    }

    const DROPPED: &str = "EXDATE;TZID=Europe/Berlin:20261216T090000\r\n";

    #[test]
    fn an_exclusion_the_server_wrote_on_another_clock_is_taken_back() {
        let drop = Patch::between(&daily("", ""), &daily(DROPPED, ""));
        // With another one that stays, in one line.
        let server = daily("EXDATE:20261216T080000Z,20261217T080000Z\r\n", "");
        for undo in [drop.reversed(), drop.landed_as(&server).reversed()] {
            assert!(drop.stands_in(&server) && !undo.stands_in(&server));
            let mut now = server.clone();
            undo.apply(&mut now).unwrap();
            let now = text(&now);
            assert!(!now.contains("20261216T"), "{now}");
            assert!(now.contains("20261217T080000Z"), "{now}");
        }
    }

    #[test]
    fn an_exclusion_is_not_said_to_be_gone_if_one_there_cannot_be_read() {
        let undo = Patch::between(&daily("", ""), &daily(DROPPED, "")).reversed();
        let mut now = daily("EXDATE;TZID=Nowhere:20261216T030000\r\n", "");
        assert_eq!(undo.apply(&mut now), Err(Clash));
        // One that reads as another Occurrence is no obstacle.
        let mut now = daily("EXDATE:20261217T080000Z\r\n", "");
        undo.apply(&mut now).unwrap();
    }

    /// However the Occurrence is spelled: an Override that says what the Series
    /// says is no revision, one that says more is.
    #[test]
    fn an_override_of_only_own_marks_is_no_revision() {
        let series = |start: &str| {
            event(&format!(
                "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//tca//tests//EN\r\n\
                 BEGIN:VEVENT\r\nUID:s@tca\r\nDTSTAMP:20261201T000000Z\r\nSEQUENCE:3\r\n\
                 DTSTART{start}\r\nRRULE:FREQ=DAILY\r\nSUMMARY:Standup\r\n\
                 ORGANIZER:mailto:me@example.org\r\nATTENDEE:mailto:bob@example.org\r\n\
                 END:VEVENT\r\nEND:VCALENDAR\r\n"
            ))
        };
        let own = Changes {
            categories: Some(vec!["Deep work".into()]),
            ..Changes::default()
        };
        let news = Changes {
            summary: Some("Once".into()),
            ..Changes::default()
        };
        for (start, id) in [
            (":20261214T090000Z", "20261216T090000Z"),
            (";TZID=Europe/Berlin:20261214T090000", "20261216T080000Z"),
            (";VALUE=DATE:20261214", "20261216"),
        ] {
            let before = series(start);
            for (changes, revises) in [(&own, false), (&news, true)] {
                let mut after = before.clone();
                after.apply_override(id, changes).unwrap();
                let undo = Patch::between(&before, &after).reversed();
                let mut now = after.clone();
                let was = now.last_sequence();
                undo.apply(&mut now).unwrap();
                assert_eq!(now.overrides().count(), 0);
                assert_eq!(now.last_sequence() > was, revises, "{start}");
            }
        }
    }

    #[test]
    fn an_all_day_exclusion_is_found_by_its_day() {
        let all_day = |lines: &str| {
            event(&format!(
                "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//tca//tests//EN\r\n\
                 BEGIN:VEVENT\r\nUID:d@tca\r\nDTSTAMP:20261201T000000Z\r\n\
                 DTSTART;VALUE=DATE:20261214\r\nDTEND;VALUE=DATE:20261215\r\n\
                 RRULE:FREQ=DAILY\r\n{lines}END:VEVENT\r\nEND:VCALENDAR\r\n"
            ))
        };
        let undo =
            Patch::between(&all_day(""), &all_day("EXDATE;VALUE=DATE:20261216\r\n")).reversed();
        let mut now = all_day("EXDATE:20261216,20261217\r\n");
        undo.apply(&mut now).unwrap();
        let now = text(&now);
        assert!(
            !now.contains("20261216") && now.contains("20261217"),
            "{now}"
        );
    }

    #[test]
    fn a_restored_override_brings_the_definition_of_its_zone() {
        let other = "BEGIN:VEVENT\r\nUID:s@tca\r\nDTSTAMP:20261201T000000Z\r\n\
            RECURRENCE-ID;TZID=Europe/Berlin:20261216T090000\r\n\
            DTSTART;TZID=America/New_York:20261216T110000\r\n\
            DTEND;TZID=America/New_York:20261216T120000\r\n\
            SUMMARY:Standup\r\nEND:VEVENT\r\n";
        let mut now = daily(DROPPED, "");
        Patch::between(&daily("", other), &now)
            .reversed()
            .apply(&mut now)
            .unwrap();
        let now = text(&now);
        assert_eq!(now.matches("TZID:America/New_York").count(), 1, "{now}");
        assert_eq!(now.matches("TZID:Europe/Berlin").count(), 1, "{now}");
    }

    #[test]
    fn a_colon_in_a_parameter_does_not_split_an_exclusion() {
        let written = "EXDATE;X-FROM=\"mailto:a@example.org\":20261215T090000Z,20261216T090000Z";
        let items = parsed(&[written.into()]).unwrap();
        let Some(IcalItem::Prop(line)) = items.first() else {
            panic!("an EXDATE")
        };
        assert_eq!(
            excluded_in(line),
            [
                "EXDATE;X-FROM=\"mailto:a@example.org\":20261215T090000Z",
                "EXDATE;X-FROM=\"mailto:a@example.org\":20261216T090000Z",
            ]
        );
    }

    /// An Override may carry an EXDATE of its own, which says nothing of the
    /// Series' one.
    #[test]
    fn an_exclusion_is_only_named_by_a_field_of_the_series() {
        let line = "EXDATE:20261216T090000Z";
        let event = event(&EVENT.replace("SUMMARY", &format!("{line}\r\nSUMMARY")));
        let named = |at: Option<&str>| {
            let field = Field {
                at: at.map(str::to_owned),
                name: line.into(),
                before: vec![],
                after: vec![line.into()],
            };
            Patch {
                fields: vec![field],
            }
            .names_all_in(&event)
        };
        assert!(named(None));
        assert!(!named(Some("RECURRENCE-ID:20261215T090000Z")));
    }
}
