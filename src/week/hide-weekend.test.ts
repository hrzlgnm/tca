// Copyright 2026 hrzlgnm
// SPDX-License-Identifier: MIT

import { emit } from '@tauri-apps/api/event'
import { clearMocks, mockIPC } from '@tauri-apps/api/mocks'
import { cleanup, fireEvent, render, screen, waitFor, within } from '@testing-library/svelte'
import { afterEach, beforeEach, expect, test, vi } from 'vitest'
import type { MutationResult, OccurrenceView, RangeQuery } from '../api'
import WeekView from './WeekView.svelte'

type Args = Record<string, unknown>

const calendars = [{ id: 1, accountId: 1, name: 'Work', gone: false }]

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
    declined: false,
    pending: false,
    conflict: false,
    trackedEntryId: null,
  }
}

function allDay(title: string, start: string, end: string): OccurrenceView {
  return {
    ...timed(title, '', ''),
    allDay: true,
    start,
    end,
  }
}

const result = (changeId: number | null, upserted: OccurrenceView[] = []): MutationResult => ({
  changeId,
  upserted,
  removed: [],
})

function serve(
  occurrences: (query: RangeQuery) => OccurrenceView[],
  more: Record<string, (args: Args) => unknown> = {},
) {
  const calls: [string, Args][] = []
  mockIPC(
    (cmd, args) => {
      calls.push([cmd, args as Args])
      if (cmd === 'list_calendars') return calendars
      if (cmd === 'get_range') {
        const query = (args as { query: RangeQuery }).query
        return { occurrences: occurrences(query) }
      }
      if (cmd === 'sync_activity') return false
      const handler = more[cmd]
      if (!handler) throw new Error(`unexpected command ${cmd}`)
      return handler(args as Args)
    },
    { shouldMockEvents: true },
  )
  return calls
}

// Wednesday, December 16th, 2026. The week runs Mon 14th to Sun 20th.
const friday = () => timed('Review', '2026-12-18T14:00:00Z', '2026-12-18T15:00:00Z')
const saturday = () => timed('Market', '2026-12-19T10:00:00Z', '2026-12-19T11:00:00Z')

beforeEach(() => {
  vi.useFakeTimers({ toFake: ['Date'], now: new Date('2026-12-16T10:30:00Z') })
  localStorage.removeItem('tca.showWeekend')
})

afterEach(async () => {
  cleanup()
  await new Promise((resolve) => setTimeout(resolve))
  clearMocks()
  vi.useRealTimers()
  localStorage.removeItem('tca.showWeekend')
})

test('Shift+W hides the weekend, counts what is only there, and the hint brings it back', async () => {
  serve(() => [friday(), saturday()])
  render(WeekView, { zone: 'UTC' })
  await screen.findByRole('article', { name: /Market/ })

  await fireEvent.keyDown(window, { key: 'W', shiftKey: true })
  await waitFor(() => expect(screen.getAllByRole('columnheader')).toHaveLength(5))
  expect(screen.queryByText(/Saturday|Sunday/)).toBeNull()
  expect(screen.queryByRole('article', { name: /Market/ })).toBeNull()
  expect(localStorage.getItem('tca.showWeekend')).toBe('false')

  const hint = screen.getByRole('button', { name: /hidden weekend/ })
  expect(hint.textContent).toContain('1')
  await fireEvent.click(hint)
  await waitFor(() => expect(screen.getAllByRole('columnheader')).toHaveLength(7))
  expect(await screen.findByRole('article', { name: /Market/ })).toBeTruthy()
  expect(localStorage.getItem('tca.showWeekend')).toBe('true')
})

test('a saved hidden weekend starts hidden, quietly when nothing is only there', async () => {
  localStorage.setItem('tca.showWeekend', 'false')
  serve(() => [friday()])
  render(WeekView, { zone: 'UTC' })
  expect(await screen.findByRole('article', { name: /Review/ })).toBeTruthy()
  expect(screen.getAllByRole('columnheader')).toHaveLength(5)
  expect(screen.queryByRole('button', { name: /hidden weekend/ })).toBeNull()
})

test('the palette names the action the weekend toggle will take', async () => {
  serve(() => [friday()])
  render(WeekView, { zone: 'UTC' })
  await screen.findByRole('article', { name: /Review/ })

  await fireEvent.click(screen.getByRole('button', { name: /Commands/ }))
  await fireEvent.input(screen.getByRole('combobox', { name: 'Command' }), {
    target: { value: 'weekend' },
  })
  expect(screen.getByRole('option', { name: /Hide weekend/ })).toBeTruthy()
  await fireEvent.keyDown(screen.getByRole('combobox', { name: 'Command' }), { key: 'Enter' })
  await waitFor(() => expect(screen.getAllByRole('columnheader')).toHaveLength(5))

  await fireEvent.click(screen.getByRole('button', { name: /Commands/ }))
  await fireEvent.input(screen.getByRole('combobox', { name: 'Command' }), {
    target: { value: 'weekend' },
  })
  expect(screen.getByRole('option', { name: /Show weekend/ })).toBeTruthy()
})

