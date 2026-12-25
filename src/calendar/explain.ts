// Copyright 2026 hrzlgnm
// SPDX-License-Identifier: MIT

// Why something about an Event is not possible or did not work, in words.

import type { OccurrenceView } from '../contract'

/** Why a read-only Occurrence can't change, without a closing full stop. */
export function readOnlyReason(occurrence: OccurrenceView, calendarGone: boolean): string {
  if (calendarGone) return 'Its Calendar is gone from the server'
  if (occurrence.calendarDisabled) return 'Its Calendar is disabled'
  if (occurrence.calendarReadOnly) return 'Its Calendar is read-only'
  if (occurrence.unscheduled) {
    return "This server can't send Invitations, so the attendees wouldn't hear of a change"
  }
  if (occurrence.isInvitation && occurrence.cancelled) return 'Its organizer cancelled it'
  return occurrence.isInvitation ? 'Only a Reply can change it' : 'Only its organizer can change it'
}

/** Why the server did not take a change: the reasons in core/src/pending.rs. */
export function conflictText(reason: string): string {
  const status = /^rejected-(\d+)$/.exec(reason)?.[1]
  if (status) return `The server rejected your change (${status}).`
  switch (reason) {
    case 'scheduling-refused':
      return 'The server refused to schedule this Meeting, so nobody was told. Your change is kept here only.'
    case 'invitation-not-resent':
      return 'The server did not confirm that it sent the Invitation again.'
    case 'read-only':
      return 'The Event, or the Calendar it was to move to, is not yours to change, so your change was not sent.'
    case 'meeting-cannot-move':
      return "It has attendees by now, so it can't move to another Calendar: they would be told it is cancelled."
    case 'event-gone':
      return 'The Event is gone from the server, so your change was not sent.'
    case 'occurrence-gone':
      return 'That Occurrence is gone from the server, so your change was not sent.'
    case 'calendar-gone':
      return 'Its Calendar is gone from the server, so your change was not sent.'
    case 'delete-races-edit':
      return 'The Event changed on the server since you deleted or moved it, so it was not removed there.'
    case 'undo-clash':
      return 'The Event changed on the server since, so your Undo was not sent.'
    case 'move-target-taken':
      return 'Another Event already stands where this one was to move.'
    case 'split-raced':
      return 'The Series kept changing on the server while it was being split, so it was not split.'
    case 'unreadable-copy':
      return "tca can't read the version on the server, so your change was not sent."
    case 'unreadable-intent':
      return "tca can't read the change it had stored, so it was not sent."
    default:
      return "Your change doesn't fit the version on the server, so it was not sent."
  }
}
