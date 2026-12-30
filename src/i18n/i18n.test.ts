// Copyright 2026 hrzlgnm
// SPDX-License-Identifier: MIT

import { afterEach, expect, test, vi } from 'vitest'
import { duration } from '../time-tracking/lane'
import { localeWeekRule } from '../shared/layout'
import { fakeCore, type FakeCore, type FakeOverrides } from '../testing/fake-core'
import { de, en } from './catalogs'
import {
  chooseLanguage,
  followLanguage,
  formatDay,
  formatList,
  formatNumber,
  languagePreference,
  locale,
  showLanguage,
  systemLocale,
  t,
} from './i18n.svelte'

let core: FakeCore | undefined
let stop: (() => void) | undefined
const serve = (overrides: FakeOverrides) => (core = fakeCore(overrides))

afterEach(async () => {
  stop?.()
  stop = undefined
  await new Promise((resolve) => setTimeout(resolve))
  core?.close()
  core = undefined
  vi.unstubAllGlobals()
})

const german = (tag = 'de-DE') => showLanguage({ preference: 'de', locale: tag })

/** Every message with its path. */
function messages(catalog: object, path = ''): [string, unknown][] {
  return Object.entries(catalog).flatMap(([key, value]) =>
    typeof value === 'object' && value !== null
      ? messages(value, `${path}${key}.`)
      : [[`${path}${key}`, value] as [string, unknown]],
  )
}

test('German has every message English has, and none is empty', () => {
  const german = new Map(messages(de))
  const english = messages(en)
  expect([...german.keys()].sort()).toEqual(english.map(([path]) => path).sort())
  for (const [path, message] of english) {
    expect(typeof german.get(path), path).toBe(typeof message)
    if (message !== '') expect(german.get(path), path).not.toBe('')
  }
})

const DAY = '2026-12-16'
const ON_DAY = [{ args: [DAY], shows: ['2026', '12', '16'] }]

/** What messages are given when plain text in every parameter doesn't fit, or
 * when they read differently without a value. */
const CALLS: Record<string, { args: unknown[]; shows: string[] }[]> = {
  'accounts.setup.added': [
    { args: ['me@example.org', ['Work', 'Home']], shows: ['me@example.org', 'Work', 'Home'] },
    { args: ['me@example.org', []], shows: ['me@example.org'] },
  ],
  'accounts.subscriptions.foundEvents': [
    { args: [3], shows: ['3'] },
    { args: [null], shows: [] },
  ],
  'calendar.repeat.unit': ['daily', 'weekly', 'monthly', 'yearly'].map((frequency) => ({
    args: [frequency, 2],
    shows: [],
  })),
  'calendar.repeat.summary.nthWeekday': [
    { args: [3, 'Friday'], shows: ['3', 'Friday'] },
    { args: [-2, 'Friday'], shows: ['2', 'Friday'] },
    { args: [-1, 'Friday'], shows: ['Friday'] },
  ],
  'calendar.repeat.summary.monthDay': [
    { args: [15], shows: ['15'] },
    { args: [-2], shows: ['2'] },
    { args: [-1], shows: [] },
  ],
  'calendar.repeat.summary.until': [
    { args: ['Friday', '18:00'], shows: ['Friday', '18:00'] },
    { args: ['Friday'], shows: ['Friday'] },
  ],
  'calendar.repeat.summary.zoneClock': [
    { args: ['Berlin'], shows: ['Berlin'] },
    { args: ['Central European Time'], shows: ['Central European Time'] },
  ],
  'common.internalFailure': [
    { args: ['a1'], shows: ['a1'] },
    { args: [], shows: [] },
  ],
  'common.numericDate': ON_DAY,
  'common.numericMonthDay': [{ args: [DAY], shows: ['12', '16'] }],
  'reminders.daysBeforeAt': [{ args: [2], shows: [] }],
  'spelling.checkWithAi': [
    { args: ['Notes'], shows: ['Notes'] },
    { args: [''], shows: [] },
  ],
  'spelling.checkingWithAi': [
    { args: ['Notes'], shows: ['Notes'] },
    { args: [''], shows: [] },
  ],
  'tracking.absences.clash': [
    { args: ['Friday', 0], shows: ['Friday'] },
    { args: ['Friday', 4], shows: ['Friday', '4'] },
  ],
  'tracking.duration': [
    { args: [2, 30], shows: ['2', '30'] },
    { args: [2, 0], shows: ['2'] },
    { args: [0, 0], shows: ['0'] },
  ],
  'tracking.entry.absencesLockedBefore': ON_DAY,
  'tracking.entry.coveredFailed': [
    { args: [true, 'no answer', 1, 2], shows: ['no answer', '1', '2'] },
    { args: [false, 'no answer', 0, 1], shows: ['no answer', '1'] },
  ],
  'tracking.entry.lockedBefore': ON_DAY,
  'tracking.entry.projectUnavailable': [
    { args: ['Website'], shows: ['Website'] },
    { args: [null], shows: [] },
  ],
  'tracking.entry.readOnly.locked': ON_DAY,
  'tracking.entry.serviceUnavailable': [
    { args: ['Design'], shows: ['Design'] },
    { args: [null], shows: [] },
  ],
  'week.lane.lockedDay': ON_DAY,
  'week.lane.lockedEntry': ON_DAY,
  'week.lane.lockedSuffix': ON_DAY,
  'week.palette.create': [
    { args: ['Standup', 'Friday', 'Work'], shows: ['Standup', 'Friday', 'Work'] },
    { args: ['Standup', 'Friday', null], shows: ['Standup', 'Friday'] },
  ],
  'week.sync.deleted': [{ args: [['Work', 'Home']], shows: ['Work', 'Home'] }],
}

