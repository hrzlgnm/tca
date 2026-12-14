// Copyright 2026 hrzlgnm
// SPDX-License-Identifier: MIT

// Creating, viewing and editing Events in the week view (decision #12),
// driven through the DOM against a mocked core.

import { clearMocks, mockIPC } from '@tauri-apps/api/mocks'
import { cleanup, fireEvent, render, screen, waitFor, within } from '@testing-library/svelte'
import { afterEach, beforeEach, expect, test, vi } from 'vitest'
import type { MutationResult, OccurrenceDetail, OccurrenceView } from '../api'
import { columns, weekDays } from './layout'
import WeekView from './WeekView.svelte'

type Args = Record<string, unknown>

const calendars = [
  { id: 1, accountId: 1, name: 'Work' },
  { id: 2, accountId: 1, name: 'Home' },
]

function timed(
  title: string,
  startUtc: string,
  endUtc: string,
  more: Partial<OccurrenceView> = {},
): OccurrenceView {
  const at = (instantUtc: string) => ({ local: '', zoneId: 'UTC', instantUtc })
  return {
    id: { calendarId: 1, uid: title, recurrenceId: null },
    title,
    allDay: false,
    start: at(startUtc),
    end: at(endUtc),
    isSeries: false,
    isOverride: false,
    isInvitation: false,
    foreignZone: false,
    readOnly: false,
    pending: false,
    conflict: false,
    trackedEntryId: null,
    ...more,
  }
}

const standup = () => timed('Standup', '2026-12-16T09:00:00Z', '2026-12-16T09:15:00Z')

function detailOf(occurrence: OccurrenceView, more: Partial<OccurrenceDetail> = {}) {
  return {
    occurrence,
    calendarName: 'Work',
    location: null,
    originalZone: 'UTC',
    organizer: null,
    attendees: [],
    replyState: null,
    ...more,
  }
}

const result = (changeId: number | null, upserted: OccurrenceView[] = []): MutationResult => ({
  changeId,
  upserted,
  removed: [],
})

/** Serves the week and records every mutation the view sends. */
function serve(occurrences: OccurrenceView[], more: Record<string, (args: Args) => unknown> = {}) {
  const sent: [string, Args][] = []
  mockIPC(
    (cmd, args) => {
      if (cmd === 'list_calendars') return calendars
      if (cmd === 'get_range') return { occurrences }
      if (cmd === 'get_occurrence') {
        const { id } = args as { id: OccurrenceView['id'] }
        const found = occurrences.find((one) => one.id.uid === id.uid)!
        return more.get_occurrence?.(args as Args) ?? detailOf(found)
      }
      sent.push([cmd, args as Args])
      const handler = more[cmd]
      if (handler) return handler(args as Args)
      if (cmd === 'undo_change') return 1
      return result(7)
    },
    { shouldMockEvents: true },
  )
  return sent
}

const HOUR = 60
const WIDTH = 700

/** Gives the grid a box, so pointers land on days and times. */
function sizeGrid() {
  const grid = document.querySelector<HTMLElement>('.grid')!
  grid.getBoundingClientRect = () => new DOMRect(0, 0, WIDTH, 24 * HOUR)
  return grid
}

/** Where a day and a time of the shown week are on the sized grid. */
function point(day: number, hours: number) {
  const days = weekDays('2026-12-16')
  const column = columns(days, '2026-12-16')[day]
  return { clientX: ((column.left + column.width / 2) / 100) * WIDTH, clientY: hours * HOUR }
}

/** Presses on `target` and drags to `to`; the grid holds the pointer
 * from then on, as its pointer capture does in the app. */
async function drag(target: Element, from: { clientX: number; clientY: number }, to: typeof from) {
  const grid = document.querySelector('.grid')!
  await fireEvent.pointerDown(target, { ...from, button: 0, pointerId: 1 })
  await fireEvent.pointerMove(grid, { ...to, pointerId: 1 })
  await fireEvent.pointerUp(grid, { ...to, pointerId: 1 })
}

beforeEach(() => {
  // Wednesday, December 16th, 2026, 10:30 UTC.
  vi.useFakeTimers({ toFake: ['Date'], now: new Date('2026-12-16T10:30:00Z') })
})

afterEach(async () => {
  cleanup()
  await new Promise((resolve) => setTimeout(resolve))
  clearMocks()
  vi.useRealTimers()
})

