// Copyright 2026 hrzlgnm
// SPDX-License-Identifier: MIT

// Per-Calendar visibility (issue #145): the legend toggles a Calendar's
// Events out of the week view, and only out of the view.

import { clearMocks, mockIPC } from '@tauri-apps/api/mocks'
import { cleanup, fireEvent, render, screen, waitFor, within } from '@testing-library/svelte'
import { afterEach, beforeEach, expect, test, vi } from 'vitest'
import type { CalendarView, OccurrenceView, TimeEntryView } from '../api'
import { idleSyncActivity } from '../api'
import { columns, weekDays } from './layout'
import WeekView from './WeekView.svelte'

type Args = Record<string, unknown>

const calendar = (id: number, name: string, more: Partial<CalendarView> = {}): CalendarView => ({
  id,
  accountId: 1,
  name,
  serverName: name,
  displayNameOverride: null,
  defaultReminder: null,
  calendarReminderTimed: null,
  calendarReminderAllDay: null,
  sourceRemindersSilenced: false,
  disabled: false,
  gone: false,
  readOnly: false,
  color: '#6e56cf',
  hidden: false,
  isDefault: false,
  ...more,
})

function timed(title: string, startUtc: string, endUtc: string, calendarId: number) {
  const at = (instantUtc: string) => ({ local: '', zoneId: 'UTC', instantUtc })
  return {
    id: { calendarId, uid: title, recurrenceId: null },
    title,
    description: null,
    // Trackable by default: public, with a Leading Category (ADR 0020).
    categories: ['Work'],
    class: 'public',
    allDay: false,
    start: at(startUtc),
    end: at(endUtc),
    isSeries: false,
    isFirst: false,
    isOverride: false,
    isInvitation: false,
    foreignZone: false,
    readOnly: false,
    calendarReadOnly: false,
    calendarDisabled: false,
    declined: false,
    pending: false,
    conflict: false,
  } satisfies OccurrenceView
}

const standup = timed('Standup', '2026-12-14T09:00:00Z', '2026-12-14T09:30:00Z', 1)
const dentist = timed('Dentist', '2026-12-14T15:00:00Z', '2026-12-14T16:00:00Z', 2)
const holiday: OccurrenceView = {
  ...timed('Holiday', '2026-12-15T00:00:00Z', '2026-12-16T00:00:00Z', 2),
  allDay: true,
  start: '2026-12-15',
  end: '2026-12-16',
}

interface Served {
  calendars: CalendarView[]
  /** Calendars the store refuses to show or hide. */
  refuse?: number[]
  occurrences?: OccurrenceView[]
  entries?: TimeEntryView[]
  tracked?: boolean
  /** Holds list_calendars back until it resolves. */
  listed?: Promise<void>
}

/** Serves the week view, keeping `calendars` as the core's store would. */
function serve(served: Served) {
  const calls: [string, Args][] = []
  mockIPC(
    (cmd, args) => {
      calls.push([cmd, args as Args])
      switch (cmd) {
        case 'list_calendars':
          return (served.listed ?? Promise.resolve()).then(() => served.calendars)
        case 'get_range':
          return { occurrences: served.occurrences ?? [], timeEntries: served.entries ?? [] }
        case 'set_calendar_hidden': {
          const { calendarId, hidden } = args as { calendarId: number; hidden: boolean }
          if (served.refuse?.includes(calendarId)) throw { kind: 'internal', message: 'disk full' }
          served.calendars = served.calendars.map((c) =>
            c.id === calendarId ? { ...c, hidden } : c,
          )
          return null
        }
        case 'sync_activity':
          return idleSyncActivity
        case 'get_autostart':
          return false
        case 'get_category_colors':
          return []
        case 'sync_outcomes':
          return []
        case 'acknowledge_sync_outcome':
          return true
        case 'get_clockodo_status':
          return served.tracked
            ? { email: 'ada@example.org', userName: 'Ada', needsLogin: false, editLock: null }
            : null
        case 'refresh_time_entries':
          return null
      }
      throw new Error(`unexpected command ${cmd}`)
    },
    { shouldMockEvents: true },
  )
  return calls
}

beforeEach(() => {
  localStorage.clear()
  // Wednesday, December 16th, 2026, 10:30 UTC.
  vi.useFakeTimers({ toFake: ['Date'], now: new Date('2026-12-16T10:30:00Z') })
})

afterEach(async () => {
  cleanup()
  await new Promise((resolve) => setTimeout(resolve))
  clearMocks()
  vi.useRealTimers()
})

