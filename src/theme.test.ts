// Copyright 2026 hrzlgnm
// SPDX-License-Identifier: MIT

import { afterEach, expect, test, vi } from 'vitest'
import { restoreTheme, toggleTheme } from './theme'

afterEach(() => {
  vi.restoreAllMocks()
  delete document.documentElement.dataset.theme
})

test('a storage that refuses access never stops the theme', () => {
  vi.spyOn(Storage.prototype, 'getItem').mockImplementation(() => {
    throw new DOMException('denied', 'SecurityError')
  })
  vi.spyOn(Storage.prototype, 'setItem').mockImplementation(() => {
    throw new DOMException('denied', 'SecurityError')
  })
  window.matchMedia = (() => ({ matches: false })) as unknown as typeof window.matchMedia

  expect(() => restoreTheme()).not.toThrow()
  expect(toggleTheme()).toBe('dark')
  expect(document.documentElement.dataset.theme).toBe('dark')
})
