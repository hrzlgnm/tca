// Copyright 2026 hrzlgnm
// SPDX-License-Identifier: MIT

import { fireEvent, render, screen, within } from '@testing-library/svelte'
import { expect, test, vi } from 'vitest'
import Settings from './Settings.svelte'
import { oneAccount, useFakeCore } from './accounts/testing'
import type { LearnedContactView } from './contract'

const { serve } = useFakeCore()

const tab = (name: string) => screen.getByRole('tab', { name }) as HTMLButtonElement
const selected = () =>
  screen
    .getAllByRole('tab')
    .filter((one) => one.getAttribute('aria-selected') === 'true')
    .map((one) => one.textContent?.trim())
const heading = (name: string) => screen.queryByRole('heading', { name })

const aContact: LearnedContactView = {
  calendarId: 1,
  calendarName: 'Work',
  email: 'ann@example.org',
  name: 'Ann',
  edited: false,
}

const PREFERENCES = ['Language', 'Categories', 'Known words', 'Reminders']
const ACCOUNTS = ['Accounts', 'Subscriptions', 'Time tracker']

test('Settings opens on Preferences, the first of its three tabs', async () => {
  serve({ list_accounts: () => [oneAccount] })
  render(Settings)
  expect(screen.getAllByRole('tab').map((one) => one.textContent?.trim())).toEqual([
    'Preferences',
    'Accounts',
    'Learned contacts',
  ])
  expect(selected()).toEqual(['Preferences'])
  for (const name of PREFERENCES) expect(heading(name)).toBeTruthy()
  for (const name of ACCOUNTS) expect(heading(name)).toBeNull()
})

test('the Accounts tab shows Accounts, Subscriptions, setup and the Time tracker only', async () => {
  serve({ list_accounts: () => [oneAccount] })
  render(Settings)
  await fireEvent.click(tab('Accounts'))
  expect(selected()).toEqual(['Accounts'])
  for (const name of ACCOUNTS) expect(heading(name)).toBeTruthy()
  for (const name of PREFERENCES) expect(heading(name)).toBeNull()
  expect(screen.getByLabelText(/add calendar via email or server/i)).toBeTruthy()
  expect(await screen.findByText(oneAccount.emailAddress, { selector: '.name' })).toBeTruthy()
})

test('each tab names the panel it controls', async () => {
  serve({})
  render(Settings)
  for (const name of ['Preferences', 'Accounts', 'Learned contacts']) {
    await fireEvent.click(tab(name))
    const panel = screen.getByRole('tabpanel', { name })
    expect(tab(name).getAttribute('aria-controls')).toBe(panel.id)
  }
  expect(
    within(screen.getByRole('tablist', { name: 'Settings' })).getAllByRole('tab'),
  ).toHaveLength(3)
})

test('arrows, Home and End move between the tabs, which are one Tab stop', async () => {
  serve({})
  render(Settings)
  tab('Preferences').focus()
  for (const [key, name] of [
    ['ArrowRight', 'Accounts'],
    ['ArrowRight', 'Learned contacts'],
    ['ArrowRight', 'Preferences'],
    ['ArrowLeft', 'Learned contacts'],
    ['ArrowLeft', 'Accounts'],
    ['Home', 'Preferences'],
    ['End', 'Learned contacts'],
  ]) {
    await fireEvent.keyDown(document.activeElement!, { key })
    expect(selected()).toEqual([name])
    expect(document.activeElement).toBe(tab(name))
    expect(screen.getAllByRole('tab').filter((one) => one.tabIndex === 0)).toEqual([tab(name)])
  }
})

test('the tabs lock while a save runs, so its answer is not lost', async () => {
  let fail: (reason: unknown) => void = () => {}
  serve({
    list_known_categories: () => ['Work'],
    set_category_color: () => new Promise((_, reject) => (fail = reject)),
  })
  render(Settings)
  await fireEvent.click(await screen.findByRole('button', { name: 'Use colour Pink for Work' }))
  await vi.waitFor(() => expect(tab('Accounts').disabled).toBe(true))
  await fireEvent.click(tab('Accounts'))
  await fireEvent.keyDown(tab('Preferences'), { key: 'End' })
  expect(selected()).toEqual(['Preferences'])

  fail({ kind: 'internal', message: 'colour boom' })
  expect(await screen.findByText('colour boom')).toBeTruthy()
  await vi.waitFor(() => expect(tab('Accounts').disabled).toBe(false))
})

