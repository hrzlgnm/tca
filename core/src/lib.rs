// Copyright 2026 hrzlgnm
// SPDX-License-Identifier: MIT

//! tca's Rust core. It owns CalDAV, iCalendar, credentials and the local store (ADR 0001).

pub mod account;
pub mod api;
pub mod attendees;
pub mod contract;
mod dav;
mod editing;
pub mod free_busy;
pub mod history;
mod http;
pub mod ical;
mod import;
pub mod intent;
pub mod invitation_changes;
pub mod known_words;
pub mod logging;
pub mod mutex;
pub mod pending;
mod preferences;
pub mod reminders;
pub mod spell;
pub mod store;
pub mod subscription;
pub mod sync;
pub mod tracking;
pub mod undo;
mod views;
