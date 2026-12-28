// Copyright 2026 hrzlgnm
// SPDX-License-Identifier: MIT

// The in-app update of a `.deb` install (#653), through the whole app shell:
// only the updater and process plugins are stubbed.

import { cleanup, fireEvent, render, screen, within } from '@testing-library/svelte'
import { mdiUpdate } from '@mdi/js'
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

/** An update as the plugin hands it out: closed, it can't be installed. */
function anUpdate(
  version: string,
  downloadAndInstall: Update['downloadAndInstall'] = async () => {},
) {
  let closed = false
  return {
    version,
    downloadAndInstall: async (...args: Parameters<Update['downloadAndInstall']>) => {
      if (closed) throw new Error('The update is closed')
      return downloadAndInstall(...args)
    },
    close: vi.fn(async () => {
      closed = true
    }),
  } as unknown as Update
}

/** Offers tca 0.3.0, installed by `downloadAndInstall`. */
function offer(downloadAndInstall: Update['downloadAndInstall'] = async () => {}) {
  const install = vi.fn(downloadAndInstall)
  // A handle of its own for each check, as from the plugin.
  vi.mocked(check).mockImplementation(async () => anUpdate('0.3.0', install))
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
  found(anUpdate('0.3.0'))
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

// The palette's "Check for updates…" (#811).

const CHECK = 'Check for updates…'
const checkRow = (name = CHECK) => screen.queryByRole('option', { name })

/** Opens the palette on the rows matching `query`. */
async function openPalette(query: string) {
  await fireEvent.keyDown(window, { key: 'k', ctrlKey: true })
  await fireEvent.input(await screen.findByRole('combobox'), { target: { value: query } })
}
const pressEnter = () => fireEvent.keyDown(screen.getByRole('combobox'), { key: 'Enter' })

/** Runs the palette's update check, once the startup one has settled. */
async function checkAgain(query = 'update') {
  await openPalette(query)
  await vi.waitFor(() =>
    expect(screen.getByRole('option').getAttribute('aria-disabled')).not.toBe('true'),
  )
  await pressEnter()
}

test('a manual check offers the update the startup check was too early for', async () => {
  start()
  await weekView()
  await vi.waitFor(() => expect(check).toHaveBeenCalledOnce())
  const install = offer()
  await checkAgain()
  const region = await prompt()
  expect(within(region).getByText('tca 0.3.0 is available.')).toBeTruthy()
  expect(within(region).getByRole('button', { name: 'Install update' })).toBeTruthy()
  expect(within(region).getByRole('button', { name: 'Later' })).toBeTruthy()
  expect(region.contains(document.activeElement)).toBe(false)
  expect(screen.queryByRole('dialog')).toBeNull()
  // The Week view's controls still answer.
  await fireEvent.click(await weekView())
  expect(await screen.findByRole('dialog', { name: 'Commands' })).toBeTruthy()
  expect(check).toHaveBeenCalledTimes(2)
  expect(core?.calls('can_auto_update')).toHaveLength(1)
  expect(install).not.toHaveBeenCalled()
  expect(relaunch).not.toHaveBeenCalled()
})

test('the palette lists the check with an icon and no shortcut, with nothing else set up', async () => {
  start({ list_accounts: [], list_calendars: [] })
  await fireEvent.click(await screen.findByRole('button', { name: 'Open the week view' }))
  await openPalette('update')
  const row = checkRow()!
  expect(row.querySelector('svg path')?.getAttribute('d')).toBe(mdiUpdate)
  expect(row.querySelector('kbd')).toBeNull()
  await vi.waitFor(() => expect(checkRow()?.getAttribute('aria-disabled')).toBeNull())
})

test('an install that leaves updates to pacman has no such command', async () => {
  offer()
  start({ can_auto_update: false })
  await weekView()
  await openPalette('')
  expect(screen.getByRole('option', { name: 'About tca…' })).toBeTruthy()
  expect(checkRow()).toBeNull()
  await openPalette('update')
  expect(screen.queryByRole('option')).toBeNull()
  await pressEnter()
  await flush()
  expect(check).not.toHaveBeenCalled()
})

test('a manual check brings back an offer put off with Later', async () => {
  const install = offer()
  start()
  await prompt()
  await weekView()
  await fireEvent.click(button('Later'))
  noPrompt()
  await checkAgain()
  await prompt()
  expect(check).toHaveBeenCalledTimes(2)
  await fireEvent.click(button('Install update'))
  await vi.waitFor(() => expect(relaunch).toHaveBeenCalledOnce())
  expect(install).toHaveBeenCalledOnce()
})

test('a manual check says it is running, then that tca is up to date, for a while', async () => {
  start()
  await weekView()
  await vi.waitFor(() => expect(check).toHaveBeenCalledOnce())
  let answer = (_: Update | null) => {}
  vi.mocked(check).mockReturnValue(new Promise((resolve) => (answer = resolve)))
  await openPalette('update')
  await vi.waitFor(() => expect(checkRow()?.getAttribute('aria-disabled')).toBeNull())
  vi.useFakeTimers({ toFake: ['setTimeout', 'clearTimeout'] })
  await pressEnter()
  const pending = screen.getByText('Checking for updates…')
  const live = pending.closest('[aria-live="polite"]')
  expect(live).toBeTruthy()
  // However long that takes.
  await vi.advanceTimersByTimeAsync(20_000)
  expect(pending.isConnected).toBe(true)

  answer(null)
  await vi.advanceTimersByTimeAsync(0)
  expect(live?.contains(screen.getByText('tca is up to date.'))).toBe(true)
  expect(screen.queryByText('Checking for updates…')).toBeNull()
  expect(live?.contains(document.activeElement)).toBe(false)
  noPrompt()
  await vi.advanceTimersByTimeAsync(8_900)
  expect(screen.getByText('tca is up to date.')).toBeTruthy()
  await vi.advanceTimersByTimeAsync(200)
  expect(screen.queryByText('tca is up to date.')).toBeNull()
})

test('a failed manual check says so without the reason, and the next one can succeed', async () => {
  const logged: unknown[] = []
  start({ forward_frontend_log: (args: unknown) => void logged.push(args) })
  await weekView()
  await vi.waitFor(() => expect(check).toHaveBeenCalledOnce())
  vi.mocked(check).mockRejectedValue('404 from https://github.com/: <h1>Not Found</h1>')
  await checkAgain()
  expect(await screen.findByText("Couldn't check for updates.")).toBeTruthy()
  expect(document.body.textContent).not.toMatch(/404|github|Not Found/)
  expect(logged).toHaveLength(1)
  expect(logged[0]).toMatchObject({ level: 'warn', category: 'frontend' })
  expect(JSON.stringify(logged)).not.toMatch(/404|github|Not Found/)
  expect(screen.queryByRole('alert')).toBeNull()
  noPrompt()

  offer()
  await checkAgain()
  await prompt()
  expect(screen.queryByText("Couldn't check for updates.")).toBeNull()
})

test('a failed startup check can be made up for by hand', async () => {
  vi.mocked(check).mockRejectedValueOnce('offline')
  start()
  await weekView()
  await vi.waitFor(() => expect(check).toHaveBeenCalledOnce())
  offer()
  await checkAgain()
  expect(await prompt()).toBeTruthy()
})

test('only one check runs at a time', async () => {
  let answer = (_: Update | null) => {}
  vi.mocked(check).mockReturnValue(new Promise((resolve) => (answer = resolve)))
  start()
  await weekView()
  await vi.waitFor(() => expect(check).toHaveBeenCalledOnce())
  // The startup check is still out, and says nothing of it.
  await openPalette('update')
  expect(checkRow()?.getAttribute('aria-disabled')).toBe('true')
  await pressEnter()
  await fireEvent.click(checkRow()!)
  expect(screen.queryByText('Checking for updates…')).toBeNull()
  answer(null)
  await vi.waitFor(() => expect(checkRow()?.getAttribute('aria-disabled')).toBeNull())

  vi.mocked(check).mockReturnValue(new Promise((resolve) => (answer = resolve)))
  await pressEnter()
  await openPalette('update')
  expect(checkRow()?.getAttribute('aria-disabled')).toBe('true')
  await pressEnter()
  expect(check).toHaveBeenCalledTimes(2)
  answer(anUpdate('0.3.0'))
  expect(await screen.findAllByText('tca 0.3.0 is available.')).toHaveLength(1)
  expect(check).toHaveBeenCalledTimes(2)
})

test('no check starts while an update is being installed', async () => {
  const install = offer(() => new Promise(() => {}))
  start()
  await prompt()
  await weekView()
  await fireEvent.click(button('Install update'))
  await openPalette('update')
  expect(checkRow()?.getAttribute('aria-disabled')).toBe('true')
  await pressEnter()
  await flush()
  expect(check).toHaveBeenCalledOnce()
  expect(install).toHaveBeenCalledOnce()
  expect(button('Installing update…')).toBeTruthy()
})

test('a check still out when the install starts leaves the update being installed alone', async () => {
  let installed = () => {}
  const install = offer(() => new Promise((resolve) => (installed = resolve)))
  start()
  await prompt()
  await weekView()
  let answer = (_: Update | null) => {}
  vi.mocked(check).mockReturnValue(new Promise((resolve) => (answer = resolve)))
  await checkAgain()
  // The offer stays usable meanwhile.
  await fireEvent.click(button('Install update'))
  expect(screen.queryByText('Checking for updates…')).toBeNull()
  answer(anUpdate('0.4.0'))
  await flush()
  expect(screen.getByText('tca 0.3.0 is available.')).toBeTruthy()
  installed()
  await vi.waitFor(() => expect(relaunch).toHaveBeenCalledOnce())
  expect(install).toHaveBeenCalledOnce()
})

test.each([
  { how: 'fails', again: () => vi.mocked(check).mockRejectedValue('offline') },
  { how: 'finds nothing', again: () => vi.mocked(check).mockResolvedValue(null) },
  { how: 'finds it again', again: () => {} },
])('an offer on screen survives a manual check that $how', async ({ how, again }) => {
  const install = offer()
  start()
  const region = await prompt()
  await weekView()
  again()
  await checkAgain()
  await vi.waitFor(() => expect(check).toHaveBeenCalledTimes(2))
  await vi.waitFor(() => expect(screen.queryByText('Checking for updates…')).toBeNull())
  expect(within(region).getByText('tca 0.3.0 is available.')).toBeTruthy()
  expect(screen.queryByText('tca is up to date.')).toBeNull()
  if (how === 'fails') expect(screen.getByText("Couldn't check for updates.")).toBeTruthy()
  await fireEvent.click(button('Install update'))
  await vi.waitFor(() => expect(install).toHaveBeenCalledOnce())
})

test('a failed install stays on screen until a check brings a fresh offer', async () => {
  offer().mockRejectedValue('no space left')
  start()
  await prompt()
  await weekView()
  // The install fails while a check is still out, whose answer comes too late.
  let answer = (_: Update | null) => {}
  vi.mocked(check).mockReturnValue(new Promise((resolve) => (answer = resolve)))
  await checkAgain()
  await fireEvent.click(button('Install update'))
  await screen.findByRole('alert')
  answer(anUpdate('0.4.0'))
  await flush()
  expect(screen.getByText('tca 0.3.0 is available.')).toBeTruthy()
  expect(screen.getByRole('alert').textContent).toBe('The update failed: no space left')

  vi.mocked(check).mockRejectedValue('offline')
  await checkAgain()
  await screen.findByText("Couldn't check for updates.")
  expect(screen.getByRole('alert')).toBeTruthy()

  const install = offer()
  await checkAgain()
  await vi.waitFor(() => expect(screen.queryByRole('alert')).toBeNull())
  await fireEvent.click(button('Install update'))
  await vi.waitFor(() => expect(install).toHaveBeenCalledOnce())
})

test('a check overtaken by a failed install does not undo Later', async () => {
  offer().mockRejectedValue('no space left')
  start()
  await prompt()
  await weekView()
  let answer = (_: Update | null) => {}
  vi.mocked(check).mockReturnValue(new Promise((resolve) => (answer = resolve)))
  await checkAgain()
  await fireEvent.click(button('Install update'))
  await screen.findByRole('alert')
  await fireEvent.click(button('Later'))
  noPrompt()
  answer(anUpdate('0.3.0'))
  await flush()
  noPrompt()

  // Asked again, it is offered again.
  offer()
  await checkAgain()
  expect(await prompt()).toBeTruthy()
})

test('an update tca lets go of is closed, one that can be retried is not', async () => {
  const failing = () => Promise.reject('no space left')
  const first = anUpdate('0.3.0', failing)
  const late = anUpdate('0.4.0')
  const second = anUpdate('0.4.0')
  // Closing is best effort: a failure is nobody's concern.
  vi.mocked(second.close).mockRejectedValue('gone')
  vi.mocked(check).mockResolvedValue(first)
  start()
  await prompt()
  await weekView()

  // The install fails, and overtakes a check still out.
  let answer = (_: Update | null) => {}
  vi.mocked(check).mockReturnValue(new Promise((resolve) => (answer = resolve)))
  await checkAgain()
  await fireEvent.click(button('Install update'))
  await screen.findByRole('alert')
  answer(late)
  await vi.waitFor(() => expect(late.close).toHaveBeenCalledOnce())
  expect(first.close).not.toHaveBeenCalled()

  // A newer offer takes its place.
  vi.mocked(check).mockResolvedValue(second)
  await checkAgain()
  await screen.findByText('tca 0.4.0 is available.')
  expect(first.close).toHaveBeenCalledOnce()
  expect(second.close).not.toHaveBeenCalled()

  await fireEvent.click(button('Later'))
  noPrompt()
  expect(second.close).toHaveBeenCalledOnce()
  await flush()
  expect(first.close).toHaveBeenCalledOnce()
  expect(late.close).toHaveBeenCalledOnce()
})

test('the command and its statuses read in German, also when the language changes', async () => {
  showLanguage({ preference: 'de', locale: 'de-DE' })
  start()
  await screen.findByRole('button', { name: /Befehle/ })
  await vi.waitFor(() => expect(check).toHaveBeenCalledOnce())
  let answer = (_: Update | null) => {}
  vi.mocked(check).mockReturnValue(new Promise((resolve) => (answer = resolve)))
  await checkAgain('Nach Updates suchen…')
  expect(await screen.findByText('Suche nach Updates…')).toBeTruthy()
  showLanguage(ENGLISH)
  expect(await screen.findByText('Checking for updates…')).toBeTruthy()
  showLanguage({ preference: 'de', locale: 'de-DE' })
  answer(null)
  expect(await screen.findByText('tca ist auf dem neuesten Stand.')).toBeTruthy()
  showLanguage(ENGLISH)
  expect(await screen.findByText('tca is up to date.')).toBeTruthy()

  vi.mocked(check).mockRejectedValue('offline')
  await checkAgain()
  expect(await screen.findByText("Couldn't check for updates.")).toBeTruthy()
  showLanguage({ preference: 'de', locale: 'de-DE' })
  expect(await screen.findByText('Die Suche nach Updates ist fehlgeschlagen.')).toBeTruthy()
})
