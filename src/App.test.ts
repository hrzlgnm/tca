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

function serve(accounts: unknown[], more: Record<string, () => unknown> = {}) {
  const calls: [string, unknown][] = []
  mockIPC(
    (cmd, args) => {
      calls.push([cmd, args])
      if (more[cmd]) return more[cmd]()
      switch (cmd) {
        case 'list_accounts':
          return accounts
        case 'list_calendars':
          return [{ id: 1, accountId: 1, name: 'Work' }]
        case 'get_range':
          return { occurrences: [] }
      }
      throw new Error(`unexpected command ${cmd}`)
    },
    { shouldMockEvents: true },
  )
  return calls
}

/** Whether an element sits in an inert subtree (jsdom keeps `inert` as a
 * property, without the attribute). */
const isInert = (element: Element | null): boolean =>
  !!element && ((element as HTMLElement).inert === true || isInert(element.parentElement))

afterEach(async () => {
  vi.restoreAllMocks()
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

test('with Accounts, the week view shows; Accounts open from the palette', async () => {
  serve([account])
  render(App)
  await screen.findByRole('button', { name: /Commands/ })

  await fireEvent.keyDown(window, { key: 'k', ctrlKey: true })
  await fireEvent.input(screen.getByRole('combobox'), { target: { value: 'accounts' } })
  await fireEvent.keyDown(screen.getByRole('combobox'), { key: 'Enter' })
  expect(await screen.findByRole('heading', { name: 'Accounts' })).toBeTruthy()
  // Focus moves in, and the calendar behind can't be reached.
  expect(screen.getByRole('dialog', { name: 'Accounts' }).contains(document.activeElement)).toBe(
    true,
  )
  expect(isInert(screen.getByRole('button', { name: /Commands/, hidden: true }))).toBe(true)

  // The week view's shortcuts wait while Accounts are open.
  await fireEvent.keyDown(window, { key: 'm' })
  expect(screen.queryByRole('dialog', { name: 'Pick a week' })).toBeNull()

  await fireEvent.click(screen.getByRole('button', { name: 'Back to the calendar' }))
  expect(screen.queryByRole('heading', { name: 'Accounts' })).toBeNull()
})

test('Accounts stay open while an Account is being looked up', async () => {
  let answer: (value: unknown) => void = () => {}
  serve([account], {
    preview_account_setup: () => new Promise((resolve) => (answer = resolve)),
  })
  render(App)
  await screen.findByRole('button', { name: /Commands/ })
  await fireEvent.keyDown(window, { key: 'k', ctrlKey: true })
  await fireEvent.input(screen.getByRole('combobox'), { target: { value: 'accounts' } })
  await fireEvent.keyDown(screen.getByRole('combobox'), { key: 'Enter' })
  await fireEvent.input(await screen.findByLabelText(/Email or server/), {
    target: { value: 'new@example.org' },
  })
  await fireEvent.click(screen.getByRole('button', { name: 'Continue' }))

  // Leaving now would hide what the lookup answers.
  const back = screen.getByRole('button', { name: 'Back to the calendar' }) as HTMLButtonElement
  expect(back.disabled).toBe(true)
  await fireEvent.keyDown(screen.getByRole('dialog', { name: 'Accounts' }), { key: 'Escape' })
  expect(screen.getByRole('heading', { name: 'Accounts' })).toBeTruthy()

  answer({ url: 'https://dav.example.org/', via: 'wellKnown' })
  await vi.waitFor(() => expect(back.disabled).toBe(false))
})

test('the week follows the system time zone when it changes', async () => {
  const calls = serve([account])
  render(App)
  await screen.findByRole('button', { name: /Commands/ })
  const resolved = Intl.DateTimeFormat.prototype.resolvedOptions
  vi.spyOn(Intl.DateTimeFormat.prototype, 'resolvedOptions').mockImplementation(function (
    this: Intl.DateTimeFormat,
  ) {
    return { ...resolved.call(this), timeZone: 'Pacific/Auckland' }
  })
  await fireEvent.focus(window)
  await vi.waitFor(() =>
    expect(calls.filter(([cmd]) => cmd === 'get_range').at(-1)?.[1]).toMatchObject({
      query: { displayZone: 'Pacific/Auckland' },
    }),
  )
})