test('the Learned contacts tab lists them afresh, alone, and locks the tabs while saving', async () => {
  let contacts = [aContact]
  let save: (contact: LearnedContactView) => void = () => {}
  serve({
    list_learned_contacts: () => contacts,
    edit_learned_contact: () => new Promise((resolve) => (save = resolve)),
  })
  render(Settings)
  await fireEvent.click(tab('Learned contacts'))
  expect(await screen.findByDisplayValue('ann@example.org')).toBeTruthy()
  for (const name of [...PREFERENCES, ...ACCOUNTS]) expect(heading(name)).toBeNull()

  await fireEvent.click(screen.getByRole('button', { name: 'Save ann@example.org in Work' }))
  await vi.waitFor(() => expect(tab('Accounts').disabled).toBe(true))
  save({ ...aContact, edited: true })
  await vi.waitFor(() => expect(tab('Accounts').disabled).toBe(false))

  await fireEvent.click(tab('Accounts'))
  contacts = [{ ...aContact, email: 'bob@example.org' }]
  await fireEvent.click(tab('Learned contacts'))
  expect(await screen.findByDisplayValue('bob@example.org')).toBeTruthy()
  expect(screen.queryByDisplayValue('ann@example.org')).toBeNull()
})

test('reading the Reminder sound does not lock the tabs', async () => {
  const calls = serve({ get_reminder_sound: () => new Promise(() => {}) })
  render(Settings)
  await vi.waitFor(() => expect(calls.map(([cmd]) => cmd)).toContain('get_reminder_sound'))
  await new Promise((resolve) => setTimeout(resolve))
  expect(tab('Accounts').disabled).toBe(false)
})

test('coming back to a tab reads it again', async () => {
  let known = ['Work']
  serve({ list_known_categories: () => known })
  render(Settings)
  await screen.findByRole('group', { name: 'Colour of Work' })
  await fireEvent.click(tab('Accounts'))
  known = ['Private']
  await fireEvent.click(tab('Preferences'))
  expect(await screen.findByRole('group', { name: 'Colour of Private' })).toBeTruthy()
  expect(screen.queryByRole('group', { name: 'Colour of Work' })).toBeNull()
})

test('asking to subscribe focuses the form once, not on returning to Accounts', async () => {
  serve({})
  render(Settings, { tab: 'accounts', focus: 'subscribe' })
  await vi.waitFor(() =>
    expect(document.activeElement).toBe(screen.getByLabelText(/calendar url/i)),
  )
  await fireEvent.click(tab('Preferences'))
  tab('Preferences').focus()
  await fireEvent.keyDown(tab('Preferences'), { key: 'ArrowRight' })
  await new Promise((resolve) => setTimeout(resolve, 40))
  expect(document.activeElement).toBe(tab('Accounts'))
})

test('the tabs lock while a Customer booking preference is being saved', async () => {
  let fail: (reason: unknown) => void = () => {}
  serve({
    get_clockodo_status: () => ({
      email: 'ada@example.org',
      userName: 'Ada',
      needsLogin: false,
      editLock: null,
    }),
    get_clockodo_pickers: () => ({
      customers: [{ id: 1, name: 'Acme', billableDefault: true, serviceAssignments: [] }],
      projects: [],
      subprojects: [],
      services: [],
    }),
    set_customer_hidden_from_picker: () => new Promise((_, reject) => (fail = reject)),
  })
  render(Settings, { tab: 'accounts' })
  const hide = (await screen.findByRole('checkbox', { name: /Acme/ })) as HTMLInputElement
  await vi.waitFor(() => expect(hide.disabled).toBe(false))
  await fireEvent.click(hide)
  await vi.waitFor(() => expect(tab('Preferences').disabled).toBe(true))

  fail({ kind: 'internal', message: 'preference boom' })
  expect(await screen.findByText('preference boom')).toBeTruthy()
  await vi.waitFor(() => expect(tab('Preferences').disabled).toBe(false))
})
