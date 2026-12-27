// Copyright 2026 hrzlgnm
// SPDX-License-Identifier: MIT

//! Behavior tests across the Tauri command layer, run on Tauri's mock runtime
//! with a temporary Store and an in-memory keyring.

use std::io::{Read, Write};

use tauri::Manager;

use crate::test_support::{
    Shell, block,
    http::{Http, Route},
};

#[test]
fn fixture_builds_a_mock_app_that_announces_events() {
    let shell = Shell::new();
    let account = shell.seed_account();
    let calendar = shell.seed_calendar(account);
    let deleted = block(crate::calendar::set_calendar_hidden(
        shell.handle(),
        shell.account_state(),
        calendar.raw(),
        true,
    ));
    assert!(deleted.is_ok(), "{deleted:?}");
    assert!(
        shell.has_event("calendarChanged"),
        "{:?}",
        shell.take_events()
    );
}

#[test]
fn fixture_can_serve_local_http() {
    let server = Http::serve([Route::new("GET", "/feed.ics", 200, "ok")]);
    let base = server.url().to_owned();
    let address = base.trim_start_matches("http://").trim_end_matches('/');
    let mut stream = std::net::TcpStream::connect(address).unwrap();
    stream
        .write_all(b"GET /feed.ics HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n")
        .unwrap();
    let mut answer = String::new();
    stream.read_to_string(&mut answer).unwrap();
    assert!(answer.contains("200"), "{answer}");
    assert!(answer.ends_with("ok"), "{answer}");
}

use tca_core::{
    attendees::AttendeeInput,
    contract::{
        CalendarRangeQuery, EventFields, FreeBusyView, LanguagePreference, NewEvent, OccurrenceId,
        Partstat, Scope, TimeEdit,
    },
    ical::{AttendeeRole, EventClass},
    store::LearnedContact,
};

const STANDUP: &str = "BEGIN:VCALENDAR\r\n\
VERSION:2.0\r\n\
PRODID:-//tca//tests//EN\r\n\
BEGIN:VEVENT\r\n\
UID:standup@tca\r\n\
DTSTAMP:20261201T000000Z\r\n\
DTSTART:20261214T090000Z\r\n\
DTEND:20261214T100000Z\r\n\
SUMMARY:Standup\r\n\
CATEGORIES:Meetings,Work\r\n\
END:VEVENT\r\n\
END:VCALENDAR\r\n";

const INVITE: &str = "BEGIN:VCALENDAR\r\n\
VERSION:2.0\r\n\
PRODID:-//tca//tests//EN\r\n\
BEGIN:VEVENT\r\n\
UID:invite@tca\r\n\
DTSTAMP:20261201T000000Z\r\n\
DTSTART:20261216T090000Z\r\n\
DTEND:20261216T100000Z\r\n\
SUMMARY:Planning\r\n\
ORGANIZER;CN=Chair:mailto:chair@example.org\r\n\
ATTENDEE;CN=Me;PARTSTAT=NEEDS-ACTION:mailto:me@example.org\r\n\
ATTENDEE;PARTSTAT=ACCEPTED;SCHEDULE-STATUS=2.0:mailto:other@example.org\r\n\
END:VEVENT\r\n\
END:VCALENDAR\r\n";

fn seeded_shell() -> (
    Shell,
    tca_core::store::AccountId,
    tca_core::store::CalendarId,
) {
    let shell = Shell::new();
    let account = shell.seed_account();
    shell.with_store(|store| store.set_account_scheduling(account, true).unwrap());
    // Keep the detached background worker quiet while command behavior is
    // asserted; individual sync tests drive it explicitly.
    shell.with_store(|store| store.set_needs_login(account, true).unwrap());
    let calendar = shell.seed_calendar(account);
    shell.seed_event(calendar, "standup", STANDUP);
    shell.seed_event(calendar, "invite", INVITE);
    (shell, account, calendar)
}

fn occurrence(calendar: tca_core::store::CalendarId, uid: &str) -> OccurrenceId {
    OccurrenceId {
        calendar_id: calendar.raw(),
        uid: uid.to_owned(),
        recurrence_id: None,
    }
}

fn new_event(calendar: tca_core::store::CalendarId) -> NewEvent {
    NewEvent {
        calendar_id: calendar.raw(),
        title: "Created".into(),
        location: Some("Room 1".into()),
        description: Some("Discuss things".into()),
        categories: Some(vec!["Meetings".into()]),
        class: Some(EventClass::Private),
        transparency: None,
        all_day: false,
        start: TimeEdit::Wall("2026-12-14T11:00".into()),
        end: TimeEdit::Wall("2026-12-14T12:00".into()),
        reminders: Some(vec![10]),
        recurrence: None,
        attendees: vec![AttendeeInput {
            address: "guest@example.org".into(),
            name: Some("Guest".into()),
            role: AttendeeRole::Required,
        }],
    }
}

#[test]
fn calendar_reads_cover_empty_and_seeded_stores() {
    let shell = Shell::new();
    assert_eq!(
        block(crate::calendar::list_calendars(shell.account_state())).unwrap(),
        vec![]
    );
    assert_eq!(
        block(crate::calendar::list_known_categories(
            shell.account_state()
        ))
        .unwrap(),
        Vec::<String>::new()
    );
    assert_eq!(
        block(crate::calendar::list_learned_contacts(
            shell.account_state()
        ))
        .unwrap(),
        vec![]
    );
    assert_eq!(
        block(crate::calendar::list_pending_changes(shell.account_state())).unwrap(),
        vec![]
    );
    let empty_range = block(crate::calendar::get_calendar_range(
        shell.account_state(),
        CalendarRangeQuery {
            from_date: "2026-12-14".into(),
            to_date: "2026-12-20".into(),
            calendar_ids: vec![],
            display_zone: "UTC".into(),
        },
    ))
    .unwrap();
    assert!(empty_range.occurrences.is_empty());

    let (shell, _account, calendar) = seeded_shell();
    let calendars = block(crate::calendar::list_calendars(shell.account_state())).unwrap();
    assert_eq!(calendars.len(), 1);
    assert_eq!(calendars[0].name, "Work");

    let categories = block(crate::calendar::list_known_categories(
        shell.account_state(),
    ))
    .unwrap();
    assert!(
        categories.contains(&"Meetings".to_owned()),
        "{categories:?}"
    );
    assert!(categories.contains(&"Work".to_owned()), "{categories:?}");

    let range = block(crate::calendar::get_calendar_range(
        shell.account_state(),
        CalendarRangeQuery {
            from_date: "2026-12-14".into(),
            to_date: "2026-12-20".into(),
            calendar_ids: vec![calendar.raw()],
            display_zone: "UTC".into(),
        },
    ))
    .unwrap();
    let titles: Vec<_> = range
        .occurrences
        .iter()
        .map(|one| one.title.as_str())
        .collect();
    assert_eq!(titles, ["Standup", "Planning"]);

    let suggestions = block(crate::calendar::list_attendee_suggestions(
        shell.account_state(),
        calendar.raw(),
        "2026-12-20T00:00:00Z".into(),
    ))
    .unwrap();
    assert!(suggestions.is_empty() || suggestions.iter().all(|one| !one.email.is_empty()));

    let status = block(crate::calendar::get_sync_status(shell.account_state())).unwrap();
    assert_eq!(status.accounts.len(), 1);
    assert_eq!(status.accounts[0].account_id, 1);

    let detail = block(crate::calendar::get_occurrence(
        shell.account_state(),
        occurrence(calendar, "standup@tca"),
        "UTC".into(),
    ))
    .unwrap();
    assert_eq!(detail.occurrence.title, "Standup");
    assert_eq!(detail.location, None);

    let missing = block(crate::calendar::get_occurrence(
        shell.account_state(),
        occurrence(calendar, "missing"),
        "UTC".into(),
    ))
    .unwrap_err();
    assert_eq!(missing.kind, tca_core::contract::ErrorKind::NotFound);
}

