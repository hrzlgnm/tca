-- The Store's first shipped schema, version 1 (ADR 0006). Never edit it once
-- released, not even to add a column: a Store that exists would not get the
-- change. Append a migration to MIGRATIONS in store.rs instead.

-- Account and Calendar ids cross to the UI, which can hold one past its
-- removal: AUTOINCREMENT keeps a removed id from naming a newer row.
CREATE TABLE accounts (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    base_url TEXT NOT NULL,
    username TEXT NOT NULL,
    -- The user's identity for Invitations (issue #248).
    email_address TEXT NOT NULL,
    needs_login INTEGER NOT NULL DEFAULT 0,
    -- The principal's calendar-user-address-set, as a JSON array: the login is
    -- not always the address the server knows.
    user_addresses TEXT NOT NULL DEFAULT '[]',
    -- Whether the principal offers CalDAV scheduling (RFC 6638). Without it a
    -- Reply could never reach the organizer: the UI disables it.
    scheduling_available INTEGER NOT NULL DEFAULT 0,
    -- Whether the server writes SCHEDULE-STATUS, learned from real Replies:
    -- NULL until one completes, then 1 or 0. Any later body with it sets 1.
    schedule_status_written INTEGER,
    -- Whether scheduling support was ever probed; at 0 the next sync does it.
    scheduling_probed INTEGER NOT NULL DEFAULT 0,
    -- The principal's schedule-outbox-URL, for free/busy queries (RFC 6638
    -- section 5). NULL when the server offers no scheduling.
    outbox_url TEXT
) STRICT;

