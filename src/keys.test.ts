// Copyright 2026 hrzlgnm
// SPDX-License-Identifier: MIT

import { expect, test } from 'vitest'
import { redoChord, undoChord } from './keys'

const press = (key: string, code: string) =>
  undoChord.match(new KeyboardEvent('keydown', { key, code, ctrlKey: true }))

test('Undo is the key that types z, or on a layout without one the key in its place', () => {
  expect(press('z', 'KeyZ')).toBe(true)
  expect(press('я', 'KeyZ')).toBe(true)
  // QWERTZ: the letters changed places.
  expect(press('z', 'KeyY')).toBe(true)
  expect(press('y', 'KeyZ')).toBe(false)
  expect(press(';', 'KeyZ')).toBe(false)
})

test('Redo is the same key with Shift', () => {
  const shifted = (key: string, code: string) =>
    new KeyboardEvent('keydown', { key, code, ctrlKey: true, shiftKey: true })
  expect(redoChord.match(shifted('Z', 'KeyZ'))).toBe(true)
  expect(redoChord.match(shifted('Я', 'KeyZ'))).toBe(true)
  expect(redoChord.match(shifted('Y', 'KeyZ'))).toBe(false)
  expect(undoChord.match(shifted('Я', 'KeyZ'))).toBe(false)
})
