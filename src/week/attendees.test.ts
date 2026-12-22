// Copyright 2026 hrzlgnm
// SPDX-License-Identifier: MIT

import { expect, test } from 'vitest'
import { sameAddress } from './attendees'

test('addresses match as the core matches them: by ASCII case only', () => {
  expect(sameAddress('Ann@Example.com', 'ann@example.COM')).toBe(true)
  // The Kelvin sign lower-cases to a plain k, but is another address.
  expect(sameAddress('\u212A@example.com', 'k@example.com')).toBe(false)
})