const legendButton = (name: string) =>
  within(screen.getByRole('list', { name: 'Calendars' })).getByRole('button', { name })

test('clicking a legend name hides its Events and dims the row, clicking again shows them', async () => {
  const calls = serve({
    calendars: [calendar(1, 'Work'), calendar(2, 'Home')],
    occurrences: [standup, dentist, holiday],
  })
  render(WeekView, { zone: 'UTC' })
  await screen.findByRole('article', { name: /Dentist/ })

  const home = legendButton('Home')
  expect(home.getAttribute('aria-pressed')).toBe('true')
  await fireEvent.click(home)

  await waitFor(() => expect(screen.queryByRole('article', { name: /Dentist/ })).toBeNull())
  expect(screen.queryByText('Holiday')).toBeNull()
  expect(screen.getByRole('article', { name: /Standup/ })).toBeTruthy()
  expect(legendButton('Home').getAttribute('aria-pressed')).toBe('false')
  expect(legendButton('Home').closest('li')?.classList.contains('hidden')).toBe(true)
  expect(calls).toContainEqual(['set_calendar_hidden', { calendarId: 2, hidden: true }])

  await fireEvent.click(legendButton('Home'))
  expect(await screen.findByRole('article', { name: /Dentist/ })).toBeTruthy()
  expect(screen.getByText('Holiday')).toBeTruthy()
  expect(legendButton('Home').getAttribute('aria-pressed')).toBe('true')
})

const HOUR = 60
const WIDTH = 700

/** Double-clicks day `day` of the shown week at `hours`: quick-create. */
async function clickGrid(day: number, hours: number) {
  const grid = document.querySelector<HTMLElement>('.grid')!
  grid.getBoundingClientRect = () => new DOMRect(0, 0, WIDTH, 24 * HOUR)
  const column = columns(weekDays('2026-12-16'), '2026-12-16')[day]
  const at = { clientX: ((column.left + column.width / 2) / 100) * WIDTH, clientY: hours * HOUR }
  await fireEvent.dblClick(grid, at)
}

test('quick-create defaults to the first shown writable Calendar; its picker still offers hidden ones', async () => {
  serve({
    calendars: [
      calendar(1, 'Work', { hidden: true }),
      calendar(2, 'Shared', { readOnly: true }),
      calendar(3, 'Home'),
    ],
  })
  render(WeekView, { zone: 'UTC' })
  await screen.findByRole('button', { name: 'Work' })

  await clickGrid(2, 13)
  const popover = await screen.findByRole('dialog', { name: 'New Event' })
  const picker = within(popover).getByRole('combobox', { name: 'Calendar' })
  expect(picker.textContent).toContain('Home')
  await fireEvent.click(picker)
  expect(
    within(within(popover).getByRole('listbox', { name: 'Calendar' }))
      .getAllByRole('option')
      .map((o) => o.textContent?.trim()),
  ).toEqual(['Work', 'Home'])
})

test('with no shown writable Calendar, a grid click creates nothing', async () => {
  const calls = serve({
    calendars: [calendar(1, 'Work', { hidden: true }), calendar(2, 'Shared', { readOnly: true })],
  })
  render(WeekView, { zone: 'UTC' })
  await screen.findByRole('button', { name: 'Work' })

  await clickGrid(2, 13)
  expect((await screen.findByTestId('toast')).textContent).toContain(
    'No writable Calendar is shown',
  )
  expect(screen.queryByRole('dialog', { name: 'New Event' })).toBeNull()
  expect(screen.queryByRole('article', { name: /New Event/ })).toBeNull()
  expect(calls.map(([cmd]) => cmd)).not.toContain('create_event')
})

test('a hidden Calendar counts in neither the lane’s untracked spans nor the day totals', async () => {
  const entry: TimeEntryView = {
    id: 1,
    start: '2026-12-14T09:00:00Z',
    end: '2026-12-14T09:30:00Z',
    customer: 'Acme',
    project: 'Website',
    service: 'Design',
    text: 'Standup',
    billable: true,
    clipped: false,
    customerId: 1,
    projectId: 10,
    subprojectId: null,
    serviceId: 5,
  }
  serve({
    calendars: [calendar(1, 'Work'), calendar(2, 'Home', { hidden: true })],
    occurrences: [standup, dentist],
    entries: [entry],
    tracked: true,
  })
  render(WeekView, { zone: 'UTC' })

  await screen.findByRole('button', { name: /Acme · Website, Design, 09:00–09:30/ })
  const monday = screen.getAllByRole('columnheader')[0]
  expect(within(monday).getByTitle('Tracked 30m, planned 30m')).toBeTruthy()
  expect(screen.queryByText('not tracked')).toBeNull()
})

