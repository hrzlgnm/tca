// Copyright 2026 hrzlgnm
// SPDX-License-Identifier: MIT

import { afterEach, beforeEach, describe, expect, test } from 'vitest'
import { installDragGuard } from './drag-guard'

const DRAG_EVENTS = ['dragenter', 'dragover', 'drop']

let uninstall: () => void
beforeEach(() => {
  uninstall = installDragGuard()
})
afterEach(() => {
  uninstall()
  document.body.innerHTML = ''
})

/** Drags `types` over the element matching `selector`; whether the page
 * cancelled the event. jsdom has no DataTransfer, so one is attached. */
function cancelled(
  type: string,
  html: string,
  selector: string,
  types = ['text/plain'],
  uris = '',
) {
  document.body.innerHTML = html
  const event = new Event(type, { bubbles: true, cancelable: true })
  Object.defineProperty(event, 'dataTransfer', {
    value: { types, dropEffect: 'copy', getData: () => uris },
  })
  document.querySelector(selector)!.dispatchEvent(event)
  return event.defaultPrevented
}

describe.each(DRAG_EVENTS)('%s', (type) => {
  test.each([
    ['the calendar grid', '<div class="grid"><button id="t">Standup</button></div>'],
    ['a select', '<select id="t"><option>Work</option></select>'],
    ['a checkbox', '<input id="t" type="checkbox">'],
    ['a disabled field', '<input id="t" disabled>'],
    ['a read-only field', '<textarea id="t" readonly></textarea>'],
    [
      'an island that is not editable',
      '<p contenteditable><b id="t" contenteditable="false">x</b></p>',
    ],
  ])('is cancelled on %s', (_name, html) => {
    expect(cancelled(type, html, '#t')).toBe(true)
  })

  test.each([
    ['a text field', '<input id="t">'],
    ['a URL field', '<input id="t" type="url">'],
    ['a password field', '<input id="t" type="password">'],
    ['a textarea', '<textarea id="t"></textarea>'],
    ['content-editable text', '<p contenteditable="true"><b id="t">x</b></p>'],
  ])('is left alone on %s', (_name, html) => {
    expect(cancelled(type, html, '#t')).toBe(false)
  })

  test('a file is cancelled even on a text field', () => {
    expect(cancelled(type, '<input id="t">', '#t', ['text/uri-list', 'Files'])).toBe(true)
  })
})

// WebKitGTK lists a file as a URI, not under `Files`, and withholds the URI.
test.each([
  ['a file, whose URI is withheld,', '', true],
  ['a file URI', 'file:///home/me/notes.ics\r\n', true],
  ['a link', 'https://example.org/\r\n', false],
])('%s dropped on a text field', (_name, uris, expected) => {
  expect(cancelled('drop', '<input id="t">', '#t', ['text/uri-list'], uris)).toBe(expected)
})

test('a URI still being dragged over a text field may yet be a link', () => {
  expect(cancelled('dragover', '<input id="t">', '#t', ['text/uri-list'])).toBe(false)
})

test('a component that stops propagation cannot let a drop through', () => {
  document.body.innerHTML = '<div id="t"></div>'
  const target = document.querySelector('#t')!
  target.addEventListener('drop', (event) => event.stopPropagation())
  const event = new Event('drop', { bubbles: true, cancelable: true })
  target.dispatchEvent(event)
  expect(event.defaultPrevented).toBe(true)
})

test('pointer events, which the week view drags Events with, are never cancelled', () => {
  for (const type of ['pointerdown', 'pointermove', 'pointerup']) {
    expect(cancelled(type, '<div id="t"></div>', '#t')).toBe(false)
  }
})

test('a drag over the document itself is cancelled', () => {
  const event = new Event('drop', { bubbles: true, cancelable: true })
  document.dispatchEvent(event)
  expect(event.defaultPrevented).toBe(true)
})

test('dragging over text nodes and editable hosts follows the host', () => {
  document.body.innerHTML = '<div id="host" contenteditable="true"><span id="child">x</span></div>'
  const text = document.getElementById('child')!.firstChild!
  const event = new Event('dragenter', { bubbles: true, cancelable: true })
  text.dispatchEvent(event)
  expect(event.defaultPrevented).toBe(false)
})
