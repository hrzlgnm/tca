// Copyright 2026 hrzlgnm
// SPDX-License-Identifier: MIT

import { fireEvent, render, screen, within } from '@testing-library/svelte'
import { expect, test, vi } from 'vitest'
import LearnedContacts from './LearnedContacts.svelte'
import { useFakeCore } from '../accounts/testing'
import type { LearnedContactView } from '../contract'

const { serve } = useFakeCore()

const contact = (over: Partial<LearnedContactView> = {}): LearnedContactView => ({
  calendarId: 1,
  calendarName: 'Work',
  email: 'ann@example.org',
  name: 'Ann',
  edited: false,
  ...over,
})

const nameOf = (email: string) =>
  screen.getByRole('textbox', { name: `Display name of ${email}` }) as HTMLInputElement
const emailOf = (email: string) =>
  screen.getByRole('textbox', { name: `Email address of ${email}` }) as HTMLInputElement
const saveOf = (email: string) => screen.getByRole('button', { name: `Save ${email}` })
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
  expect(await screen.findByText(/no learned contacts yet/i)).toBeTruthy()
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
  expect(screen.queryByText(/no learned contacts yet/i)).toBeNull()
  expect(screen.queryByText(/loading/i)).toBeNull()
})
