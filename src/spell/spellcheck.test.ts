// Copyright 2026 hrzlgnm
// SPDX-License-Identifier: MIT

import { clearMocks, mockIPC } from '@tauri-apps/api/mocks'
import { afterEach, expect, test, vi } from 'vitest'
import type { SpellingSuggestion } from '../api'
import { spellcheck } from './spellcheck'

const cleanups: (() => void)[] = []

afterEach(() => {
  for (const cleanup of cleanups.splice(0)) cleanup()
  document.body.innerHTML = ''
  clearMocks()
  vi.useRealTimers()
})

type TextField = HTMLInputElement | HTMLTextAreaElement

function field(value = '', tag: 'input' | 'textarea' = 'input'): { input: TextField } {
  document.body.innerHTML = `<${tag} aria-label="Text"></${tag}>`
  const input = document.querySelector(tag) as TextField
  input.value = value
  const cleanup = spellcheck(input) as () => void
  cleanups.push(cleanup)
  input.dispatchEvent(new Event('input'))
  return { input }
}

const flags = (input: TextField) =>
  [...input.parentElement!.querySelectorAll('.spell-flag')].map((span) => span.textContent)

const menu = (input: TextField) => input.parentElement!.querySelector('.spell-menu') as HTMLElement

const options = (input: TextField) =>
  [...menu(input).querySelectorAll('[role="option"]')].map((option) => option.textContent)

function open(input: TextField): void {
  input.setSelectionRange(4, 4)
  input.dispatchEvent(new MouseEvent('click', { bubbles: true }))
}

test('misspellings are underlined while typing', () => {
  const { input } = field('Das Haus is recieve')
  expect(flags(input)).toEqual(['recieve'])
})

test('accepting a suggestion replaces exactly the flagged span and fires input', () => {
  const { input } = field('Das recieve Haus')
  open(input)
  expect(menu(input).hidden).toBe(false)
  const first = menu(input).querySelector('[role="option"]') as HTMLElement
  const replacement = first.textContent
  let seen = ''
  input.addEventListener('input', () => (seen = input.value))
  first.dispatchEvent(new MouseEvent('click', { bubbles: true }))
  expect(input.value).toBe(`Das ${replacement} Haus`)
  expect(seen).toBe(input.value)
})

test('Ctrl+. reaches the next flagged word and the keyboard accepts', () => {
  const { input } = field('recieve helo')
  input.dispatchEvent(new KeyboardEvent('keydown', { key: '.', ctrlKey: true, bubbles: true }))
  expect(menu(input).hidden).toBe(false)
  const first = options(input)[0]
  input.dispatchEvent(new KeyboardEvent('keydown', { key: 'Enter', bubbles: true }))
  expect(input.value.startsWith(first!)).toBe(true)
})

test("the typed text stays the input's own visible text", () => {
  const { input } = field('Das recieve')
  // The overlay only paints underlines; it never hides or replaces the text.
  expect(input.style.webkitTextFillColor).toBe('')
  expect(input.style.caretColor).toBe('')
})

test('a textarea is checked and accepts suggestions too', () => {
  const { input } = field('Das recieve Haus', 'textarea')
  expect(flags(input)).toEqual(['recieve'])
  open(input)
  const first = menu(input).querySelector('[role="option"]') as HTMLElement
  const replacement = first.textContent
  first.dispatchEvent(new MouseEvent('click', { bubbles: true }))
  expect(input.value).toBe(`Das ${replacement} Haus`)
})

test('the field exposes combobox semantics with the menu', () => {
  const { input } = field('recieve')
  // It stays a textbox: a combobox role here would fight the field's own.
  expect(input.getAttribute('role')).toBeNull()
  expect(input.getAttribute('aria-haspopup')).toBe('listbox')
  expect(input.getAttribute('aria-expanded')).toBe('false')
  open(input)
  expect(input.getAttribute('aria-expanded')).toBe('true')
  expect(input.getAttribute('aria-controls')).toBe(menu(input).id)
  expect(menu(input).getAttribute('aria-label')).toBe('Spelling suggestions')
})

