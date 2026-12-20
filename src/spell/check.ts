// Copyright 2026 hrzlgnm
// SPDX-License-Identifier: MIT

// Dictionary-first spelling checks (ADR 0009): bundled Hunspell de_DE and
// en_US dictionaries, checked synchronously in the UI. Never a system
// dictionary, and never a language guess: a word is fine if either
// dictionary knows it, and suggestions are merged de_DE first.

import nspell from 'nspell'
import deAff from './dictionaries/de_DE/index.aff?raw'
import deDic from './dictionaries/de_DE/index.dic?raw'
import enAff from './dictionaries/en_US/index.aff?raw'
import enDic from './dictionaries/en_US/index.dic?raw'
import { isKnownWord } from './known'

/** At most this many suggestions per flagged word. */
const MAX_SUGGESTIONS = 6

/** A flagged word: where it is in the text. */
export interface Misspelling {
  /** Character index of the word's first character. */
  start: number
  /** Character index just past the word's last character. */
  end: number
  word: string
}

interface Dictionaries {
  de: nspell
  en: nspell
}

let dictionaries: Dictionaries | undefined

/** Answers per word, so retyping, backspacing or reopening costs nothing.
 * Hunspell suggestions in particular are far too slow to redo per keystroke. */
const known = new Map<string, boolean>()
const suggested = new Map<string, string[]>()

/** Parses the bundled dictionaries once, on first use, not at import. */
function bundled(): Dictionaries {
  dictionaries ??= {
    de: nspell(deAff, deDic),
    en: nspell(enAff, enDic),
  }
  return dictionaries
}

/** Parses the dictionaries ahead of the first field that needs them, so
 * opening a dialog never pays for it. */
export function preloadDictionaries(): void {
  bundled()
}

