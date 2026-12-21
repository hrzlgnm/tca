// Copyright 2026 hrzlgnm
// SPDX-License-Identifier: MIT

import { fireEvent, render, screen, within } from '@testing-library/svelte'
import { expect, test, vi } from 'vitest'
import Accounts from '../Accounts.svelte'
import { oneAccount, useFakeCore, type Args } from './testing'

const { serve } = useFakeCore()

test('the Categories section lists Events and configured colours once, sorted', async () => {
  serve({
    list_accounts: () => [oneAccount],
    get_category_colors: () => [{ name: 'work', color: '#6e56cf' }],
    list_known_categories: () => ['Private', 'Work'],
  })
  render(Accounts)
  await screen.findByRole('group', { name: 'Colour of Private' })
  // `Work` and `work` are one Category: one row, the first spelling kept.
  expect(
    screen
      .getAllByRole('group', { name: /^Colour of / })
      .map((group) => group.getAttribute('aria-label')),
  ).toEqual(['Colour of Private', 'Colour of Work'])
})

test('a Category swatch saves at once, and None clears it', async () => {
  let colors = [{ name: 'Work', color: '#6e56cf' }]
  const calls = serve({
    list_accounts: () => [oneAccount],
    get_category_colors: () => colors,
    list_known_categories: () => ['Work'],
    set_category_color: (args: Args) => {
      const { name, color } = args as { name: string; color: string | null }
      colors = color === null ? colors.filter((one) => one.name !== name) : [{ name, color }]
      return null
    },
  })
  render(Accounts)

  const group = await screen.findByRole('group', { name: 'Colour of Work' })
  expect(
    within(group)
      .getByRole('button', { name: 'Use colour Violet for Work' })
      .getAttribute('aria-pressed'),
  ).toBe('true')
  await fireEvent.click(within(group).getByRole('button', { name: 'Use colour Pink for Work' }))
  await vi.waitFor(() =>
    expect(calls).toContainEqual(['set_category_color', { name: 'Work', color: '#d63f8c' }]),
  )
  await vi.waitFor(() =>
    expect(
      within(screen.getByRole('group', { name: 'Colour of Work' }))
        .getByRole('button', { name: 'Use colour Pink for Work' })
        .getAttribute('aria-pressed'),
    ).toBe('true'),
  )

  const none = () =>
    within(screen.getByRole('group', { name: 'Colour of Work' })).getByRole('button', {
      name: 'No colour for Work',
    })
  await vi.waitFor(() => expect(none().getAttribute('aria-disabled')).toBe('false'))
  await fireEvent.click(none())
  await vi.waitFor(() =>
    expect(calls).toContainEqual(['set_category_color', { name: 'Work', color: null }]),
  )
})

test('a custom Category colour saves on commit, releases None, and None clears it', async () => {
  let colors: { name: string; color: string }[] = []
  const calls = serve({
    list_accounts: () => [oneAccount],
    get_category_colors: () => colors,
    list_known_categories: () => ['Work'],
    set_category_color: (args: Args) => {
      const { name, color } = args as { name: string; color: string | null }
      colors = color === null ? [] : [{ name, color }]
      return null
    },
  })
  render(Accounts)

  const group = await screen.findByRole('group', { name: 'Colour of Work' })
  const custom = () =>
    within(screen.getByRole('group', { name: 'Colour of Work' })).getByLabelText(
      'Custom colour for Work',
    ) as HTMLInputElement
  const none = () =>
    within(screen.getByRole('group', { name: 'Colour of Work' })).getByRole('button', {
      name: 'No colour for Work',
    })

  // No colour yet: None stays pressed and the picker shows a neutral value.
  expect(none().getAttribute('aria-pressed')).toBe('true')
  expect(custom().value).toBe('#808080')
  expect(within(group).getAllByRole('button', { name: /Use colour .* for Work/ })).toHaveLength(7)

  await fireEvent.change(custom(), { target: { value: '#123456' } })
  await vi.waitFor(() =>
    expect(calls).toContainEqual(['set_category_color', { name: 'Work', color: '#123456' }]),
  )
  await vi.waitFor(() => expect(none().getAttribute('aria-pressed')).toBe('false'))
  expect(custom().classList.contains('active')).toBe(true)

  await vi.waitFor(() => expect(none().getAttribute('aria-disabled')).toBe('false'))
  await fireEvent.click(none())
  await vi.waitFor(() =>
    expect(calls).toContainEqual(['set_category_color', { name: 'Work', color: null }]),
  )
  await vi.waitFor(() => expect(custom().value).toBe('#808080'))
})

test('a failed custom Category colour falls back to the stored colour', async () => {
  serve({
    list_accounts: () => [oneAccount],
    get_category_colors: () => [{ name: 'Work', color: '#6e56cf' }],
    list_known_categories: () => ['Work'],
    set_category_color: () => {
      throw { kind: 'internal', message: 'category colour boom' }
    },
  })
  render(Accounts)

  await screen.findByRole('group', { name: 'Colour of Work' })
  const custom = () =>
    within(screen.getByRole('group', { name: 'Colour of Work' })).getByLabelText(
      'Custom colour for Work',
    ) as HTMLInputElement
  await fireEvent.change(custom(), { target: { value: '#123456' } })

  expect((await screen.findByRole('alert')).textContent?.trim()).toBe('category colour boom')
  await vi.waitFor(() => expect(custom().value).toBe('#6e56cf'))
})

test('a failed None save restores the stored colour even when the refresh fails', async () => {
  let reads = 0
  serve({
    list_accounts: () => [oneAccount],
    get_category_colors: () => {
      reads++
      if (reads > 1) throw new Error('colors boom')
      return [{ name: 'Work', color: '#6e56cf' }]
    },
    list_known_categories: () => ['Work'],
    set_category_color: () => {
      throw { kind: 'internal', message: 'none boom' }
    },
  })
  render(Accounts)

  const none = () =>
    within(screen.getByRole('group', { name: 'Colour of Work' })).getByRole('button', {
      name: 'No colour for Work',
    })
  await screen.findByRole('group', { name: 'Colour of Work' })
  await fireEvent.click(none())
  expect(await screen.findByText('none boom')).toBeTruthy()
  // The re-read failed too: the optimistic removal must still roll back.
  await vi.waitFor(() => expect(none().getAttribute('aria-pressed')).toBe('false'))
})

test('the Categories section hints when there is nothing to colour', async () => {
  serve({ list_accounts: () => [oneAccount] })
  render(Accounts)
  expect(await screen.findByText(/Categories on your Events/)).toBeTruthy()
})
