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

type MessageFunction = (...args: unknown[]) => string

function messageFunctions(catalog: object, path = ''): [string, MessageFunction][] {
  return Object.entries(catalog).flatMap(([key, value]) => {
    const here = `${path}${key}`
    if (typeof value === 'function') return [[here, value as MessageFunction]]
    if (typeof value === 'object' && value !== null) {
      return messageFunctions(value, `${here}.`)
    }
    return []
  })
}

function parameterNames(fn: MessageFunction): string[] {
  const source = Function.prototype.toString.call(fn)
  const match = source.match(/\(([^)]*)\)\s*(?:=>|\{)/)
  if (!match || !match[1].trim()) return []
  return match[1].split(',').map((param) =>
    param
      .trim()
      .split(/[:=\s]/)[0]
      .replace(/\?$/, ''),
  )
}

const numericParameter =
  /^(count|days|hours|minutes|added|events|changes|more|completed|planned|deleted|kept|turned|all|week|before|after|number|total|length)$/
const arrayParameter = /^(calendars|names)$/

function argumentsFor(names: string[], kind: 'primary' | 'one' | 'zero' | 'alt'): unknown[] {
  const number = kind === 'primary' || kind === 'alt' ? 2 : kind === 'one' ? 1 : 0
  return names.map((name) => {
    if (arrayParameter.test(name)) {
      return kind === 'zero' ? [] : kind === 'one' ? ['One'] : ['One', 'Two']
    }
    if (name === 'edited') return kind === 'primary' || kind === 'alt'
    if (name === 'frequency') {
      return kind === 'primary' ? 'daily' : kind === 'one' ? 'weekly' : 'monthly'
    }
    if (numericParameter.test(name)) return number
    return kind === 'zero' ? '' : 'Example'
  })
}

test('every message function in both catalogs returns a non-empty string', () => {
  const run = (catalog: object, label: string) => {
    const found = messageFunctions(catalog)
    expect(found.length, label).toBeGreaterThan(100)
    for (const [path, message] of found) {
      const names = parameterNames(message)
      const primary = message(...argumentsFor(names, 'primary'))
      expect(typeof primary, `${label}.${path}`).toBe('string')
      expect(primary, `${label}.${path}`).not.toBe('')
      expect(primary, `${label}.${path}`).not.toContain('undefined')
      for (const kind of ['one', 'zero', 'alt'] as const) {
        const output = message(...argumentsFor(names, kind))
        expect(typeof output, `${label}.${path} (${kind})`).toBe('string')
        expect(output, `${label}.${path} (${kind})`).not.toContain('undefined')
      }
      if (names.includes('frequency')) {
        for (const frequency of ['daily', 'weekly', 'monthly', 'yearly']) {
          const args = argumentsFor(names, 'primary')
          args[names.indexOf('frequency')] = frequency
          expect(message(...args), `${label}.${path} (${frequency})`).not.toBe('')
        }
      }
    }
  }
  run(en, 'en')
  run(de, 'de')
  expect(en.common.internalFailure()).toContain('tca')
  expect(de.common.internalFailure()).toContain('tca')
})

test('a failed language read after an announced change keeps the announced one', async () => {
  serve({
    get_language: async () => {
      await core!.emit('languageChanged', { preference: 'de', locale: 'de-DE' })
      throw new Error('read failed')
    },
  })
  stop = await followLanguage()
  expect(locale()).toBe('de-DE')
  expect(t()).toBe(de)
})
