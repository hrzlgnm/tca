// Copyright 2026 hrzlgnm
// SPDX-License-Identifier: MIT

// Why something about an Event is not possible or did not work, in words.

import type { OccurrenceView } from '../contract'
import { t } from '../i18n/i18n.svelte'

/** Why a read-only Occurrence can't change, without a closing full stop. */
export function readOnlyReason(occurrence: OccurrenceView, calendarGone: boolean): string {
  const m = t().calendar.readOnly
  if (calendarGone) return m.calendarGone
  if (occurrence.calendarDisabled) return m.calendarDisabled
  if (occurrence.calendarReadOnly) return m.calendarReadOnly
  if (occurrence.unscheduled) {
    return m.unscheduled
  }
  if (occurrence.isInvitation && occurrence.cancelled) return m.cancelled
  return occurrence.isInvitation ? m.invitation : m.organizerOnly
}

/** Why the server did not take a change: the reasons in core/src/pending.rs. */
export function conflictText(reason: string): string {
  const m = t().calendar.conflicts
  const status = /^rejected-(\d+)$/.exec(reason)?.[1]
  if (status) return m.rejected(status)
  switch (reason) {
    case 'scheduling-refused':
      return m.schedulingRefused
    case 'invitation-not-resent':
      return m.invitationNotResent
    case 'read-only':
      return m.readOnly
    case 'meeting-cannot-move':
      return m.meetingCannotMove
    case 'event-gone':
      return m.eventGone
    case 'occurrence-gone':
      return m.occurrenceGone
    case 'calendar-gone':
      return m.calendarGone
    case 'delete-races-edit':
      return m.deleteRacesEdit
    case 'undo-clash':
      return m.undoClash
    case 'move-target-taken':
      return m.moveTargetTaken
    case 'split-raced':
      return m.splitRaced
    case 'unreadable-copy':
      return m.unreadableCopy
    case 'unreadable-intent':
      return m.unreadableIntent
    default:
      return m.unfit
  }
}
