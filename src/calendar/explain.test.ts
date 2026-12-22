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