test('a click opens the popover, Enter saves what changed, and the toast undoes it', async () => {
  const sent = serve([standup()], {
    get_occurrence: () => detailOf(standup(), { location: 'Room 1' }),
  })
  render(WeekView, { zone: 'UTC' })
  sizeGrid()
  const card = await screen.findByRole('article', { name: /Standup/ })
  await fireEvent.pointerDown(card, { ...point(2, 9.1), button: 0, pointerId: 1 })
  await fireEvent.pointerUp(card, { ...point(2, 9.1), pointerId: 1 })

  const popover = await screen.findByRole('dialog', { name: 'Standup' })
  const location = within(popover).getByRole('textbox', { name: 'Location' }) as HTMLInputElement
  await waitFor(() => expect(location.value).toBe('Room 1'))
  const title = within(popover).getByRole('textbox', { name: 'Title' })
  await fireEvent.input(title, { target: { value: 'Daily' } })
  await fireEvent.keyDown(title, { key: 'Enter' })

  await waitFor(() =>
    expect(sent).toEqual([
      [
        'update_event',
        { id: standup().id, fields: { title: 'Daily' }, scope: 'all', displayZone: 'UTC' },
      ],
    ]),
  )
  expect(screen.queryByRole('dialog')).toBeNull()
  const toast = await screen.findByRole('status')
  expect(toast.textContent).toContain('Saved “Daily”')
  await fireEvent.click(within(toast).getByRole('button', { name: /Undo/ }))
  await waitFor(() => expect(sent.at(-1)).toEqual(['undo_change', { changeId: 7 }]))
})

test('Tab selects in time order, and Alt+arrows move a one-off on each nudge', async () => {
  const later = timed('Review', '2026-12-16T14:00:00Z', '2026-12-16T15:00:00Z')
  const sent = serve([standup(), later])
  render(WeekView, { zone: 'UTC' })
  await screen.findByRole('article', { name: /Standup/ })

  await fireEvent.keyDown(window, { key: 'Tab' })
  await fireEvent.keyDown(window, { key: 'Tab' })
  expect(screen.getByRole('article', { current: true }).getAttribute('aria-label')).toMatch(
    /^Review/,
  )
  expect(document.querySelector('.status')?.textContent).toContain('Review')
  await fireEvent.keyDown(window, { key: 'Tab', shiftKey: true })
  await fireEvent.keyDown(window, { key: 'ArrowDown', altKey: true })
  await fireEvent.keyDown(window, { key: 'ArrowDown', altKey: true, shiftKey: true })
  await waitFor(() => expect(sent).toHaveLength(2))
  expect(sent.map(([, args]) => args.fields)).toEqual([
    { start: '2026-12-16T09:15', end: '2026-12-16T09:30' },
    { start: '2026-12-16T09:00', end: '2026-12-16T09:30' },
  ])

  await fireEvent.keyDown(window, { key: 'Escape' })
  expect(screen.queryByRole('article', { current: true })).toBeNull()
})

test('a Series stays put, and a save on it asks the scope the core can apply', async () => {
  const weekly = timed('Weekly', '2026-12-16T09:00:00Z', '2026-12-16T10:00:00Z', {
    id: { calendarId: 1, uid: 'Weekly', recurrenceId: '20261216T090000Z' },
    isSeries: true,
  })
  const sent = serve([weekly])
  render(WeekView, { zone: 'UTC' })
  await screen.findByRole('article', { name: /Weekly/ })
  await fireEvent.keyDown(window, { key: 'Tab' })
  await fireEvent.keyDown(window, { key: 'ArrowDown', altKey: true })
  expect((await screen.findByRole('status')).textContent).toContain('Series editing')

  await fireEvent.keyDown(window, { key: 'Enter' })
  const popover = await screen.findByRole('dialog', { name: 'Weekly' })
  const title = within(popover).getByRole('textbox', { name: 'Title' })
  await fireEvent.input(title, { target: { value: 'Weekly sync' } })
  await fireEvent.keyDown(title, { key: 'Enter' })
  const scope = await screen.findByRole('listbox', { name: /Save changes/ })
  // Until Series editing lands only All applies: the others show, disabled.
  expect(within(scope).getByRole('option', { selected: true }).textContent).toContain('All')
  expect(
    within(scope)
      .getAllByRole('option')
      .map((option) => option.getAttribute('aria-disabled')),
  ).toEqual(['true', 'true', 'false'])
  await fireEvent.keyDown(scope, { key: '1' })
  expect(sent).toEqual([])
  await fireEvent.keyDown(scope, { key: 'Enter' })
  await waitFor(() =>
    expect(sent).toEqual([
      [
        'update_event',
        { id: weekly.id, fields: { title: 'Weekly sync' }, scope: 'all', displayZone: 'UTC' },
      ],
    ]),
  )
})

test('dragging on empty grid opens a new Event popover, and Enter creates it', async () => {
  const sent = serve([])
  render(WeekView, { zone: 'UTC' })
  await screen.findByRole('button', { name: /W51/ })
  const grid = sizeGrid()
  await drag(grid, point(3, 13), point(3, 14.5))

  const popover = await screen.findByRole('dialog', { name: 'New Event' })
  expect((within(popover).getByRole('textbox', { name: 'Title' }) as HTMLInputElement).value).toBe(
    '',
  )
  await fireEvent.change(within(popover).getByRole('combobox', { name: 'Calendar' }), {
    target: { value: '2' },
  })
  const title = within(popover).getByRole('textbox', { name: 'Title' })
  await fireEvent.input(title, { target: { value: 'Focus' } })
  await fireEvent.keyDown(title, { key: 'Enter' })
  await waitFor(() =>
    expect(sent).toEqual([
      [
        'create_event',
        {
          event: {
            calendarId: 2,
            title: 'Focus',
            start: '2026-12-17T13:00',
            end: '2026-12-17T14:30',
          },
          displayZone: 'UTC',
        },
      ],
    ]),
  )
})

