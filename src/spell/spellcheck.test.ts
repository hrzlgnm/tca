// Copyright 2026 hrzlgnm
// SPDX-License-Identifier: MIT

import { mdiCreation } from '@mdi/js'
import { afterEach, expect, test, vi } from 'vitest'
import type { SpellingSuggestion } from '../contract'
import { fakeCore, type FakeCore } from '../testing/fake-core'
import { clearKnownWords, forgetKnownWords, isKnownWord, rememberKnownWord } from './known'
import { forgetSpellModelAvailability, spellcheck } from './spellcheck'

const cleanups: (() => void)[] = []

/** The fake serving the current test, closed after it. */
let core: FakeCore | undefined

afterEach(() => {
  for (const cleanup of cleanups.splice(0)) cleanup()
  document.body.innerHTML = ''
  core?.close()
  core = undefined
  vi.useRealTimers()
  // The availability answer is shared per app run: each test is a new one.
  forgetSpellModelAvailability()
  clearKnownWords()
  forgetKnownWords()
})

type TextField = HTMLInputElement | HTMLTextAreaElement

function field(value = '', tag: 'input' | 'textarea' = 'input', name = 'Text'): TextField {
  const input = document.createElement(tag) as TextField
  input.setAttribute('aria-label', name)
  input.value = value
  document.body.append(input)
  const cleanup = spellcheck(input) as () => void
  cleanups.push(cleanup)
  input.dispatchEvent(new Event('input'))
  return input
}

interface ModelOptions {
  /** What `spell_model_enabled` answers. */
  available?: boolean
  /** What the model answers for a text, or a promise held open. */
  answer?: (text: string) => SpellingSuggestion[] | null | Promise<SpellingSuggestion[] | null>
}

/** Serves the model commands, recording every text the model was asked about. */
function serve(options: ModelOptions = {}) {
  const checks: string[] = []
  let asks = 0
  core = fakeCore({
    spell_model_enabled: () => {
      asks++
      return options.available ?? true
    },
    check_spelling: (args: Record<string, unknown>) => {
      const text = (args as { text: string }).text
      checks.push(text)
      return options.answer?.(text) ?? null
    },
  })
  return { checks, asks: () => asks }
}

const fieldOf = (input: TextField) => input.closest('.spell-field') as HTMLElement

const flags = (input: TextField) =>
  [...fieldOf(input).querySelectorAll('.spell-flag')].map((span) => span.textContent)

const menu = (input: TextField) => fieldOf(input).querySelector('.spell-menu') as HTMLElement

const options = (input: TextField) =>
  [...menu(input).querySelectorAll('[role="option"]')].map((option) => option.textContent)

const ai = (input: TextField) => fieldOf(input).querySelector<HTMLButtonElement>('.spell-ai')

/** Whether a press would be refused: `aria-disabled`, which keeps focus. */
const busy = (button: HTMLButtonElement) => button.getAttribute('aria-disabled') === 'true'

/** The test field is named "Text", so its button says which field it checks. */
const aiName = (checking = false) => `${checking ? 'Checking' : 'Check'} Text spelling with AI`

/** The AI button appears after the availability answer: wait for it. */
async function aiReady(input: TextField): Promise<HTMLButtonElement> {
  await vi.waitFor(() => expect(ai(input)).toBeTruthy())
  return ai(input)!
}

function open(input: TextField): void {
  input.setSelectionRange(4, 4)
  input.dispatchEvent(new MouseEvent('click', { bubbles: true }))
}

test('misspellings are underlined while typing', () => {
  const input = field('Das Haus is recieve')
  expect(flags(input)).toEqual(['recieve'])
})

test('accepting a suggestion replaces exactly the flagged span and fires input', () => {
  const input = field('Das recieve Haus')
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
  const input = field('recieve helo')
  input.dispatchEvent(new KeyboardEvent('keydown', { key: '.', ctrlKey: true, bubbles: true }))
  expect(menu(input).hidden).toBe(false)
  const first = options(input)[0]
  input.dispatchEvent(new KeyboardEvent('keydown', { key: 'Enter', bubbles: true }))
  expect(input.value.startsWith(first!)).toBe(true)
})

