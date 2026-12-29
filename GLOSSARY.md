# tca

A personal desktop calendar that keeps CalDAV calendars in sync and makes them pleasant to look at and edit, with tracked work time shown alongside.

## Language

**Account**:
One login on one CalDAV server; it owns one or more Calendars.
_Avoid_: Server, connection, profile

**Alias address**:
An email address the user adds to an **Account** by hand, for one the server doesn't list as theirs. It counts as the user's own when tca decides whether an Event is an **Invitation** or theirs to change. Purely local, never written to the server, and it never renames the Account.
_Avoid_: Secondary email, extra address

**Calendar**:
A named, colored collection of Events living under one Account or owned by one Subscription.
_Avoid_: Collection, list

**Subscription**:
A public calendar tca follows by URL, with no Account or login, owning exactly one read-only **Calendar**. It is either an iCalendar feed (an `.ics` or `webcal://` link) or a public CalDAV collection, refreshed in the background; its Calendar is never written to. Not an Account, and not a shared Calendar inside one.
_Avoid_: Feed (for the whole concept), public account, webcal

**Active Calendar**:
A **Calendar** whose own sync work is in flight right now. A hidden Calendar can be active; a Disabled or gone one never is.
_Avoid_: Syncing calendar, busy calendar

**Display name**:
The name tca shows for a **Calendar**. Set locally per Calendar, it overrides the name the server gives it; unset, the server name shows. Purely local — never written to the server.
_Avoid_: Custom name, alias

**Default Calendar**:
The one **Calendar** new Events start on, marked in Accounts and shared by every Account. A local preference of this installation, never written to the server. A default that is gone, disabled, read-only or hidden from the week view is not used: the first shown writable Calendar takes its place, and an explicit Calendar still wins.
_Avoid_: Primary calendar, main calendar

**Default Reminder**:
The optional **Reminder** a **Calendar** gives new Events: one offset in minutes from an Occurrence's start, set locally in Accounts beside colour, Hidden state and Display name. It seeds the new Event's form (and quick create) as a visible, editable choice and is never written to the server; a Calendar with none behaves as before. Distinct from a Calendar Reminder, which reminds for Events already on a Read-only Calendar instead of seeding new ones.
_Avoid_: Default alarm, calendar alarm

