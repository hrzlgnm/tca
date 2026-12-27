// Copyright 2026 hrzlgnm
// SPDX-License-Identifier: MIT

import { cleanup, fireEvent, render, screen, waitFor } from '@testing-library/svelte'
import { expect, test } from 'vitest'
import Settings from '../Settings.svelte'
import { useFakeCore, type Args } from '../accounts/testing'
import type { LanguagePreference, LanguageState } from '../contract'
import { followLanguage } from '../i18n/i18n.svelte'

const { serve, core } = useFakeCore()

const LOCALES = { system: 'en-GB', en: 'en-GB', de: 'de-DE' }

/** A shell that remembers the language, as the store does. */
function shell() {
  let state: LanguageState = { preference: 'system', locale: 'en-GB' }
  return serve({
    get_language: () => state,
    set_language: (args: Args) => {
      const chosen = args.preference as LanguagePreference
      state = { preference: chosen, locale: LOCALES[chosen] }
      return state
    },
  })
}

const picker = (name = 'Language') => screen.getByRole('combobox', { name })
async function choose(option: string, name = 'Language') {
  await fireEvent.click(picker(name))
  await fireEvent.click(await screen.findByRole('option', { name: option }))
}

test('the languages are offered by their own names, System first', async () => {
  shell()
  render(Settings)
  expect(picker().textContent).toContain('System')
  await fireEvent.click(picker())
  expect(screen.getAllByRole('option').map((option) => option.textContent?.trim())).toEqual([
    'System',
    'English',
    'Deutsch',
  ])
})

test('a choice applies at once to the open Settings, and survives a restart', async () => {
  const calls = shell()
  render(Settings)
  await choose('Deutsch')
  expect(await screen.findByRole('heading', { name: 'Sprache' })).toBeTruthy()
  expect(screen.getAllByRole('tab').map((tab) => tab.textContent?.trim())).toEqual([
    'Allgemein',
    'Konten',
    'Gelernte Kontakte',
  ])
  expect(
    screen.getByRole('checkbox', { name: 'Bei Erinnerungen einen Ton abspielen' }),
  ).toBeTruthy()
  expect(picker('Sprache').textContent).toContain('Deutsch')
  expect(document.documentElement.lang).toBe('de')
  const writes = calls.filter(([command]) => /^(set|update|create|delete|sync)_/.test(command))
  expect(writes).toEqual([['set_language', { preference: 'de' }]])

  cleanup()
  const stop = await followLanguage()
  render(Settings)
  expect(picker('Sprache').textContent).toContain('Deutsch')
  await choose('English', 'Sprache')
  expect(await screen.findByRole('heading', { name: 'Language' })).toBeTruthy()
  stop()
})

test('a failed save says so and changes no language', async () => {
  serve({
    set_language: () => {
      throw { kind: 'store', message: 'the store is busy', tried: [] }
    },
  })
  render(Settings)
  await choose('Deutsch')
  expect(await screen.findByRole('alert')).toHaveProperty('textContent', 'the store is busy')
  await waitFor(() => expect(picker().textContent).toContain('System'))
  expect(screen.getByRole('heading', { name: 'Language' })).toBeTruthy()
})

test('a change from elsewhere relabels the open tab without leaving it', async () => {
  shell()
  const stop = await followLanguage()
  render(Settings)
  await fireEvent.click(screen.getByRole('tab', { name: 'Accounts' }))
  await core().emit('languageChanged', { preference: 'de', locale: 'de-DE' })
  expect(await screen.findByRole('heading', { name: 'Konten' })).toBeTruthy()
  expect(screen.getByRole('tab', { name: 'Konten' }).getAttribute('aria-selected')).toBe('true')
  expect(screen.getByRole('heading', { name: 'Abonnements' })).toBeTruthy()
  expect(screen.getByRole('heading', { name: 'Zeiterfassung' })).toBeTruthy()
  expect(screen.getByLabelText('Kalender per E-Mail-Adresse oder Server hinzufügen')).toBeTruthy()
  stop()
})

test('a choice made while one is being saved is dropped', async () => {
  let settle = () => {}
  const calls = serve({
    set_language: async () => {
      await new Promise<void>((resolve) => (settle = resolve))
      return { preference: 'de', locale: 'de-DE' }
    },
  })
  render(Settings)
  await choose('Deutsch')
  await choose('English')
  expect(picker().textContent).toContain('Deutsch')
  settle()
  expect(await screen.findByRole('heading', { name: 'Sprache' })).toBeTruthy()
  expect(calls.filter(([command]) => command === 'set_language')).toHaveLength(1)
})
