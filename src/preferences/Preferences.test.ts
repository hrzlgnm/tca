// Copyright 2026 hrzlgnm
// SPDX-License-Identifier: MIT

import { fireEvent, render, screen } from '@testing-library/svelte'
import { expect, test, vi } from 'vitest'
import Preferences from './Preferences.svelte'
import { useFakeCore } from '../accounts/testing'

const { serve, core } = useFakeCore()

const categories = () =>
  screen
    .queryAllByRole('group', { name: /^Colour of / })
    .map((group) => group.getAttribute('aria-label'))

test('Preferences holds the Language, Reminders, Categories and Known words, and reads no Account', async () => {
  const calls = serve({ list_known_categories: () => ['Work'] })
  render(Preferences)
  await screen.findByRole('group', { name: 'Colour of Work' })
  expect(
    screen.getAllByRole('heading', { level: 2 }).map((heading) => heading.textContent),
  ).toEqual(['Language', 'Reminders', 'Categories', 'Known words'])
  const read = calls.map(([cmd]) => cmd)
  expect(read).not.toContain('list_accounts')
  expect(read).not.toContain('list_calendars')
})

test('a Calendar change while Preferences is open lists newly used Categories', async () => {
  let known = ['Work']
  serve({ list_known_categories: () => known })
  render(Preferences)
  await screen.findByRole('group', { name: 'Colour of Work' })

  known = ['Work', 'Private']
  await core().emit('calendarChanged', { calendarIds: [] })
  await vi.waitFor(() => expect(categories()).toEqual(['Colour of Private', 'Colour of Work']))
})

test('an older Category read arriving late does not replace a newer one', async () => {
  const replies: ((value: string[]) => void)[] = []
  serve({ list_known_categories: () => new Promise((resolve) => replies.push(resolve)) })
  render(Preferences)
  await vi.waitFor(() => expect(replies).toHaveLength(1))
  await core().emit('calendarChanged', { calendarIds: [] })
  await vi.waitFor(() => expect(replies).toHaveLength(2))

  replies[1](['New'])
  await screen.findByRole('group', { name: 'Colour of New' })
  replies[0](['Old'])
  await new Promise((resolve) => setTimeout(resolve, 20))
  expect(categories()).toEqual(['Colour of New'])
})

test('a failed Category read says so, keeps the colours that loaded, and clears on the next', async () => {
  let broken = true
  serve({
    get_category_colors: () => [{ name: 'Work', color: '#6e56cf' }],
    list_known_categories: () => {
      if (broken) throw { kind: 'store', message: 'the store is busy', tried: [] }
      return ['Private']
    },
  })
  render(Preferences)
  expect((await screen.findByRole('alert')).textContent).toBe('the store is busy')
  expect(categories()).toEqual(['Colour of Work'])

  broken = false
  await core().emit('calendarChanged', { calendarIds: [] })
  await screen.findByRole('group', { name: 'Colour of Private' })
  expect(screen.queryByRole('alert')).toBeNull()
})

test('a Reminder sound toggled in Preferences is saved', async () => {
  const calls = serve({ get_reminder_sound: () => true, set_reminder_sound: () => null })
  render(Preferences)
  const toggle = screen.getByRole('checkbox', { name: /play a sound/i }) as HTMLInputElement
  await vi.waitFor(() => expect(toggle.getAttribute('aria-disabled')).toBe('false'))
  await fireEvent.click(toggle)
  expect(await screen.findByText('Reminder sounds are off.')).toBeTruthy()
  expect(calls.map(([cmd]) => cmd)).toContain('set_reminder_sound')
})
