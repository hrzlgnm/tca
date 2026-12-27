// Copyright 2026 hrzlgnm
// SPDX-License-Identifier: MIT

import { fireEvent, render, screen } from '@testing-library/svelte'
import { expect, test, vi } from 'vitest'
import { showLanguage } from '../i18n/i18n.svelte'
import ReminderSound from './ReminderSound.svelte'
import { useFakeCore } from '../accounts/testing'

const { serve } = useFakeCore()

const toggle = () =>
  screen.getByRole('checkbox', { name: /play a sound for reminders/i }) as HTMLInputElement

test('the switch reflects the stored value', async () => {
  serve({ get_reminder_sound: false })
  render(ReminderSound)
  // Mixed until the read lands: it never claims a definite on up front.
  expect(toggle().indeterminate).toBe(true)
  await vi.waitFor(() => expect(toggle().checked).toBe(false))
  expect(toggle().indeterminate).toBe(false)
})

test('a click saves the new value and announces it', async () => {
  // Start muted, so the wait below can only pass once the stored value was
  // read: the default switch is already on.
  const calls = serve({ get_reminder_sound: false, set_reminder_sound: null })
  render(ReminderSound)
  await vi.waitFor(() => expect(toggle().checked).toBe(false))

  await fireEvent.click(toggle())
  await vi.waitFor(() => expect(calls).toContainEqual(['set_reminder_sound', { enabled: true }]))
  expect(toggle().checked).toBe(true)
  expect(await screen.findByRole('status')).toHaveProperty('textContent', 'Reminder sounds are on.')
})

test('a failed read shows the error and keeps the switch from saving blindly', async () => {
  const calls = serve({
    get_reminder_sound: () => {
      throw { kind: 'store', message: 'the store is busy', tried: [] }
    },
  })
  render(ReminderSound)
  expect(await screen.findByRole('alert')).toHaveProperty('textContent', 'the store is busy')
  expect(toggle().getAttribute('aria-disabled')).toBe('true')
  expect(toggle().indeterminate).toBe(true)

  await fireEvent.click(toggle())
  // Still unknown after the ignored activation: mixed, not a definite on.
  expect(toggle().indeterminate).toBe(true)
  expect(calls.some(([cmd]) => cmd === 'set_reminder_sound')).toBe(false)
})

test('a second click during a save settles on what was stored', async () => {
  let release!: () => void
  const gate = new Promise<void>((resolve) => (release = resolve))
  serve({
    get_reminder_sound: false,
    set_reminder_sound: async () => {
      await gate
      return null
    },
  })
  render(ReminderSound)
  await vi.waitFor(() => expect(toggle().checked).toBe(false))

  await fireEvent.click(toggle())
  // Discarded while the first save runs: the switch shows the value being
  // saved, never the older stored one it would drop.
  await fireEvent.click(toggle())
  expect(toggle().checked).toBe(true)
  release()

  await vi.waitFor(() => expect(toggle().checked).toBe(true))
  expect(await screen.findByRole('status')).toHaveProperty('textContent', 'Reminder sounds are on.')
})

test('a rejected save puts the stored value back and shows the error', async () => {
  serve({
    get_reminder_sound: false,
    set_reminder_sound: () => {
      throw { kind: 'store', message: 'the store is busy', tried: [] }
    },
  })
  render(ReminderSound)
  await vi.waitFor(() => expect(toggle().checked).toBe(false))

  await fireEvent.click(toggle())
  expect(await screen.findByRole('alert')).toHaveProperty('textContent', 'the store is busy')
  expect(toggle().checked).toBe(false)
})

test('the confirmation follows a language change', async () => {
  serve({ get_reminder_sound: false, set_reminder_sound: null })
  render(ReminderSound)
  await vi.waitFor(() => expect(toggle().checked).toBe(false))
  await fireEvent.click(toggle())
  const status = await screen.findByRole('status')
  expect(status.textContent).toBe('Reminder sounds are on.')
  showLanguage({ preference: 'de', locale: 'de-DE' })
  await vi.waitFor(() => expect(status.textContent).toBe('Erinnerungstöne sind eingeschaltet.'))
})