test('Tab skips Occurrences that only fall on hidden days', async () => {
  localStorage.setItem('tca.showWeekend', 'false')
  serve(() => [friday(), saturday()])
  render(WeekView, { zone: 'UTC' })
  await screen.findByRole('article', { name: /Review/ })

  await fireEvent.keyDown(window, { key: 'Tab' })
  expect(screen.getByRole('article', { current: true }).getAttribute('aria-label')).toMatch(
    /^Review/,
  )
  await fireEvent.keyDown(window, { key: 'Tab' })
  expect(screen.getByRole('article', { current: true }).getAttribute('aria-label')).toMatch(
    /^Review/,
  )
})

test('Alt+ArrowRight on a Friday Event moves it to the next drawn day, Monday', async () => {
  localStorage.setItem('tca.showWeekend', 'false')
  const calls = serve(() => [friday()], {
    update_event: (args) => {
      const { start, end } = args.fields as { start: string; end: string }
      return result(7, [timed('Review', `${start}:00Z`, `${end}:00Z`)])
    },
  })
  render(WeekView, { zone: 'UTC' })
  await screen.findByRole('article', { name: /Review/ })
  await fireEvent.keyDown(window, { key: 'Tab' })
  await fireEvent.keyDown(window, { key: 'ArrowRight', altKey: true })
  await waitFor(() => expect(calls.some(([cmd]) => cmd === 'update_event')).toBe(true))
  const move = calls.find(([cmd]) => cmd === 'update_event')![1]
  expect(move.fields).toEqual({ start: '2026-12-21T14:00', end: '2026-12-21T15:00' })
})

test('an All-day Event spanning the hidden weekend stays, marked as continuing', async () => {
  localStorage.setItem('tca.showWeekend', 'false')
  serve(() => [
    allDay('Trip', '2026-12-18', '2026-12-21'),
    allDay('Party', '2026-12-19', '2026-12-20'),
  ])
  render(WeekView, { zone: 'UTC' })
  const trip = await screen.findByRole('article', { name: /Trip/ })
  expect(trip.textContent).toContain('›')
  expect(screen.queryByRole('article', { name: /Party/ })).toBeNull()
  expect(screen.getByRole('button', { name: /hidden weekend/ }).textContent).toContain('1')
})

test('a Friday Event crossing into the hidden Saturday keeps its Friday part', async () => {
  localStorage.setItem('tca.showWeekend', 'false')
  serve(() => [timed('Late', '2026-12-18T22:00:00Z', '2026-12-19T02:00:00Z')])
  render(WeekView, { zone: 'UTC' })
  expect(await screen.findByRole('article', { name: /Late/ })).toBeTruthy()
  expect(screen.queryByRole('button', { name: /hidden weekend/ })).toBeNull()
})

test('with today on a hidden Saturday the weekend stays hidden and no now line is drawn', async () => {
  vi.setSystemTime(new Date('2026-12-19T10:30:00Z'))
  localStorage.setItem('tca.showWeekend', 'false')
  serve(() => [friday()])
  const { container } = render(WeekView, { zone: 'UTC' })
  await screen.findByRole('article', { name: /Review/ })
  expect(screen.getAllByRole('columnheader')).toHaveLength(5)
  expect(container.querySelector('.nowall')).toBeNull()
})

test('openOccurrence reveals the weekend for that week only and opens the popover', async () => {
  localStorage.setItem('tca.showWeekend', 'false')
  const detail = (occurrence: OccurrenceView) => ({
    occurrence,
    calendarName: 'Work',
    location: null,
    originalZone: null,
    organizer: null,
    attendees: [],
    replyState: null,
  })
  serve((query) => (query.fromDate === '2026-12-14' ? [friday(), saturday()] : [friday()]), {
    get_occurrence: () => detail(saturday()),
  })
  render(WeekView, { zone: 'UTC' })
  await screen.findByRole('article', { name: /Review/ })
  expect(screen.queryByRole('article', { name: /Market/ })).toBeNull()

  await emit('openOccurrence', saturday().id)
  expect(await screen.findByRole('article', { name: /Market/ })).toBeTruthy()
  const dialog = await screen.findByRole('dialog', { name: 'Market' })
  expect(localStorage.getItem('tca.showWeekend')).toBe('false')

  await fireEvent.keyDown(within(dialog).getByRole('textbox', { name: /Title/ }), {
    key: 'Escape',
  })
  await fireEvent.keyDown(window, { key: 'l' })
  await waitFor(() => expect(screen.getAllByRole('columnheader')).toHaveLength(5))
  expect(localStorage.getItem('tca.showWeekend')).toBe('false')
})

test('the pull is the same full week whether the weekend is hidden or shown', async () => {
  const rangeArgs = (calls: [string, Args][]) =>
    calls.filter(([cmd]) => cmd === 'get_range').map(([, args]) => args)

  const shown = serve(() => [friday()])
  const first = render(WeekView, { zone: 'UTC' })
  await screen.findByRole('article', { name: /Review/ })
  const shownArgs = rangeArgs(shown)
  first.unmount()

  localStorage.setItem('tca.showWeekend', 'false')
  const hidden = serve(() => [friday()])
  render(WeekView, { zone: 'UTC' })
  await screen.findByRole('article', { name: /Review/ })
  expect(screen.getAllByRole('columnheader')).toHaveLength(5)
  expect(rangeArgs(hidden)).toEqual(shownArgs)
})
