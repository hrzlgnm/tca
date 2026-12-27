// Copyright 2026 hrzlgnm
// SPDX-License-Identifier: MIT

import { afterEach, expect, test } from 'vitest'
import { wrapTab } from './focus'

afterEach(() => document.body.replaceChildren())

/** Shows a dialog of `content`, and answers where a Tab pressed on an element
 * leaves the focus: on the element itself where the browser is to move it. */
function dialogOf(content: string) {
  document.body.innerHTML = `<div id="dialog" tabindex="-1">${content}</div>`
  const element = (id: string) => document.getElementById(id)!
  element('dialog').addEventListener('keydown', wrapTab)
  return (from: string, shiftKey = false) => {
    element(from).focus()
    element(from).dispatchEvent(
      new KeyboardEvent('keydown', { key: 'Tab', shiftKey, bubbles: true }),
    )
    return document.activeElement?.id
  }
}

test('Tab wraps between the ends it reaches, past buttons out of its order', () => {
  const tab = dialogOf(`
    <button tabindex="-1">before</button>
    <button id="first">first</button>
    <button id="last">last</button>
    <button tabindex="-1">after</button>
    <button disabled>disabled</button>`)
  expect(tab('last')).toBe('first')
  expect(tab('first', true)).toBe('last')
})

test('Tab goes on from a focused text between two stops', () => {
  const tab = dialogOf(`
    <button id="first">first</button>
    <p id="text" tabindex="-1">text</p>
    <button id="last">last</button>`)
  expect(tab('text')).toBe('text')
  expect(tab('text', true)).toBe('text')
})

test('Tab wraps from a focused text past the last stop', () => {
  const tab = dialogOf(`
    <button id="first">first</button>
    <button id="last">last</button>
    <p id="text" tabindex="-1">text</p>`)
  expect(tab('text')).toBe('first')
  expect(tab('text', true)).toBe('text')
})

test('Tab on the dialog itself goes to an end', () => {
  const tab = dialogOf(`
    <button id="first">first</button>
    <button id="last">last</button>`)
  expect(tab('dialog')).toBe('first')
  expect(tab('dialog', true)).toBe('last')
})

test('Tab in a dialog with no stops is left to the browser', () => {
  document.body.innerHTML = '<div id="dialog" tabindex="-1"><span>nothing</span></div>'
  const dialog = document.getElementById('dialog')!
  dialog.addEventListener('keydown', wrapTab)
  const event = new KeyboardEvent('keydown', { key: 'Tab', bubbles: true, cancelable: true })
  dialog.dispatchEvent(event)
  expect(event.defaultPrevented).toBe(false)
  const notTab = new KeyboardEvent('keydown', { key: 'x', bubbles: true, cancelable: true })
  dialog.dispatchEvent(notTab)
  expect(notTab.defaultPrevented).toBe(false)
})