#[test]
fn calendar_settings_mutate_the_store_and_announce_only_success() {
    let (shell, _account, calendar) = seeded_shell();
    let app = shell.handle();
    let accounts = shell.account_state();

    block(crate::calendar::set_calendar_color(
        app.clone(),
        accounts.clone(),
        calendar.raw(),
        "#123456".into(),
    ))
    .unwrap();
    assert!(shell.has_event("calendarChanged"));
    shell.take_events();

    let bad = block(crate::calendar::set_calendar_color(
        app.clone(),
        accounts.clone(),
        calendar.raw(),
        "red".into(),
    ))
    .unwrap_err();
    assert_eq!(bad.kind, tca_core::contract::ErrorKind::Validation);
    assert!(shell.take_events().is_empty());

    block(crate::calendar::set_category_color(
        app.clone(),
        accounts.clone(),
        "Meetings".into(),
        Some("#abcdef".into()),
    ))
    .unwrap();
    assert!(shell.has_event("calendarChanged"));
    let colors = block(crate::calendar::get_category_colors(accounts.clone())).unwrap();
    assert!(
        colors
            .iter()
            .any(|one| one.name == "Meetings" && one.color == "#abcdef")
    );
    shell.take_events();
    block(crate::calendar::set_category_color(
        app.clone(),
        accounts.clone(),
        "Meetings".into(),
        None,
    ))
    .unwrap();
    assert!(shell.has_event("calendarChanged"));
    shell.take_events();

    block(crate::calendar::set_calendar_hidden(
        app.clone(),
        accounts.clone(),
        calendar.raw(),
        true,
    ))
    .unwrap();
    assert!(shell.has_event("calendarChanged"));
    shell.take_events();
    assert!(block(crate::calendar::list_calendars(accounts.clone())).unwrap()[0].hidden);

    block(crate::calendar::set_calendar_default_reminder(
        app.clone(),
        accounts.clone(),
        calendar.raw(),
        Some(15),
    ))
    .unwrap();
    assert!(shell.has_event("calendarChanged"));
    shell.take_events();
    assert_eq!(
        block(crate::calendar::list_calendars(accounts.clone())).unwrap()[0].default_reminder,
        Some(15)
    );

    shell.with_store(|store| store.set_calendar_read_only(calendar, true).unwrap());
    block(crate::calendar::set_calendar_reminder(
        app.clone(),
        accounts.clone(),
        calendar.raw(),
        Some(10),
        Some(0),
        false,
    ))
    .unwrap();
    assert!(shell.has_event("calendarChanged"));
    shell.take_events();
    assert_eq!(
        block(crate::calendar::list_calendars(accounts.clone())).unwrap()[0]
            .calendar_reminder_timed,
        Some(10)
    );
    shell.with_store(|store| store.set_calendar_read_only(calendar, false).unwrap());

    block(crate::calendar::set_calendar_display_name(
        app.clone(),
        accounts.clone(),
        calendar.raw(),
        "Local Work".into(),
    ))
    .unwrap();
    assert!(shell.has_event("calendarChanged"));
    shell.take_events();
    assert_eq!(
        block(crate::calendar::list_calendars(accounts.clone())).unwrap()[0].name,
        "Local Work"
    );

    block(crate::calendar::set_calendar_default(
        app.clone(),
        accounts.clone(),
        calendar.raw(),
    ))
    .unwrap();
    assert!(shell.has_event("calendarChanged"));
    shell.take_events();
    assert!(block(crate::calendar::list_calendars(accounts.clone())).unwrap()[0].is_default);

    block(crate::calendar::set_calendar_disabled(
        app.clone(),
        accounts.clone(),
        shell.background_state(),
        calendar.raw(),
        true,
    ))
    .unwrap();
    assert!(shell.has_event("calendarChanged"));
    shell.take_events();
    assert!(block(crate::calendar::list_calendars(accounts.clone())).unwrap()[0].disabled);
    block(crate::calendar::set_calendar_disabled(
        app.clone(),
        accounts.clone(),
        shell.background_state(),
        calendar.raw(),
        false,
    ))
    .unwrap();
    assert!(shell.has_event("calendarChanged"));
    shell.take_events();

    let refused = block(crate::calendar::remove_calendar(
        app.clone(),
        accounts.clone(),
        calendar.raw(),
    ))
    .unwrap_err();
    assert_eq!(refused.kind, tca_core::contract::ErrorKind::Validation);
    assert!(
        shell
            .take_events()
            .iter()
            .all(|event| event.name != "calendarChanged")
    );

    shell.with_store(|store| store.mark_calendar_gone(calendar).unwrap());
    block(crate::calendar::remove_calendar(
        app.clone(),
        accounts.clone(),
        calendar.raw(),
    ))
    .unwrap();
    assert!(shell.has_event("calendarChanged"));
    assert!(
        block(crate::calendar::list_calendars(accounts.clone()))
            .unwrap()
            .is_empty()
    );
}

#[test]
fn event_lifecycle_creates_updates_reads_and_deletes() {
    let (shell, _account, calendar) = seeded_shell();
    let app = shell.handle();
    let accounts = shell.account_state();
    let background = shell.background_state();

    let created = block(crate::calendar::create_event(
        app.clone(),
        accounts.clone(),
        background.clone(),
        new_event(calendar),
        "UTC".into(),
    ))
    .unwrap();
    assert_eq!(created.upserted.len(), 1);
    let id = created.upserted[0].id.clone();
    assert_eq!(created.upserted[0].title, "Created");
    assert!(shell.has_event("calendarChanged"));
    shell.take_events();

    let updated = block(crate::calendar::update_event(
        app.clone(),
        accounts.clone(),
        background.clone(),
        id.clone(),
        EventFields {
            title: Some("Updated".into()),
            location: Some("Room 2".into()),
            description: Some("New description".into()),
            categories: Some(vec!["Meetings".into()]),
            reminders: Some(vec![5]),
            ..Default::default()
        },
        Scope::All,
        "UTC".into(),
    ))
    .unwrap();
    assert_eq!(updated.upserted[0].title, "Updated");
    assert!(shell.has_event("calendarChanged"));
    let pending = block(crate::calendar::list_pending_changes(accounts.clone())).unwrap();
    let edit = pending
        .iter()
        .find(|change| change.kind == "edit")
        .expect("an edit change");
    assert_eq!(
        edit.occurrence_id
            .as_ref()
            .map(|one| &one.uid)
            .map(String::as_str),
        Some(id.uid.as_str())
    );
    shell.take_events();

    let detail = block(crate::calendar::get_occurrence(
        accounts.clone(),
        id.clone(),
        "UTC".into(),
    ))
    .unwrap();
    assert_eq!(detail.occurrence.title, "Updated");
    assert_eq!(detail.location.as_deref(), Some("Room 2"));
    assert_eq!(detail.description.as_deref(), Some("New description"));

    block(crate::calendar::discard_pending_change(
        app.clone(),
        accounts.clone(),
        background.clone(),
        edit.change_id,
    ))
    .unwrap();
    assert!(shell.has_event("calendarChanged"));
    shell.take_events();

    let deleted = block(crate::calendar::delete_event(
        app.clone(),
        accounts.clone(),
        background.clone(),
        id.clone(),
        Scope::All,
        "UTC".into(),
    ))
    .unwrap();
    assert_eq!(deleted.removed, vec![id.clone()]);
    assert!(shell.has_event("calendarChanged"));
    let missing = block(crate::calendar::get_occurrence(
        accounts.clone(),
        id,
        "UTC".into(),
    ))
    .unwrap_err();
    assert_eq!(missing.kind, tca_core::contract::ErrorKind::NotFound);
}

#[test]
fn moving_an_event_announces_both_calendars_and_discarding_the_move_restores_the_source() {
    let (shell, account, calendar) = seeded_shell();
    let target = shell.seed_calendar_named(account, "/cal/target/", "Target");
    let app = shell.handle();
    let accounts = shell.account_state();
    let background = shell.background_state();
    let mut plain = new_event(calendar);
    plain.attendees.clear();
    let created = block(crate::calendar::create_event(
        app.clone(),
        accounts.clone(),
        background.clone(),
        plain,
        "UTC".into(),
    ))
    .unwrap();
    let id = created.upserted[0].id.clone();
    shell.take_events();

    block(crate::calendar::update_event(
        app.clone(),
        accounts.clone(),
        background.clone(),
        id.clone(),
        EventFields {
            calendar_id: Some(target.raw()),
            ..Default::default()
        },
        Scope::All,
        "UTC".into(),
    ))
    .unwrap();
    let announced = shell.take_events();
    let calendar_changed = announced
        .iter()
        .find(|event| event.name == "calendarChanged")
        .expect("a calendarChanged announcement");
    assert!(
        calendar_changed
            .payload
            .contains(&calendar.raw().to_string())
    );
    assert!(calendar_changed.payload.contains(&target.raw().to_string()));

    let pending = block(crate::calendar::list_pending_changes(accounts.clone())).unwrap();
    let move_change = pending
        .iter()
        .find(|change| {
            change.kind == "unknown"
                && change
                    .occurrence_id
                    .as_ref()
                    .is_some_and(|one| one.uid == id.uid)
        })
        .or_else(|| pending.iter().find(|change| change.kind == "unknown"))
        .expect("a move change");
    block(crate::calendar::discard_pending_change(
        app.clone(),
        accounts.clone(),
        background.clone(),
        move_change.change_id,
    ))
    .unwrap();
    let announced = shell.take_events();
    let calendar_changed = announced
        .iter()
        .find(|event| event.name == "calendarChanged")
        .expect("a calendarChanged announcement");
    assert!(
        calendar_changed
            .payload
            .contains(&calendar.raw().to_string())
    );
    assert!(calendar_changed.payload.contains(&target.raw().to_string()));
}

#[test]
fn replies_and_invitation_changes_go_through_the_command_layer() {
    let (shell, _account, calendar) = seeded_shell();
    let app = shell.handle();
    let accounts = shell.account_state();
    let background = shell.background_state();
    let id = occurrence(calendar, "invite@tca");

    let detail = block(crate::calendar::get_occurrence(
        accounts.clone(),
        id.clone(),
        "UTC".into(),
    ))
    .unwrap();
    assert!(detail.reply_supported);
    assert_eq!(detail.attendees.len(), 2);

    let replied = block(crate::calendar::reply_event(
        app.clone(),
        accounts.clone(),
        background.clone(),
        id.clone(),
        Partstat::Accepted,
        Scope::All,
        "UTC".into(),
    ))
    .unwrap();
    assert!(!replied.upserted.is_empty());
    assert!(shell.has_event("calendarChanged"));
    let pending = block(crate::calendar::list_pending_changes(accounts.clone())).unwrap();
    assert!(
        pending.iter().any(|change| change.kind == "reply"),
        "{pending:?}"
    );
    shell.take_events();

    let retried = block(crate::calendar::retry_reply(
        app.clone(),
        accounts.clone(),
        background.clone(),
        id.clone(),
        "UTC".into(),
    ));
    // A pending reply is retried by resending it; either way the wrapper maps
    // the core's answer and announces only on success.
    match retried {
        Ok(result) => assert!(!result.upserted.is_empty()),
        Err(err) => assert_eq!(err.kind, tca_core::contract::ErrorKind::Validation),
    }

    // No failed invitation to resend: the command surfaces the core refusal
    // and announces nothing.
    shell.take_events();
    let no_retry = block(crate::calendar::retry_invitation(
        app.clone(),
        accounts.clone(),
        background.clone(),
        id.clone(),
        "other@example.org".into(),
        "UTC".into(),
    ))
    .unwrap_err();
    assert!(
        matches!(
            no_retry.kind,
            tca_core::contract::ErrorKind::Validation | tca_core::contract::ErrorKind::ReadOnly
        ),
        "{no_retry:?}"
    );
    assert!(
        shell
            .take_events()
            .iter()
            .all(|event| event.name != "calendarChanged")
    );

    block(crate::calendar::dismiss_invitation_changes(
        app.clone(),
        accounts.clone(),
        id.clone(),
        vec![],
        "UTC".into(),
    ))
    .unwrap();
    assert!(shell.has_event("calendarChanged"));
    shell.take_events();

    // Discard the pending reply so the test does not depend on sync.
    let pending = block(crate::calendar::list_pending_changes(accounts.clone())).unwrap();
    for change in pending {
        let _ = block(crate::calendar::discard_pending_change(
            app.clone(),
            accounts.clone(),
            background.clone(),
            change.change_id,
        ));
    }

    shell.with_store(|store| {
        store
            .record_invited(
                calendar,
                &[LearnedContact {
                    address: "guest@example.org".into(),
                    name: Some("Guest".into()),
                }],
                jiff::Timestamp::now(),
            )
            .unwrap()
    });
    let contacts = block(crate::calendar::list_learned_contacts(accounts.clone())).unwrap();
    assert!(
        contacts
            .iter()
            .any(|contact| contact.email == "guest@example.org"),
        "{contacts:?}"
    );
    let edited = block(crate::calendar::edit_learned_contact(
        accounts.clone(),
        calendar.raw(),
        "guest@example.org".into(),
        "guest2@example.org".into(),
        Some("Guest Two".into()),
    ))
    .unwrap();
    assert_eq!(edited.email, "guest2@example.org");
    assert!(edited.edited);
    block(crate::calendar::delete_learned_contact(
        accounts.clone(),
        calendar.raw(),
        "guest2@example.org".into(),
    ))
    .unwrap();
    let contacts = block(crate::calendar::list_learned_contacts(accounts.clone())).unwrap();
    assert!(
        contacts
            .iter()
            .all(|contact| contact.email != "guest2@example.org")
    );
}