test('the hidden-weekend hint does not count a hidden Calendar’s Events', async () => {
  localStorage.setItem('tca.showWeekend', 'false')
  serve({
    calendars: [calendar(1, 'Work'), calendar(2, 'Home', { hidden: true })],
    occurrences: [standup, timed('Market', '2026-12-19T10:00:00Z', '2026-12-19T11:00:00Z', 2)],
  })
  render(WeekView, { zone: 'UTC' })
  await screen.findByRole('article', { name: /Standup/ })
  expect(screen.queryByRole('button', { name: /hidden weekend/ })).toBeNull()
})

test('hiding every Calendar says so, and Show all brings them all back', async () => {
  const calls = serve({
    calendars: [
      calendar(1, 'Work'),
      calendar(2, 'Shared', { readOnly: true, hidden: true }),
      calendar(3, 'Old', { gone: true }),
    ],
    occurrences: [standup],
  })
  render(WeekView, { zone: 'UTC' })
  await screen.findByRole('article', { name: /Standup/ })
  expect(screen.queryByText('All Calendars hidden')).toBeNull()

  await fireEvent.click(legendButton('Work'))
  expect(await screen.findByText('All Calendars hidden')).toBeTruthy()
  await fireEvent.click(screen.getByRole('button', { name: 'Show all' }))

  expect(await screen.findByRole('article', { name: /Standup/ })).toBeTruthy()
  expect(screen.queryByText('All Calendars hidden')).toBeNull()
  expect(legendButton('Work').getAttribute('aria-pressed')).toBe('true')
  expect(legendButton('read-only Shared').getAttribute('aria-pressed')).toBe('true')
  expect(calls).toContainEqual(['set_calendar_hidden', { calendarId: 2, hidden: false }])
  expect(calls).not.toContainEqual(['set_calendar_hidden', { calendarId: 3, hidden: false }])
})

test('a disabled Calendar leaves the legend and grid, and Show all never un-hides it', async () => {
  const calls = serve({
    calendars: [calendar(1, 'Work'), calendar(2, 'Dormant', { disabled: true, hidden: true })],
    occurrences: [standup, dentist],
  })
  render(WeekView, { zone: 'UTC' })
  await screen.findByRole('article', { name: /Standup/ })
  await waitFor(() => expect(screen.queryByRole('article', { name: /Dentist/ })).toBeNull())
  expect(screen.queryByRole('button', { name: 'Dormant' })).toBeNull()
  expect(screen.queryByText('All Calendars hidden')).toBeNull()

  await fireEvent.click(legendButton('Work'))
  expect(await screen.findByText('All Calendars hidden')).toBeTruthy()
  await fireEvent.click(screen.getByRole('button', { name: 'Show all' }))
  await screen.findByRole('article', { name: /Standup/ })
  expect(calls).toContainEqual(['set_calendar_hidden', { calendarId: 1, hidden: false }])
  expect(calls).not.toContainEqual(['set_calendar_hidden', { calendarId: 2, hidden: false }])
})

test('a disabled but not hidden Calendar filters its Occurrences on its own', async () => {
  serve({
    calendars: [calendar(1, 'Work'), calendar(2, 'Dormant', { disabled: true })],
    occurrences: [standup, dentist],
  })
  render(WeekView, { zone: 'UTC' })
  await screen.findByRole('article', { name: /Standup/ })
  await waitFor(() => expect(screen.queryByRole('article', { name: /Dentist/ })).toBeNull())
  expect(screen.queryByRole('button', { name: 'Dormant' })).toBeNull()
})

test('when every Calendar is disabled the empty state says so, without Show all', async () => {
  serve({
    calendars: [
      calendar(1, 'Dormant', { disabled: true }),
      calendar(2, 'Also off', { disabled: true }),
    ],
    occurrences: [standup],
  })
  render(WeekView, { zone: 'UTC' })
  expect(await screen.findByText('All Calendars disabled — enable one in Accounts')).toBeTruthy()
  expect(screen.queryByRole('button', { name: 'Show all' })).toBeNull()
  expect(screen.queryByText('All Calendars hidden')).toBeNull()
})

