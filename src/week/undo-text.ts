// Copyright 2026 hrzlgnm
// SPDX-License-Identifier: MIT

// How Undo and Redo are worded (#677): what they did, or why they could not.
import type { ActionKind, Obstacle, Refusal, UndoAction, UndoOutcome } from '../contract'

const VERBS: Record<ActionKind, string> = {
  create: 'create',
  edit: 'edit',
  delete: 'delete',
  move: 'move',
  import: 'import',
  reply: 'Reply to',
  deleteInvitation: 'delete Invitation',
  bookEntry: 'book Time entry',
  editEntry: 'edit Time entry',
  deleteEntry: 'delete Time entry',
  bookAbsence: 'book Absence',
}

/** An action by name, as the palette and every result say it. */
export const actionName = ({ kind, title }: UndoAction) =>
  title ? `${VERBS[kind]} “${title}”` : VERBS[kind]

const REASONS: Record<Exclude<Refusal, 'unsupported'>, string> = {
  changed: 'it was changed elsewhere since.',
  gone: 'it is gone.',
  alreadyBack: 'the Event is already back.',
  calendarGone: 'its Calendar is gone.',
  calendarReadOnly: 'its Calendar is read-only now.',
  neverReached: 'the change never reached the server.',
  editLocked: "it is before Clockodo's edit lock.",
  absenceBlocks: 'there is an Absence on that day.',
  multiDay: 'the Time entry spans more than one day.',
  billed: 'the Time entry is billed already.',
  otherLogin: 'Clockodo is connected with another login now.',
  trackerRefused: 'Clockodo refused it.',
}

const isEntry = (kind: ActionKind) =>
  kind === 'bookEntry' || kind === 'editEntry' || kind === 'deleteEntry'

function unsupported({ kind, reversible }: UndoAction): string {
  switch (kind) {
    case 'reply':
      return 'the organizer may already have it. Reply again to change your answer.'
    case 'deleteInvitation':
      return 'the organizer may already know that you declined.'
    case 'import':
      return 'it brought in the Meeting of another organizer, who may already know.'
    case 'bookEntry':
    case 'editEntry':
    case 'deleteEntry':
      return reversible
        ? 'the Time entry has no customer or no service to book it on.'
        : 'Clockodo never confirmed it. Check your Time entries.'
    case 'bookAbsence':
      return 'change or delete the Absence in Clockodo.'
    default:
      return "tca can't take this change back."
  }
}

const NOTIFIES = ' Attendees may be notified again.'

function leftOver(kept: number, kind: ActionKind, reason: Refusal | null | undefined): string {
  const one = kept === 1
  switch (reason) {
    case 'changed':
      return `${kept} ${one ? 'was' : 'were'} changed since and ${one ? 'was' : 'were'} kept.`
    case 'gone':
      return `${kept} ${one ? 'was' : 'were'} already gone.`
    case 'billed':
      return `${kept} ${one ? 'is' : 'are'} billed already and ${one ? 'was' : 'were'} left as ${one ? 'it is' : 'they are'}.`
    case 'unsupported':
      if (isEntry(kind))
        return `${kept} ${one ? 'has' : 'have'} no customer or no service to book ${one ? 'it' : 'them'} on.`
      return `${kept} ${one ? "is another organizer's Meeting and was" : "are other organizers' Meetings and were"} kept.`
    default:
      return `${kept} ${one ? 'was' : 'were'} left as ${one ? 'it is' : 'they are'}.`
  }
}

/** For a press while the one before it has not finished. */
export const STILL_RUNNING = 'The last Undo or Redo is still running.'

function blocked(verb: 'undo' | 'redo', obstacle: Obstacle): string {
  const could = `Couldn't ${verb}: `
  switch (obstacle.why) {
    case 'calendarDisabled':
      return `${could}the Calendar “${obstacle.name}” is disabled. Enable it and try again.`
    case 'unsettled':
      return `${could}the change is only half sent. Try again after the next sync.`
    case 'running':
      return STILL_RUNNING
    case 'trackerUnreachable':
      return `${could}Clockodo can't be reached.`
    case 'trackerBusy':
      return `${could}Clockodo asked tca to slow down. Try again later.`
    case 'trackerNeedsLogin':
      return `${could}connect Clockodo again in Settings.`
    case 'unconfirmed':
      return `Couldn't confirm the ${verb === 'undo' ? 'Undo' : 'Redo'} with Clockodo. Try again: tca checks before it sends anything.`
  }
}

/** What a partly done Undo or Redo did, and how much of it. */
function partlyDone(verb: 'undo' | 'redo', kind: ActionKind, turned: number, all: number) {
  if (kind === 'import')
    return `${verb === 'undo' ? 'Removed' : 'Brought back'} ${turned} of ${all} imported Events.`
  return `${verb === 'undo' ? 'Undid' : 'Redid'} ${turned} of ${all} Time entry changes.`
}

/** What to tell the user about an Undo or Redo, and whether it is a refusal. */
export function outcomeText(
  verb: 'undo' | 'redo',
  outcome: UndoOutcome,
): { message: string; refused: boolean } {
  switch (outcome.outcome) {
    case 'done':
      return {
        message: `${verb === 'undo' ? 'Undid' : 'Redid'} ${actionName(outcome.action)}${outcome.notifies ? `.${NOTIFIES}` : ''}`,
        refused: false,
      }
    case 'partly': {
      const { turned, kept, reason, waiting, notifies } = outcome
      const all = turned + kept + waiting
      const rest = [
        kept && leftOver(kept, outcome.action.kind, reason),
        waiting && `${waiting} couldn't be changed yet: ${verb} again later.`,
      ].filter(Boolean)
      return {
        message: `${partlyDone(verb, outcome.action.kind, turned, all)} ${rest.join(' ')}${notifies ? NOTIFIES : ''}`,
        refused: turned === 0,
      }
    }
    case 'refused': {
      const why =
        outcome.reason === 'unsupported' ? unsupported(outcome.action) : REASONS[outcome.reason]
      return { message: `Can't ${verb} ${actionName(outcome.action)}: ${why}`, refused: true }
    }
    case 'failed':
      return { message: blocked(verb, outcome.obstacle), refused: true }
    case 'stale':
      return {
        message:
          verb === 'undo'
            ? 'Nothing was undone: there is a newer action. Undo that one first.'
            : 'Nothing was redone: there is a newer action.',
        refused: true,
      }
  }
}
