// Copyright 2026 hrzlgnm
// SPDX-License-Identifier: MIT

import { fireEvent, render, screen, within } from '@testing-library/svelte'
import { expect, test, vi } from 'vitest'
import Accounts from '../Accounts.svelte'
import { oneAccount, useFakeCore, type Args } from './testing'

const { serve, core } = useFakeCore()

const work = { ...oneAccount, id: 7, emailAddress: 'ada@example.org' }
const home = { ...oneAccount, id: 8, emailAddress: 'ada@example.com' }

const field = (email: string) =>
  screen.findByRole<HTMLInputElement>('textbox', { name: `Alias email addresses for ${email}` })
const save = (email: string) =>
  fireEvent.click(screen.getByRole('button', { name: `Save alias email addresses for ${email}` }))
const saves = (calls: [string, unknown][]) =>
  calls.filter(([cmd]) => cmd === 'set_account_alias_addresses').map(([, args]) => args)

test('an Account row shows its saved aliases', async () => {
  serve({
    list_accounts: () => [{ ...work, aliasAddresses: ['alias@example.org', 'second@example.org'] }],
  })
  render(Accounts)
  expect((await field('ada@example.org')).value).toBe('alias@example.org, second@example.org')
})

test('saving splits the typed aliases and shows the stored list', async () => {
  let aliasAddresses: string[] = []
  const calls = serve({
    list_accounts: () => [{ ...work, aliasAddresses }],
    set_account_alias_addresses: () => {
      aliasAddresses = ['alias@example.org', 'second@example.org']
      return null
    },
  })
  render(Accounts)
  const input = await field('ada@example.org')
  await fireEvent.input(input, {
    target: { value: ' mailto:alias@example.org,second@example.org  alias@example.org, ' },
  })
  await save('ada@example.org')

  await vi.waitFor(() => expect(input.value).toBe('alias@example.org, second@example.org'))
  expect(saves(calls)).toEqual([
    {
      id: 7,
      aliases: ['mailto:alias@example.org', 'second@example.org', 'alias@example.org'],
    },
  ])
})

test('saving an emptied field clears the aliases', async () => {
  let aliasAddresses = ['alias@example.org']
  const calls = serve({
    list_accounts: () => [{ ...work, aliasAddresses }],
    set_account_alias_addresses: (args: Args) => {
      aliasAddresses = args.aliases as string[]
      return null
    },
  })
  render(Accounts)
  const input = await field('ada@example.org')
  await fireEvent.input(input, { target: { value: '  ' } })
  await save('ada@example.org')

  await vi.waitFor(() => expect(input.value).toBe(''))
  expect(saves(calls)).toEqual([{ id: 7, aliases: [] }])
})

test('a refused alias is named in the Account row and the typed text stays', async () => {
  serve({
    list_accounts: () => [{ ...work, aliasAddresses: ['alias@example.org'] }],
    set_account_alias_addresses: () => {
      throw { kind: 'validation', message: '"nope" is not an email address', tried: [] }
    },
  })
  render(Accounts)
  const input = await field('ada@example.org')
  await fireEvent.input(input, { target: { value: 'alias@example.org, nope' } })
  await save('ada@example.org')

  const row = input.closest('li')!
  expect((await within(row).findByRole('alert')).textContent).toBe('"nope" is not an email address')
  expect(input.value).toBe('alias@example.org, nope')
  // A list pulled again meanwhile leaves it alone too.
  await core().emit('calendarChanged', { calendarIds: [] })
  await new Promise((resolve) => setTimeout(resolve, 20))
  expect(input.value).toBe('alias@example.org, nope')
})

test('the form is disabled while it saves and hands the focus back', async () => {
  let finish = (_: null) => {}
  serve({
    list_accounts: () => [work],
    set_account_alias_addresses: () => new Promise<null>((resolve) => (finish = resolve)),
  })
  render(Accounts)
  const input = await field('ada@example.org')
  input.focus()
  await save('ada@example.org')
  await vi.waitFor(() => expect(input.matches(':disabled')).toBe(true))
  // What a browser does to a focused control that is disabled.
  input.blur()
  finish(null)
  await vi.waitFor(() => expect(input.matches(':disabled')).toBe(false))
  await vi.waitFor(() => expect(document.activeElement).toBe(input))
})

test('each Account saves its own aliases', async () => {
  const stored: Record<number, string[]> = { 7: [], 8: ['old@example.com'] }
  const calls = serve({
    list_accounts: () => [work, home].map((one) => ({ ...one, aliasAddresses: stored[one.id] })),
    set_account_alias_addresses: (args: Args) => {
      stored[args.id as number] = args.aliases as string[]
      return null
    },
  })
  render(Accounts)
  const first = await field('ada@example.org')
  const second = await field('ada@example.com')
  await fireEvent.input(first, { target: { value: 'draft@example.org' } })
  await fireEvent.input(second, { target: { value: 'new@example.com' } })
  await save('ada@example.com')

  await vi.waitFor(() => expect(stored[8]).toEqual(['new@example.com']))
  await vi.waitFor(() => expect(second.matches(':disabled')).toBe(false))
  expect(saves(calls)).toEqual([{ id: 8, aliases: ['new@example.com'] }])
  expect(stored[7]).toEqual([])
  expect(first.value).toBe('draft@example.org')
})