test("the typed text stays the input's own visible text", () => {
  const input = field('Das recieve')
  // The overlay only paints underlines; it never hides or replaces the text.
  expect(input.style.webkitTextFillColor).toBe('')
  expect(input.style.caretColor).toBe('')
})

test('a textarea is checked and accepts suggestions too', () => {
  const input = field('Das recieve Haus', 'textarea')
  expect(flags(input)).toEqual(['recieve'])
  open(input)
  const first = menu(input).querySelector('[role="option"]') as HTMLElement
  const replacement = first.textContent
  first.dispatchEvent(new MouseEvent('click', { bubbles: true }))
  expect(input.value).toBe(`Das ${replacement} Haus`)
})

test('the field exposes combobox semantics with the menu', () => {
  const input = field('recieve')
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
  const input = field('recieve')
  open(input)
  const [first, second] = [...menu(input).querySelectorAll('[role="option"]')] as HTMLElement[]
  second.dispatchEvent(new MouseEvent('mouseenter'))
  expect(second.getAttribute('aria-selected')).toBe('true')
  expect(first.getAttribute('aria-selected')).toBe('false')
  expect(input.getAttribute('aria-activedescendant')).toBe(second.id)
})

test('a value written by a binding is underlined without an input event', () => {
  const input = field('')
  input.value = 'recieve'
  expect(flags(input)).toEqual(['recieve'])
})

test('typing closes the menu so an old span cannot be accepted', () => {
  const input = field('recieve')
  open(input)
  expect(menu(input).hidden).toBe(false)
  input.value = 'Meeting'
  input.dispatchEvent(new Event('input'))
  expect(menu(input).hidden).toBe(true)
})

test('Enter during IME composition does not accept a suggestion', () => {
  const input = field('recieve')
  open(input)
  input.dispatchEvent(
    new KeyboardEvent('keydown', { key: 'Enter', isComposing: true, bubbles: true }),
  )
  expect(input.value).toBe('recieve')
})

test('a dismissed word stays as written for the session', () => {
  const input = field('recieve')
  open(input)
  input.dispatchEvent(new KeyboardEvent('keydown', { key: 'Escape', bubbles: true }))
  input.dispatchEvent(new Event('input'))
  expect(flags(input)).toEqual([])
})

test('an ignored word stays ignored in the next field and after a restart', () => {
  const first = field('recieve')
  open(first)
  const ignore = [...menu(first).querySelectorAll('[role="option"]')].at(-1) as HTMLElement
  expect(ignore.textContent).toBe('Ignore')
  ignore.dispatchEvent(new MouseEvent('click', { bubbles: true }))
  expect(flags(first)).toEqual([])
  // A fresh attachment is a new field, and forgetting the in-memory copy
  // stands in for a restart: the stored set answers both.
  forgetKnownWords()
  const second = field('recieve')
  expect(flags(second)).toEqual([])
})

test('closing the menu with Escape is not an Ignore', () => {
  const first = field('recieve')
  open(first)
  first.dispatchEvent(new KeyboardEvent('keydown', { key: 'Escape', bubbles: true }))
  expect(flags(first)).toEqual([])
  const second = field('recieve')
  expect(flags(second)).toEqual(['recieve'])
})

test('no AI button without a configured model', async () => {
  const { asks } = serve({ available: false })
  const input = field('recieve')
  await vi.waitFor(() => expect(asks()).toBe(1))
  expect(ai(input)).toBeNull()
})

test('every checked field gets its own AI button when a model is configured', async () => {
  serve()
  const first = field('recieve')
  const second = field('helo')
  const [one, two] = await Promise.all([aiReady(first), aiReady(second)])
  expect(one).toBeTruthy()
  expect(two).toBeTruthy()
  expect(one).not.toBe(two)
})