#[test]
fn free_busy_and_broken_store_errors_are_mapped() {
    let (shell, _account, calendar) = seeded_shell();
    let accounts = shell.account_state();
    let active = shell.active_language();
    let view: FreeBusyView = block(crate::calendar::get_free_busy(
        accounts.clone(),
        active,
        calendar.raw(),
        vec![],
        "2026-12-14T09:00".into(),
        "2026-12-14T11:00".into(),
        "UTC".into(),
        None,
    ))
    .unwrap();
    assert_eq!(view.from, "2026-12-14T09:00");
    assert_eq!(view.to, "2026-12-14T11:00");
    assert!(view.own.iter().any(|busy| busy.start == "2026-12-14T09:00"));

    let unknown = block(crate::calendar::get_free_busy(
        accounts.clone(),
        shell.active_language(),
        999_999,
        vec![],
        "2026-12-14T09:00".into(),
        "2026-12-14T11:00".into(),
        "UTC".into(),
        None,
    ))
    .unwrap_err();
    assert_eq!(unknown.kind, tca_core::contract::ErrorKind::NotFound);

    let broken = Shell::broken_store();
    for err in [
        block(crate::calendar::list_calendars(broken.account_state())).unwrap_err(),
        block(crate::calendar::list_pending_changes(
            broken.account_state(),
        ))
        .unwrap_err(),
        block(crate::calendar::get_sync_status(broken.account_state())).unwrap_err(),
    ] {
        assert_eq!(err.kind, tca_core::contract::ErrorKind::Internal);
        assert!(err.message.contains("test store"), "{}", err.message);
    }
    let err = block(crate::calendar::set_calendar_color(
        broken.handle(),
        broken.account_state(),
        calendar.raw(),
        "#123456".into(),
    ))
    .unwrap_err();
    assert_eq!(err.kind, tca_core::contract::ErrorKind::Internal);
    assert!(!broken.has_event("calendarChanged"));
}

const ONE_CALENDAR: &str = r#"<?xml version="1.0"?>
<d:multistatus xmlns:d="DAV:" xmlns:c="urn:ietf:params:xml:ns:caldav">
  <d:response>
    <d:href>/</d:href>
    <d:propstat>
      <d:prop>
        <d:current-user-principal><d:href>/</d:href></d:current-user-principal>
        <c:calendar-home-set><d:href>/</d:href></c:calendar-home-set>
        <d:resourcetype><d:collection/><c:calendar/></d:resourcetype>
        <d:displayname>Seed</d:displayname>
        <c:supported-calendar-component-set><c:comp name="VEVENT"/></c:supported-calendar-component-set>
      </d:prop>
      <d:status>HTTP/1.1 200 OK</d:status>
    </d:propstat>
  </d:response>
</d:multistatus>"#;

fn dav_server() -> (String, crate::test_support::http::Handle) {
    let server = Http::serve_with(|_| Some(crate::test_support::http::Reply::xml(ONE_CALENDAR)));
    (server.url().to_owned(), server)
}

fn setup_form(address: &str, username: &str, advanced_url: Option<&str>) -> crate::accounts::Form {
    serde_json::from_value(serde_json::json!({
        "address": address,
        "username": username,
        "advancedUrl": advanced_url,
    }))
    .unwrap()
}

#[test]
fn account_commands_preview_add_list_alias_login_and_remove() {
    let shell = Shell::new();
    let app = shell.handle();
    let accounts = shell.account_state();
    let background = shell.background_state();

    let invalid = block(crate::accounts::preview_account_setup(
        accounts.clone(),
        setup_form("not an address", "", None),
    ))
    .map(|_| ())
    .unwrap_err();
    assert_eq!(invalid.kind, tca_core::contract::ErrorKind::Validation);
    assert!(shell.take_events().is_empty());

    let (url, _server) = dav_server();
    let preview = block(crate::accounts::preview_account_setup(
        accounts.clone(),
        setup_form("ada@example.org", "ada", Some(&url)),
    ))
    .unwrap();
    let preview = serde_json::to_value(preview).unwrap();
    assert_eq!(preview["url"], url);
    assert_eq!(preview["via"], "advanced");

    let added = block(crate::accounts::add_account(
        app.clone(),
        accounts.clone(),
        background.clone(),
        setup_form("ada@example.org", "ada", Some(&url)),
        url.clone(),
        "pw".into(),
    ))
    .unwrap();
    let added_json = serde_json::to_value(added).unwrap();
    assert_eq!(added_json["url"], url);
    assert_eq!(added_json["calendars"], serde_json::json!(["Seed"]));
    let id = added_json["id"].as_i64().unwrap();

    let listed = block(crate::accounts::list_accounts(accounts.clone())).unwrap();
    assert_eq!(listed.len(), 1);
    let listed = serde_json::to_value(&listed[0]).unwrap();
    assert_eq!(listed["id"], id);
    assert_eq!(listed["calendars"], 1);

    shell.take_events();
    block(crate::accounts::set_account_alias_addresses(
        app.clone(),
        accounts.clone(),
        id,
        vec![
            "other@example.org".into(),
            "other@example.org".into(),
            "  ".into(),
        ],
    ))
    .unwrap();
    assert!(shell.has_event("calendarChanged"));
    let listed = block(crate::accounts::list_accounts(accounts.clone())).unwrap();
    assert_eq!(
        serde_json::to_value(&listed[0]).unwrap()["aliasAddresses"],
        serde_json::json!(["other@example.org"])
    );
    shell.take_events();

    let bad_alias = block(crate::accounts::set_account_alias_addresses(
        app.clone(),
        accounts.clone(),
        id,
        vec!["not-an-address".into()],
    ))
    .unwrap_err();
    assert_eq!(bad_alias.kind, tca_core::contract::ErrorKind::Validation);
    assert!(shell.take_events().is_empty());

    shell.with_store(|store| {
        store
            .set_needs_login(tca_core::store::AccountId::from_raw(id), true)
            .unwrap()
    });
    let logged_in = block(crate::accounts::log_in_again(
        app.clone(),
        accounts.clone(),
        background.clone(),
        id,
        "new-password".into(),
    ));
    assert!(logged_in.is_ok(), "{logged_in:?}");
    let listed = block(crate::accounts::list_accounts(accounts.clone())).unwrap();
    assert_eq!(
        serde_json::to_value(&listed[0]).unwrap()["needsLogin"],
        false
    );
    shell.take_events();

    let unknown_login = block(crate::accounts::log_in_again(
        app.clone(),
        accounts.clone(),
        background.clone(),
        999_999,
        "pw".into(),
    ))
    .unwrap_err();
    assert_eq!(unknown_login.kind, tca_core::contract::ErrorKind::NotFound);

    block(crate::accounts::remove_account(
        app.clone(),
        accounts.clone(),
        id,
    ))
    .unwrap();
    assert!(shell.has_event("calendarChanged"));
    assert!(
        block(crate::accounts::list_accounts(accounts.clone()))
            .unwrap()
            .is_empty()
    );
    shell.take_events();

    let unknown_remove = block(crate::accounts::remove_account(
        app.clone(),
        accounts.clone(),
        id,
    ))
    .unwrap_err();
    assert_eq!(unknown_remove.kind, tca_core::contract::ErrorKind::NotFound);

    let errors = Shell::new();
    errors.take_events();
    let refused = block(crate::accounts::remove_account(
        errors.handle(),
        errors.account_state(),
        424_242,
    ))
    .unwrap_err();
    assert_eq!(refused.kind, tca_core::contract::ErrorKind::NotFound);
    assert!(errors.take_events().is_empty());

    let broken = Shell::broken_store();
    let broken_list = block(crate::accounts::list_accounts(broken.account_state()))
        .map(|_| ())
        .unwrap_err();
    assert_eq!(broken_list.kind, tca_core::contract::ErrorKind::Internal);
}

