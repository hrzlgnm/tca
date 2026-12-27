// Copyright 2026 hrzlgnm
// SPDX-License-Identifier: MIT

import { fireEvent, render, screen, within } from '@testing-library/svelte'
import { afterEach, expect, test, vi } from 'vitest'
import LearnedContacts from './LearnedContacts.svelte'
import { useFakeCore } from '../accounts/testing'
import type { LearnedContactView } from '../contract'
import { showLanguage } from '../i18n/i18n.svelte'

const { serve } = useFakeCore()

afterEach(() => vi.restoreAllMocks())

const contact = (over: Partial<LearnedContactView> = {}): LearnedContactView => ({
  calendarId: 1,
  calendarName: 'Work',
  email: 'ann@example.org',
  name: 'Ann',
  edited: false,
  ...over,
})

const nameOf = (email: string) =>
  screen.getByRole('textbox', { name: `Name of ${email} in Work` }) as HTMLInputElement
const emailOf = (email: string) =>
  screen.getByRole('textbox', { name: `Email address of ${email} in Work` }) as HTMLInputElement
const saveOf = (email: string) => screen.getByRole('button', { name: `Save ${email} in Work` })
const deleteOf = (email: string) => screen.getByRole('button', { name: `Delete ${email} in Work` })
const type = (field: HTMLInputElement, value: string) =>
  fireEvent.input(field, { target: { value } })

test('contacts are listed by Calendar, with the edited ones marked', async () => {
  serve({
    list_learned_contacts: () => [
      contact(),
      contact({ email: 'bob@example.org', name: null, edited: true }),
      // Another Calendar of the same name stays a group of its own.
      contact({ calendarId: 2, name: 'Sis' }),
    ],
  })
  render(LearnedContacts)
  const groups = await screen.findAllByRole('region', { name: 'Work' })
  expect(groups).toHaveLength(2)
  const rows = within(groups[0]).getAllByRole('listitem')
  expect(rows).toHaveLength(2)
  expect(within(rows[0]).getByDisplayValue('Ann')).toBeTruthy()
  expect(within(rows[0]).getByDisplayValue('ann@example.org')).toBeTruthy()
  expect(within(rows[0]).queryByText('Edited')).toBeNull()
  expect(nameOf('bob@example.org').value).toBe('')
  expect(within(rows[1]).getByText('Edited')).toBeTruthy()
  expect(within(groups[1]).getByDisplayValue('Sis')).toBeTruthy()
})

test('saving sends the edit and shows the contact as the core stored it', async () => {
  const calls = serve({
    list_learned_contacts: () => [contact(), contact({ email: 'bob@example.org', name: 'Bob' })],
    edit_learned_contact: () =>
      contact({ email: 'new@example.org', name: 'Ann New', edited: true }),
  })
  render(LearnedContacts)
  await screen.findByDisplayValue('Ann')
  await type(nameOf('bob@example.org'), 'Bobby')
  await type(nameOf('ann@example.org'), ' Ann New ')
  await type(emailOf('ann@example.org'), 'new@example.org ')
  saveOf('ann@example.org').focus()
  await fireEvent.click(saveOf('ann@example.org'))
  await vi.waitFor(() => expect(nameOf('new@example.org').value).toBe('Ann New'))
  expect(calls).toContainEqual([
    'edit_learned_contact',
    { calendarId: 1, email: 'ann@example.org', newEmail: 'new@example.org ', name: ' Ann New ' },
  ])
  expect(emailOf('new@example.org').value).toBe('new@example.org')
  expect(screen.getAllByText('Edited')).toHaveLength(1)
  await vi.waitFor(() => expect(document.activeElement).toBe(saveOf('new@example.org')))
  // What is typed in another row stays.
  expect(nameOf('bob@example.org').value).toBe('Bobby')
})

test('a cleared name is sent as none', async () => {
  const calls = serve({
    list_learned_contacts: () => [contact()],
    edit_learned_contact: () => contact({ name: null, edited: true }),
  })
  render(LearnedContacts)
  await screen.findByDisplayValue('Ann')
  await type(nameOf('ann@example.org'), ' ')
  await fireEvent.click(saveOf('ann@example.org'))
  expect(await screen.findByText('Edited')).toBeTruthy()
  expect(calls).toContainEqual([
    'edit_learned_contact',
    { calendarId: 1, email: 'ann@example.org', newEmail: 'ann@example.org', name: null },
  ])
  expect(nameOf('ann@example.org').value).toBe('')
})

