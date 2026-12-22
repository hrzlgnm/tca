# Meetings use server-side scheduling, and ownership decides who may change them

tca writes the user's own iCalendar copy of a meeting (an Event with an organizer and attendees) and lets the CalDAV server deliver the REQUEST, REPLY and CANCEL messages (RFC 6638 implicit scheduling). It never composes iTIP or sends mail itself.

- **Ownership decides editability, not the presence of attendees.** The user may change a meeting they organize. Another organizer's meeting stays read-only, except for a Reply, Reminders, and deleting an Invitation whole.
- **Identity comes from the Account.** The user is any address in the principal's `calendar-user-address-set`, in server order with the first as primary; the Account's email address is the fallback. With no known address, no meeting counts as the user's: tca refuses instead of guessing.
- **Every component counts.** A meeting in which any component names another organizer is not the user's to change. An Event without attendees is no meeting, whoever its ORGANIZER line names.
- **Replay checks again.** Ownership is read from the fresh server copy before each write, so an edit queued on a meeting that has since become another organizer's turns into a Conflict. One write is exempt: when a Split has already shortened such a meeting, its saved second half is still created, because that is a new Event of the user's own.