test('dragging a card moves it, and dragging its bottom edge resizes it', async () => {
  const sent = serve([standup()])
  render(WeekView, { zone: 'UTC' })
  const card = await screen.findByRole('article', { name: /Standup/ })
  sizeGrid()
  card.getBoundingClientRect = () => new DOMRect(0, 9 * HOUR, 50, 15)
  await drag(card, point(2, 9.1), point(4, 11.1))
  await waitFor(() => expect(sent).toHaveLength(1))
  expect(sent[0][1].fields).toEqual({ start: '2026-12-18T11:00', end: '2026-12-18T11:15' })

  const moved = await screen.findByRole('article', { name: /Standup/ })
  moved.getBoundingClientRect = () => new DOMRect(0, 9 * HOUR, 50, 15)
  await drag(moved, point(2, 9.24), point(2, 10))
  await waitFor(() => expect(sent).toHaveLength(2))
  expect(sent[1][1].fields).toEqual({ start: '2026-12-16T09:00', end: '2026-12-16T10:00' })
})

test('typing an Event in the palette previews it and Enter creates it', async () => {
  const sent = serve([])
  render(WeekView, { zone: 'UTC' })
  await screen.findByRole('button', { name: /W51/ })
  await fireEvent.keyDown(window, { key: 'n' })
  const input = screen.getByRole('combobox', { name: 'Command' })
  await fireEvent.input(input, { target: { value: 'Lunch with Ana fri 13-14 @Café Lotte #home' } })

  expect(screen.getByRole('option', { selected: true }).textContent).toContain(
    'Create “Lunch with Ana”, Fri 13:00–14:00 in Home',
  )
  expect(document.querySelector('.ev.ghost')?.getAttribute('aria-label')).toBe(
    'Lunch with Ana, 13:00–14:00',
  )
  await fireEvent.keyDown(input, { key: 'Enter' })
  await waitFor(() =>
    expect(sent).toEqual([
      [
        'create_event',
        {
          event: {
            calendarId: 2,
            title: 'Lunch with Ana',
            location: 'Café Lotte',
            start: '2026-12-18T13:00',
            end: '2026-12-18T14:00',
          },
          displayZone: 'UTC',
        },
      ],
    ]),
  )
  expect(document.querySelector('.ev.ghost')).toBeNull()
})

test('an Invitation shows its details read-only, and keys do not move it', async () => {
  const invite = timed('Board', '2026-12-16T13:00:00Z', '2026-12-16T14:00:00Z', {
    isInvitation: true,
    readOnly: true,
  })
  const sent = serve([invite], {
    get_occurrence: () =>
      detailOf(invite, {
        organizer: { email: 'boss@example.com', name: 'Boss' },
        attendees: [{ email: 'me@example.com', name: null, partstat: 'needsAction', isMe: true }],
      }),
  })
  render(WeekView, { zone: 'UTC' })
  await screen.findByRole('article', { name: /Board/ })
  await fireEvent.keyDown(window, { key: 'Tab' })
  await fireEvent.keyDown(window, { key: 'ArrowDown', altKey: true })
  expect(sent).toEqual([])
  expect((await screen.findByRole('status')).textContent).toContain('Only a Reply')

  await fireEvent.keyDown(window, { key: 'Enter' })
  const popover = await screen.findByRole('dialog', { name: 'Board' })
  expect(within(popover).queryByRole('textbox')).toBeNull()
  await waitFor(() => expect(popover.textContent).toContain('Organized by Boss'))
  expect(popover.textContent).toContain('me@example.com (you)')
})

test('Delete on a one-off deletes it, and Ctrl Z undoes the last change', async () => {
  const sent = serve([standup()], { delete_event: () => result(9) })
  render(WeekView, { zone: 'UTC' })
  await screen.findByRole('article', { name: /Standup/ })
  await fireEvent.keyDown(window, { key: 'Tab' })
  await fireEvent.keyDown(window, { key: 'Delete' })
  await waitFor(() => expect(sent).toHaveLength(1))
  expect(sent[0]).toEqual(['delete_event', { id: standup().id, scope: 'all', displayZone: 'UTC' }])
  await fireEvent.keyDown(window, { key: 'z', ctrlKey: true })
  await waitFor(() => expect(sent.at(-1)).toEqual(['undo_change', { changeId: 9 }]))
})
