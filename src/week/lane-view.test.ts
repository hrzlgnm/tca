// Copyright 2026 hrzlgnm
// SPDX-License-Identifier: MIT

// The Time-entry lane as the week view draws it (decision #16).

import { emit } from '@tauri-apps/api/event'
import { clearMocks, mockIPC } from '@tauri-apps/api/mocks'
import { cleanup, fireEvent, render, screen, waitFor, within } from '@testing-library/svelte'
import { afterEach, beforeEach, expect, test, vi } from 'vitest'
import type { OccurrenceView, TimeEntryView, TimeTrackerStatus } from '../api'
import WeekView from './WeekView.svelte'

type Args = Record<string, unknown>

const calendars = [
  { id: 1, accountId: 1, name: 'Work', gone: false, readOnly: false, color: '#6e56cf' },
]
const ada: TimeTrackerStatus = {
  email: 'ada@example.org',
  userName: 'Ada',
  needsLogin: false,
  editLock: null,
}

function timed(title: string, startUtc: string, endUtc: string): OccurrenceView {
  const at = (instantUtc: string) => ({ local: '', zoneId: 'UTC', instantUtc })
  return {
    id: { calendarId: 1, uid: title, recurrenceId: null },
    title,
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
    trackedEntryId: null,
  }
}

const mockups: TimeEntryView = {
  id: 1,
  start: '2026-12-14T08:00:00Z',
  end: '2026-12-14T09:00:00Z',
  customer: 'Acme',
  project: 'Website',
  service: 'Design',
  text: 'Mockups',
  billable: true,
  clipped: false,
  customerId: 1,
  projectId: 10,
  subprojectId: null,
  serviceId: 5,
}
const review: TimeEntryView = {
  ...mockups,
  id: 2,
  start: '2026-12-14T09:00:00Z',
  end: '2026-12-14T09:45:00Z',
  text: 'Review',
}

interface Served {
  tracker?: TimeTrackerStatus | null
  entries?: TimeEntryView[]
  occurrences?: OccurrenceView[]
}