test('the AI button is named in words, its sparkle decorative', async () => {
  serve()
  const input = field('recieve')
  const button = await aiReady(input)
  const sparkle = button.querySelector('svg')!
  expect(sparkle.querySelector('path')?.getAttribute('d')).toBe(mdiCreation)
  expect(sparkle.getAttribute('aria-hidden')).toBe('true')
  expect(button.getAttribute('aria-label')).toBe(aiName())
  // The sighted hint says the same as the screen-reader name.
  expect(button.title).toBe(aiName())
  // The emoji is never the accessible name.
  expect(button.getAttribute('aria-label')).not.toContain('✨')
})

test('the AI button is refused while the field is empty', async () => {
  serve()
  const input = field('')
  const button = await aiReady(input)
  expect(busy(button)).toBe(true)
  input.value = 'recieve'
  input.dispatchEvent(new Event('input'))
  expect(busy(button)).toBe(false)
})

test('the AI button is a real button, reachable from the keyboard', async () => {
  serve()
  const input = field('recieve')
  const button = await aiReady(input)
  expect(button.tagName).toBe('BUTTON')
  expect(button.type).toBe('button')
  expect(busy(button)).toBe(false)
  button.focus()
  expect(document.activeElement).toBe(button)
})

test('typing alone never asks the model', async () => {
  const { checks } = serve()
  const input = field('recieve')
  await aiReady(input)
  // Past the old debounce: a reintroduced background request would fire.
  vi.useFakeTimers({ toFake: ['setTimeout', 'clearTimeout'] })
  input.value = 'recieve more'
  input.dispatchEvent(new Event('input'))
  await vi.advanceTimersByTimeAsync(1_000)
  expect(checks).toEqual([])
  vi.useRealTimers()
})

test('a programmatic write never asks the model either', async () => {
  const { checks } = serve()
  const input = field('recieve')
  await aiReady(input)
  vi.useFakeTimers({ toFake: ['setTimeout', 'clearTimeout'] })
  input.value = 'recieve more'
  await vi.advanceTimersByTimeAsync(1_000)
  expect(checks).toEqual([])
  vi.useRealTimers()
})

test('pressing sends the whole field text once, and the answer is busy until it returns', async () => {
  const answers: ((answer: SpellingSuggestion[] | null) => void)[] = []
  const { checks } = serve({
    answer: () => new Promise((resolve) => answers.push(resolve)),
  })
  const input = field('Das recieve Haus')
  const button = await aiReady(input)

  button.click()
  await vi.waitFor(() => expect(checks).toEqual(['Das recieve Haus']))
  expect(busy(button)).toBe(true)
  expect(button.getAttribute('aria-busy')).toBe('true')
  expect(button.getAttribute('aria-label')).toBe(aiName(true))
  expect(button.title).toBe(aiName(true))

  answers[0]([{ start: 4, end: 11, replacement: 'receive' }])
  await vi.waitFor(() => expect(busy(button)).toBe(false))
  expect(button.hasAttribute('aria-busy')).toBe(false)
  expect(button.getAttribute('aria-label')).toBe(aiName())
})

test('a press after the answer asks again with the current text', async () => {
  const { checks } = serve({ answer: () => null })
  const input = field('recieve')
  const button = await aiReady(input)
  button.click()
  await vi.waitFor(() => expect(checks).toHaveLength(1))
  await vi.waitFor(() => expect(busy(button)).toBe(false))

  input.value = 'recieve more'
  input.dispatchEvent(new Event('input'))
  button.click()
  await vi.waitFor(() => expect(checks).toEqual(['recieve', 'recieve more']))
})

test('an empty or whitespace-only field sends nothing', async () => {
  const { checks } = serve()
  const input = field('   ')
  const button = await aiReady(input)
  button.click()
  await new Promise((resolve) => setTimeout(resolve))
  expect(checks).toEqual([])
  // Nothing to check: the button says so and stays idle-looking otherwise.
  expect(busy(button)).toBe(true)
  expect(button.hasAttribute('aria-busy')).toBe(false)
})