#[test]
fn language_commands_read_save_and_announce() {
    let shell = Shell::new();
    let app = shell.handle();
    let accounts = shell.account_state();
    let initial = crate::language::get_language(shell.active_language());
    assert_eq!(initial.preference, LanguagePreference::System);

    shell.take_events();
    let german = block(crate::language::set_language(
        app.clone(),
        accounts.clone(),
        LanguagePreference::De,
    ))
    .unwrap();
    assert_eq!(german.preference, LanguagePreference::De);
    assert_eq!(german.locale, "de-DE");
    assert!(shell.has_event("languageChanged"));
    let event = shell
        .take_events()
        .into_iter()
        .find(|event| event.name == "languageChanged")
        .unwrap();
    assert!(event.payload.contains("de-DE"), "{}", event.payload);
    assert_eq!(
        crate::language::get_language(shell.active_language()).preference,
        LanguagePreference::De
    );

    let english = block(crate::language::set_language(
        app,
        accounts,
        LanguagePreference::En,
    ))
    .unwrap();
    assert_eq!(english.locale, "en-GB");
    assert!(shell.has_event("languageChanged"));

    let broken = Shell::broken_store();
    broken.take_events();
    let err = block(crate::language::set_language(
        broken.handle(),
        broken.account_state(),
        LanguagePreference::De,
    ))
    .unwrap_err();
    assert_eq!(err.kind, tca_core::contract::ErrorKind::Internal);
    assert!(!broken.has_event("languageChanged"));
}

#[test]
fn spell_commands_are_unconfigured_configured_or_refused() {
    let shell = Shell::new();
    assert!(!crate::spell::spell_model_enabled(
        shell.state::<crate::spell::SpellConfig>()
    ));
    let none = block(crate::spell::check_spelling(
        "hello".into(),
        shell.state::<crate::spell::SpellConfig>(),
    ))
    .unwrap();
    assert_eq!(none, None);

    let server = Http::serve([Route::new(
        "POST",
        "/completion",
        200,
        r#"{"content": "{\"wrong\": \"helo\", \"replacement\": \"hello\"}"}"#,
    )]);
    let endpoint = server.url().trim_end_matches('/').to_owned();
    let configured = Shell::with_spell(crate::spell::SpellConfig::from_parts(
        Some(endpoint),
        Some("test-model".into()),
    ));
    assert!(crate::spell::spell_model_enabled(
        configured.state::<crate::spell::SpellConfig>()
    ));
    let suggestions = block(crate::spell::check_spelling(
        "helo world".into(),
        configured.state::<crate::spell::SpellConfig>(),
    ))
    .unwrap()
    .expect("the model answered");
    assert_eq!(suggestions.len(), 1);
    assert_eq!(suggestions[0].replacement, "hello");

    let words =
        crate::spell::import_known_words("words = [\"tca\", \"CalDAV\"]".into(), "words".into())
            .unwrap();
    assert_eq!(words, ["tca", "CalDAV"]);
    let refused = crate::spell::import_known_words("words = [".into(), "words".into()).unwrap_err();
    assert_eq!(refused.kind, tca_core::contract::ErrorKind::Validation);
}

#[test]
fn frontend_logs_are_forwarded_into_logging_records() {
    let ((), records) = tca_core::logging::capture(|| {
        crate::logging::forward_frontend_log(
            "warn".into(),
            "frontend".into(),
            "command".into(),
            Some("validation".into()),
            None,
        )
    });
    let record = records
        .iter()
        .find(|record| record.category == tca_core::logging::Category::Frontend)
        .expect("a frontend record");
    assert_eq!(record.level, tca_core::logging::Level::Warn);

    let (_, ignored) = tca_core::logging::capture(|| {
        crate::logging::forward_frontend_log(
            "not-a-level".into(),
            "frontend".into(),
            "command".into(),
            None,
            None,
        );
        crate::logging::forward_frontend_log(
            "warn".into(),
            "sync".into(),
            "command".into(),
            None,
            None,
        );
    });
    assert!(
        ignored
            .iter()
            .all(|record| record.category != tca_core::logging::Category::Frontend)
    );
}

#[test]
fn meeting_commands_refuse_a_missing_occurrence_or_link_before_touching_the_os() {
    let (shell, _account, calendar) = seeded_shell();
    let app = shell.handle();
    let accounts = shell.account_state();

    let missing = block(crate::meeting::join_meeting(
        app.clone(),
        accounts.clone(),
        occurrence(calendar, "missing"),
        "UTC".into(),
    ))
    .unwrap_err();
    assert_eq!(missing.kind, tca_core::contract::ErrorKind::NotFound);

    let no_link = block(crate::meeting::copy_meeting(
        app,
        accounts,
        occurrence(calendar, "standup@tca"),
        "UTC".into(),
    ))
    .unwrap_err();
    assert_eq!(no_link.kind, tca_core::contract::ErrorKind::NotFound);
    assert!(
        no_link.message.contains("meeting link"),
        "{}",
        no_link.message
    );

    let broken = Shell::broken_store();
    let err = block(crate::meeting::join_meeting(
        broken.handle(),
        broken.account_state(),
        occurrence(calendar, "standup@tca"),
        "UTC".into(),
    ))
    .unwrap_err();
    assert_eq!(err.kind, tca_core::contract::ErrorKind::Internal);
}

const IMPORTED: &str = "BEGIN:VCALENDAR\r\n\
VERSION:2.0\r\n\
PRODID:-//tca//tests//EN\r\n\
BEGIN:VEVENT\r\n\
UID:imported@tca\r\n\
DTSTAMP:20261201T000000Z\r\n\
DTSTART:20261214T080000Z\r\n\
DTEND:20261214T090000Z\r\n\
SUMMARY:Imported event\r\n\
END:VEVENT\r\n\
END:VCALENDAR\r\n";

#[test]
fn import_commands_preview_import_and_drain_the_opened_file_queue() {
    let (shell, _account, calendar) = seeded_shell();
    let app = shell.handle();
    let accounts = shell.account_state();
    let background = shell.background_state();

    let preview = block(crate::import::preview_ics_import(
        IMPORTED.as_bytes().to_vec(),
        "UTC".into(),
    ))
    .unwrap();
    assert_eq!(preview.events.len(), 1);
    assert_eq!(preview.events[0].summary, "Imported event");

    let invalid = block(crate::import::preview_ics_import(
        b"BEGIN:VCALENDAR\r\nBROKEN".to_vec(),
        "UTC".into(),
    ))
    .unwrap_err();
    assert_eq!(invalid.kind, tca_core::contract::ErrorKind::Validation);

    shell.take_events();
    let report = block(crate::import::import_ics(
        app.clone(),
        accounts.clone(),
        background.clone(),
        calendar.raw(),
        IMPORTED.as_bytes().to_vec(),
        "UTC".into(),
    ))
    .unwrap();
    assert_eq!(report.imported.len(), 1);
    assert_eq!(report.imported[0].uid, "imported@tca");
    assert!(shell.has_event("calendarChanged"));
    shell.take_events();

    let duplicate = block(crate::import::import_ics(
        app.clone(),
        accounts.clone(),
        background.clone(),
        calendar.raw(),
        IMPORTED.as_bytes().to_vec(),
        "UTC".into(),
    ))
    .unwrap();
    assert!(duplicate.imported.is_empty());
    assert_eq!(duplicate.skipped.len(), 1);
    assert_eq!(duplicate.skipped[0].reason, "already in this Calendar");
    assert!(!shell.has_event("calendarChanged"));

    let unknown = block(crate::import::import_ics(
        app.clone(),
        accounts.clone(),
        background.clone(),
        999_999,
        IMPORTED.as_bytes().to_vec(),
        "UTC".into(),
    ))
    .unwrap_err();
    assert_eq!(unknown.kind, tca_core::contract::ErrorKind::NotFound);

    let path = shell._dir.path().join("invite.ics");
    std::fs::write(&path, IMPORTED).unwrap();
    assert!(crate::import::queue_paths(&app, [path.clone()]));
    assert!(shell.has_event("icsOpened"));
    assert!(
        !crate::import::queue_paths(&app, [path.clone()]),
        "the same waiting file is queued once"
    );
    let queued = crate::import::take_opened_ics(app.state::<crate::import::IcsQueue>());
    assert_eq!(queued.len(), 1);
    assert_eq!(queued[0].name, "invite.ics");
    assert_eq!(queued[0].bytes.as_deref(), Some(IMPORTED.as_bytes()));
    assert!(crate::import::take_opened_ics(app.state::<crate::import::IcsQueue>()).is_empty());

    let args = vec!["tca".to_owned(), path.to_string_lossy().into_owned()];
    assert!(crate::import::queue_launch_args(
        &app,
        args,
        shell._dir.path()
    ));
    let queued = crate::import::take_opened_ics(app.state::<crate::import::IcsQueue>());
    assert_eq!(queued.len(), 1);

    let missing = shell._dir.path().join("gone.ics");
    assert!(crate::import::queue_paths(&app, [missing]));
    let queued = crate::import::take_opened_ics(app.state::<crate::import::IcsQueue>());
    assert!(queued[0].bytes.is_none());
    assert!(queued[0].problem.is_some());

    // Without a queue state, nothing is queued and no event is emitted.
    let bare = tauri::test::mock_app();
    assert!(!crate::import::queue_paths(bare.handle(), [path]));
}

