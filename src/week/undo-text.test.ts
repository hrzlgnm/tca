// Copyright 2026 hrzlgnm
// SPDX-License-Identifier: MIT

import { expect, test } from 'vitest'
import type { Obstacle, UndoAction } from '../contract'
import { showLanguage } from '../i18n/i18n.svelte'
import { offerText, outcomeText } from './undo-text'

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
    "Undid 2 of 3 Time entry changes. 1 couldn't be changed yet: undo again later.",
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

test.each([
  ['reply', 'the organizer may already have it'],
  ['import', 'the Meeting of another organizer'],
  ['bookAbsence', 'change or delete the Absence in Clockodo'],
  ['move', "tca can't take this change back"],
] as const)('an Undo of a %s says why it is not possible', (kind, reason) => {
  const refused = {
    outcome: 'refused',
    action: { ...action, kind },
    reason: 'unsupported',
  } as const
  const { message, refused: isRefusal } = outcomeText('undo', refused)
  expect(message).toContain(reason)
  expect(isRefusal).toBe(true)
})

test('an Undo that has to wait says for what', () => {
  const failed = (obstacle: Obstacle) =>
    outcomeText('undo', { outcome: 'failed', action, obstacle }).message
  expect(failed({ why: 'calendarDisabled', name: 'Work' })).toBe(
    "Couldn't undo: the Calendar “Work” is disabled. Enable it and try again.",
  )
  expect(failed({ why: 'running' })).toBe('The last Undo or Redo is still running.')
})

test('a partly undone import names the Meetings it kept', () => {
  const imported: UndoAction = { id: 2, kind: 'import', title: '', reversible: true }
  const { message } = outcomeText('undo', {
    outcome: 'partly',
    action: imported,
    turned: 2,
    kept: 1,
    waiting: 0,
    reason: 'unsupported',
    notifies: false,
  })
  expect(message).toContain("1 is another organizer's Meeting and was kept.")
})

test('Undo and Redo are worded in German, titles as they are', () => {
  showLanguage({ preference: 'de', locale: 'de-DE' })
  expect(offerText('undo', action)).toBe('Rückgängig: Buchen des Zeiteintrags „Standup“')
  expect(outcomeText('redo', { outcome: 'done', action, notifies: true }).message).toBe(
    'Wiederholt: Buchen des Zeiteintrags „Standup“. Teilnehmende werden eventuell erneut benachrichtigt.',
  )
  expect(outcomeText('undo', { outcome: 'refused', action, reason: 'billed' }).message).toBe(
    'Rückgängig nicht möglich (Buchen des Zeiteintrags „Standup“): Der Zeiteintrag ist bereits abgerechnet.',
  )
  const partly = { outcome: 'partly', action, turned: 2, kept: 1, waiting: 0 } as const
  expect(outcomeText('undo', { ...partly, reason: 'gone', notifies: false }).message).toBe(
    '2 von 3 Änderungen an Zeiteinträgen rückgängig gemacht. 1 war bereits nicht mehr vorhanden.',
  )
})