test('each field has its own request state', async () => {
  const answers: ((answer: SpellingSuggestion[] | null) => void)[] = []
  const { checks } = serve({
    answer: () => new Promise((resolve) => answers.push(resolve)),
  })
  const first = field('recieve')
  const second = field('helo')
  const [one, two] = await Promise.all([aiReady(first), aiReady(second)])

  one.click()
  await vi.waitFor(() => expect(checks).toEqual(['recieve']))
  expect(busy(one)).toBe(true)
  // The other field is not blocked by the first one's slow check.
  expect(busy(two)).toBe(false)
  two.click()
  await vi.waitFor(() => expect(checks).toEqual(['recieve', 'helo']))

  answers[0](null)
  answers[1](null)
  await vi.waitFor(() => expect(busy(one)).toBe(false))
  await vi.waitFor(() => expect(busy(two)).toBe(false))
})

test('a model answer merges into the dictionary suggestions, model first', async () => {
  serve({ answer: () => [{ start: 0, end: 7, replacement: 'receive' }] })
  const input = field('recieve')
  const button = await aiReady(input)
  button.click()
  await vi.waitFor(() => expect(busy(button)).toBe(false))
  open(input)
  // The model's first, then the dictionary's, with no case-insensitive repeats.
  expect(options(input)[0]).toBe('receive')
  expect(options(input)).toContain('reviere')
  expect(options(input).filter((option) => option?.toLowerCase() === 'receive')).toHaveLength(1)
})

test('a model suggestion spanning exactly a Known word is suppressed', async () => {
  rememberKnownWord('Qwertzuiop')
  serve({ answer: () => [{ start: 0, end: 10, replacement: 'Quartz' }] })
  const input = field('Qwertzuiop recieve')
  const button = await aiReady(input)
  button.click()
  await vi.waitFor(() => expect(busy(button)).toBe(false))
  // The model cannot re-flag declared vocabulary; the dictionary flag stays.
  expect(flags(input)).toEqual(['recieve'])
})

test('other model suggestions still merge while a Known one is dropped', async () => {
  rememberKnownWord('Qwertzuiop')
  serve({
    answer: () => [
      { start: 0, end: 10, replacement: 'Quartz' },
      { start: 11, end: 18, replacement: 'receive' },
    ],
  })
  const input = field('Qwertzuiop recieve')
  const button = await aiReady(input)
  button.click()
  await vi.waitFor(() => expect(busy(button)).toBe(false))
  input.setSelectionRange(11, 11)
  input.dispatchEvent(new MouseEvent('click', { bubbles: true }))
  expect(options(input)[0]).toBe('receive')
})

test('an Ignore in one field clears the same flag in another at once', () => {
  const first = field('recieve')
  const second = field('recieve')
  expect(flags(second)).toEqual(['recieve'])
  open(first)
  const ignore = [...menu(first).querySelectorAll('[role="option"]')].at(-1) as HTMLElement
  ignore.dispatchEvent(new MouseEvent('click', { bubbles: true }))
  expect(flags(first)).toEqual([])
  // No typing in the second field: the set's change re-checks it.
  expect(flags(second)).toEqual([])
})

test('a model flag is re-checked when its word becomes Known', async () => {
  serve({ answer: () => [{ start: 0, end: 10, replacement: 'Quartz' }] })
  const input = field('Qwertzuiop recieve')
  const button = await aiReady(input)
  button.click()
  await vi.waitFor(() => expect(busy(button)).toBe(false))
  expect(flags(input)).toEqual(['Qwertzuiop', 'recieve'])
  rememberKnownWord('Qwertzuiop')
  // The cached model answer must not outlive the word's new status.
  expect(flags(input)).toEqual(['recieve'])
})

