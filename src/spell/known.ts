// Copyright 2026 hrzlgnm
// SPDX-License-Identifier: MIT

// Known words (ADR 0009 amendment): words the user declared real, imported
// from a HOCON `.conf` key or accepted with Ignore. One local set, kept in
// localStorage like other view preferences (ADR 0007): never synced, never
// sent anywhere, and never capped. Matching is case-insensitive, so one
// imported casing recognizes every other.

/** What the last successful import was, shown in settings. */
export interface KnownImport {
  /** The picked file's name, never its path. */
  file: string
  /** The dotted HOCON key the words came from. */
  key: string
  /** How many words the import actually added (a merge may add none). */
  added: number
}

interface Stored {
  words: string[]
  lastImport: KnownImport | null
}

const KEY = 'tca.spell.knownWords'

/** Mirrors the core's parse-safety guard (`core/src/known_words.rs`): a
 * larger picked file is refused before it is read into the webview. */
export const MAX_IMPORT_BYTES = 1 << 20

let stored: Stored | undefined

/** The folded set of the stored words, rebuilt only when the set changes. */
let folded: Set<string> | undefined

/** How a word is compared: composed, trimmed, lowercased. Unicode-aware
 * lowercasing folds German capitalization and umlauts (`MÜLLER` -> `müller`);
 * the sharp s is the one German fold it misses, so it expands to `ss` and
 * `Straße` and `STRASSE` match.
 *
 * The core lowercases imported words too, but only as a dedupe key for the
 * picked list: that is cosmetic (every merge is folded here again), so the
 * core's rule deliberately need not match this one, which decides whether a
 * word is flagged. */
function foldKnownWord(word: string): string {
  return word.normalize('NFC').trim().toLowerCase().replaceAll('ß', 'ss')
}

function read(): Stored {
  if (stored) return stored
  const empty: Stored = { words: [], lastImport: null }
  try {
    const raw = localStorage.getItem(KEY)
    if (!raw) return (stored = empty)
    const parsed = JSON.parse(raw) as Partial<Stored>
    const words = Array.isArray(parsed.words)
      ? parsed.words.filter((word): word is string => typeof word === 'string')
      : []
    const last = parsed.lastImport
    const lastImport: KnownImport | null =
      last &&
      typeof last.file === 'string' &&
      typeof last.key === 'string' &&
      typeof last.added === 'number'
        ? { file: last.file, key: last.key, added: last.added }
        : null
    return (stored = { words, lastImport })
  } catch {
    // Unreadable or refused storage: start from an empty set.
    return (stored = empty)
  }
}

function save(): void {
  try {
    localStorage.setItem(KEY, JSON.stringify(read()))
  } catch {
    // Storage refused: the set still holds for this run.
  }
}

type Listener = () => void

const listeners = new Set<Listener>()

/** Calls `listener` after every change to the set (import, Ignore, Clear),
 * so mounted fields re-check without waiting for the next keystroke.
 * Returns an unsubscribe. */
export function onKnownWordsChange(listener: Listener): () => void {
  listeners.add(listener)
  return () => {
    listeners.delete(listener)
  }
}

function announce(): void {
  for (const listener of listeners) listener()
}

function knownSet(): Set<string> {
  folded ??= new Set(read().words.map(foldKnownWord))
  return folded
}

/** Adds a word unless its folded form is already in the set (the stored
 * casing wins). Returns whether it was new. */
function add(word: string): boolean {
  const clean = word.trim()
  if (!clean) return false
  const key = foldKnownWord(clean)
  if (knownSet().has(key)) return false
  read().words.push(clean)
  folded!.add(key)
  return true
}

/** Every Known word, in the casing it was stored with. */
export function knownWords(): string[] {
  return [...read().words]
}

/** The last successful import, or null after Clear. */
export function lastKnownImport(): KnownImport | null {
  return read().lastImport
}

/** Whether the word counts as Known: exact after folding, no stemming. */
export function isKnownWord(word: string): boolean {
  return knownSet().has(foldKnownWord(word))
}

/** Adds one word (an Ignore), keeping it across fields and restarts. */
export function rememberKnownWord(word: string): void {
  if (!add(word)) return
  save()
  announce()
}

/** Merges an import into the set: adds only, never removes, collapses
 * case-insensitive duplicates and keeps the casing already stored. */
export function mergeKnownWords(
  words: string[],
  source: { file: string; key: string },
): KnownImport {
  let added = 0
  for (const word of words) if (add(word)) added++
  const lastImport = { file: source.file, key: source.key, added }
  read().lastImport = lastImport
  save()
  announce()
  return lastImport
}

/** Empties the set, imported and ignored words alike, and forgets the last
 * import: checking returns to dictionaries-only. */
export function clearKnownWords(): void {
  stored = { words: [], lastImport: null }
  folded = new Set()
  save()
  announce()
}

/** Drops the in-memory copy so the stored set is read again. Only tests need
 * it: they stand in for a restart. */
export function forgetKnownWords(): void {
  stored = undefined
  folded = undefined
}
