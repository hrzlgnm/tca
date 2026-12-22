// Copyright 2026 hrzlgnm
// SPDX-License-Identifier: MIT

import { expect, test } from 'vitest'
import { parseAttendee, sameAddress } from './attendees'

test('addresses match as the core matches them: by ASCII case only', () => {
  expect(sameAddress('Ann@Example.com', 'ann@example.COM')).toBe(true)
  // The Kelvin sign lower-cases to a plain k, but is another address.
  expect(sameAddress('\u212A@example.com', 'k@example.com')).toBe(false)
})

test.each([
  ['Ann Lee <ann@example.com>', 'Ann Lee'],
  ['"Lee, Ann" <ann@example.com>', 'Lee, Ann'],
  [String.raw`"Ann \"Al\" Lee" <ann@example.com>`, 'Ann "Al" Lee'],
  [String.raw`"Ann \\ Lee" <ann@example.com>`, String.raw`Ann \ Lee`],
  // Without the quotes a backslash is just a character.
  [String.raw`Ann \ Lee <ann@example.com>`, String.raw`Ann \ Lee`],
])('reads the name in %s', (typed, name) => {
  expect(parseAttendee(typed)).toEqual({ address: 'ann@example.com', name, role: 'required' })
})