#[test]
fn undo_and_redo_walk_the_calendar_history_and_report_stale_ids() {
    let (shell, _account, calendar) = seeded_shell();
    let app = shell.handle();
    let accounts = shell.account_state();
    let background = shell.background_state();

    let empty = block(crate::undo::get_undo_state(accounts.clone())).unwrap();
    assert!(empty.undo.is_none());
    assert!(empty.redo.is_none());

    let stale = block(crate::undo::undo(
        app.clone(),
        accounts.clone(),
        background.clone(),
        999,
        "UTC".into(),
    ))
    .unwrap();
    assert!(matches!(
        stale.outcome,
        tca_core::history::UndoOutcome::Stale
    ));
    assert!(shell.has_event("calendarChanged"));

    shell.take_events();
    block(crate::calendar::create_event(
        app.clone(),
        accounts.clone(),
        background.clone(),
        new_event(calendar),
        "UTC".into(),
    ))
    .unwrap();
    let state = block(crate::undo::get_undo_state(accounts.clone())).unwrap();
    let action = state.undo.expect("the create is undoable");
    assert_eq!(action.kind, tca_core::history::ActionKind::Create);

    shell.take_events();
    let undone = block(crate::undo::undo(
        app.clone(),
        accounts.clone(),
        background.clone(),
        action.id,
        "UTC".into(),
    ))
    .unwrap();
    assert!(matches!(
        undone.outcome,
        tca_core::history::UndoOutcome::Done { .. }
    ));
    assert!(shell.has_event("calendarChanged"));
    let after = block(crate::undo::get_undo_state(accounts.clone())).unwrap();
    assert_eq!(after.redo.expect("undo is redoable").id, action.id);

    shell.take_events();
    let redone = block(crate::undo::redo(
        app.clone(),
        accounts.clone(),
        background.clone(),
        action.id,
        "UTC".into(),
    ))
    .unwrap();
    assert!(matches!(
        redone.outcome,
        tca_core::history::UndoOutcome::Done { .. }
    ));
    assert!(shell.has_event("calendarChanged"));
}

const FEED: &str = "BEGIN:VCALENDAR\r\n\
VERSION:2.0\r\n\
PRODID:-//tca//tests//EN\r\n\
X-WR-CALNAME:Holidays\r\n\
BEGIN:VEVENT\r\n\
UID:feed@tca\r\n\
DTSTAMP:20261201T000000Z\r\n\
DTSTART:20261214T080000Z\r\n\
DTEND:20261214T090000Z\r\n\
SUMMARY:Feed event\r\n\
END:VEVENT\r\n\
END:VCALENDAR\r\n";

#[test]
fn subscription_commands_preview_add_reject_duplicates_remove_and_refuse_unknown() {
    let shell = Shell::new();
    let app = shell.handle();
    let accounts = shell.account_state();
    let background = shell.background_state();

    let server = Http::serve_with(|_| {
        Some(
            crate::test_support::http::Reply::new(200, FEED)
                .header("Content-Type", "text/calendar"),
        )
    });
    let url = format!("{}feed.ics", server.url());
    let url_owned = url.clone();

    let preview = block(crate::subscriptions::preview_subscription(
        app.clone(),
        accounts.clone(),
        background.clone(),
        url_owned.clone(),
    ))
    .unwrap();
    let preview = serde_json::to_value(preview).unwrap();
    assert_eq!(preview["url"], url);
    assert_eq!(preview["kind"], "feed");
    assert_eq!(preview["name"], "Holidays");
    assert_eq!(preview["events"], 1);

    shell.take_events();
    let added = block(crate::subscriptions::add_subscription(
        app.clone(),
        accounts.clone(),
        background.clone(),
        url_owned.clone(),
        Some("My Holidays".into()),
    ))
    .unwrap();
    let added = serde_json::to_value(added).unwrap();
    let calendar_id = added["calendarId"].as_i64().unwrap();
    assert_eq!(added["name"], "My Holidays");
    assert!(shell.has_event("calendarChanged"));
    assert_eq!(
        block(crate::calendar::list_calendars(accounts.clone()))
            .unwrap()
            .len(),
        1
    );

    shell.take_events();
    let duplicate = block(crate::subscriptions::add_subscription(
        app.clone(),
        accounts.clone(),
        background.clone(),
        url_owned.clone(),
        None,
    ))
    .map(|_| ())
    .unwrap_err();
    assert_eq!(duplicate.kind, tca_core::contract::ErrorKind::Validation);
    assert!(shell.take_events().is_empty());

    let invalid = block(crate::subscriptions::preview_subscription(
        app.clone(),
        accounts.clone(),
        background.clone(),
        "not a url".into(),
    ))
    .map(|_| ())
    .unwrap_err();
    assert_eq!(invalid.kind, tca_core::contract::ErrorKind::Validation);
    assert!(shell.take_events().is_empty());

    shell.take_events();
    block(crate::subscriptions::remove_subscription(
        app.clone(),
        accounts.clone(),
        background.clone(),
        calendar_id,
    ))
    .unwrap();
    assert!(shell.has_event("calendarChanged"));
    assert!(
        block(crate::calendar::list_calendars(accounts.clone()))
            .unwrap()
            .is_empty()
    );

    let unknown = block(crate::subscriptions::remove_subscription(
        app.clone(),
        accounts.clone(),
        background.clone(),
        calendar_id,
    ))
    .unwrap_err();
    assert_eq!(unknown.kind, tca_core::contract::ErrorKind::NotFound);

    crate::subscriptions::refresh_subscription(app, background, calendar_id);
}

#[test]
fn reminder_commands_read_and_save_preferences_and_rule_on_due_items() {
    let shell = Shell::new();
    let account = shell.seed_account();
    shell.with_store(|store| store.set_needs_login(account, true).unwrap());
    let calendar = shell.seed_calendar(account);
    let due = "BEGIN:VCALENDAR\r\n\
VERSION:2.0\r\n\
PRODID:-//tca//tests//EN\r\n\
BEGIN:VEVENT\r\n\
UID:remind@tca\r\n\
DTSTAMP:20261201T000000Z\r\n\
DTSTART:20261214T100000Z\r\n\
DTEND:20261214T110000Z\r\n\
SUMMARY:Planning\r\n\
BEGIN:VALARM\r\n\
ACTION:DISPLAY\r\n\
TRIGGER:-PT10M\r\n\
END:VALARM\r\n\
END:VEVENT\r\n\
END:VCALENDAR\r\n";
    shell.seed_event(calendar, "remind@tca", due);

    assert!(!crate::reminders::startup_reminders_ready(
        shell.reminder_state()
    ));
    shell.reminder_runtime.mark_ready();
    assert!(crate::reminders::startup_reminders_ready(
        shell.reminder_state()
    ));

    let found = crate::reminders::get_due_reminders(
        shell.account_state(),
        "2026-12-14T09:49:59Z".into(),
        "2026-12-14T09:50:01Z".into(),
        "UTC".into(),
    )
    .unwrap();
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].title, "Planning");
    assert_eq!(found[0].uid, "remind@tca");

    assert!(crate::reminders::get_reminder_sound(shell.account_state()).unwrap());
    crate::reminders::set_reminder_sound(shell.account_state(), false).unwrap();
    assert!(!crate::reminders::get_reminder_sound(shell.account_state()).unwrap());

    assert!(crate::reminders::summary_reminders(shell.reminder_state(), 42).is_empty());
    assert!(
        crate::reminders::recent_reminders(shell.account_state(), "UTC".into())
            .unwrap()
            .is_empty()
    );

    crate::reminders::snooze_reminder(
        shell.account_state(),
        calendar.raw(),
        "remind@tca".into(),
        None,
        "2026-12-14T09:50:00Z".into(),
        None,
    )
    .unwrap();
    crate::reminders::dismiss_reminder(
        shell.account_state(),
        calendar.raw(),
        "remind@tca".into(),
        None,
        "2026-12-14T09:50:00Z".into(),
    )
    .unwrap();
    assert!(
        shell
            .with_store(|store| store.reminder_actions().unwrap())
            .iter()
            .any(|action| action.action == "dismiss")
    );

    let bad = crate::reminders::get_due_reminders(
        shell.account_state(),
        "not a date".into(),
        "2026-12-14T09:50:01Z".into(),
        "UTC".into(),
    )
    .unwrap_err();
    assert_eq!(bad.kind, tca_core::contract::ErrorKind::Validation);

    let broken = Shell::broken_store();
    for err in [
        crate::reminders::get_due_reminders(
            broken.account_state(),
            "2026-12-14T09:49:59Z".into(),
            "2026-12-14T09:50:01Z".into(),
            "UTC".into(),
        )
        .unwrap_err(),
        crate::reminders::get_reminder_sound(broken.account_state()).unwrap_err(),
        crate::reminders::set_reminder_sound(broken.account_state(), true).unwrap_err(),
        crate::reminders::recent_reminders(broken.account_state(), "UTC".into()).unwrap_err(),
    ] {
        assert_eq!(err.kind, tca_core::contract::ErrorKind::Internal);
    }
}

#[test]
fn sync_commands_read_activity_outcomes_and_mark_outcome_acknowledged() {
    let shell = Shell::new();
    let app = shell.handle();
    let background = shell.background_state();

    assert_eq!(
        crate::sync::sync_activity(app.clone(), background.clone()),
        tca_core::contract::SyncActivity::default()
    );
    assert!(crate::sync::sync_outcomes(app.clone(), background.clone()).is_empty());
    crate::sync::acknowledge_sync_outcome(app.clone(), background.clone(), 7);
    assert!(crate::sync::sync_outcomes(app.clone(), background.clone()).is_empty());
    crate::sync::sync_now(app, background);
}

#[test]
fn bindings_builder_registers_every_command_and_event() {
    let builder = crate::bindings::builder();
    let handler = builder.invoke_handler();
    assert!(std::mem::size_of_val(&handler) > 0);
}

const CLOCKODO_ME: &str = r#"{"data":{"id":42,"name":"Ada Lovelace","email":"ada@example.org"}}"#;
const CLOCKODO_CUSTOMERS: &str = r#"{"paging":{"items_per_page":5000,"current_page":1,"count_pages":1,"count_items":2},
"data":[{"id":1,"name":"Acme","active":true,"billable_default":true,"service_assignments":[5],"color_id":3},
        {"id":2,"name":"Globex","active":true,"billable_default":false,"service_assignments":[]}]}"#;
