// Copyright 2026 hrzlgnm
// SPDX-License-Identifier: MIT

import { afterEach, expect, test } from 'vitest'
import {
  checkText,
  matchCase,
  mergeSuggestions,
  replaceCodePoints,
  sliceCodePoints,
  spanIsSkipped,
  suggestFor,
} from './check'
import { clearKnownWords, forgetKnownWords, rememberKnownWord } from './known'

afterEach(() => {
  clearKnownWords()
  forgetKnownWords()
})

const flagged = (text: string) => checkText(text).map((misspelling) => misspelling.word)

test('a word either bundled dictionary knows is not flagged', () => {
  // English from en_US, German from de_DE: checked as one union, no guessing.
  expect(flagged('The house is schön')).toEqual([])
})

test('a decomposed word is looked up composed', () => {
  // `schön` written as scho + combining diaeresis + n must not be flagged.
  expect(flagged('scho\u0308n')).toEqual([])
})

test('a word in neither dictionary is flagged, and suggests only when asked', () => {
  const [first] = checkText('recieve')
  expect(first.word).toBe('recieve')
  expect(suggestFor('recieve').length).toBeGreaterThan(0)
})

test('the corrected dictionary headwords are accepted', () => {
  expect(flagged('Notationssystem Außenamtssprecher nonoccurrence')).toEqual([])
})

test('Unicode decimal digits mark an identifier too', () => {
  expect(flagged('recieve٢ recieve２')).toEqual([])
})

test('identifiers, URLs, addresses, times, dates and numbers are left alone', () => {
  expect(
    flagged('https://example.com a@b.de 12:30 2026-12-18 127.0.0.1 foo_bar a/b 42 www.example.org'),
  ).toEqual([])
})

test('hyphenated words are checked part by part', () => {
  expect(flagged('well-known')).toEqual([])
  expect(flagged('qwertzuiop-known')).toEqual(['qwertzuiop'])
})

test('a Known word is never flagged, whatever its casing', () => {
  // In neither bundled dictionary before the user declares it real.
  expect(flagged('Qwertzuiop')).toEqual(['Qwertzuiop'])
  rememberKnownWord('Qwertzuiop')
  expect(flagged('Qwertzuiop qwertzuiop QWERTZUIOP')).toEqual([])
  // A word not in the set keeps being flagged exactly as before.
  expect(flagged('Qwertzuiop asdfghjkl')).toEqual(['asdfghjkl'])
})

test('a Known hyphenated compound suppresses the whole token', () => {
  expect(flagged('Qwertzuiop-Asdfghjkl')).toEqual(['Qwertzuiop', 'Asdfghjkl'])
  rememberKnownWord('Qwertzuiop-Asdfghjkl')
  expect(flagged('Qwertzuiop-Asdfghjkl')).toEqual([])
  // A whole compound is not a lesson about its parts.
  expect(flagged('Qwertzuiop')).toEqual(['Qwertzuiop'])
})

test('a Known compound ending in a combining mark still matches', () => {
  rememberKnownWord('Qwertzuiop-Bü')
  // The last letter is decomposed (u + combining diaeresis): it must not be
  // trimmed away before NFC normalization.
  expect(flagged('Qwertzuiop-Bu\u0308')).toEqual([])
})

test('a known hyphen part is left alone while the rest is still checked', () => {
  rememberKnownWord('Qwertzuiop')
  expect(flagged('Qwertzuiop-known')).toEqual([])
  expect(flagged('Qwertzuiop-asdfghjkl')).toEqual(['asdfghjkl'])
})

test('Known words are never offered as suggestions', () => {
  const offered = suggestFor('recieve')
  expect(offered.length).toBeGreaterThan(0)
  rememberKnownWord(offered[0])
  expect(suggestFor('recieve')).not.toContain(offered[0])
})

test('a model span over an identifier is skipped like a dictionary token', () => {
  expect(spanIsSkipped('see https://example.com now', 6, 10)).toBe(true)
  expect(spanIsSkipped('mail a@b.de today', 5, 9)).toBe(true)
  expect(spanIsSkipped('Das Huas', 4, 8)).toBe(false)
})

test('a model span touching a skipped token is skipped, even beside a word', () => {
  expect(spanIsSkipped('example.com qwertzuiop', 0, 18)).toBe(true)
  expect(spanIsSkipped('qwertzuiop example.com', 0, 11)).toBe(false)
})

test('an apostrophe is part of a word only between letters', () => {
  expect(flagged("'house'")).toEqual([])
  expect(flagged("don't")).toEqual([])
  expect(flagged("qwertzuiop'")).toEqual(['qwertzuiop'])
})

test('sentence punctuation does not hide a domain', () => {
  expect(flagged('qwertzuiop.invalid, (qwertzuiop.invalid).')).toEqual([])
})

test('spans are character indices, so astral characters do not shift them', () => {
  const [first] = checkText('😀 Qwertzuiop')
  // The emoji is one character (two UTF-16 units) plus the space.
  expect(first.start).toBe(2)
  expect(sliceCodePoints('😀 Qwertzuiop', first.start, first.end)).toBe('Qwertzuiop')
})

test('replaceCodePoints edits exactly the span it was given', () => {
  expect(replaceCodePoints('😀 Qwertzuiop!', 2, 12, 'Quartz')).toBe('😀 Quartz!')
})

test('German suggestions come first, de-duplicated case-insensitively, then English', () => {
  expect(mergeSuggestions(['Haus', 'das'], ['house', 'Das', 'Haus'], 'Qwertz')).toEqual([
    'Haus',
    'Das',
    'House',
  ])
})

test('capitalising a suggestion keeps an astral first letter whole', () => {
  expect(mergeSuggestions([], ['𐐨bc'], 'Qwertz')).toEqual(['𐐀bc'])
})

test('caseless letters do not break ALL CAPS detection', () => {
  expect(mergeSuggestions([], ['hello'], 'HELLO世')).toEqual(['HELLO'])
  expect(mergeSuggestions([], ['hello'], '世')).toEqual(['hello'])
})

test('punctuation around a word does not make it capitalised', () => {
  expect(mergeSuggestions([], ['receive'], "'qwertz")).toEqual(['receive'])
  expect(mergeSuggestions([], ['receive'], "'RECIEVE")).toEqual(['RECEIVE'])
})

test('suggestions are capped and cased like the typed word', () => {
  const many = ['one', 'two', 'three', 'four', 'five', 'six', 'seven']
  expect(mergeSuggestions(many, [], 'qwertz')).toHaveLength(6)
  expect(mergeSuggestions(['haus'], [], 'QWERTZ')).toEqual(['HAUS'])
  expect(mergeSuggestions(['haus'], [], 'Qwertz')).toEqual(['Haus'])
})

test('casing helpers leave empty suggestions and caseless words alone', () => {
  expect(matchCase('', 'Word')).toBe('')
  expect(matchCase('hello', '123')).toBe('hello')
  expect(matchCase('hello', '世')).toBe('hello')
  expect(matchCase('hello', 'HELLO世')).toBe('HELLO')
  expect(matchCase('hello', 'Hello')).toBe('Hello')
})