/** Checks the text against both dictionaries; spans are character indices. */
export function checkText(text: string): Misspelling[] {
  const found: Misspelling[] = []
  // One forward pass over the text converts UTF-16 offsets to character
  // (code point) indices, so a check stays linear however many words miss.
  let countedUnit = 0
  let countedPoint = 0
  const pointAt = (unit: number): number => {
    while (countedUnit < unit) {
      countedUnit += (text.codePointAt(countedUnit) ?? 0) > 0xffff ? 2 : 1
      countedPoint++
    }
    return countedPoint
  }
  for (const chunk of chunks(text)) {
    // Identifiers, URLs, addresses, times, dates and numbers: not prose,
    // never flagged (both paths share this skip list).
    if (skippable(chunk.text)) continue
    // A whole hyphenated token in the set (an imported compound) is Known:
    // its parts are checked below only when the token as a whole is not.
    if (isKnownWord(wordCore(chunk.text))) continue
    for (const part of hyphenParts(chunk.text)) {
      // An apostrophe belongs to the word only between letters: `don't`
      // is one word, but the `'` after `house` in `'house'` is a quote.
      for (const token of part.text.matchAll(/[\p{L}](?:[\p{L}\p{M}]|['’](?=[\p{L}]))*/gu)) {
        const word = token[0]
        if (isCorrect(word)) continue
        // The contract counts characters (code points), as Rust does, not
        // UTF-16 code units, so astral characters before a word don't shift it.
        const unit = chunk.start + part.start + (token.index ?? 0)
        const start = pointAt(unit)
        found.push({ start, end: pointAt(unit + word.length), word })
      }
    }
  }
  return found
}

/** Whether either dictionary knows the word, remembered per word.
 * A Known word (imported or ignored) is treated as in-dictionary, so it is
 * never flagged on any path.
 * The dictionaries store composed text, so a decomposed token (`scho` plus
 * U+0308 plus `n`) must be normalized before the lookup. */
function isCorrect(word: string): boolean {
  const key = word.normalize('NFC')
  if (isKnownWord(key)) return true
  const cached = known.get(key)
  if (cached !== undefined) return cached
  const { de, en } = bundled()
  const correct = de.correct(key) || en.correct(key)
  known.set(key, correct)
  return correct
}

/** The suggestions for one word, computed only when asked for (opening a
 * flagged word), never on every keystroke, and remembered per word. Known
 * words are suppressions only, never offered as replacements. */
export function suggestFor(word: string): string[] {
  const key = word.normalize('NFC')
  let merged = suggested.get(key)
  if (!merged) {
    const { de, en } = bundled()
    merged = mergeSuggestions(de.suggest(key), en.suggest(key), key)
    suggested.set(key, merged)
  }
  return merged.filter((suggestion) => !isKnownWord(suggestion))
}

/** A string's length in characters (code points), not UTF-16 code units. */
export function codePointLength(text: string): number {
  return [...text].length
}

/** Slices by character index, matching the core's Rust char indices. */
export function sliceCodePoints(text: string, start: number, end: number): string {
  return [...text].slice(start, end).join('')
}

/** Replaces a character-index span, matching the core's Rust char indices. */
export function replaceCodePoints(
  text: string,
  start: number,
  end: number,
  replacement: string,
): string {
  const characters = [...text]
  return characters.slice(0, start).join('') + replacement + characters.slice(end).join('')
}

/** A chunk of non-space text, with where it starts in the whole text. */
function* chunks(text: string): Generator<{ text: string; start: number }> {
  for (const match of text.matchAll(/\S+/g)) {
    yield { text: match[0], start: match.index ?? 0 }
  }
}

/** `www.example.com` and the like are names, not words to correct. */
function looksLikeDomain(chunk: string): boolean {
  return /^[\p{L}\p{Nd}-]+(\.[\p{L}\p{Nd}-]+)+\.?$/u.test(chunk) && /\.[\p{L}]{2,}\.?$/u.test(chunk)
}

/** Whether this chunk of non-space text is prose to check at all. */
function skippable(chunk: string): boolean {
  return /[\p{Nd}@_/]|:\/\//u.test(chunk) || looksLikeDomain(domainCandidate(chunk))
}

/** The chunk without surrounding sentence punctuation, scanned inward once
 * (a regex would retry the punctuation run at every position). */
function domainCandidate(chunk: string): string {
  const characters = [...chunk]
  const isName = (character: string) => /[\p{L}\p{Nd}]/u.test(character)
  let from = 0
  let to = characters.length
  while (from < to && !isName(characters[from])) from++
  while (to > from && !isName(characters[to - 1])) to--
  return characters.slice(from, to).join('')
}

/** Whether the chunk containing a span is one to leave alone (model path). */
export function spanIsSkipped(text: string, start: number, end: number): boolean {
  const characters = [...text]
  const from = characters.slice(0, start).join('').length
  const to = characters.slice(0, end).join('').length
  // Every token the span touches must be prose: a span covering a domain and
  // an adjacent word is not saved by the word.
  for (const chunk of chunks(text)) {
    const chunkEnd = chunk.start + chunk.text.length
    if (chunk.start < to && from < chunkEnd && skippable(chunk.text)) return true
  }
  return false
}

/** The chunk without surrounding punctuation, so a Known compound still
 * matches when it carries a comma or quote at its edge. Combining marks are
 * kept: they belong to the letter and NFC composes them later. */
function wordCore(chunk: string): string {
  return chunk.replace(/^[^\p{L}\p{M}]+|[^\p{L}\p{M}]+$/gu, '')
}

/** Splits a chunk on hyphens, keeping each part's offset in the chunk. */
function* hyphenParts(chunk: string): Generator<{ text: string; start: number }> {
  let start = 0
  for (const part of chunk.split('-')) {
    yield { text: part, start }
    start += part.length + 1
  }
}

/**
 * The dictionary suggestions for a word: de_DE first, then en_US,
 * case-insensitively de-duplicated, capped, and cased like the typed word.
 */
export function mergeSuggestions(german: string[], english: string[], word: string): string[] {
  return dedupeSuggestions([...german, ...english]).map((suggestion) => matchCase(suggestion, word))
}

/** Keeps the first spelling of each suggestion (case-insensitively), capped. */
export function dedupeSuggestions(suggestions: string[]): string[] {
  const seen = new Set<string>()
  const kept: string[] = []
  for (const suggestion of suggestions) {
    const key = suggestion.toLocaleLowerCase()
    if (seen.has(key)) continue
    seen.add(key)
    kept.push(suggestion)
    if (kept.length === MAX_SUGGESTIONS) break
  }
  return kept
}

/** A correction in the casing the user typed: ALL CAPS, Capitalised or plain.
 * Only letters count: punctuation around a word is not a capital. */
export function matchCase(suggestion: string, word: string): string {
  if (!suggestion) return suggestion
  const letters = [...word].filter((character) => /\p{L}/u.test(character))
  if (!letters.length) return suggestion
  const kind = (character: string): 'upper' | 'lower' | 'none' => {
    const upper = character.toLocaleUpperCase()
    const lower = character.toLocaleLowerCase()
    if (character === upper && character !== lower) return 'upper'
    if (character === lower && character !== upper) return 'lower'
    return 'none'
  }
  // Caseless letters (CJK, punctuation-like marks) do not vote.
  const cased = letters.filter((character) => kind(character) !== 'none')
  if (cased.length && cased.every((character) => kind(character) === 'upper')) {
    return suggestion.toLocaleUpperCase()
  }
  if (
    cased.length &&
    kind(cased[0]) === 'upper' &&
    cased.slice(1).every((character) => kind(character) === 'lower')
  ) {
    // Code points: an astral first letter must not be split in half.
    const [first, ...rest] = [...suggestion]
    return first.toLocaleUpperCase() + rest.join('')
  }
  return suggestion
}
