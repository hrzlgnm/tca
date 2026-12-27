// Copyright 2026 hrzlgnm
// SPDX-License-Identifier: MIT

import { expect, test } from 'vitest'
import pending from '../../core/src/pending.rs?raw'
import { conflictText } from './explain'

test('every Conflict reason of the core has its own words', () => {
  const reasons = [...pending.matchAll(/pub const \w+: &str = "([a-z-]+)"/g)].map(([, one]) => one)
  expect(reasons).toContain('event-gone')
  const general = conflictText('edit-no-longer-applies')
  // A Reply's failures and a reverted Calendar show elsewhere, never as a
  // Conflict here; an edit that no longer applies is what the general text says.
  const elsewhere = /^reply-|^attendee-gone$|^read-only-calendar$|^edit-no-longer-applies$/
  const missing = reasons.filter(
    (reason) => !elsewhere.test(reason) && conflictText(reason) === general,
  )
  expect(missing).toEqual([])
})

test('read-only reasons cover every Calendar and Invitation state', async () => {
  const { readOnlyReason } = await import('./explain')
  const { anOccurrence } = await import('../testing/fake-core')
  const occurrence = anOccurrence()
  expect(readOnlyReason(occurrence, true)).toContain('gone')
  expect(readOnlyReason(anOccurrence({ calendarDisabled: true }), false)).toContain('disabled')
  expect(readOnlyReason(anOccurrence({ calendarReadOnly: true }), false)).toContain('read-only')
  expect(readOnlyReason(anOccurrence({ unscheduled: true }), false)).toContain('send Invitations')
  expect(readOnlyReason(anOccurrence({ isInvitation: true, cancelled: true }), false)).toContain(
    'cancelled',
  )
  expect(readOnlyReason(anOccurrence({ isInvitation: true }), false)).toContain('Reply')
  expect(readOnlyReason(anOccurrence(), false)).toContain('organizer')
  expect(conflictText('rejected-503')).toContain('503')
  expect(conflictText('something-unknown')).toContain("doesn't fit")
})