-- A Calendar's source is exactly one of an Account (a CalDAV collection) or a
-- Subscription (a public URL and its kind, issue #366).
CREATE TABLE calendars (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    account_id INTEGER REFERENCES accounts (id) ON DELETE CASCADE,
    subscription_url TEXT,
    subscription_kind TEXT CHECK (subscription_kind IN ('feed', 'caldav')),
    href TEXT NOT NULL,
    display_name TEXT NOT NULL,
    -- A deleted server Calendar is kept only when unsynced work makes removal
    -- destructive. Gone Calendars are read-only and never pushed or pulled.
    gone INTEGER NOT NULL DEFAULT 0,
    -- DAV:current-user-privilege-set grants no write. Writable until a sync or
    -- discovery says otherwise.
    read_only INTEGER NOT NULL DEFAULT 0,
    color TEXT NOT NULL DEFAULT '',
    -- Hidden from the week view (issue #145). A view preference only: sync,
    -- Reminders and explicit pickers ignore it.
    hidden INTEGER NOT NULL DEFAULT 0,
    -- Switched off in Accounts (issue #155): dormant, with its Events and
    -- unsynced changes held. Independent of hidden; gone clears it.
    disabled INTEGER NOT NULL DEFAULT 0,
    -- The local Display name shown instead of the server's; NULL shows that
    -- one. Never written to the server.
    display_name_override TEXT,
    -- The Default Reminder for new Events (issue #290): minutes before the
    -- start (negative after it), NULL for none. Never written to the server.
    default_reminder INTEGER,
    -- A Read-only Calendar's own Reminders (issue #375), never written to the
    -- source. Offsets are minutes from the start (timed) or from an All-day
    -- Occurrence's midnight, NULL when off; silencing drops the source's own
    -- VALARMs from the plan.
    calendar_reminder_timed INTEGER,
    calendar_reminder_all_day INTEGER,
    source_reminders_silenced INTEGER NOT NULL DEFAULT 0,
    -- Whether learned_contacts has read this Calendar's stored resources.
    contacts_filled INTEGER NOT NULL DEFAULT 0,
    UNIQUE (account_id, href),
    CHECK ((account_id IS NULL) <> (subscription_url IS NULL)),
    CHECK ((subscription_url IS NULL) = (subscription_kind IS NULL)),
    CHECK (subscription_url IS NULL OR read_only = 1)
) STRICT;

-- One Subscription per normalized URL.
CREATE UNIQUE INDEX calendars_subscription_url ON calendars (subscription_url)
    WHERE subscription_url IS NOT NULL;

-- Where a Calendar's sync stands, and a Subscription's last refresh outcome.
CREATE TABLE calendar_sync (
    calendar_id INTEGER PRIMARY KEY REFERENCES calendars (id) ON DELETE CASCADE,
    sync_token TEXT,
    ctag TEXT,
    last_reconcile INTEGER,
    -- A feed's HTTP validators.
    feed_etag TEXT,
    feed_last_modified TEXT,
    -- Every Subscription's last refresh outcome.
    last_refresh INTEGER,
    last_error TEXT
) STRICT;

-- Event resources: the raw bytes are canonical (ADR 0006), the rest of a row
-- is either sync state or derived from them.
CREATE TABLE resources (
    calendar_id INTEGER NOT NULL REFERENCES calendars (id) ON DELETE CASCADE,
    href TEXT NOT NULL,
    uid TEXT NOT NULL,
    etag TEXT,
    raw BLOB NOT NULL,
    deleted_at INTEGER,
    origin TEXT NOT NULL DEFAULT 'server' CHECK (origin IN ('server', 'local')),
    version INTEGER NOT NULL DEFAULT 0,
    -- A coarse search span, in Unix seconds: no Occurrence starts before
    -- span_first, none ends after span_last (NULL: no bound). It only lets a
    -- range read skip resources that cannot reach its window. span_known = 0
    -- means the next read parses the resource and fills it in.
    span_known INTEGER NOT NULL DEFAULT 0,
    span_first INTEGER,
    span_last INTEGER,
    -- Whether reminder_firings holds this resource's firings, and whether any
    -- of its alarms can fire. At 0 the next read builds them.
    reminder_known INTEGER NOT NULL DEFAULT 0,
    reminder_has_alarms INTEGER NOT NULL DEFAULT 0,
    -- A fingerprint of the Pending changes the firings were built from: a
    -- mismatch on read rebuilds that one resource (#328).
    reminder_pending TEXT,
    -- The Event as the user last saw it, while an organizer's change of its
    -- time or place waits to be dismissed (issue #567). NULL when none waits.
    last_seen_raw BLOB,
    PRIMARY KEY (calendar_id, href)
) STRICT, WITHOUT ROWID;
CREATE INDEX resources_uid ON resources (calendar_id, uid);

-- Open-ended Events are searched by their first start, bounded ones by
-- their last end: one index each, so neither has to walk the other's rows.
CREATE INDEX resources_span_open ON resources (span_first)
    WHERE deleted_at IS NULL AND span_known = 1 AND span_last IS NULL;
CREATE INDEX resources_span_closed ON resources (span_last, span_first)
    WHERE deleted_at IS NULL AND span_known = 1 AND span_last IS NOT NULL;

-- Rows still to index, so a warm store does not scan every blob to find none.
CREATE INDEX resources_unindexed ON resources (calendar_id, href)
    WHERE deleted_at IS NULL AND span_known = 0;

-- Any new bytes may move the Event or its alarms: forget what was derived
-- from the old ones, so the next read refills it.
CREATE TRIGGER resources_span_stale AFTER UPDATE OF raw ON resources
BEGIN
    UPDATE resources SET span_known = 0
     WHERE calendar_id = old.calendar_id AND href = old.href;
END;
CREATE TRIGGER resources_reminder_stale AFTER UPDATE OF raw ON resources
BEGIN
    UPDATE resources SET reminder_known = 0
     WHERE calendar_id = old.calendar_id AND href = old.href;
    DELETE FROM reminder_firings
     WHERE calendar_id = old.calendar_id AND href = old.href;
END;

-- A query must find what needs rebuilding without reading every resource:
-- the few unbuilt or Pending-stamped rows, and the rows that can fire.
CREATE INDEX resources_reminder_check ON resources (calendar_id, href)
    WHERE deleted_at IS NULL AND (reminder_known = 0 OR reminder_pending IS NOT NULL);
CREATE INDEX resources_reminder_alarms ON resources (calendar_id, href)
    WHERE deleted_at IS NULL AND reminder_has_alarms = 1;

-- Local edits not yet confirmed by the server.
CREATE TABLE pending_changes (
    seq INTEGER PRIMARY KEY AUTOINCREMENT,
    calendar_id INTEGER NOT NULL,
    href TEXT NOT NULL,
    recurrence_id TEXT NOT NULL,
    kind TEXT NOT NULL,
    intent TEXT NOT NULL,
    state TEXT NOT NULL DEFAULT 'pending'
        CHECK (state IN ('pending', 'conflict', 'reverted')),
    conflict_reason TEXT,
    attempts INTEGER NOT NULL DEFAULT 0,
    next_attempt_at INTEGER,
    notice_dismissed INTEGER NOT NULL DEFAULT 0,
    revision INTEGER NOT NULL DEFAULT 0,
    -- A push has claimed this change. Set before any request goes out and
    -- cleared when the push's outcome is recorded (issue #94): a leftover claim
    -- means the previous run died mid-push, so the write may have landed
    -- unrecorded and discard stays blocked until a later push settles it.
    push_claimed_at_ms INTEGER,
    FOREIGN KEY (calendar_id, href)
        REFERENCES resources (calendar_id, href) ON DELETE CASCADE
) STRICT;
CREATE INDEX pending_changes_target ON pending_changes (calendar_id, href);

-- The people a Calendar's Events name (#594), learned as each Event resource
-- is stored, to suggest as attendees. Local only, and cumulative: removing an
-- Event forgets nobody, removing the Calendar forgets everybody. One row per
-- person and time, in Unix seconds: an Event's first start, so that a read
-- can leave out what Events still to come say, or the moment the user invited
-- them. name is the one given then.
CREATE TABLE learned_contacts (
    calendar_id INTEGER NOT NULL REFERENCES calendars (id) ON DELETE CASCADE,
    address TEXT NOT NULL COLLATE NOCASE,
    at INTEGER NOT NULL,
    name TEXT,
    PRIMARY KEY (calendar_id, address, at)
) STRICT, WITHOUT ROWID;

-- The one default Calendar for new Events (#238): a singleton local
-- preference for this installation, never written to the server. The
-- reference cascades, so removing the Calendar (or its Account) clears it
-- and no stale id lingers.
CREATE TABLE default_calendar (
    singleton INTEGER PRIMARY KEY CHECK (singleton = 1),
    calendar_id INTEGER NOT NULL REFERENCES calendars (id) ON DELETE CASCADE
) STRICT;

-- A Category's local display colour (#271): a preference of this machine,
-- never written back to a server. NOCASE: `Work` and `work` share one
-- colour, and the first configured spelling stays the stored one.
CREATE TABLE category_colors (
    name TEXT PRIMARY KEY COLLATE NOCASE,
    color TEXT NOT NULL
) STRICT, WITHOUT ROWID;

-- Local Reminder actions. The server's VALARM bytes stay unchanged;
-- Dismiss and Snooze are per-tca acknowledgements only.
CREATE TABLE reminder_actions (
    calendar_id INTEGER NOT NULL REFERENCES calendars (id) ON DELETE CASCADE,
    uid TEXT NOT NULL,
    recurrence_id TEXT NOT NULL DEFAULT '',
    trigger_at INTEGER NOT NULL,
    action TEXT NOT NULL CHECK (action IN ('fired', 'dismiss', 'snooze')),
    snooze_until INTEGER,
    -- When a Reminder was recorded as shown, so one shown only through a
    -- notification can still be listed after a restart (#374). NULL for any
    -- other action.
    fired_at INTEGER,
    PRIMARY KEY (calendar_id, uid, recurrence_id, trigger_at)
) STRICT;

-- A derived index of Reminder firings (#265, ADR 0015), so resolving due
-- Reminders costs what is due rather than expanding every stored Event. Rows
-- are a cache, dropped whenever the raw bytes change.
CREATE TABLE reminder_firings (
    calendar_id INTEGER NOT NULL,
    href TEXT NOT NULL,
    uid TEXT NOT NULL,
    recurrence_id TEXT NOT NULL,
    trigger_at INTEGER NOT NULL,
    start_at INTEGER,
    end_at INTEGER,
    title TEXT NOT NULL,
    location TEXT,
    cancelled INTEGER NOT NULL,
    -- A Floating or All-day firing keeps wall-clock components: trigger_wall
    -- says trigger_at is one, span_wall says what start_at/end_at are (0 an
    -- instant, 1 a Floating wall clock, 2 All-day dates at midnight). A query
    -- resolves them in the current Display zone.
    trigger_wall INTEGER NOT NULL DEFAULT 0,
    span_wall INTEGER NOT NULL DEFAULT 0,
    PRIMARY KEY (calendar_id, href, recurrence_id, trigger_at),
    FOREIGN KEY (calendar_id, href)
        REFERENCES resources (calendar_id, href) ON DELETE CASCADE
) STRICT, WITHOUT ROWID;
CREATE INDEX reminder_firings_at ON reminder_firings (trigger_at, uid);
CREATE INDEX reminder_firings_uid ON reminder_firings (calendar_id, uid, recurrence_id, trigger_at);

-- How far the projection reaches ahead as last built, so an aged one
-- falls back rather than answering short.
CREATE TABLE reminder_projection_state (
    singleton INTEGER PRIMARY KEY CHECK (singleton = 1),
    built_at INTEGER NOT NULL
) STRICT;

-- Whether Reminder notifications ask the desktop to play a sound (#554):
-- a singleton local preference of this installation, never written to a
-- server. No row means on.
CREATE TABLE reminder_sound (
    singleton INTEGER PRIMARY KEY CHECK (singleton = 1),
    enabled INTEGER NOT NULL
) STRICT;

-- The one Time tracker (Clockodo). Its API key lives in the keyring.
CREATE TABLE time_tracker (
    id INTEGER PRIMARY KEY CHECK (id = 1),
    email TEXT NOT NULL,
    user_id INTEGER NOT NULL,
    user_name TEXT NOT NULL,
    needs_login INTEGER NOT NULL DEFAULT 0,
    -- The edit lock as last read, pre-flighted before every write. The rolling
    -- one is the raw setting in days: its boundary moves with the current day.
    edit_lock TEXT,
    edit_lock_dyn INTEGER
);

-- The connected Time tracker's Time entries, as last read: the lane shows
-- them offline. Times are Unix seconds, UTC.
CREATE TABLE time_entries (
    id INTEGER PRIMARY KEY,
    since INTEGER NOT NULL,
    until INTEGER NOT NULL,
    customer TEXT NOT NULL,
    project TEXT,
    service TEXT NOT NULL,
    text TEXT,
    billable INTEGER NOT NULL,
    -- The ids the entry was booked with, so the editor pre-fills from it.
    customer_id INTEGER,
    project_id INTEGER,
    subproject_id INTEGER,
    service_id INTEGER
);
CREATE INDEX time_entries_since ON time_entries (since);

-- Tracking mappings: what an Event books as in the Time tracker, kept per
-- Clockodo login and Leading Category (ADR 0020), the Category matched
-- ASCII case-insensitively. Names are labels as of the last booking; ids
-- are the keys.
CREATE TABLE tracking_mappings (
    user_id INTEGER NOT NULL,
    category TEXT NOT NULL COLLATE NOCASE,
    customer_id INTEGER NOT NULL,
    customer TEXT NOT NULL,
    project_id INTEGER,
    project TEXT,
    subproject_id INTEGER,
    subproject TEXT,
    service_id INTEGER NOT NULL,
    service TEXT NOT NULL,
    billable INTEGER NOT NULL,
    PRIMARY KEY (user_id, category)
);

-- The most recent successful booking's Choice (issue #126), pre-filling
-- occurrence-free booking only. Always replaced, never keyed: Times and
-- text are not remembered, and it is not a Tracking mapping.
CREATE TABLE last_used_choice (
    singleton INTEGER PRIMARY KEY CHECK (singleton = 1),
    customer_id INTEGER NOT NULL,
    customer TEXT NOT NULL,
    project_id INTEGER,
    project TEXT,
    subproject_id INTEGER,
    subproject TEXT,
    service_id INTEGER NOT NULL,
    service TEXT NOT NULL,
    billable INTEGER NOT NULL,
    -- The Clockodo user it belongs to: another's colliding ids must never
    -- pre-fill a booking.
    user_id INTEGER
);

-- Clockodo's customer colors and tca-local overrides, keyed by customer id.
-- Customers absent from later lists stay cached for historical Time entries.
CREATE TABLE time_customer_colors (
    customer_id INTEGER PRIMARY KEY,
    customer TEXT NOT NULL,
    clockodo_color INTEGER CHECK (clockodo_color BETWEEN 1 AND 9),
    override_color INTEGER CHECK (
        override_color BETWEEN 1 AND 9 OR override_color BETWEEN 16777216 AND 33554431
    )
) STRICT;

-- Local booking preferences, isolated to the connected Clockodo user.
CREATE TABLE time_customer_booking_preferences (
    user_id INTEGER NOT NULL,
    customer_id INTEGER NOT NULL,
    customer TEXT NOT NULL,
    -- Tells no default from an explicit No project.
    project_default_set INTEGER NOT NULL DEFAULT 0 CHECK (project_default_set IN (0, 1)),
    project_id INTEGER,
    project TEXT,
    service_id INTEGER,
    service TEXT,
    -- Only hides the Customer from the booking pickers.
    hidden_from_picker INTEGER NOT NULL DEFAULT 0 CHECK (hidden_from_picker IN (0, 1)),
    PRIMARY KEY (user_id, customer_id),
    CHECK (project_default_set = 1 OR (project_id IS NULL AND project IS NULL)),
    CHECK (project_id IS NOT NULL OR project IS NULL),
    CHECK (service_id IS NOT NULL OR service IS NULL)
) STRICT, WITHOUT ROWID;

-- The connected Time tracker's own Absences, as last read (#128): the
-- lane shows them offline. Dates are plain calendar dates; date_until is
-- the resolved end (the start date for a single-day Absence).
CREATE TABLE absences (
    id INTEGER PRIMARY KEY,
    date_since TEXT NOT NULL,
    date_until TEXT NOT NULL,
    type INTEGER NOT NULL,
    status INTEGER NOT NULL,
    half_day INTEGER NOT NULL,
    count_hours REAL,
    sick_note INTEGER,
    note TEXT,
    public_note TEXT,
    count_days REAL
);
CREATE INDEX absences_since ON absences (date_since);

-- The connected Time tracker's Nonbusiness days, as last read (#600): the
-- lane shows them offline. A recurring day keeps its id across years, so
-- its concrete plain date is part of the key.
CREATE TABLE nonbusiness_days (
    id INTEGER NOT NULL,
    evaluated_date TEXT NOT NULL,
    name TEXT NOT NULL,
    half_day INTEGER NOT NULL,
    PRIMARY KEY (id, evaluated_date)
);
CREATE INDEX nonbusiness_days_date ON nonbusiness_days (evaluated_date);

-- The connected Time tracker's target-hour settings, as last read (#601):
-- the week's target is computed from them, offline too. A row with a
-- monthly_target is a monthly one, whose weekday columns say 1 for a
-- workday and 0 for none; in a weekly row they are that weekday's hours.
CREATE TABLE target_hours (
    id INTEGER PRIMARY KEY,
    user_id INTEGER NOT NULL,
    date_since TEXT NOT NULL,
    date_until TEXT,
    monthly_target REAL,
    monday REAL NOT NULL,
    tuesday REAL NOT NULL,
    wednesday REAL NOT NULL,
    thursday REAL NOT NULL,
    friday REAL NOT NULL,
    saturday REAL NOT NULL,
    sunday REAL NOT NULL
) STRICT;