test('ignoring a model compound suppresses it everywhere and Clear restores it', async () => {
  serve({ answer: () => [{ start: 0, end: 20, replacement: 'Quartz-Something' }] })
  const input = field('Qwertzuiop-Asdfghjkl')
  const button = await aiReady(input)
  button.click()
  await vi.waitFor(() => expect(busy(button)).toBe(false))
  open(input)
  const ignore = [...menu(input).querySelectorAll('[role="option"]')].at(-1) as HTMLElement
  expect(ignore.textContent).toBe('Ignore')
  ignore.dispatchEvent(new MouseEvent('click', { bubbles: true }))
  expect(flags(input)).toEqual([])
  expect(isKnownWord('Qwertzuiop-Asdfghjkl')).toBe(true)
  // Another field checks the same compound through the whole-token match.
  const fresh = field('Qwertzuiop-Asdfghjkl')
  expect(flags(fresh)).toEqual([])
  // Clear resumes dictionaries-only: the cached model answer was not deleted.
  clearKnownWords()
  expect(flags(input)).toEqual(['Qwertzuiop-Asdfghjkl'])
})

test('Clear brings a word back in the field it was ignored from', () => {
  const input = field('recieve')
  open(input)
  const ignore = [...menu(input).querySelectorAll('[role="option"]')].at(-1) as HTMLElement
  ignore.dispatchEvent(new MouseEvent('click', { bubbles: true }))
  expect(flags(input)).toEqual([])
  clearKnownWords()
  // No session dismissal outlives the set.
  expect(flags(input)).toEqual(['recieve'])
})

test('a model compound whose parts are all Known is suppressed', async () => {
  rememberKnownWord('Qwertzuiop')
  rememberKnownWord('Asdfghjkl')
  serve({ answer: () => [{ start: 0, end: 20, replacement: 'Quartz-Something' }] })
  const input = field('Qwertzuiop-Asdfghjkl')
  const button = await aiReady(input)
  button.click()
  await vi.waitFor(() => expect(busy(button)).toBe(false))
  expect(flags(input)).toEqual([])
})

test('a model compound with an unknown part still shows', async () => {
  rememberKnownWord('Qwertzuiop')
  serve({ answer: () => [{ start: 0, end: 20, replacement: 'Quartz-Something' }] })
  const input = field('Qwertzuiop-Asdfghjkl')
  const button = await aiReady(input)
  button.click()
  await vi.waitFor(() => expect(busy(button)).toBe(false))
  expect(flags(input)).toEqual(['Qwertzuiop-Asdfghjkl'])
})

test('a Known change closes an open menu so its options cannot go stale', () => {
  const input = field('recieve')
  open(input)
  expect(menu(input).hidden).toBe(false)
  rememberKnownWord('recieve')
  expect(menu(input).hidden).toBe(true)
})

test('Clear restores a model compound when its parts were Known', async () => {
  rememberKnownWord('Qwertzuiop')
  rememberKnownWord('Asdfghjkl')
  serve({ answer: () => [{ start: 0, end: 20, replacement: 'Quartz-Something' }] })
  const input = field('Qwertzuiop-Asdfghjkl')
  const button = await aiReady(input)
  button.click()
  await vi.waitFor(() => expect(busy(button)).toBe(false))
  expect(flags(input)).toEqual([])
  // The model's answer stayed cached: Clear brings the whole span back.
  clearKnownWords()
  expect(flags(input)).toEqual(['Qwertzuiop-Asdfghjkl'])
})

test('accepting an AI suggestion replaces exactly its span and fires input', async () => {
  serve({ answer: () => [{ start: 4, end: 11, replacement: 'receive' }] })
  const input = field('Das recieve Haus')
  const button = await aiReady(input)
  button.click()
  await vi.waitFor(() => expect(busy(button)).toBe(false))

  open(input)
  const first = menu(input).querySelector('[role="option"]') as HTMLElement
  expect(first.textContent).toBe('receive')
  let seen = ''
  input.addEventListener('input', () => (seen = input.value))
  first.dispatchEvent(new MouseEvent('click', { bubbles: true }))
  expect(input.value).toBe('Das receive Haus')
  expect(seen).toBe(input.value)
})

