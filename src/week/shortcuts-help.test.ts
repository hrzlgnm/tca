// Copyright 2026 hrzlgnm
// SPDX-License-Identifier: MIT

// The keyboard shortcuts help (#761): opening and closing it with `?`, where
// `?` stands down, and which keys it lists.

import { cleanup, fireEvent, render, screen, waitFor, within } from '@testing-library/svelte'
import { afterEach, beforeEach, expect, test, vi } from 'vitest'
import { ENGLISH, showLanguage } from '../i18n/i18n.svelte'
import {
  aCalendar,
  aDetail,
  anOccurrence,
  aTimeEntry,
  fakeCore,
  rangeReads,
  zoned,
  type FakeCore,
  type FakeOverrides,
} from '../testing/fake-core'
import WeekView from './WeekView.svelte'

const planning = anOccurrence({
  title: 'Planning',
  start: zoned('2026-12-16T13:00:00Z'),
  end: zoned('2026-12-16T14:00:00Z'),
})
const ada = { email: 'ada@example.org', userName: 'Ada', needsLogin: false, editLock: null }

let core: FakeCore

async function open(overrides: FakeOverrides = {}) {
  core = fakeCore({
    list_calendars: [aCalendar({ id: 1, name: 'Work' })],
    ...rangeReads(() => ({ occurrences: [planning], timeEntries: [aTimeEntry()] })),
    get_occurrence: aDetail(planning),
    refresh_time_entries: null,
    ...overrides,
  })
  render(WeekView, { zone: 'UTC', onsettings: () => {} })
  await screen.findByRole('article', { name: /^Planning/ })
}
const withTracker = { get_clockodo_status: ada }

/** Presses a key where the focus is, as the keyboard does. */
const press = (key: string, more: KeyboardEventInit = {}) =>
  fireEvent.keyDown(document.activeElement ?? document.body, { key, ...more })
const NAME = 'Keyboard shortcuts'
const help = () => screen.findByRole('dialog', { name: NAME })
const helpGone = () =>
  waitFor(() => expect(screen.queryByRole('dialog', { name: NAME })).toBeNull())
const noHelp = () => expect(screen.queryByRole('dialog', { name: NAME })).toBeNull()
const title = () => screen.getByRole('button', { name: /W\d+/ }).textContent

/** What the help lists: its groups' headings, each with its keys by
 *  description. */
async function listed() {
  const dialog = await help()
  return Object.fromEntries(
    within(dialog)
      .getAllByRole('heading', { level: 3 })
      .map((heading) => [
        heading.textContent,
        Object.fromEntries(
          [...heading.parentElement!.querySelectorAll('dl > div')].map((row) => [
            row.querySelector('dd')!.textContent,
            [...row.querySelectorAll('dt kbd')].map((key) => key.textContent),
          ]),
        ),
      ]),
  )
}

beforeEach(() => {
  localStorage.clear()
  // Wednesday, December 16th, 2026, 10:30 UTC.
  vi.useFakeTimers({ toFake: ['Date'], now: new Date('2026-12-16T10:30:00Z') })
})

afterEach(async () => {
  cleanup()
  showLanguage(ENGLISH)
  vi.useRealTimers()
  await new Promise((resolve) => setTimeout(resolve))
  core?.close()
})

test('? opens the help, and Esc, ? and Close each close it', async () => {
  await open()
  const closings = [
    () => press('Escape'),
    () => press('?'),
    async () => fireEvent.click(within(await help()).getByRole('button', { name: 'Close' })),
  ]
  for (const close of closings) {
    await press('?')
    await help()
    await close()
    await helpGone()
  }
})

test('a held ? neither closes the help it opened nor opens it again', async () => {
  await open()
  await press('?')
  await help()
  await press('?', { repeat: true })
  expect(await help()).toBeTruthy()
  await press('?')
  await press('?', { repeat: true })
  await helpGone()
})

test('? with Ctrl, Alt or Cmd held does nothing', async () => {
  await open()
  for (const held of [{ ctrlKey: true }, { altKey: true }, { metaKey: true }]) {
    await press('?', held)
    noHelp()
  }
})

test('the palette has the help as a command, with its ? badge', async () => {
  await open()
  await press('/')
  const option = screen.getByRole('option', { name: /^Keyboard shortcuts/ })
  expect(option.querySelector('kbd')?.textContent).toBe('?')
  await fireEvent.click(option)
  await help()
  await waitFor(() => expect(screen.queryByRole('dialog', { name: 'Commands' })).toBeNull())
  await press('Escape')
  await helpGone()
  expect(document.activeElement).toBe(screen.getByRole('button', { name: /Commands/ }))
})

