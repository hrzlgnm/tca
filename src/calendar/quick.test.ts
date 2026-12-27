// Copyright 2026 hrzlgnm
// SPDX-License-Identifier: MIT

import { expect, test } from 'vitest'
import { parseQuick } from './quick'

const calendars = [
  {
    id: 1,
    accountId: 1,
    name: 'Work',
    serverName: 'Work',
    displayNameOverride: null,
    defaultReminder: null,
    calendarReminderTimed: null,
    calendarReminderAllDay: null,
    sourceRemindersSilenced: false,
    disabled: false,
    gone: false,
    readOnly: false,
    schedules: true,
    color: '#6e56cf',
    hidden: false,
    isDefault: false,
  },
  {
    id: 2,
    accountId: 1,
    name: 'Personal',
    serverName: 'Personal',
    displayNameOverride: null,
    defaultReminder: null,
    calendarReminderTimed: null,
    calendarReminderAllDay: null,
    sourceRemindersSilenced: false,
    disabled: false,
    gone: false,
    readOnly: false,
    schedules: true,
    color: '#0b8fd6',
    hidden: false,
    isDefault: false,
  },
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

test('only weekday names name a day, and a duration is no start time', () => {
  expect(parseQuick('Sunset walk', today, calendars)).toBeNull()
  expect(parseQuick('Monitor server 13-14', today, calendars)?.title).toBe('Monitor server')
  expect(parseQuick('Run sun 8', today, calendars)?.start.slice(11)).toBe('08:00')
  const call = parseQuick('Call tomorrow for 2 hours', today, calendars)
  expect(call && [call.title, call.start, call.end]).toEqual([
    'Call',
    '2026-12-17T09:00',
    '2026-12-17T11:00',
  ])
  const standup = parseQuick('Standup tomorrow at 9 for 30m', today, calendars)
  expect(standup?.end).toBe('2026-12-17T09:30')
  expect(parseQuick('Call tomorrow at 9 for 10000000000h', today, calendars)).toBeNull()
})

test('a range that is no range makes no Event', () => {
  expect(parseQuick('Lunch 13 - 99', today, calendars)).toBeNull()
  expect(parseQuick('Lunch today 13-14', today, calendars)?.title).toBe('Lunch')
})

test('an "at" that names no time makes no Event', () => {
  expect(parseQuick('Lunch tomorrow at 25', today, calendars)).toBeNull()
  expect(parseQuick('Lunch tomorrow at 25 please', today, calendars)).toBeNull()
  expect(parseQuick('Lunch tomorrow at 25 Please', today, calendars)).toBeNull()
  expect(parseQuick('Gate 25 tomorrow', today, calendars)?.title).toBe('Gate 25')
  const dentist = parseQuick('Dentist at 25 Main St tomorrow', today, calendars)
  expect(dentist && [dentist.title, dentist.start]).toEqual([
    'Dentist at 25 Main St',
    '2026-12-17T09:00',
  ])
})

// 2026-12-16 is a Wednesday.
const german = (text: string) => {
  const draft = parseQuick(text, '2026-12-16', [])
  return draft && [draft.title, draft.start, draft.end]
}

test('German days and times read as English ones do', () => {
  expect(german('Zahnarzt morgen um 9')).toEqual([
    'Zahnarzt',
    '2026-12-17T09:00',
    '2026-12-17T10:00',
  ])
  expect(german('Standup heute von 9:15 bis 9:30 Uhr')).toEqual([
    'Standup',
    '2026-12-16T09:15',
    '2026-12-16T09:30',
  ])
  expect(german('Kino übermorgen um 20 Uhr')).toEqual([
    'Kino',
    '2026-12-18T20:00',
    '2026-12-18T21:00',
  ])
  expect(german('Planung am Montag 14 Uhr für 2 Stunden')).toEqual([
    'Planung',
    '2026-12-21T14:00',
    '2026-12-21T16:00',
  ])
  expect(german('Yoga Freitag 18 für 1,5 Std.')).toEqual([
    'Yoga',
    '2026-12-18T18:00',
    '2026-12-18T19:30',
  ])
  expect(german('Anruf 10 für 45 Minuten')?.[2]).toBe('2026-12-16T10:45')
})

test.each([
  ['Montag', 'Mo', '2026-12-21'],
  ['Dienstag', 'Di', '2026-12-22'],
  ['Mittwoch', 'Mi', '2026-12-16'],
  ['Donnerstag', 'Do', '2026-12-17'],
  ['Freitag', 'Fr', '2026-12-18'],
  ['Samstag', 'Sa', '2026-12-19'],
  ['Sonntag', 'So', '2026-12-20'],
])('%s and %s name the next such day', (long, short, day) => {
  for (const text of [
    `Essen ${long} 13-14`,
    `Essen ${short} 13-14`,
    `Essen ${short}. 13-14`,
    `Essen am ${short} um 13 Uhr`,
  ]) {
    expect(german(text), text).toEqual(['Essen', `${day}T13:00`, `${day}T14:00`])
  }
})

test('German and English mix', () => {
  expect(german('Lunch with Ana Freitag at 1pm for 30 min')).toEqual([
    'Lunch with Ana',
    '2026-12-18T13:00',
    '2026-12-18T13:30',
  ])
  expect(german('Review tomorrow von 9 to 10')?.[1]).toBe('2026-12-17T09:00')
})

test('English words that look like short German days stay in the title', () => {
  expect(german('Do laundry 13:00')?.[0]).toBe('Do laundry')
  expect(german('Things to do 13:00')?.[0]).toBe('Things to do')
  expect(german('So long party today 18')?.[0]).toBe('So long party')
  expect(german('Meeting 9 am monday')?.slice(0, 2)).toEqual(['Meeting', '2026-12-21T09:00'])
  expect(german('Meeting 12 am monday')?.[1]).toBe('2026-12-21T00:00')
})

test.each([
  ['Meet at 10 am so we can talk', 'Meet so we can talk', '2026-12-16T10:00'],
  ['Laundry 9 am do whites', 'Laundry do whites', '2026-12-16T09:00'],
  ['9 am Do laundry', 'Do laundry', '2026-12-16T09:00'],
  ['Do 10 pushups at 8:00 today', null, '2026-12-16'],
  ['I am so excited at 13:00', 'I am so excited', '2026-12-16T13:00'],
  ['What should I do 14:00', 'What should I do', '2026-12-16T14:00'],
])('%s names no German day', (text, title, start) => {
  const draft = parseQuick(text, '2026-12-16', [])
  if (title) expect(draft?.title).toBe(title)
  expect(draft?.start.startsWith(start)).toBe(true)
})

test('a German time that is none makes no Event', () => {
  expect(german('Essen heute um 25')).toBeNull()
})

test('a short German day after am needs no time beside it', () => {
  expect(german('Treffen am Do mit Ana um 9')).toEqual([
    'Treffen mit Ana',
    '2026-12-17T09:00',
    '2026-12-17T10:00',
  ])
  expect(german('Kirche am So')?.[1]).toBe('2026-12-20T09:00')
})

test.each([
  ['Call 12 am Mittwoch', 'Call', '2026-12-16T00:00', '2026-12-16T01:00'],
  ['Call 12 am Mi', 'Call', '2026-12-16T00:00', '2026-12-16T01:00'],
  ['Call 12 am Do', 'Call', '2026-12-17T00:00', '2026-12-17T01:00'],
  ['Call 9 am So für 2 Stunden', 'Call', '2026-12-20T09:00', '2026-12-20T11:00'],
  ['Call 9:30 am Freitag', 'Call', '2026-12-18T09:30', '2026-12-18T10:30'],
  // No hour of a 12-hour clock: the `am` is the day's.
  ['Essen 14 am Freitag', 'Essen', '2026-12-18T14:00', '2026-12-18T15:00'],
  ['Essen um 14 am Do', 'Essen', '2026-12-17T14:00', '2026-12-17T15:00'],
])('%s keeps the am that belongs to its time', (text, ...draft) => {
  expect(german(text)).toEqual(draft)
})

test('a day is cut out where it stands, not from an earlier word', () => {
  expect(german('Mittag Mi 13:00')?.[0]).toBe('Mittag')
  expect(german('Call Mila 12 am Mi')?.[0]).toBe('Call Mila')
})

test('am/pm hours outside 1 to 12 are refused', () => {
  expect(parseQuick('Lunch fri 13pm-14pm', today, calendars)).toBeNull()
  expect(parseQuick('Lunch fri 0am-1am', today, calendars)).toBeNull()
})