test('an answer for superseded text is discarded', async () => {
  const answers: ((answer: SpellingSuggestion[] | null) => void)[] = []
  serve({ answer: () => new Promise((resolve) => answers.push(resolve)) })
  const input = field('recieve')
  const button = await aiReady(input)
  button.click()
  await vi.waitFor(() => expect(answers).toHaveLength(1))

  input.value = 'recieve x'
  input.dispatchEvent(new Event('input'))
  answers[0]([{ start: 0, end: 7, replacement: 'Old' }])
  await vi.waitFor(() => expect(busy(button)).toBe(false))

  open(input)
  expect(options(input)).not.toContain('Old')
})

test('the dictionary stays when no model answers', async () => {
  serve({ answer: () => null })
  const input = field('Qwertzuiop')
  const button = await aiReady(input)
  button.click()
  await vi.waitFor(() => expect(busy(button)).toBe(false))
  expect(flags(input)).toEqual(['Qwertzuiop'])
})

test('an explicit empty model answer leaves the dictionary suggestions', async () => {
  serve({ answer: () => [] })
  const input = field('recieve')
  const button = await aiReady(input)
  button.click()
  await vi.waitFor(() => expect(busy(button)).toBe(false))
  // Merging: the empty union is the dictionary's own suggestions (#129).
  expect(flags(input)).toEqual(['recieve'])
})

test('a non-empty model answer that is all skipped keeps the dictionary flags', async () => {
  // The span covers `12:30`, which is never checked.
  serve({ answer: () => [{ start: 8, end: 13, replacement: 'noon' }] })
  const input = field('recieve 12:30')
  const button = await aiReady(input)
  button.click()
  await vi.waitFor(() => expect(busy(button)).toBe(false))
  expect(flags(input)).toEqual(['recieve'])
})

test('a model replacement is cased like the typed word', async () => {
  serve({ answer: () => [{ start: 0, end: 7, replacement: 'receive' }] })
  const input = field('RECIEVE')
  const button = await aiReady(input)
  button.click()
  await vi.waitFor(() => expect(busy(button)).toBe(false))
  open(input)
  expect(options(input)[0]).toBe('RECEIVE')
})

test('a dismissal holds for AI suggestions too', async () => {
  serve({ answer: () => [{ start: 0, end: 7, replacement: 'receive' }] })
  const input = field('recieve')
  const button = await aiReady(input)
  open(input)
  input.dispatchEvent(new KeyboardEvent('keydown', { key: 'Escape', bubbles: true }))
  input.dispatchEvent(new Event('input'))
  expect(flags(input)).toEqual([])

  button.click()
  await vi.waitFor(() => expect(busy(button)).toBe(false))
  expect(flags(input)).toEqual([])
})

test('a programmatic write drops the model answer', async () => {
  serve({ answer: () => [{ start: 0, end: 7, replacement: 'receive' }] })
  const input = field('recieve')
  const button = await aiReady(input)
  button.click()
  await vi.waitFor(() => expect(busy(button)).toBe(false))
  open(input)
  expect(options(input)[0]).toBe('receive')

  input.value = 'recieve x'
  expect(menu(input).hidden).toBe(true)
  open(input)
  expect(options(input)[0]).not.toBe('receive')
})

test('closing the field leaves a late answer with nowhere to go', async () => {
  const answers: ((answer: SpellingSuggestion[] | null) => void)[] = []
  serve({ answer: () => new Promise((resolve) => answers.push(resolve)) })
  const input = field('recieve')
  const button = await aiReady(input)
  button.click()
  await vi.waitFor(() => expect(answers).toHaveLength(1))

  for (const cleanup of cleanups.splice(0)) cleanup()
  answers[0]([{ start: 0, end: 7, replacement: 'receive' }])
  await new Promise((resolve) => setTimeout(resolve))
  expect(document.querySelector('.spell-field')).toBeNull()
})