test('the selected Event stays selected', async () => {
  await open()
  await press('Tab')
  expect(document.querySelector('.status')?.textContent).toMatch(/Planning.*deselect/s)
  await press('?')
  await help()
  await press('Escape')
  await helpGone()
  expect(document.querySelector('.status')?.textContent).toMatch(/Planning.*deselect/s)
  expect(document.activeElement).toBe(document.body)
})

test('a held Esc closes the help and nothing more', async () => {
  await open()
  await press('Tab')
  await press('?')
  await help()
  await press('Escape')
  await press('Escape', { repeat: true })
  await helpGone()
  expect(document.querySelector('.status')?.textContent).toMatch(/Planning.*deselect/s)
  await press('Escape')
  expect(document.querySelector('.status')).toBeNull()
})

test('a focused Time entry has the focus again', async () => {
  await open(withTracker)
  const entry = await waitFor(() => {
    const run = document.querySelector<HTMLElement>('button.run')
    expect(run).toBeTruthy()
    return run!
  })
  entry.focus()
  await press('?')
  await help()
  expect(document.activeElement).not.toBe(entry)
  await press('?')
  await helpGone()
  expect(document.activeElement).toBe(entry)
})

test('a press beside the help leaves it open, and a second Close keeps the focus returned', async () => {
  await open(withTracker)
  const entry = await waitFor(() => {
    const run = document.querySelector<HTMLElement>('button.run')
    expect(run).toBeTruthy()
    return run!
  })
  entry.focus()
  await press('?')
  const close = within(await help()).getByRole('button', { name: 'Close' })
  // The browser moves the focus on a mousedown nothing prevented.
  const scrim = document.querySelector('.scrim')!
  await fireEvent.pointerDown(scrim)
  expect(await fireEvent.mouseDown(scrim)).toBe(false)
  expect(document.activeElement).toBe(close)
  // A double click: the second one lands while the help fades out.
  await fireEvent.click(close)
  await fireEvent.click(close)
  expect(document.activeElement).toBe(entry)
})

test('Tab stays inside the help, also from the week behind it', async () => {
  await open()
  await press('?')
  const close = within(await help()).getByRole('button', { name: 'Close' })
  expect(document.activeElement).toBe(close)
  await press('Tab')
  expect(document.activeElement).toBe(close)
  close.blur()
  await press('Tab', { shiftKey: true })
  expect(document.activeElement).toBe(close)
})

test('? types a question mark in the palette', async () => {
  await open()
  await press('/')
  expect(document.activeElement).toBe(screen.getByRole('combobox', { name: 'Command' }))
  await press('?')
  noHelp()
})

test('? stands down in an open Event, its fields and the mini-month', async () => {
  await open()
  await press('Tab')
  await press('Enter')
  const popover = await screen.findByRole('dialog')
  await press('?')
  noHelp()
  await fireEvent.keyDown(await within(popover).findByDisplayValue('Planning'), { key: '?' })
  noHelp()
  await press('Escape')
  await waitFor(() => expect(screen.queryByRole('dialog')).toBeNull())

  await press('m')
  await screen.findByRole('dialog', { name: 'Pick a week' })
  await press('?')
  noHelp()
})

test('no week view shortcut runs while the help is open', async () => {
  await open({
    get_undo_state: {
      undo: { id: 7, kind: 'edit', title: 'Planning', reversible: true },
      redo: null,
    },
  })
  const week = title()
  await press('?')
  await help()
  await press('l')
  await press('n')
  await press('z', { ctrlKey: true })
  await press('k', { ctrlKey: true })
  await press('Delete')
  expect(title()).toBe(week)
  expect(screen.queryByRole('dialog', { name: 'Commands' })).toBeNull()
  expect(core.calls('undo')).toEqual([])
  expect(await help()).toBeTruthy()
})

test('a drag held as the help opens is dropped, not applied behind it', async () => {
  await open()
  const grid = document.querySelector<HTMLElement>('.grid')!
  grid.getBoundingClientRect = () => new DOMRect(0, 0, 700, 24 * 60)
  const card = screen.getByRole('article', { name: /^Planning/ })
  const at = card.style.top
  const pointer = (clientY: number) => ({ clientX: 250, clientY, button: 0, pointerId: 1 })
  await fireEvent.pointerDown(card, pointer(13.5 * 60))
  await fireEvent.pointerMove(grid, pointer(15.5 * 60))
  const moved = () => screen.getByRole('article', { name: /^Planning/ }).style.top
  expect(moved()).not.toBe(at)
  await press('?')
  await help()
  await fireEvent.pointerUp(grid, pointer(15.5 * 60))
  expect(moved()).toBe(at)
  expect(core.calls('update_event')).toEqual([])
})