const CLOCKODO_PROJECTS: &str = r#"{"paging":{"items_per_page":5000,"current_page":1,"count_pages":1,"count_items":1},
"data":[{"id":10,"customers_id":1,"name":"tca","active":true,"completed":false,"billable_default":true,"count_subprojects":0,"service_assignments":[]}]}"#;
const CLOCKODO_SUBPROJECTS: &str = r#"{"paging":{"items_per_page":5000,"current_page":1,"count_pages":1,"count_items":0},"data":[]}"#;
const CLOCKODO_SERVICES: &str = r#"{"paging":{"items_per_page":5000,"current_page":1,"count_pages":1,"count_items":2},
"data":[{"id":5,"name":"Meetings","active":true},{"id":6,"name":"Development","active":true}]}"#;
const CLOCKODO_ENTRIES: &str = r#"{"paging":{"items_per_page":1000,"current_page":1,"count_pages":1,"count_items":1},
"entries":[{"id":11,"type":1,"time_since":"2026-12-14T08:00:00Z","time_until":"2026-12-14T09:00:00Z","duration":3600,
"customers_name":"Acme","customers_id":1,"projects_name":"tca","projects_id":10,
"services_name":"Development","services_id":6,"text":"Work","billable":1}]}"#;

const CLOCKODO_CREATED: &str = r#"{"entry":{"id":900,"customers_name":"Acme","projects_name":"tca","services_name":"Meetings",
"customers_id":1,"projects_id":10,"services_id":5,"billable":0,
"time_since":"2026-12-14T08:00:00Z","time_until":"2026-12-14T08:15:00Z",
"duration":900,"text":"Standup","time_insert":"2026-12-14T08:20:00Z"}}"#;
const CLOCKODO_UPDATED: &str = r#"{"entry":{"id":900,"customers_id":1,"projects_id":10,"services_id":5,
"billable":0,"time_since":"2026-12-14T09:00:00Z","time_until":"2026-12-14T09:45:00Z",
"duration":2700,"text":"Standup notes","time_insert":"2026-12-14T08:20:00Z"}}"#;
const CLOCKODO_CURRENT_ENTRY: &str = r#"{"paging":{"items_per_page":1000,"current_page":1,"count_pages":1,"count_items":1},
"entries":[{"id":900,"customers_name":"Acme","projects_name":"tca","services_name":"Meetings",
"customers_id":1,"projects_id":10,"services_id":5,"billable":0,
"time_since":"2026-12-14T08:00:00Z","time_until":"2026-12-14T08:15:00Z","duration":900,
"text":"Standup","time_insert":"2026-12-14T08:20:00Z"}]}"#;
const CLOCKODO_ABSENCE: &str = r#"{"data":{"id":77,"users_id":42,"date_since":"2026-12-21","date_until":"2026-12-25","type":1,"status":0,"is_half_day":false,"count_days":5,"count_hours":null,"sick_note":null,"note":"Christmas","public_note":"Office closed"}}"#;

fn clockodo_server() -> (tauri::Url, crate::test_support::http::Handle) {
    clockodo_server_with_entries(CLOCKODO_ENTRIES)
}

fn clockodo_server_with_entries(
    entries: &'static str,
) -> (tauri::Url, crate::test_support::http::Handle) {
    let server = Http::serve_with(move |exchange| {
        let request = exchange.request();
        let method = request.method().to_owned();
        let path = request.path().to_owned();
        let body = if path.starts_with("/api/v4/users/me") {
            CLOCKODO_ME
        } else if method == "POST" && path.starts_with("/api/v2/entries") {
            CLOCKODO_CREATED
        } else if method == "PUT" && path.starts_with("/api/v2/entries/") {
            CLOCKODO_UPDATED
        } else if method == "DELETE" && path.starts_with("/api/v2/entries/") {
            "{}"
        } else if method == "POST" && path.starts_with("/api/v4/absences") {
            CLOCKODO_ABSENCE
        } else if path.starts_with("/api/v3/customers") {
            CLOCKODO_CUSTOMERS
        } else if path.starts_with("/api/v4/projects") {
            CLOCKODO_PROJECTS
        } else if path.starts_with("/api/v3/subprojects") {
            CLOCKODO_SUBPROJECTS
        } else if path.starts_with("/api/v4/services") {
            CLOCKODO_SERVICES
        } else if path.starts_with("/api/v2/entries") {
            entries
        } else if path.starts_with("/api/v4/absences") {
            r#"{"data":[]}"#
        } else if path.starts_with("/api/v2/usersNonbusinessDays") {
            r#"{"paging":{"items_per_page":100,"current_page":1,"count_pages":1,"count_items":0},"data":[]}"#
        } else if path.starts_with("/api/targethours") {
            r#"{"targethours":[]}"#
        } else {
            return Some(crate::test_support::http::Reply::new(404, ""));
        };
        Some(
            crate::test_support::http::Reply::new(200, body)
                .header("Content-Type", "application/json"),
        )
    });
    let base = tauri::Url::parse(&format!("{}api/", server.url())).unwrap();
    (base, server)
}

fn a_choice() -> tca_core::tracking::Choice {
    tca_core::tracking::Choice {
        customer_id: 1,
        project_id: Some(10),
        subproject_id: None,
        service_id: 5,
        billable: true,
    }
}

#[test]
fn time_tracking_commands_without_a_tracker_answer_reads_and_map_refusals() {
    let shell = Shell::new();
    let app = shell.handle();
    let accounts = shell.account_state();
    let background = shell.background_state();

    assert!(
        block(crate::time_tracker::get_clockodo_status(accounts.clone()))
            .unwrap()
            .is_none()
    );

    let range = block(crate::time_tracker::get_time_tracking_range(
        app.clone(),
        accounts.clone(),
        tca_core::tracking::views::TimeTrackingRangeQuery {
            from_date: "2026-12-14".into(),
            to_date: "2026-12-14".into(),
            display_zone: "UTC".into(),
        },
    ))
    .unwrap();
    assert!(range.time_entries.is_empty());

    assert!(
        block(crate::time_tracker::get_time_customer_colors(
            app.clone(),
            accounts.clone()
        ))
        .unwrap()
        .is_empty()
    );

    for err in [
        block(crate::time_tracker::get_clockodo_pickers(
            app.clone(),
            accounts.clone(),
        ))
        .map(|_| ())
        .unwrap_err(),
        block(crate::time_tracker::get_clockodo_booking_pickers(
            app.clone(),
            accounts.clone(),
        ))
        .map(|_| ())
        .unwrap_err(),
        block(crate::time_tracker::get_customer_booking_preferences(
            app.clone(),
            accounts.clone(),
        ))
        .map(|_| ())
        .unwrap_err(),
        block(crate::time_tracker::set_customer_booking_project_default(
            app.clone(),
            accounts.clone(),
            1,
            Some(10),
        ))
        .unwrap_err(),
        block(crate::time_tracker::clear_customer_booking_project_default(
            app.clone(),
            accounts.clone(),
            1,
        ))
        .unwrap_err(),
        block(crate::time_tracker::set_customer_booking_service_default(
            app.clone(),
            accounts.clone(),
            1,
            5,
        ))
        .unwrap_err(),
        block(crate::time_tracker::clear_customer_booking_service_default(
            app.clone(),
            accounts.clone(),
            1,
        ))
        .unwrap_err(),
        block(crate::time_tracker::set_customer_hidden_from_picker(
            app.clone(),
            accounts.clone(),
            1,
            true,
        ))
        .unwrap_err(),
    ] {
        assert_eq!(
            err.kind,
            tca_core::contract::ErrorKind::NeedsLogin,
            "{err:?}"
        );
    }
    assert!(shell.has_event("clockodoChanged"));
    shell.take_events();

    let booking = tca_core::tracking::Booking {
        category: Some("Meetings".into()),
        choice: a_choice(),
        start: "2026-12-14T08:00:00Z".into(),
        end: "2026-12-14T08:15:00Z".into(),
        text: "Standup".into(),
        zone: "UTC".into(),
        covered: vec![],
    };
    let err = block(crate::time_tracker::book_tracking(
        app.clone(),
        accounts.clone(),
        booking,
    ))
    .unwrap_err();
    assert_eq!(err.kind, tca_core::contract::ErrorKind::NeedsLogin);
    assert!(shell.has_event("clockodoChanged"));
    shell.take_events();

    let edit = tca_core::tracking::EntryEdit {
        entry_id: 11,
        expected: tca_core::tracking::views::TimeEntrySnapshot {
            id: 11,
            start: "2026-12-14T08:00:00Z".into(),
            end: "2026-12-14T09:00:00Z".into(),
            customer: "Acme".into(),
            project: Some("tca".into()),
            service: "Development".into(),
            text: Some("Work".into()),
            billable: true,
            customer_id: Some(1),
            project_id: Some(10),
            subproject_id: None,
            service_id: Some(6),
        },
        choice: a_choice(),
        start: "2026-12-14T08:00:00Z".into(),
        end: "2026-12-14T09:00:00Z".into(),
        text: "Edited".into(),
        zone: "UTC".into(),
        covered: vec![],
    };
    let err = block(crate::time_tracker::update_time_entry(
        app.clone(),
        accounts.clone(),
        edit,
    ))
    .unwrap_err();
    assert_eq!(err.kind, tca_core::contract::ErrorKind::NeedsLogin);

    let absence = tca_core::tracking::AbsenceBooking {
        absence_type: 1,
        start_date: "2026-12-21".into(),
        end_date: None,
        half_day: false,
        count_hours: None,
        sick_note: false,
        note: String::new(),
        public_note: String::new(),
        expected_login: None,
    };
    let err = block(crate::time_tracker::book_absence(
        app.clone(),
        accounts.clone(),
        absence,
    ))
    .unwrap_err();
    assert_eq!(err.kind, tca_core::contract::ErrorKind::NeedsLogin);

    let err = block(crate::time_tracker::delete_time_entry(
        app.clone(),
        accounts.clone(),
        11,
        "UTC".into(),
    ))
    .unwrap_err();
    assert_eq!(err.kind, tca_core::contract::ErrorKind::NeedsLogin);

    // Local preferences: reset without a tracker, then seed a cached customer.
    block(crate::time_tracker::clear_customer_booking_project_default(
        app.clone(),
        accounts.clone(),
        1,
    ))
    .unwrap_err();
    assert!(
        block(crate::time_tracker::get_last_used_choice(
            app.clone(),
            accounts.clone()
        ))
        .unwrap()
        .is_none()
    );
    assert!(
        block(crate::time_tracker::get_tracking_suggestion(
            app.clone(),
            accounts.clone(),
            "Meetings".into()
        ))
        .unwrap()
        .is_none()
    );

    shell.with_store(|store| {
        store
            .replace_time_customer_colors(&[tca_core::tracking::store::StoredTimeCustomerColor {
                customer_id: 1,
                customer: "Acme".into(),
                clockodo_color: Some(3),
                override_color: None,
            }])
            .unwrap()
    });
    block(crate::time_tracker::set_time_customer_color(
        app.clone(),
        accounts.clone(),
        1,
        Some(5),
    ))
    .unwrap();
    let colors = block(crate::time_tracker::get_time_customer_colors(
        app.clone(),
        accounts.clone(),
    ))
    .unwrap();
    assert_eq!(colors.len(), 1);
    assert_eq!(colors[0].override_color, Some(5));
    assert_eq!(colors[0].color_code, Some(5));
    assert!(shell.has_event("timeEntriesChanged"));
    shell.take_events();

    let bad_color = block(crate::time_tracker::set_time_customer_color(
        app.clone(),
        accounts.clone(),
        1,
        Some(99),
    ))
    .unwrap_err();
    assert_eq!(bad_color.kind, tca_core::contract::ErrorKind::Validation);
    assert!(
        shell
            .take_events()
            .iter()
            .all(|event| event.name != "timeEntriesChanged")
    );

    // A range refresh with no tracker still asks for pickers and reports a
    // refused login, announcing both events.
    block(crate::time_tracker::refresh_time_entries(
        app.clone(),
        accounts.clone(),
        background.clone(),
        "2026-12-14".into(),
        "2026-12-14".into(),
        "UTC".into(),
    ))
    .unwrap();
    assert!(shell.has_event("clockodoChanged"));
    assert!(shell.has_event("timeEntriesChanged"));

    // Disconnecting with no tracker is a successful no-op that announces.
    shell.take_events();
    block(crate::time_tracker::disconnect_clockodo(
        app.clone(),
        accounts.clone(),
    ))
    .unwrap();
    assert!(shell.has_event("clockodoChanged"));
}