test('pointing at an option makes it active without rebuilding', () => {
  const { input } = field('recieve')
  open(input)
  const [first, second] = [...menu(input).querySelectorAll('[role="option"]')] as HTMLElement[]
  second.dispatchEvent(new MouseEvent('mouseenter'))
  expect(second.getAttribute('aria-selected')).toBe('true')
  expect(first.getAttribute('aria-selected')).toBe('false')
  expect(input.getAttribute('aria-activedescendant')).toBe(second.id)
})

test('a value written by a binding is underlined without an input event', () => {
  const { input } = field('')
  input.value = 'recieve'
  expect(flags(input)).toEqual(['recieve'])
})

test('a programmatic write closes the menu and drops the model answer', async () => {
  vi.useFakeTimers()
  mockIPC(() => [{ start: 0, end: 7, replacement: 'receive' }])
  const { input } = field('recieve')
  await vi.advanceTimersByTimeAsync(400)
  open(input)
  expect(options(input)[0]).toBe('receive')

  input.value = 'recieve x'

  expect(menu(input).hidden).toBe(true)
  open(input)
  expect(options(input)[0]).not.toBe('receive')
})

test('typing closes the menu so an old span cannot be accepted', () => {
  const { input } = field('recieve')
  open(input)
  expect(menu(input).hidden).toBe(false)
  input.value = 'Meeting'
  input.dispatchEvent(new Event('input'))
  expect(menu(input).hidden).toBe(true)
})

test('Enter during IME composition does not accept a suggestion', () => {
  const { input } = field('recieve')
  open(input)
  input.dispatchEvent(
    new KeyboardEvent('keydown', { key: 'Enter', isComposing: true, bubbles: true }),
  )
  expect(input.value).toBe('recieve')
})

test('a programmatic write schedules a model check too', async () => {
  vi.useFakeTimers()
  let calls = 0
  mockIPC(() => {
    calls++
    return null
  })
  const { input } = field('recieve')
  await vi.advanceTimersByTimeAsync(400)
  expect(calls).toBe(1)

  input.value = 'recieve x'
  await vi.advanceTimersByTimeAsync(400)
  expect(calls).toBe(2)
})

test('closing the field stops a queued model check', async () => {
  vi.useFakeTimers()
  const answer: (() => void)[] = []
  mockIPC(() => new Promise((resolve) => answer.push(() => resolve(null))))
  const { input } = field('recieve')
  await vi.advanceTimersByTimeAsync(400)
  expect(answer).toHaveLength(1)

  input.value = 'recieve x'
  input.dispatchEvent(new Event('input'))
  await vi.advanceTimersByTimeAsync(400)
  // One in flight: the second check waits for it.
  expect(answer).toHaveLength(1)

  for (const cleanup of cleanups.splice(0)) cleanup()
  answer[0]()
  await vi.advanceTimersByTimeAsync(400)
  // The closed field must not send the abandoned text.
  expect(answer).toHaveLength(1)
})

test('a dismissed word stays as written for the session', () => {
  const { input } = field('recieve')
  open(input)
  input.dispatchEvent(new KeyboardEvent('keydown', { key: 'Escape', bubbles: true }))
  input.dispatchEvent(new Event('input'))
  expect(flags(input)).toEqual([])
})

test('an answer for superseded text is discarded', async () => {
  vi.useFakeTimers()
  const calls: { resolve: (answer: SpellingSuggestion[] | null) => void }[] = []
  mockIPC(
    () =>
      new Promise((resolve) => {
        calls.push({ resolve: resolve as (answer: SpellingSuggestion[] | null) => void })
      }),
  )
  const { input } = field('recieve')
  await vi.advanceTimersByTimeAsync(400)
  expect(calls).toHaveLength(1)

  input.value = 'recieve x'
  input.dispatchEvent(new Event('input'))
  await vi.advanceTimersByTimeAsync(400)
  // One in flight per field: the second check waits its turn.
  expect(calls).toHaveLength(1)

  calls[0].resolve([{ start: 0, end: 7, replacement: 'Old' }])
  await vi.advanceTimersByTimeAsync(400)
  expect(calls).toHaveLength(2)

  open(input)
  expect(options(input)).not.toContain('Old')
})

