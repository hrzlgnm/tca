// Copyright 2026 hrzlgnm
// SPDX-License-Identifier: MIT

import { afterEach, expect, test } from 'vitest'
import { wrapTab } from './focus'

afterEach(() => document.body.replaceChildren())

test('Tab wraps between the ends it reaches, past buttons out of its order', () => {
  document.body.innerHTML = `<div>
    <button tabindex="-1">before</button>
    <button id="first">first</button>
    <button id="last">last</button>
    <button tabindex="-1">after</button>
    <button disabled>disabled</button>
  </div>`
  document.querySelector('div')!.addEventListener('keydown', wrapTab)
  const [first, last] = ['first', 'last'].map((id) => document.getElementById(id)!)
  const tab = (from: HTMLElement, shiftKey: boolean) => {
    from.focus()
    from.dispatchEvent(new KeyboardEvent('keydown', { key: 'Tab', shiftKey, bubbles: true }))
    return document.activeElement
  }
  expect(tab(last, false)).toBe(first)
  expect(tab(first, true)).toBe(last)
})
