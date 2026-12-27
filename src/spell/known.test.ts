// Copyright 2026 hrzlgnm
// SPDX-License-Identifier: MIT

import { afterEach, expect, test } from 'vitest'
import {
  clearKnownWords,
  forgetKnownWords,
  isKnownWord,
  knownWords,
  lastKnownImport,
  mergeKnownWords,
  onKnownWordsChange,
  rememberKnownWord,
} from './known'

afterEach(() => {
  localStorage.clear()
  forgetKnownWords()
})

test('an ignored word is known in every casing, and survives a restart', () => {
  rememberKnownWord('Müller')
  expect(isKnownWord('müller')).toBe(true)
  expect(isKnownWord('MÜLLER')).toBe(true)
  // Forgetting the in-memory copy stands in for a restart: storage answers.
  forgetKnownWords()
  expect(isKnownWord('Müller')).toBe(true)
  expect(knownWords()).toEqual(['Müller'])
})

test('German sharp s folds like full case folding', () => {
  rememberKnownWord('Straße')
  expect(isKnownWord('straße')).toBe(true)
  expect(isKnownWord('STRASSE')).toBe(true)
})

test('an import merges: new words are added, old words and their casing stay', () => {
  rememberKnownWord('Ada')
  const last = mergeKnownWords(['ada', 'Grace'], { file: 'app.conf', key: 'spell.words' })
  expect(knownWords()).toEqual(['Ada', 'Grace'])
  expect(last).toEqual({ file: 'app.conf', key: 'spell.words', added: 1 })
  expect(lastKnownImport()).toEqual(last)
})

test('an empty import adds nothing and reports zero', () => {
  rememberKnownWord('Ada')
  expect(mergeKnownWords([], { file: 'app.conf', key: 'spell.words' }).added).toBe(0)
  expect(knownWords()).toEqual(['Ada'])
})

test('clear empties both origins and the provenance', () => {
  rememberKnownWord('Ada')
  mergeKnownWords(['Grace'], { file: 'app.conf', key: 'spell.words' })
  clearKnownWords()
  expect(knownWords()).toEqual([])
  expect(lastKnownImport()).toBeNull()
  expect(isKnownWord('ada')).toBe(false)
  expect(isKnownWord('grace')).toBe(false)
})

test('the set has no size limit', () => {
  const many = Array.from({ length: 5_000 }, (_, index) => `name-${index}`)
  mergeKnownWords(many, { file: 'big.conf', key: 'words' })
  expect(knownWords()).toHaveLength(5_000)
  expect(isKnownWord('name-4999')).toBe(true)
})

test('every change is announced, and unsubscribing stops it', () => {
  let calls = 0
  const stop = onKnownWordsChange(() => calls++)
  rememberKnownWord('Ada')
  mergeKnownWords(['Grace'], { file: 'app.conf', key: 'words' })
  clearKnownWords()
  expect(calls).toBe(3)
  stop()
  rememberKnownWord('Ada')
  expect(calls).toBe(3)
})

test('a stored set is read back, and garbage storage starts empty', () => {
  rememberKnownWord('Ada')
  forgetKnownWords()
  expect(isKnownWord('ada')).toBe(true)
  localStorage.setItem('tca.spell.knownWords', '{not json')
  forgetKnownWords()
  expect(knownWords()).toEqual([])
})

test('stored words and provenance are filtered when storage is malformed', () => {
  localStorage.setItem(
    'tca.spell.knownWords',
    JSON.stringify({
      words: ['Ada', 42, null, 'Grace'],
      lastImport: { file: 'app.conf', key: 'words', added: 'no' },
    }),
  )
  forgetKnownWords()
  expect(knownWords()).toEqual(['Ada', 'Grace'])
  expect(lastKnownImport()).toBeNull()

  localStorage.setItem(
    'tca.spell.knownWords',
    JSON.stringify({
      words: 'not a list',
      lastImport: { file: 'app.conf', key: 'words', added: 2 },
    }),
  )
  forgetKnownWords()
  expect(knownWords()).toEqual([])
  expect(lastKnownImport()).toEqual({ file: 'app.conf', key: 'words', added: 2 })

  localStorage.setItem('tca.spell.knownWords', JSON.stringify({ words: [], lastImport: null }))
  forgetKnownWords()
})

test('blank and duplicate words change nothing and announce nothing', () => {
  let calls = 0
  const stop = onKnownWordsChange(() => calls++)
  rememberKnownWord('Ada')
  rememberKnownWord('Ada')
  rememberKnownWord('   ')
  expect(calls).toBe(1)
  expect(knownWords()).toEqual(['Ada'])
  expect(mergeKnownWords(['ada', ' '], { file: 'a', key: 'k' }).added).toBe(0)
  expect(calls).toBe(2)
  stop()
})
