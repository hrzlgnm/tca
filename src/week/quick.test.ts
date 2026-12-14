// Copyright 2026 hrzlgnm
// SPDX-License-Identifier: MIT

import { expect, test } from 'vitest'
import { parseQuick } from './quick'

const calendars = [
  { id: 1, accountId: 1, name: 'Work' },
  { id: 2, accountId: 1, name: 'Personal' },
]
// A Wednesday.
const today = '2026-12-16'

test('a description with a day, times, a place and a Calendar becomes a draft', () => {
  expect(parseQuick('Lunch with Ana fri 13-14 @Café Lotte #personal', today, calendars)).toEqual({
    title: 'Lunch with Ana',
    start: '2026-12-18T13:00',
    end: '2026-12-18T14:00',
    location: 'Café Lotte',
    calendarId: 2,
  })
})

test('times read as 24-hour, with minutes, am/pm, "to" or a length', () => {
  const draft = (text: string) => {
    const found = parseQuick(text, today, calendars)
    return found && [found.start, found.end]
  }
  expect(draft('Call 9:30-10:15')).toEqual(['2026-12-16T09:30', '2026-12-16T10:15'])
  expect(draft('Call 1pm to 2:30pm')).toEqual(['2026-12-16T13:00', '2026-12-16T14:30'])
  expect(draft('Call tomorrow at 9 for 30m')).toEqual(['2026-12-17T09:00', '2026-12-17T09:30'])
  expect(draft('Call mon 16 for 2h')).toEqual(['2026-12-21T16:00', '2026-12-21T18:00'])
  // A day alone starts at 9 for an hour; a weekday is today or the next.
  expect(draft('Call wednesday')).toEqual(['2026-12-16T09:00', '2026-12-16T10:00'])
  // Past midnight runs into the next day.
  expect(draft('Party sat 22-1')).toEqual(['2026-12-19T22:00', '2026-12-20T01:00'])
})

test('a Calendar is matched by the start of its name, else none is chosen', () => {
  expect(parseQuick('Review 10-11 #wo', today, calendars)?.calendarId).toBe(1)
  expect(parseQuick('Review 10-11 #gym', today, calendars)).toMatchObject({
    title: 'Review #gym',
    calendarId: null,
  })
})

test('text without a day or time, or without a title, is no Event', () => {
  expect(parseQuick('next week', today, calendars)).toBeNull()
  expect(parseQuick('today', today, calendars)).toBeNull()
  expect(parseQuick('fri 13-14', today, calendars)).toBeNull()
  expect(parseQuick('Lunch 25-26', today, calendars)).toBeNull()
})

test('an end without am/pm takes the half of the day that follows the start', () => {
  const at = (text: string) => {
    const found = parseQuick(text, today, calendars)
    return found && [found.start, found.end]
  }
  expect(at('Lunch fri 1pm-2')).toEqual(['2026-12-18T13:00', '2026-12-18T14:00'])
  expect(at('Talk fri 11am-1')).toEqual(['2026-12-18T11:00', '2026-12-18T13:00'])
  expect(at('Review fri 9-17')).toEqual(['2026-12-18T09:00', '2026-12-18T17:00'])
})
