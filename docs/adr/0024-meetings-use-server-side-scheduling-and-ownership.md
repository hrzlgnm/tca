# Meetings use server-side scheduling, and ownership decides who may change them

tca writes the user's own iCalendar copy of a meeting (an Event with an organizer and attendees) and lets the CalDAV server deliver the REQUEST, REPLY and CANCEL messages (RFC 6638 implicit scheduling). It never composes iTIP or sends mail itself.

- **Ownership decides editability, not the presence of attendees.** The user may change a meeting they organize. Another organizer's meeting stays read-only, except for a Reply, Reminders, and deleting an Invitation whole.
- **Identity comes from the Account.** The user is any address in the principal's `calendar-user-address-set`, in server order with the first as primary; the Account's email address is the fallback. With no known address, no meeting counts as the user's: tca refuses instead of guessing.
- **Every component counts.** A meeting in which any component names another organizer is not the user's to change. An Event without attendees is no meeting, whoever its ORGANIZER line names.
- **Replay checks again.** Ownership is read from the fresh server copy before each write, so an edit queued on a meeting that has since become another organizer's turns into a Conflict. One write is exempt: when a Split has already shortened such a meeting, its saved second half is still created, because that is a new Event of the user's own.
- **A Meeting stays in its Calendar.** Moving an Event is a PUT into the new Calendar and a DELETE from the old one, which a scheduling server may tell the attendees as a cancellation. So a Meeting can't move, nor can an Event move and gain attendees in one edit; an Event that becomes a Meeting while its Move waits turns that Move into a Conflict.
- **A refused meeting stays the user's to settle.** A 403 on a meeting the user organizes becomes a Conflict on that change alone; it does not count as the Calendar having lost write access, which would revert everything queued there.
- **Without scheduling, a meeting is read-only and says why.** Where the server offers no CalDAV scheduling, nobody would hear of a new Invitation, a change or a cancellation. So nobody can be invited there, and a meeting the user organizes can't be changed or deleted, only given Reminders.
- **A cancelled Invitation can't be answered.** `STATUS:CANCELLED` shows as cancelled; a Reply still waiting to be sent is dropped silently.
