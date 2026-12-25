// Copyright 2026 hrzlgnm
// SPDX-License-Identifier: MIT

//! Importing `.ics` files (#433): the preview that writes nothing and the
//! import that queues each Event as an ordinary Pending Create. The
//! contract keeps the DTOs and the two command entry functions; this module
//! holds the policy. The file's bytes are user input, never trusted state:
//! the import reads them again rather than trusting a preview.

use jiff::{Timestamp, tz::TimeZone};

use crate::{
    api::display_zone,
    contract::{
        ApiError, ErrorKind, ImportPreview, ImportPreviewEvent, ImportReport, ImportSkipped,
        ImportedEvent, free_href_in, fresh_name, pending_error, writable,
    },
    ical::When,
    pending,
    store::{CalendarId, Store},
};

/// Reads an `.ics` file and answers what it would import, writing nothing:
/// each Event's identity, title, kind and first Occurrence, and why anything
/// else is left out.
pub fn preview(content: &[u8], zone: &str) -> Result<ImportPreview, ApiError> {
    let display = display_zone(zone)?;
    let import = crate::ical::import_calendar(content)
        .map_err(|err| ApiError::validation(err.to_string()))?;
    let text = |at: i64, all_day: bool, floating: bool| -> Result<String, ApiError> {
        let timestamp = Timestamp::from_second(at)
            .map_err(|err| ApiError::new(ErrorKind::Internal, err.to_string()))?;
        Ok(if all_day {
            TimeZone::UTC.to_datetime(timestamp).date().to_string()
        } else if floating {
            // Floating times are the written wall clock, meant for the
            // Display zone; the crate carries them on the UTC clock.
            TimeZone::UTC
                .to_datetime(timestamp)
                .strftime("%Y-%m-%dT%H:%M")
                .to_string()
        } else {
            timestamp
                .to_zoned_datetime(display.clone())
                .strftime("%Y-%m-%dT%H:%M")
                .to_string()
        })
    };
    Ok(ImportPreview {
        events: import
            .events
            .iter()
            .map(|event| {
                let mut shown = ImportPreviewEvent {
                    uid: event.uid().to_owned(),
                    summary: event.summary().unwrap_or_default(),
                    all_day: false,
                    series: event.is_series(),
                    start: String::new(),
                    end: String::new(),
                };
                // The first Occurrence, as the week would place it: dates for
                // an All-day one, the Display zone's wall clock otherwise.
                match event.first_occurrence(&display) {
                    Some(When::AllDay { start, end }) => {
                        shown.all_day = true;
                        shown.start = start.to_string();
                        shown.end = end.to_string();
                    }
                    Some(When::Timed { start, end }) => {
                        shown.start = text(start.as_second(), false, false)?;
                        shown.end = text(end.as_second(), false, false)?;
                    }
                    // Nothing occurs near DTSTART: its own span stands in.
                    None => {
                        let (start, end) = event.times().ok_or_else(|| {
                            ApiError::new(ErrorKind::Internal, "an imported Event has no times")
                        })?;
                        shown.all_day = event.is_all_day();
                        shown.start = text(start, shown.all_day, event.is_floating())?;
                        shown.end = text(end, shown.all_day, event.is_floating())?;
                    }
                }
                Ok(shown)
            })
            .collect::<Result<_, ApiError>>()?,
        skipped: import.skipped.into_iter().map(skipped_view).collect(),
    })
}

/// Imports an `.ics` file's Events into one Calendar, each as an ordinary
/// Pending Create that keeps its UID, and answers what was queued and what
/// was left out. The bytes are read again: a preview is never trusted state.
/// An Event whose UID is already live in the Calendar is skipped, not
/// duplicated.
pub fn apply(
    store: &mut Store,
    calendar_id: i64,
    content: &[u8],
    zone: &str,
) -> Result<ImportReport, ApiError> {
    // The file's own times are kept as written: the Display zone only
    // formats a preview, so here it is validated and nothing more.
    display_zone(zone)?;
    let import = crate::ical::import_calendar(content)
        .map_err(|err| ApiError::validation(err.to_string()))?;
    let calendar = store
        .calendar(CalendarId::from_raw(calendar_id))?
        .ok_or_else(|| ApiError::not_found("that Calendar no longer exists"))?;
    writable(&calendar)?;
    let mut report = ImportReport {
        imported: Vec::new(),
        skipped: import.skipped.into_iter().map(skipped_view).collect(),
    };
    let mut events = Vec::new();
    let mut remaining = import.events.into_iter();
    while let Some(event) = remaining.next() {
        let uid = event.uid().to_owned();
        let summary = event.summary().unwrap_or_default();
        let queued = (|| -> Result<Option<String>, ApiError> {
            if store.local_event(calendar.id, &uid)?.is_some() {
                return Ok(None);
            }
            let href = free_href_in(store, calendar.id, &fresh_name())?;
            let change = pending::queue_create(store, calendar.id, &href, &event.to_bytes())
                .map_err(pending_error)?;
            events.push((event, change));
            Ok(Some(href))
        })();
        match queued {
            Ok(Some(href)) => report.imported.push(ImportedEvent { uid, summary, href }),
            Ok(None) => report.skipped.push(ImportSkipped {
                summary: Some(summary),
                reason: "already in this Calendar".into(),
            }),
            Err(err) => {
                // What was queued stays queued and syncs. Nothing more is
                // written, and every Event left out is named, not dropped.
                let reason = format!("the import stopped: {}", err.message);
                report.skipped.push(ImportSkipped {
                    summary: Some(summary),
                    reason: reason.clone(),
                });
                report
                    .skipped
                    .extend(remaining.by_ref().map(|event| ImportSkipped {
                        summary: Some(event.summary().unwrap_or_default()),
                        reason: reason.clone(),
                    }));
                break;
            }
        }
    }
    crate::undo::imported(store, calendar.id, events);
    Ok(report)
}

fn skipped_view(skip: crate::ical::ImportSkip) -> ImportSkipped {
    ImportSkipped {
        summary: skip.summary,
        reason: skip.reason,
    }
}
