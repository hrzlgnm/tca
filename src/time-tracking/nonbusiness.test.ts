// Copyright 2026 hrzlgnm
// SPDX-License-Identifier: MIT

import { expect, test } from 'vitest'
import { aNonbusinessDay } from '../testing/fake-core'
import { nonbusinessMarks } from './nonbusiness'

const week = ['2026-12-23', '2026-12-24', '2026-12-25']

test('each shown Nonbusiness day gets one mark on its column', () => {
  expect(
    nonbusinessMarks(
      [
        aNonbusinessDay({ date: '2026-12-25', name: 'Christmas Day' }),
        aNonbusinessDay({ date: '2026-12-26', name: 'Boxing Day' }),
      ],
      week,
    ),
  ).toEqual([{ day: 2, name: 'Christmas Day', halfDay: false }])
})

test('days sharing a date share a mark, a half day only when all of them are', () => {
  const eve = aNonbusinessDay({ date: '2026-12-24', name: 'Christmas Eve', halfDay: true })
  const also = (halfDay: boolean) =>
    aNonbusinessDay({ date: '2026-12-24', name: 'Company day', halfDay })
  expect(nonbusinessMarks([eve, also(true)], week)).toEqual([
    { day: 1, name: 'Christmas Eve · Company day', halfDay: true },
  ])
  expect(nonbusinessMarks([eve, also(false)], week)).toEqual([
    { day: 1, name: 'Christmas Eve · Company day', halfDay: false },
  ])
})