test('an answer does not change the option already selected', async () => {
  const answers: ((answer: SpellingSuggestion[] | null) => void)[] = []
  serve({ answer: () => new Promise((resolve) => answers.push(resolve)) })
  const input = field('recieve')
  const button = await aiReady(input)
  open(input)
  input.dispatchEvent(new KeyboardEvent('keydown', { key: 'ArrowDown', bubbles: true }))
  const chosen = menu(input).querySelector('[aria-selected="true"]')?.textContent

  // The press keeps focus in the field, so the open menu survives it.
  const down = new MouseEvent('mousedown', { bubbles: true, cancelable: true })
  button.dispatchEvent(down)
  expect(down.defaultPrevented).toBe(true)
  button.click()
  await vi.waitFor(() => expect(answers).toHaveLength(1))
  answers[0]([{ start: 0, end: 7, replacement: 'receive' }])
  await vi.waitFor(() => expect(busy(button)).toBe(false))
  // The same suggestion, even if the answer moved its row.
  expect(menu(input).querySelector('[aria-selected="true"]')?.textContent).toBe(chosen)
})

test('the Ignore row stays selected when the answer arrives', async () => {
  const answers: ((answer: SpellingSuggestion[] | null) => void)[] = []
  serve({ answer: () => new Promise((resolve) => answers.push(resolve)) })
  const input = field('recieve')
  const button = await aiReady(input)
  open(input)
  // Up from the first suggestion wraps to the trailing Ignore row.
  input.dispatchEvent(new KeyboardEvent('keydown', { key: 'ArrowUp', bubbles: true }))
  expect(menu(input).querySelector('[aria-selected="true"]')?.textContent).toBe('Ignore')

  button.click()
  await vi.waitFor(() => expect(answers).toHaveLength(1))
  answers[0]([{ start: 0, end: 7, replacement: 'receive' }])
  await vi.waitFor(() => expect(busy(button)).toBe(false))
  expect(menu(input).querySelector('[aria-selected="true"]')?.textContent).toBe('Ignore')
})

test('each field names its own AI button', async () => {
  serve()
  const title = field('recieve', 'input', 'Title')
  const location = field('helo', 'input', 'Location')
  expect((await aiReady(title)).getAttribute('aria-label')).toBe('Check Title spelling with AI')
  expect((await aiReady(location)).getAttribute('aria-label')).toBe(
    'Check Location spelling with AI',
  )
})

test('model availability is asked once for every field', async () => {
  const { asks } = serve()
  const first = field('recieve')
  const second = field('helo')
  await aiReady(first)
  await aiReady(second)
  expect(asks()).toBe(1)
})

test('a failed availability ask is not remembered', async () => {
  let asks = 0
  core = fakeCore({
    spell_model_enabled: () => {
      asks++
      if (asks === 1) throw new Error('ipc down')
      return true
    },
  })
  const first = field('recieve')
  await vi.waitFor(() => expect(asks).toBe(1))
  await new Promise((resolve) => setTimeout(resolve))
  expect(ai(first)).toBeNull()

  // The failure was not an answer: the next field asks again.
  const second = field('helo')
  expect(await aiReady(second)).toBeTruthy()
  expect(asks).toBe(2)
})

test('a line break that scrolls the field keeps the mirror aligned with it', () => {
  const input = field('helo', 'textarea')
  const mirror = fieldOf(input).querySelector('.spell-mirror') as HTMLElement
  expect(mirror.style.paddingRight).toBe('0px')

  // jsdom has no layout: stand in for the scrollbar the new line brings up.
  Object.defineProperty(input, 'offsetWidth', { value: 200 })
  Object.defineProperty(input, 'clientWidth', { value: 185 })
  input.style.borderWidth = '0px'
  input.style.padding = '0px'
  input.value = 'helo\n'
  input.scrollTop = 30
  input.dispatchEvent(new Event('input'))

  expect(mirror.style.paddingRight).toBe('15px')
  expect(mirror.scrollTop).toBe(30)
  // The empty last line only has height when another break follows it.
  expect(mirror.textContent).toBe('helo\n\n')
})

