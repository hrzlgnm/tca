// Copyright 2026 hrzlgnm
// SPDX-License-Identifier: MIT

import { expect, test } from 'vitest'
import type { InvitationChange, Moment } from '../contract'
import { partText, placeText, spanText } from './invitation-changes'

const timed = (instantUtc: string): Moment => ({
  local: '',
  zoneId: 'UTC',
  instantUtc,
})

test('a timed span shows its end day only when another day was reached', () => {
  expect(
    spanText({ start: timed('2026-12-14T10:00:00Z'), end: timed('2026-12-14T11:00:00Z') }, 'UTC'),
  ).toContain('14 Dec 2026')
  expect(
    spanText({ start: timed('2026-12-14T10:00:00Z'), end: timed('2026-12-15T11:00:00Z') }, 'UTC'),
  ).toContain('15 Dec 2026')
})

test('an all-day span is inclusive, from one day to many', () => {
  expect(spanText({ start: '2026-12-14', end: '2026-12-15' }, 'UTC')).toContain('14 Dec 2026')
  expect(spanText({ start: '2026-12-14', end: '2026-12-16' }, 'UTC')).toContain('15 Dec 2026')
})

test('part text names the Occurrence day, the Series, or nothing for an Event', () => {
  const change = (part: InvitationChange['part']): InvitationChange => ({
    part,
    recurrenceId: null,
    before: {
      start: timed('2026-12-14T10:00:00Z'),
      end: timed('2026-12-14T11:00:00Z'),
    },
    time: null,
    location: null,
    repeat: null,
  })
  expect(partText(change('event'), 'UTC')).toBe('')
  expect(partText(change('series'), 'UTC')).toContain('Series')
  expect(partText(change('occurrence'), 'UTC')).toContain('Occurrence of')
  expect(placeText(null)).toContain('no place')
  expect(placeText('Room 1')).toBe('Room 1')
})
