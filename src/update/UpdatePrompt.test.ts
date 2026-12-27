// Copyright 2026 hrzlgnm
// SPDX-License-Identifier: MIT

// The in-app update of a `.deb` install (#653), through the whole app shell:
// only the updater and process plugins are stubbed.

import { cleanup, fireEvent, render, screen, within } from '@testing-library/svelte'
import { relaunch } from '@tauri-apps/plugin-process'
import { check, type Update } from '@tauri-apps/plugin-updater'
import { afterEach, beforeEach, expect, test, vi } from 'vitest'
import App from '../App.svelte'
import { ENGLISH, showLanguage } from '../i18n/i18n.svelte'
import { aCalendar, anOccurrence, fakeCore, type FakeCore } from '../testing/fake-core'

vi.mock('@tauri-apps/plugin-updater', () => ({ check: vi.fn() }))
vi.mock('@tauri-apps/plugin-process', () => ({ relaunch: vi.fn() }))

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

let core: FakeCore | undefined

/** Starts tca on the Week view, as an install that may update itself. */
function start(overrides: Record<string, unknown> = {}) {
  core = fakeCore({
    can_auto_update: true,
    list_accounts: [account],
    list_calendars: [aCalendar()],
    ...overrides,
  })
  render(App)
}

/** Offers tca 0.3.0, installed by `downloadAndInstall`. */
function offer(downloadAndInstall: Update['downloadAndInstall'] = async () => {}) {
  const install = vi.fn(downloadAndInstall)
  vi.mocked(check).mockResolvedValue({
    version: '0.3.0',
    downloadAndInstall: install,
  } as unknown as Update)
  return install
}

const weekView = () => screen.findByRole('button', { name: /Commands/ })
const prompt = () => screen.findByRole('region', { name: 'Update' })
const noPrompt = () => expect(screen.queryByRole('region', { name: 'Update' })).toBeNull()
const button = (name: string) => screen.getByRole<HTMLButtonElement>('button', { name })
/** Lets queued promise callbacks and effects run. */
const flush = () => new Promise((resolve) => setTimeout(resolve))

beforeEach(() => {
  vi.mocked(check).mockReset().mockResolvedValue(null)
  vi.mocked(relaunch).mockReset().mockResolvedValue()
})

afterEach(async () => {
  cleanup()
  vi.useRealTimers()
  await flush()
  core?.close()
  core = undefined
})

test('an install that leaves updates to pacman never looks for one', async () => {
  offer()
  start({ can_auto_update: false })
  await weekView()
  await flush()
  expect(core?.calls('can_auto_update')).toHaveLength(1)
  expect(check).not.toHaveBeenCalled()
  noPrompt()
})

test('an up-to-date tca shows nothing', async () => {
  start()
  await weekView()
  await vi.waitFor(() => expect(check).toHaveBeenCalledOnce())
  await flush()
  noPrompt()
  expect(screen.queryByRole('alert')).toBeNull()
})

test.each([
  { what: 'check', overrides: {} },
  {
    what: 'channel question',
    overrides: {
      can_auto_update: () => {
        throw new Error('no answer')
      },
    },
  },
])('a failed $what is silent and logged without its text', async ({ what, overrides }) => {
  vi.mocked(check).mockRejectedValue('error sending request for https://github.com/')
  const logged: unknown[] = []
  start({ ...overrides, forward_frontend_log: (args: unknown) => void logged.push(args) })
  await weekView()
  await vi.waitFor(() => expect(logged).toHaveLength(1))
  if (what === 'check') expect(check).toHaveBeenCalledOnce()
  expect(logged[0]).toMatchObject({ level: 'warn', category: 'frontend' })
  expect(JSON.stringify(logged)).not.toMatch(/github|no answer/)
  noPrompt()
  expect(screen.queryByRole('alert')).toBeNull()
})

test('a newer tca is offered, and nothing is installed unasked', async () => {
  const install = offer()
  start()
  const region = await prompt()
  expect(within(region).getByText('tca 0.3.0 is available.')).toBeTruthy()
  expect(within(region).getByRole('button', { name: 'Install update' })).toBeTruthy()
  expect(within(region).getByRole('button', { name: 'Later' })).toBeTruthy()
  // Beside the Week view, whose controls stay reachable, without the focus.
  const commandsButton = await weekView()
  expect(region.contains(document.activeElement)).toBe(false)
  await fireEvent.click(commandsButton)
  expect(await screen.findByRole('dialog')).toBeTruthy()
  await flush()
  expect(check).toHaveBeenCalledOnce()
  expect(install).not.toHaveBeenCalled()
  expect(relaunch).not.toHaveBeenCalled()
})

test('the offer is announced by a live region that was there before it', async () => {
  let found = (_: Update | null) => {}
  vi.mocked(check).mockReturnValue(new Promise((resolve) => (found = resolve)))
  start()
  await weekView()
  await vi.waitFor(() => expect(check).toHaveBeenCalledOnce())
  const regions = [...document.querySelectorAll('[aria-live="polite"]')]
  found({ version: '0.3.0' } as Update)
  const text = await screen.findByText('tca 0.3.0 is available.')
  expect(regions).toContain(text)
})

test('the offer shows during account setup too', async () => {
  offer()
  start({ list_accounts: [], list_calendars: [] })
  expect(await screen.findByRole('heading', { name: 'Accounts' })).toBeTruthy()
  expect(await prompt()).toBeTruthy()
})

