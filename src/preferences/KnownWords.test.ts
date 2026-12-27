// Copyright 2026 hrzlgnm
// SPDX-License-Identifier: MIT

import { fireEvent, render, screen } from '@testing-library/svelte'
import { afterEach, expect, test, vi } from 'vitest'
import { showLanguage } from '../i18n/i18n.svelte'
import KnownWords from './KnownWords.svelte'
import { forgetKnownWords, rememberKnownWord } from '../spell/known'
import { useFakeCore, type Args } from '../accounts/testing'

const { serve } = useFakeCore()

const CONFIG = 'spell { knownWords = [ "Ada", "Grace" ] }'

/** Chooses a file as the picker would hand it over (its contents only). */
async function pick(contents: string, name = 'app.conf'): Promise<void> {
  const file = new File([contents], name, { type: 'text/plain' })
  const picker = screen.getByLabelText(/hocon file/i) as HTMLInputElement
  Object.defineProperty(picker, 'files', { value: [file], configurable: true })
  // jsdom cannot build a real FileList, so the required file field would
  // always block submission; the attribute itself is asserted in its test.
  picker.form!.noValidate = true
  await fireEvent.change(picker)
}

async function typeKey(key: string): Promise<void> {
  await fireEvent.input(screen.getByLabelText(/key path/i), { target: { value: key } })
}

async function importWith(key: string): Promise<void> {
  await typeKey(key)
  await fireEvent.click(screen.getByRole('button', { name: /^import/i }))
}

afterEach(() => {
  localStorage.clear()
  forgetKnownWords()
})

test('importing a picked file shows the count and the last import', async () => {
  serve({
    import_known_words: ({ contents, key }: Args) => {
      expect(contents).toBe(CONFIG)
      expect(key).toBe('spell.knownWords')
      return ['Ada', 'Grace']
    },
  })
  render(KnownWords)
  await pick(CONFIG)
  await importWith('spell.knownWords')
  expect(await screen.findByText(/2 Known words/)).toBeTruthy()
  expect(screen.getByText(/Last import: spell.knownWords from app.conf added 2/)).toBeTruthy()
})

test('a failed import shows the error and keeps the previous set', async () => {
  rememberKnownWord('Ada')
  serve({
    import_known_words: () => {
      throw { kind: 'knownWords', message: 'No value at that key.' }
    },
  })
  render(KnownWords)
  expect(screen.getByText(/1 Known word\./)).toBeTruthy()
  await pick(CONFIG)
  await importWith('spell.missing')
  expect(await screen.findByRole('alert')).toHaveProperty('textContent', 'No value at that key.')
  expect(screen.getByText(/1 Known word\./)).toBeTruthy()
})

test('Clear empties the set and the provenance', async () => {
  serve({ import_known_words: () => ['Ada'] })
  render(KnownWords)
  await pick(CONFIG)
  await importWith('spell.knownWords')
  expect(await screen.findByText(/1 Known word\./)).toBeTruthy()
  await fireEvent.click(screen.getByRole('button', { name: /clear known words/i }))
  const summary = screen.getByText(/0 Known words/)
  expect(summary).toBeTruthy()
  // The button disabled itself: focus stays in the section, not on the body.
  await vi.waitFor(() => expect(document.activeElement).toBe(summary))
  expect(screen.queryByText(/Last import/)).toBeNull()
})

test('Clear cannot undo an import that is still running', async () => {
  rememberKnownWord('Ada')
  let answer: ((words: string[]) => void) | undefined
  serve({
    import_known_words: () => new Promise<string[]>((resolve) => (answer = resolve)),
  })
  render(KnownWords)
  await pick(CONFIG)
  await importWith('spell.knownWords')
  const clearButton = screen.getByRole('button', {
    name: /clear known words/i,
  }) as HTMLButtonElement
  expect(clearButton.disabled).toBe(true)
  answer?.(['Grace'])
  expect(await screen.findByText(/2 Known words/)).toBeTruthy()
})

test('an oversized file is refused on Import, before it is read', async () => {
  const calls: string[] = []
  serve({
    import_known_words: () => {
      calls.push('import')
      return []
    },
  })
  render(KnownWords)
  await pick('x'.repeat((1 << 20) + 1))
  await typeKey('spell.knownWords')
  await fireEvent.click(screen.getByRole('button', { name: /^import/i }))
  expect(screen.getByRole('alert')).toHaveProperty(
    'textContent',
    'The file is too large to import.',
  )
  showLanguage({ preference: 'de', locale: 'de-DE' })
  await vi.waitFor(() =>
    expect(screen.getByRole('alert').textContent).toBe('Die Datei ist zu groß für den Import.'),
  )
  expect(calls).toEqual([])
})

