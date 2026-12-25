// Copyright 2026 hrzlgnm
// SPDX-License-Identifier: MIT

import { expect, test } from 'vitest'
import type { UndoAction } from '../contract'
import { outcomeText } from './undo-text'

const action: UndoAction = { id: 1, kind: 'bookEntry', title: 'Standup', reversible: true }

test('a Time entry Undo says what Clockodo did', () => {
  expect(outcomeText('undo', { outcome: 'done', action, notifies: false }).message).toBe(
    'Undid book Time entry “Standup”',
  )
  expect(outcomeText('undo', { outcome: 'refused', action, reason: 'billed' }).message).toBe(
    "Can't undo book Time entry “Standup”: the Time entry is billed already.",
  )
  expect(
    outcomeText('undo', { outcome: 'failed', action, obstacle: { why: 'trackerUnreachable' } }),
  ).toEqual({ message: "Couldn't undo: Clockodo can't be reached.", refused: true })
  expect(
    outcomeText('redo', { outcome: 'failed', action, obstacle: { why: 'unconfirmed' } }).message,
  ).toContain("Couldn't confirm the Redo with Clockodo.")
})

test('a partly done Undo of a covering save counts its Time entries', () => {
  const partly = { outcome: 'partly', action, turned: 2, kept: 0, waiting: 1 } as const
  expect(outcomeText('undo', { ...partly, reason: null, notifies: false }).message).toBe(
    'Undid 2 of 3 Time entry changes. 1 could not be reached: undo again to retry.',
  )
})

test('a Time entry with nothing to book it on is told as that', () => {
  const partly = { outcome: 'partly', action, turned: 1, kept: 1, waiting: 0 } as const
  expect(
    outcomeText('undo', { ...partly, reason: 'unsupported', notifies: false }).message,
  ).toContain('1 has no customer or no service to book it on.')
  const refused = { outcome: 'refused', reason: 'unsupported' } as const
  expect(outcomeText('undo', { ...refused, action }).message).toContain('no customer or no service')
  expect(
    outcomeText('undo', { ...refused, action: { ...action, reversible: false } }).message,
  ).toContain('never confirmed it')
})

test('a billed Time entry that stayed is named as the reason', () => {
  expect(
    outcomeText('undo', {
      outcome: 'partly',
      action,
      turned: 2,
      kept: 1,
      reason: 'billed',
      waiting: 0,
      notifies: false,
    }).message,
  ).toBe('Undid 2 of 3 Time entry changes. 1 is billed already and was left as it is.')
})
