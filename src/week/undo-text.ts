// Copyright 2026 hrzlgnm
// SPDX-License-Identifier: MIT

// How Undo is worded (#677): what it reversed, or why it could not.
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
export const STILL_RUNNING = 'The last Undo is still running.'

/** What to tell the user about an Undo, and whether it is a refusal. */
export function outcomeText(outcome: UndoOutcome): { message: string; refused: boolean } {
  switch (outcome.outcome) {
    case 'done':
      return { message: `Undid ${actionName(outcome.action)}`, refused: false }
    case 'refused': {
      const why =
        outcome.reason === 'unsupported'
          ? unsupported(outcome.action.kind)
          : REASONS[outcome.reason]
      return { message: `Can't undo ${actionName(outcome.action)}: ${why}`, refused: true }
    }
    case 'failed': {
      const { obstacle } = outcome
      const why =
        obstacle.why === 'calendarDisabled'
          ? `the Calendar “${obstacle.name}” is disabled. Enable it and try again.`
          : 'the change is only half sent. Try again after the next sync.'
      return { message: `Couldn't undo: ${why}`, refused: true }
    }
    case 'stale':
      return {
        message: 'Nothing was undone: there is a newer action. Undo that one first.',
        refused: true,
      }
  }
}