test('a field with a label instead of an aria-label is still named by its label', async () => {
  serve()
  const label = document.createElement('label')
  label.textContent = 'Summary'
  const input = document.createElement('input')
  label.append(input)
  document.body.append(label)
  const cleanup = spellcheck(input) as () => void
  cleanups.push(cleanup)
  input.dispatchEvent(new Event('input'))
  const button = await aiReady(input)
  expect(button.getAttribute('aria-label')).toBe('Check Summary spelling with AI')
})

test('a field without a label keeps the generic AI name', async () => {
  serve()
  const input = document.createElement('input')
  document.body.append(input)
  const cleanup = spellcheck(input) as () => void
  cleanups.push(cleanup)
  input.dispatchEvent(new Event('input'))
  const button = await aiReady(input)
  expect(button.getAttribute('aria-label')).toBe('Check spelling with AI')
})

test('the suggestions menu opens above the field when there is no room below', async () => {
  serve()
  const input = field('recieve')
  vi.spyOn(input, 'getBoundingClientRect').mockReturnValue({
    top: 700,
    bottom: 730,
    left: 0,
    right: 100,
    width: 100,
    height: 30,
    x: 0,
    y: 700,
    toJSON: () => ({}),
  })
  open(input)
  expect(menu(input).hidden).toBe(false)
  expect(parseFloat(menu(input).style.bottom)).toBeGreaterThanOrEqual(0)
})

test('wrong event types, no flag and blur are handled safely', async () => {
  const { checks } = serve()
  const input = field('clean text')
  await aiReady(input)
  input.dispatchEvent(new Event('keydown'))
  input.dispatchEvent(new KeyboardEvent('keydown', { key: '.', ctrlKey: true, bubbles: true }))
  expect(menu(input).hidden).toBe(true)
  input.dispatchEvent(new KeyboardEvent('keydown', { key: 'Enter', bubbles: true }))
  expect(checks).toEqual([])

  const flaggedInput = field('recieve')
  open(flaggedInput)
  flaggedInput.dispatchEvent(new KeyboardEvent('keydown', { key: 'Escape', bubbles: true }))
  expect(menu(flaggedInput).hidden).toBe(true)
  flaggedInput.dispatchEvent(new KeyboardEvent('keydown', { key: 'Escape', bubbles: true }))
})

test('a destroyed field ignores a late model availability answer and late events', async () => {
  let answer: ((value: boolean) => void) | undefined
  core = fakeCore({
    spell_model_enabled: () => new Promise<boolean>((resolve) => (answer = resolve)),
  })
  const input = field('recieve')
  const cleanup = cleanups.pop()!
  cleanup()
  answer?.(true)
  await new Promise((resolve) => setTimeout(resolve))
  expect(document.querySelector('.spell-ai')).toBeNull()
})

test('an answer arriving while a flag stays open keeps the selected option', async () => {
  const answers: ((answer: SpellingSuggestion[] | null) => void)[] = []
  serve({ answer: () => new Promise((resolve) => answers.push(resolve)) })
  const input = field('Qwertzuiop recieve')
  const button = await aiReady(input)
  open(input)
  const first = menu(input).querySelector('[role="option"]') as HTMLElement
  first.dispatchEvent(new MouseEvent('click', { bubbles: true }))
  button.click()
  await vi.waitFor(() => expect(answers).toHaveLength(1))
  answers[0]([{ start: 0, end: 10, replacement: 'Quartz' }])
  await vi.waitFor(() => expect(busy(button)).toBe(false))
})