function serve(served: Served) {
  const calls: [string, Args][] = []
  mockIPC(
    (cmd, args) => {
      calls.push([cmd, args as Args])
      switch (cmd) {
        case 'list_calendars':
          return calendars
        case 'get_range':
          return { occurrences: served.occurrences ?? [], timeEntries: served.entries ?? [] }
        case 'sync_activity':
          return false
        case 'sync_outcomes':
          return []
        case 'acknowledge_sync_outcome':
          return true
        case 'get_clockodo_status':
          return served.tracker ?? null
        case 'refresh_time_entries':
          return null
        case 'get_clockodo_pickers':
          return {
            customers: [{ id: 1, name: 'Acme', billableDefault: true, serviceAssignments: [5] }],
            projects: [
              {
                id: 10,
                clipped: false,
                customerId: 1,
                name: 'Website',
                billableDefault: true,
                countSubprojects: 0,
                serviceAssignments: [],
              },
            ],
            subprojects: [],
            services: [{ id: 5, name: 'Design' }],
          }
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

const refreshes = (calls: [string, Args][]) =>
  calls.filter(([cmd]) => cmd === 'refresh_time_entries')

test('Time entries run beside the day, merged back to back, with times, duration and the day’s totals', async () => {
  const calls = serve({
    tracker: ada,
    entries: [mockups, review],
    occurrences: [timed('Workshop', '2026-12-14T09:00:00Z', '2026-12-14T11:00:00Z')],
  })
  render(WeekView, { zone: 'UTC' })

  // Adjacent same-choice entries merge into one run of two targets,
  // each showing its own span and duration (#126 review).
  const parts = await screen.findAllByRole('button', { name: /Website · Design/ })
  expect(parts).toHaveLength(2)
  expect(parts[0].getAttribute('aria-label')).toBe('Website · Design, 08:00–09:00')
  expect(parts[0].textContent).toContain('1h')
  expect(parts[1].getAttribute('aria-label')).toBe('Website · Design, 09:00–09:45')
  // Planned 09:00–11:00, tracked until 09:45: the rest is not tracked.
  expect(screen.getAllByText('not tracked')).toHaveLength(1)
  const monday = screen.getAllByRole('columnheader')[0]
  expect(within(monday).getByTitle('Tracked 1h 45m, planned 2h').textContent).toContain(
    '1h 45m / 2h',
  )
  await waitFor(() =>
    expect(refreshes(calls)).toContainEqual([
      'refresh_time_entries',
      { fromDate: '2026-12-14', toDate: '2026-12-20', displayZone: 'UTC' },
    ]),
  )
})

test('a run opens its editor, pre-filled from the entry (#126)', async () => {
  serve({ tracker: ada, entries: [mockups, review] })
  render(WeekView, { zone: 'UTC' })
  // The two entries merge into one run; each segment is its own target,
  // and the second opens the second entry (#126 review).
  const runs = await screen.findAllByRole('button', { name: /Website · Design/ })
  expect(runs).toHaveLength(2)
  await fireEvent.click(runs[1])

  const editor = await screen.findByRole('dialog', { name: 'Edit a Time entry in Clockodo' })
  for (const text of ['Acme', 'Website', 'Design', '09:00–09:45', 'Review']) {
    expect(editor.textContent).toContain(text)
  }
  expect(within(editor).getByRole('button', { name: /^Save/ })).toBeTruthy()
  await fireEvent.keyDown(editor.querySelector('.track')!, { key: 'Escape' })
  await waitFor(() => expect(screen.queryByRole('dialog')).toBeNull())
})

test('w hides the lane and the choice is remembered', async () => {
  serve({ tracker: ada, entries: [mockups] })
  const { unmount } = render(WeekView, { zone: 'UTC' })
  await screen.findByRole('button', { name: /Website · Design/ })

  await fireEvent.keyDown(window, { key: 'w' })
  await waitFor(() => expect(screen.queryByRole('button', { name: /Website · Design/ })).toBeNull())
  unmount()

  render(WeekView, { zone: 'UTC' })
  const toggle = await screen.findByRole('button', { name: 'Time entries' })
  expect(toggle.getAttribute('aria-pressed')).toBe('false')
  expect(screen.queryByRole('button', { name: /Website · Design/ })).toBeNull()
  await fireEvent.click(toggle)
  expect(await screen.findByRole('button', { name: /Website · Design/ })).toBeTruthy()
})

test('a tracker that needs login keeps the cached lane greyed and asks Clockodo nothing', async () => {
  const calls = serve({ tracker: { ...ada, needsLogin: true }, entries: [mockups] })
  render(WeekView, { zone: 'UTC' })
  const run = await screen.findByRole('button', { name: /Website · Design/ })
  expect(run.closest('.lane')?.classList.contains('stale')).toBe(true)
  expect(refreshes(calls)).toEqual([])
})

test('without a Time tracker there is no lane, no toggle and no refresh', async () => {
  const calls = serve({ tracker: null })
  render(WeekView, { zone: 'UTC' })
  await screen.findByRole('button', { name: /Commands/ })
  expect(screen.queryByRole('button', { name: 'Time entries' })).toBeNull()
  expect(refreshes(calls)).toEqual([])
})

test('timeEntriesChanged re-pulls the week, and clockodoChanged re-reads the tracker', async () => {
  let entries: TimeEntryView[] = []
  let tracker: TimeTrackerStatus | null = null
  mockIPC(
    (cmd) => {
      if (cmd === 'list_calendars') return calendars
      if (cmd === 'get_range') return { occurrences: [], timeEntries: entries }
      if (cmd === 'sync_activity') return false
      if (cmd === 'sync_outcomes') return []
      if (cmd === 'acknowledge_sync_outcome') return true
      if (cmd === 'get_clockodo_status') return tracker
      if (cmd === 'refresh_time_entries') return null
      throw new Error(`unexpected command ${cmd}`)
    },
    { shouldMockEvents: true },
  )
  render(WeekView, { zone: 'UTC' })
  await screen.findByRole('button', { name: /Commands/ })

  tracker = ada
  await emit('clockodoChanged', null)
  expect(await screen.findByRole('button', { name: 'Time entries' })).toBeTruthy()
  entries = [mockups]
  await emit('timeEntriesChanged', null)
  expect(await screen.findByRole('button', { name: /Website · Design/ })).toBeTruthy()
})

test('refused preference storage still shows the week, the lane on, and the toggle works', async () => {
  const refuse = () => {
    throw new DOMException('refused', 'SecurityError')
  }
  vi.spyOn(Storage.prototype, 'getItem').mockImplementation(refuse)
  vi.spyOn(Storage.prototype, 'setItem').mockImplementation(refuse)
  try {
    serve({ tracker: ada, entries: [mockups] })
    render(WeekView, { zone: 'UTC' })
    await screen.findByRole('button', { name: /Website · Design/ })
    await fireEvent.keyDown(window, { key: 'w' })
    await waitFor(() =>
      expect(screen.queryByRole('button', { name: /Website · Design/ })).toBeNull(),
    )
  } finally {
    vi.restoreAllMocks()
  }
})

test('the keyboard reaches a run from the palette, and Enter there is the run’s, not the selected Event’s', async () => {
  serve({
    tracker: ada,
    entries: [mockups],
    occurrences: [timed('Workshop', '2026-12-14T09:00:00Z', '2026-12-14T11:00:00Z')],
  })
  render(WeekView, { zone: 'UTC' })
  const run = await screen.findByRole('button', { name: /Website · Design/ })
  await screen.findByText('Workshop')
  await fireEvent.keyDown(window, { key: 'Tab' })

  await fireEvent.keyDown(window, { key: 'k', ctrlKey: true })
  await fireEvent.input(screen.getByRole('combobox'), { target: { value: 'go to time' } })
  await fireEvent.keyDown(screen.getByRole('combobox'), { key: 'Enter' })
  await waitFor(() => expect(document.activeElement).toBe(run))

  // The button's own Enter: the window leaves it alone.
  const enter = new KeyboardEvent('keydown', { key: 'Enter', bubbles: true, cancelable: true })
  run.dispatchEvent(enter)
  expect(enter.defaultPrevented).toBe(false)
  expect(screen.queryByRole('dialog', { name: /Workshop/ })).toBeNull()
})
