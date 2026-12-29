// Copyright 2026 hrzlgnm
// SPDX-License-Identifier: MIT

// The restart offered once pacman replaced a running tca (#824), through the
// whole app shell.

import { cleanup, fireEvent, render, screen, within } from '@testing-library/svelte'
import { mdiRestart } from '@mdi/js'
import { check, type Update } from '@tauri-apps/plugin-updater'
import { afterEach, beforeEach, expect, test, vi } from 'vitest'
import App from '../App.svelte'
import { ENGLISH, showLanguage } from '../i18n/i18n.svelte'
import { aCalendar, fakeCore, type FakeCore } from '../testing/fake-core'

vi.mock('@tauri-apps/plugin-updater', () => ({ check: vi.fn() }))

const account = {
  id: 1,
  emailAddress: 'me@example.org',
  aliasAddresses: [],
  username: 'me',
  url: 'https://dav.example.org/',
  calendars: 1,
  needsLogin: false,
  unsyncedChanges: 0,
}

const NEWS = 'tca was updated. Restart to use the new version.'
const REASON = "tca can't find its new version"

let core: FakeCore | undefined

/** Starts tca on the Week view, already replaced on disk. */
function start(overrides: Record<string, unknown> = {}) {
  core = fakeCore({
    restart_pending: true,
    list_accounts: [account],
    list_calendars: [aCalendar()],
    ...overrides,
  })
  render(App)
}

/** A `restart` that fails the first time. */
function failingOnce() {
  let failed = false
  return () => {
    if (failed) return null
    failed = true
    throw { kind: 'validation', message: 'as the shell words it' }
  }
}

const weekView = () => screen.findByRole('button', { name: /Commands/ })
const offer = () => screen.findByRole('region', { name: 'Update' })
const noOffer = () => expect(screen.queryByRole('region', { name: 'Update' })).toBeNull()
const button = (name: string) => screen.getByRole<HTMLButtonElement>('button', { name })
const calls = (command: string) => core!.calls(command).length
/** Lets queued promise callbacks and effects run. */
const flush = () => new Promise((resolve) => setTimeout(resolve))

async function openPalette(query: string) {
  await fireEvent.keyDown(window, { key: 'k', ctrlKey: true })
  await fireEvent.input(await screen.findByRole('combobox'), { target: { value: query } })
}
const restartRow = (name = 'Restart tca') => screen.queryByRole('option', { name })
const pressEnter = () => fireEvent.keyDown(screen.getByRole('combobox'), { key: 'Enter' })

beforeEach(() => {
  vi.mocked(check).mockReset().mockResolvedValue(null)
})

afterEach(async () => {
  cleanup()
  await flush()
  core?.close()
  core = undefined
})

test('a replaced tca offers a restart, without taking focus or restarting unasked', async () => {
  start()
  const region = await offer()
  expect(within(region).getByText(NEWS).closest('[aria-live]')?.getAttribute('aria-live')).toBe(
    'polite',
  )
  expect(within(region).getByRole('button', { name: 'Restart' })).toBeTruthy()
  expect(within(region).getByRole('button', { name: 'Later' })).toBeTruthy()
  await weekView()
  expect(region.contains(document.activeElement)).toBe(false)
  await fireEvent.focus(window)
  await flush()
  expect(calls('restart')).toBe(0)
  expect(check).not.toHaveBeenCalled()
})

test('a tca replaced while it runs says so once its window gains focus', async () => {
  let pending = false
  start({ restart_pending: () => pending })
  await weekView()
  await vi.waitFor(() => expect(calls('restart_pending')).toBe(1))
  noOffer()
  await openPalette('restart')
  expect(restartRow()).toBeNull()

  pending = true
  await fireEvent.focus(window)
  expect(await offer()).toBeTruthy()
  await vi.waitFor(() => expect(restartRow()).toBeTruthy())

  // Known for the rest of the run: not asked again.
  await fireEvent.focus(window)
  await flush()
  expect(calls('restart_pending')).toBe(2)
})

test('Restart restarts tca once', async () => {
  start()
  await offer()
  await fireEvent.click(button('Restart'))
  const busy = await screen.findByRole<HTMLButtonElement>('button', { name: 'Restarting…' })
  expect(busy.disabled).toBe(true)
  expect(button('Later').disabled).toBe(true)
  await fireEvent.click(busy)
  expect(calls('restart')).toBe(1)
})