test('the offer waits behind the open Settings dialog, like the Week view', async () => {
  offer()
  start()
  const region = await prompt()
  await weekView()
  await fireEvent.keyDown(window, { key: ',', ctrlKey: true })
  expect(await screen.findByRole('dialog', { name: 'Settings' })).toBeTruthy()
  // jsdom keeps `inert` as a property, without the attribute.
  const inert = () => (region.parentElement as HTMLElement).inert
  expect(inert()).toBe(true)
  await fireEvent.click(button('Back to the calendar'))
  await vi.waitFor(() => expect(inert()).toBe(false))
})

test('Later hides the offer and installs nothing', async () => {
  const install = offer()
  start()
  await prompt()
  await fireEvent.click(button('Later'))
  noPrompt()
  expect(install).not.toHaveBeenCalled()
  expect(relaunch).not.toHaveBeenCalled()
})

test('Install update installs once, then restarts tca', async () => {
  let installed = () => {}
  const install = offer(() => new Promise((resolve) => (installed = resolve)))
  start()
  await prompt()
  await fireEvent.click(button('Install update'))
  const pending = button('Installing update…')
  expect(pending.disabled).toBe(true)
  // Later would hide how the install ends.
  expect(button('Later').disabled).toBe(true)
  await fireEvent.click(pending)
  expect(install).toHaveBeenCalledOnce()
  expect(relaunch).not.toHaveBeenCalled()

  installed()
  await vi.waitFor(() => expect(relaunch).toHaveBeenCalledOnce())
  expect(install).toHaveBeenCalledOnce()
  // tca is on its way out: nothing to press again.
  await flush()
  expect(button('Installing update…').disabled).toBe(true)
})

test('a download that stalls gives up in the end', async () => {
  const install = offer()
  start()
  await prompt()
  await fireEvent.click(button('Install update'))
  expect(install).toHaveBeenCalledWith(undefined, { timeout: 600_000 })
})

test('after a failed install the keyboard is back on Install update', async () => {
  let fail = (_: unknown) => {}
  offer(() => new Promise((_, reject) => (fail = reject)))
  start()
  await prompt()
  button('Install update').focus()
  await fireEvent.click(button('Install update'))
  // A browser drops the focus of a disabled button; jsdom has to be told.
  button('Installing update…').blur()
  fail('offline')
  await screen.findByRole('alert')
  await vi.waitFor(() => expect(document.activeElement).toBe(button('Install update')))
})

test('a failed install says so, keeps tca running and can be retried', async () => {
  const install = offer()
  install.mockRejectedValueOnce('Failed to install package')
  start()
  const region = await prompt()
  await fireEvent.click(button('Install update'))
  const alert = await within(region).findByRole('alert')
  expect(alert.textContent).toBe('The update failed: Failed to install package')
  showLanguage({ preference: 'de', locale: 'de-DE' })
  await vi.waitFor(() =>
    expect(alert.textContent).toBe('Das Update ist fehlgeschlagen: Failed to install package'),
  )
  showLanguage(ENGLISH)
  expect(relaunch).not.toHaveBeenCalled()
  expect(await weekView()).toBeTruthy()

  expect(button('Install update').disabled).toBe(false)
  await fireEvent.click(button('Install update'))
  await vi.waitFor(() => expect(relaunch).toHaveBeenCalledOnce())
  expect(install).toHaveBeenCalledTimes(2)
  expect(within(region).queryByRole('alert')).toBeNull()
})

test('a failed restart is shown the same way', async () => {
  offer()
  vi.mocked(relaunch).mockRejectedValueOnce(new Error('no restart'))
  start()
  const region = await prompt()
  await fireEvent.click(button('Install update'))
  expect((await within(region).findByRole('alert')).textContent).toBe(
    'The update failed: no restart',
  )
  expect(button('Install update').disabled).toBe(false)
})

test('the keyboard works the offer, whatever the Week view has selected', async () => {
  offer()
  // A Wednesday: the Event is on the week the view opens on, in any zone.
  vi.useFakeTimers({ toFake: ['Date'], now: new Date('2026-12-16T10:30:00Z') })
  const event = anOccurrence({
    title: 'Standup',
    start: { local: '', zoneId: 'UTC', instantUtc: '2026-12-16T12:00:00Z' },
    end: { local: '', zoneId: 'UTC', instantUtc: '2026-12-16T13:00:00Z' },
  })
  start({ get_calendar_range: { occurrences: [event] } })
  await prompt()
  await weekView()
  await screen.findAllByText('Standup')
  // An Event is selected: the Week view takes Enter and Tab for it.
  await fireEvent.keyDown(document.body, { key: 'Tab' })
  // `fireEvent` answers false when a handler took the key from the button.
  for (const name of ['Install update', 'Later'])
    for (const key of ['Enter', ' ', 'Tab'])
      expect(await fireEvent.keyDown(button(name), { key }), `${key} on ${name}`).toBe(true)
  // Shift+Tab leaves the Week view's first button for the offer above it.
  const month = document.querySelector('button.month')!
  expect(await fireEvent.keyDown(month, { key: 'Tab', shiftKey: true })).toBe(true)
})

test('the prompt reads in German when German is active', async () => {
  showLanguage({ preference: 'de', locale: 'de-DE' })
  offer()
  start()
  expect(await screen.findByText('tca 0.3.0 ist verfügbar.')).toBeTruthy()
  expect(button('Update installieren')).toBeTruthy()
  expect(button('Später')).toBeTruthy()
})