test('a gone Calendar has no toggle and stays struck through', async () => {
  serve({ calendars: [calendar(1, 'Work'), calendar(2, 'Old', { gone: true, hidden: true })] })
  render(WeekView, { zone: 'UTC' })
  const gone = await screen.findByText(/Old.*gone from server/)
  expect(gone.closest('li')?.classList.contains('gone')).toBe(true)
  expect(within(gone.closest('li')!).queryByRole('button')).toBeNull()
})

test('a read-only Calendar toggles like any other and keeps its eye', async () => {
  serve({
    calendars: [calendar(1, 'Work'), calendar(2, 'Shared', { readOnly: true })],
    occurrences: [standup, { ...dentist, readOnly: true, calendarReadOnly: true }],
  })
  render(WeekView, { zone: 'UTC' })
  await screen.findByRole('article', { name: /Dentist/ })

  await fireEvent.click(legendButton('read-only Shared'))
  await waitFor(() => expect(screen.queryByRole('article', { name: /Dentist/ })).toBeNull())
  expect(legendButton('read-only Shared').getAttribute('aria-pressed')).toBe('false')
})

test('Show all keeps the Calendars the store showed when another one fails', async () => {
  serve({
    calendars: [calendar(1, 'Work', { hidden: true }), calendar(2, 'Home', { hidden: true })],
    occurrences: [standup, dentist],
    refuse: [2],
  })
  render(WeekView, { zone: 'UTC' })
  await fireEvent.click(await screen.findByRole('button', { name: 'Show all' }))

  expect(await screen.findByRole('article', { name: /Standup/ })).toBeTruthy()
  expect((await screen.findByTestId('toast')).textContent).toContain('disk full')
  expect(legendButton('Work').getAttribute('aria-pressed')).toBe('true')
  // The refusal re-reads the store, which kept Home hidden.
  await waitFor(() => expect(legendButton('Home').getAttribute('aria-pressed')).toBe('false'))
  expect(screen.queryByRole('article', { name: /Dentist/ })).toBeNull()
})

/** Runs the palette command matching `query`. */
async function runCommand(query: string) {
  await fireEvent.click(screen.getByRole('button', { name: /Commands/ }))
  const input = screen.getByRole('combobox', { name: 'Command' })
  await fireEvent.input(input, { target: { value: query } })
  await fireEvent.keyDown(input, { key: 'Enter' })
}

test('the palette hides and shows a Calendar, and shows them all', async () => {
  serve({ calendars: [calendar(1, 'Work'), calendar(2, 'Home')], occurrences: [standup, dentist] })
  render(WeekView, { zone: 'UTC' })
  await screen.findByRole('article', { name: /Dentist/ })

  await runCommand('Hide Calendar “Home”')
  await waitFor(() => expect(screen.queryByRole('article', { name: /Dentist/ })).toBeNull())
  await runCommand('Hide Calendar “Work”')
  expect(await screen.findByText('All Calendars hidden')).toBeTruthy()

  await runCommand('Show all Calendars')
  expect(await screen.findByRole('article', { name: /Dentist/ })).toBeTruthy()
  expect(screen.getByRole('article', { name: /Standup/ })).toBeTruthy()
})

test('Enter on a focused legend name toggles it rather than opening the selected Event', async () => {
  serve({ calendars: [calendar(1, 'Work'), calendar(2, 'Home')], occurrences: [standup, dentist] })
  render(WeekView, { zone: 'UTC' })
  await screen.findByRole('article', { name: /Standup/ })
  await fireEvent.keyDown(window, { key: 'Tab' })

  const home = legendButton('Home')
  home.focus()
  // Not cancelled, so the browser activates the focused button.
  expect(await fireEvent.keyDown(home, { key: 'Enter' })).toBe(true)
  expect(await fireEvent.keyDown(home, { key: ' ' })).toBe(true)
  expect(screen.queryByRole('dialog')).toBeNull()
})

test('a quick-create before the Calendars have loaded does nothing rather than ask for an Account', async () => {
  let release = () => {}
  const listed = new Promise<void>((resolve) => (release = resolve))
  const calls = serve({ calendars: [calendar(1, 'Work')], listed })
  render(WeekView, { zone: 'UTC' })
  await waitFor(() => expect(calls.map(([cmd]) => cmd)).toContain('list_calendars'))

  await clickGrid(2, 13)
  expect(screen.queryByTestId('toast')).toBeNull()
  expect(screen.queryByRole('dialog', { name: 'New Event' })).toBeNull()

  release()
  await screen.findByRole('button', { name: 'Work' })
  await clickGrid(2, 13)
  expect(await screen.findByRole('dialog', { name: 'New Event' })).toBeTruthy()
})