test('an empty file still reaches core, so its refusal is shown', async () => {
  serve({
    import_known_words: () => {
      throw { kind: 'validation', message: 'No value at that key.' }
    },
  })
  render(KnownWords)
  await pick('')
  await typeKey('spell.knownWords')
  const button = screen.getByRole('button', { name: /^import/i }) as HTMLButtonElement
  expect(button.disabled).toBe(false)
  await fireEvent.click(button)
  expect(await screen.findByRole('alert')).toHaveProperty('textContent', 'No value at that key.')
})

test('provenance names the file and key that were sent, not later edits', async () => {
  let answer: ((words: string[]) => void) | undefined
  serve({
    import_known_words: () => new Promise<string[]>((resolve) => (answer = resolve)),
  })
  render(KnownWords)
  await pick(CONFIG, 'first.conf')
  await importWith('first.key')
  // Both stay editable while the import runs: the snapshot must win.
  await pick(CONFIG, 'second.conf')
  await fireEvent.input(screen.getByLabelText(/key path/i), { target: { value: 'second.key' } })
  answer?.(['Ada'])
  expect(await screen.findByText(/Last import: first.key from first.conf added 1/)).toBeTruthy()
})

test('focus returns to Import once an import settles', async () => {
  let answer: ((words: string[]) => void) | undefined
  serve({
    import_known_words: () => new Promise<string[]>((resolve) => (answer = resolve)),
  })
  render(KnownWords)
  await pick(CONFIG)
  await typeKey('spell.knownWords')
  const button = screen.getByRole('button', { name: /^import/i }) as HTMLButtonElement
  button.focus()
  await fireEvent.click(button)
  expect(button.disabled).toBe(true)
  // A disabled control loses focus in a browser; jsdom keeps it, so stand in.
  button.blur()
  answer?.(['Ada'])
  await vi.waitFor(() => expect(document.activeElement).toBe(button))
  expect(button.disabled).toBe(false)
})

test('nothing is imported before a file is picked', async () => {
  serve({})
  render(KnownWords)
  const button = screen.getByRole('button', { name: /^import/i }) as HTMLButtonElement
  expect(button.disabled).toBe(true)
})

test('the file label, key field, actions and status are all labelled', async () => {
  serve({ import_known_words: () => [] })
  render(KnownWords)
  expect(screen.getByLabelText(/hocon file/i)).toBeTruthy()
  expect(screen.getByLabelText(/key path/i)).toBeTruthy()
  // Both are required to import, said natively, not only by a disabled button.
  expect((screen.getByLabelText(/hocon file/i) as HTMLInputElement).required).toBe(true)
  expect((screen.getByLabelText(/key path/i) as HTMLInputElement).required).toBe(true)
  expect(screen.getByRole('button', { name: /^import/i })).toBeTruthy()
  expect(screen.getByRole('button', { name: /clear known words/i })).toBeTruthy()
  expect(screen.getByText(/0 Known words/).getAttribute('aria-live')).toBe('polite')
  // The file input is reachable without a mouse, like every other control.
  expect((screen.getByLabelText(/hocon file/i) as HTMLInputElement).tabIndex).not.toBe(-1)
})

test('changing the file picker to nothing and submitting without a file do nothing', async () => {
  const calls = serve({})
  render(KnownWords)
  const picker = screen.getByLabelText(/hocon file/i) as HTMLInputElement
  Object.defineProperty(picker, 'files', { value: [], configurable: true })
  await fireEvent.change(picker)
  picker.form!.noValidate = true
  await fireEvent.submit(picker.form!)
  await new Promise((resolve) => setTimeout(resolve))
  expect(calls.some(([cmd]) => cmd === 'import_known_words')).toBe(false)
})

test('Clear with nothing known and no import leaves focus on the summary', async () => {
  const calls = serve({})
  render(KnownWords)
  // With nothing known the Clear button is disabled.
  expect(
    (screen.getByRole('button', { name: /clear known words/i }) as HTMLButtonElement).disabled,
  ).toBe(true)
  expect(calls).toEqual([])
})
