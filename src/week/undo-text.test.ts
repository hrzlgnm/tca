// Copyright 2026 hrzlgnm
// SPDX-License-Identifier: MIT

import { expect, test } from 'vitest'
import type { UndoAction } from '../contract'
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

test('every Undo refusal, obstacle and partial outcome is worded', () => {
  const event: UndoAction = { id: 2, kind: 'create', title: '', reversible: true }
  expect(offerText('undo', event)).not.toContain('“')
  expect(outcomeText('undo', { outcome: 'done', action: event, notifies: true }).message).toContain(
    'notified again',
  )
  for (const kind of ['reply', 'deleteInvitation', 'import', 'bookAbsence'] as const) {
    expect(
      outcomeText('undo', {
        outcome: 'refused',
        action: { ...event, kind },
        reason: 'unsupported',
      }).message,
    ).not.toBe('')
  }
  expect(
    outcomeText('undo', {
      outcome: 'refused',
      action: { ...event, kind: 'deleteEntry', reversible: true },
      reason: 'unsupported',
    }).message,
  ).toContain('no customer')
  expect(
    outcomeText('undo', {
      outcome: 'failed',
      action: event,
      obstacle: { why: 'calendarDisabled', name: 'Work' },
    }).message,
  ).toContain('Work')
  expect(
    outcomeText('undo', { outcome: 'failed', action: event, obstacle: { why: 'running' } }).message,
  ).toContain('still running')
  expect(outcomeText('undo', { outcome: 'stale' } as never).message).toBeTruthy()
  for (const reason of ['changed', 'gone', 'unsupported', 'billed'] as const) {
    expect(
      outcomeText('undo', {
        outcome: 'partly',
        action: event,
        turned: 0,
        kept: 1,
        reason,
        waiting: 0,
        notifies: false,
      }).message,
    ).not.toBe('')
  }
  expect(
    outcomeText('undo', {
      outcome: 'partly',
      action: { ...event, kind: 'import' },
      turned: 1,
      kept: 1,
      reason: 'changed',
      waiting: 1,
      notifies: true,
    }).message,
  ).toContain('1')
})