type Message = (...args: unknown[]) => unknown

/** The messages that take parameters. */
const parameterized = (catalog: object) =>
  messages(catalog).filter((entry): entry is [string, Message] => typeof entry[1] === 'function')

/** The texts a message gives: most give one, some one per unit. */
const texts = (answer: unknown): unknown[] =>
  typeof answer === 'object' && answer !== null ? Object.values(answer) : [answer]

test.each([
  ['English', en],
  ['German', de],
])('every %s message with parameters shows what it was given', (_, catalog) => {
  const found = parameterized(catalog)
  expect(found.map(([path]) => path)).toEqual(expect.arrayContaining(Object.keys(CALLS)))
  for (const [path, message] of found) {
    const values = Array.from({ length: message.length }, (_, index) => `value ${index + 1}`)
    for (const { args, shows } of CALLS[path] ?? [{ args: values, shows: values }]) {
      const answers = texts(message(...args))
      expect(answers, path).not.toEqual([])
      for (const text of answers) {
        expect(text, path).toEqual(expect.stringMatching(/\S/))
        expect(text, path).not.toMatch(/undefined|null|NaN|\[object/)
        for (const value of shows) expect(text, path).toContain(value)
      }
    }
  }
})

test('plurals and parameters follow each language', () => {
  expect(en.accounts.calendarCount(1)).toBe('1 Calendar')
  expect(en.accounts.calendarCount(2)).toBe('2 Calendars')
  expect(de.reminders.days(1)).toBe('1 Tag')
  expect(de.reminders.days(0)).toBe('0 Tage')
  expect(de.preferences.knownWords.count(1)).toBe('1 bekanntes Wort.')
  expect(de.preferences.knownWords.count(3)).toBe('3 bekannte Wörter.')
  expect(de.week.sync.failed(1)).toBe('1 Kalender konnte nicht synchronisiert werden')
  expect(de.week.sync.failed(2)).toBe('2 Kalender konnten nicht synchronisiert werden')
  expect(de.common.internalFailure('a1')).toBe('In tca ist etwas schiefgelaufen (Ref. a1).')
})

test('dates, durations, numbers and the week rule follow the locale', () => {
  const day = { weekday: 'short', day: 'numeric', month: 'short' } as const
  expect(formatDay('2026-12-16', day)).toBe('Wed 16 Dec')
  expect(duration(9_000_000)).toBe('2h 30m')
  expect(formatNumber(1.5)).toBe('1.5')
  german()
  expect(formatDay('2026-12-16', day)).toBe('Mi., 16. Dez.')
  expect(duration(9_000_000)).toBe('2 h 30 min')
  expect(duration(0)).toBe('0 min')
  expect(formatNumber(1.5)).toBe('1,5')
  expect(localeWeekRule()).toEqual({ firstDay: 1, weekend: [6, 7] })
  showLanguage({ preference: 'system', locale: 'en-US' })
  expect(formatDay('2026-12-16', day)).toBe('Wed, Dec 16')
  expect(localeWeekRule().firstDay).toBe(7)
})

test('regional locales keep their region, unsupported ones fall back to English', () => {
  german('de-AT')
  expect(t()).toBe(de)
  expect(locale()).toBe('de-AT')
  expect(document.documentElement.lang).toBe('de')
  showLanguage({ preference: 'system', locale: 'fr-FR' })
  expect(t()).toBe(en)
  expect(locale()).toBe('en-GB')
  expect(document.documentElement.lang).toBe('en')
  expect(systemLocale(['fr-FR', 'de-CH', 'en-US'])).toBe('de-CH')
  expect(systemLocale(['fr-FR'])).toBe('en-GB')
})

test('the shell’s language is active once followed, and its changes are taken up', async () => {
  serve({ get_language: { preference: 'system', locale: 'de-AT' } })
  stop = await followLanguage()
  expect(locale()).toBe('de-AT')
  await core!.emit('languageChanged', { preference: 'en', locale: 'en-GB' })
  expect(languagePreference()).toBe('en')
  expect(t()).toBe(en)
})

test('a change announced during the first read wins over its answer', async () => {
  serve({
    get_language: async () => {
      await core!.emit('languageChanged', { preference: 'de', locale: 'de-DE' })
      return { preference: 'system', locale: 'en-GB' }
    },
  })
  stop = await followLanguage()
  expect(t()).toBe(de)
})

test('without an answer the webview’s own languages decide', async () => {
  vi.stubGlobal('navigator', { languages: ['fr-FR', 'de-DE'] })
  serve({
    get_language: () => {
      throw { kind: 'internal', message: 'no', tried: [] }
    },
  })
  stop = await followLanguage()
  expect(locale()).toBe('de-DE')
  expect(languagePreference()).toBe('system')
})

test('a failed save keeps the language', async () => {
  serve({
    set_language: () => {
      throw { kind: 'store', message: 'the store is busy', tried: [] }
    },
  })
  await expect(chooseLanguage('de')).rejects.toMatchObject({ message: 'the store is busy' })
  expect(t()).toBe(en)
})

test('lists join as each language does', () => {
  expect(formatList(['a', 'b', 'c'])).toBe('a, b, c')
  german()
  expect(formatList(['a', 'b', 'c'])).toBe('a, b und c')
  expect(de.week.sync.deleted(['A', 'B', 'C'])).toBe(
    'Auf dem Server gelöscht: Kalender „A“, „B“ und „C“',
  )
})
