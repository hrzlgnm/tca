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

test('a stored valid theme is restored and an unknown one is ignored', () => {
  localStorage.setItem('tca.theme', 'dark')
  restoreTheme()
  expect(document.documentElement.dataset.theme).toBe('dark')
  localStorage.setItem('tca.theme', 'bogus')
  delete document.documentElement.dataset.theme
  restoreTheme()
  expect(document.documentElement.dataset.theme).toBeUndefined()
})

test('the system theme is read from matchMedia when nothing was picked', async () => {
  const { currentTheme } = await import('./theme')
  window.matchMedia = (() => ({ matches: true })) as unknown as typeof window.matchMedia
  expect(currentTheme()).toBe('dark')
  window.matchMedia = (() => ({ matches: false })) as unknown as typeof window.matchMedia
  expect(currentTheme()).toBe('light')
})