test('an Event opened from a notification takes the help’s place', async () => {
  await open()
  await press('?')
  await help()
  await core.emit('openOccurrence', planning.id)
  await helpGone()
  expect(await screen.findByRole('dialog')).toBeTruthy()
})

test('without a Time tracker, no Time tracking key is listed', async () => {
  await open()
  await press('?')
  expect(await listed()).toEqual({
    General: {
      Commands: ['Ctrl K', '/'],
      Settings: ['Ctrl ,'],
      Undo: ['Ctrl Z'],
      Redo: ['Ctrl Shift Z'],
      'Switch between light and dark theme': ['d'],
      'Keyboard shortcuts': ['?'],
    },
    Week: {
      'Go to today': ['t'],
      'Previous week': ['h'],
      'Next week': ['l'],
      'Pick a week': ['m'],
      'Show or hide weekend': ['W'],
    },
    Create: { 'New Event': ['n'], 'Paste what was copied': ['Ctrl V'] },
    'Selected Event': {
      'Next or previous Event': ['Tab', 'Shift Tab'],
      Open: ['Enter'],
      Move: ['Alt ←↑↓→'],
      'Change length': ['Alt ⇧ ↑↓'],
      Copy: ['Ctrl C'],
      Delete: ['Del'],
      Deselect: ['Esc'],
    },
  })
})

test('with a Time tracker, its keys are listed with nothing selected', async () => {
  await open(withTracker)
  await screen.findByRole('button', { name: 'Book an Absence' })
  await press('?')
  const groups = await listed()
  expect(groups.Week['Next view']).toEqual(['w'])
  expect(groups.Create['New Time entry']).toEqual(['b'])
  expect(groups.Create['Book an Absence in Clockodo']).toEqual(['a'])
  expect(groups['Selected Event']['Track in Clockodo']).toEqual(['c'])
  expect(groups['Focused Time entry']).toEqual({
    'Next or previous Time entry': ['Tab', 'Shift Tab'],
    Open: ['Enter'],
    Move: ['Alt ←↑↓→'],
    'Change length': ['Alt ⇧ ↑↓'],
    Copy: ['Ctrl C'],
    Leave: ['Esc'],
  })
})

test('a Time tracker that needs login lists no key that books', async () => {
  await open({ get_clockodo_status: { ...ada, needsLogin: true } })
  await screen.findByRole('group', { name: 'Week view' })
  await press('?')
  const groups = await listed()
  expect(Object.keys(groups.Create)).toEqual(['New Event', 'Paste what was copied'])
  expect(groups.Week['Next view']).toEqual(['w'])
})

test('every badge in the palette is also in the help', async () => {
  await open({
    ...withTracker,
    get_undo_state: {
      undo: { id: 7, kind: 'edit', title: 'Planning', reversible: true },
      redo: { id: 8, kind: 'edit', title: 'Planning', reversible: true },
    },
  })
  await screen.findByRole('button', { name: 'Book an Absence' })
  await press('Tab')
  await press('c', { ctrlKey: true })
  await press('/')
  const badges = screen
    .getAllByRole('option')
    .flatMap((option) => option.querySelector('kbd')?.textContent ?? [])
  // What only the moment offers is there to be checked.
  expect(badges).toEqual(
    expect.arrayContaining(['c', 'Ctrl C', 'Ctrl V', 'Ctrl Z', 'Ctrl Shift Z', 'a', 'b', 'w', '?']),
  )
  await press('Escape')
  await press('?')
  const keys = Object.values(await listed()).flatMap((group) => Object.values(group).flat())
  expect(badges.filter((badge) => !keys.includes(badge))).toEqual([])
})

test('the help follows the language, its keys unchanged', async () => {
  await open()
  await press('?')
  await help()
  showLanguage({ preference: 'de', locale: 'de-DE' })
  const dialog = await screen.findByRole('dialog', { name: 'Tastenkürzel' })
  expect(within(dialog).getByRole('heading', { name: 'Ausgewählter Termin' })).toBeTruthy()
  expect(within(dialog).getByText('Kopiertes einfügen')).toBeTruthy()
  expect(within(dialog).getByRole('button', { name: 'Schließen' })).toBeTruthy()
  expect(within(dialog).getByText('Ctrl Shift Z')).toBeTruthy()
})
