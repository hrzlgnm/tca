// Copyright 2026 hrzlgnm
// SPDX-License-Identifier: MIT

import { cleanup, fireEvent, render, screen } from '@testing-library/svelte'
import { afterEach, expect, onTestFinished, test, vi } from 'vitest'
import type { Scope } from '../contract'
import ScopePrompt from './ScopePrompt.svelte'

afterEach(() => cleanup())

function renderPrompt(available?: Scope[]) {
  const onpick = vi.fn()
  const oncancel = vi.fn()
  const view = render(ScopePrompt, {
    props: { title: 'Apply to', available, onpick, oncancel },
  })
  const listbox = screen.getByRole('listbox', { name: 'Apply to' })
  return { ...view, listbox, onpick, oncancel }
}

test('offers every available scope, numbered as offered', () => {
  renderPrompt()
  const options = screen.getAllByRole('option')
  expect(options.map((option) => option.textContent?.trim())).toEqual([
    'This one1',
    'This and following2',
    'All3',
  ])
  expect(options[0].getAttribute('aria-selected')).toBe('true')
})

test('arrow keys move and wrap, mouse moves and clicks, Enter picks', async () => {
  const { listbox, onpick } = renderPrompt()
  await fireEvent.keyDown(listbox, { key: 'ArrowDown' })
  expect(screen.getAllByRole('option')[1].getAttribute('aria-selected')).toBe('true')
  await fireEvent.keyDown(listbox, { key: 'ArrowDown' })
  await fireEvent.keyDown(listbox, { key: 'ArrowDown' })
  expect(screen.getAllByRole('option')[0].getAttribute('aria-selected')).toBe('true')
  await fireEvent.keyDown(listbox, { key: 'ArrowUp' })
  expect(screen.getAllByRole('option')[2].getAttribute('aria-selected')).toBe('true')

  await fireEvent.mouseEnter(screen.getAllByRole('option')[1])
  expect(screen.getAllByRole('option')[1].getAttribute('aria-selected')).toBe('true')
  await fireEvent.keyDown(listbox, { key: 'Enter' })
  expect(onpick).toHaveBeenLastCalledWith('thisAndFollowing')

  await fireEvent.click(screen.getAllByRole('option')[2])
  expect(onpick).toHaveBeenLastCalledWith('all')
})

test('digits pick only offered scopes; Escape cancels; unavailable scopes stay out', async () => {
  const { listbox, onpick, oncancel } = renderPrompt(['thisOne', 'all'])
  const options = screen.getAllByRole('option')
  expect(options).toHaveLength(2)
  expect(options.map((option) => option.textContent?.trim())).toEqual(['This one1', 'All2'])

  await fireEvent.keyDown(listbox, { key: '2' })
  expect(onpick).toHaveBeenLastCalledWith('all')
  await fireEvent.keyDown(listbox, { key: '9' })
  expect(onpick).toHaveBeenCalledTimes(1)
  await fireEvent.keyDown(listbox, { key: 'Escape' })
  expect(oncancel).toHaveBeenCalledTimes(1)
})

test('keys stay inside the prompt, and Tab does not leave it', async () => {
  const { listbox } = renderPrompt()
  const seen = vi.fn()
  window.addEventListener('keydown', seen)
  onTestFinished(() => window.removeEventListener('keydown', seen))
  const tab = new KeyboardEvent('keydown', { key: 'Tab', bubbles: true, cancelable: true })
  listbox.dispatchEvent(tab)
  expect(tab.defaultPrevented).toBe(true)
  expect(seen).not.toHaveBeenCalled()
})

test('an unknown key stops at the prompt without preventing its default', async () => {
  const { listbox } = renderPrompt()
  const seen = vi.fn()
  window.addEventListener('keydown', seen)
  onTestFinished(() => window.removeEventListener('keydown', seen))
  const key = new KeyboardEvent('keydown', { key: 'q', bubbles: true, cancelable: true })
  listbox.dispatchEvent(key)
  expect(key.defaultPrevented).toBe(false)
  expect(seen).not.toHaveBeenCalled()
})
