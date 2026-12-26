// Copyright 2026 hrzlgnm
// SPDX-License-Identifier: MIT

// How Undo and Redo are worded (#677): what they did, or why they could not.
import type { ActionKind, Obstacle, Refusal, UndoAction, UndoOutcome } from '../contract'
import { t } from '../i18n/i18n.svelte'

/** An action by name, as the palette and every result say it. */
const actionName = ({ kind, title }: UndoAction) => {
  const { actions, named } = t().week.undo
  return title ? named(actions[kind], title) : actions[kind]
}

/** The palette's command for it. */
export const offerText = (verb: 'undo' | 'redo', action: UndoAction) =>
  t().week.undo.offer[verb](actionName(action))

const isEntry = (kind: ActionKind) =>
  kind === 'bookEntry' || kind === 'editEntry' || kind === 'deleteEntry'

function unsupported({ kind, reversible }: UndoAction): string {
  const m = t().week.undo.unsupported
  switch (kind) {
    case 'reply':
    case 'deleteInvitation':
    case 'import':
    case 'bookAbsence':
      return m[kind]
    case 'bookEntry':
    case 'editEntry':
    case 'deleteEntry':
      return reversible ? m.entryIncomplete : m.entryUnconfirmed
    default:
      return m.other
  }
}

function leftOver(kept: number, kind: ActionKind, reason: Refusal | null | undefined): string {
  const m = t().week.undo.left
  switch (reason) {
    case 'changed':
    case 'gone':
    case 'billed':
      return m[reason](kept)
    case 'unsupported':
      return isEntry(kind) ? m.entryIncomplete(kept) : m.othersMeeting(kept)
    default:
      return m.other(kept)
  }
}

function blocked(verb: 'undo' | 'redo', obstacle: Obstacle): string {
  const m = t().week.undo
  switch (obstacle.why) {
    case 'calendarDisabled':
      return m.failed[verb](m.obstacles.calendarDisabled(obstacle.name))
    // For a press while the one before it has not finished.
    case 'running':
      return m.running
    case 'unconfirmed':
      return m.unconfirmed[verb]
    default:
      return m.failed[verb](m.obstacles[obstacle.why])
  }
}

/** What to tell the user about an Undo or Redo, and whether it is a refusal. */
export function outcomeText(
  verb: 'undo' | 'redo',
  outcome: UndoOutcome,
): { message: string; refused: boolean } {
  const m = t().week.undo
  switch (outcome.outcome) {
    case 'done': {
      const done = m.done[verb](actionName(outcome.action))
      return { message: outcome.notifies ? `${done}. ${m.notifies}` : done, refused: false }
    }
    case 'partly': {
      const { turned, kept, reason, waiting, notifies } = outcome
      const { kind } = outcome.action
      return {
        message: [
          m.partly[kind === 'import' ? 'events' : 'entries'][verb](turned, turned + kept + waiting),
          kept && leftOver(kept, kind, reason),
          waiting && m.waiting[verb](waiting),
          notifies && m.notifies,
        ]
          .filter(Boolean)
          .join(' '),
        refused: turned === 0,
      }
    }
    case 'refused': {
      const why =
        outcome.reason === 'unsupported' ? unsupported(outcome.action) : m.reasons[outcome.reason]
      return { message: m.refused[verb](actionName(outcome.action), why), refused: true }
    }
    case 'failed':
      return { message: blocked(verb, outcome.obstacle), refused: true }
    case 'stale':
      return { message: m.stale[verb], refused: true }
  }
}