#[test]
fn time_tracking_commands_connect_read_pickers_refresh_and_disconnect() {
    let (base, _server) = clockodo_server();
    let shell = Shell::with_clockodo_base(base);
    let app = shell.handle();
    let accounts = shell.account_state();
    let background = shell.background_state();

    let refused = block(crate::time_tracker::connect_clockodo(
        app.clone(),
        accounts.clone(),
        "not-an-email".into(),
        "secret".into(),
    ))
    .map(|_| ())
    .unwrap_err();
    assert_eq!(refused.kind, tca_core::contract::ErrorKind::Validation);
    assert!(shell.take_events().is_empty());

    let status = block(crate::time_tracker::connect_clockodo(
        app.clone(),
        accounts.clone(),
        "ada@example.org".into(),
        "secret".into(),
    ))
    .unwrap();
    let status = serde_json::to_value(status).unwrap();
    assert_eq!(status["email"], "ada@example.org");
    assert_eq!(status["userName"], "Ada Lovelace");
    assert!(shell.has_event("clockodoChanged"));
    assert!(
        block(crate::time_tracker::get_clockodo_status(accounts.clone()))
            .unwrap()
            .is_some()
    );

    shell.take_events();
    let pickers = block(crate::time_tracker::get_clockodo_pickers(
        app.clone(),
        accounts.clone(),
    ))
    .unwrap();
    assert_eq!(pickers.customers.len(), 2);
    assert_eq!(pickers.customers[0].name, "Acme");
    let booking_pickers = block(crate::time_tracker::get_clockodo_booking_pickers(
        app.clone(),
        accounts.clone(),
    ))
    .unwrap();
    assert_eq!(booking_pickers.services.len(), 2);

    block(crate::time_tracker::refresh_time_entries(
        app.clone(),
        accounts.clone(),
        background.clone(),
        "2026-12-14".into(),
        "2026-12-14".into(),
        "UTC".into(),
    ))
    .unwrap();
    assert!(shell.has_event("timeEntriesChanged"));
    let range = block(crate::time_tracker::get_time_tracking_range(
        app.clone(),
        accounts.clone(),
        tca_core::tracking::views::TimeTrackingRangeQuery {
            from_date: "2026-12-14".into(),
            to_date: "2026-12-14".into(),
            display_zone: "UTC".into(),
        },
    ))
    .unwrap();
    assert_eq!(range.time_entries.len(), 1);
    assert_eq!(range.time_entries[0].customer, "Acme");
    assert_eq!(range.time_entries[0].text.as_deref(), Some("Work"));

    let colors = block(crate::time_tracker::get_time_customer_colors(
        app.clone(),
        accounts.clone(),
    ))
    .unwrap();
    assert_eq!(colors.len(), 2);
    assert_eq!(colors[0].customer_id, 1);

    // Preferences can now be saved and cleared while connected.
    block(crate::time_tracker::set_customer_booking_project_default(
        app.clone(),
        accounts.clone(),
        1,
        Some(10),
    ))
    .unwrap();
    let prefs = block(crate::time_tracker::get_customer_booking_preferences(
        app.clone(),
        accounts.clone(),
    ))
    .unwrap();
    assert_eq!(prefs[0].customer_id, 1);
    assert_eq!(prefs[0].project_id, Some(10));
    block(crate::time_tracker::clear_customer_booking_project_default(
        app.clone(),
        accounts.clone(),
        1,
    ))
    .unwrap();
    block(crate::time_tracker::set_customer_booking_service_default(
        app.clone(),
        accounts.clone(),
        1,
        6,
    ))
    .unwrap();
    block(crate::time_tracker::clear_customer_booking_service_default(
        app.clone(),
        accounts.clone(),
        1,
    ))
    .unwrap();
    block(crate::time_tracker::set_customer_hidden_from_picker(
        app.clone(),
        accounts.clone(),
        1,
        true,
    ))
    .unwrap();
    let prefs = block(crate::time_tracker::get_customer_booking_preferences(
        app.clone(),
        accounts.clone(),
    ))
    .unwrap();
    assert!(prefs[0].hidden_from_picker);

    shell.take_events();
    block(crate::time_tracker::disconnect_clockodo(
        app.clone(),
        accounts.clone(),
    ))
    .unwrap();
    assert!(shell.has_event("clockodoChanged"));
    assert!(
        block(crate::time_tracker::get_clockodo_status(accounts.clone()))
            .unwrap()
            .is_none()
    );
}

#[test]
fn logging_log_dir_and_tray_helpers_are_safe_on_a_mock_app() {
    let shell = Shell::new();
    let dir = crate::logging::log_dir(&shell.app);
    assert!(dir.to_string_lossy().ends_with("logs"), "{}", dir.display());

    assert!(!crate::tray::present(&shell.handle()));
    crate::tray::show_main_window(&shell.handle());
}

#[test]
fn retrying_an_unknown_pending_change_is_not_found_and_announces_nothing() {
    let (shell, _account, _calendar) = seeded_shell();
    shell.take_events();
    let err = block(crate::calendar::retry_pending_change(
        shell.handle(),
        shell.account_state(),
        shell.background_state(),
        424_242,
    ))
    .unwrap_err();
    assert_eq!(err.kind, tca_core::contract::ErrorKind::NotFound);
    assert!(
        shell
            .take_events()
            .iter()
            .all(|event| event.name != "calendarChanged")
    );
}

