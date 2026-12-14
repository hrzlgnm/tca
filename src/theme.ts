// Copyright 2026 hrzlgnm
// SPDX-License-Identifier: MIT

// Light and dark follow the system until the user picks one (`d`); the
// pick is a view preference, kept in localStorage (ADR 0007).

export type Theme = 'light' | 'dark'

const KEY = 'tca.theme'

const root = () => document.documentElement

/** The theme showing: the user's pick, else the system's. */
export function currentTheme(): Theme {
  const picked = root().dataset.theme
  if (picked === 'light' || picked === 'dark') return picked
  return window.matchMedia?.('(prefers-color-scheme: dark)').matches ? 'dark' : 'light'
}

/** Puts back the theme the user picked last time, if any. */
export function restoreTheme() {
  let saved: string | null = null
  try {
    saved = localStorage.getItem(KEY)
  } catch {
    // Storage refused: the system's theme it is.
  }
  if (saved === 'light' || saved === 'dark') root().dataset.theme = saved
}

/** Switches to the other theme and keeps the pick. */
export function toggleTheme(): Theme {
  const next: Theme = currentTheme() === 'dark' ? 'light' : 'dark'
  root().dataset.theme = next
  try {
    localStorage.setItem(KEY, next)
  } catch {
    // Storage refused: the pick holds until the app closes.
  }
  return next
}