test('the dictionary stays when no model answers', async () => {
  vi.useFakeTimers()
  mockIPC(() => null)
  const { input } = field('Qwertzuiop')
  await vi.advanceTimersByTimeAsync(400)
  expect(flags(input)).toEqual(['Qwertzuiop'])
})

test('a model answer merges into the dictionary suggestions', async () => {
  vi.useFakeTimers()
  mockIPC(() => [{ start: 0, end: 7, replacement: 'receive' }])
  const { input } = field('recieve')
  await vi.advanceTimersByTimeAsync(400)
  open(input)
  // The model's first, then the dictionary's, with no case-insensitive repeats.
  expect(options(input)[0]).toBe('receive')
  expect(options(input)).toContain('reviere')
  expect(options(input).filter((option) => option?.toLowerCase() === 'receive')).toHaveLength(1)
})

test('an explicit empty model answer leaves the dictionary suggestions', async () => {
  vi.useFakeTimers()
  mockIPC(() => [])
  const { input } = field('recieve')
  await vi.advanceTimersByTimeAsync(400)
  // Merging: the empty union is the dictionary's own suggestions (#129).
  expect(flags(input)).toEqual(['recieve'])
})

test('a non-empty model answer that is all skipped keeps the dictionary flags', async () => {
  vi.useFakeTimers()
  // The span covers `12:30`, which is never checked.
  mockIPC(() => [{ start: 8, end: 13, replacement: 'noon' }])
  const { input } = field('recieve 12:30')
  await vi.advanceTimersByTimeAsync(400)
  expect(flags(input)).toEqual(['recieve'])
})

test('a model answer does not change the option already selected', async () => {
  vi.useFakeTimers()
  let resolveModel: ((answer: unknown) => void) | undefined
  mockIPC(() => new Promise((resolve) => (resolveModel = resolve)))
  const { input } = field('recieve')
  await vi.advanceTimersByTimeAsync(400)
  open(input)
  input.dispatchEvent(new KeyboardEvent('keydown', { key: 'ArrowDown', bubbles: true }))
  const chosen = menu(input).querySelector('[aria-selected="true"]')?.textContent
  resolveModel?.([{ start: 0, end: 7, replacement: 'receive' }])
  await vi.advanceTimersByTimeAsync(0)
  // The same suggestion, even if the answer moved its row.
  expect(menu(input).querySelector('[aria-selected="true"]')?.textContent).toBe(chosen)
})

test('the Ignore row stays selected when the answer arrives', async () => {
  vi.useFakeTimers()
  let resolveModel: ((answer: unknown) => void) | undefined
  mockIPC(() => new Promise((resolve) => (resolveModel = resolve)))
  const { input } = field('recieve')
  await vi.advanceTimersByTimeAsync(400)
  open(input)
  // Up from the first suggestion wraps to the trailing Ignore row.
  input.dispatchEvent(new KeyboardEvent('keydown', { key: 'ArrowUp', bubbles: true }))
  expect(menu(input).querySelector('[aria-selected="true"]')?.textContent).toBe('Ignore')
  resolveModel?.([{ start: 0, end: 7, replacement: 'receive' }])
  await vi.advanceTimersByTimeAsync(0)
  expect(menu(input).querySelector('[aria-selected="true"]')?.textContent).toBe('Ignore')
})

test('a model replacement is cased like the typed word', async () => {
  vi.useFakeTimers()
  mockIPC(() => [{ start: 0, end: 7, replacement: 'receive' }])
  const { input } = field('RECIEVE')
  await vi.advanceTimersByTimeAsync(400)
  open(input)
  expect(options(input)[0]).toBe('RECEIVE')
})