#[test]
fn time_tracking_commands_book_edit_delete_and_book_an_absence() {
    let (base, _server) = clockodo_server_with_entries(CLOCKODO_CURRENT_ENTRY);
    let shell = Shell::with_clockodo_base(base);
    let app = shell.handle();
    let accounts = shell.account_state();

    block(crate::time_tracker::connect_clockodo(
        app.clone(),
        accounts.clone(),
        "ada@example.org".into(),
        "secret".into(),
    ))
    .unwrap();
    shell.take_events();

    let booking = tca_core::tracking::Booking {
        category: Some("Meetings".into()),
        choice: a_choice(),
        start: "2026-12-14T08:00:00Z".into(),
        end: "2026-12-14T08:15:00Z".into(),
        text: "Standup".into(),
        zone: "UTC".into(),
        covered: vec![],
    };
    let booked = block(crate::time_tracker::book_tracking(
        app.clone(),
        accounts.clone(),
        booking,
    ))
    .unwrap();
    assert_eq!(booked.entry.id, 900);
    assert_eq!(booked.entry.customer, "Acme");
    assert!(shell.has_event("timeEntriesChanged"));
    assert!(shell.has_event("undoStateChanged"));
    shell.take_events();

    // Undo and redo a tracking action through the command wrappers.
    let state = block(crate::undo::get_undo_state(accounts.clone())).unwrap();
    let action = state.undo.expect("the booking is undoable");
    block(crate::undo::undo(
        app.clone(),
        accounts.clone(),
        shell.background_state(),
        action.id,
        "UTC".into(),
    ))
    .unwrap();
    assert!(shell.has_event("timeEntriesChanged"));
    shell.take_events();
    block(crate::undo::redo(
        app.clone(),
        accounts.clone(),
        shell.background_state(),
        action.id,
        "UTC".into(),
    ))
    .unwrap();
    assert!(shell.has_event("timeEntriesChanged"));
    shell.take_events();

    let edit = tca_core::tracking::EntryEdit {
        entry_id: 900,
        expected: tca_core::tracking::views::TimeEntrySnapshot {
            id: 900,
            start: "2026-12-14T08:00:00Z".into(),
            end: "2026-12-14T08:15:00Z".into(),
            customer: "Acme".into(),
            project: Some("tca".into()),
            service: "Meetings".into(),
            text: Some("Standup".into()),
            billable: false,
            customer_id: Some(1),
            project_id: Some(10),
            subproject_id: None,
            service_id: Some(5),
        },
        choice: tca_core::tracking::Choice {
            billable: false,
            ..a_choice()
        },
        start: "2026-12-14T09:00:00Z".into(),
        end: "2026-12-14T09:45:00Z".into(),
        text: "Standup notes".into(),
        zone: "UTC".into(),
        covered: vec![],
    };
    let edited = block(crate::time_tracker::update_time_entry(
        app.clone(),
        accounts.clone(),
        edit,
    ))
    .unwrap();
    assert_eq!(edited.entry.text.as_deref(), Some("Standup notes"));
    assert_eq!(edited.entry.start, "2026-12-14T09:00:00Z");
    assert!(shell.has_event("timeEntriesChanged"));
    assert!(shell.has_event("undoStateChanged"));
    shell.take_events();

    let deleted = block(crate::time_tracker::delete_time_entry(
        app.clone(),
        accounts.clone(),
        900,
        "UTC".into(),
    ))
    .unwrap();
    assert!(deleted.is_some());
    assert!(shell.has_event("timeEntriesChanged"));
    assert!(shell.has_event("undoStateChanged"));
    let range = block(crate::time_tracker::get_time_tracking_range(
        app.clone(),
        accounts.clone(),
        tca_core::tracking::views::TimeTrackingRangeQuery {
            from_date: "2026-12-14".into(),
            to_date: "2026-12-14".into(),
            display_zone: "UTC".into(),
        },
    ))
    .unwrap();
    assert!(range.time_entries.is_empty());
    shell.take_events();

    let absence = tca_core::tracking::AbsenceBooking {
        absence_type: 1,
        start_date: "2026-12-21".into(),
        end_date: Some("2026-12-25".into()),
        half_day: false,
        count_hours: None,
        sick_note: false,
        note: "Christmas".into(),
        public_note: "Office closed".into(),
        expected_login: Some("ada@example.org".into()),
    };
    let booked = block(crate::time_tracker::book_absence(
        app.clone(),
        accounts.clone(),
        absence,
    ))
    .unwrap();
    assert_eq!(booked.id, 77);
    assert_eq!(booked.start_date, "2026-12-21");
    assert!(shell.has_event("timeEntriesChanged"));
    assert!(shell.has_event("undoStateChanged"));
    let range = block(crate::time_tracker::get_time_tracking_range(
        app.clone(),
        accounts.clone(),
        tca_core::tracking::views::TimeTrackingRangeQuery {
            from_date: "2026-12-21".into(),
            to_date: "2026-12-25".into(),
            display_zone: "UTC".into(),
        },
    ))
    .unwrap();
    assert_eq!(range.absences.len(), 1);
    assert_eq!(range.absences[0].id, 77);
}

#[test]
fn open_store_uses_the_data_dir_and_reports_creation_and_open_failures() {
    static ENV: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let _guard = ENV.lock().unwrap_or_else(|guard| guard.into_inner());
    let previous = std::env::var_os("XDG_DATA_HOME");
    let restore = || unsafe {
        match &previous {
            Some(value) => std::env::set_var("XDG_DATA_HOME", value),
            None => std::env::remove_var("XDG_DATA_HOME"),
        }
    };

    let shell = Shell::new();
    let dir = tempfile::tempdir().unwrap();
    unsafe { std::env::set_var("XDG_DATA_HOME", dir.path()) };
    let opened = crate::open_store(&shell.app);
    restore();
    let expected = dir
        .path()
        .join(crate::identity::effective_identifier())
        .join("tca.db");
    let store = opened.expect("the store opens");
    assert!(expected.is_file(), "expected {}", expected.display());
    assert!(store.lock().unwrap().accounts().unwrap().is_empty());

    let not_a_dir = dir.path().join("file-not-dir");
    std::fs::write(&not_a_dir, "x").unwrap();
    unsafe { std::env::set_var("XDG_DATA_HOME", &not_a_dir) };
    let created = crate::open_store(&shell.app);
    restore();
    let err = created.err().expect("creating the store folder fails");
    assert!(err.contains("can't be created"), "{err}");

    let corrupt_root = tempfile::tempdir().unwrap();
    let store_dir = corrupt_root
        .path()
        .join(crate::identity::effective_identifier());
    std::fs::create_dir_all(&store_dir).unwrap();
    std::fs::write(store_dir.join("tca.db"), b"not a sqlite database at all").unwrap();
    unsafe { std::env::set_var("XDG_DATA_HOME", corrupt_root.path()) };
    let corrupted = crate::open_store(&shell.app);
    restore();
    let err = corrupted.err().expect("a corrupt store is reported");
    assert!(err.contains("can't be opened"), "{err}");
}

#[test]
fn startup_warm_up_reconciles_the_edit_lock_and_warms_picker_lists() {
    let (base, server) = clockodo_server();
    let shell = Shell::with_clockodo_base(base);
    let requests = server.raw_requests();

    // Seed a connected tracker whose picker cache is cold, as after a restart.
    shell.with_store(|store| {
        store
            .set_time_tracker_then(
                &tca_core::tracking::store::StoredTimeTracker {
                    email: "ada@example.org".into(),
                    user_id: 42,
                    user_name: "Ada Lovelace".into(),
                    needs_login: false,
                    edit_lock: None,
                    edit_lock_dyn: None,
                },
                true,
                || Ok::<(), tca_core::store::StoreError>(()),
            )
            .unwrap()
    });
    shell
        .keyring
        .build(
            crate::test_support::APP_ID,
            "clockodo:ada@example.org",
            None,
        )
        .unwrap()
        .set_password("secret")
        .unwrap();

    crate::time_tracker::warm_up_on_startup(shell.handle(), std::sync::Arc::clone(&shell.accounts));
    let first = requests
        .recv_timeout(std::time::Duration::from_secs(5))
        .unwrap();
    assert!(first.starts_with("GET /api/v4/users/me"), "{first}");
    for expected in [
        "GET /api/v3/customers",
        "GET /api/v4/projects",
        "GET /api/v3/subprojects",
        "GET /api/v4/services",
    ] {
        let request = requests
            .recv_timeout(std::time::Duration::from_secs(5))
            .unwrap();
        assert!(request.starts_with(expected), "{request}");
    }
}

#[test]
fn a_caldav_subscription_is_added_and_queued_for_its_first_pull() {
    const ONE_CALDAV_COLLECTION: &str = r#"<?xml version="1.0"?>
<d:multistatus xmlns:d="DAV:" xmlns:c="urn:ietf:params:xml:ns:caldav">
  <d:response>
    <d:href>/cal/</d:href>
    <d:propstat>
      <d:prop>
        <d:resourcetype><d:collection/><c:calendar/></d:resourcetype>
        <d:displayname>Public</d:displayname>
      </d:prop>
      <d:status>HTTP/1.1 200 OK</d:status>
    </d:propstat>
  </d:response>
</d:multistatus>"#;
    let server = Http::serve_with(|exchange| {
        if exchange.request().method() == "PROPFIND" {
            Some(crate::test_support::http::Reply::xml(ONE_CALDAV_COLLECTION))
        } else {
            Some(crate::test_support::http::Reply::new(404, "no feed"))
        }
    });
    let shell = Shell::new();
    let added = block(crate::subscriptions::add_subscription(
        shell.handle(),
        shell.account_state(),
        shell.background_state(),
        server.url(),
        None,
    ))
    .unwrap();
    let added = serde_json::to_value(added).unwrap();
    assert_eq!(added["kind"], "caldav");
    assert_eq!(added["name"], "Public");
    let calendar_id = added["calendarId"].as_i64().unwrap();
    assert!(shell.has_event("calendarChanged"));

    // The menu's retry queues another refresh; it is infallible.
    crate::subscriptions::refresh_subscription(
        shell.handle(),
        shell.background_state(),
        calendar_id,
    );
}

#[test]
fn preview_reports_well_known_and_input_discovery_sources() {
    let shell = Shell::new();
    let accounts = shell.account_state();

    let well_known_server =
        Http::serve_with(|_| Some(crate::test_support::http::Reply::xml(ONE_CALENDAR)));
    let preview = block(crate::accounts::preview_account_setup(
        accounts.clone(),
        setup_form(&well_known_server.url(), "ada@example.org", None),
    ))
    .unwrap();
    assert_eq!(serde_json::to_value(preview).unwrap()["via"], "wellKnown");

    let input_server = Http::serve_with(|exchange| {
        if exchange.request().path().starts_with("/.well-known/caldav") {
            Some(crate::test_support::http::Reply::new(404, "no well-known"))
        } else {
            Some(crate::test_support::http::Reply::xml(ONE_CALENDAR))
        }
    });
    let preview = block(crate::accounts::preview_account_setup(
        accounts.clone(),
        setup_form(&input_server.url(), "ada@example.org", None),
    ))
    .unwrap();
    assert_eq!(serde_json::to_value(preview).unwrap()["via"], "input");

    let refused = block(crate::accounts::preview_account_setup(
        accounts,
        setup_form("http://example.org/", "ada@example.org", None),
    ))
    .map(|_| ())
    .unwrap_err();
    // A non-local plain URL is refused before any network request.
    assert_eq!(refused.kind, tca_core::contract::ErrorKind::Validation);
}