test('a refused save shows why, keeps what was typed and can be retried', async () => {
  let refuse = true
  serve({
    list_learned_contacts: () => [contact()],
    edit_learned_contact: () => {
      if (refuse) throw { kind: 'validation', message: '"ann" is not an email address' }
      return contact({ email: 'ann@example.net', edited: true })
    },
  })
  render(LearnedContacts)
  await screen.findByDisplayValue('Ann')
  await type(emailOf('ann@example.org'), 'ann')
  emailOf('ann@example.org').focus()
  await fireEvent.submit(emailOf('ann@example.org').form!)
  expect((await screen.findByRole('alert')).textContent).toBe('"ann" is not an email address')
  expect(emailOf('ann@example.org').value).toBe('ann')
  expect(screen.queryByText('Edited')).toBeNull()
  await vi.waitFor(() => expect(document.activeElement).toBe(emailOf('ann@example.org')))

  refuse = false
  await type(emailOf('ann@example.org'), 'ann@example.net')
  await fireEvent.click(saveOf('ann@example.org'))
  expect(await screen.findByText('Edited')).toBeTruthy()
  expect(screen.queryByRole('alert')).toBeNull()
})

test('nothing learned yet says so', async () => {
  serve({ list_learned_contacts: () => [] })
  render(LearnedContacts)
  expect(await screen.findByText(/no learned contacts/i)).toBeTruthy()
  expect(screen.queryByRole('alert')).toBeNull()
})

test('a failed read is an error, not an empty list', async () => {
  serve({
    list_learned_contacts: () => {
      throw { kind: 'internal', message: 'store boom' }
    },
  })
  render(LearnedContacts)
  expect((await screen.findByRole('alert')).textContent).toBe('store boom')
  expect(screen.queryByText(/no learned contacts/i)).toBeNull()
  expect(screen.queryByText(/loading/i)).toBeNull()
})

test('deleting asks first, then drops only that contact', async () => {
  const calls = serve({
    list_learned_contacts: () => [
      contact(),
      contact({ email: 'bob@example.org', name: 'Bob' }),
      contact({ calendarId: 2, calendarName: 'Home' }),
    ],
    delete_learned_contact: () => null,
  })
  const confirm = vi.spyOn(window, 'confirm').mockReturnValueOnce(false).mockReturnValue(true)
  render(LearnedContacts)
  await screen.findByDisplayValue('Bob')
  await type(nameOf('bob@example.org'), 'Bobby')

  await fireEvent.click(deleteOf('ann@example.org'))
  expect(calls.some(([command]) => command === 'delete_learned_contact')).toBe(false)

  deleteOf('ann@example.org').focus()
  await fireEvent.click(deleteOf('ann@example.org'))
  await vi.waitFor(() =>
    expect(screen.queryByRole('button', { name: 'Delete ann@example.org in Work' })).toBeNull(),
  )
  expect(calls).toContainEqual([
    'delete_learned_contact',
    { calendarId: 1, email: 'ann@example.org' },
  ])
  expect(confirm.mock.calls[0][0]).toMatch(/ann@example.org/)
  // The next row takes the focus and keeps what is typed in it.
  await vi.waitFor(() => expect(document.activeElement).toBe(deleteOf('bob@example.org')))
  expect(nameOf('bob@example.org').value).toBe('Bobby')

  await fireEvent.click(deleteOf('bob@example.org'))
  await vi.waitFor(() => expect(screen.queryByRole('region', { name: 'Work' })).toBeNull())
  await fireEvent.click(screen.getByRole('button', { name: 'Delete ann@example.org in Home' }))
  expect(await screen.findByText(/no learned contacts/i)).toBeTruthy()
  await vi.waitFor(() =>
    expect(document.activeElement).toBe(screen.getByRole('heading', { name: 'Learned contacts' })),
  )
})

test('a failed delete keeps the contact and shows why', async () => {
  serve({
    list_learned_contacts: () => [contact()],
    delete_learned_contact: () => {
      throw { kind: 'internal', message: 'store boom' }
    },
  })
  vi.spyOn(window, 'confirm').mockReturnValue(true)
  render(LearnedContacts)
  await screen.findByDisplayValue('Ann')
  deleteOf('ann@example.org').focus()
  await fireEvent.click(deleteOf('ann@example.org'))
  expect((await screen.findByRole('alert')).textContent).toBe('store boom')
  await vi.waitFor(() => expect(document.activeElement).toBe(deleteOf('ann@example.org')))
})

test('contacts read in German, their own words as they are', async () => {
  showLanguage({ preference: 'de', locale: 'de-DE' })
  serve({ list_learned_contacts: () => [contact({ edited: true })] })
  render(LearnedContacts)
  const button = await screen.findByRole('button', { name: 'ann@example.org in „Work“ löschen' })
  expect(button.textContent?.trim()).toBe('Löschen')
  expect(
    screen.getByRole('textbox', { name: 'E-Mail-Adresse von ann@example.org in „Work“' }),
  ).toBeTruthy()
  expect(screen.getByText('Bearbeitet')).toBeTruthy()
})
