// Copyright 2026 hrzlgnm
// SPDX-License-Identifier: MIT

import { expect, test } from 'vitest'
import { calendarEntry } from './trackable'

test('a calendar entry is Trackable only when public', () => {
  expect(calendarEntry({ class: 'public' }).trackable()).toBe(true)
  expect(calendarEntry({ class: 'private' }).trackable()).toBe(false)
  expect(calendarEntry({ class: 'confidential' }).trackable()).toBe(false)
})