**Calendar Reminder**:
A **Reminder** kept on this machine that a **Read-only Calendar** gives every Event lacking its own (or every Event, when the source's Reminders are silenced). Set in Accounts with one offset for timed Events and one for All-day Events; it never reaches the server or feed. A writable Calendar has a Default Reminder instead.
_Avoid_: Calendar alarm, default alert

**Disabled Calendar**:
A **Calendar** the user has switched off in Accounts. It stays in the store with its Events and unsynced changes held, but dormant: no sync, display, reminders, search or editing until re-enabled — stronger than merely hidden.
_Avoid_: Offline calendar, muted calendar, excluded calendar

**Read-only Calendar**:
A Calendar the server doesn't let the user write to, by its `current-user-privilege-set`; tca shows it and refuses every change to its Events. A **Subscription**'s Calendar is always read-only, by being one. Local preferences (its colour, visibility, Display name, Disabled state or **Calendar Reminder**) are not changes to it and stay allowed.
_Avoid_: Locked calendar, shared calendar

**Event**:
A single scheduled thing as stored on the server: either one-off or a Series.
_Avoid_: Appointment, entry, item

**Event class**:
An Event's iCalendar `CLASS`: public, private or confidential. A Private Event's card shows a lock and a Confidential one a shield with a lock, while a Public Event carries no mark; a non-public Event's read-only details show the same mark and name the class, and its editable form sets it like any other field. An absent `CLASS` is public, and a value tca does not know reads as confidential. An indication only for display: tca never hides a private Event's title or details. For tracking it is a gate: a non-public Event is never Trackable.
_Avoid_: Visibility, privacy flag, ACL

**Busy/Free**:
Whether an Event blocks the user's time, as the iCalendar `TRANSP` property states it: `TRANSPARENT` is free, while `OPAQUE`, an absent value and a value tca does not know are busy. A free Event's card carries a clock mark and its accessible name says Free, and its details say it does not block time; the form offers the choice as "Show as". It is the user's own mark, like Reminders and Categories, so alone it never raises a meeting's SEQUENCE, and a Series edit reaches Overrides by the same rule as the Event class.
_Avoid_: Availability, status, out-of-office

**Description**:
An Event's free text: its iCalendar DESCRIPTION property, shown on its card and in its popover and edited beside title and location. Not a Time entry's text, which is a separate field of the Time tracker.
_Avoid_: Notes, details, body

**Category**:
A free-text label an Event carries, as the iCalendar CATEGORIES property stores it (`Work`, `Private`, a project name). Event data, written to the server; an Event may have several, and `Work` and `work` are the same Category. Not a Clockodo **Service**, which the glossary also never calls a Category.
_Avoid_: Tag, label

**Leading Category**:
The first Category an Event carries, in written order. It decides the Event's Tracking mapping; an Event without one is booked without a mapping.
_Avoid_: Primary Category (Primary is a Series' defining component), main Category

**Category colour**:
A local display preference mapping a Category to a colour: one of the Calendar colour swatches, or any custom opaque hex value picked in Preferences (under Settings). Never written to the server, and global across Accounts and Calendars, so the same Category looks the same everywhere.
_Avoid_: Tag colour, label colour

**Series**:
An Event that repeats according to a recurrence rule, together with its Overrides.
_Avoid_: Recurring event, rule

**Primary**:
A Series' defining component — the one without a RECURRENCE-ID, carrying the recurrence rule and the Series' clock; Overrides override it. A one-off Event likewise has a Primary, with no Overrides and no recurrence rule.
_Avoid_: master

**Edit scope**:
The Occurrences an edit to a Series applies to: this one, this and following, or all.
_Avoid_: Range, edit mode

**Split**:
Cutting a Series in two at an Occurrence, so that Occurrence and the ones after it become a new, unrelated Series.
_Avoid_: Fork, detach

**Occurrence**:
One concrete instance of an Event in time; a one-off Event has exactly one.
_Avoid_: Instance, slot

**Workday**:
A day from Monday to Friday, whatever the public holidays, **Absences** or a hidden weekend. An Event repeating every workday is a **Series** on exactly these days, each week.
_Avoid_: Weekday (any of the seven days), business day, working day

**Override**:
An Occurrence of a Series whose details were changed individually. When the Series' rule is removed, its Overrides stay in the resource as Events of their own.
_Avoid_: Exception, detached instance

**Display zone**:
The time zone tca shows times in: always the system's current zone.
_Avoid_: Local time, user time zone

**Floating time**:
A time of day with no zone attached, which happens at that clock time wherever the user is.
_Avoid_: Local event, zoneless

**All-day Event**:
An Event that covers whole calendar dates rather than a span of time, and lands on the same dates in every zone.
_Avoid_: Full-day, date event

**Pending change**:
A change the user made that isn't on the server yet.
_Avoid_: Outbox item, unsynced edit, dirty

**Undo**:
A new change that reverses the user's latest action on Events or Time entries, whether or not that action has reached the server. It restores only what the action touched, and never replaces a newer value.
_Avoid_: Revert, rollback, discard

**Redo**:
Applying again the action the latest **Undo** just reversed, possible until the user does something new.
_Avoid_: Repeat, reapply

**Sync activity**:
Work in flight for an **Account**, one **Calendar**, or the **Time tracker**'s Time entries, shown in the week view as a small indicator and, for Calendars, as an approximate count. Account-level work such as discovery has no Calendar of its own. It is live state only: not a **Pending change**, which waits for the server, and not a sync outcome.
_Avoid_: Sync status, loading, sync edge

**Estimated progress**:
The approximate share of the active sync work finished, counted in **Calendar** units: completed eligible Calendars out of the known planned ones. Equal-weight and approximate, never an ETA; a Calendar in progress is not counted as complete.
_Avoid_: Percentage, ETA, time remaining

**Spelling suggestion**:
A proposed replacement for a flagged span in an editable **Event** or **Time entry** field, applied only when the user accepts it.
_Avoid_: Correction, autocorrect

**Known words**:
Words the user has declared real, imported from a chosen key in a HOCON `.conf` file or accepted with Ignore, that spell checking never flags.
_Avoid_: Personal dictionary, whitelist, allowlist, custom dictionary

**Conflict**:
A Pending change that can't be applied to the server's current version and waits for the user to decide.
_Avoid_: Sync error, collision

**Reminder**:
An alert the user asked to receive at a set time relative to an Occurrence's start: before it, or for an All-day Occurrence also at a clock time on its first day.
_Avoid_: Alarm, notification

**Reminder sound**:
Whether a Reminder notification asks the desktop to play a sound: a local preference of this installation, shown as the switch in Preferences (under Settings). The notification server owns playback and theming; muting only omits the request.
_Avoid_: Alarm sound, notification sound

**Meeting**:
An Event with an organizer and attendees, whoever organizes it. Only its organizer may change it.
_Avoid_: Appointment, group event

**Invitation**:
A Meeting organized by someone else in which the user is an attendee and owes a reply. In a Meeting the user organizes, what the server sends each attendee is that attendee's Invitation. An Invitation whose organizer changed its time, place or repeat is **changed** until the user dismisses that.
_Avoid_: Invite, meeting request

**Learned contact**:
A person tca suggests as an attendee: an email address, with a name if one is known, learned from one **Calendar**'s Events and the attendees the user adds. The same address in two Calendars is two learned contacts. A Calendar never learns its own **Account**'s addresses, and removes them if they were learned before, along with an edit showing a contact with one. One the user edited in Settings is **edited** and no longer learned about; one they deleted comes back only when they invite that address again. Purely local, never written to the server.
_Avoid_: Learned address, address book entry

**Reply**:
The user's answer to an Invitation: accepted, tentative or declined.
_Avoid_: RSVP, response, participation status

**Reply state**:
Whether the most recent Reply is still pending, was recorded by the server as sent, or failed and can be retried, or discarded while it still waits as a Conflict. Sent means the server accepted the Reply and stored the new PARTSTAT; a server-reported delivery failure overrides it to failed, or to undelivered once the Event is over, when there is nothing left to repair.
_Avoid_: Delivery state, acknowledgement

**Time tracker**:
The connected Clockodo login whose tracked work tca shows; there is at most one.
_Avoid_: Clockodo account, integration

**Time entry**:
A span of work recorded in the Time tracker, shown next to Events but never one of them.
_Avoid_: Clock entry, tracked event, booking

**Covered Time entry**:
A **Time entry** lying fully inside a span being saved in the Track dialog and strictly shorter than it, so saving offers to delete it after the covering write lands (#616). An equal span is a duplicate, not covered; a partial overlap is never covered.
_Avoid_: Overlapping entry, eaten-up entry

**Absence**:
A period of time off requested for the connected login in the Time tracker (e.g. vacation or sick leave), whether approved or still pending approval; a declined or rejected request is not an Absence. An Absence can cover whole days, half of a single day, or — for overtime reduction — a number of hours. Only an Absence covering whole days blocks a **Time entry**: the Time tracker doesn't say which half a half day takes off. A day with an Absence has no **Coffee break**.
_Avoid_: Holiday, day off

**Nonbusiness day**:
A date the Time tracker's own calendar marks as non-working for the connected login (e.g. a public holiday or company day off), with its name and whether it is a half day. It takes the date, or half of it, off the **Target hours**, but is never an **Absence**, never booked and never blocks a **Time entry**.
_Avoid_: Holiday, day off, Absence

**Target hours**:
The hours the connected login is expected to work in a period, from Clockodo's target-hour settings: hours per weekday, or a monthly target spread over the month's workdays. A **Nonbusiness day** or an approved **Absence** takes its date off them, or half of it for a half day; days off on one date add up to at most the whole date. Home office, work out of office and overtime reduction take nothing off. Never edited in tca.
_Avoid_: Planned time, quota, working hours

**Customer**:
One Clockodo customer, identified by its stable id, to which a **Time entry** belongs. New bookings use the active customers in the Time tracker's picker lists, scoped to what the connected login may book; a customer's service assignment narrows the **Services** a booking for it may use. Its color identifies its Time entries in the lane, including historical entries after it becomes inactive.
_Avoid_: Client

**Hidden Customer**:
A Customer the user has hidden locally from new booking choices for the connected Time tracker login. Its booking defaults and historical Time entries remain; existing entries can still be edited.
_Avoid_: Disabled Customer, Inactive Customer

**Customer booking preference**:
A local default Project and/or Service, and optional Hidden Customer state, for one Customer and Time tracker login. It affects new choices only and is never sent to Clockodo.
_Avoid_: Tracking mapping

**Project**:
One of the active, still-open projects in the Time tracker's picker lists for a **Customer**, likewise scoped to the connected login; a **Subproject** is such a project-level entry under one Project. A project's (or subproject's) service assignment overrides the Customer's outright when it names any.
_Avoid_: Job

**Service**:
One of the active services in the Time tracker's picker lists the connected login may book, that a **Time entry** is booked against — or, when exactly one is available for the chosen Customer, Project and Subproject, the one preselected for the booking. Lump-sum entries are not Services.
_Avoid_: Category, activity

**Trackable**:
An entry tca may book into a Time entry; each kind of entry answers for itself. A calendar entry (an Occurrence) is Trackable when its Event is public: the privacy gate on the Track action, not a claim about Time entries or planned time.
_Avoid_: Tracked, bookable

**Tracking mapping**:
The customer, project, service and billable choice remembered for a Leading Category under one Time tracker login, so tracking any Event in that Category books the same way.
_Avoid_: Assignment, rule, template

**Coffee break**:
A 15-minute **Time entry** in the fixed 10:00–10:15 slot on a weekday (Mon–Fri) the user has enabled for it. tca prompts for it but never books it unasked; the Customer, Project, Service, billable choice and description remembered from the first booking — or a later edit — are reused. An overlapping **Time entry** is split around it; a day with an **Absence** has none.
_Avoid_: Break, coffee entry

**Diagnostic log**:
The redacted, shareable record of what tca did: structured records only, kept in one size-bounded rotating file. It never contains Event, Account, Calendar or Time tracker content, at any verbosity, so it can be attached to a report as is. A failure the user cannot act on carries a short **Diagnostic reference** into it.
_Avoid_: Debug log, trace, dump

**Settings**:
The dialog that configures tca, in two tabs: **Preferences**, and Accounts, which manages Accounts, Subscriptions, each Calendar's own settings and the Time tracker.
_Avoid_: Options, configuration

**Preferences**:
The tab of **Settings** for what belongs to this installation rather than to an Account, Subscription or Calendar: the interface's language, **Category colours**, the spell checker's **Known words** and the **Reminder sound**. Stored locally, never synced.
_Avoid_: General settings
