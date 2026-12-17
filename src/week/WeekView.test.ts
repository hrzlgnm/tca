// Copyright 2026 hrzlgnm
// SPDX-License-Identifier: MIT

import { emit } from '@tauri-apps/api/event'
import { clearMocks, mockIPC } from '@tauri-apps/api/mocks'
import { cleanup, fireEvent, render, screen, within } from '@testing-library/svelte'
import { afterEach, beforeEach, expect, test, vi } from 'vitest'
import type { OccurrenceView, RangeQuery } from '../api'
import WeekView from './WeekView.svelte'

type Args = Record<string, unknown>

const calendars = [
  { id: 1, accountId: 1, name: 'Work', gone: false, color: '#6e56cf' },
  { id: 2, accountId: 1, name: 'Home', gone: false, color: '#0b8fd6' },
]

function timed(title: string, startUtc: string, endUtc: string, calendarId = 1): OccurrenceView {
  const at = (instantUtc: string) => ({ local: '', zoneId: 'UTC', instantUtc })
  return {
    id: { calendarId, uid: title, recurrenceId: null },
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

/** Serves the week view's commands; `occurrences` answers each range. */
function serve(
  occurrences: (query: RangeQuery) => OccurrenceView[],
  more: Record<string, (args: Args) => unknown> = {},
) {
  const queries: RangeQuery[] = []
  const calls: string[] = []
  mockIPC(
    (cmd, args) => {
      calls.push(cmd)
      if (cmd === 'list_calendars') {
        const handler = more[cmd]
        return handler ? handler(args as Args) : calendars
      }
      if (cmd === 'get_range') {
        const query = (args as { query: RangeQuery }).query
        queries.push(query)
        return { occurrences: occurrences(query) }
      }
      if (cmd === 'sync_activity' && !more[cmd]) return false
      if (cmd === 'sync_outcomes' && !more[cmd]) return []
      if (cmd === 'acknowledge_sync_outcome' && !more[cmd]) return true
      const handler = more[cmd]
      if (!handler) throw new Error(`unexpected command ${cmd}`)
      return handler(args as Args)
    },
    { shouldMockEvents: true },
  )
  return { queries, calls }
}

beforeEach(() => {
  // Wednesday, December 16th, 2026, 10:30 UTC.
  vi.useFakeTimers({ toFake: ['Date'], now: new Date('2026-12-16T10:30:00Z') })
})

afterEach(async () => {
  // Unmount first, and let the view stop listening through the mocked IPC.
  cleanup()
  await new Promise((resolve) => setTimeout(resolve))
  clearMocks()
  vi.useRealTimers()
})

const standup = () => timed('Standup', '2026-12-14T09:00:00Z', '2026-12-14T09:15:00Z')

test('the current week shows the Occurrences of every Calendar', async () => {
  const { queries } = serve(() => [
    standup(),
    timed('Dentist', '2026-12-17T15:00:00Z', '2026-12-17T16:00:00Z', 2),
  ])
  render(WeekView, { zone: 'UTC' })

  expect(await screen.findByRole('article', { name: 'Standup, 09:00–09:15' })).toBeTruthy()
  expect(screen.getByRole('article', { name: 'Dentist, 15:00–16:00' })).toBeTruthy()
  expect(queries).toEqual([
    {
      fromDate: '2026-12-14',
      toDate: '2026-12-20',
      calendarIds: [1, 2],
      displayZone: 'UTC',
      includeTimeEntries: true,
    },
  ])
  expect(screen.getByRole('button', { name: /December.*2026.*W51/ })).toBeTruthy()
  // Today's column is marked.
  expect(screen.getByRole('columnheader', { current: 'date' }).textContent).toMatch(/16/)
})

const weeksAsked = (queries: RangeQuery[]) => queries.map((query) => query.fromDate)

test('h, l and t move to the previous, next and current week', async () => {
  const { queries } = serve(() => [standup()])
  render(WeekView, { zone: 'UTC' })
  await screen.findByRole('article', { name: /Standup/ })

  await fireEvent.keyDown(window, { key: 'l' })
  expect(await screen.findByRole('button', { name: /W52/ })).toBeTruthy()
  await fireEvent.keyDown(window, { key: 'h' })
  await fireEvent.keyDown(window, { key: 'h' })
  expect(await screen.findByRole('button', { name: /W50/ })).toBeTruthy()
  await fireEvent.keyDown(window, { key: 't' })
  expect(await screen.findByRole('button', { name: /W51/ })).toBeTruthy()
  await vi.waitFor(() =>
    expect(weeksAsked(queries)).toEqual([
      '2026-12-14',
      '2026-12-21',
      '2026-12-14',
      '2026-12-07',
      '2026-12-14',
    ]),
  )
  // With a modifier held, the keys belong to someone else.
  await fireEvent.keyDown(window, { key: 'l', ctrlKey: true })
  expect(screen.getByRole('button', { name: /W51/ })).toBeTruthy()
})

test('the mini-month opens from the title or m, and a day jumps to its week', async () => {
  const { queries } = serve(() => [])
  render(WeekView, { zone: 'UTC' })
  const title = await screen.findByRole('button', { name: /December/ })

  await fireEvent.keyDown(window, { key: 'm' })
  expect(screen.getByRole('dialog', { name: 'Pick a week' })).toBeTruthy()
  // It takes focus on today, and closes with Escape or a click outside.
  expect(document.activeElement?.getAttribute('aria-current')).toBe('date')
  await fireEvent.keyDown(window, { key: 'Escape' })
  expect(screen.queryByRole('dialog', { name: 'Pick a week' })).toBeNull()
  // Focus goes back to the title, the picker's trigger.
  expect(document.activeElement).toBe(title)
  await fireEvent.keyDown(window, { key: 'm' })
  await fireEvent.click(screen.getByRole('columnheader', { current: 'date' }))
  expect(screen.queryByRole('dialog', { name: 'Pick a week' })).toBeNull()

  await fireEvent.click(title)
  expect(title.getAttribute('aria-expanded')).toBe('true')
  // Days outside the month still show, to finish the weeks.
  await fireEvent.click(screen.getByRole('button', { name: 'Thursday, 7 January 2027' }))
  expect(screen.queryByRole('dialog', { name: 'Pick a week' })).toBeNull()
  // A picked day closes the picker too, returning focus to the title rather
  // than to a button that no longer exists.
  expect(document.activeElement).toBe(title)
  expect(await screen.findByRole('button', { name: /January.*2027.*W1\b/ })).toBeTruthy()
  await vi.waitFor(() => expect(weeksAsked(queries).at(-1)).toBe('2027-01-04'))
})

test('the mini-month moves with arrow keys, Home and End', async () => {
  serve(() => [])
  render(WeekView, { zone: 'UTC' })
  await screen.findByRole('button', { name: /W51/ })

  await fireEvent.keyDown(window, { key: 'm' })
  const focused = () => document.activeElement?.getAttribute('aria-label')
  expect(focused()).toBe('Wednesday, 16 December 2026')
  await fireEvent.keyDown(document.activeElement!, { key: 'ArrowRight' })
  expect(focused()).toBe('Thursday, 17 December 2026')
  await fireEvent.keyDown(document.activeElement!, { key: 'ArrowDown' })
  expect(focused()).toBe('Thursday, 24 December 2026')
  await fireEvent.keyDown(document.activeElement!, { key: 'ArrowUp' })
  expect(focused()).toBe('Thursday, 17 December 2026')
  await fireEvent.keyDown(document.activeElement!, { key: 'ArrowLeft' })
  expect(focused()).toBe('Wednesday, 16 December 2026')
  // Home and End stay on the focused row.
  await fireEvent.keyDown(document.activeElement!, { key: 'Home' })
  expect(focused()).toBe('Monday, 14 December 2026')
  await fireEvent.keyDown(document.activeElement!, { key: 'End' })
  expect(focused()).toBe('Sunday, 20 December 2026')
})

test('the mini-month keeps focus at the grid edges instead of clamping sideways', async () => {
  serve(() => [])
  render(WeekView, { zone: 'UTC' })
  await screen.findByRole('button', { name: /W51/ })

  await fireEvent.keyDown(window, { key: 'm' })
  const focused = () => document.activeElement?.getAttribute('aria-label')
  // Up into the first row, then one more Up past the top edge.
  await fireEvent.keyDown(document.activeElement!, { key: 'ArrowUp' })
  await fireEvent.keyDown(document.activeElement!, { key: 'ArrowUp' })
  expect(focused()).toBe('Wednesday, 2 December 2026')
  await fireEvent.keyDown(document.activeElement!, { key: 'ArrowUp' })
  expect(focused()).toBe('Wednesday, 2 December 2026')
  // Down into the last row, then one more Down past the bottom edge.
  for (let i = 0; i < 5; i++) await fireEvent.keyDown(document.activeElement!, { key: 'ArrowDown' })
  expect(focused()).toBe('Wednesday, 6 January 2027')
  await fireEvent.keyDown(document.activeElement!, { key: 'ArrowDown' })
  expect(focused()).toBe('Wednesday, 6 January 2027')
})

test('the command palette still opens after a week is picked with the mouse', async () => {
  serve(() => [])
  render(WeekView, { zone: 'UTC' })
  await screen.findByRole('button', { name: /W51/ })

  await fireEvent.keyDown(window, { key: 'm' })
  await fireEvent.click(screen.getByRole('button', { name: 'Thursday, 7 January 2027' }))
  expect(screen.queryByRole('dialog', { name: 'Pick a week' })).toBeNull()

  await fireEvent.keyDown(window, { key: 'k', ctrlKey: true })
  expect(screen.getByRole('dialog', { name: 'Commands' })).toBeTruthy()
  expect(document.activeElement).toBe(screen.getByRole('combobox', { name: 'Command' }))
})

test('the command palette filters as you type and runs the chosen command', async () => {
  serve(() => [])
  render(WeekView, { zone: 'UTC' })
  await screen.findByRole('button', { name: /W51/ })

  await fireEvent.keyDown(window, { key: 'k', ctrlKey: true })
  const input = screen.getByRole('combobox', { name: 'Command' })
  expect(document.activeElement).toBe(input)
  // Typing goes to the palette, not to the shortcuts.
  await fireEvent.input(input, { target: { value: 'next' } })
  await fireEvent.keyDown(input, { key: 'l' })
  expect(screen.getAllByRole('option').map((option) => option.textContent)).toEqual([
    expect.stringContaining('Next week'),
  ])
  await fireEvent.keyDown(input, { key: 'Enter' })
  expect(screen.queryByRole('dialog', { name: 'Commands' })).toBeNull()
  expect(await screen.findByRole('button', { name: /W52/ })).toBeTruthy()

  await fireEvent.keyDown(window, { key: '/' })
  await fireEvent.input(screen.getByRole('combobox', { name: 'Command' }), {
    target: { value: 'week' },
  })
  // Arrow keys choose among the matches.
  await fireEvent.keyDown(screen.getByRole('combobox'), { key: 'ArrowDown' })
  expect(screen.getByRole('option', { selected: true }).textContent).toContain('Previous week')
  await fireEvent.keyDown(screen.getByRole('combobox'), { key: 'Escape' })
  expect(screen.queryByRole('dialog', { name: 'Commands' })).toBeNull()
  expect(screen.getByRole('button', { name: /W52/ })).toBeTruthy()

  // The Commands button opens it too.
  await fireEvent.click(screen.getByRole('button', { name: /Commands/ }))
  expect(screen.getByRole('dialog', { name: 'Commands' })).toBeTruthy()
})

test('the palette example reads as a description, not an “Event:” prefix to type', async () => {
  serve(() => [])
  render(WeekView, { zone: 'UTC' })
  await screen.findByRole('button', { name: /W51/ })

  await fireEvent.keyDown(window, { key: '/' })
  const input = screen.getByRole('combobox', { name: 'Command' })
  const example = input.getAttribute('placeholder')
  expect(example).toContain('“Lunch fri 13-14 @Café”')
  expect(example).not.toMatch(/Event:/)
})

test.each(['click', 'Enter'])(
  'Pick a week in the command palette opens the mini-month with %s',
  async (method) => {
    serve(() => [])
    render(WeekView, { zone: 'UTC' })
    await screen.findByRole('button', { name: /W51/ })

    await fireEvent.keyDown(window, { key: 'k', ctrlKey: true })
    const input = screen.getByRole('combobox', { name: 'Command' })
    await fireEvent.input(input, { target: { value: 'Pick a week' } })
    if (method === 'click')
      await fireEvent.click(screen.getByRole('option', { name: /Pick a week/ }))
    else await fireEvent.keyDown(input, { key: 'Enter' })

    expect(screen.queryByRole('dialog', { name: 'Commands' })).toBeNull()
    expect(screen.getByRole('dialog', { name: 'Pick a week' })).toBeTruthy()
    expect(document.activeElement?.getAttribute('aria-current')).toBe('date')
    await fireEvent.click(screen.getByRole('button', { name: 'Thursday, 7 January 2027' }))
    expect(screen.queryByRole('dialog', { name: 'Pick a week' })).toBeNull()
    expect(await screen.findByRole('button', { name: /January.*2027.*W1\b/ })).toBeTruthy()
  },
)

test('Sync now in the palette asks the core to sync', async () => {
  const { calls } = serve(() => [], { sync_now: () => null })
  render(WeekView, { zone: 'UTC' })
  await screen.findByRole('button', { name: /W51/ })

  await fireEvent.keyDown(window, { key: 'k', ctrlKey: true })
  await fireEvent.click(screen.getByRole('option', { name: /Sync now/ }))
  expect(calls).toContain('sync_now')
})

test('a saved Sunday week-start asks for the Sunday-first week and titles it by its Thursday', async () => {
  localStorage.clear()
  localStorage.setItem('tca.weekStart', 'sunday')
  const { queries } = serve(() => [])
  render(WeekView, { zone: 'UTC' })

  await vi.waitFor(() => expect(queries[0]?.fromDate).toBe('2026-12-13'))
  expect(queries[0]?.toDate).toBe('2026-12-19')
  // The shown week opens on Sunday the 13th, but its Thursday is in ISO week 51.
  expect(screen.getByRole('button', { name: /December.*2026.*W51/ })).toBeTruthy()
  expect(screen.getByRole('columnheader', { current: 'date' }).textContent).toMatch(/16/)
  localStorage.removeItem('tca.weekStart')
})

test('“Week starts on…” in the palette applies a choice at once, keeping the current day, and remembers it', async () => {
  localStorage.clear()
  const { queries } = serve(() => [])
  render(WeekView, { zone: 'UTC' })
  await vi.waitFor(() => expect(queries[0]?.fromDate).toBe('2026-12-14'))

  await fireEvent.keyDown(window, { key: 'k', ctrlKey: true })
  await fireEvent.click(screen.getByRole('option', { name: /Week starts on…/ }))

  // A second list in the same palette: the resolved Automatic line, then the choices.
  const options = screen.getAllByRole('option')
  const labels = options.map((option) => option.textContent?.trim() ?? '')
  expect(labels).toHaveLength(4)
  expect(labels[0]).toMatch(/Automatic \(.+, from your locale\)$/)
  expect(labels[0].startsWith('✓')).toBe(true)
  expect(labels.slice(1).map((label) => label.replace(/^✓ /, ''))).toEqual([
    'Monday',
    'Sunday',
    'Saturday',
  ])

  const sunday = options.find((option) => (option.textContent ?? '').trim().endsWith('Sunday'))
  await fireEvent.click(sunday!)
  expect(screen.queryByRole('dialog', { name: 'Commands' })).toBeNull()
  // The range read runs again for the Sunday-first week holding today (Wednesday the 16th).
  await vi.waitFor(() => expect(queries.at(-1)?.fromDate).toBe('2026-12-13'))
  expect(queries.at(-1)?.toDate).toBe('2026-12-19')
  expect(localStorage.getItem('tca.weekStart')).toBe('sunday')
  localStorage.removeItem('tca.weekStart')
})

test('an injected Sunday-first locale shows Sunday first, and navigation and the mini-month follow it', async () => {
  localStorage.clear()
  const { queries } = serve(() => [])
  render(WeekView, { zone: 'UTC', localeRule: { firstDay: 7, weekend: [6, 7] } })

  await vi.waitFor(() => expect(queries[0]?.fromDate).toBe('2026-12-13'))
  expect(queries[0]?.toDate).toBe('2026-12-19')
  const heads = screen.getAllByRole('columnheader').map((head) => head.textContent?.trim())
  expect(heads[0]).toContain('13')
  expect(heads[0]).toContain('Sun')
  expect(heads[6]).toContain('19')
  expect(heads[6]).toContain('Sat')

  // Next week opens on the following Sunday; t returns to today's week.
  await fireEvent.keyDown(window, { key: 'l' })
  await vi.waitFor(() => expect(queries.at(-1)?.fromDate).toBe('2026-12-20'))
  await fireEvent.keyDown(window, { key: 't' })
  await vi.waitFor(() => expect(queries.at(-1)?.fromDate).toBe('2026-12-13'))

  // The mini-month's initials run Sunday-first too.
  await fireEvent.keyDown(window, { key: 'm' })
  const initials = [...document.querySelectorAll('.dow')].map((dow) => dow.textContent?.trim())
  expect(initials).toEqual(['S', 'M', 'T', 'W', 'T', 'F', 'S'])

  // Picking a day there lands on its Sunday-first week.
  await fireEvent.click(screen.getByRole('button', { name: 'Monday, 21 December 2026' }))
  await vi.waitFor(() => expect(queries.at(-1)?.fromDate).toBe('2026-12-20'))
  expect(queries.at(-1)?.toDate).toBe('2026-12-26')
})

test('under a Sunday-first locale, choosing Monday re-queries Monday-first and survives a restart', async () => {
  localStorage.clear()
  const { queries } = serve(() => [])
  const localeRule = { firstDay: 7, weekend: [6, 7] }
  render(WeekView, { zone: 'UTC', localeRule })
  await vi.waitFor(() => expect(queries[0]?.fromDate).toBe('2026-12-13'))

  await fireEvent.keyDown(window, { key: 'k', ctrlKey: true })
  await fireEvent.click(screen.getByRole('option', { name: /Week starts on…/ }))
  const options = screen.getAllByRole('option')
  // Automatic names the locale's own first day, Sunday here.
  expect(options[0]?.textContent?.trim()).toBe('✓ Automatic (Sunday, from your locale)')
  const monday = options.find((option) => (option.textContent ?? '').trim().endsWith('Monday'))
  await fireEvent.click(monday!)
  await vi.waitFor(() => expect(queries.at(-1)?.fromDate).toBe('2026-12-14'))
  expect(queries.at(-1)?.toDate).toBe('2026-12-20')
  expect(localStorage.getItem('tca.weekStart')).toBe('monday')

  // A fresh mount asks Monday-first again: the choice was remembered.
  const asked = queries.length
  cleanup()
  render(WeekView, { zone: 'UTC', localeRule })
  await vi.waitFor(() => expect(queries.length).toBeGreaterThan(asked))
  expect(queries.at(-1)?.fromDate).toBe('2026-12-14')
  localStorage.removeItem('tca.weekStart')
})

test('a gone Calendar is struck through and named in the legend', async () => {
  serve(() => [], {
    list_calendars: () => [{ id: 1, accountId: 1, name: 'Work', gone: true, color: '#6e56cf' }],
  })
  render(WeekView, { zone: 'UTC' })

  const legend = await screen.findByRole('list', { name: 'Calendars' })
  const gone = await screen.findByText(/Work.*gone from server/i)
  expect(legend.contains(gone)).toBe(true)
  expect(gone.classList.contains('gone')).toBe(true)
  expect(gone.getAttribute('title')).toBe('Gone from the server')
})

test('gone Calendars are excluded from quick-create defaults', async () => {
  const { calls } = serve(() => [], {
    list_calendars: () => [{ id: 1, accountId: 1, name: 'Work', gone: true, color: '#6e56cf' }],
  })
  render(WeekView, { zone: 'UTC' })

  await screen.findByText(/Work.*gone from server/i)
  await screen.findByRole('button', { name: /Commands/ })
  await fireEvent.click(screen.getByRole('button', { name: /Commands/ }))
  await fireEvent.input(screen.getByRole('combobox', { name: 'Command' }), {
    target: { value: 'Standup today at 9' },
  })
  await fireEvent.keyDown(screen.getByRole('combobox', { name: 'Command' }), { key: 'Enter' })

  expect(screen.queryByRole('dialog', { name: 'New Event' })).toBeNull()
  expect(calls).not.toContain('create_event')
})

test('read-only Calendars are locked in the legend and never a quick-create default', async () => {
  const { calls } = serve(() => [], {
    list_calendars: () => [
      { id: 1, accountId: 1, name: 'Shared', gone: false, readOnly: true, color: '#12a37f' },
    ],
  })
  render(WeekView, { zone: 'UTC' })

  const locked = await screen.findByText(/🔒 Shared/)
  expect(locked.closest('li')?.getAttribute('title')).toBe('Read-only Calendar')
  await fireEvent.click(screen.getByRole('button', { name: /Commands/ }))
  await fireEvent.input(screen.getByRole('combobox', { name: 'Command' }), {
    target: { value: 'Standup today at 9' },
  })
  await fireEvent.keyDown(screen.getByRole('combobox', { name: 'Command' }), { key: 'Enter' })

  expect(screen.queryByRole('dialog', { name: 'New Event' })).toBeNull()
  expect(calls).not.toContain('create_event')
})

test('Calendars render their stored colours, not their list position', async () => {
  serve(() => [timed('Standup', '2026-12-14T09:00:00Z', '2026-12-14T09:15:00Z')], {
    list_calendars: () => [
      { id: 1, accountId: 1, name: 'Work', gone: false, readOnly: false, color: '#d9473f' },
      { id: 2, accountId: 1, name: 'Home', gone: false, readOnly: false, color: '#12a37f' },
    ],
  })
  render(WeekView, { zone: 'UTC' })

  const card = await screen.findByText('Standup')
  expect(card.closest('[style]')?.getAttribute('style')).toMatch(/--c:\s*#d9473f/)
  const entry = screen.getByText('Work').closest('li')
  expect(entry?.getAttribute('style')).toMatch(/--c:\s*#d9473f/)
})

test('picking a swatch recolours the Calendar and closes the picker', async () => {
  const chosen: unknown[] = []
  const holiday = {
    ...timed('Holiday', '2026-12-14T00:00:00Z', '2026-12-15T00:00:00Z'),
    allDay: true,
    start: '2026-12-14',
    end: '2026-12-15',
  }
  serve(() => [timed('Standup', '2026-12-14T09:00:00Z', '2026-12-14T09:15:00Z'), holiday], {
    list_calendars: () => [
      { id: 1, accountId: 1, name: 'Work', gone: false, readOnly: false, color: '#d9473f' },
    ],
    set_calendar_color: (args) => {
      chosen.push(args)
      return null
    },
  })
  render(WeekView, { zone: 'UTC' })

  const dot = await screen.findByRole('button', { name: 'Colour of Work' })
  await fireEvent.click(dot)
  const current = await screen.findByRole('button', { name: 'Use colour #d9473f for Work' })
  expect(current.getAttribute('aria-pressed')).toBe('true')
  await fireEvent.click(screen.getByRole('button', { name: 'Use colour #d63f8c for Work' }))

  expect(chosen).toEqual([{ calendarId: 1, color: '#d63f8c' }])
  expect(screen.queryByRole('button', { name: 'Use colour #d9473f for Work' })).toBeNull()
  expect(screen.getByText('Work').closest('li')?.getAttribute('style')).toMatch(/--c:\s*#d63f8c/)
  expect(screen.getByText('Standup').closest('[style]')?.getAttribute('style')).toMatch(
    /--c:\s*#d63f8c/,
  )
  expect(screen.getByText('Holiday').closest('[style]')?.getAttribute('style')).toMatch(
    /--c:\s*#d63f8c/,
  )
  expect(document.activeElement).toBe(dot)
})

test('Escape closes the colour picker and returns focus to the dot', async () => {
  serve(() => [], {
    list_calendars: () => [
      { id: 1, accountId: 1, name: 'Work', gone: false, readOnly: false, color: '#d9473f' },
    ],
  })
  render(WeekView, { zone: 'UTC' })

  const dot = await screen.findByRole('button', { name: 'Colour of Work' })
  await fireEvent.click(dot)
  await screen.findByRole('button', { name: 'Use colour #d9473f for Work' })
  await fireEvent.keyDown(window, { key: 'Escape' })

  expect(screen.queryByRole('button', { name: 'Use colour #d9473f for Work' })).toBeNull()
  expect(document.activeElement).toBe(dot)
})

test('gone Calendars have no colour picker, read-only Calendars do', async () => {
  const chosen: unknown[] = []
  serve(() => [], {
    list_calendars: () => [
      { id: 1, accountId: 1, name: 'Old', gone: true, readOnly: false, color: '#d9473f' },
      { id: 2, accountId: 1, name: 'Shared', gone: false, readOnly: true, color: '#12a37f' },
    ],
    set_calendar_color: (args) => {
      chosen.push(args)
      return null
    },
  })
  render(WeekView, { zone: 'UTC' })

  await screen.findByText(/Old.*gone from server/i)
  expect(screen.queryByRole('button', { name: 'Colour of Old' })).toBeNull()
  await fireEvent.click(screen.getByRole('button', { name: 'Colour of Shared' }))
  await fireEvent.click(
    await screen.findByRole('button', { name: 'Use colour #d63f8c for Shared' }),
  )
  expect(chosen).toEqual([{ calendarId: 2, color: '#d63f8c' }])
  expect(screen.getByText(/🔒 Shared/)).toBeTruthy()
})

test('a click elsewhere closes the colour picker', async () => {
  serve(() => [], {
    list_calendars: () => [
      { id: 1, accountId: 1, name: 'Work', gone: false, readOnly: false, color: '#d9473f' },
    ],
  })
  render(WeekView, { zone: 'UTC' })

  await fireEvent.click(await screen.findByRole('button', { name: 'Colour of Work' }))
  await screen.findByRole('button', { name: 'Use colour #d9473f for Work' })
  await fireEvent.click(screen.getByRole('banner'))

  expect(screen.queryByRole('button', { name: 'Use colour #d9473f for Work' })).toBeNull()
  expect(document.activeElement).toBe(screen.getByRole('button', { name: 'Colour of Work' }))
})

test('Tab and Enter keep their native meaning while the colour picker is open', async () => {
  serve(() => [], {
    list_calendars: () => [
      { id: 1, accountId: 1, name: 'Work', gone: false, readOnly: false, color: '#d9473f' },
    ],
  })
  render(WeekView, { zone: 'UTC' })

  await fireEvent.click(await screen.findByRole('button', { name: 'Colour of Work' }))
  const swatch = await screen.findByRole('button', { name: 'Use colour #d63f8c for Work' })
  swatch.focus()
  const tab = new KeyboardEvent('keydown', { key: 'Tab', bubbles: true, cancelable: true })
  swatch.dispatchEvent(tab)
  expect(tab.defaultPrevented).toBe(false)
  await fireEvent.keyDown(swatch, { key: 'Enter' })
  expect(screen.queryByRole('dialog', { name: 'Edit Event' })).toBeNull()
  expect(screen.getByRole('button', { name: 'Use colour #d63f8c for Work' })).toBeTruthy()
})

test('the picker stays shut while its colour change is in flight', async () => {
  const settles = new Map<number, (value: unknown) => void>()
  serve(() => [], {
    list_calendars: () => [
      { id: 1, accountId: 1, name: 'Work', gone: false, readOnly: false, color: '#d9473f' },
      { id: 2, accountId: 1, name: 'Home', gone: false, readOnly: false, color: '#12a37f' },
    ],
    set_calendar_color: (args) =>
      new Promise((resolve) => {
        settles.set((args as { calendarId: number }).calendarId, resolve)
      }),
  })
  render(WeekView, { zone: 'UTC' })

  const dot = await screen.findByRole('button', { name: 'Colour of Work' })
  await fireEvent.click(dot)
  await fireEvent.click(await screen.findByRole('button', { name: 'Use colour #d63f8c for Work' }))
  // A second Calendar's pick goes in flight alongside the first; neither
  // picker reopens while its change is pending, so neither pending colour
  // can be discarded by re-picking the displayed one.
  await fireEvent.click(screen.getByRole('button', { name: 'Colour of Home' }))
  await fireEvent.click(await screen.findByRole('button', { name: 'Use colour #d98a0b for Home' }))
  await fireEvent.click(dot)
  await fireEvent.click(screen.getByRole('button', { name: 'Colour of Home' }))
  expect(screen.queryByRole('button', { name: /Use colour .* for Work/ })).toBeNull()
  expect(screen.queryByRole('button', { name: /Use colour .* for Home/ })).toBeNull()

  settles.get(1)?.(null)
  settles.get(2)?.(null)
  await vi.waitFor(() =>
    expect(screen.getByText('Work').closest('li')?.getAttribute('style')).toMatch(/--c:\s*#d63f8c/),
  )
  await fireEvent.click(dot)
  const current = await screen.findByRole('button', {
    name: 'Use colour #d63f8c for Work',
  })
  expect(current.getAttribute('aria-pressed')).toBe('true')
})

test('quick-create rejects an explicit gone Calendar name', async () => {
  const { calls } = serve(() => [], {
    list_calendars: () => [
      { id: 1, accountId: 1, name: 'Old Work', gone: true },
      { id: 2, accountId: 1, name: 'Home', gone: false },
    ],
  })
  render(WeekView, { zone: 'UTC' })

  await screen.findByText(/Old Work.*gone from server/i)
  await screen.findByRole('button', { name: /Commands/ })
  await fireEvent.keyDown(window, { key: 'k', ctrlKey: true })
  await fireEvent.input(screen.getByRole('combobox', { name: 'Command' }), {
    target: { value: 'Standup today at 9 #Old' },
  })
  await fireEvent.keyDown(screen.getByRole('combobox', { name: 'Command' }), { key: 'Enter' })

  expect(screen.queryByRole('option', { name: /Create/ })).toBeNull()
  expect(calls).not.toContain('create_event')
})

test('quick-create falls back to an enabled name when a disabled Calendar matches first', async () => {
  serve(() => [], {
    list_calendars: () => [
      { id: 1, accountId: 1, name: 'Workshop', gone: false, disabled: true },
      { id: 2, accountId: 1, name: 'Work', gone: false },
    ],
  })
  render(WeekView, { zone: 'UTC' })

  await screen.findByRole('button', { name: /Commands/ })
  await fireEvent.keyDown(window, { key: 'k', ctrlKey: true })
  await fireEvent.input(screen.getByRole('combobox', { name: 'Command' }), {
    target: { value: 'Standup today at 9 #Work' },
  })

  expect(await screen.findByRole('option', { name: /Create/ })).toBeTruthy()
})

test('a syncStatusChanged event shows and clears the syncing note in the header', async () => {
  serve(() => [])
  render(WeekView, { zone: 'UTC' })
  await screen.findByRole('button', { name: /W51/ })
  expect(screen.queryByText('Syncing…')).toBeNull()

  await emit('syncStatusChanged', { active: true })
  const header = screen.getByRole('banner')
  expect(await within(header).findByText('Syncing…')).toBeTruthy()

  await emit('syncStatusChanged', { active: false })
  expect(await screen.findByRole('button', { name: /W51/ })).toBeTruthy()
  expect(screen.queryByText('Syncing…')).toBeNull()
})

test('a live sync outcome acknowledges with the serialized lowercase change key', async () => {
  let acknowledged: unknown
  serve(() => [], {
    acknowledge_sync_outcome: (args) => {
      acknowledged = (args as { key: string }).key
      return true
    },
  })
  render(WeekView, { zone: 'UTC' })
  await screen.findByRole('button', { name: /W51/ })

  await emit('syncOutcome', {
    accounts: [
      {
        account: 1,
        calendars: [{ calendarId: 2, name: 'Home', change: 'failed', message: 'offline' }],
      },
    ],
  })

  expect(acknowledged).toBe('1:2:Home:failed:offline')
  expect(await screen.findByText(/1 Calendar could not sync/)).toBeTruthy()
})

test('a sync outcome reports both a deleted Calendar and a failed Calendar', async () => {
  serve(() => [])
  render(WeekView, { zone: 'UTC' })
  await screen.findByRole('button', { name: /W51/ })

  await emit('syncOutcome', {
    accounts: [
      {
        account: 1,
        calendars: [
          { calendarId: 1, name: 'Work', change: 'removed', message: null },
          { calendarId: 2, name: 'Home', change: 'failed', message: 'offline' },
        ],
      },
    ],
  })

  expect(
    await screen.findByText(/Calendar “Work” was deleted on the server; 1 Calendar could not sync/),
  ).toBeTruthy()
})

test('an outcome produced before mounting is shown once and every missed Account is kept', async () => {
  serve(() => [], {
    sync_outcomes: () => [
      {
        accounts: [
          {
            account: 1,
            calendars: [{ calendarId: 1, name: 'Work', change: 'removed', message: null }],
          },
        ],
      },
      {
        accounts: [
          {
            account: 2,
            calendars: [{ calendarId: 2, name: 'Home', change: 'failed', message: 'offline' }],
          },
        ],
      },
    ],
  })
  render(WeekView, { zone: 'UTC' })

  await screen.findByRole('button', { name: /W51/ })
  expect(
    await screen.findByText(/Calendar “Work” was deleted on the server; 1 Calendar could not sync/),
  ).toBeTruthy()
})

test('a mounted outcome and its earlier query result are shown once', async () => {
  const outcome = {
    accounts: [
      {
        account: 1,
        calendars: [{ calendarId: 1, name: 'Work', change: 'failed', message: 'offline' }],
      },
    ],
  }
  serve(() => [], {
    sync_outcomes: () => [outcome],
    acknowledge_sync_outcome: () => false,
  })
  render(WeekView, { zone: 'UTC' })

  expect(await screen.findByText(/1 Calendar could not sync/)).toBeTruthy()
  await emit('syncOutcome', outcome)
  expect(screen.getByText(/1 Calendar could not sync/)).toBeTruthy()
})

test('a live outcome arriving during the initial drain is kept with drained outcomes', async () => {
  let settleDrain: ((outcomes: unknown[]) => void) | undefined
  serve(() => [], {
    sync_outcomes: () =>
      new Promise((resolve) => {
        settleDrain = resolve as (outcomes: unknown[]) => void
      }),
  })
  render(WeekView, { zone: 'UTC' })
  await screen.findByRole('button', { name: /W51/ })

  await emit('syncOutcome', {
    accounts: [
      {
        account: 1,
        calendars: [{ calendarId: 1, name: 'Work', change: 'removed', message: null }],
      },
    ],
  })
  expect(await screen.findByText(/Calendar “Work” was deleted on the server/)).toBeTruthy()

  settleDrain?.([
    {
      accounts: [
        {
          account: 2,
          calendars: [{ calendarId: 2, name: 'Home', change: 'failed', message: 'offline' }],
        },
      ],
    },
  ])

  expect(
    await screen.findByText(/Calendar “Work” was deleted on the server; 1 Calendar could not sync/),
  ).toBeTruthy()
})

test('an informational sync outcome does not clear another Account failure', async () => {
  serve(() => [])
  render(WeekView, { zone: 'UTC' })
  await screen.findByRole('button', { name: /W51/ })

  await emit('syncOutcome', {
    accounts: [
      {
        account: 1,
        calendars: [{ calendarId: 1, name: 'Work', change: 'failed', message: 'offline' }],
      },
    ],
  })
  expect(await screen.findByText(/1 Calendar could not sync/)).toBeTruthy()

  await emit('syncOutcome', {
    accounts: [
      {
        account: 2,
        calendars: [{ calendarId: 2, name: 'Home', change: 'added', message: null }],
      },
    ],
  })

  expect(await screen.findByText(/1 Calendar could not sync/)).toBeTruthy()
})

test('the header keeps a live status region for sync, empty while idle', async () => {
  serve(() => [])
  render(WeekView, { zone: 'UTC' })
  await screen.findByRole('button', { name: /W51/ })
  const header = screen.getByRole('banner')
  const status = within(header).getByRole('status')
  expect(status.textContent).toBe('')

  await emit('syncStatusChanged', { active: true })
  expect(await within(header).findByText('Syncing…')).toBe(status)

  await emit('syncStatusChanged', { active: false })
  await screen.findByRole('button', { name: /W51/ })
  expect(within(header).getByRole('status')).toBe(status)
  expect(status.textContent).toBe('')
})

test('a view mounting mid-sync asks for the current activity', async () => {
  serve(() => [], { sync_activity: () => true })
  render(WeekView, { zone: 'UTC' })
  expect(await within(screen.getByRole('banner')).findByText('Syncing…')).toBeTruthy()
})

test('a calendarChanged event re-pulls the week', async () => {
  let title = 'Standup'
  const { queries } = serve(() => [timed(title, '2026-12-14T09:00:00Z', '2026-12-14T09:15:00Z')])
  render(WeekView, { zone: 'UTC' })
  await screen.findByRole('article', { name: /Standup/ })

  title = 'Daily'
  await emit('calendarChanged', { calendarIds: [1] })
  expect(await screen.findByRole('article', { name: /Daily/ })).toBeTruthy()
  expect(queries).toHaveLength(2)
})

test('a rejected gone-Calendar removal shows a message', async () => {
  serve(() => [], {
    list_calendars: () => [{ id: 1, accountId: 1, name: 'Work', gone: true, color: '#6e56cf' }],
    remove_calendar: () => {
      throw new Error('Calendar still has Pending changes')
    },
  })
  render(WeekView, { zone: 'UTC' })

  await screen.findByRole('button', { name: /Commands/ })
  await fireEvent.click(screen.getByRole('button', { name: /Commands/ }))
  await fireEvent.click(await screen.findByRole('option', { name: 'Remove gone Calendar: Work' }))

  const message = await screen.findByText(/Calendar still has Pending changes/)
  expect(message.closest('[role="alert"]')).toBeTruthy()
})

test('d switches between light and dark, and the choice is kept', async () => {
  serve(() => [])
  localStorage.clear()
  delete document.documentElement.dataset.theme
  window.matchMedia = ((query: string) => ({
    matches: query.includes('dark'),
  })) as typeof window.matchMedia
  render(WeekView, { zone: 'UTC' })
  await screen.findByRole('button', { name: /W51/ })

  // The system is dark: the first switch goes light.
  await fireEvent.keyDown(window, { key: 'd' })
  expect(document.documentElement.dataset.theme).toBe('light')
  expect(localStorage.getItem('tca.theme')).toBe('light')
  await fireEvent.keyDown(window, { key: 'd' })
  expect(document.documentElement.dataset.theme).toBe('dark')
  expect(localStorage.getItem('tca.theme')).toBe('dark')
})

test('a card across the repeated hour is labelled with its real end', async () => {
  vi.setSystemTime(new Date('2026-10-25T12:00:00Z'))
  serve(() => [timed('Overnight', '2026-10-25T00:30:00Z', '2026-10-25T01:15:00Z')])
  render(WeekView, { zone: 'Europe/Berlin' })
  expect(await screen.findByRole('article', { name: 'Overnight, 02:30–02:15' })).toBeTruthy()
})

test('Tab stays in the open palette', async () => {
  serve(() => [])
  render(WeekView, { zone: 'UTC' })
  await screen.findByRole('button', { name: /W51/ })
  await fireEvent.keyDown(window, { key: '/' })
  const input = screen.getByRole('combobox', { name: 'Command' })
  // Not prevented, focus would leave for the calendar behind.
  expect(await fireEvent.keyDown(input, { key: 'Tab', shiftKey: true })).toBe(false)
})

test('the theme command follows the system until a theme is picked', async () => {
  serve(() => [])
  localStorage.clear()
  delete document.documentElement.dataset.theme
  let dark = false
  const listeners: (() => void)[] = []
  window.matchMedia = (() => ({
    get matches() {
      return dark
    },
    addEventListener: (_: string, listener: () => void) => listeners.push(listener),
    removeEventListener: () => {},
  })) as unknown as typeof window.matchMedia
  render(WeekView, { zone: 'UTC' })
  await screen.findByRole('button', { name: /W51/ })

  dark = true
  listeners.forEach((listener) => listener())
  await fireEvent.keyDown(window, { key: '/' })
  expect(screen.getByRole('option', { name: /Switch to light theme/ })).toBeTruthy()
})

test('a new Display zone re-places and re-pulls the week', async () => {
  const { queries } = serve(() => [standup()])
  const view = render(WeekView, { zone: 'UTC' })
  await screen.findByRole('article', { name: 'Standup, 09:00–09:15' })

  await view.rerender({ zone: 'Europe/Berlin' })
  expect(await screen.findByRole('article', { name: 'Standup, 10:00–10:15' })).toBeTruthy()
  await vi.waitFor(() => expect(queries.at(-1)?.displayZone).toBe('Europe/Berlin'))
})

test('the shown week follows today into a new week, unless another week was picked', async () => {
  vi.useFakeTimers({ toFake: ['Date', 'setInterval', 'clearInterval'] })
  vi.setSystemTime(new Date('2026-12-20T23:59:50Z'))
  const { queries } = serve(() => [])
  render(WeekView, { zone: 'UTC' })
  await screen.findByRole('button', { name: /W51/ })

  vi.setSystemTime(new Date('2026-12-21T00:00:20Z'))
  vi.advanceTimersByTime(30_000)
  expect(await screen.findByRole('button', { name: /W52/ })).toBeTruthy()

  // Looking at another week, a new day leaves it alone.
  await fireEvent.keyDown(window, { key: 'l' })
  await screen.findByRole('button', { name: /W53/ })
  vi.setSystemTime(new Date('2026-12-22T00:00:20Z'))
  vi.advanceTimersByTime(30_000)
  await vi.waitFor(() => expect(queries.at(-1)?.fromDate).toBe('2026-12-28'))
  expect(screen.getByRole('button', { name: /W53/ })).toBeTruthy()
})

test('Ctrl+K and Escape reach the palette even when its input lost focus', async () => {
  serve(() => [])
  render(WeekView, { zone: 'UTC' })
  await screen.findByRole('button', { name: /W51/ })

  await fireEvent.keyDown(window, { key: 'k', ctrlKey: true })
  const input = screen.getByRole('combobox', { name: 'Command' })
  expect(document.activeElement).toBe(input)

  // Another surface takes the focus while the palette stays open, as the
  // mini-month does when it is opened over it.
  await fireEvent.click(screen.getByRole('button', { name: /December/ }))
  expect(screen.getByRole('dialog', { name: 'Pick a week' })).toBeTruthy()
  expect(document.activeElement).not.toBe(input)

  // Ctrl+K brings the keyboard back to the palette rather than doing nothing,
  // and closes the mini-month that had taken it.
  await fireEvent.keyDown(window, { key: 'k', ctrlKey: true })
  expect(document.activeElement).toBe(input)
  expect(screen.queryByRole('dialog', { name: 'Pick a week' })).toBeNull()

  // The Commands button does too.
  input.blur()
  await fireEvent.click(screen.getByRole('button', { name: /Commands/ }))
  expect(document.activeElement).toBe(input)

  // And Escape closes it from outside the input, so it is never a trap.
  input.blur()
  await fireEvent.keyDown(window, { key: 'Escape' })
  expect(screen.queryByRole('dialog', { name: 'Commands' })).toBeNull()
  // Closing hands the focus back to the button that opens it.
  expect(document.activeElement).toBe(screen.getByRole('button', { name: /Commands/ }))
})

test('Enter on the Commands button activates it instead of the selected Event', async () => {
  serve(() => [standup()])
  render(WeekView, { zone: 'UTC' })
  await screen.findByRole('article', { name: /Standup/ })

  // Tab selects the Event, then the palette opens and closes onto the
  // Commands button, which now holds the focus.
  await fireEvent.keyDown(window, { key: 'Tab' })
  await fireEvent.keyDown(window, { key: 'k', ctrlKey: true })
  const input = screen.getByRole('combobox', { name: 'Command' })
  await fireEvent.keyDown(input, { key: 'Escape' })
  const button = screen.getByRole('button', { name: /Commands/ })
  expect(document.activeElement).toBe(button)

  // Not prevented: Enter is the button's own activation, not the
  // selection's "open the Event".
  expect(await fireEvent.keyDown(button, { key: 'Enter' })).toBe(true)
})

test('Escape over the palette and mini-month closes the mini-month first', async () => {
  serve(() => [])
  render(WeekView, { zone: 'UTC' })
  await screen.findByRole('button', { name: /W51/ })

  await fireEvent.keyDown(window, { key: 'k', ctrlKey: true })
  const input = screen.getByRole('combobox', { name: 'Command' })
  await fireEvent.click(screen.getByRole('button', { name: /December/ }))
  expect(screen.getByRole('dialog', { name: 'Pick a week' })).toBeTruthy()

  await fireEvent.keyDown(window, { key: 'Escape' })
  expect(screen.queryByRole('dialog', { name: 'Pick a week' })).toBeNull()
  expect(screen.getByRole('dialog', { name: 'Commands' })).toBeTruthy()
  expect(document.activeElement).toBe(input)
})

test('a command that reopens the palette keeps its input focused', async () => {
  serve(() => [])
  render(WeekView, { zone: 'UTC' })
  await screen.findByRole('button', { name: /W51/ })

  await fireEvent.keyDown(window, { key: 'k', ctrlKey: true })
  const input = screen.getByRole('combobox', { name: 'Command' })
  // New Event closes the palette and opens it again in the same tick.
  await fireEvent.keyDown(input, { key: 'Enter' })
  expect(screen.getByRole('dialog', { name: 'Commands' })).toBeTruthy()
  expect(document.activeElement).toBe(input)
})

test('refocusing the palette keeps the week-start list it was showing', async () => {
  serve(() => [])
  render(WeekView, { zone: 'UTC' })
  await screen.findByRole('button', { name: /W51/ })

  await fireEvent.keyDown(window, { key: 'k', ctrlKey: true })
  const input = screen.getByRole('combobox', { name: 'Command' })
  await fireEvent.input(input, { target: { value: 'Week starts' } })
  await fireEvent.keyDown(input, { key: 'Enter' })
  expect(screen.getByRole('option', { name: 'Monday' })).toBeTruthy()

  // Ctrl+K only takes the keyboard back: it must not swap the list out.
  input.blur()
  await fireEvent.keyDown(window, { key: 'k', ctrlKey: true })
  expect(document.activeElement).toBe(input)
  expect(screen.getByRole('option', { name: 'Monday' })).toBeTruthy()
})
