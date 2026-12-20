// Copyright 2026 hrzlgnm
// SPDX-License-Identifier: MIT

import { emit } from '@tauri-apps/api/event'
import { clearMocks, mockIPC } from '@tauri-apps/api/mocks'
import { cleanup, fireEvent, render, screen, waitFor, within } from '@testing-library/svelte'
import { afterEach, beforeEach, expect, test, vi } from 'vitest'
import type { MutationResult, OccurrenceView, RangeQuery } from '../api'
import { idleSyncActivity } from '../api'
import WeekView from './WeekView.svelte'

type Args = Record<string, unknown>

const calendars = [{ id: 1, accountId: 1, name: 'Work', gone: false, color: '#6e56cf' }]

function timed(title: string, startUtc: string, endUtc: string): OccurrenceView {
  const at = (instantUtc: string) => ({ local: '', zoneId: 'UTC', instantUtc })
  return {
    id: { calendarId: 1, uid: title, recurrenceId: null },
    title,
    description: null,
    categories: [],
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

const result = (upserted: OccurrenceView[] = []): MutationResult => ({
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
      if (cmd === 'sync_activity') return idleSyncActivity
      if (cmd === 'get_autostart') return false
      if (cmd === 'get_category_colors') return []
      if (cmd === 'sync_outcomes') return []
      if (cmd === 'acknowledge_sync_outcome') return true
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
  expect(
    screen.getByRole('option', { name: /Hide weekend/ }).querySelector('kbd')?.textContent,
  ).toBe('W')
  await fireEvent.keyDown(screen.getByRole('combobox', { name: 'Command' }), { key: 'Enter' })
  await waitFor(() => expect(screen.getAllByRole('columnheader')).toHaveLength(5))

  await fireEvent.click(screen.getByRole('button', { name: /Commands/ }))
  await fireEvent.input(screen.getByRole('combobox', { name: 'Command' }), {
    target: { value: 'weekend' },
  })
  expect(screen.getByRole('option', { name: /Show weekend/ })).toBeTruthy()
  expect(
    screen.getByRole('option', { name: /Show weekend/ }).querySelector('kbd')?.textContent,
  ).toBe('W')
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
      return result([timed('Review', `${start}:00Z`, `${end}:00Z`)])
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
    replySupported: false,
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
  // Going to today stays in the same week: the reveal survives.
  await fireEvent.keyDown(window, { key: 't' })
  expect(await screen.findByRole('article', { name: /Market/ })).toBeTruthy()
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

test('a seconds-long Saturday Occurrence still counts as only on the hidden weekend', async () => {
  localStorage.setItem('tca.showWeekend', 'false')
  serve(() => [friday(), timed('Blink', '2026-12-19T00:00:00Z', '2026-12-19T00:00:30Z')])
  render(WeekView, { zone: 'UTC' })
  await screen.findByRole('article', { name: /Review/ })
  expect(screen.getByRole('button', { name: /hidden weekend/ }).textContent).toMatch(/1/)
})

test('Alt+ArrowRight on an All-day Event with the weekend hidden rejects without throwing', async () => {
  localStorage.setItem('tca.showWeekend', 'false')
  const calls = serve(() => [allDay('Trip', '2026-12-18', '2026-12-19')])
  render(WeekView, { zone: 'UTC' })
  await screen.findByRole('article', { name: /Trip/ })
  await fireEvent.keyDown(window, { key: 'Tab' })
  await fireEvent.keyDown(window, { key: 'ArrowRight', altKey: true })
  expect(calls.some(([cmd]) => cmd === 'update_event')).toBe(false)
})

test('two quick Alt+ArrowRights step Friday to Monday, then Tuesday', async () => {
  localStorage.setItem('tca.showWeekend', 'false')
  let arrive: (() => void) | null = null
  let current = friday()
  const calls = serve(() => [current], {
    get_occurrence: () => ({
      occurrence: friday(),
      calendarName: 'Work',
      location: null,
      originalZone: 'UTC',
      organizer: null,
      attendees: [],
      replyState: null,
      replySupported: false,
    }),
    update_event: (args) => {
      const { start, end } = args.fields as { start: string; end: string }
      const moved = timed('Review', `${start}:00Z`, `${end}:00Z`)
      current = moved
      if (!arrive) {
        return new Promise<MutationResult>((resolve) => {
          arrive = () => resolve(result([moved]))
        })
      }
      return result([moved])
    },
  })
  const moves = () => calls.filter(([cmd]) => cmd === 'update_event')
  render(WeekView, { zone: 'UTC' })
  await screen.findByRole('article', { name: /Review/ })
  await fireEvent.keyDown(window, { key: 'Tab' })
  await fireEvent.keyDown(window, { key: 'ArrowRight', altKey: true })
  await fireEvent.keyDown(window, { key: 'ArrowRight', altKey: true })
  await waitFor(() => expect(moves()).toHaveLength(1))
  // The second press already draws Tuesday: the popover opens on the
  // drawn day, not on the core's Friday.
  await fireEvent.keyDown(window, { key: 'Enter' })
  const popover = await screen.findByRole('dialog', { name: 'Review' })
  expect((within(popover).getByLabelText('Day') as HTMLInputElement).value).toBe('2026-12-22')
  await fireEvent.keyDown(within(popover).getByRole('textbox', { name: 'Title' }), {
    key: 'Escape',
  })
  arrive!()
  await waitFor(() => expect(moves()).toHaveLength(2))
  expect(moves()[0][1].fields).toEqual({ start: '2026-12-21T14:00', end: '2026-12-21T15:00' })
  expect(moves()[1][1].fields).toEqual({ start: '2026-12-22T14:00', end: '2026-12-22T15:00' })
})

test('a queued resize that would end on the hidden Saturday is refused at the second step', async () => {
  localStorage.setItem('tca.showWeekend', 'false')
  let arrive: (() => void) | null = null
  let current = timed('Late', '2026-12-18T23:00:00Z', '2026-12-18T23:45:00Z')
  const calls = serve(() => [current], {
    update_event: (args) => {
      const { start, end } = args.fields as { start: string; end: string }
      const moved = timed('Late', `${start}:00Z`, `${end}:00Z`)
      current = moved
      if (!arrive) {
        return new Promise<MutationResult>((resolve) => {
          arrive = () => resolve(result([moved]))
        })
      }
      return result([moved])
    },
  })
  const moves = () => calls.filter(([cmd]) => cmd === 'update_event')
  render(WeekView, { zone: 'UTC' })
  await screen.findByRole('article', { name: /Late/ })
  await fireEvent.keyDown(window, { key: 'Tab' })
  const label = () => screen.getByRole('article', { current: true }).getAttribute('aria-label')
  await fireEvent.keyDown(window, { key: 'ArrowDown', altKey: true, shiftKey: true })
  const firstEnd = label()
  // The second step would end on the hidden Saturday: refused before it
  // is drawn.
  await fireEvent.keyDown(window, { key: 'ArrowDown', altKey: true, shiftKey: true })
  expect(label()).toBe(firstEnd)
  await waitFor(() => expect(moves()).toHaveLength(1))
  arrive!()
  await new Promise((resolve) => setTimeout(resolve, 200))
  expect(moves()).toHaveLength(1)
  expect(moves()[0][1].fields).toEqual({ start: '2026-12-18T23:00', end: '2026-12-19T00:00' })
})

test('a superseded openOccurrence lookup does not replace a popover opened by hand', async () => {
  localStorage.setItem('tca.showWeekend', 'false')
  const elsewhere = timed('Elsewhere', '2026-12-19T12:00:00Z', '2026-12-19T13:00:00Z')
  const detail = (occurrence: OccurrenceView) => ({
    occurrence,
    calendarName: 'Work',
    location: null,
    originalZone: null,
    organizer: null,
    attendees: [],
    replyState: null,
    replySupported: false,
  })
  let resolveElsewhere: ((value: unknown) => void) | null = null
  serve(() => [friday()], {
    get_occurrence: (args) =>
      (args.id as OccurrenceView['id']).uid === 'Elsewhere'
        ? new Promise((resolve) => {
            resolveElsewhere = resolve
          })
        : detail(friday()),
  })
  render(WeekView, { zone: 'UTC' })
  await screen.findByRole('article', { name: /Review/ })

  await emit('openOccurrence', elsewhere.id)
  await fireEvent.keyDown(window, { key: 'Tab' })
  await fireEvent.keyDown(window, { key: 'Enter' })
  await screen.findByRole('dialog', { name: 'Review' })

  resolveElsewhere!(detail(elsewhere))
  await new Promise((resolve) => setTimeout(resolve, 200))
  expect(screen.getByRole('dialog', { name: 'Review' })).toBeTruthy()
  expect(screen.queryByRole('dialog', { name: 'Elsewhere' })).toBeNull()
  // The superseded request must not have revealed the weekend either.
  expect(screen.getAllByRole('columnheader')).toHaveLength(5)
})

test('a Reminder opens its Event even when its Calendar is hidden from the week', async () => {
  // Hidden is view-only (ADR 0007): the range leaves the Event out, but its
  // Reminder still fires and clicking it must still open the Event.
  const quiet = timed('Quiet', '2026-12-16T09:00:00Z', '2026-12-16T10:00:00Z')
  serve(() => [friday()], {
    get_occurrence: () => ({
      occurrence: quiet,
      calendarName: 'Work',
      location: null,
      originalZone: null,
      organizer: null,
      attendees: [],
      replyState: null,
      replySupported: false,
    }),
  })
  render(WeekView, { zone: 'UTC' })
  await screen.findByRole('article', { name: /Review/ })
  expect(screen.queryByRole('article', { name: /Quiet/ })).toBeNull()

  await emit('openOccurrence', quiet.id)
  expect(await screen.findByRole('dialog', { name: 'Quiet' })).toBeTruthy()
})
