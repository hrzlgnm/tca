// Copyright 2026 hrzlgnm
// SPDX-License-Identifier: MIT

// How Undo and Redo are worded (#677): what they did, or why they could not.
import type { ActionKind, Refusal, UndoAction, UndoOutcome } from '../contract'

const VERBS: Record<ActionKind, string> = {
  create: 'create',
  edit: 'edit',
  delete: 'delete',
  move: 'move',
  import: 'import',
  reply: 'Reply to',
  deleteInvitation: 'delete Invitation',
}

/** An action by name, as the palette and every result say it. */
export const actionName = ({ kind, title }: UndoAction) =>
  title ? `${VERBS[kind]} “${title}”` : VERBS[kind]

const REASONS: Record<Exclude<Refusal, 'unsupported'>, string> = {
  changed: 'it was changed elsewhere since.',
  gone: 'the Event is gone.',
  alreadyBack: 'the Event is already back.',
  calendarGone: 'its Calendar is gone.',
  calendarReadOnly: 'its Calendar is read-only now.',
  neverReached: 'the change never reached the server.',
}

function unsupported(kind: ActionKind): string {
  switch (kind) {
    case 'reply':
      return 'the organizer may already have it. Reply again to change your answer.'
    case 'deleteInvitation':
      return 'the organizer may already know that you declined.'
    default:
      return "tca can't take this change back."
  }
}

/** For a press while the one before it has not finished. */
export const STILL_RUNNING = 'The last Undo or Redo is still running.'

/** What to tell the user about an Undo or Redo, and whether it is a refusal. */
export function outcomeText(
  verb: 'undo' | 'redo',
  outcome: UndoOutcome,
): { message: string; refused: boolean } {
  switch (outcome.outcome) {
    case 'done':
      return {
        message: `${verb === 'undo' ? 'Undid' : 'Redid'} ${actionName(outcome.action)}`,
        refused: false,
      }
    case 'partly': {
      const { turned, kept, waiting } = outcome
      const all = turned + kept + waiting
      const did = verb === 'undo' ? 'Removed' : 'Brought back'
      const rest = [
        kept &&
          `${kept} ${kept === 1 ? 'was' : 'were'} changed since and ${kept === 1 ? 'was' : 'were'} kept.`,
        waiting && `${waiting} can't be reached now: ${verb} again to retry.`,
      ].filter(Boolean)
      return {
        message: `${did} ${turned} of ${all} imported Events. ${rest.join(' ')}`,
        refused: turned === 0,
      }
    }
    case 'refused': {
      const why =
        outcome.reason === 'unsupported'
          ? unsupported(outcome.action.kind)
          : REASONS[outcome.reason]
      return { message: `Can't ${verb} ${actionName(outcome.action)}: ${why}`, refused: true }
    }
    case 'failed': {
      const { obstacle } = outcome
      const why =
        obstacle.why === 'calendarDisabled'
          ? `the Calendar “${obstacle.name}” is disabled. Enable it and try again.`
          : 'the change is only half sent. Try again after the next sync.'
      return { message: `Couldn't ${verb}: ${why}`, refused: true }
    }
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
