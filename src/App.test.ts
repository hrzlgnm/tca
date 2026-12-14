// Copyright 2026 hrzlgnm
// SPDX-License-Identifier: MIT

import { clearMocks, mockIPC } from '@tauri-apps/api/mocks'
import { cleanup, fireEvent, render, screen } from '@testing-library/svelte'
import { afterEach, expect, test, vi } from 'vitest'
import App from './App.svelte'

const account = {
  id: 1,
  label: 'me@example.org',
  username: 'me',
  url: 'https://dav.example.org/',
  calendars: 1,
  needsLogin: false,
  unsyncedChanges: 0,
}

function serve(accounts: unknown[]) {
  const calls: string[] = []
  mockIPC(
    (cmd) => {
      calls.push(cmd)
      switch (cmd) {
        case 'list_accounts':
          return accounts
        case 'list_calendars':
          return [{ id: 1, accountId: 1, name: 'Work' }]
        case 'get_range':
          return { occurrences: [] }
        case 'sync_now':
          return [{ accountId: 1, outcome: 'synced', message: null }]
      }
      throw new Error(`unexpected command ${cmd}`)
    },
    { shouldMockEvents: true },
  )
  return calls
}

afterEach(async () => {
  cleanup()
  await new Promise((resolve) => setTimeout(resolve))
  clearMocks()
})

test('with no Account yet, Account setup is the first screen', async () => {
  serve([])
  render(App)
  expect(await screen.findByRole('heading', { name: 'Accounts' })).toBeTruthy()
  expect(screen.queryByRole('button', { name: /Commands/ })).toBeNull()
})

test('with Accounts, the week view shows and syncs once; Accounts open from the palette', async () => {
  const calls = serve([account])
  render(App)
  await screen.findByRole('button', { name: /Commands/ })
  await vi.waitFor(() => expect(calls.filter((cmd) => cmd === 'sync_now')).toHaveLength(1))

  await fireEvent.keyDown(window, { key: 'k', ctrlKey: true })
  await fireEvent.input(screen.getByRole('combobox'), { target: { value: 'accounts' } })
  await fireEvent.keyDown(screen.getByRole('combobox'), { key: 'Enter' })
  expect(await screen.findByRole('heading', { name: 'Accounts' })).toBeTruthy()

  // The week view's shortcuts wait while Accounts are open.
  await fireEvent.keyDown(window, { key: 'm' })
  expect(screen.queryByRole('dialog', { name: 'Pick a week' })).toBeNull()

  await fireEvent.click(screen.getByRole('button', { name: 'Back to the calendar' }))
  expect(screen.queryByRole('heading', { name: 'Accounts' })).toBeNull()
})