test('Later hides the offer for good, and the palette still restarts', async () => {
  start()
  await offer()
  await fireEvent.click(button('Later'))
  noOffer()
  await fireEvent.focus(window)
  await flush()
  noOffer()

  await openPalette('restart')
  const row = restartRow()!
  expect(row.querySelector('svg path')?.getAttribute('d')).toBe(mdiRestart)
  expect(row.querySelector('kbd')).toBeNull()
  await pressEnter()
  await vi.waitFor(() => expect(calls('restart')).toBe(1))
})

test('a failed restart says why, returns the keyboard and can be tried again', async () => {
  start({ restart: failingOnce() })
  const region = await offer()
  button('Restart').focus()
  await fireEvent.click(button('Restart'))
  expect((await within(region).findByRole('alert')).textContent).toBe(
    `The restart failed: ${REASON}`,
  )
  await vi.waitFor(() => expect(document.activeElement).toBe(button('Restart')))
  await fireEvent.click(button('Restart'))
  expect(calls('restart')).toBe(2)
  expect(within(region).queryByRole('alert')).toBeNull()
})

test('a restart failing from the palette brings the offer back with its reason', async () => {
  start({ restart: failingOnce() })
  await offer()
  await fireEvent.click(button('Later'))
  await openPalette('restart')
  await pressEnter()
  const region = await offer()
  expect(within(region).getByRole('alert').textContent).toBe(`The restart failed: ${REASON}`)
  await openPalette('restart')
  await pressEnter()
  await vi.waitFor(() => expect(calls('restart')).toBe(2))
})

test('why a restart failed follows a language change', async () => {
  start({ restart: failingOnce() })
  await offer()
  await fireEvent.click(button('Restart'))
  const alert = await screen.findByRole('alert')
  showLanguage({ preference: 'de', locale: 'de-DE' })
  await vi.waitFor(() =>
    expect(alert.textContent).toBe(
      'Der Neustart ist fehlgeschlagen: tca kann seine neue Version nicht finden',
    ),
  )
  showLanguage(ENGLISH)
  await vi.waitFor(() => expect(alert.textContent).toBe(`The restart failed: ${REASON}`))
})

test('a failed question is silent, logged without its text, and asked again', async () => {
  const logged: unknown[] = []
  start({
    restart_pending: () => {
      if (logged.length) return true
      throw new Error('no answer')
    },
    forward_frontend_log: (args: unknown) => void logged.push(args),
  })
  await weekView()
  await vi.waitFor(() => expect(logged).toHaveLength(1))
  expect(logged[0]).toMatchObject({ level: 'warn', category: 'frontend', operation: 'update' })
  expect(JSON.stringify(logged)).not.toContain('no answer')
  noOffer()
  expect(screen.queryByRole('alert')).toBeNull()
  await fireEvent.focus(window)
  expect(await offer()).toBeTruthy()
})

test('an install that updates itself shows only its update offer', async () => {
  vi.mocked(check).mockResolvedValue({ version: '0.3.0', close: async () => {} } as Update)
  start({ can_auto_update: true, restart_pending: false })
  expect(within(await offer()).getByText('tca 0.3.0 is available.')).toBeTruthy()
  expect(screen.queryByText(NEWS)).toBeNull()
  expect(screen.queryByRole('button', { name: 'Restart' })).toBeNull()
  await openPalette('restart')
  expect(restartRow()).toBeNull()
})

test('an update on offer goes before a restart', async () => {
  vi.mocked(check).mockResolvedValue({ version: '0.3.0', close: async () => {} } as Update)
  start({ can_auto_update: true, restart_pending: true })
  expect(await screen.findByText('tca 0.3.0 is available.')).toBeTruthy()
  expect(screen.queryByText(NEWS)).toBeNull()
  expect(screen.queryByRole('button', { name: 'Restart' })).toBeNull()
})

test('the offer and the command follow a change to German', async () => {
  start()
  await offer()
  showLanguage({ preference: 'de', locale: 'de-DE' })
  expect(
    await screen.findByText('tca wurde aktualisiert. Starte neu, um die neue Version zu nutzen.'),
  ).toBeTruthy()
  expect(button('Neu starten')).toBeTruthy()
  expect(button('Später')).toBeTruthy()
  await openPalette('neu starten')
  expect(restartRow('tca neu starten')).toBeTruthy()
})
