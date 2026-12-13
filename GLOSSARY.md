# tca

A personal desktop calendar that keeps CalDAV calendars in sync and makes them pleasant to look at and edit.

## Language

**Account**:
One login on one CalDAV server; it owns one or more Calendars.
_Avoid_: Server, connection, profile

**Calendar**:
A named, colored collection of Events living under one Account.
_Avoid_: Collection, list

**Event**:
A single scheduled thing as stored on the server: either one-off or a Series.
_Avoid_: Appointment, entry, item

**Series**:
An Event that repeats according to a recurrence rule, together with its Overrides.
_Avoid_: Recurring event, rule

**Edit scope**:
The Occurrences an edit to a Series applies to: this one, this and following, or all.
_Avoid_: Range, edit mode

**Split**:
Cutting a Series in two at an Occurrence, so that Occurrence and the ones after it become a new, unrelated Series.
_Avoid_: Fork, detach

**Occurrence**:
One concrete instance of an Event in time; a one-off Event has exactly one.
_Avoid_: Instance, slot

**Override**:
An Occurrence of a Series whose details were changed individually.
_Avoid_: Exception, detached instance

**Reminder**:
An alert the user asked to receive at a set time before an Occurrence.
_Avoid_: Alarm, notification

**Invitation**:
An Event organized by someone else in which the user is an attendee and owes a reply.
_Avoid_: Invite, meeting request

**Reply**:
The user's answer to an Invitation: accepted, tentative or declined.
_Avoid_: RSVP, response, participation status
