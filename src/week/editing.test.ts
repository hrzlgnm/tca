// Copyright 2026 hrzlgnm
// SPDX-License-Identifier: MIT

// Creating, viewing and editing Events in the week view (decision #12),
// driven through the DOM against a mocked core.

import { mdiClockOutline, mdiLock, mdiShieldLock } from '@mdi/js'
import { cleanup, fireEvent, render, screen, waitFor, within } from '@testing-library/svelte'
import { afterEach, beforeEach, expect, test, vi } from 'vitest'
import type {
  AttendeeAvailability,
  BusyPeriod,
  EventFields,
  Recurrence,
  FreeBusyView,
  MutationResult,
  OccurrenceDetail,
  OccurrenceView,
} from '../contract'
import {
  aCalendar,
  aDetail,
  anOccurrence,
  aRepeat,
  fakeCore,
  zoned,
  type FakeCore,
  type FakeHandler,
  type FakeOverrides,
} from '../testing/fake-core'
import { forgetSpellModelAvailability } from '../spell/spellcheck'
import { columns, weekDays } from '../shared/layout'
import { en } from '../i18n/catalogs'
import WeekView from './WeekView.svelte'

type Args = Record<string, unknown>

const calendars = [
  aCalendar({ id: 1, name: 'Work' }),
  aCalendar({ id: 2, name: 'Home', color: '#0b8fd6' }),
]

function timed(
  title: string,
  startUtc: string,
  endUtc: string,
  more: Partial<OccurrenceView> = {},
): OccurrenceView {
  return anOccurrence({
    id: { calendarId: 1, uid: title, recurrenceId: null },
    title,
    start: zoned(startUtc),
    end: zoned(endUtc),
    ...more,
  })
}

const standup = (more: Partial<OccurrenceView> = {}) =>
  timed('Standup', '2026-12-16T09:00:00Z', '2026-12-16T09:15:00Z', more)

const result = (upserted: OccurrenceView[] = []): MutationResult => ({
  upserted,
  removed: [],
})

/** The fake serving the current test, closed after it. */
let core: FakeCore | undefined

/** Mount-time reads the tests don't count as sent commands. */
const BACKGROUND = [
  'list_calendars',
  'get_calendar_range',
  'get_time_tracking_range',
  'sync_activity',
  'get_autostart',
  'get_category_colors',
  'list_attendee_suggestions',
  'sync_outcomes',
  'take_opened_ics',
  'acknowledge_sync_outcome',
  'get_clockodo_status',
  'spell_model_enabled',
  'get_occurrence',
  'get_undo_state',
]

/** Serves the week and records every mutation the view sends. */
function serve(occurrences: OccurrenceView[], more: FakeOverrides = {}) {
  core = fakeCore(
    {
      // A mutation without a handler queues nothing, as the core would.
      ...Object.fromEntries(
        [
          'create_event',
          'update_event',
          'delete_event',
          'reply_event',
          'retry_reply',
          'retry_invitation',
          'discard_pending_change',
          'retry_pending_change',
        ].map((cmd) => [cmd, result()]),
      ),
      list_calendars: calendars,
      get_calendar_range: { occurrences },
      get_category_colors: [],
      sync_outcomes: [],
      acknowledge_sync_outcome: true,
      spell_model_enabled: false,
      ...more,
      get_occurrence: (args: Args) => {
        const { id } = args as { id: OccurrenceView['id'] }
        const found = occurrences.find((one) => one.id.uid === id.uid)!
        return (more.get_occurrence as FakeHandler | undefined)?.(args) ?? aDetail(found)
      },
    },
    { ignore: BACKGROUND },
  )
  return core.calls()
}

/** The toast, by its test id: the sync status regions share its `status` role. */
const findToast = () => screen.findByTestId('toast')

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
  vi.useRealTimers()
  await new Promise((resolve) => setTimeout(resolve))
  core?.close()
  core = undefined
  // The availability answer is shared per app run: each test is a new one.
  forgetSpellModelAvailability()
})

test.each([
  { title: 'Two-day trip', end: '2026-12-17', readOnly: false, dates: 'Tue 15 Dec – Wed 16 Dec' },
  { title: 'Read-only trip', end: '2026-12-17', readOnly: true, dates: 'Tue 15 Dec – Wed 16 Dec' },
  { title: 'Long trip', end: '2026-12-19', readOnly: false, dates: 'Tue 15 Dec – Fri 18 Dec' },
  { title: 'One-day trip', end: '2026-12-16', readOnly: false, dates: 'Tue 15 Dec' },
])(
  'an all-day popover shows the inclusive dates for $title',
  async ({ title, end, readOnly, dates }) => {
    const occurrence = timed(title, '2026-12-15T00:00:00Z', `${end}T00:00:00Z`, {
      allDay: true,
      start: '2026-12-15',
      end,
      readOnly,
    })
    serve([occurrence])
    render(WeekView, { zone: 'UTC' })

    await fireEvent.click(await screen.findByRole('article', { name: `${title}, all day` }))
    const popover = await screen.findByRole('dialog', { name: title })
    expect(popover.textContent).toContain(dates)
  },
)

test('a click opens the popover, Enter saves what changed, and the toast reports success', async () => {
  const sent = serve([standup()], {
    get_occurrence: () => aDetail(standup(), { location: 'Room 1' }),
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
  const toast = await findToast()
  expect(toast.getAttribute('role')).toBe('status')
  expect(toast.textContent).toContain('Saved “Daily”')
  expect(within(toast).queryByText('Error')).toBeNull()
  expect(within(toast).queryByRole('button', { name: /Undo|Redo/ })).toBeNull()
})

test('the Event popover is wider than the shared default, capped to the window', async () => {
  serve([standup()])
  render(WeekView, { zone: 'UTC' })
  sizeGrid()
  const card = await screen.findByRole('article', { name: /Standup/ })
  await fireEvent.pointerDown(card, { ...point(2, 9.1), button: 0, pointerId: 1 })
  await fireEvent.pointerUp(card, { ...point(2, 9.1), pointerId: 1 })

  const popover = await screen.findByRole('dialog', { name: 'Standup' })
  expect(popover.style.width).toBe('480px')

  // A window narrower than the requested width leaves the popover a margin.
  const innerWidth = vi.spyOn(window, 'innerWidth', 'get').mockReturnValue(400)
  await fireEvent(window, new Event('resize'))
  await waitFor(() => expect(popover.style.width).toBe('376px'))
  innerWidth.mockRestore()
})

test('a failed save keeps the popover open and shows the reason', async () => {
  const sent = serve([standup()], {
    get_occurrence: () => aDetail(standup(), { location: 'Room 1' }),
    update_event: () => {
      throw { kind: 'network', message: 'offline' }
    },
  })
  render(WeekView, { zone: 'UTC' })
  await screen.findByRole('article', { name: /Standup/ })
  const popover = await openFirst('Standup')
  const title = within(popover).getByRole('textbox', { name: 'Title' })
  await fireEvent.input(title, { target: { value: 'Daily' } })
  await fireEvent.keyDown(title, { key: 'Enter' })

  await waitFor(() => expect(sent.map(([cmd]) => cmd)).toEqual(['update_event']))
  // The core refused: the popover (and the draft) stay, and the reason is
  // shown in it instead of a toast the user cannot tie back to the form.
  const alert = await within(popover).findByRole('alert')
  expect(alert.textContent).toContain('offline')
  expect(screen.queryByTestId('toast')).toBeNull()
  const kept = within(popover).getByRole('textbox', { name: 'Title' }) as HTMLInputElement
  expect(kept.value).toBe('Daily')
})

test('an error toast pauses its timeout while focused and resumes on blur', async () => {
  const sent = serve([standup()], {
    update_event: () => {
      throw { kind: 'network', message: 'offline' }
    },
  })
  render(WeekView, { zone: 'UTC' })
  await screen.findByRole('article', { name: /Standup/ })
  await fireEvent.keyDown(window, { key: 'Tab' })

  vi.useFakeTimers({
    toFake: ['Date', 'setTimeout', 'clearTimeout'],
    now: new Date('2026-12-16T10:30:00Z'),
  })
  await fireEvent.keyDown(window, { key: 'ArrowDown', altKey: true })
  await vi.waitFor(() => expect(sent).toHaveLength(1))

  const toast = screen.getByRole('alert')
  const dismiss = within(toast).getByRole('button', { name: 'Dismiss' })
  await vi.advanceTimersByTimeAsync(4_000)
  await fireEvent.focusIn(dismiss)
  await vi.advanceTimersByTimeAsync(12_000)
  expect(screen.getByRole('alert')).toBe(toast)

  await fireEvent.focusOut(toast, { relatedTarget: document.body })
  await vi.advanceTimersByTimeAsync(6_000)
  expect(screen.getByRole('alert')).toBe(toast)
  await vi.advanceTimersByTimeAsync(3_000)
  expect(screen.queryByTestId('toast')).toBeNull()
})

test('a failed Calendar sync outcome uses an error toast', async () => {
  serve([], {
    sync_outcomes: () => [
      {
        id: 0,
        accounts: [
          {
            account: 1,
            calendars: [{ calendarId: 1, name: 'Work', change: 'failed', message: 'offline' }],
          },
        ],
      },
    ],
    acknowledge_sync_outcome: () => true,
  })
  render(WeekView, { zone: 'UTC' })

  const toast = await screen.findByRole('alert')
  expect(toast.textContent).toContain('1 Calendar could not sync')
  expect(within(toast).getByText('Error')).toBeTruthy()
})

test('selecting the back one of two stacked Events leaves the front one on top', async () => {
  serve([
    timed('Back', '2026-12-16T09:00:00Z', '2026-12-16T10:30:00Z'),
    timed('Front', '2026-12-16T09:30:00Z', '2026-12-16T10:30:00Z'),
    timed('Alone', '2026-12-16T13:00:00Z', '2026-12-16T14:00:00Z'),
  ])
  render(WeekView, { zone: 'UTC' })
  const card = (name: string) => screen.getByRole('article', { name: new RegExp(`^${name}`) })
  const height = (name: string) => Number(getComputedStyle(card(name)).zIndex)
  const select = async (name: string) => {
    for (let i = 0; i < 4 && !card(name).classList.contains('selected'); i++) {
      await fireEvent.keyDown(window, { key: 'Tab' })
    }
    expect(card(name).classList.contains('selected')).toBe(true)
  }
  await screen.findByRole('article', { name: /^Back/ })

  await select('Back')
  expect(height('Front')).toBeGreaterThan(height('Back'))
  await select('Front')
  expect(height('Front')).toBeGreaterThan(height('Back'))
  // Any other selected Event is still raised.
  await select('Alone')
  expect(height('Alone')).toBe(50)
})

test('Tab selects in time order, and Alt+arrows move a one-off on each nudge', async () => {
  const later = timed('Review', '2026-12-16T14:00:00Z', '2026-12-16T15:00:00Z')
  const week = [standup(), later]
  // The core moves the Event: the answer and the next pull both show it.
  const sent = serve(week, {
    update_event: (args: Args) => {
      const { start, end } = args.fields as { start: string; end: string }
      week[0] = timed('Standup', `${start}:00Z`, `${end}:00Z`)
      return result([week[0]])
    },
  })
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
    { start: '2026-12-16T09:15', end: '2026-12-16T09:45' },
  ])

  await fireEvent.keyDown(window, { key: 'Escape' })
  expect(screen.queryByRole('article', { current: true })).toBeNull()
})

test('r does not open a selected Event, and Enter opens it with the Title selected', async () => {
  serve([standup()])
  render(WeekView, { zone: 'UTC' })
  await screen.findByRole('article', { name: /Standup/ })
  await fireEvent.keyDown(window, { key: 'Tab' })

  const status = document.querySelector('.status')!
  expect(status.textContent).toContain('edit')
  expect(status.textContent).not.toContain('rename')

  await fireEvent.keyDown(window, { key: 'r' })
  expect(screen.queryByRole('dialog')).toBeNull()

  await fireEvent.keyDown(window, { key: 'Enter' })
  const popover = await screen.findByRole('dialog', { name: 'Standup' })
  const title = within(popover).getByRole('textbox', { name: 'Title' }) as HTMLInputElement
  expect(document.activeElement).toBe(title)
  expect([title.selectionStart, title.selectionEnd]).toEqual([0, title.value.length])
})

test('a nudge draws at once, and quick presses accumulate on the card', async () => {
  let current = standup()
  const answers: (() => void)[] = []
  const sent = serve([], {
    get_calendar_range: () => ({ occurrences: [current] }),
    update_event: (args: Args) => {
      const { start, end } = args.fields as { start: string; end: string }
      const moved = timed('Standup', `${start}:00Z`, `${end}:00Z`)
      return new Promise<MutationResult>((resolve) => {
        answers.push(() => {
          current = moved
          resolve(result([moved]))
        })
      })
    },
  })
  render(WeekView, { zone: 'UTC' })
  await screen.findByRole('article', { name: /Standup/ })
  await fireEvent.keyDown(window, { key: 'Tab' })
  const label = () => screen.getByRole('article', { current: true }).getAttribute('aria-label')

  await fireEvent.keyDown(window, { key: 'ArrowDown', altKey: true })
  expect(label()).toBe('Standup, 09:15–09:30')
  expect(document.querySelector('.status')?.textContent).toContain('09:15–09:30')
  await fireEvent.keyDown(window, { key: 'ArrowDown', altKey: true })
  // The second press reads the drawn card, not the first answer.
  expect(label()).toBe('Standup, 09:30–09:45')
  expect(document.querySelector('.status')?.textContent).toContain('09:30–09:45')

  await waitFor(() => expect(answers).toHaveLength(1))
  answers[0]()
  // The first answer must not take the second press's preview away.
  await waitFor(() => expect(label()).toBe('Standup, 09:30–09:45'))
  await waitFor(() => expect(answers).toHaveLength(2))
  answers[1]()
  await waitFor(() => expect(label()).toBe('Standup, 09:30–09:45'))
  // A settled write clears its preview: a later core change shows through.
  current = timed('Standup', '2026-12-16T10:00:00Z', '2026-12-16T10:15:00Z')
  await core!.emit('calendarChanged', { calendarIds: [1] })
  await waitFor(() => expect(label()).toBe('Standup, 10:00–10:15'))
  expect(document.querySelector('.status')?.textContent).toContain('10:00–10:15')
  expect(screen.getAllByRole('article', { name: /Standup/ })).toHaveLength(1)
  expect(sent.filter(([cmd]) => cmd === 'update_event').map(([, args]) => args.fields)).toEqual([
    { start: '2026-12-16T09:15', end: '2026-12-16T09:30' },
    { start: '2026-12-16T09:30', end: '2026-12-16T09:45' },
  ])
})

test('Alt+Shift draws the resized end at once, and quick presses accumulate it', async () => {
  let current = standup()
  const answers: (() => void)[] = []
  const sent = serve([], {
    get_calendar_range: () => ({ occurrences: [current] }),
    update_event: (args: Args) => {
      const { start, end } = args.fields as { start: string; end: string }
      const resized = timed('Standup', `${start}:00Z`, `${end}:00Z`)
      return new Promise<MutationResult>((resolve) => {
        answers.push(() => {
          current = resized
          resolve(result([resized]))
        })
      })
    },
  })
  render(WeekView, { zone: 'UTC' })
  await screen.findByRole('article', { name: /Standup/ })
  await fireEvent.keyDown(window, { key: 'Tab' })
  const label = () => screen.getByRole('article', { current: true }).getAttribute('aria-label')

  await fireEvent.keyDown(window, { key: 'ArrowDown', altKey: true, shiftKey: true })
  expect(label()).toBe('Standup, 09:00–09:30')
  await fireEvent.keyDown(window, { key: 'ArrowDown', altKey: true, shiftKey: true })
  expect(label()).toBe('Standup, 09:00–09:45')

  await waitFor(() => expect(answers).toHaveLength(1))
  answers[0]()
  // The first answer must not take the second resize's preview away.
  await waitFor(() => expect(label()).toBe('Standup, 09:00–09:45'))
  await waitFor(() => expect(answers).toHaveLength(2))
  answers[1]()
  expect(sent.filter(([cmd]) => cmd === 'update_event').map(([, args]) => args.fields)).toEqual([
    { start: '2026-12-16T09:00', end: '2026-12-16T09:30' },
    { start: '2026-12-16T09:00', end: '2026-12-16T09:45' },
  ])
  // The settled resize preview clears too.
  current = timed('Standup', '2026-12-16T10:00:00Z', '2026-12-16T10:15:00Z')
  await core!.emit('calendarChanged', { calendarIds: [1] })
  await waitFor(() => expect(label()).toBe('Standup, 10:00–10:15'))
  expect(document.querySelector('.status')?.textContent).toContain('10:00–10:15')
})

test('a failed nudge takes its preview back and shows the error', async () => {
  const current = standup()
  serve([], {
    get_calendar_range: () => ({ occurrences: [current] }),
    update_event: () => {
      throw { kind: 'network', message: 'offline' }
    },
  })
  render(WeekView, { zone: 'UTC' })
  await screen.findByRole('article', { name: /Standup/ })
  await fireEvent.keyDown(window, { key: 'Tab' })
  const label = () => screen.getByRole('article', { current: true }).getAttribute('aria-label')

  await fireEvent.keyDown(window, { key: 'ArrowDown', altKey: true })
  expect(label()).toBe('Standup, 09:15–09:30')
  expect((await screen.findByRole('alert')).textContent).toContain('offline')
  await waitFor(() => expect(label()).toBe('Standup, 09:00–09:15'))
})

test('a slow pull from before a nudge does not put the old time back', async () => {
  let current = standup()
  let written = false
  let first = true
  let release: (() => void) | null = null
  serve([], {
    get_calendar_range: () => {
      if (!written && !first) {
        return new Promise((resolve) => {
          release = () => resolve({ occurrences: [standup()] })
        })
      }
      first = false
      return { occurrences: [current] }
    },
    update_event: (args: Args) => {
      const { start, end } = args.fields as { start: string; end: string }
      current = timed('Standup', `${start}:00Z`, `${end}:00Z`)
      written = true
      return result([current])
    },
  })
  render(WeekView, { zone: 'UTC' })
  await screen.findByRole('article', { name: /Standup/ })
  // A pull starts before the nudge (a sync, say) and answers slowly.
  await core!.emit('calendarChanged', { calendarIds: [1] })
  await waitFor(() => expect(release).not.toBeNull())
  await fireEvent.keyDown(window, { key: 'Tab' })
  await fireEvent.keyDown(window, { key: 'ArrowDown', altKey: true })
  const label = () => screen.getByRole('article', { current: true }).getAttribute('aria-label')
  await waitFor(() => expect(label()).toBe('Standup, 09:15–09:30'))

  release!()
  await new Promise((resolve) => setTimeout(resolve))
  expect(label()).toBe('Standup, 09:15–09:30')
})

test('a drag started after a nudge begins from the drawn position', async () => {
  let current = standup()
  const answers: (() => void)[] = []
  const sent = serve([], {
    get_calendar_range: () => ({ occurrences: [current] }),
    update_event: (args: Args) => {
      const { start, end } = args.fields as { start: string; end: string }
      const moved = timed('Standup', `${start}:00Z`, `${end}:00Z`)
      return new Promise<MutationResult>((resolve) => {
        answers.push(() => {
          current = moved
          resolve(result([moved]))
        })
      })
    },
  })
  render(WeekView, { zone: 'UTC' })
  await screen.findByRole('article', { name: /Standup/ })
  await fireEvent.keyDown(window, { key: 'Tab' })
  await fireEvent.keyDown(window, { key: 'ArrowDown', altKey: true })
  const card = screen.getByRole('article', { current: true })
  expect(card.getAttribute('aria-label')).toBe('Standup, 09:15–09:30')

  sizeGrid()
  // The card is drawn at 09:15: pressing it and dropping at 10:00
  // moves it there, not 15 minutes further from the core's 09:00. The press
  // is inside the box but outside both edge strips (#550).
  card.getBoundingClientRect = () => new DOMRect(0, 9.25 * HOUR - 10, 50, 25)
  await drag(card, point(2, 9.25), point(2, 10))
  await waitFor(() => expect(answers).toHaveLength(1))
  answers[0]()
  await waitFor(() => expect(answers).toHaveLength(2))
  answers[1]()
  expect(sent.filter(([cmd]) => cmd === 'update_event').map(([, args]) => args.fields)).toEqual([
    { start: '2026-12-16T09:15', end: '2026-12-16T09:30' },
    { start: '2026-12-16T10:00', end: '2026-12-16T10:15' },
  ])
})

test('cancelling a drag leaves a queued nudge preview in place', async () => {
  let current = standup()
  const answers: (() => void)[] = []
  serve([], {
    get_calendar_range: () => ({ occurrences: [current] }),
    update_event: (args: Args) => {
      const { start, end } = args.fields as { start: string; end: string }
      const moved = timed('Standup', `${start}:00Z`, `${end}:00Z`)
      return new Promise<MutationResult>((resolve) => {
        answers.push(() => {
          current = moved
          resolve(result([moved]))
        })
      })
    },
  })
  render(WeekView, { zone: 'UTC' })
  await screen.findByRole('article', { name: /Standup/ })
  await fireEvent.keyDown(window, { key: 'Tab' })
  await fireEvent.keyDown(window, { key: 'ArrowDown', altKey: true })
  const label = () => screen.getByRole('article', { current: true }).getAttribute('aria-label')
  expect(label()).toBe('Standup, 09:15–09:30')

  sizeGrid()
  const card = screen.getByRole('article', { current: true })
  // Pressed inside the box but outside both edge strips (#550).
  card.getBoundingClientRect = () => new DOMRect(0, 9.25 * HOUR - 10, 50, 25)
  const grid = document.querySelector('.grid')!
  await fireEvent.pointerDown(card, { ...point(2, 9.25), button: 0, pointerId: 1 })
  await fireEvent.pointerMove(grid, { ...point(2, 10), pointerId: 1 })
  expect(label()).toBe('Standup, 10:00–10:15')

  // The gesture is taken over: the drag preview goes, the nudge's stays.
  await fireEvent.pointerCancel(grid, { pointerId: 1 })
  expect(label()).toBe('Standup, 09:15–09:30')
  answers[0]()
  await waitFor(() => expect(label()).toBe('Standup, 09:15–09:30'))
})

test('a drag after a fall-back nudge keeps the length the card kept', async () => {
  vi.setSystemTime(new Date('2026-10-25T10:00:00Z'))
  // 02:30 summer time to 02:15 winter time, Berlin: 45 real minutes.
  let current = timed('Shift', '2026-10-25T00:30:00Z', '2026-10-25T01:15:00Z')
  const answers: (() => void)[] = []
  const sent = serve([], {
    get_calendar_range: () => ({ occurrences: [current] }),
    update_event: (args: Args) => {
      const { start, end } = args.fields as { start: string; end: string }
      const moved = timed('Shift', `${start}:00Z`, `${end}:00Z`)
      return new Promise<MutationResult>((resolve) => {
        answers.push(() => {
          current = moved
          resolve(result([moved]))
        })
      })
    },
  })
  render(WeekView, { zone: 'Europe/Berlin' })
  await screen.findByRole('article', { name: /Shift/ })
  await fireEvent.keyDown(window, { key: 'Tab' })
  await fireEvent.keyDown(window, { key: 'ArrowDown', altKey: true })
  const card = screen.getByRole('article', { current: true })
  expect(card.getAttribute('aria-label')).toBe('Shift, 02:45–03:30')

  sizeGrid()
  // Pressed inside the box but outside both edge strips (#550).
  card.getBoundingClientRect = () => new DOMRect(0, 2.75 * HOUR - 10, 50, 25)
  // Sunday 25th is the last shown day: drop the card at 04:00.
  await drag(card, point(6, 2.75), point(6, 4))
  answers[0]()
  await waitFor(() => expect(sent.filter(([cmd]) => cmd === 'update_event')).toHaveLength(2))
  expect(sent.filter(([cmd]) => cmd === 'update_event')[1][1].fields).toEqual({
    start: '2026-10-25T04:00',
    end: '2026-10-25T04:45',
  })
  answers[1]()
})

test('a queued nudge keeps the zone its wall times were computed in', async () => {
  let current = standup()
  const answers: (() => void)[] = []
  const sent = serve([], {
    get_calendar_range: () => ({ occurrences: [current] }),
    update_event: (args: Args) => {
      const { start, end } = args.fields as { start: string; end: string }
      const moved = timed('Standup', `${start}:00Z`, `${end}:00Z`)
      return new Promise<MutationResult>((resolve) => {
        answers.push(() => {
          current = moved
          resolve(result([moved]))
        })
      })
    },
  })
  const view = render(WeekView, { zone: 'Europe/Berlin' })
  await screen.findByRole('article', { name: /Standup/ })
  await fireEvent.keyDown(window, { key: 'Tab' })
  await fireEvent.keyDown(window, { key: 'ArrowDown', altKey: true })
  await fireEvent.keyDown(window, { key: 'ArrowDown', altKey: true })
  // The display zone changes while the second write waits.
  await view.rerender({ zone: 'UTC' })
  answers[0]()
  await waitFor(() => expect(sent.filter(([cmd]) => cmd === 'update_event')).toHaveLength(2))
  expect(
    sent.filter(([cmd]) => cmd === 'update_event').map(([, args]) => args.displayZone),
  ).toEqual(['Europe/Berlin', 'Europe/Berlin'])
  answers[1]()
})

test('a Series nudge stages on the card and asks its scope once, this one first', async () => {
  const weekly = timed('Weekly', '2026-12-16T09:00:00Z', '2026-12-16T10:00:00Z', {
    id: { calendarId: 1, uid: 'Weekly', recurrenceId: '20261216T090000Z' },
    isSeries: true,
  })
  let current = weekly
  const sent = serve([], { get_calendar_range: () => ({ occurrences: [current] }) })
  render(WeekView, { zone: 'UTC' })
  await screen.findByRole('article', { name: /Weekly/ })
  await fireEvent.keyDown(window, { key: 'Tab' })
  await fireEvent.keyDown(window, { key: 'ArrowDown', altKey: true })
  await fireEvent.keyDown(window, { key: 'ArrowDown', altKey: true })
  // Staged, not sent: the card shows the new time and nothing has moved yet.
  expect(sent).toEqual([])
  await fireEvent.keyDown(window, { key: 'Enter' })
  const scope = await screen.findByRole('listbox', { name: /Move: which/ })
  expect(within(scope).getByRole('option', { selected: true }).textContent).toContain('This one')
  // A reload while the question is open makes the Event free: the preview
  // keeps its dragged times but takes the live Busy/Free mark too.
  current = { ...weekly, transparency: 'free' }
  await core!.emit('calendarChanged', { calendarIds: [1] })
  await waitFor(() =>
    expect(screen.getByRole('article', { name: /Weekly, 09:30–10:30, Free/ })).toBeTruthy(),
  )
  expect(
    within(scope)
      .getAllByRole('option')
      .map((option) => option.textContent),
  ).toEqual(['This one1', 'This and following2', 'All3'])
  await fireEvent.keyDown(scope, { key: '1' })
  await fireEvent.keyDown(scope, { key: 'Enter' })
  await waitFor(() =>
    expect(sent).toEqual([
      [
        'update_event',
        {
          id: weekly.id,
          fields: { start: '2026-12-16T09:30', end: '2026-12-16T10:30' },
          scope: 'thisOne',
          displayZone: 'UTC',
        },
      ],
    ]),
  )
})

test('dragging a Series asks the scope at the card, and Esc takes it back', async () => {
  const weekly = timed('Weekly', '2026-12-16T09:00:00Z', '2026-12-16T10:00:00Z', {
    id: { calendarId: 1, uid: 'Weekly', recurrenceId: '20261216T090000Z' },
    isSeries: true,
  })
  const sent = serve([weekly])
  render(WeekView, { zone: 'UTC' })
  sizeGrid()
  const card = await screen.findByRole('article', { name: /Weekly/ })
  // A press in the middle moves the card; the edge strips resize it (#550).
  card.getBoundingClientRect = () => new DOMRect(0, 9 * HOUR, 50, HOUR)
  await drag(card, point(2, 9.5), point(2, 10.5))
  const scope = await screen.findByRole('listbox', { name: /Move: which/ })
  expect(within(scope).getByRole('option', { selected: true }).textContent).toContain('This one')
  // The card shows its staged times while the question is open.
  await waitFor(() =>
    expect(screen.getByRole('article', { name: /Weekly, 10:00–11:00/ })).toBeTruthy(),
  )
  await fireEvent.keyDown(scope, { key: 'Escape' })
  expect(screen.queryByRole('listbox')).toBeNull()
  await waitFor(() =>
    expect(screen.getByRole('article', { name: /Weekly, 09:00–10:00/ })).toBeTruthy(),
  )
  expect(sent).toEqual([])
})

test('a save on a Series asks the scope, this one preselected', async () => {
  const weekly = timed('Weekly', '2026-12-16T09:00:00Z', '2026-12-16T10:00:00Z', {
    id: { calendarId: 1, uid: 'Weekly', recurrenceId: '20261216T090000Z' },
    isSeries: true,
  })
  const sent = serve([weekly])
  render(WeekView, { zone: 'UTC' })
  await screen.findByRole('article', { name: /Weekly/ })
  await fireEvent.keyDown(window, { key: 'Tab' })
  await fireEvent.keyDown(window, { key: 'Enter' })
  const popover = await screen.findByRole('dialog', { name: 'Weekly' })
  const title = within(popover).getByRole('textbox', { name: 'Title' })
  await fireEvent.input(title, { target: { value: 'Weekly sync' } })
  await fireEvent.keyDown(title, { key: 'Enter' })
  const scope = await screen.findByRole('listbox', { name: /Save changes/ })
  expect(within(scope).getByRole('option', { selected: true }).textContent).toContain('This one')
  await fireEvent.keyDown(scope, { key: '3' })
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

test('choosing another Calendar in the popover moves the Event whole, without a scope question', async () => {
  const sent = serve([standup()])
  render(WeekView, { zone: 'UTC' })
  await screen.findByRole('article', { name: /Standup/ })
  const popover = await openFirst('Standup')
  await chooseCalendar(popover, 'Home')
  const title = within(popover).getByRole('textbox', { name: 'Title' })
  await fireEvent.keyDown(title, { key: 'Enter' })
  await waitFor(() =>
    expect(sent).toEqual([
      [
        'update_event',
        {
          id: standup().id,
          fields: { calendarId: 2 },
          scope: 'all',
          displayZone: 'UTC',
        },
      ],
    ]),
  )
})

test('the Calendar picker opens from the keyboard, moves, and picks without saving', async () => {
  const sent = serve([standup()])
  render(WeekView, { zone: 'UTC' })
  await screen.findByRole('article', { name: /Standup/ })
  const popover = await openFirst('Standup')
  const picker = within(popover).getByRole('combobox', { name: 'Calendar' })
  expect(picker.getAttribute('aria-expanded')).toBe('false')

  // Closed, the arrows change the Calendar directly, as a native select does.
  await fireEvent.keyDown(picker, { key: 'ArrowDown' })
  expect(picker.textContent).toContain('Home')
  await fireEvent.keyDown(picker, { key: 'ArrowUp' })
  expect(picker.textContent).toContain('Work')

  await fireEvent.keyDown(picker, { key: 'Enter' })
  expect(picker.getAttribute('aria-expanded')).toBe('true')
  const list = within(popover).getByRole('listbox', { name: 'Calendar' })
  const options = within(list).getAllByRole('option')
  expect(options.map((option) => option.textContent?.trim())).toEqual(['Work', 'Home'])
  expect(options.map((option) => option.getAttribute('aria-selected'))).toEqual(['true', 'false'])
  expect(picker.getAttribute('aria-activedescendant')).toBe(options[0].id)

  // Typing a name jumps to it; the value only changes on Enter.
  await fireEvent.keyDown(picker, { key: 'h' })
  expect(picker.getAttribute('aria-activedescendant')).toBe(options[1].id)
  await fireEvent.keyDown(picker, { key: 'Enter' })
  expect(picker.textContent).toContain('Home')
  expect(picker.getAttribute('aria-expanded')).toBe('false')
  expect(screen.queryByRole('listbox', { name: 'Calendar' })).toBeNull()
  expect(screen.getByRole('dialog', { name: 'Standup' })).toBe(popover)
  expect(sent).toEqual([])
})

test('Escape in an open Calendar list closes only the list', async () => {
  serve([standup()])
  render(WeekView, { zone: 'UTC' })
  await screen.findByRole('article', { name: /Standup/ })
  const popover = await openFirst('Standup')
  const picker = within(popover).getByRole('combobox', { name: 'Calendar' })
  await fireEvent.click(picker)
  expect(within(popover).getByRole('listbox', { name: 'Calendar' })).toBeTruthy()

  await fireEvent.keyDown(picker, { key: 'Escape' })
  await waitFor(() => expect(screen.queryByRole('listbox', { name: 'Calendar' })).toBeNull())
  expect(screen.getByRole('dialog', { name: 'Standup' })).toBe(popover)
  expect(picker.textContent).toContain('Work')
})

test('clicking outside an open Calendar list closes it without changing the choice', async () => {
  const sent = serve([standup()])
  render(WeekView, { zone: 'UTC' })
  await screen.findByRole('article', { name: /Standup/ })
  const popover = await openFirst('Standup')
  const picker = within(popover).getByRole('combobox', { name: 'Calendar' })
  await fireEvent.click(picker)
  expect(within(popover).getByRole('listbox', { name: 'Calendar' })).toBeTruthy()

  await fireEvent.pointerDown(within(popover).getByRole('textbox', { name: 'Location' }))
  await waitFor(() => expect(screen.queryByRole('listbox', { name: 'Calendar' })).toBeNull())
  expect(screen.getByRole('dialog', { name: 'Standup' })).toBe(popover)
  expect(picker.textContent).toContain('Work')
  expect(sent).toEqual([])
})

test('an existing Event offers only its own Account’s Calendars in the picker', async () => {
  const own = { gone: false, readOnly: false, disabled: false, hidden: false }
  serve([standup()], {
    list_calendars: () => [
      aCalendar({ id: 1, accountId: 1, name: 'Work', color: '#6e56cf', ...own }),
      aCalendar({ id: 2, accountId: 1, name: 'Home', color: '#0b8fd6', ...own }),
      aCalendar({ id: 3, accountId: 2, name: 'Other', color: '#12a37f', ...own }),
    ],
  })
  render(WeekView, { zone: 'UTC' })
  await screen.findByRole('article', { name: /Standup/ })
  const popover = await openFirst('Standup')
  const picker = within(popover).getByRole('combobox', { name: 'Calendar' })
  await fireEvent.click(picker)
  expect(
    within(within(popover).getByRole('listbox', { name: 'Calendar' }))
      .getAllByRole('option')
      .map((option) => option.textContent?.trim()),
  ).toEqual(['Work', 'Home'])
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
  await chooseCalendar(popover, 'Home')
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

test('a grid-created Event starts on the default Calendar, and the picker still lists every writable one', async () => {
  const sent = serve([], {
    list_calendars: () => [{ ...calendars[0] }, { ...calendars[1], isDefault: true }],
  })
  render(WeekView, { zone: 'UTC' })
  await screen.findByRole('button', { name: /W51/ })
  await drag(sizeGrid(), point(3, 13), point(3, 14.5))

  const popover = await screen.findByRole('dialog', { name: 'New Event' })
  const picker = within(popover).getByRole('combobox', { name: 'Calendar' })
  expect(picker.textContent).toContain('Home')
  await fireEvent.click(picker)
  expect(
    within(within(popover).getByRole('listbox', { name: 'Calendar' }))
      .getAllByRole('option')
      .map((option) => option.textContent?.trim()),
  ).toEqual(['Work', 'Home'])
  await fireEvent.keyDown(picker, { key: 'Escape' })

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

test('the palette preview and its created Event use the default, while #name still wins', async () => {
  const sent = serve([], {
    list_calendars: () => [{ ...calendars[0] }, { ...calendars[1], isDefault: true }],
  })
  render(WeekView, { zone: 'UTC' })
  await screen.findByRole('button', { name: /W51/ })
  await screen.findByText('Home')
  await fireEvent.keyDown(window, { key: 'n' })
  const input = screen.getByRole('combobox', { name: 'Command' })

  await fireEvent.input(input, { target: { value: 'Lunch with Ana fri 13-14' } })
  expect(screen.getByRole('option', { selected: true }).textContent).toContain(
    'Create “Lunch with Ana”, Fri 13:00–14:00 in Home',
  )
  await fireEvent.keyDown(input, { key: 'Enter' })
  await waitFor(() =>
    expect(sent).toEqual([
      [
        'create_event',
        expect.objectContaining({ event: expect.objectContaining({ calendarId: 2 }) }),
      ],
    ]),
  )

  // An explicit #name is the user overriding the default for this Event.
  sent.length = 0
  await fireEvent.keyDown(window, { key: 'n' })
  const again = screen.getByRole('combobox', { name: 'Command' })
  await fireEvent.input(again, { target: { value: 'Focus fri 13-14 #work' } })
  expect(screen.getByRole('option', { selected: true }).textContent).toContain(
    'Create “Focus”, Fri 13:00–14:00 in Work',
  )
  await fireEvent.keyDown(again, { key: 'Enter' })
  await waitFor(() =>
    expect(sent).toEqual([
      [
        'create_event',
        expect.objectContaining({ event: expect.objectContaining({ calendarId: 1 }) }),
      ],
    ]),
  )
})

test.each([
  { state: 'hidden', label: 'hidden' },
  { state: 'disabled', label: 'disabled' },
  { state: 'readOnly', label: 'read-only' },
  { state: 'gone', label: 'gone' },
] as const)(
  'a $label default Calendar falls back to the first shown writable one',
  async ({ state }) => {
    const extra = { [state]: true }
    serve([], {
      list_calendars: () => [{ ...calendars[0] }, { ...calendars[1], isDefault: true, ...extra }],
    })
    render(WeekView, { zone: 'UTC' })
    await screen.findByRole('button', { name: /W51/ })
    await drag(sizeGrid(), point(3, 13), point(3, 14.5))

    const popover = await screen.findByRole('dialog', { name: 'New Event' })
    expect(within(popover).getByRole('combobox', { name: 'Calendar' }).textContent).toContain(
      'Work',
    )
  },
)

test('a new Event sends its description, and Enter in the textarea does not save', async () => {
  const sent = serve([])
  render(WeekView, { zone: 'UTC' })
  await screen.findByRole('button', { name: /W51/ })
  const grid = sizeGrid()
  await drag(grid, point(3, 13), point(3, 14.5))

  const popover = await screen.findByRole('dialog', { name: 'New Event' })
  const title = within(popover).getByRole('textbox', { name: 'Title' })
  // A filled Title makes a save possible, so a save from the textarea
  // would show up as a mutation instead of being stopped by validation.
  await fireEvent.input(title, { target: { value: 'Focus' } })
  const description = within(popover).getByRole('textbox', { name: 'Description' })
  await fireEvent.input(description, { target: { value: 'Agenda\nline two' } })
  const notPrevented = await fireEvent.keyDown(description, { key: 'Enter' })
  expect(notPrevented).toBe(true)
  expect(sent).toEqual([])

  await fireEvent.keyDown(title, { key: 'Enter' })
  await waitFor(() =>
    expect(sent).toEqual([
      [
        'create_event',
        {
          event: {
            calendarId: 1,
            title: 'Focus',
            description: 'Agenda\nline two',
            start: '2026-12-17T13:00',
            end: '2026-12-17T14:30',
          },
          displayZone: 'UTC',
        },
      ],
    ]),
  )
})

test('editing prefills the description, and clearing it sends the removal', async () => {
  const sent = serve([standup()], {
    get_occurrence: () => aDetail(standup(), { description: 'Agenda' }),
  })
  render(WeekView, { zone: 'UTC' })
  await screen.findByRole('article', { name: /Standup/ })
  const popover = await openFirst('Standup')
  const description = within(popover).getByRole('textbox', {
    name: 'Description',
  }) as HTMLTextAreaElement
  await waitFor(() => expect(description.value).toBe('Agenda'))

  await fireEvent.input(description, { target: { value: '' } })
  await fireEvent.keyDown(within(popover).getByRole('textbox', { name: 'Title' }), {
    key: 'Enter',
  })
  await waitFor(() =>
    expect(sent).toEqual([
      [
        'update_event',
        { id: standup().id, fields: { description: '' }, scope: 'all', displayZone: 'UTC' },
      ],
    ]),
  )
})

test('an untrimmed description from the server does not become a phantom change', async () => {
  const sent = serve([standup()], {
    get_occurrence: () => aDetail(standup(), { description: ' Agenda ' }),
  })
  render(WeekView, { zone: 'UTC' })
  await screen.findByRole('article', { name: /Standup/ })
  const popover = await openFirst('Standup')
  const description = within(popover).getByRole('textbox', {
    name: 'Description',
  }) as HTMLTextAreaElement
  await waitFor(() => expect(description.value).toBe(' Agenda '))

  await fireEvent.keyDown(within(popover).getByRole('textbox', { name: 'Title' }), {
    key: 'Enter',
  })
  await waitFor(() => expect(screen.queryByRole('dialog')).toBeNull())
  expect(sent).toEqual([])
})

test('a read-only popover shows the description with its line breaks', async () => {
  const occurrence = { ...standup(), readOnly: true }
  serve([occurrence], {
    get_occurrence: () => aDetail(occurrence, { description: 'First line\nSecond line' }),
  })
  render(WeekView, { zone: 'UTC' })
  await screen.findByRole('article', { name: /Standup/ })
  const popover = await openFirst('Standup')
  await waitFor(() => expect(popover.textContent).toContain('First line\nSecond line'))
})

test('a created Event is drawn at once and settles from the core, and a stale pull leaves it (#221)', async () => {
  let releaseRange!: () => void
  const rangeGate = new Promise<void>((resolve) => (releaseRange = resolve))
  let releaseCreate!: () => void
  const createGate = new Promise<void>((resolve) => (releaseCreate = resolve))
  let reads = 0
  const created = timed('Focus', '2026-12-17T13:00:00Z', '2026-12-17T14:30:00Z', {
    pending: true,
  })
  serve([], {
    get_calendar_range: () => {
      reads++
      // The pull begun before the create answers stale; the one after it
      // answers from the core, which already holds the Event.
      if (reads === 1) return { occurrences: [] }
      // The month preload is a read of its own, not the stale pull.
      if (reads === 2) return { occurrences: [] }
      if (reads === 3) return rangeGate.then(() => ({ occurrences: [] }))
      return { occurrences: [created] }
    },
    create_event: () => createGate.then(() => ({ upserted: [created], removed: [] })),
  })
  render(WeekView, { zone: 'UTC' })
  await screen.findByRole('button', { name: /W51/ })

  const grid = sizeGrid()
  await drag(grid, point(3, 13), point(3, 14.5))
  const popover = await screen.findByRole('dialog', { name: 'New Event' })
  const title = within(popover).getByRole('textbox', { name: 'Title' })
  await fireEvent.input(title, { target: { value: 'Focus' } })
  // A pull that began before the create: its stale answer must not undo it.
  await core!.emit('calendarChanged', { calendarIds: [1] })
  await waitFor(() => expect(reads).toBe(3))
  await fireEvent.keyDown(title, { key: 'Enter' })

  // There already, before the core has answered: the preview stands in,
  // with the typed title, and is not doubled.
  expect(screen.getAllByRole('article', { name: /Focus/ })).toHaveLength(1)
  releaseCreate()

  const card = await screen.findByRole('article', { name: /Focus/ })
  // Locally applied, still a Pending change: shown as such without waiting.
  expect(card.getAttribute('title')).toBe('Not synced yet')
  expect(screen.getAllByRole('article', { name: /Focus/ })).toHaveLength(1)

  releaseRange()
  await new Promise((resolve) => setTimeout(resolve, 0))
  expect(screen.getAllByRole('article', { name: /Focus/ })).toHaveLength(1)
})

test('a completing create clears only its own preview (#241 review)', async () => {
  let releaseCreate!: () => void
  const createGate = new Promise<void>((resolve) => (releaseCreate = resolve))
  const created = timed('A', '2026-12-17T13:00:00Z', '2026-12-17T14:30:00Z', { pending: true })
  serve([], {
    create_event: () => createGate.then(() => result([created])),
  })
  render(WeekView, { zone: 'UTC' })
  await screen.findByRole('button', { name: /W51/ })

  const grid = sizeGrid()
  await drag(grid, point(3, 13), point(3, 14.5))
  const popover = await screen.findByRole('dialog', { name: 'New Event' })
  const title = within(popover).getByRole('textbox', { name: 'Title' })
  await fireEvent.input(title, { target: { value: 'A' } })
  await fireEvent.keyDown(title, { key: 'Enter' })

  // A's pending preview stands while a draft B is dragged out beside it.
  expect(screen.getByRole('article', { name: /A, 13:00–14:30/ })).toBeTruthy()
  await drag(grid, point(2, 15), point(2, 16))
  expect(screen.getByRole('article', { name: /New Event, 15:00–16:00/ })).toBeTruthy()
  expect(screen.getByRole('article', { name: /A, 13:00–14:30/ })).toBeTruthy()

  // A lands: its own preview is replaced by the real Event, and B's draft
  // is left where the pointer left it.
  releaseCreate()
  await waitFor(() => expect(screen.getByRole('article', { name: /A, 13:00–14:30/ })).toBeTruthy())
  expect(screen.getByRole('article', { name: /New Event, 15:00–16:00/ })).toBeTruthy()
})

test('a repeated-hour create keeps the passes it chose in its preview (#241 review)', async () => {
  vi.setSystemTime(new Date('2026-10-25T10:00:00Z'))
  let releaseCreate!: () => void
  const createGate = new Promise<void>((resolve) => (releaseCreate = resolve))
  // What the core will answer: 02:45 First to 02:15 Second — half an hour.
  const created = timed('Fold', '2026-10-25T00:45:00Z', '2026-10-25T01:15:00Z', { pending: true })
  serve([], {
    create_event: () => createGate.then(() => result([created])),
  })
  render(WeekView, { zone: 'Europe/Berlin' })
  await screen.findByRole('button', { name: /W43/ })
  const grid = sizeGrid()
  const column = columns(weekDays('2026-10-25'), '2026-10-25')[6]
  const x = ((column.left + column.width / 2) / 100) * WIDTH
  await drag(grid, { clientX: x, clientY: 2.5 * HOUR }, { clientX: x, clientY: 3.5 * HOUR })
  const popover = await screen.findByRole('dialog', { name: 'New Event' })
  const title = within(popover).getByRole('textbox', { name: 'Title' })
  await fireEvent.input(title, { target: { value: 'Fold' } })
  await setTime(popover, 'Start', '02:45')
  await setTime(popover, 'End', '02:15')
  await fireEvent.change(within(popover).getByLabelText('Start pass'), { target: { value: '0' } })
  await fireEvent.change(within(popover).getByLabelText('End pass'), { target: { value: '1' } })
  await fireEvent.keyDown(title, { key: 'Enter' })

  // The preview keeps the chosen instants: half an hour of real time with
  // reversed wall labels, not a span collapsed onto the first pass.
  const preview = screen.getByRole('article', { name: 'Fold, 02:45–02:15' })
  expect(preview.className).toContain('ghost')

  releaseCreate()
  await waitFor(() => expect(screen.getAllByRole('article', { name: /Fold/ })).toHaveLength(1))
})

test('an All-day Event created in the popover previews in the all-day row at once (#241 review)', async () => {
  let releaseCreate!: () => void
  const createGate = new Promise<void>((resolve) => (releaseCreate = resolve))
  const created = timed('Trip', '2026-12-17T00:00:00Z', '2026-12-18T00:00:00Z', {
    allDay: true,
    start: '2026-12-17',
    end: '2026-12-18',
    pending: true,
  })
  serve([], {
    create_event: () => createGate.then(() => result([created])),
  })
  render(WeekView, { zone: 'UTC' })
  await screen.findByRole('button', { name: /W51/ })

  const grid = sizeGrid()
  await drag(grid, point(3, 13), point(3, 14.5))
  const popover = await screen.findByRole('dialog', { name: 'New Event' })
  const title = within(popover).getByRole('textbox', { name: 'Title' })
  await fireEvent.input(title, { target: { value: 'Trip' } })
  await fireEvent.click(within(popover).getByRole('checkbox', { name: 'All day' }))
  await fireEvent.keyDown(within(popover).getByRole('checkbox', { name: 'All day' }), {
    key: 'Enter',
  })

  // The dashed preview stands in the all-day row before the core answers.
  const preview = screen.getByRole('article', { name: 'Trip, all day' })
  expect(preview.className).toContain('ghost')
  expect(preview.getAttribute('data-key')).toBe('-1/new/')

  releaseCreate()
  // The core's bar replaces the preview, never doubling it.
  await waitFor(() => {
    const bars = screen.getAllByRole('article', { name: 'Trip, all day' })
    expect(bars).toHaveLength(1)
    expect(bars[0].getAttribute('data-key')).toBe('1/Trip/')
  })
})

test('empty custom reminder does not select At start, but explicit zero does', async () => {
  serve([])
  render(WeekView, { zone: 'UTC' })
  await screen.findByRole('button', { name: /W51/ })
  const grid = sizeGrid()
  await drag(grid, point(3, 13), point(3, 14))
  const popover = await screen.findByRole('dialog', { name: 'New Event' })
  const atStart = within(popover).getByRole('button', { name: 'At start' })
  const add = within(popover).getByRole('button', { name: 'Add custom' })
  const input = within(popover).getByLabelText('Custom reminder minutes')

  await fireEvent.click(add)
  expect(atStart.getAttribute('aria-pressed')).toBe('false')
  await fireEvent.input(input, { target: { value: '0' } })
  await fireEvent.click(add)
  expect(atStart.getAttribute('aria-pressed')).toBe('true')
})

test('a custom reminder can be added, removed, and saved', async () => {
  const sent = serve([])
  render(WeekView, { zone: 'UTC' })
  await screen.findByRole('button', { name: /W51/ })
  const grid = sizeGrid()
  await drag(grid, point(3, 13), point(3, 14))
  const popover = await screen.findByRole('dialog', { name: 'New Event' })
  const input = within(popover).getByLabelText('Custom reminder minutes')
  await fireEvent.input(input, { target: { value: '75' } })
  await fireEvent.click(within(popover).getByRole('button', { name: 'Add custom' }))
  const custom = within(popover).getByRole('button', { name: '75 min' })
  expect(custom.getAttribute('aria-pressed')).toBe('true')
  await fireEvent.click(custom)
  expect(within(popover).queryByRole('button', { name: '75 min' })).toBeNull()
  await fireEvent.input(within(popover).getByRole('textbox', { name: 'Title' }), {
    target: { value: 'Focus' },
  })
  await fireEvent.click(within(popover).getByRole('button', { name: /^Create/ }))
  await waitFor(() => expect(sent[0][1].event).not.toHaveProperty('reminders'))
})

test('a new Event starts with its Calendar Default Reminder and follows the Calendar until touched', async () => {
  const sent = serve([], {
    list_calendars: () => [
      { ...calendars[0], defaultReminder: 15 },
      { ...calendars[1], defaultReminder: 30 },
    ],
  })
  render(WeekView, { zone: 'UTC' })
  await screen.findByRole('button', { name: /W51/ })
  await drag(sizeGrid(), point(3, 13), point(3, 14))
  const popover = await screen.findByRole('dialog', { name: 'New Event' })
  const reminders = within(popover).getByRole('group', { name: 'Reminders' })
  const chip = (name: string) => within(reminders).getByRole('button', { name })
  expect(chip('15 min').getAttribute('aria-pressed')).toBe('true')

  // Switching Calendar follows its default while the Reminders are untouched.
  await chooseCalendar(popover, 'Home')
  expect(chip('30 min').getAttribute('aria-pressed')).toBe('true')
  expect(chip('15 min').getAttribute('aria-pressed')).toBe('false')

  // Touching them ends the following: switching back seeds nothing.
  await fireEvent.click(chip('30 min'))
  await chooseCalendar(popover, 'Work')
  expect(within(reminders).queryByRole('button', { pressed: true })).toBeNull()

  // What is left chosen is what the created Event carries.
  await fireEvent.click(chip('15 min'))
  const title = within(popover).getByRole('textbox', { name: 'Title' })
  await fireEvent.input(title, { target: { value: 'Focus' } })
  await fireEvent.keyDown(title, { key: 'Enter' })
  await waitFor(() => expect(sent[0][1].event).toHaveProperty('reminders', [15]))
})

test('a Calendar Default Reminder reads from midnight on an All-day Event', async () => {
  const sent = serve([], {
    list_calendars: () => [{ ...calendars[0], defaultReminder: 900 }, { ...calendars[1] }],
  })
  render(WeekView, { zone: 'UTC' })
  await screen.findByRole('button', { name: /W51/ })
  await drag(sizeGrid(), point(3, 13), point(3, 14))
  const popover = await screen.findByRole('dialog', { name: 'New Event' })
  await fireEvent.click(within(popover).getByRole('checkbox', { name: 'All day' }))
  // The same minutes before midnight read as a day-and-clock time.
  expect(
    within(popover)
      .getByRole('button', { name: '1 day before, 09:00' })
      .getAttribute('aria-pressed'),
  ).toBe('true')
  const title = within(popover).getByRole('textbox', { name: 'Title' })
  await fireEvent.input(title, { target: { value: 'Trip' } })
  await fireEvent.keyDown(title, { key: 'Enter' })
  await waitFor(() => expect(sent[0][1].event).toMatchObject({ allDay: true, reminders: [900] }))
})

test('clearing a prefilled Default Reminder creates the Event with none', async () => {
  const sent = serve([], {
    list_calendars: () => [{ ...calendars[0], defaultReminder: 15 }, { ...calendars[1] }],
  })
  render(WeekView, { zone: 'UTC' })
  await screen.findByRole('button', { name: /W51/ })
  await drag(sizeGrid(), point(3, 13), point(3, 14))
  const popover = await screen.findByRole('dialog', { name: 'New Event' })
  await fireEvent.click(within(popover).getByRole('button', { name: '15 min' }))
  const title = within(popover).getByRole('textbox', { name: 'Title' })
  await fireEvent.input(title, { target: { value: 'Focus' } })
  await fireEvent.keyDown(title, { key: 'Enter' })
  await waitFor(() => expect(sent[0][1].event).not.toHaveProperty('reminders'))
})

test('an existing Event with no Reminders opens with none despite its Calendar default', async () => {
  const occurrence = standup()
  serve([occurrence], {
    list_calendars: () => [{ ...calendars[0], defaultReminder: 15 }, { ...calendars[1] }],
    get_occurrence: () => aDetail(occurrence, { reminders: [] }),
  })
  render(WeekView, { zone: 'UTC' })
  await screen.findByRole('article', { name: /Standup/ })
  const popover = await openFirst('Standup')
  const reminders = within(popover).getByRole('group', { name: 'Reminders' })
  expect(within(reminders).queryByRole('button', { pressed: true })).toBeNull()
})

test('a new Series carries the Calendar Default Reminder on its Primary', async () => {
  const sent = serve([], {
    list_calendars: () => [{ ...calendars[0], defaultReminder: 15 }, { ...calendars[1] }],
  })
  render(WeekView, { zone: 'UTC' })
  await screen.findByRole('button', { name: /W51/ })
  await drag(sizeGrid(), point(3, 13), point(3, 14))
  const popover = await screen.findByRole('dialog', { name: 'New Event' })
  await fireEvent.click(within(popover).getByRole('combobox', { name: 'Repeat' }))
  await fireEvent.click(within(popover).getByRole('option', { name: 'Weekly' }))
  const title = within(popover).getByRole('textbox', { name: 'Title' })
  await fireEvent.input(title, { target: { value: 'Weekly sync' } })
  await fireEvent.keyDown(title, { key: 'Enter' })
  await waitFor(() =>
    expect(sent[0][1].event).toMatchObject({
      reminders: [15],
      recurrence: { freq: 'weekly' },
    }),
  )
})

test('an invalid custom Reminder does not stop the default following the Calendar', async () => {
  serve([], {
    list_calendars: () => [
      { ...calendars[0], defaultReminder: 15 },
      { ...calendars[1], defaultReminder: 30 },
    ],
  })
  render(WeekView, { zone: 'UTC' })
  await screen.findByRole('button', { name: /W51/ })
  await drag(sizeGrid(), point(3, 13), point(3, 14))
  const popover = await screen.findByRole('dialog', { name: 'New Event' })
  const input = within(popover).getByLabelText('Custom reminder minutes')
  await fireEvent.input(input, { target: { value: '-5' } })
  await fireEvent.click(within(popover).getByRole('button', { name: 'Add custom' }))
  // The entry was refused, so it is no choice of the user's.
  expect(within(popover).getByRole('alert').textContent).toContain('whole number of minutes')
  expect(input.getAttribute('aria-invalid')).toBe('true')
  expect(within(popover).queryByRole('button', { name: '5 min after start' })).toBeNull()
  await chooseCalendar(popover, 'Home')
  expect(within(popover).getByRole('button', { name: '30 min' }).getAttribute('aria-pressed')).toBe(
    'true',
  )
  expect(within(popover).getByRole('button', { name: '15 min' }).getAttribute('aria-pressed')).toBe(
    'false',
  )
})

test('an invalid All-day custom time does not mark the Reminders as touched', async () => {
  serve([], {
    list_calendars: () => [
      { ...calendars[0], defaultReminder: 900 },
      { ...calendars[1], defaultReminder: 60 },
    ],
  })
  render(WeekView, { zone: 'UTC' })
  await screen.findByRole('button', { name: /W51/ })
  await drag(sizeGrid(), point(3, 13), point(3, 14))
  const popover = await screen.findByRole('dialog', { name: 'New Event' })
  await fireEvent.click(within(popover).getByRole('checkbox', { name: 'All day' }))
  // A day count without a clock time adds nothing.
  await fireEvent.input(within(popover).getByLabelText('Custom reminder time'), {
    target: { value: '' },
  })
  await fireEvent.input(within(popover).getByLabelText('Custom reminder days before'), {
    target: { value: '2' },
  })
  await fireEvent.click(within(popover).getByRole('button', { name: 'Add custom' }))
  await chooseCalendar(popover, 'Home')
  expect(
    within(popover)
      .getByRole('button', { name: '1 day before, 23:00' })
      .getAttribute('aria-pressed'),
  ).toBe('true')
})

test('re-adding the seeded Default Reminder does not mark the Reminders as touched', async () => {
  serve([], {
    list_calendars: () => [
      { ...calendars[0], defaultReminder: 15 },
      { ...calendars[1], defaultReminder: 30 },
    ],
  })
  render(WeekView, { zone: 'UTC' })
  await screen.findByRole('button', { name: /W51/ })
  await drag(sizeGrid(), point(3, 13), point(3, 14))
  const popover = await screen.findByRole('dialog', { name: 'New Event' })
  const input = within(popover).getByLabelText('Custom reminder minutes')
  await fireEvent.input(input, { target: { value: '15' } })
  await fireEvent.click(within(popover).getByRole('button', { name: 'Add custom' }))
  await chooseCalendar(popover, 'Home')
  expect(within(popover).getByRole('button', { name: '30 min' }).getAttribute('aria-pressed')).toBe(
    'true',
  )
})

test('a second new Event in the same popover starts fresh', async () => {
  serve([], {
    list_calendars: () => [{ ...calendars[0], defaultReminder: 15 }, { ...calendars[1] }],
  })
  render(WeekView, { zone: 'UTC' })
  await screen.findByRole('button', { name: /W51/ })
  const grid = sizeGrid()
  await drag(grid, point(3, 13), point(3, 14))
  let popover = await screen.findByRole('dialog', { name: 'New Event' })
  await fireEvent.input(within(popover).getByRole('textbox', { name: 'Title' }), {
    target: { value: 'First' },
  })
  await fireEvent.click(within(popover).getByRole('button', { name: '15 min' }))

  // Another slot opens another new Event in the same popover position.
  await drag(grid, point(4, 15), point(4, 16))
  popover = await screen.findByRole('dialog', { name: 'New Event' })
  expect((within(popover).getByRole('textbox', { name: 'Title' }) as HTMLInputElement).value).toBe(
    '',
  )
  expect(within(popover).getByRole('button', { name: '15 min' }).getAttribute('aria-pressed')).toBe(
    'true',
  )
})

test('quick create carries the Calendar Default Reminder', async () => {
  const sent = serve([], {
    list_calendars: () => [{ ...calendars[0], defaultReminder: 20 }, { ...calendars[1] }],
  })
  render(WeekView, { zone: 'UTC' })
  await screen.findByRole('button', { name: /W51/ })
  await screen.findByText('Work')
  await fireEvent.keyDown(window, { key: 'n' })
  const input = screen.getByRole('combobox', { name: 'Command' })
  await fireEvent.input(input, { target: { value: 'Lunch fri 13-14 #work' } })
  await fireEvent.keyDown(input, { key: 'Enter' })
  await waitFor(() => expect(sent[0][1].event).toMatchObject({ calendarId: 1, reminders: [20] }))
})

test('Enter adds a custom reminder without saving the Event', async () => {
  const sent = serve([])
  render(WeekView, { zone: 'UTC' })
  await screen.findByRole('button', { name: /W51/ })
  const grid = sizeGrid()
  await drag(grid, point(3, 13), point(3, 14))
  const popover = await screen.findByRole('dialog', { name: 'New Event' })
  const title = within(popover).getByRole('textbox', { name: 'Title' })
  await fireEvent.input(title, { target: { value: 'Focus' } })
  const input = within(popover).getByLabelText('Custom reminder minutes')
  await fireEvent.input(input, { target: { value: '7' } })
  await fireEvent.keyDown(input, { key: 'Enter' })
  expect(sent).toEqual([])
  expect(within(popover).getByRole('button', { name: '7 min' })).toBeTruthy()
  await fireEvent.keyDown(title, { key: 'Enter' })
  await waitFor(() => expect(sent[0][1].event).toHaveProperty('reminders', [7]))
})

test.each([false, true])(
  'an existing custom reminder is visible and removable (readOnly: %s)',
  async (readOnly) => {
    const occurrence = standup({ readOnly })
    const sent = serve([occurrence], {
      get_occurrence: () => aDetail(occurrence, { reminders: [15, 7] }),
    })
    render(WeekView, { zone: 'UTC' })
    await screen.findByRole('article', { name: /Standup/ })
    const popover = await openFirst('Standup')
    expect(within(popover).getByRole('group', { name: 'Reminders' })).toBeTruthy()
    const custom = await within(popover).findByRole('button', { name: '7 min' })
    expect(custom.getAttribute('aria-pressed')).toBe('true')
    await fireEvent.click(custom)
    expect(within(popover).queryByRole('button', { name: '7 min' })).toBeNull()
    expect(
      within(popover).getByRole('button', { name: '15 min' }).getAttribute('aria-pressed'),
    ).toBe('true')
    await fireEvent.click(
      within(popover).getByRole('button', { name: readOnly ? 'Save reminders' : /^Save/ }),
    )
    await waitFor(() =>
      expect(sent).toEqual([
        [
          'update_event',
          { id: occurrence.id, fields: { reminders: [15] }, scope: 'all', displayZone: 'UTC' },
        ],
      ]),
    )
  },
)

test('a custom reminder edit survives a late Event detail', async () => {
  const occurrence = standup()
  let releaseDetail!: (value: OccurrenceDetail) => void
  const detailGate = new Promise<OccurrenceDetail>((resolve) => (releaseDetail = resolve))
  serve([occurrence], { get_occurrence: () => detailGate })
  render(WeekView, { zone: 'UTC' })
  await screen.findByRole('article', { name: /Standup/ })
  const popover = await openFirst('Standup')
  await fireEvent.input(within(popover).getByLabelText('Custom reminder minutes'), {
    target: { value: '7' },
  })
  await fireEvent.click(within(popover).getByRole('button', { name: 'Add custom' }))
  releaseDetail(aDetail(occurrence, { location: 'Room 4', reminders: [15] }))
  await waitFor(() =>
    expect((within(popover).getByLabelText('Location') as HTMLInputElement).value).toBe('Room 4'),
  )
  expect(within(popover).getByRole('button', { name: '7 min' }).getAttribute('aria-pressed')).toBe(
    'true',
  )
})
test('a new all-day Event accepts an inclusive end date', async () => {
  const sent = serve([])
  render(WeekView, { zone: 'UTC' })
  await screen.findByRole('button', { name: /W51/ })
  const grid = sizeGrid()
  await drag(grid, point(3, 13), point(3, 14))
  const popover = await screen.findByRole('dialog', { name: 'New Event' })
  const title = within(popover).getByRole('textbox', { name: 'Title' })
  await fireEvent.input(title, { target: { value: 'Trip' } })
  await fireEvent.click(within(popover).getByRole('checkbox', { name: 'All day' }))
  await fireEvent.click(within(popover).getByRole('button', { name: '1 day before, 09:00' }))
  const end = within(popover).getByLabelText('End date') as HTMLInputElement
  expect(end.value).toBe('2026-12-17')
  await fireEvent.input(end, { target: { value: '2026-12-18' } })
  await fireEvent.keyDown(title, { key: 'Enter' })
  await waitFor(() =>
    expect(sent[0]).toEqual([
      'create_event',
      {
        event: {
          calendarId: 1,
          title: 'Trip',
          start: '2026-12-17',
          end: '2026-12-19',
          allDay: true,
          reminders: [900],
        },
        displayZone: 'UTC',
      },
    ]),
  )
})

test('an all-day Event offers Reminders by day and clock time', async () => {
  const sent = serve([])
  render(WeekView, { zone: 'UTC' })
  await screen.findByRole('button', { name: /W51/ })
  const grid = sizeGrid()
  await drag(grid, point(3, 13), point(3, 14))
  const popover = await screen.findByRole('dialog', { name: 'New Event' })
  const title = within(popover).getByRole('textbox', { name: 'Title' })
  await fireEvent.input(title, { target: { value: 'Trip' } })
  await fireEvent.click(within(popover).getByRole('button', { name: '15 min' }))
  await fireEvent.click(within(popover).getByRole('checkbox', { name: 'All day' }))
  const group = within(popover).getByRole('group', { name: 'Reminders' })
  expect(
    within(group)
      .getAllByRole('button')
      .map((button) => button.textContent?.trim()),
  ).toEqual(['On the day, 09:00', '1 day before, 09:00', '1 week before, 09:00', 'Add custom'])
  // A timed choice does not carry over to fire at 23:45 the night before.
  expect(within(group).queryByRole('button', { pressed: true })).toBeNull()
  await fireEvent.click(within(popover).getByRole('button', { name: 'On the day, 09:00' }))
  await fireEvent.input(within(popover).getByLabelText('Custom reminder days before'), {
    target: { value: '2' },
  })
  await fireEvent.input(within(popover).getByLabelText('Custom reminder time'), {
    target: { value: '18:00' },
  })
  await fireEvent.click(within(popover).getByRole('button', { name: 'Add custom' }))
  expect(
    within(popover)
      .getByRole('button', { name: '2 days before, 18:00' })
      .getAttribute('aria-pressed'),
  ).toBe('true')
  await fireEvent.keyDown(title, { key: 'Enter' })
  await waitFor(() => expect(sent[0][1].event).toHaveProperty('reminders', [1800, -540]))
})

test('switching to All day drops the refusal of a custom minutes field', async () => {
  serve([])
  render(WeekView, { zone: 'UTC' })
  await screen.findByRole('button', { name: /W51/ })
  await drag(sizeGrid(), point(3, 13), point(3, 14))
  const popover = await screen.findByRole('dialog', { name: 'New Event' })
  await fireEvent.click(within(popover).getByRole('button', { name: 'Add custom' }))
  expect(within(popover).getByRole('alert')).toBeTruthy()
  await fireEvent.click(within(popover).getByRole('checkbox', { name: 'All day' }))
  expect(within(popover).queryByRole('alert')).toBeNull()
})

test('a cleared custom minutes field adds no Reminder', async () => {
  serve([])
  render(WeekView, { zone: 'UTC' })
  await screen.findByRole('button', { name: /W51/ })
  await drag(sizeGrid(), point(3, 13), point(3, 14))
  const popover = await screen.findByRole('dialog', { name: 'New Event' })
  const input = within(popover).getByLabelText('Custom reminder minutes')
  await fireEvent.input(input, { target: { value: '20' } })
  await fireEvent.input(input, { target: { value: '' } })
  await fireEvent.click(within(popover).getByRole('button', { name: 'Add custom' }))
  expect(
    within(popover).getByRole('button', { name: 'At start' }).getAttribute('aria-pressed'),
  ).toBe('false')
})

test('a custom All-day Reminder defaults to 09:00, takes 0 days and a 24-hour time, once each', async () => {
  const sent = serve([])
  render(WeekView, { zone: 'UTC' })
  await screen.findByRole('button', { name: /W51/ })
  await drag(sizeGrid(), point(3, 13), point(3, 14))
  const popover = await screen.findByRole('dialog', { name: 'New Event' })
  const title = within(popover).getByRole('textbox', { name: 'Title' })
  await fireEvent.input(title, { target: { value: 'Trip' } })
  await fireEvent.click(within(popover).getByRole('checkbox', { name: 'All day' }))
  const days = within(popover).getByLabelText('Custom reminder days before') as HTMLInputElement
  const time = within(popover).getByLabelText('Custom reminder time') as HTMLInputElement
  const add = within(popover).getByRole('button', { name: 'Add custom' })
  expect(time.value).toBe('09:00')

  await fireEvent.input(days, { target: { value: '3' } })
  await fireEvent.keyDown(days, { key: 'Enter' })
  expect(within(popover).getByRole('button', { name: '3 days before, 09:00' })).toBeTruthy()
  expect(days.value).toBe('')

  await fireEvent.input(time, { target: { value: '12:00' } })
  // Incomplete or impossible input adds nothing, and says so.
  const offered = within(popover).getAllByRole('button').length
  for (const [count, at] of [
    ['', '12:00'],
    ['-1', '12:00'],
    ['1.5', '12:00'],
    ['1', '24:00'],
    ['1', '6 PM'],
  ]) {
    await fireEvent.input(days, { target: { value: count } })
    await fireEvent.input(time, { target: { value: at } })
    await fireEvent.click(add)
    expect(within(popover).getAllByRole('button')).toHaveLength(offered)
    expect(within(popover).getByRole('alert').textContent).toContain('24-hour time like 18:00')
    expect(time.getAttribute('aria-invalid')).toBe('true')
  }
  await fireEvent.input(time, { target: { value: '12:00' } })
  for (let again = 0; again < 2; again++) {
    await fireEvent.input(days, { target: { value: '0' } })
    await fireEvent.click(add)
    expect(days.value).toBe('')
  }
  expect(within(popover).getAllByRole('button', { name: 'On the day, 12:00' })).toHaveLength(1)
  expect(within(popover).queryByRole('alert')).toBeNull()
  expect(time.getAttribute('aria-invalid')).not.toBe('true')

  // Enter in the time field adds the Reminder too, and does not save.
  await fireEvent.input(days, { target: { value: '1' } })
  await fireEvent.input(time, { target: { value: '18:00' } })
  await fireEvent.keyDown(time, { key: 'Enter' })
  expect(within(popover).getByRole('button', { name: '1 day before, 18:00' })).toBeTruthy()
  expect(sent).toHaveLength(0)

  await fireEvent.keyDown(title, { key: 'Enter' })
  await waitFor(() => expect(sent[0][1].event).toHaveProperty('reminders', [3780, 360, -720]))
})

test("an existing all-day Event labels other apps' Reminders by when they fire", async () => {
  const occurrence = timed('Trip', '2026-12-15T00:00:00Z', '2026-12-17T00:00:00Z', {
    allDay: true,
    start: '2026-12-15',
    end: '2026-12-17',
  })
  serve([occurrence], {
    get_occurrence: () => aDetail(occurrence, { reminders: [15, -1980] }),
  })
  render(WeekView, { zone: 'UTC' })
  await fireEvent.click(await screen.findByRole('article', { name: 'Trip, all day' }))
  const popover = await screen.findByRole('dialog', { name: 'Trip' })
  expect(
    (await within(popover).findByRole('button', { name: '1 day before, 23:45' })).getAttribute(
      'aria-pressed',
    ),
  ).toBe('true')
  expect(
    within(popover)
      .getByRole('button', { name: '1 day after start, 09:00' })
      .getAttribute('aria-pressed'),
  ).toBe('true')
})

test('a timed Reminder after the start is labelled as such', async () => {
  const occurrence = standup()
  serve([occurrence], {
    get_occurrence: () => aDetail(occurrence, { reminders: [-10] }),
  })
  render(WeekView, { zone: 'UTC' })
  await screen.findByRole('article', { name: /Standup/ })
  const popover = await openFirst('Standup')
  expect(await within(popover).findByRole('button', { name: '10 min after start' })).toBeTruthy()
})

test.each([
  { name: 'same day', endColumn: 2, endHour: 23, expected: '2026-12-16', exclusive: '2026-12-17' },
  {
    name: 'at midnight',
    endColumn: 3,
    endHour: 0,
    expected: '2026-12-16',
    exclusive: '2026-12-17',
  },
  {
    name: 'after midnight',
    endColumn: 3,
    endHour: 1,
    expected: '2026-12-17',
    exclusive: '2026-12-18',
  },
  {
    name: 'multiple days later',
    endColumn: 4,
    endHour: 1,
    expected: '2026-12-18',
    exclusive: '2026-12-19',
  },
  {
    name: 'with an edited end time',
    endColumn: 2,
    endHour: 23,
    editEnd: '01:00',
    expected: '2026-12-17',
    exclusive: '2026-12-18',
  },
])(
  'an all-day draft includes its final occupied date $name',
  async ({ endColumn, endHour, editEnd, expected, exclusive }) => {
    const sent = serve([])
    render(WeekView, { zone: 'UTC' })
    await screen.findByRole('button', { name: /W51/ })
    const grid = sizeGrid()
    await drag(grid, point(2, 22), point(endColumn, endHour))
    const popover = await screen.findByRole('dialog', { name: 'New Event' })
    const title = within(popover).getByRole('textbox', { name: 'Title' })
    await fireEvent.input(title, { target: { value: 'Trip' } })
    if (editEnd) {
      await setTime(popover, 'End', editEnd)
    }
    await fireEvent.click(within(popover).getByRole('checkbox', { name: 'All day' }))
    expect((within(popover).getByLabelText('End date') as HTMLInputElement).value).toBe(expected)
    await fireEvent.keyDown(title, { key: 'Enter' })
    await waitFor(() => expect(sent).toHaveLength(1))
    expect(sent[0][1].event).toMatchObject({
      start: '2026-12-16',
      end: exclusive,
      allDay: true,
    })
  },
)

test('an existing all-day Event can change its inclusive end date', async () => {
  const occurrence = timed('Trip', '2026-12-15T00:00:00Z', '2026-12-17T00:00:00Z', {
    allDay: true,
    start: '2026-12-15',
    end: '2026-12-17',
  })
  const sent = serve([occurrence])
  render(WeekView, { zone: 'UTC' })
  await fireEvent.click(await screen.findByRole('article', { name: 'Trip, all day' }))
  const popover = await screen.findByRole('dialog', { name: 'Trip' })
  const end = within(popover).getByLabelText('End date') as HTMLInputElement
  expect(end.value).toBe('2026-12-16')
  await fireEvent.input(end, { target: { value: '2026-12-18' } })
  await fireEvent.keyDown(within(popover).getByRole('textbox', { name: 'Title' }), { key: 'Enter' })
  await waitFor(() =>
    expect(sent[0]).toEqual([
      'update_event',
      {
        id: occurrence.id,
        fields: { start: '2026-12-15', end: '2026-12-19' },
        scope: 'all',
        displayZone: 'UTC',
      },
    ]),
  )
})

test('an all-day Event a day longer shows from the core result before the range reload (#221)', async () => {
  let releaseRange!: () => void
  const rangeGate = new Promise<void>((resolve) => (releaseRange = resolve))
  const occurrence = timed('Trip', '2026-12-15T00:00:00Z', '2026-12-17T00:00:00Z', {
    allDay: true,
    start: '2026-12-15',
    end: '2026-12-17',
  })
  // The core's answer: the same Event, a day longer.
  const longer = { ...occurrence, end: '2026-12-19' }
  let reads = 0
  serve([occurrence], {
    get_calendar_range: () => {
      reads++
      // The reload the edit triggers is held back: what shows must come
      // from the mutation result alone.
      if (reads === 1) return { occurrences: [occurrence] }
      return rangeGate.then(() => ({ occurrences: [longer] }))
    },
    update_event: () => result([longer]),
  })
  render(WeekView, { zone: 'UTC' })
  await fireEvent.click(await screen.findByRole('article', { name: 'Trip, all day' }))
  const popover = await screen.findByRole('dialog', { name: 'Trip' })
  const end = within(popover).getByLabelText('End date') as HTMLInputElement
  await fireEvent.input(end, { target: { value: '2026-12-18' } })
  await fireEvent.keyDown(within(popover).getByRole('textbox', { name: 'Title' }), { key: 'Enter' })

  // Reopened while the reload is still pending: the bar already carries
  // the core's longer Event, not the stale range.
  await fireEvent.click(await screen.findByRole('article', { name: 'Trip, all day' }))
  const reopened = await screen.findByRole('dialog', { name: 'Trip' })
  expect(reopened.textContent).toContain('All day, Tue 15 Dec – Fri 18 Dec')

  releaseRange()
  await new Promise((resolve) => setTimeout(resolve, 0))
  expect(screen.getByRole('article', { name: 'Trip, all day' })).toBeTruthy()
})

test('an existing timed Event switches to all-day', async () => {
  const occurrence = standup()
  const sent = serve([occurrence])
  render(WeekView, { zone: 'UTC' })
  await screen.findByRole('article', { name: /Standup/ })
  const popover = await openFirst('Standup')
  await fireEvent.click(within(popover).getByRole('checkbox', { name: 'All day' }))
  await fireEvent.keyDown(within(popover).getByRole('textbox', { name: 'Title' }), { key: 'Enter' })
  await waitFor(() =>
    expect(sent[0]).toEqual([
      'update_event',
      {
        id: occurrence.id,
        fields: { start: '2026-12-16', end: '2026-12-17', allDay: true },
        scope: 'all',
        displayZone: 'UTC',
      },
    ]),
  )
})

test('an existing all-day Event switches to timed at 09:00–10:00', async () => {
  const occurrence = timed('Trip', '2026-12-15T00:00:00Z', '2026-12-17T00:00:00Z', {
    allDay: true,
    start: '2026-12-15',
    end: '2026-12-17',
  })
  const sent = serve([occurrence])
  render(WeekView, { zone: 'UTC' })
  await fireEvent.click(await screen.findByRole('article', { name: 'Trip, all day' }))
  const popover = await screen.findByRole('dialog', { name: 'Trip' })
  await fireEvent.click(within(popover).getByRole('checkbox', { name: 'All day' }))
  expect(within(popover).getByRole('button', { name: /^Start/ }).textContent).toContain('09:00')
  expect(within(popover).getByRole('button', { name: /^End/ }).textContent).toContain('10:00')
  await fireEvent.keyDown(within(popover).getByRole('textbox', { name: 'Title' }), { key: 'Enter' })
  await waitFor(() =>
    expect(sent[0]).toEqual([
      'update_event',
      {
        id: occurrence.id,
        fields: { start: '2026-12-15T09:00', end: '2026-12-15T10:00', allDay: false },
        scope: 'all',
        displayZone: 'UTC',
      },
    ]),
  )
})

test('a Series Occurrence offers no switch between timed and all-day', async () => {
  serve([
    standup({
      isSeries: true,
      id: { calendarId: 1, uid: 'Standup', recurrenceId: '20261216T090000Z' },
    }),
  ])
  render(WeekView, { zone: 'UTC' })
  await screen.findByRole('article', { name: /Standup/ })
  const popover = await openFirst('Standup')
  expect(within(popover).queryByRole('checkbox', { name: 'All day' })).toBeNull()
})

test('an all-day end date before the start is not saved with Enter', async () => {
  const occurrence = timed('Trip', '2026-12-15T00:00:00Z', '2026-12-17T00:00:00Z', {
    allDay: true,
    start: '2026-12-15',
    end: '2026-12-17',
  })
  const sent = serve([occurrence])
  render(WeekView, { zone: 'UTC' })
  await fireEvent.click(await screen.findByRole('article', { name: 'Trip, all day' }))
  const popover = await screen.findByRole('dialog', { name: 'Trip' })
  await fireEvent.input(within(popover).getByLabelText('End date'), {
    target: { value: '2026-12-14' },
  })
  await fireEvent.keyDown(within(popover).getByRole('textbox', { name: 'Title' }), { key: 'Enter' })
  expect(within(popover).getByRole('alert').textContent).toBe(
    'The end date must be on or after the start date',
  )
  expect(sent).toEqual([])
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

test("dragging a card's top edge resizes its start, keeping the end (#550)", async () => {
  const sent = serve([timed('Workshop', '2026-12-16T09:00:00Z', '2026-12-16T11:00:00Z')])
  render(WeekView, { zone: 'UTC' })
  const card = await screen.findByRole('article', { name: /Workshop/ })
  sizeGrid()
  card.getBoundingClientRect = () => new DOMRect(0, 9 * HOUR, 50, 2 * HOUR)
  // Grab the top strip and drop at 10:00: only the start moves.
  await drag(card, point(2, 9), point(2, 10))
  await waitFor(() => expect(sent).toHaveLength(1))
  expect(sent[0][1].fields).toEqual({ start: '2026-12-16T10:00', end: '2026-12-16T11:00' })
})

/** The ends a card shows a resize handle for, each painted without hover,
 * selection or focus, over the card's full width (#622). */
function shownHandles(card: Element) {
  return [...card.querySelectorAll('.grip')].map((strip) => {
    expect(strip.getAttribute('aria-hidden')).toBe('true')
    expect(getComputedStyle(strip)).toMatchObject({ left: '0px', right: '0px', height: '6px' })
    expect(getComputedStyle(strip).cursor).toBe('ns-resize')
    const bar = getComputedStyle(strip.querySelector('.bar')!)
    expect(bar.width).toBe('100%')
    expect(bar.height).toBe('50%')
    expect(bar.opacity || '1').toBe('1')
    expect(bar.display).not.toBe('none')
    expect(bar.visibility).not.toBe('hidden')
    return strip.classList.contains('start') ? 'start' : 'end'
  })
}

test('a movable Event shows both resize handles at rest, thicker once selected (#622)', async () => {
  serve([timed('Workshop', '2026-12-16T09:00:00Z', '2026-12-16T11:00:00Z')])
  render(WeekView, { zone: 'UTC' })
  const card = await screen.findByRole('article', { name: /Workshop/ })
  expect(shownHandles(card)).toEqual(['start', 'end'])

  await fireEvent.keyDown(window, { key: 'Tab' })
  expect(card.classList.contains('selected')).toBe(true)
  for (const bar of card.querySelectorAll('.bar')) expect(getComputedStyle(bar).height).toBe('67%')
})

test('a 15-minute Event keeps both handles, thin and on its very edges (#622)', async () => {
  serve([standup()])
  render(WeekView, { zone: 'UTC' })
  const card = await screen.findByRole('article', { name: /Standup/ })
  const bar = (end: string) => getComputedStyle(card.querySelector(`.grip.${end} .bar`)!)
  expect(bar('start')).toMatchObject({ top: '0px', height: 'min(2px, 67%)' })
  expect(bar('end')).toMatchObject({ bottom: '0px', height: 'min(2px, 67%)' })
})

test('an end that cannot be resized shows no handle (#622)', async () => {
  serve([
    timed('Fixed', '2026-12-16T09:00:00Z', '2026-12-16T11:00:00Z', { readOnly: true }),
    { ...standup(), title: 'Off', id: { ...standup().id, uid: 'off' }, allDay: true },
    timed('Trip', '2026-12-16T22:00:00Z', '2026-12-18T02:00:00Z'),
  ])
  render(WeekView, { zone: 'UTC' })
  expect(shownHandles(await screen.findByRole('article', { name: /Fixed/ }))).toEqual([])
  const pieces = screen.getAllByRole('article', { name: /Trip/ })
  // Each end's handle is on the piece that holds it.
  expect(pieces.map(shownHandles)).toEqual([['start'], [], ['end']])
  // The All-day strip has none.
  expect(document.querySelectorAll('.allday .grip')).toHaveLength(0)
})

test.each(
  (['start', 'end'] as const).flatMap((edge) => [
    { edge, where: 'left end', along: 0.02 },
    { edge, where: 'centre', along: 0.5 },
    { edge, where: 'right end', along: 0.98 },
  ]),
)("a card's whole $edge edge resizes: grabbed at its $where (#622)", async ({ edge, along }) => {
  const sent = serve([timed('Workshop', '2026-12-16T09:00:00Z', '2026-12-16T11:00:00Z')])
  render(WeekView, { zone: 'UTC' })
  const card = await screen.findByRole('article', { name: /Workshop/ })
  const grid = sizeGrid()
  const column = columns(weekDays('2026-12-16'), '2026-12-16')[2]
  const clientX = ((column.left + column.width * along) / 100) * WIDTH
  card.getBoundingClientRect = () => new DOMRect(0, 9 * HOUR, WIDTH, 2 * HOUR)
  const [from, to] = edge === 'start' ? [9, 10] : [11, 12]
  const strip = card.querySelector(`.grip.${edge}`)!
  await fireEvent.pointerDown(strip, { clientX, clientY: from * HOUR, button: 0, pointerId: 1 })
  await fireEvent.pointerMove(grid, { clientX, clientY: to * HOUR, pointerId: 1 })
  // The grabbed end stays marked while it is pulled, and only that one.
  const grabbed = () => [...document.querySelectorAll('.grip.grabbed')]
  await waitFor(() => expect(grabbed()).toHaveLength(1))
  expect(grabbed()[0].classList.contains(edge)).toBe(true)
  await fireEvent.pointerUp(grid, { clientX, clientY: to * HOUR, pointerId: 1 })
  await waitFor(() => expect(sent).toHaveLength(1))
  expect(sent[0][1].fields).toEqual(
    edge === 'start'
      ? { start: '2026-12-16T10:00', end: '2026-12-16T11:00' }
      : { start: '2026-12-16T09:00', end: '2026-12-16T12:00' },
  )
  expect(grabbed()).toHaveLength(0)
})

test('a continuation piece of a multi-day Event moves, never resizes the end it does not hold (#550 review)', async () => {
  const sent = serve([timed('Trip', '2026-12-16T22:00:00Z', '2026-12-17T02:00:00Z')])
  render(WeekView, { zone: 'UTC' })
  const pieces = await screen.findAllByRole('article', { name: /Trip/ })
  sizeGrid()
  // Thursday's piece runs 00:00–02:00: its top is a continuation, not the
  // Event's start, so a press there moves the whole Event.
  const second = pieces[1]
  second.getBoundingClientRect = () => new DOMRect(0, 0, 50, 2 * HOUR)
  await drag(second, point(3, 0), point(3, 1))
  await waitFor(() => expect(sent).toHaveLength(1))
  expect(sent[0][1].fields).toEqual({ start: '2026-12-16T23:00', end: '2026-12-17T03:00' })
})

test('a start drag on an Event shorter than a snap step never lengthens it (#550)', async () => {
  const sent = serve([timed('Standup', '2026-12-16T09:00:00Z', '2026-12-16T09:05:00Z')])
  render(WeekView, { zone: 'UTC' })
  const card = await screen.findByRole('article', { name: /Standup/ })
  sizeGrid()
  card.getBoundingClientRect = () => new DOMRect(0, 9 * HOUR, 50, 15)
  // Dragging the top strip down cannot push the start past the end.
  await drag(card, point(2, 9), point(2, 9.5))
  await new Promise((resolve) => setTimeout(resolve))
  expect(sent).toEqual([])
})

test('a drag leaves no text selection behind', async () => {
  const sent = serve([standup()])
  render(WeekView, { zone: 'UTC' })
  const card = await screen.findByRole('article', { name: /Standup/ })
  sizeGrid()
  card.getBoundingClientRect = () => new DOMRect(0, 9 * HOUR, 50, 15)
  // The grid is no text to select, and a selection from before the press
  // (or one the browser began with it) is not kept.
  const grid = document.querySelector('.grid')!
  expect(getComputedStyle(grid).userSelect).toBe('none')
  const range = document.createRange()
  range.selectNodeContents(card.querySelector('.t')!)
  const selection = window.getSelection()!
  selection.removeAllRanges()
  selection.addRange(range)
  await fireEvent.pointerDown(card, { ...point(2, 9.1), button: 0, pointerId: 1 })
  await fireEvent.pointerMove(grid, { ...point(2, 10), pointerId: 1 })
  await fireEvent.pointerUp(grid, { ...point(2, 10), pointerId: 1 })
  await waitFor(() => expect(sent).toHaveLength(1))
  expect(selection.rangeCount).toBe(0)
})

test('typing an Event in the palette previews it and Enter creates it', async () => {
  const sent = serve([])
  render(WeekView, { zone: 'UTC' })
  await screen.findByRole('button', { name: /W51/ })
  // The #home preview resolves against the loaded Calendars.
  await screen.findByText('Home')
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

test('an “Event:” prefix typed into the palette stays in the title', async () => {
  const sent = serve([])
  render(WeekView, { zone: 'UTC' })
  await screen.findByRole('button', { name: /W51/ })
  await screen.findByText('Home')
  await fireEvent.keyDown(window, { key: 'n' })
  const input = screen.getByRole('combobox', { name: 'Command' })
  await fireEvent.input(input, { target: { value: 'Event: Lunch fri 13-14 @Café Lotte #home' } })

  // The suggestion and the preview agree with the words as typed.
  expect(screen.getByRole('option', { selected: true }).textContent).toContain(
    'Create “Event: Lunch”, Fri 13:00–14:00 in Home',
  )
  expect(document.querySelector('.ev.ghost')?.getAttribute('aria-label')).toBe(
    'Event: Lunch, 13:00–14:00',
  )
  await fireEvent.keyDown(input, { key: 'Enter' })
  await waitFor(() =>
    expect(sent).toEqual([
      [
        'create_event',
        {
          event: {
            calendarId: 2,
            title: 'Event: Lunch',
            location: 'Café Lotte',
            start: '2026-12-18T13:00',
            end: '2026-12-18T14:00',
          },
          displayZone: 'UTC',
        },
      ],
    ]),
  )
})

test('the New Event command reopens the palette empty for a description', async () => {
  const sent = serve([])
  render(WeekView, { zone: 'UTC' })
  await screen.findByRole('button', { name: /W51/ })
  await screen.findByText('Home')
  await fireEvent.keyDown(window, { key: 'k', ctrlKey: true })
  const input = screen.getByRole('combobox', { name: 'Command' })
  await fireEvent.input(input, { target: { value: 'New Event' } })
  await fireEvent.keyDown(input, { key: 'Enter' })

  // The command keeps the palette open, emptied, for the description.
  const description = screen.getByRole('combobox', { name: 'Command' })
  expect((description as HTMLInputElement).value).toBe('')
  await fireEvent.input(description, { target: { value: 'Standup tomorrow 9-10' } })
  expect(screen.getByRole('option', { selected: true }).textContent).toContain(
    'Create “Standup”, Thu 09:00–10:00 in Work',
  )
  await fireEvent.keyDown(description, { key: 'Enter' })
  await waitFor(() => expect(sent).toHaveLength(1))
  expect(sent[0][0]).toBe('create_event')
  expect(sent[0][1]).toMatchObject({ event: { title: 'Standup' } })
})

test('a description without a title offers no Event', async () => {
  const sent = serve([])
  render(WeekView, { zone: 'UTC' })
  await screen.findByRole('button', { name: /W51/ })
  await fireEvent.keyDown(window, { key: 'n' })
  const input = screen.getByRole('combobox', { name: 'Command' })
  await fireEvent.input(input, { target: { value: 'fri 13-14' } })

  expect(screen.queryByRole('option')).toBeNull()
  expect(document.querySelector('.ev.ghost')).toBeNull()
  await fireEvent.keyDown(input, { key: 'Enter' })
  expect(sent).toEqual([])
})

test('an Invitation shows its details read-only, and keys do not move it', async () => {
  const invite = timed('Board', '2026-12-16T13:00:00Z', '2026-12-16T14:00:00Z', {
    isInvitation: true,
    readOnly: true,
  })
  const sent = serve([invite], {
    get_occurrence: () =>
      aDetail(invite, {
        organizer: { email: 'boss@example.com', name: 'Boss', isMe: false },
        attendees: [
          {
            email: 'me@example.com',
            name: null,
            role: 'required',
            partstat: 'needsAction',
            delivery: null,
            isMe: true,
          },
        ],
      }),
  })
  render(WeekView, { zone: 'UTC' })
  await screen.findByRole('article', { name: /Board/ })
  await fireEvent.keyDown(window, { key: 'Tab' })
  await fireEvent.keyDown(window, { key: 'ArrowDown', altKey: true })
  expect(sent).toEqual([])
  expect((await findToast()).textContent).toContain('Only a Reply')

  await fireEvent.keyDown(window, { key: 'Enter' })
  const popover = await screen.findByRole('dialog', { name: 'Board' })
  expect(within(popover).queryByRole('textbox')).toBeNull()
  await waitFor(() => expect(popover.textContent).toContain('Organized by Boss'))
  expect(popover.textContent).toContain('me@example.com (you)')
  expect(within(popover).getByRole('button', { name: 'Save reminders' })).toBeTruthy()
})

test('an Invitation in a writable Calendar offers Delete in its details, which deletes it whole', async () => {
  const invite = timed('Board', '2026-12-16T13:00:00Z', '2026-12-16T14:00:00Z', {
    isInvitation: true,
    isSeries: true,
    readOnly: true,
    id: { calendarId: 1, uid: 'Board', recurrenceId: '20261216T130000Z' },
  })
  let deleted = false
  const sent = serve([invite], {
    get_calendar_range: () => ({ occurrences: deleted ? [] : [invite] }),
    get_occurrence: () =>
      aDetail(invite, {
        organizer: { email: 'boss@example.com', name: 'Boss', isMe: false },
        attendees: [
          {
            email: 'me@example.com',
            name: null,
            role: 'required',
            partstat: 'needsAction',
            delivery: null,
            isMe: true,
          },
        ],
      }),
    delete_event: () => {
      deleted = true
      return { upserted: [], removed: [invite.id] }
    },
  })
  render(WeekView, { zone: 'UTC' })
  await screen.findByRole('article', { name: /Board/ })
  await fireEvent.keyDown(window, { key: 'Tab' })
  await fireEvent.keyDown(window, { key: 'Enter' })
  const popover = await screen.findByRole('dialog', { name: 'Board' })
  await waitFor(() => expect(popover.textContent).toContain('Organized by Boss'))
  expect(popover.textContent).toContain('Only a Reply can change it; Delete removes it.')

  await fireEvent.click(within(popover).getByRole('button', { name: 'Delete' }))
  await waitFor(() => expect(sent).toHaveLength(1))
  // The whole Series goes: no scope prompt, no Occurrence-only delete.
  expect(sent[0]).toEqual(['delete_event', { id: invite.id, scope: 'all', displayZone: 'UTC' }])
  // The core's removed identity stands: the card does not come back.
  await waitFor(() => expect(screen.queryByRole('article', { name: /Board/ })).toBeNull())
})

/** Opens the Invitation's details from the keyboard. */
async function openInvitation(title: string) {
  await screen.findByRole('article', { name: new RegExp(title) })
  await fireEvent.keyDown(window, { key: 'Tab' })
  await fireEvent.keyDown(window, { key: 'Enter' })
  return screen.findByRole('dialog', { name: title })
}

test('an Invitation that supports Replies answers from its details', async () => {
  const invite = timed('Board', '2026-12-16T13:00:00Z', '2026-12-16T14:00:00Z', {
    isInvitation: true,
    readOnly: true,
  })
  const sent = serve([invite], {
    get_occurrence: () =>
      aDetail(invite, {
        organizer: { email: 'boss@example.com', name: 'Boss', isMe: false },
        attendees: [
          {
            email: 'me@example.com',
            name: null,
            role: 'required',
            partstat: 'needsAction',
            delivery: null,
            isMe: true,
          },
        ],
        replySupported: true,
      }),
  })
  render(WeekView, { zone: 'UTC' })
  const popover = await openInvitation('Board')
  await waitFor(() => expect(within(popover).getByRole('button', { name: /Accept/ })).toBeTruthy())
  // A modified key is the browser's (Ctrl+A selects), never a Reply.
  await fireEvent.keyDown(popover.querySelector('.details')!, { key: 'a', ctrlKey: true })
  expect(sent).toEqual([])
  await fireEvent.click(within(popover).getByRole('button', { name: /Maybe/ }))
  await waitFor(() => expect(sent).toHaveLength(1))
  expect(sent[0]).toEqual([
    'reply_event',
    { id: invite.id, partstat: 'tentative', scope: 'all', displayZone: 'UTC' },
  ])
})

test('reply shortcuts match by letter, so Caps Lock still answers', async () => {
  const invite = timed('Board', '2026-12-16T13:00:00Z', '2026-12-16T14:00:00Z', {
    isInvitation: true,
    readOnly: true,
  })
  const sent = serve([invite], {
    get_occurrence: () =>
      aDetail(invite, {
        attendees: [
          {
            email: 'me@example.com',
            name: null,
            role: 'required',
            partstat: 'needsAction',
            delivery: null,
            isMe: true,
          },
        ],
        replySupported: true,
      }),
  })
  render(WeekView, { zone: 'UTC' })
  const popover = await openInvitation('Board')
  await waitFor(() => expect(within(popover).getByRole('button', { name: /Accept/ })).toBeTruthy())
  await fireEvent.keyDown(popover.querySelector('.details')!, { key: 'M' })
  await waitFor(() => expect(sent).toHaveLength(1))
  expect(sent[0][1]).toMatchObject({ partstat: 'tentative' })
})

test('a Series Invitation asks which Occurrences a Reply reaches', async () => {
  const invite = timed('Board', '2026-12-16T13:00:00Z', '2026-12-16T14:00:00Z', {
    isInvitation: true,
    isSeries: true,
    readOnly: true,
    id: { calendarId: 1, uid: 'Board', recurrenceId: '20261216T130000Z' },
  })
  const sent = serve([invite], {
    get_occurrence: () =>
      aDetail(invite, {
        organizer: { email: 'boss@example.com', name: 'Boss', isMe: false },
        attendees: [
          {
            email: 'me@example.com',
            name: null,
            role: 'required',
            partstat: 'needsAction',
            delivery: null,
            isMe: true,
          },
        ],
        replySupported: true,
      }),
  })
  render(WeekView, { zone: 'UTC' })
  const popover = await openInvitation('Board')
  await waitFor(() => expect(within(popover).getByRole('button', { name: /Accept/ })).toBeTruthy())
  await fireEvent.click(within(popover).getByRole('button', { name: /Accept/ }))
  const prompt = await screen.findByRole('listbox', { name: 'Reply to' })
  await fireEvent.click(within(prompt).getByRole('option', { name: /This one/ }))
  await waitFor(() => expect(sent).toHaveLength(1))
  expect(sent[0][1]).toMatchObject({ partstat: 'accepted', scope: 'thisOne' })
})

test('Reply controls are disabled when the server cannot deliver one', async () => {
  const invite = timed('Board', '2026-12-16T13:00:00Z', '2026-12-16T14:00:00Z', {
    isInvitation: true,
    readOnly: true,
  })
  const sent = serve([invite], {
    get_occurrence: () =>
      aDetail(invite, {
        attendees: [
          {
            email: 'me@example.com',
            name: null,
            role: 'required',
            partstat: 'accepted',
            delivery: null,
            isMe: true,
          },
        ],
        replySupported: false,
        replyState: 'failed',
      }),
  })
  render(WeekView, { zone: 'UTC' })
  const popover = await openInvitation('Board')
  await waitFor(() => expect(within(popover).getByRole('button', { name: /Accept/ })).toBeTruthy())
  expect(
    (within(popover).getByRole('button', { name: /Accept/ }) as HTMLButtonElement).disabled,
  ).toBe(true)
  // Retry is held to the same rule: no answer can be delivered here.
  expect(
    (within(popover).getByRole('button', { name: 'Retry' }) as HTMLButtonElement).disabled,
  ).toBe(true)
  expect(popover.textContent).toContain("can't deliver Replies")
  expect(sent).toEqual([])
})

test('a failed Reply offers Retry with the same answer', async () => {
  const invite = timed('Board', '2026-12-16T13:00:00Z', '2026-12-16T14:00:00Z', {
    isInvitation: true,
    readOnly: true,
  })
  const sent = serve([invite], {
    get_occurrence: () =>
      aDetail(invite, {
        // The displayed line still says no answer, but the failed intent can
        // be retried: Retry must not be gated on it.
        attendees: [
          {
            email: 'me@example.com',
            name: null,
            role: 'required',
            partstat: 'needsAction',
            delivery: null,
            isMe: true,
          },
        ],
        replySupported: true,
        replyState: 'failed',
      }),
  })
  render(WeekView, { zone: 'UTC' })
  const popover = await openInvitation('Board')
  await waitFor(() => expect(within(popover).getByRole('button', { name: 'Retry' })).toBeTruthy())
  await fireEvent.click(within(popover).getByRole('button', { name: 'Retry' }))
  await waitFor(() => expect(sent).toHaveLength(1))
  expect(sent[0]).toEqual(['retry_reply', { id: invite.id, displayZone: 'UTC' }])
})

test.each([
  { failedReply: 7, replySupported: true },
  // Discarding sends nothing, so it works where no answer can be delivered.
  { failedReply: 7, replySupported: false },
  // Only the server's copy reports the failure: nothing waits.
  { failedReply: null, replySupported: true },
])('a failed Reply is discarded only while it waits: %o', async (reply) => {
  const invite = timed('Board', '2026-12-16T13:00:00Z', '2026-12-16T14:00:00Z', {
    isInvitation: true,
    readOnly: true,
  })
  const sent = serve([invite], {
    get_occurrence: () =>
      aDetail(invite, {
        attendees: [
          {
            email: 'me@example.com',
            name: null,
            role: 'required',
            partstat: 'accepted',
            delivery: null,
            isMe: true,
          },
        ],
        replyState: 'failed',
        ...reply,
      }),
  })
  render(WeekView, { zone: 'UTC' })
  const popover = await openInvitation('Board')
  await waitFor(() => expect(within(popover).getByRole('button', { name: 'Retry' })).toBeTruthy())
  const discard = within(popover).queryByRole('button', { name: 'Discard my change' })
  if (reply.failedReply === null) {
    expect(discard).toBeNull()
    return
  }
  await fireEvent.click(discard!)
  await waitFor(() => expect(sent).toEqual([['discard_pending_change', { changeId: 7 }]]))
  await waitFor(() => expect(screen.queryByRole('dialog', { name: 'Board' })).toBeNull())
})

test('a Reply left undelivered when the Event is over offers no Retry', async () => {
  const invite = timed('Board', '2026-12-16T13:00:00Z', '2026-12-16T14:00:00Z', {
    isInvitation: true,
    readOnly: true,
  })
  serve([invite], {
    get_occurrence: () =>
      aDetail(invite, {
        attendees: [
          {
            email: 'me@example.com',
            name: null,
            role: 'required',
            partstat: 'accepted',
            delivery: null,
            isMe: true,
          },
        ],
        replySupported: true,
        replyState: 'undelivered',
      }),
  })
  render(WeekView, { zone: 'UTC' })
  const popover = await openInvitation('Board')
  expect(await within(popover).findByText('Reply not delivered, the Event is over')).toBeTruthy()
  expect(within(popover).queryByRole('button', { name: 'Retry' })).toBeNull()
})

test('Delete on a selected Invitation deletes the whole resource, gone at once', async () => {
  let releaseDelete!: () => void
  const deleteGate = new Promise<void>((resolve) => (releaseDelete = resolve))
  const invite = timed('Board', '2026-12-16T13:00:00Z', '2026-12-16T14:00:00Z', {
    isInvitation: true,
    isSeries: true,
    readOnly: true,
    id: { calendarId: 1, uid: 'Board', recurrenceId: '20261216T130000Z' },
  })
  const sent = serve([invite], { delete_event: () => deleteGate.then(() => result()) })
  render(WeekView, { zone: 'UTC' })
  await screen.findByRole('article', { name: /Board/ })
  await fireEvent.keyDown(window, { key: 'Tab' })
  await fireEvent.keyDown(window, { key: 'Delete' })
  await waitFor(() => expect(sent).toHaveLength(1))
  expect(sent[0]).toEqual(['delete_event', { id: invite.id, scope: 'all', displayZone: 'UTC' }])
  expect(screen.queryByRole('option', { name: /^This one/ })).toBeNull()
  // Gone at once, before the core answers.
  expect(screen.queryByRole('article', { name: /Board/ })).toBeNull()
  releaseDelete()
})

test('a Meeting someone else organizes without me stays read-only, and is deleted whole once confirmed', async () => {
  const hosted = timed('Hosted', '2026-12-16T13:00:00Z', '2026-12-16T14:00:00Z', {
    readOnly: true,
    isSeries: true,
    id: { calendarId: 1, uid: 'Hosted', recurrenceId: '20261216T130000Z' },
  })
  const sent = serve([hosted], {
    delete_event: () => result(),
    get_occurrence: () =>
      aDetail(hosted, { organizer: { email: 'boss@example.com', name: 'Boss', isMe: false } }),
  })
  render(WeekView, { zone: 'UTC' })
  await screen.findByRole('article', { name: /Hosted/ })
  await fireEvent.keyDown(window, { key: 'Tab' })
  await fireEvent.keyDown(window, { key: 'Enter' })
  const popover = await screen.findByRole('dialog', { name: 'Hosted' })
  await waitFor(() => expect(popover.textContent).toContain('Organized by Boss'))
  expect(popover.textContent).toContain('Only its organizer can change it; Delete removes it.')
  await fireEvent.click(within(popover).getByRole('button', { name: 'Delete' }))

  // Only the whole Meeting can go, and not without asking.
  const all = await screen.findByRole('option', { name: /^All/ })
  expect(screen.getByRole('listbox').textContent).toContain('The server may tell the others.')
  expect(all.getAttribute('aria-disabled')).not.toBe('true')
  for (const name of [/^This one/, /^This and following/]) {
    const option = screen.queryByRole('option', { name })
    expect(option?.getAttribute('aria-disabled') ?? 'true').toBe('true')
  }
  expect(sent).toEqual([])
  await fireEvent.click(all)
  await waitFor(() => expect(sent).toHaveLength(1))
  expect(sent[0]).toEqual(['delete_event', { id: hosted.id, scope: 'all', displayZone: 'UTC' }])
})

test('Delete on a one-off Meeting someone else organizes without me asks first', async () => {
  const hosted = timed('Hosted', '2026-12-16T13:00:00Z', '2026-12-16T14:00:00Z', {
    readOnly: true,
  })
  const sent = serve([hosted], { delete_event: () => result() })
  render(WeekView, { zone: 'UTC' })
  await screen.findByRole('article', { name: /Hosted/ })
  await fireEvent.keyDown(window, { key: 'Tab' })
  await fireEvent.keyDown(window, { key: 'Delete' })
  const all = await screen.findByRole('option', { name: /^All/ })
  expect(sent).toEqual([])
  await fireEvent.click(all)
  await waitFor(() => expect(sent).toHaveLength(1))
  expect(sent[0]).toEqual(['delete_event', { id: hosted.id, scope: 'all', displayZone: 'UTC' }])
})

test('a Series that becomes someone else’s while Delete asks is asked about again', async () => {
  const mine = timed('Planning', '2026-12-16T13:00:00Z', '2026-12-16T14:00:00Z', {
    isSeries: true,
    id: { calendarId: 1, uid: 'Planning', recurrenceId: '20261216T130000Z' },
  })
  const shown = [mine]
  const sent = serve(shown, { delete_event: () => result() })
  render(WeekView, { zone: 'UTC' })
  await screen.findByRole('article', { name: /Planning/ })
  await fireEvent.keyDown(window, { key: 'Tab' })
  await fireEvent.keyDown(window, { key: 'Delete' })
  await screen.findByRole('option', { name: /^All/ })
  expect(screen.getByRole('listbox').textContent).not.toContain('The server may tell the others.')

  // An Invitation too, which goes unasked when it was one from the start.
  shown[0] = { ...mine, title: 'Theirs now', readOnly: true, isInvitation: true }
  await core!.emit('calendarChanged', { calendarIds: [1] })
  await screen.findByRole('article', { name: /Theirs now/ })
  await fireEvent.click(screen.getByRole('option', { name: /^All/ }))
  await waitFor(() =>
    expect(screen.getByRole('listbox').textContent).toContain('The server may tell the others.'),
  )
  expect(sent).toEqual([])
  await fireEvent.click(screen.getByRole('option', { name: /^All/ }))
  await waitFor(() => expect(sent).toHaveLength(1))
  expect(sent[0]).toEqual(['delete_event', { id: mine.id, scope: 'all', displayZone: 'UTC' }])
})

test.each([
  ['an Event of my own', {}],
  ['a Read-only one', { readOnly: true, calendarReadOnly: true }],
])('Join and Copy on %s name the Occurrence and leave the link to the shell', async (_, extra) => {
  const online = { ...standup(), ...extra }
  const open = vi.spyOn(window, 'open').mockReturnValue(null)
  const sent = serve([online], {
    get_occurrence: () => aDetail(online, { meetingUrl: 'https://meet.example.org/standup' }),
    join_meeting: () => {
      throw { kind: 'internal', message: 'raw', diagnosticId: '4f2a' }
    },
    copy_meeting: () => null,
  })
  render(WeekView, { zone: 'UTC' })
  await screen.findByRole('article', { name: /Standup/ })
  await fireEvent.keyDown(window, { key: 'Tab' })
  await fireEvent.keyDown(window, { key: 'Enter' })
  const meeting = within(await screen.findByRole('group', { name: 'Meeting' }))
  await fireEvent.click(meeting.getByRole('button', { name: 'Copy' }))
  await screen.findByText('Copied the meeting link')
  await fireEvent.click(meeting.getByRole('button', { name: 'Join' }))
  await screen.findByText('Could not open the meeting. Something went wrong inside tca (ref 4f2a).')
  const args = { id: online.id, displayZone: 'UTC' }
  expect(sent).toEqual([
    ['copy_meeting', args],
    ['join_meeting', args],
  ])
  expect(open).not.toHaveBeenCalled()
  open.mockRestore()
})

test('a Meeting someone else organizes in a Read-only Calendar offers no Delete', async () => {
  const hosted = timed('Hosted', '2026-12-16T13:00:00Z', '2026-12-16T14:00:00Z', {
    readOnly: true,
    calendarReadOnly: true,
  })
  const sent = serve([hosted])
  render(WeekView, { zone: 'UTC' })
  await screen.findByRole('article', { name: /Hosted/ })
  await fireEvent.keyDown(window, { key: 'Tab' })
  await fireEvent.keyDown(window, { key: 'Delete' })
  expect((await findToast()).textContent).toContain('Its Calendar is read-only')
  expect(sent).toEqual([])
})

test.each([
  { name: 'read-only', calendarReadOnly: true, gone: false },
  { name: 'gone', calendarReadOnly: false, gone: true },
])('an Invitation in a $name Calendar offers no Delete', async (state) => {
  const invite = timed('Board', '2026-12-16T13:00:00Z', '2026-12-16T14:00:00Z', {
    isInvitation: true,
    readOnly: true,
    calendarReadOnly: state.calendarReadOnly,
  })
  const sent = serve([invite], {
    list_calendars: () => [
      aCalendar({
        id: 1,
        name: 'Work',
        gone: state.gone,
        readOnly: state.calendarReadOnly,
      }),
    ],
  })
  render(WeekView, { zone: 'UTC' })
  await screen.findByRole('article', { name: /Board/ })
  await fireEvent.keyDown(window, { key: 'Tab' })
  await fireEvent.keyDown(window, { key: 'Delete' })
  expect(sent).toEqual([])

  await fireEvent.keyDown(window, { key: 'Enter' })
  const popover = await screen.findByRole('dialog', { name: 'Board' })
  expect(within(popover).queryByRole('button', { name: 'Delete' })).toBeNull()
})

test('a gone Calendar Event says its Calendar is gone, not a Reply', async () => {
  const gone = timed('Standup', '2026-12-16T13:00:00Z', '2026-12-16T14:00:00Z', {
    readOnly: true,
  })
  serve([gone], {
    list_calendars: () => [
      aCalendar({ id: 1, accountId: 1, name: 'Work', gone: true, color: '#6e56cf' }),
    ],
  })
  render(WeekView, { zone: 'UTC' })
  await screen.findByRole('article', { name: /Standup/ })
  await fireEvent.keyDown(window, { key: 'Tab' })

  expect(await screen.findByText(/its Calendar is gone from the server/)).toBeTruthy()
  await fireEvent.keyDown(window, { key: 'Enter' })
  const popover = await screen.findByRole('dialog', { name: 'Standup' })
  expect(popover.textContent).toContain('Its Calendar is gone from the server')
  expect(popover.textContent).not.toContain('Only its organizer')
  expect(within(popover).queryByLabelText('Reminders')).toBeNull()
  expect(within(popover).queryByRole('button', { name: 'Save reminders' })).toBeNull()
})

test('a read-only Calendar Event says its Calendar is read-only, in the popover too', async () => {
  const locked = timed('Standup', '2026-12-16T13:00:00Z', '2026-12-16T14:00:00Z', {
    readOnly: true,
    calendarReadOnly: true,
  })
  serve([locked], {
    list_calendars: () => [
      aCalendar({
        id: 1,
        accountId: 1,
        name: 'Shared',
        gone: false,
        readOnly: true,
        color: '#12a37f',
      }),
    ],
  })
  render(WeekView, { zone: 'UTC' })
  await screen.findByRole('article', { name: /Standup/ })
  await fireEvent.keyDown(window, { key: 'Tab' })
  expect(await screen.findByText(/read-only: its Calendar is read-only/)).toBeTruthy()
  await fireEvent.keyDown(window, { key: 'ArrowDown', altKey: true })
  expect((await findToast()).textContent).toContain('Its Calendar is read-only')

  await fireEvent.keyDown(window, { key: 'Enter' })
  const popover = await screen.findByRole('dialog', { name: 'Standup' })
  expect(within(popover).queryByRole('textbox')).toBeNull()
  expect(popover.textContent).toContain('Its Calendar is read-only.')
  expect(popover.textContent).not.toContain('Reply')
  expect(within(popover).queryByLabelText('Reminders')).toBeNull()
  expect(within(popover).queryByRole('button', { name: 'Save reminders' })).toBeNull()
})

test('an open Event popover follows its Calendar turning read-only', async () => {
  const standup = timed('Standup', '2026-12-16T13:00:00Z', '2026-12-16T14:00:00Z')
  const week = [standup]
  serve(week)
  render(WeekView, { zone: 'UTC' })
  await screen.findByRole('article', { name: /Standup/ })
  await fireEvent.keyDown(window, { key: 'Tab' })
  await fireEvent.keyDown(window, { key: 'Enter' })
  const popover = await screen.findByRole('dialog', { name: 'Standup' })
  expect(within(popover).getByRole('textbox', { name: 'Title' })).toBeTruthy()

  week[0] = { ...standup, readOnly: true, calendarReadOnly: true }
  await core!.emit('calendarChanged', { calendarIds: [1] })
  await waitFor(() => expect(popover.textContent).toContain('Its Calendar is read-only.'))
  expect(within(popover).queryByRole('textbox')).toBeNull()
  expect(within(popover).queryByLabelText('Reminders')).toBeNull()
})

test('an open Event popover closes when its Calendar turns Disabled', async () => {
  const standup = timed('Standup', '2026-12-16T13:00:00Z', '2026-12-16T14:00:00Z')
  const week = [standup]
  serve(week)
  render(WeekView, { zone: 'UTC' })
  await screen.findByRole('article', { name: /Standup/ })
  await fireEvent.keyDown(window, { key: 'Tab' })
  await fireEvent.keyDown(window, { key: 'Enter' })
  await screen.findByRole('dialog', { name: 'Standup' })

  week[0] = { ...standup, readOnly: true, calendarReadOnly: true, calendarDisabled: true }
  await core!.emit('calendarChanged', { calendarIds: [1] })
  await waitFor(() => expect(screen.queryByRole('dialog', { name: 'Standup' })).toBeNull())
})

test('a detail landing after its Calendar turns Disabled does not reopen the popover', async () => {
  const standup = timed('Standup', '2026-12-16T13:00:00Z', '2026-12-16T14:00:00Z')
  const week = [standup]
  let releaseDetail!: (value: OccurrenceDetail) => void
  const detailGate = new Promise<OccurrenceDetail>((resolve) => (releaseDetail = resolve))
  serve(week, { get_occurrence: () => detailGate })
  render(WeekView, { zone: 'UTC' })
  await screen.findByRole('article', { name: /Standup/ })
  await fireEvent.keyDown(window, { key: 'Tab' })
  await fireEvent.keyDown(window, { key: 'Enter' })
  await screen.findByRole('dialog', { name: 'Standup' })

  week[0] = { ...standup, readOnly: true, calendarReadOnly: true, calendarDisabled: true }
  await core!.emit('calendarChanged', { calendarIds: [1] })
  await waitFor(() => expect(screen.queryByRole('dialog', { name: 'Standup' })).toBeNull())

  releaseDetail(aDetail(week[0]))
  await new Promise((resolve) => setTimeout(resolve, 50))
  expect(screen.queryByRole('dialog', { name: 'Standup' })).toBeNull()
})

test('a detail arriving after a reload keeps the popover read-only', async () => {
  const standup = timed('Standup', '2026-12-16T13:00:00Z', '2026-12-16T14:00:00Z')
  const week = [standup]
  let arrive: () => void = () => {}
  const arrived = new Promise<void>((resolve) => (arrive = resolve))
  serve(week, {
    get_occurrence: () => arrived.then(() => aDetail(standup, { location: 'Room 4' })),
  })
  render(WeekView, { zone: 'UTC' })
  await screen.findByRole('article', { name: /Standup/ })
  await fireEvent.keyDown(window, { key: 'Tab' })
  await fireEvent.keyDown(window, { key: 'Enter' })
  const popover = await screen.findByRole('dialog', { name: 'Standup' })

  week[0] = { ...standup, readOnly: true, calendarReadOnly: true }
  await core!.emit('calendarChanged', { calendarIds: [1] })
  await waitFor(() => expect(popover.textContent).toContain('Its Calendar is read-only.'))
  arrive()
  await waitFor(() => expect(popover.textContent).toContain('Room 4'))
  expect(popover.textContent).toContain('Its Calendar is read-only.')
  expect(within(popover).queryByRole('textbox')).toBeNull()
})

test('a new Event moves off a Calendar that turns read-only, and keeps its draft with none left', async () => {
  let listed = calendars.map((calendar) => ({ ...calendar, readOnly: false }))
  const sent = serve([], { list_calendars: () => listed })
  render(WeekView, { zone: 'UTC' })
  await screen.findByRole('button', { name: /W51/ })
  await drag(sizeGrid(), point(3, 13), point(3, 14.5))
  const popover = await screen.findByRole('dialog', { name: 'New Event' })
  const picker = within(popover).getByRole('combobox', { name: 'Calendar' })
  expect(picker.textContent).toContain('Work')
  const title = within(popover).getByRole('textbox', { name: 'Title' })
  await fireEvent.input(title, { target: { value: 'Focus' } })

  listed = listed.map((calendar) =>
    calendar.id === 1 ? { ...calendar, readOnly: true } : calendar,
  )
  await core!.emit('calendarChanged', { calendarIds: [1] })
  await waitFor(() => expect(picker.textContent).toContain('Home'))

  listed = listed.map((calendar) => ({ ...calendar, readOnly: true }))
  await core!.emit('calendarChanged', { calendarIds: [2] })
  await fireEvent.click(picker)
  await waitFor(() =>
    expect(
      within(within(popover).getByRole('listbox', { name: 'Calendar' })).queryAllByRole('option'),
    ).toHaveLength(0),
  )
  await fireEvent.keyDown(picker, { key: 'Escape' })
  await fireEvent.keyDown(title, { key: 'Enter' })
  expect((await within(popover).findByRole('alert')).textContent).toContain('No writable Calendar')
  expect(screen.getByRole('dialog', { name: 'New Event' })).toBe(popover)
  expect((title as HTMLInputElement).value).toBe('Focus')
  expect(sent).toEqual([])
})

test('Delete on a one-off deletes it without offering Undo', async () => {
  const sent = serve([standup()], { delete_event: () => result() })
  render(WeekView, { zone: 'UTC' })
  await screen.findByRole('article', { name: /Standup/ })
  await fireEvent.keyDown(window, { key: 'Tab' })
  await fireEvent.keyDown(window, { key: 'Delete' })
  await waitFor(() => expect(sent).toHaveLength(1))
  expect(sent[0]).toEqual(['delete_event', { id: standup().id, scope: 'all', displayZone: 'UTC' }])
  expect(within(await findToast()).queryByRole('button', { name: /Undo|Redo/ })).toBeNull()
})

test('a deleted Event leaves at once, and a stale range read does not resurrect it (#221)', async () => {
  let releaseRange!: () => void
  const rangeGate = new Promise<void>((resolve) => (releaseRange = resolve))
  let releaseDelete!: () => void
  const deleteGate = new Promise<void>((resolve) => (releaseDelete = resolve))
  let reads = 0
  const sent = serve([standup()], {
    get_calendar_range: () => {
      reads++
      // The pull begun before the delete answers stale; the one after it
      // answers from the core, which no longer holds the Event.
      if (reads === 1) return { occurrences: [standup()] }
      // The month preload is a read of its own, not the stale pull.
      if (reads === 2) return { occurrences: [standup()] }
      if (reads === 3) return rangeGate.then(() => ({ occurrences: [standup()] }))
      return { occurrences: [] }
    },
    delete_event: () => deleteGate.then(() => ({ upserted: [], removed: [standup().id] })),
  })
  render(WeekView, { zone: 'UTC' })
  await screen.findByRole('article', { name: /Standup/ })
  // A pull that began before the delete: its stale answer must not bring it back.
  await core!.emit('calendarChanged', { calendarIds: [1] })
  await waitFor(() => expect(reads).toBe(3))

  await fireEvent.keyDown(window, { key: 'Tab' })
  await fireEvent.keyDown(window, { key: 'Delete' })
  await waitFor(() => expect(sent.map(([cmd]) => cmd)).toContain('delete_event'))
  // Gone before the core has answered.
  expect(screen.queryByRole('article', { name: /Standup/ })).toBeNull()
  releaseDelete()
  await waitFor(() => expect(screen.queryByRole('article', { name: /Standup/ })).toBeNull())

  releaseRange()
  await new Promise((resolve) => setTimeout(resolve, 0))
  expect(screen.queryByRole('article', { name: /Standup/ })).toBeNull()
})

test('deleting a Series hides every shown Occurrence the scope covers, before the core answers (#241 review)', async () => {
  let releaseDelete!: () => void
  const deleteGate = new Promise<void>((resolve) => (releaseDelete = resolve))
  const monday = timed('Standup', '2026-12-14T09:00:00Z', '2026-12-14T09:15:00Z', {
    isSeries: true,
    id: { calendarId: 1, uid: 'series', recurrenceId: '20261214' },
  })
  const tuesday = timed('Standup', '2026-12-15T09:00:00Z', '2026-12-15T09:15:00Z', {
    isSeries: true,
    isFirst: false,
    id: { calendarId: 1, uid: 'series', recurrenceId: '20261215' },
  })
  serve([monday, tuesday], {
    delete_event: () => deleteGate.then(() => ({ upserted: [], removed: [monday.id, tuesday.id] })),
  })
  render(WeekView, { zone: 'UTC' })
  await screen.findAllByRole('article', { name: /Standup/ })

  // The Tuesday Occurrence: the prompt offers every scope for it.
  await fireEvent.keyDown(window, { key: 'Tab' })
  await fireEvent.keyDown(window, { key: 'Tab' })
  await fireEvent.keyDown(window, { key: 'Delete' })
  await fireEvent.click(await screen.findByRole('option', { name: /^All/ }))

  // Both Occurrences leave at once, not just the selected one.
  expect(screen.queryByRole('article', { name: /Standup/ })).toBeNull()

  releaseDelete()
  await waitFor(() => expect(screen.queryByRole('article', { name: /Standup/ })).toBeNull())
})

test('“this and following” hides by recurrence identity, not moved starts (#241 review)', async () => {
  let releaseDelete!: () => void
  const deleteGate = new Promise<void>((resolve) => (releaseDelete = resolve))
  const series = (recurrenceId: string, startUtc: string, endUtc: string) =>
    timed('Standup', startUtc, endUtc, {
      isSeries: true,
      isFirst: false,
      id: { calendarId: 1, uid: 'series', recurrenceId },
    })
  // Tuesday, the cut; a Wednesday override moved before it; a Monday
  // override moved after it. The core truncates by recurrence identity.
  const tuesday = series('20261215', '2026-12-15T09:00:00Z', '2026-12-15T09:15:00Z')
  const movedEarlier = series('20261216', '2026-12-14T07:00:00Z', '2026-12-14T07:15:00Z')
  const movedLater = series('20261214', '2026-12-18T10:00:00Z', '2026-12-18T10:15:00Z')
  serve([tuesday, movedEarlier, movedLater], {
    delete_event: () =>
      deleteGate.then(() => ({ upserted: [], removed: [tuesday.id, movedEarlier.id] })),
  })
  render(WeekView, { zone: 'UTC' })
  await screen.findAllByRole('article', { name: /Standup/ })

  // Delete from Tuesday, this and following.
  await fireEvent.keyDown(window, { key: 'Tab' })
  await fireEvent.keyDown(window, { key: 'Delete' })
  await fireEvent.click(await screen.findByRole('option', { name: /^This and following/ }))

  // The Tuesday cut and the moved-before Wednesday override hide; the
  // moved-after Monday override stays, wherever its move took it.
  const visible = await screen.findAllByRole('article', { name: /Standup/ })
  expect(visible).toHaveLength(1)
  expect(visible[0].getAttribute('aria-label')).toContain('10:00–10:15')

  releaseDelete()
  await waitFor(() => expect(screen.getAllByRole('article', { name: /Standup/ })).toHaveLength(1))
})

test('a failed Event deletion brings it back from the core (#221)', async () => {
  let refuse!: () => void
  serve([standup()], {
    delete_event: () =>
      new Promise((_, reject) => {
        refuse = () => reject({ kind: 'internal', message: 'the store refused' })
      }),
  })
  render(WeekView, { zone: 'UTC' })
  await screen.findByRole('article', { name: /Standup/ })
  await fireEvent.keyDown(window, { key: 'Tab' })
  await fireEvent.keyDown(window, { key: 'Delete' })

  // Hidden while the core works, restored with the error when it refuses.
  await waitFor(() => expect(screen.queryByRole('article', { name: /Standup/ })).toBeNull())
  refuse()
  expect((await findToast()).textContent).toContain('the store refused')
  expect(await screen.findByRole('article', { name: /Standup/ })).toBeTruthy()
})

/** Clicks a card: a press and release on the sized grid without travel. */
async function click(card: Element, at: { clientX: number; clientY: number }) {
  const grid = document.querySelector('.grid')!
  await fireEvent.pointerDown(card, { ...at, button: 0, pointerId: 1 })
  await fireEvent.pointerUp(grid, { ...at, pointerId: 1 })
}

test('an older popover failing to load does not close a newer one', async () => {
  let failOld: (err: unknown) => void = () => {}
  const dentist = timed('Dentist', '2026-12-16T15:00:00Z', '2026-12-16T16:00:00Z')
  serve([standup(), dentist], {
    get_occurrence: (args: Args) =>
      (args.id as { uid: string }).uid === 'Standup'
        ? new Promise((_, reject) => (failOld = reject))
        : undefined,
  })
  render(WeekView, { zone: 'UTC' })
  await screen.findByRole('article', { name: /Standup/ })
  await fireEvent.keyDown(window, { key: 'Tab' })
  await fireEvent.keyDown(window, { key: 'Enter' })
  await fireEvent.keyDown(
    within(await screen.findByRole('dialog', { name: 'Standup' })).getByRole('textbox', {
      name: 'Title',
    }),
    { key: 'Escape' },
  )
  await fireEvent.keyDown(window, { key: 'Tab' })
  await fireEvent.keyDown(window, { key: 'Enter' })
  await screen.findByRole('dialog', { name: 'Dentist' })
  failOld({ kind: 'network', message: 'offline' })
  await new Promise((resolve) => setTimeout(resolve))
  expect(screen.getByRole('dialog', { name: 'Dentist' })).toBeTruthy()
})

test('without a Calendar, creating on the grid says to add an Account', async () => {
  const sent = serve([], { list_calendars: () => [] })
  render(WeekView, { zone: 'UTC' })
  await screen.findByRole('button', { name: /W51/ })
  const grid = sizeGrid()
  await drag(grid, point(3, 13), point(3, 14))
  const toast = await findToast()
  expect(toast.getAttribute('role')).toBe('status')
  expect(toast.textContent).toContain('Add an Account first')
  expect(within(toast).queryByText('Error')).toBeNull()
  expect(screen.queryByRole('dialog')).toBeNull()
  expect(screen.queryByRole('article', { name: /New Event/ })).toBeNull()
  expect(sent).toEqual([])
})

test('creating on the grid with every Calendar gone says no writable Calendar is available', async () => {
  const sent = serve([], {
    list_calendars: () => [
      aCalendar({ id: 1, accountId: 1, name: 'Work', gone: true, color: '#6e56cf' }),
    ],
  })
  render(WeekView, { zone: 'UTC' })
  await screen.findByRole('button', { name: /W51/ })
  const grid = sizeGrid()
  await drag(grid, point(3, 13), point(3, 14))
  expect((await findToast()).textContent).toContain('No writable Calendar is available')
  expect(screen.queryByRole('dialog')).toBeNull()
  expect(screen.queryByRole('article', { name: /New Event/ })).toBeNull()
  expect(sent).toEqual([])
})

test('a cancelled drag on empty grid leaves no new Event behind', async () => {
  serve([])
  render(WeekView, { zone: 'UTC' })
  await screen.findByRole('button', { name: /W51/ })
  const grid = sizeGrid()
  await fireEvent.pointerDown(grid, { ...point(3, 13), button: 0, pointerId: 1 })
  await fireEvent.pointerMove(grid, { ...point(3, 14), pointerId: 1 })
  expect(await screen.findByRole('article', { name: /New Event/ })).toBeTruthy()
  await fireEvent.pointerCancel(grid, { pointerId: 1 })
  expect(screen.queryByRole('article', { name: /New Event/ })).toBeNull()
})

test('dragging the later day of an overnight card moves it by what the pointer moved', async () => {
  const sent = serve([timed('Late', '2026-12-15T22:00:00Z', '2026-12-16T02:00:00Z')])
  render(WeekView, { zone: 'UTC' })
  const pieces = await screen.findAllByRole('article', { name: /Late/ })
  sizeGrid()
  // Wednesday's piece, 00:00–02:00.
  pieces[1].getBoundingClientRect = () => new DOMRect(0, 0, 50, 2 * HOUR)
  await drag(pieces[1], point(2, 1), point(2, 2))
  await waitFor(() => expect(sent).toHaveLength(1))
  expect(sent[0][1].fields).toEqual({ start: '2026-12-15T23:00', end: '2026-12-16T03:00' })
})

test('renaming an Event that ends in the repeated fall-back hour leaves its times', async () => {
  vi.setSystemTime(new Date('2026-10-25T10:00:00Z'))
  // 02:30 summer time to 02:15 winter time, Berlin: 45 minutes.
  const overnight = timed('Shift', '2026-10-25T00:30:00Z', '2026-10-25T01:15:00Z')
  const sent = serve([overnight])
  render(WeekView, { zone: 'Europe/Berlin' })
  await screen.findByRole('article', { name: /Shift/ })
  await fireEvent.keyDown(window, { key: 'Tab' })
  await fireEvent.keyDown(window, { key: 'Enter' })
  const popover = await screen.findByRole('dialog', { name: 'Shift' })
  const title = within(popover).getByRole('textbox', { name: 'Title' })
  await fireEvent.input(title, { target: { value: 'Night shift' } })
  await fireEvent.keyDown(title, { key: 'Enter' })
  await waitFor(() => expect(sent).toHaveLength(1))
  expect(sent[0][1].fields).toEqual({ title: 'Night shift' })
})

test('an Event with off-grid times survives an unrelated edit', async () => {
  // 09:07–09:22: not on the quarter-hour grid.
  const odd = timed('Standup', '2026-12-16T09:07:00Z', '2026-12-16T09:22:00Z')
  const sent = serve([odd])
  render(WeekView, { zone: 'UTC' })
  await screen.findByRole('article', { name: /Standup/ })
  const popover = await openFirst('Standup')
  const title = within(popover).getByRole('textbox', { name: 'Title' })
  await fireEvent.input(title, { target: { value: 'Daily' } })
  await fireEvent.keyDown(title, { key: 'Enter' })
  await waitFor(() => expect(sent).toHaveLength(1))
  // The off-grid times were not rewritten by an unrelated edit.
  expect(sent[0][1].fields).toEqual({ title: 'Daily' })
})

test('picking an Event’s times from the quarter-hour fields saves them', async () => {
  const sent = serve([standup()])
  render(WeekView, { zone: 'UTC' })
  await screen.findByRole('article', { name: /Standup/ })
  const popover = await openFirst('Standup')

  await setTime(popover, 'End', '09:45')
  await setTime(popover, 'Start', '09:30')
  await fireEvent.keyDown(within(popover).getByRole('textbox', { name: 'Title' }), { key: 'Enter' })
  await waitFor(() => expect(sent).toHaveLength(1))
  expect(sent[0][1].fields).toEqual({ start: '2026-12-16T09:30', end: '2026-12-16T09:45' })
})

test('a new Event takes its times from the quarter-hour fields', async () => {
  const sent = serve([])
  render(WeekView, { zone: 'UTC' })
  await screen.findByRole('button', { name: /W51/ })
  await drag(sizeGrid(), point(3, 13), point(3, 14.5))
  const popover = await screen.findByRole('dialog', { name: 'New Event' })
  const title = within(popover).getByRole('textbox', { name: 'Title' })
  await fireEvent.input(title, { target: { value: 'Focus' } })

  await setTime(popover, 'Start', '13:15')
  await fireEvent.keyDown(title, { key: 'Enter' })
  await waitFor(() => expect(sent).toHaveLength(1))
  expect(sent[0][1].event).toMatchObject({
    title: 'Focus',
    start: '2026-12-17T13:15',
    end: '2026-12-17T14:30',
  })
})

test('an Event end picked after midnight lands on the next day', async () => {
  const late = timed('Late', '2026-12-16T23:30:00Z', '2026-12-16T23:45:00Z')
  const sent = serve([late])
  render(WeekView, { zone: 'UTC' })
  await screen.findByRole('article', { name: /Late/ })
  const popover = await openFirst('Late')

  await setTime(popover, 'End', '00:15')
  // The rolled-over end shows on its End date, not silently (#207).
  expect((within(popover).getByLabelText('End date') as HTMLInputElement).value).toBe('2026-12-17')
  await fireEvent.keyDown(within(popover).getByRole('textbox', { name: 'Title' }), { key: 'Enter' })
  await waitFor(() => expect(sent).toHaveLength(1))
  expect(sent[0][1].fields).toMatchObject({ end: '2026-12-17T00:15' })
})

test('a start picked at the last quarter hour carries the end past midnight (#207)', async () => {
  const late = timed('Late', '2026-12-16T23:30:00Z', '2026-12-16T23:45:00Z')
  const sent = serve([late])
  render(WeekView, { zone: 'UTC' })
  await screen.findByRole('article', { name: /Late/ })
  const popover = await openFirst('Late')

  await setTime(popover, 'Start', '23:45')
  expect(within(popover).getByRole('button', { name: /^End/ }).textContent).toContain('00:00')
  expect((within(popover).getByLabelText('End date') as HTMLInputElement).value).toBe('2026-12-17')
  await fireEvent.keyDown(within(popover).getByRole('textbox', { name: 'Title' }), { key: 'Enter' })
  await waitFor(() => expect(sent).toHaveLength(1))
  expect(sent[0][1].fields).toMatchObject({ end: '2026-12-17T00:00' })
})

test('Escape in a time menu closes the menu, not the form (#207)', async () => {
  const sent = serve([standup()])
  render(WeekView, { zone: 'UTC' })
  await screen.findByRole('article', { name: /Standup/ })
  const popover = await openFirst('Standup')
  const end = within(popover).getByRole('button', { name: /^End/ })
  await fireEvent.click(end)
  const menu = await within(popover).findByRole('dialog', { name: 'End time' })
  await fireEvent.keyDown(menu, { key: 'Escape' })
  await waitFor(() =>
    expect(within(popover).queryByRole('dialog', { name: 'End time' })).toBeNull(),
  )
  // The form stays open, the trigger took focus back, and nothing saved.
  expect(screen.getByRole('dialog', { name: 'Standup' })).toBeTruthy()
  expect(document.activeElement).toBe(end)
  expect(sent).toEqual([])
})

test('moving the Day moves the End date with it (#207)', async () => {
  const sent = serve([standup()])
  render(WeekView, { zone: 'UTC' })
  await screen.findByRole('article', { name: /Standup/ })
  const popover = await openFirst('Standup')
  await fireEvent.input(within(popover).getByLabelText('Day'), {
    target: { value: '2026-12-18' },
  })
  expect((within(popover).getByLabelText('End date') as HTMLInputElement).value).toBe('2026-12-18')
  await fireEvent.keyDown(within(popover).getByRole('textbox', { name: 'Title' }), { key: 'Enter' })
  await waitFor(() => expect(sent).toHaveLength(1))
  expect(sent[0][1].fields).toEqual({ start: '2026-12-18T09:00', end: '2026-12-18T09:15' })
})

test('a cleared Day still shifts the End date for the next pick (#207)', async () => {
  const sent = serve([standup()])
  render(WeekView, { zone: 'UTC' })
  await screen.findByRole('article', { name: /Standup/ })
  const popover = await openFirst('Standup')
  // Clearing the Day field must not lose the End date's anchor.
  await fireEvent.input(within(popover).getByLabelText('Day'), { target: { value: '' } })
  await fireEvent.input(within(popover).getByLabelText('Day'), {
    target: { value: '2026-12-18' },
  })
  expect((within(popover).getByLabelText('End date') as HTMLInputElement).value).toBe('2026-12-18')
  await fireEvent.keyDown(within(popover).getByRole('textbox', { name: 'Title' }), { key: 'Enter' })
  await waitFor(() => expect(sent).toHaveLength(1))
  expect(sent[0][1].fields).toMatchObject({ start: '2026-12-18T09:00', end: '2026-12-18T09:15' })
})

test('a pick returns focus to the time trigger, so Escape keeps working (#207)', async () => {
  serve([standup()])
  render(WeekView, { zone: 'UTC' })
  await screen.findByRole('article', { name: /Standup/ })
  const popover = await openFirst('Standup')
  const end = within(popover).getByRole('button', { name: /^End/ })
  await fireEvent.click(end)
  const menu = await within(popover).findByRole('dialog', { name: 'End time' })
  await fireEvent.click(
    within(within(menu).getByRole('group', { name: 'Minutes' })).getByRole('button', {
      name: '30',
    }),
  )
  expect(within(popover).queryByRole('dialog', { name: 'End time' })).toBeNull()
  expect(document.activeElement).toBe(end)
  // The form still hears keys from the trigger.
  await fireEvent.keyDown(end, { key: 'Escape' })
  expect(screen.queryByRole('dialog', { name: 'Standup' })).toBeNull()
})

test('a cleared End date blocks the save instead of breaking the form (#207)', async () => {
  const sent = serve([standup()])
  render(WeekView, { zone: 'UTC' })
  await screen.findByRole('article', { name: /Standup/ })
  const popover = await openFirst('Standup')
  await fireEvent.input(within(popover).getByLabelText('End date'), { target: { value: '' } })
  // Moving the Day with the End date cleared must not crash on it.
  await fireEvent.input(within(popover).getByLabelText('Day'), {
    target: { value: '2026-12-18' },
  })
  expect((within(popover).getByLabelText('End date') as HTMLInputElement).value).toBe('')
  await fireEvent.keyDown(within(popover).getByRole('textbox', { name: 'Title' }), { key: 'Enter' })
  expect((await within(popover).findByRole('alert')).textContent).toBe('Give it a day and times')
  expect(sent).toEqual([])
})

test('an End date set by hand after moving the Day is what saves (#207)', async () => {
  const sent = serve([standup()])
  render(WeekView, { zone: 'UTC' })
  await screen.findByRole('article', { name: /Standup/ })
  const popover = await openFirst('Standup')
  await fireEvent.input(within(popover).getByLabelText('Day'), {
    target: { value: '2026-12-18' },
  })
  await fireEvent.input(within(popover).getByLabelText('End date'), {
    target: { value: '2026-12-19' },
  })
  await fireEvent.keyDown(within(popover).getByRole('textbox', { name: 'Title' }), { key: 'Enter' })
  await waitFor(() => expect(sent).toHaveLength(1))
  expect(sent[0][1].fields).toMatchObject({ start: '2026-12-18T09:00', end: '2026-12-19T09:15' })
})

test('the End date can be set onto another day by hand (#207)', async () => {
  const sent = serve([standup()])
  render(WeekView, { zone: 'UTC' })
  await screen.findByRole('article', { name: /Standup/ })
  const popover = await openFirst('Standup')
  await fireEvent.input(within(popover).getByLabelText('End date'), {
    target: { value: '2026-12-19' },
  })
  await fireEvent.keyDown(within(popover).getByRole('textbox', { name: 'Title' }), { key: 'Enter' })
  await waitFor(() => expect(sent).toHaveLength(1))
  // Only the end moved; the untouched start keeps its own value.
  expect(sent[0][1].fields).toMatchObject({ end: '2026-12-19T09:15' })
})

test('a picked Event time cannot flatten or invert the span: the end moves past the start (#207)', async () => {
  const sent = serve([standup()])
  render(WeekView, { zone: 'UTC' })
  await screen.findByRole('article', { name: /Standup/ })
  const popover = await openFirst('Standup')
  const title = within(popover).getByRole('textbox', { name: 'Title' })

  // A start at the end (09:15) pushes the end a quarter hour past it.
  await setTime(popover, 'Start', '09:15')
  expect(within(popover).getByRole('button', { name: /^End/ }).textContent).toContain('09:30')

  // A start past the end moves the end along with it.
  await setTime(popover, 'Start', '10:00')
  expect(within(popover).getByRole('button', { name: /^End/ }).textContent).toContain('10:30')

  // An end at the start does not make a whole-day Event.
  const end = within(popover).getByRole('button', { name: /^End/ })
  await fireEvent.click(end)
  const menu = await within(popover).findByRole('dialog', { name: 'End time' })
  await fireEvent.click(
    within(within(menu).getByRole('group', { name: 'Minutes' })).getByRole('button', {
      name: '00',
    }),
  )
  expect(end.textContent).toContain('10:15')
  await fireEvent.keyDown(title, { key: 'Enter' })
  await waitFor(() => expect(sent).toHaveLength(1))
  expect(sent[0][1].fields).toEqual({ start: '2026-12-16T10:00', end: '2026-12-16T10:15' })
})

test.each([
  {
    name: 'Start pass',
    start: '2026-10-25T00:15:00Z',
    end: '2026-10-25T02:30:00Z',
    changed: 'start',
    local: '2026-10-25T02:15:00',
    instant: '2026-10-25T01:15:00Z',
  },
  {
    name: 'End pass',
    start: '2026-10-24T23:30:00Z',
    end: '2026-10-25T00:15:00Z',
    changed: 'end',
    local: '2026-10-25T02:15:00',
    instant: '2026-10-25T01:15:00Z',
  },
])(
  'saving only $name changes the selected instant',
  async ({ name, start, end, changed, local, instant }) => {
    vi.setSystemTime(new Date('2026-10-25T10:00:00Z'))
    const occurrence = timed('Fold', start, end)
    const sent = serve([occurrence])
    render(WeekView, { zone: 'Europe/Berlin' })
    await screen.findByRole('article', { name: /Fold/ })
    const popover = await openFirst('Fold')
    const pass = within(popover).getByLabelText(name) as HTMLSelectElement
    await waitFor(() => expect(pass.value).toBe('0'))
    await fireEvent.change(pass, { target: { value: '1' } })
    await fireEvent.keyDown(within(popover).getByRole('textbox', { name: 'Title' }), {
      key: 'Enter',
    })
    await waitFor(() => expect(sent).toHaveLength(1))
    const fields = sent[0][1].fields as Record<string, unknown>
    expect(fields[changed]).toEqual({ local, zoneId: 'Europe/Berlin', instantUtc: instant })
    expect(fields[changed === 'start' ? 'end' : 'start']).toEqual(
      occurrence[changed === 'start' ? 'end' : 'start'],
    )
  },
)

test('an overnight Event offers the end date’s repeated-hour passes', async () => {
  vi.setSystemTime(new Date('2026-10-25T10:00:00Z'))
  const occurrence = timed('Overnight', '2026-10-24T21:30:00Z', '2026-10-25T01:15:00Z')
  const sent = serve([occurrence])
  render(WeekView, { zone: 'Europe/Berlin' })
  await screen.findAllByRole('article', { name: /Overnight/ })
  const popover = await openFirst('Overnight')
  const pass = within(popover).getByLabelText('End pass') as HTMLSelectElement
  await waitFor(() => expect(pass.value).toBe('1'))
  await fireEvent.change(pass, { target: { value: '0' } })
  await fireEvent.keyDown(within(popover).getByRole('textbox', { name: 'Title' }), { key: 'Enter' })
  await waitFor(() => expect(sent).toHaveLength(1))
  expect(sent[0][1].fields).toEqual({
    start: occurrence.start,
    end: {
      local: '2026-10-25T02:15:00',
      zoneId: 'Europe/Berlin',
      instantUtc: '2026-10-25T00:15:00Z',
    },
  })
})

test('an end time rolled into the next day offers that day’s repeated-hour passes', async () => {
  vi.setSystemTime(new Date('2026-10-25T10:00:00Z'))
  const sent = serve([timed('Late', '2026-10-24T20:00:00Z', '2026-10-24T21:00:00Z')])
  render(WeekView, { zone: 'Europe/Berlin' })
  await screen.findByRole('article', { name: /Late/ })
  const popover = await openFirst('Late')
  await setTime(popover, 'End', '02:15')
  const pass = within(popover).getByLabelText('End pass') as HTMLSelectElement
  await fireEvent.change(pass, { target: { value: '1' } })
  await fireEvent.keyDown(within(popover).getByRole('textbox', { name: 'Title' }), { key: 'Enter' })
  await waitFor(() => expect(sent).toHaveLength(1))
  expect((sent[0][1].fields as Record<string, unknown>).end).toEqual({
    local: '2026-10-25T02:15:00',
    zoneId: 'Europe/Berlin',
    instantUtc: '2026-10-25T01:15:00Z',
  })
})

test('moving an Event to the day before a fold offers passes for its computed end', async () => {
  vi.setSystemTime(new Date('2026-10-24T10:00:00Z'))
  const sent = serve([timed('Late', '2026-10-23T21:30:00Z', '2026-10-24T00:15:00Z')])
  render(WeekView, { zone: 'Europe/Berlin' })
  await screen.findAllByRole('article', { name: /Late/ })
  const popover = await openFirst('Late')
  await fireEvent.input(within(popover).getByLabelText('Day'), { target: { value: '2026-10-24' } })
  await fireEvent.change(within(popover).getByLabelText('End pass'), { target: { value: '1' } })
  await fireEvent.keyDown(within(popover).getByRole('textbox', { name: 'Title' }), { key: 'Enter' })
  await waitFor(() => expect(sent).toHaveLength(1))
  expect((sent[0][1].fields as Record<string, unknown>).end).toEqual({
    local: '2026-10-25T02:15:00',
    zoneId: 'Europe/Berlin',
    instantUtc: '2026-10-25T01:15:00Z',
  })
})

test('changing a pass back to its original value does not submit', async () => {
  vi.setSystemTime(new Date('2026-10-25T10:00:00Z'))
  const sent = serve([timed('Fold', '2026-10-25T00:15:00Z', '2026-10-25T02:30:00Z')])
  render(WeekView, { zone: 'Europe/Berlin' })
  await screen.findByRole('article', { name: /Fold/ })
  const popover = await openFirst('Fold')
  const pass = within(popover).getByLabelText('Start pass')
  await fireEvent.change(pass, { target: { value: '1' } })
  await fireEvent.change(pass, { target: { value: '0' } })
  await fireEvent.keyDown(within(popover).getByRole('textbox', { name: 'Title' }), { key: 'Enter' })
  await waitFor(() => expect(screen.queryByRole('dialog', { name: 'Fold' })).toBeNull())
  expect(sent).toEqual([])
})

test('a pass-only edit that ends before the start is refused, not moved to tomorrow', async () => {
  vi.setSystemTime(new Date('2026-10-25T10:00:00Z'))
  const occurrence = timed('Fold', '2026-10-25T00:30:00Z', '2026-10-25T01:15:00Z')
  const sent = serve([occurrence])
  render(WeekView, { zone: 'Europe/Berlin' })
  await screen.findByRole('article', { name: /Fold/ })
  const popover = await openFirst('Fold')
  // First 02:15 (00:15Z) is before the second 02:30 start (00:30Z).
  await fireEvent.change(within(popover).getByLabelText('End pass'), { target: { value: '0' } })
  await fireEvent.keyDown(within(popover).getByRole('textbox', { name: 'Title' }), { key: 'Enter' })
  expect(await within(popover).findByText('The end must be after the start')).toBeTruthy()
  expect(sent).toEqual([])
  expect(screen.getByRole('dialog', { name: 'Fold' })).toBeTruthy()
})

test('a Series pass-only edit is carried through the chosen scope', async () => {
  vi.setSystemTime(new Date('2026-10-25T10:00:00Z'))
  const occurrence = timed('Series', '2026-10-25T00:15:00Z', '2026-10-25T02:30:00Z', {
    id: { calendarId: 1, uid: 'Series', recurrenceId: '20261025T001500Z' },
    isSeries: true,
  })
  const sent = serve([occurrence])
  render(WeekView, { zone: 'Europe/Berlin' })
  await screen.findByRole('article', { name: /Series/ })
  const popover = await openFirst('Series')
  await fireEvent.change(within(popover).getByLabelText('Start pass'), { target: { value: '1' } })
  await fireEvent.keyDown(within(popover).getByRole('textbox', { name: 'Title' }), { key: 'Enter' })
  const scope = await screen.findByRole('listbox', { name: /Save changes/ })
  await fireEvent.keyDown(scope, { key: '3' })
  await fireEvent.keyDown(scope, { key: 'Enter' })
  await waitFor(() => expect(sent).toHaveLength(1))
  expect(sent[0][1].scope).toBe('all')
  expect((sent[0][1].fields as Record<string, unknown>).start).toEqual({
    local: '2026-10-25T02:15:00',
    zoneId: 'Europe/Berlin',
    instantUtc: '2026-10-25T01:15:00Z',
  })
})

test('a pass selection survives a delayed Event detail response', async () => {
  vi.setSystemTime(new Date('2026-10-25T10:00:00Z'))
  const occurrence = timed('Fold', '2026-10-25T00:15:00Z', '2026-10-25T02:30:00Z')
  let answer: (detail: OccurrenceDetail) => void = () => {}
  const sent = serve([occurrence], {
    get_occurrence: () => new Promise<OccurrenceDetail>((resolve) => (answer = resolve)),
  })
  render(WeekView, { zone: 'Europe/Berlin' })
  await screen.findByRole('article', { name: /Fold/ })
  const popover = await openFirst('Fold')
  const pass = within(popover).getByLabelText('Start pass') as HTMLSelectElement
  await fireEvent.change(pass, { target: { value: '1' } })
  answer(aDetail(occurrence, { location: 'Room' }))
  await waitFor(() =>
    expect((within(popover).getByLabelText('Location') as HTMLInputElement).value).toBe('Room'),
  )
  expect(pass.value).toBe('1')
  await fireEvent.keyDown(within(popover).getByRole('textbox', { name: 'Title' }), { key: 'Enter' })
  await waitFor(() => expect(sent).toHaveLength(1))
  expect((sent[0][1].fields as Record<string, unknown>).start).toEqual({
    local: '2026-10-25T02:15:00',
    zoneId: 'Europe/Berlin',
    instantUtc: '2026-10-25T01:15:00Z',
  })
})

test('a floating Event does not offer instant pass selection', async () => {
  vi.setSystemTime(new Date('2026-10-25T10:00:00Z'))
  const occurrence = timed('Floating', '2026-10-25T00:15:00Z', '2026-10-25T00:45:00Z')
  if (typeof occurrence.start === 'string' || typeof occurrence.end === 'string')
    throw new Error('Expected timed Event')
  occurrence.start.zoneId = null
  occurrence.end.zoneId = null
  const sent = serve([occurrence])
  render(WeekView, { zone: 'Europe/Berlin' })
  await screen.findByRole('article', { name: /Floating/ })
  const popover = await openFirst('Floating')
  expect(within(popover).queryByLabelText('Start pass')).toBeNull()
  expect(within(popover).queryByLabelText('End pass')).toBeNull()
  await setTime(popover, 'End', '03:15')
  await fireEvent.keyDown(within(popover).getByRole('textbox', { name: 'Title' }), { key: 'Enter' })
  await waitFor(() => expect(sent).toHaveLength(1))
  expect(sent[0][1].fields).toEqual({ start: '2026-10-25T02:15', end: '2026-10-25T03:15' })
})

test('a new Event can choose the second end pass before rollover', async () => {
  vi.setSystemTime(new Date('2026-10-25T10:00:00Z'))
  const sent = serve([])
  render(WeekView, { zone: 'Europe/Berlin' })
  await screen.findByRole('button', { name: /W43/ })
  const grid = sizeGrid()
  const column = columns(weekDays('2026-10-25'), '2026-10-25')[6]
  const x = ((column.left + column.width / 2) / 100) * WIDTH
  await drag(grid, { clientX: x, clientY: 2.5 * HOUR }, { clientX: x, clientY: 3.5 * HOUR })
  const popover = await screen.findByRole('dialog', { name: 'New Event' })
  await fireEvent.input(within(popover).getByRole('textbox', { name: 'Title' }), {
    target: { value: 'Fold' },
  })
  await setTime(popover, 'End', '02:15')
  await fireEvent.change(within(popover).getByLabelText('End pass'), { target: { value: '1' } })
  await fireEvent.keyDown(within(popover).getByRole('textbox', { name: 'Title' }), { key: 'Enter' })
  await waitFor(() => expect(sent).toHaveLength(1))
  expect((sent[0][1].event as Record<string, unknown>).end).toEqual({
    local: '2026-10-25T02:15:00',
    zoneId: 'Europe/Berlin',
    instantUtc: '2026-10-25T01:15:00Z',
  })
})

test('saving with an emptied day says what is missing', async () => {
  const sent = serve([standup()])
  render(WeekView, { zone: 'UTC' })
  await screen.findByRole('article', { name: /Standup/ })
  await fireEvent.keyDown(window, { key: 'Tab' })
  await fireEvent.keyDown(window, { key: 'Enter' })
  const popover = await screen.findByRole('dialog', { name: 'Standup' })
  await fireEvent.input(within(popover).getByLabelText('Day'), { target: { value: '' } })
  await fireEvent.keyDown(within(popover).getByRole('textbox', { name: 'Title' }), { key: 'Enter' })
  expect(within(popover).getByRole('alert').textContent).toContain('Give it a day and times')
  expect(sent).toEqual([])
})

/** Selects the first Event and opens its popover. */
async function openFirst(name: string) {
  await fireEvent.keyDown(window, { key: 'Tab' })
  await fireEvent.keyDown(window, { key: 'Enter' })
  return screen.findByRole('dialog', { name })
}

/** Picks a time from a field's hour and minute menus. */
async function setTime(scope: HTMLElement, label: string, value: string) {
  const trigger = within(scope).getByRole('button', { name: new RegExp(`^${label}`) })
  await fireEvent.click(trigger)
  let menu = await within(scope).findByRole('dialog', { name: `${label} time` })
  await fireEvent.click(
    within(within(menu).getByRole('group', { name: 'Hours' })).getByRole('button', {
      name: value.slice(0, 2),
    }),
  )
  await fireEvent.click(trigger)
  menu = await within(scope).findByRole('dialog', { name: `${label} time` })
  await fireEvent.click(
    within(within(menu).getByRole('group', { name: 'Minutes' })).getByRole('button', {
      name: value.slice(3, 5),
    }),
  )
}

/** Opens the popover's Calendar picker and picks the named Calendar. */
async function chooseCalendar(popover: HTMLElement, name: string) {
  await fireEvent.click(within(popover).getByRole('combobox', { name: 'Calendar' }))
  await fireEvent.click(within(popover).getByRole('option', { name }))
}

test('editing an Event reports success without Undo or redo actions', async () => {
  const sent = serve([standup()], {
    get_occurrence: () => aDetail(standup(), { location: 'Room 1' }),
  })
  render(WeekView, { zone: 'UTC' })
  await screen.findByRole('article', { name: /Standup/ })
  const popover = await openFirst('Standup')
  const title = within(popover).getByRole('textbox', { name: 'Title' })
  await fireEvent.input(title, { target: { value: 'Daily' } })

  await fireEvent.keyDown(title, { key: 'Enter' })
  await waitFor(() => expect(sent).toHaveLength(1))

  const toast = screen.getByTestId('toast')
  expect(toast.getAttribute('role')).toBe('status')
  expect(within(toast).queryByText('Error')).toBeNull()
  expect(toast.textContent).toContain('Daily')
  expect(within(toast).queryByRole('button', { name: /Undo|Redo/ })).toBeNull()
  expect(within(toast).queryByRole('progressbar')).toBeNull()

  await fireEvent.keyDown(window, { key: 'z', ctrlKey: true })
  await fireEvent.keyDown(window, { key: 'z', ctrlKey: true, shiftKey: true })
  expect(sent).toHaveLength(1)
  expect(sent[0][0]).toBe('update_event')
})

test('Enter on the Delete button deletes rather than saving', async () => {
  const sent = serve([standup()], { delete_event: () => result() })
  render(WeekView, { zone: 'UTC' })
  await screen.findByRole('article', { name: /Standup/ })
  const popover = await openFirst('Standup')
  const remove = within(popover).getByRole('button', { name: /Delete/ })
  // A real Enter on a focused button clicks it unless something prevents it.
  const enter = new KeyboardEvent('keydown', { key: 'Enter', bubbles: true, cancelable: true })
  remove.dispatchEvent(enter)
  expect(enter.defaultPrevented).toBe(false)
  await fireEvent.click(remove)
  await waitFor(() => expect(sent.map(([cmd]) => cmd)).toEqual(['delete_event']))
})

test('a read-only popover takes focus, and Escape closes it', async () => {
  serve([standup({ readOnly: true, isInvitation: true })])
  render(WeekView, { zone: 'UTC' })
  await screen.findByRole('article', { name: /Standup/ })
  const popover = await openFirst('Standup')
  const details = within(popover).getByRole('document')
  expect(document.activeElement).toBe(details)
  await fireEvent.keyDown(details, { key: 'Escape' })
  expect(screen.queryByRole('dialog')).toBeNull()
})

test('a Series popover lets its day and times be edited', async () => {
  serve([
    standup({
      isSeries: true,
      id: { calendarId: 1, uid: 'Standup', recurrenceId: '20261216T090000Z' },
    }),
  ])
  render(WeekView, { zone: 'UTC' })
  await screen.findByRole('article', { name: /Standup/ })
  const popover = await openFirst('Standup')
  expect((within(popover).getByLabelText('Day') as HTMLInputElement).disabled).toBe(false)
  for (const name of [/^Start/, /^End/]) {
    expect((within(popover).getByRole('button', { name }) as HTMLButtonElement).disabled).toBe(
      false,
    )
  }
  expect(
    (within(popover).getByRole('textbox', { name: 'Title' }) as HTMLInputElement).disabled,
  ).toBe(false)
})

test('reopening an Event drops an older opening that fails later', async () => {
  let failFirst: (err: unknown) => void = () => {}
  let calls = 0
  serve([standup()], {
    get_occurrence: () =>
      ++calls === 1 ? new Promise((_, reject) => (failFirst = reject)) : undefined,
  })
  render(WeekView, { zone: 'UTC' })
  await screen.findByRole('article', { name: /Standup/ })
  const first = await openFirst('Standup')
  await fireEvent.keyDown(within(first).getByRole('textbox', { name: 'Title' }), { key: 'Escape' })
  await fireEvent.keyDown(window, { key: 'Enter' })
  await screen.findByRole('dialog', { name: 'Standup' })
  failFirst({ kind: 'network', message: 'offline' })
  await new Promise((resolve) => setTimeout(resolve))
  expect(screen.getByRole('dialog', { name: 'Standup' })).toBeTruthy()
})

test('a card released off the grid goes back to where it was', async () => {
  const sent = serve([standup()])
  render(WeekView, { zone: 'UTC' })
  const card = await screen.findByRole('article', { name: /Standup/ })
  const grid = sizeGrid()
  card.getBoundingClientRect = () => new DOMRect(0, 9 * HOUR, 50, 15)
  await fireEvent.pointerDown(card, { ...point(2, 9.1), button: 0, pointerId: 1 })
  await fireEvent.pointerMove(grid, { ...point(2, 11), pointerId: 1 })
  expect(screen.getByRole('article', { name: /Standup, 11:/ })).toBeTruthy()
  await fireEvent.pointerUp(grid, { clientX: WIDTH + 50, clientY: 11 * HOUR, pointerId: 1 })
  expect(screen.getByRole('article', { name: 'Standup, 09:00–09:15' })).toBeTruthy()
  expect(sent).toEqual([])
})

test('a command typed out in full runs instead of creating an Event', async () => {
  serve([timed('Weekly Friday planning', '2026-12-16T09:00:00Z', '2026-12-16T10:00:00Z')])
  render(WeekView, { zone: 'UTC' })
  await screen.findByRole('article', { name: /Weekly Friday planning/ })
  await fireEvent.keyDown(window, { key: 'Tab' })
  await fireEvent.keyDown(window, { key: '/' })
  const input = screen.getByRole('combobox', { name: 'Command' })
  await fireEvent.input(input, { target: { value: 'Edit “Weekly Friday planning”' } })
  expect(screen.getAllByRole('option')[0].textContent).toContain('Edit “Weekly Friday planning”')
})

test('moving a fall-back Event to another day keeps its real length', async () => {
  vi.setSystemTime(new Date('2026-10-25T10:00:00Z'))
  // 02:30 summer time to 02:15 winter time, Berlin: 45 minutes.
  const sent = serve([timed('Shift', '2026-10-25T00:30:00Z', '2026-10-25T01:15:00Z')])
  render(WeekView, { zone: 'Europe/Berlin' })
  await screen.findByRole('article', { name: /Shift/ })
  const popover = await openFirst('Shift')
  await fireEvent.input(within(popover).getByLabelText('Day'), { target: { value: '2026-10-26' } })
  await fireEvent.keyDown(within(popover).getByRole('textbox', { name: 'Title' }), { key: 'Enter' })
  await waitFor(() => expect(sent).toHaveLength(1))
  expect(sent[0][1].fields).toEqual({ start: '2026-10-26T02:30', end: '2026-10-26T03:15' })
})

test('dragging up on empty grid spans the same as dragging down', async () => {
  serve([])
  render(WeekView, { zone: 'UTC' })
  await screen.findByRole('button', { name: /W51/ })
  const grid = sizeGrid()
  await drag(grid, point(3, 14), point(3, 13))
  const popover = await screen.findByRole('dialog', { name: 'New Event' })
  expect(within(popover).getByRole('button', { name: /^Start/ }).textContent).toContain('13:00')
  expect(within(popover).getByRole('button', { name: /^End/ }).textContent).toContain('14:00')
})

test('two quick drops are sent one after the other', async () => {
  let answerFirst: (value: unknown) => void = () => {}
  let calls = 0
  const sent = serve([standup()], {
    update_event: () =>
      ++calls === 1 ? new Promise((resolve) => (answerFirst = resolve)) : result(),
  })
  render(WeekView, { zone: 'UTC' })
  const card = await screen.findByRole('article', { name: /Standup/ })
  sizeGrid()
  card.getBoundingClientRect = () => new DOMRect(0, 9 * HOUR, 50, 15)
  await drag(card, point(2, 9.1), point(2, 10.1))
  await waitFor(() => expect(sent).toHaveLength(1))
  const again = await screen.findByRole('article', { name: /Standup/ })
  again.getBoundingClientRect = () => new DOMRect(0, 10 * HOUR, 50, 15)
  await drag(again, point(2, 10.1), point(2, 12.1))
  await new Promise((resolve) => setTimeout(resolve, 20))
  expect(sent).toHaveLength(1)
  answerFirst(result())
  await waitFor(() => expect(sent).toHaveLength(2))
  expect(sent.map(([, args]) => (args.fields as { start: string }).start)).toEqual([
    '2026-12-16T10:00',
    '2026-12-16T12:00',
  ])
})

test('a create drag released off the grid makes no Event', async () => {
  serve([])
  render(WeekView, { zone: 'UTC' })
  await screen.findByRole('button', { name: /W51/ })
  const grid = sizeGrid()
  await fireEvent.pointerDown(grid, { ...point(3, 13), button: 0, pointerId: 1 })
  await fireEvent.pointerMove(grid, { ...point(3, 14), pointerId: 1 })
  await fireEvent.pointerUp(grid, { clientX: WIDTH + 50, clientY: 14 * HOUR, pointerId: 1 })
  expect(screen.queryByRole('dialog')).toBeNull()
  expect(screen.queryByRole('article', { name: /New Event/ })).toBeNull()
})

test('a fall-back Event nudged a day on keeps its real length', async () => {
  vi.setSystemTime(new Date('2026-10-25T10:00:00Z'))
  // 02:30 summer time to 02:15 winter time, Berlin: 45 minutes.
  const sent = serve([timed('Shift', '2026-10-25T00:30:00Z', '2026-10-25T01:15:00Z')])
  render(WeekView, { zone: 'Europe/Berlin' })
  await screen.findByRole('article', { name: /Shift/ })
  await fireEvent.keyDown(window, { key: 'Tab' })
  await fireEvent.keyDown(window, { key: 'ArrowRight', altKey: true })
  await waitFor(() => expect(sent).toHaveLength(1))
  expect(sent[0][1].fields).toEqual({ start: '2026-10-26T02:30', end: '2026-10-26T03:15' })
})

test('a fall-back Event duplicated to tomorrow keeps its real length', async () => {
  vi.setSystemTime(new Date('2026-10-25T10:00:00Z'))
  const sent = serve([timed('Shift', '2026-10-25T00:30:00Z', '2026-10-25T01:15:00Z')])
  render(WeekView, { zone: 'Europe/Berlin' })
  await screen.findByRole('article', { name: /Shift/ })
  await fireEvent.keyDown(window, { key: 'Tab' })
  await fireEvent.keyDown(window, { key: '/' })
  const input = screen.getByRole('combobox', { name: 'Command' })
  await fireEvent.input(input, { target: { value: 'Duplicate' } })
  await fireEvent.keyDown(input, { key: 'Enter' })
  await waitFor(() => expect(sent.filter(([cmd]) => cmd === 'create_event')).toHaveLength(1))
  const [, args] = sent.find(([cmd]) => cmd === 'create_event')!
  expect(args.event).toMatchObject({ start: '2026-10-26T02:30', end: '2026-10-26T03:15' })
})

test('duplicating a Private Event keeps it Private, with its other fields', async () => {
  const privateStandup = standup({
    class: 'private',
    transparency: 'free',
    categories: ['Health', 'Family'],
  })
  const sent = serve([privateStandup], {
    get_occurrence: () =>
      aDetail(privateStandup, {
        location: 'Main St 1',
        description: 'Bring the card',
        reminders: [15, 60],
      }),
  })
  render(WeekView, { zone: 'UTC' })
  await screen.findByRole('article', { name: /Standup/ })
  await fireEvent.keyDown(window, { key: 'Tab' })
  await fireEvent.keyDown(window, { key: '/' })
  const input = screen.getByRole('combobox', { name: 'Command' })
  await fireEvent.input(input, { target: { value: 'Duplicate' } })
  await fireEvent.keyDown(input, { key: 'Enter' })
  await waitFor(() => expect(sent.filter(([cmd]) => cmd === 'create_event')).toHaveLength(1))
  const [, args] = sent.find(([cmd]) => cmd === 'create_event')!
  expect(args.event).toEqual({
    calendarId: 1,
    title: 'Standup',
    location: 'Main St 1',
    description: 'Bring the card',
    categories: ['Health', 'Family'],
    class: 'private',
    transparency: 'free',
    reminders: [15, 60],
    start: '2026-12-17T09:00',
    end: '2026-12-17T09:15',
  })
})

test('duplicating an Event keeps a Category written over two lines, on one', async () => {
  // The core reads an escaped newline from the server, but writes none.
  const odd = standup({ categories: ['Health\nCare', 'Family'] })
  const sent = serve([odd])
  render(WeekView, { zone: 'UTC' })
  await screen.findByRole('article', { name: /Standup/ })
  await fireEvent.keyDown(window, { key: 'Tab' })
  await fireEvent.keyDown(window, { key: '/' })
  const input = screen.getByRole('combobox', { name: 'Command' })
  await fireEvent.input(input, { target: { value: 'Duplicate' } })
  await fireEvent.keyDown(input, { key: 'Enter' })
  await waitFor(() => expect(sent.filter(([cmd]) => cmd === 'create_event')).toHaveLength(1))
  const [, args] = sent.find(([cmd]) => cmd === 'create_event')!
  expect(args.event).toMatchObject({ categories: ['Health Care', 'Family'] })
})

test('on a Series first Occurrence only this one and all are offered', async () => {
  const weekly = timed('Weekly', '2026-12-16T09:00:00Z', '2026-12-16T10:00:00Z', {
    id: { calendarId: 1, uid: 'Weekly', recurrenceId: '20261216T090000Z' },
    isSeries: true,
    isFirst: true,
  })
  const sent = serve([weekly])
  render(WeekView, { zone: 'UTC' })
  await screen.findByRole('article', { name: /Weekly/ })
  await fireEvent.keyDown(window, { key: 'Tab' })
  await fireEvent.keyDown(window, { key: 'Enter' })
  const popover = await screen.findByRole('dialog', { name: 'Weekly' })
  const title = within(popover).getByRole('textbox', { name: 'Title' })
  await fireEvent.input(title, { target: { value: 'Weekly sync' } })
  await fireEvent.keyDown(title, { key: 'Enter' })
  const scope = await screen.findByRole('listbox', { name: /Save changes/ })
  expect(
    within(scope)
      .getAllByRole('option')
      .map((option) => option.textContent),
  ).toEqual(['This one1', 'All2'])
  await fireEvent.keyDown(scope, { key: '2' })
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

test('a Calendar move keeps the selection on the moved card', async () => {
  const moved = standup({ id: { calendarId: 2, uid: 'Standup', recurrenceId: null } })
  let inTarget = false
  const sent = serve([standup()], {
    get_calendar_range: () => ({ occurrences: inTarget ? [moved] : [standup()] }),
    update_event: () => {
      inTarget = true
      return {
        upserted: [moved],
        removed: [{ calendarId: 1, uid: 'Standup', recurrenceId: null }],
      }
    },
  })
  render(WeekView, { zone: 'UTC' })
  await screen.findByRole('article', { name: /Standup/ })
  await fireEvent.keyDown(window, { key: 'Tab' })
  await fireEvent.keyDown(window, { key: 'Enter' })
  const popover = await screen.findByRole('dialog', { name: 'Standup' })
  await chooseCalendar(popover, 'Home')
  const title = within(popover).getByRole('textbox', { name: 'Title' })
  await fireEvent.keyDown(title, { key: 'Enter' })
  await findToast()
  await waitFor(() =>
    expect(screen.getByRole('article', { current: true }).getAttribute('aria-label')).toMatch(
      /Standup/,
    ),
  )
  expect(sent.some(([cmd]) => cmd === 'update_event')).toBe(true)
})

test('a Series Calendar move keeps the selection on the same Occurrence, not the Series first', async () => {
  const weekly = (calendarId: number, recurrenceId: string, start: string) =>
    timed('Weekly', start, start.replace('T09:00', 'T10:00').replace('T11:00', 'T12:00'), {
      id: { calendarId, uid: 'Weekly', recurrenceId },
      isSeries: true,
    })
  const first = weekly(1, '20261216T090000Z', '2026-12-16T09:00:00Z')
  const second = weekly(1, '20261217T110000Z', '2026-12-17T11:00:00Z')
  const movedFirst = weekly(2, '20261216T090000Z', '2026-12-16T09:00:00Z')
  const movedSecond = weekly(2, '20261217T110000Z', '2026-12-17T11:00:00Z')
  let inTarget = false
  serve([first, second], {
    get_calendar_range: () => ({
      occurrences: inTarget ? [movedFirst, movedSecond] : [first, second],
    }),
    update_event: () => {
      inTarget = true
      return {
        upserted: [movedFirst, movedSecond],
        removed: [{ calendarId: 1, uid: 'Weekly', recurrenceId: null }],
      }
    },
  })
  render(WeekView, { zone: 'UTC' })
  await screen.findAllByRole('article', { name: /Weekly/ })
  // Select the second Occurrence, then move it via the popover.
  await fireEvent.keyDown(window, { key: 'Tab' })
  await fireEvent.keyDown(window, { key: 'Tab' })
  await fireEvent.keyDown(window, { key: 'Enter' })
  const popover = await screen.findByRole('dialog', { name: 'Weekly' })
  await chooseCalendar(popover, 'Home')
  await fireEvent.keyDown(within(popover).getByRole('textbox', { name: 'Title' }), { key: 'Enter' })
  await findToast()
  await waitFor(() => {
    const current = screen.getByRole('article', { current: true })
    expect(current.getAttribute('aria-label')).toContain('11:00')
  })
})

test('a Calendar move with a time change selects the occurrence at the new time', async () => {
  const weekly = (calendarId: number, recurrenceId: string, start: string, end: string) =>
    timed('Weekly', start, end, {
      id: { calendarId, uid: 'Weekly', recurrenceId },
      isSeries: true,
    })
  const first = weekly(1, '20261216T090000Z', '2026-12-16T09:00:00Z', '2026-12-16T10:00:00Z')
  const second = weekly(1, '20261217T110000Z', '2026-12-17T11:00:00Z', '2026-12-17T12:00:00Z')
  // Moving All by a day: destination identities start a day later.
  const movedFirst = weekly(2, '20261217T090000Z', '2026-12-17T09:00:00Z', '2026-12-17T10:00:00Z')
  const movedSecond = weekly(2, '20261218T110000Z', '2026-12-18T11:00:00Z', '2026-12-18T12:00:00Z')
  let inTarget = false
  serve([first, second], {
    get_calendar_range: () => ({
      occurrences: inTarget ? [movedFirst, movedSecond] : [first, second],
    }),
    update_event: () => {
      inTarget = true
      return {
        upserted: [movedFirst, movedSecond],
        removed: [{ calendarId: 1, uid: 'Weekly', recurrenceId: null }],
      }
    },
  })
  render(WeekView, { zone: 'UTC' })
  await screen.findAllByRole('article', { name: /Weekly/ })
  await fireEvent.keyDown(window, { key: 'Tab' })
  await fireEvent.keyDown(window, { key: 'Tab' })
  await fireEvent.keyDown(window, { key: 'Enter' })
  const popover = await screen.findByRole('dialog', { name: 'Weekly' })
  await chooseCalendar(popover, 'Home')
  const day = within(popover).getByLabelText('Day') as HTMLInputElement
  await fireEvent.input(day, { target: { value: '2026-12-18' } })
  await fireEvent.keyDown(within(popover).getByRole('textbox', { name: 'Title' }), { key: 'Enter' })
  await findToast()
  await waitFor(() => {
    const current = screen.getByRole('article', { current: true })
    expect(current.getAttribute('aria-label')).toContain('11:00')
  })
})

test('a Series edit in a different Display zone keeps the moved Occurrence selected', async () => {
  const daily = (recurrenceId: string, start: string, end: string) =>
    timed('Daily', start, end, {
      id: { calendarId: 1, uid: 'Daily', recurrenceId },
      isSeries: true,
    })
  const first = daily('first', '2026-12-15T09:00:00Z', '2026-12-15T10:00:00Z')
  const second = daily('second', '2026-12-16T09:00:00Z', '2026-12-16T10:00:00Z')
  const movedFirst = daily('moved-first', '2026-12-15T10:00:00Z', '2026-12-15T11:00:00Z')
  const movedSecond = daily('moved-second', '2026-12-16T10:00:00Z', '2026-12-16T11:00:00Z')
  let saved = false
  serve([first, second], {
    get_calendar_range: () => ({
      occurrences: saved ? [movedFirst, movedSecond] : [first, second],
    }),
    update_event: () => {
      saved = true
      return {
        changeId: 7,
        upserted: [movedFirst, movedSecond],
        removed: [{ calendarId: 1, uid: 'Daily', recurrenceId: null }],
      }
    },
  })
  render(WeekView, { zone: 'Europe/Berlin' })
  await screen.findAllByRole('article', { name: /Daily/ })
  await fireEvent.keyDown(window, { key: 'Tab' })
  await fireEvent.keyDown(window, { key: 'Tab' })
  await fireEvent.keyDown(window, { key: 'Enter' })
  const popover = await screen.findByRole('dialog', { name: 'Daily' })
  await setTime(popover, 'Start', '11:00')
  await setTime(popover, 'End', '12:00')
  await fireEvent.keyDown(within(popover).getByRole('textbox', { name: 'Title' }), { key: 'Enter' })
  const scope = await screen.findByRole('listbox', { name: /Save changes/ })
  await fireEvent.keyDown(scope, { key: '3' })
  await fireEvent.keyDown(scope, { key: 'Enter' })
  await findToast()
  await waitFor(() => {
    const current = screen.getByRole('article', { current: true })
    expect(current.getAttribute('aria-label')).toContain('11:00')
    expect(current.getAttribute('data-key')).toContain('moved-second')
  })
})

test('a daily Series day-shift move selects by requested start, not the colliding recurrence ID', async () => {
  const daily = (calendarId: number, recurrenceId: string, start: string, end: string) =>
    timed('Daily', start, end, {
      id: { calendarId, uid: 'Daily', recurrenceId },
      isSeries: true,
    })
  const first = daily(1, '20261216T110000Z', '2026-12-16T11:00:00Z', '2026-12-16T12:00:00Z')
  const second = daily(1, '20261217T110000Z', '2026-12-17T11:00:00Z', '2026-12-17T12:00:00Z')
  // After a +1 day All move to Home: Dec 16's occurrence lands on
  // Dec 17 carrying the selected occurrence's old recurrence ID,
  // and the selected Dec 17 occurrence lands on Dec 18.
  const movedFirst = daily(2, '20261217T110000Z', '2026-12-17T11:00:00Z', '2026-12-17T12:00:00Z')
  const movedSecond = daily(2, '20261218T110000Z', '2026-12-18T11:00:00Z', '2026-12-18T12:00:00Z')
  let inTarget = false
  serve([first, second], {
    get_calendar_range: () => ({
      occurrences: inTarget ? [movedFirst, movedSecond] : [first, second],
    }),
    update_event: () => {
      inTarget = true
      return {
        upserted: [movedFirst, movedSecond],
        removed: [{ calendarId: 1, uid: 'Daily', recurrenceId: null }],
      }
    },
  })
  render(WeekView, { zone: 'UTC' })
  await screen.findAllByRole('article', { name: /Daily/ })
  await fireEvent.keyDown(window, { key: 'Tab' })
  await fireEvent.keyDown(window, { key: 'Tab' })
  await fireEvent.keyDown(window, { key: 'Enter' })
  const popover = await screen.findByRole('dialog', { name: 'Daily' })
  await chooseCalendar(popover, 'Home')
  await fireEvent.input(within(popover).getByLabelText('Day'), { target: { value: '2026-12-18' } })
  await fireEvent.keyDown(within(popover).getByRole('textbox', { name: 'Title' }), { key: 'Enter' })
  await findToast()
  await waitFor(() => {
    const current = screen.getByRole('article', { current: true })
    // Both destination cards read 11:00; the calendar column is the
    // tell available here, so assert the selected card is the second
    // article in DOM order (the Dec 18 one follows Dec 17).
    const articles = screen.getAllByRole('article', { name: /Daily/ })
    expect(articles.indexOf(current)).toBe(1)
  })
})

test('a card shows Category dots in their colours and names them for a screen reader', async () => {
  serve([standup({ categories: ['Work', 'Private', 'Third', 'Fourth'] })], {
    get_category_colors: () => [{ name: 'Work', color: '#6e56cf' }],
  })
  render(WeekView, { zone: 'UTC' })
  const card = await screen.findByRole('article', { name: /Standup/ })
  expect(card.getAttribute('aria-label')).toContain('Work, Private, Third, Fourth')
  // At most three dots, in Event order; an unconfigured one is neutral.
  const dots = card.querySelectorAll<HTMLElement>('.catdot')
  expect(dots).toHaveLength(3)
  await waitFor(() => expect(dots[0].style.getPropertyValue('--cat')).toBe('#6e56cf'))
  expect(dots[1].style.getPropertyValue('--cat')).toContain('var(--muted)')
})

test('each class has its own mark on the card, and Public has none', async () => {
  serve([
    standup({ class: 'private' }),
    timed('Lunch', '2026-12-16T12:00:00Z', '2026-12-16T13:00:00Z', { class: 'confidential' }),
    timed('Coffee', '2026-12-16T15:00:00Z', '2026-12-16T16:00:00Z'),
    timed('Offsite', '2026-12-17T00:00:00Z', '2026-12-18T00:00:00Z', {
      allDay: true,
      start: '2026-12-17',
      end: '2026-12-18',
      class: 'confidential',
    }),
  ])
  render(WeekView, { zone: 'UTC' })
  const secret = await screen.findByRole('article', { name: /Standup/ })
  const confidential = screen.getByRole('article', { name: /Lunch/ })
  const plain = screen.getByRole('article', { name: /Coffee/ })
  const allDay = screen.getByRole('article', { name: /Offsite/ })

  // The mark is decorative; the accessible name says the class in words.
  expect(secret.getAttribute('aria-label')).toContain('Private')
  expect(confidential.getAttribute('aria-label')).toContain('Confidential')
  expect(plain.getAttribute('aria-label')).not.toContain('Public')
  const lock = secret.querySelector('.lock')
  const closedLock = confidential.querySelector('.lock')
  expect(lock?.getAttribute('title')).toBe('Private')
  expect(closedLock?.getAttribute('title')).toBe('Confidential')
  expect(lock?.querySelector('path')?.getAttribute('d')).toBe(mdiLock)
  expect(closedLock?.querySelector('path')?.getAttribute('d')).toBe(mdiShieldLock)
  expect(lock?.querySelector('path')?.getAttribute('d')).not.toBe(
    closedLock?.querySelector('path')?.getAttribute('d'),
  )
  expect(lock?.getAttribute('aria-hidden')).toBe('true')
  expect(closedLock?.getAttribute('aria-hidden')).toBe('true')
  // The all-day bar carries the same mark as a timed card.
  expect(allDay.querySelector('.lock path')?.getAttribute('d')).toBe(mdiShieldLock)
  expect(plain.querySelector('.lock')).toBeNull()
})

test('the popover shows a class and saves only a changed one', async () => {
  const sent = serve([standup({ class: 'private' })])
  render(WeekView, { zone: 'UTC' })
  await screen.findByRole('article', { name: /Standup/ })
  const popover = await openFirst('Standup')
  const picker = within(popover).getByRole('combobox', { name: 'Class' })
  expect(picker.textContent).toContain('Private')
  // Saving the class it already has is no edit at all.
  await fireEvent.click(within(popover).getByRole('button', { name: /Save/ }))
  await waitFor(() => expect(screen.queryByRole('dialog')).toBeNull())
  expect(sent).toEqual([])
})

test('choosing another class saves it like any other field', async () => {
  const sent = serve([standup({ class: 'private' })])
  render(WeekView, { zone: 'UTC' })
  await screen.findByRole('article', { name: /Standup/ })
  const popover = await openFirst('Standup')
  await fireEvent.click(within(popover).getByRole('combobox', { name: 'Class' }))
  await fireEvent.click(
    within(within(popover).getByRole('listbox', { name: 'Class' })).getByRole('option', {
      name: 'Confidential',
    }),
  )
  await fireEvent.click(within(popover).getByRole('button', { name: /Save/ }))
  await waitFor(() => expect(sent).toHaveLength(1))
  expect(sent[0][0]).toBe('update_event')
  expect((sent[0][1].fields as EventFields).class).toBe('confidential')
})

test('a read-only Invitation shows its class but offers no Class control', async () => {
  serve([standup({ class: 'confidential', readOnly: true, isInvitation: true })])
  render(WeekView, { zone: 'UTC' })
  await screen.findByRole('article', { name: /Standup/ })
  const popover = await openFirst('Standup')
  const mark = popover.querySelector('.class-mark svg')
  expect(mark?.getAttribute('aria-hidden')).toBe('true')
  expect(mark?.querySelector('path')?.getAttribute('d')).toBe(mdiShieldLock)
  expect(within(popover).getByText('Confidential')).toBeTruthy()
  expect(within(popover).queryByRole('combobox', { name: 'Class' })).toBeNull()
})

test('a free Event is marked on the card, and a busy one is not', async () => {
  serve([
    standup({ transparency: 'free' }),
    timed('Lunch', '2026-12-16T12:00:00Z', '2026-12-16T13:00:00Z'),
    timed('Offsite', '2026-12-17T00:00:00Z', '2026-12-18T00:00:00Z', {
      allDay: true,
      start: '2026-12-17',
      end: '2026-12-18',
      transparency: 'free',
    }),
  ])
  render(WeekView, { zone: 'UTC' })
  const free = await screen.findByRole('article', { name: /Standup/ })
  const busy = screen.getByRole('article', { name: /Lunch/ })
  const allDay = screen.getByRole('article', { name: /Offsite/ })

  // The mark is decorative; the accessible name says free in words.
  expect(free.getAttribute('aria-label')).toContain('Free')
  expect(busy.getAttribute('aria-label')).not.toContain('Free')
  const mark = free.querySelector('.lock')
  expect(mark?.getAttribute('title')).toBe('Free')
  expect(mark?.getAttribute('aria-hidden')).toBe('true')
  expect(mark?.querySelector('path')?.getAttribute('d')).toBe(mdiClockOutline)
  // The all-day bar carries the same mark as a timed card.
  expect(allDay.querySelector('.lock path')?.getAttribute('d')).toBe(mdiClockOutline)
  expect(busy.querySelector('.lock')).toBeNull()
})

test('the popover shows busy or free and saves only a changed one', async () => {
  const sent = serve([standup({ transparency: 'free' })])
  render(WeekView, { zone: 'UTC' })
  await screen.findByRole('article', { name: /Standup/ })
  const popover = await openFirst('Standup')
  const picker = within(popover).getByRole('combobox', { name: 'Show as' })
  expect(picker.textContent).toContain('Free')
  // Saving the choice it already has is no edit at all.
  await fireEvent.click(within(popover).getByRole('button', { name: /Save/ }))
  await waitFor(() => expect(screen.queryByRole('dialog')).toBeNull())
  expect(sent).toEqual([])
})

test('choosing Busy or Free saves it like any other field', async () => {
  const sent = serve([standup()])
  render(WeekView, { zone: 'UTC' })
  await screen.findByRole('article', { name: /Standup/ })
  const popover = await openFirst('Standup')
  await fireEvent.click(within(popover).getByRole('combobox', { name: 'Show as' }))
  await fireEvent.click(
    within(within(popover).getByRole('listbox', { name: 'Show as' })).getByRole('option', {
      name: 'Free',
    }),
  )
  await fireEvent.click(within(popover).getByRole('button', { name: /Save/ }))
  await waitFor(() => expect(sent).toHaveLength(1))
  expect(sent[0][0]).toBe('update_event')
  expect((sent[0][1].fields as EventFields).transparency).toBe('free')
})

test('a read-only Invitation shows that it is free but offers no Show as control', async () => {
  serve([standup({ transparency: 'free', readOnly: true, isInvitation: true })])
  render(WeekView, { zone: 'UTC' })
  await screen.findByRole('article', { name: /Standup/ })
  const popover = await openFirst('Standup')
  expect(within(popover).getByText(/Free/)).toBeTruthy()
  expect(within(popover).queryByRole('combobox', { name: 'Show as' })).toBeNull()
})

test('the popover adds and removes Category chips, and Enter adds instead of saving', async () => {
  const sent = serve([standup({ categories: ['Work'] })])
  render(WeekView, { zone: 'UTC' })
  await screen.findByRole('article', { name: /Standup/ })
  await fireEvent.keyDown(window, { key: 'Tab' })
  await fireEvent.keyDown(window, { key: 'Enter' })
  const popover = await screen.findByRole('dialog', { name: 'Standup' })
  const chips = () => within(popover).getByRole('list', { name: 'Categories' })
  expect(within(chips()).getByText('Work')).toBeTruthy()

  const input = within(popover).getByRole('combobox', { name: 'Category' })
  await fireEvent.input(input, { target: { value: 'Private' } })
  await fireEvent.keyDown(input, { key: 'Enter' })
  // Enter committed the chip, not the whole Event.
  expect(sent).toHaveLength(0)
  expect(within(chips()).getByText('Private')).toBeTruthy()

  await fireEvent.click(within(popover).getByRole('button', { name: 'Remove Category Work' }))
  await fireEvent.click(within(popover).getByRole('button', { name: /Save/ }))
  await waitFor(() => expect(sent).toHaveLength(1))
  expect(sent[0][0]).toBe('update_event')
  expect((sent[0][1].fields as EventFields).categories).toEqual(['Private'])
})

test('the Category field suggests known Categories in the app listbox', async () => {
  serve([standup({ categories: ['Work'] })], {
    get_category_colors: () => [
      { name: 'Personal', color: '#0b8fd6' },
      { name: 'Errands', color: '#12a37f' },
    ],
  })
  render(WeekView, { zone: 'UTC' })
  await screen.findByRole('article', { name: /Standup/ })
  const popover = await openFirst('Standup')
  const input = within(popover).getByRole('combobox', { name: 'Category' })
  await fireEvent.focus(input)
  let list = within(popover).getByRole('listbox', { name: 'Category suggestions' })
  expect(
    within(list)
      .getAllByRole('option')
      .map((one) => one.textContent?.trim()),
  ).toEqual(['Errands', 'Personal'])
  // Typing narrows the suggestions; clearing brings the rest back.
  await fireEvent.input(input, { target: { value: 'per' } })
  list = within(popover).getByRole('listbox', { name: 'Category suggestions' })
  expect(
    within(list)
      .getAllByRole('option')
      .map((one) => one.textContent?.trim()),
  ).toEqual(['Personal'])
  await fireEvent.input(input, { target: { value: '' } })
  list = within(popover).getByRole('listbox', { name: 'Category suggestions' })
  // Hovering a row moves the highlight with it.
  const personal = within(list).getByRole('option', { name: 'Personal' })
  await fireEvent.mouseEnter(personal)
  expect(personal.getAttribute('aria-selected')).toBe('true')
  // Arrows highlight, Enter takes the highlighted Category.
  await fireEvent.keyDown(input, { key: 'ArrowDown' })
  await fireEvent.keyDown(input, { key: 'Enter' })
  const chips = within(popover).getByRole('list', { name: 'Categories' })
  expect(chips.textContent).toContain('Errands')
  expect((input as HTMLInputElement).value).toBe('')
  // A click takes another.
  await fireEvent.click(within(popover).getByRole('option', { name: 'Personal' }))
  expect(chips.textContent).toContain('Personal')
})

test('removing a Category chip resets the suggestion highlight', async () => {
  serve([standup({ categories: ['Work'] })], {
    get_category_colors: () => [
      { name: 'Alpha', color: '#0b8fd6' },
      { name: 'Zebra', color: '#12a37f' },
    ],
  })
  render(WeekView, { zone: 'UTC' })
  await screen.findByRole('article', { name: /Standup/ })
  const popover = await openFirst('Standup')
  const input = within(popover).getByRole('combobox', { name: 'Category' })
  await fireEvent.focus(input)
  await fireEvent.keyDown(input, { key: 'ArrowDown' })
  await fireEvent.keyDown(input, { key: 'ArrowDown' })
  expect(input.getAttribute('aria-activedescendant')).not.toBeNull()
  await fireEvent.keyDown(input, { key: 'Backspace' })
  // The removed Category re-entered the list and shifted its rows: no
  // stale highlight may point at a different one.
  expect(input.getAttribute('aria-activedescendant')).toBeNull()
})

test('Escape with no suggestions closes the popover', async () => {
  serve([standup()])
  render(WeekView, { zone: 'UTC' })
  await screen.findByRole('article', { name: /Standup/ })
  const popover = await openFirst('Standup')
  const input = within(popover).getByRole('combobox', { name: 'Category' })
  await fireEvent.focus(input)
  // Nothing is suggested, so no listbox is drawn and Escape is the popover's.
  expect(within(popover).queryByRole('listbox', { name: 'Category suggestions' })).toBeNull()
  await fireEvent.keyDown(input, { key: 'Escape' })
  await waitFor(() => expect(screen.queryByRole('dialog')).toBeNull())
})

test('removing a Category chip with its button resets the suggestion highlight', async () => {
  serve([standup({ categories: ['Work'] })], {
    get_category_colors: () => [
      { name: 'Alpha', color: '#0b8fd6' },
      { name: 'Zebra', color: '#12a37f' },
    ],
  })
  render(WeekView, { zone: 'UTC' })
  await screen.findByRole('article', { name: /Standup/ })
  const popover = await openFirst('Standup')
  const input = within(popover).getByRole('combobox', { name: 'Category' })
  await fireEvent.focus(input)
  await fireEvent.keyDown(input, { key: 'ArrowDown' })
  await fireEvent.keyDown(input, { key: 'ArrowDown' })
  expect(input.getAttribute('aria-activedescendant')).not.toBeNull()
  await fireEvent.click(within(popover).getByRole('button', { name: 'Remove Category Work' }))
  // Work re-entered the list and shifted its rows: no stale highlight.
  expect(input.getAttribute('aria-activedescendant')).toBeNull()
})

test('IME composition keys are left to the input method', async () => {
  const sent = serve([standup()], {
    get_category_colors: () => [{ name: 'Alpha', color: '#0b8fd6' }],
  })
  render(WeekView, { zone: 'UTC' })
  await screen.findByRole('article', { name: /Standup/ })
  const popover = await openFirst('Standup')
  const input = within(popover).getByRole('combobox', { name: 'Category' })
  await fireEvent.focus(input)
  await fireEvent.input(input, { target: { value: 'Al' } })
  // A composing arrow is the IME's candidate navigation, not ours.
  await fireEvent.keyDown(input, { key: 'ArrowDown', isComposing: true })
  expect(input.getAttribute('aria-activedescendant')).toBeNull()
  // A composing Enter confirms a candidate: it adds no chip and saves nothing.
  await fireEvent.keyDown(input, { key: 'Enter', isComposing: true })
  expect(within(popover).queryByRole('list', { name: 'Categories' })).toBeNull()
  expect(sent).toEqual([])
})

test('a read-only Event shows its Categories but offers no Category field', async () => {
  serve([standup({ categories: ['Work'], readOnly: true })])
  render(WeekView, { zone: 'UTC' })
  await screen.findByRole('article', { name: /Standup/ })
  await fireEvent.keyDown(window, { key: 'Tab' })
  await fireEvent.keyDown(window, { key: 'Enter' })
  const popover = await screen.findByRole('dialog', { name: 'Standup' })
  const chips = within(popover).getByRole('list', { name: 'Categories' })
  expect(within(chips).getByText('Work')).toBeTruthy()
  expect(within(popover).queryByRole('combobox', { name: 'Category' })).toBeNull()
})

test('a typed but uncommitted Category is committed on blur and on save', async () => {
  const sent = serve([standup()])
  render(WeekView, { zone: 'UTC' })
  await screen.findByRole('article', { name: /Standup/ })
  await fireEvent.keyDown(window, { key: 'Tab' })
  await fireEvent.keyDown(window, { key: 'Enter' })
  const popover = await screen.findByRole('dialog', { name: 'Standup' })
  const input = within(popover).getByRole('combobox', { name: 'Category' })

  await fireEvent.input(input, { target: { value: 'Blurred' } })
  await fireEvent.blur(input)
  expect(
    within(within(popover).getByRole('list', { name: 'Categories' })).getByText('Blurred'),
  ).toBeTruthy()

  // Saving from another field commits what is still in the input.
  await fireEvent.input(input, { target: { value: 'Saved' } })
  await fireEvent.keyDown(within(popover).getByRole('textbox', { name: 'Title' }), {
    key: 'Enter',
  })
  await waitFor(() => expect(sent).toHaveLength(1))
  expect((sent[0][1].fields as EventFields).categories).toEqual(['Blurred', 'Saved'])
})

test('a failed Category colour read keeps the colours already shown', async () => {
  let fail = false
  let reads = 0
  serve([standup({ categories: ['Work'] })], {
    get_category_colors: () => {
      reads++
      if (fail) throw new Error('offline')
      return [{ name: 'Work', color: '#6e56cf' }]
    },
  })
  render(WeekView, { zone: 'UTC' })
  const dot = () =>
    screen.getByRole('article', { name: /Standup/ }).querySelector<HTMLElement>('.catdot')!
  await waitFor(() => expect(dot().style.getPropertyValue('--cat')).toBe('#6e56cf'))

  fail = true
  await core!.emit('calendarChanged', { calendarIds: [] })
  await waitFor(() => expect(reads).toBeGreaterThanOrEqual(2))
  expect(dot().style.getPropertyValue('--cat')).toBe('#6e56cf')
})

// ── Repeat rules (#288) ──────────────────────────────────────────────────

/** Opens a new Event's popover on the grid by dragging an hour. */
async function openNewEvent() {
  await screen.findByRole('button', { name: /W51/ })
  const grid = sizeGrid()
  await drag(grid, point(3, 13), point(3, 14))
  return screen.findByRole('dialog', { name: 'New Event' })
}

async function choose(popover: HTMLElement, label: string, option: string) {
  await fireEvent.click(within(popover).getByRole('combobox', { name: label }))
  await fireEvent.click(within(popover).getByRole('option', { name: option }))
}

test('a new Event can repeat weekly, and the rule goes into the create call', async () => {
  const sent = serve([])
  render(WeekView, { zone: 'UTC' })
  await screen.findByRole('button', { name: /W51/ })
  await drag(sizeGrid(), point(3, 13), point(3, 14.5))
  const popover = await screen.findByRole('dialog', { name: 'New Event' })
  const repeat = within(popover).getByRole('combobox', { name: 'Repeat' })
  expect(repeat.textContent).toContain('Does not repeat')
  await choose(popover, 'Repeat', 'Weekly')
  // Nothing is picked yet: no day is chosen, and the hint names the
  // start's day the save would use.
  const thu = within(popover).getByRole('button', { name: 'Thu' })
  expect(thu.getAttribute('aria-pressed')).toBe('false')
  expect(within(popover).getByText(/day follows the start: Thu/)).toBeTruthy()
  expect(within(popover).queryByText(/keeps the Series' day/)).toBeNull()
  await fireEvent.click(thu)
  await fireEvent.click(within(popover).getByRole('button', { name: 'Fri' }))
  await choose(popover, 'Ends', 'After a number of times')
  await fireEvent.input(within(popover).getByLabelText('Repeat times'), {
    target: { value: '4' },
  })
  await fireEvent.input(within(popover).getByRole('textbox', { name: 'Title' }), {
    target: { value: 'Standup' },
  })
  await fireEvent.click(within(popover).getByRole('button', { name: /^Create/ }))
  await waitFor(() =>
    expect(sent[0][1].event).toMatchObject({
      recurrence: {
        freq: 'weekly',
        interval: 1,
        weekdays: [4, 5],
        end: { kind: 'count', count: 4 },
      },
    }),
  )
})

test('a Series repeat change asks only this-and-following or all, and sends the scope', async () => {
  const weekly = timed('Weekly', '2026-12-16T09:00:00Z', '2026-12-16T10:00:00Z', {
    id: { calendarId: 1, uid: 'Weekly', recurrenceId: '20261216T090000Z' },
    isSeries: true,
  })
  const sent = serve([weekly], {
    get_occurrence: () =>
      aDetail(weekly, {
        recurrence: {
          kind: 'editable',
          rule: { freq: 'weekly', interval: 1, end: { kind: 'never' } },
          summary: aRepeat({}),
          effectiveWeekdays: { all: [3], thisAndFollowing: [3] },
        },
      }),
  })
  render(WeekView, { zone: 'UTC' })
  await screen.findByRole('article', { name: /Weekly/ })
  const popover = await openFirst('Weekly')
  const title = within(popover).getByRole('textbox', { name: 'Title' })
  // Wait for the detail, which seeds the repeat.
  await waitFor(() =>
    expect(within(popover).getByRole('combobox', { name: 'Repeat' }).textContent).toContain(
      'Weekly',
    ),
  )
  await choose(popover, 'Repeat', 'Daily')
  await fireEvent.input(title, { target: { value: 'Daily sync' } })
  await fireEvent.keyDown(title, { key: 'Enter' })
  const scope = await screen.findByRole('listbox', { name: /Save changes/ })
  expect(within(scope).queryByRole('option', { name: /This one/ })).toBeNull()
  expect(within(scope).getByRole('option', { selected: true }).textContent).toContain(
    'This and following',
  )
  await fireEvent.keyDown(scope, { key: 'Enter' })
  await waitFor(() =>
    expect(sent).toEqual([
      [
        'update_event',
        {
          id: weekly.id,
          fields: {
            title: 'Daily sync',
            recurrence: {
              action: 'set',
              rule: { freq: 'daily', interval: 1, end: { kind: 'never' } },
            },
          },
          scope: 'thisAndFollowing',
          displayZone: 'UTC',
        },
      ],
    ]),
  )
})

const WORKDAY_RULE: Recurrence = {
  freq: 'weekly',
  interval: 1,
  weekdays: [1, 2, 3, 4, 5],
  end: { kind: 'never' },
}
const WEEKEND_START =
  'A repeat on every workday has to start on a workday: pick a day from Monday to Friday.'

const repeatShown = (popover: HTMLElement) =>
  within(popover).getByRole('combobox', { name: 'Repeat' }).textContent?.trim()

/** Opens the Wednesday Occurrence of a Series on `rule`, once its repeat
 * reads as `shown`. */
async function openRepeating(rule: Recurrence, shown: string, more: FakeOverrides = {}) {
  const wednesday = timed('Standup', '2026-12-16T09:00:00Z', '2026-12-16T10:00:00Z', {
    id: { calendarId: 1, uid: 'Standup', recurrenceId: '20261216T090000Z' },
    isSeries: true,
  })
  const days = rule.weekdays ?? [3]
  const sent = serve([wednesday], {
    get_occurrence: () =>
      aDetail(wednesday, {
        recurrence: {
          kind: 'editable',
          rule,
          summary: aRepeat({}),
          effectiveWeekdays: { all: days, thisAndFollowing: days },
        },
      }),
    ...more,
  })
  render(WeekView, { zone: 'UTC' })
  await screen.findByRole('article', { name: /Standup/ })
  const popover = await openFirst('Standup')
  await waitFor(() => expect(repeatShown(popover)).toContain(shown))
  return { popover, sent }
}

async function saveAt(popover: HTMLElement, scope: RegExp) {
  await fireEvent.click(within(popover).getByRole('button', { name: /^Save/ }))
  const prompt = await screen.findByRole('listbox', { name: /Save changes/ })
  await fireEvent.click(within(prompt).getByRole('option', { name: scope }))
}

const pressedDays = (popover: HTMLElement) =>
  within(within(popover).getByRole('group', { name: 'Repeat on' }))
    .getAllByRole('button', { pressed: true })
    .map((button) => button.textContent?.trim())

test.each([
  ['Never', null, { kind: 'never' }],
  ['After a number of times', ['Repeat times', '7'], { kind: 'count', count: 7 }],
  ['On a date', ['Repeat until', '2027-01-29'], { kind: 'until', date: '2027-01-29' }],
] as const)('a new Event repeats every workday, ending: %s', async (ends, field, end) => {
  const sent = serve([])
  render(WeekView, { zone: 'UTC' })
  const popover = await openNewEvent()
  await fireEvent.click(within(popover).getByRole('combobox', { name: 'Repeat' }))
  expect(
    within(popover)
      .getAllByRole('option')
      .map((option) => option.textContent?.trim()),
  ).toEqual(['Does not repeat', 'Daily', 'Every workday', 'Weekly', 'Monthly', 'Yearly'])
  await fireEvent.click(within(popover).getByRole('option', { name: 'Every workday' }))
  expect(within(popover).queryByRole('spinbutton', { name: 'Repeat every' })).toBeNull()
  expect(within(popover).queryByRole('group', { name: 'Repeat on' })).toBeNull()
  if (field) {
    await choose(popover, 'Ends', ends)
    await fireEvent.input(within(popover).getByLabelText(field[0]), {
      target: { value: field[1] },
    })
  }
  await fireEvent.input(within(popover).getByRole('textbox', { name: 'Title' }), {
    target: { value: 'Standup' },
  })
  await fireEvent.click(within(popover).getByRole('button', { name: /^Create/ }))
  await waitFor(() => expect(sent).toHaveLength(1))
  expect((sent[0][1].event as { recurrence: Recurrence }).recurrence).toEqual({
    ...WORKDAY_RULE,
    end,
  })
})

test.each([
  ['Every workday', 1, [1, 2, 3, 4, 5]],
  ['Weekly', 2, [1, 2, 3, 4, 5]],
  ['Weekly', 1, [1, 2, 3, 4]],
  ['Weekly', 1, [1, 2, 3, 4, 5, 6]],
] as const)('a Series reads as %s every %i on %j', async (shown, interval, weekdays) => {
  const { popover } = await openRepeating(
    { ...WORKDAY_RULE, interval, weekdays: [...weekdays] },
    shown,
  )
  expect(repeatShown(popover)).toContain(shown)
})

test('a workday Series saved with only a new title sends no repeat', async () => {
  const { popover, sent } = await openRepeating(WORKDAY_RULE, 'Every workday')
  await fireEvent.input(within(popover).getByRole('textbox', { name: 'Title' }), {
    target: { value: 'Daily standup' },
  })
  await saveAt(popover, /All/)
  await waitFor(() => expect(sent).toHaveLength(1))
  expect(sent[0][1].fields).toEqual({ title: 'Daily standup' })
})

test('a workday Series saved untouched closes and sends nothing', async () => {
  const { popover, sent } = await openRepeating(WORKDAY_RULE, 'Every workday')
  await fireEvent.click(within(popover).getByRole('button', { name: /^Save/ }))
  await waitFor(() => expect(screen.queryByRole('dialog', { name: 'Standup' })).toBeNull())
  expect(sent).toEqual([])
})

test('switching from every workday to weekly keeps Monday to Friday picked', async () => {
  const { popover, sent } = await openRepeating(WORKDAY_RULE, 'Every workday')
  await choose(popover, 'Repeat', 'Weekly')
  expect(pressedDays(popover)).toEqual(['Mon', 'Tue', 'Wed', 'Thu', 'Fri'])
  await fireEvent.click(within(popover).getByRole('button', { name: 'Fri' }))
  await saveAt(popover, /All/)
  await waitFor(() => expect(sent).toHaveLength(1))
  expect((sent[0][1].fields as EventFields).recurrence).toEqual({
    action: 'set',
    rule: { ...WORKDAY_RULE, weekdays: [1, 2, 3, 4] },
  })
})

test('every workday picked and left again starts weekly from its five days, each week', async () => {
  const { popover } = await openRepeating({ ...WORKDAY_RULE, interval: 3, weekdays: [2] }, 'Weekly')
  await choose(popover, 'Repeat', 'Every workday')
  await choose(popover, 'Repeat', 'Weekly')
  expect(pressedDays(popover)).toEqual(['Mon', 'Tue', 'Wed', 'Thu', 'Fri'])
  const interval = within(popover).getByRole('spinbutton', { name: 'Repeat every' })
  expect((interval as HTMLInputElement).value).toBe('1')
  // All five picked by hand is still Weekly until the Event is opened again.
  expect(repeatShown(popover)).toContain('Weekly')
})

test('a new Event on a Saturday cannot repeat every workday, and keeps its input', async () => {
  const sent = serve([])
  render(WeekView, { zone: 'UTC' })
  const popover = await openNewEvent()
  await fireEvent.input(within(popover).getByRole('textbox', { name: 'Title' }), {
    target: { value: 'Standup' },
  })
  await fireEvent.input(within(popover).getByLabelText('Day'), { target: { value: '2026-12-19' } })
  await choose(popover, 'Repeat', 'Every workday')
  await fireEvent.click(within(popover).getByRole('button', { name: /^Create/ }))
  expect((await within(popover).findByRole('alert')).textContent).toContain(WEEKEND_START)
  expect(sent).toEqual([])
  expect((within(popover).getByRole('textbox', { name: 'Title' }) as HTMLInputElement).value).toBe(
    'Standup',
  )
  expect(repeatShown(popover)).toContain('Every workday')
  // A workday then saves.
  await fireEvent.input(within(popover).getByLabelText('Day'), { target: { value: '2026-12-18' } })
  await fireEvent.click(within(popover).getByRole('button', { name: /^Create/ }))
  await waitFor(() => expect(sent).toHaveLength(1))
})

test('five workdays picked by hand cannot start on a Saturday either', async () => {
  const sent = serve([])
  render(WeekView, { zone: 'UTC' })
  const popover = await openNewEvent()
  await fireEvent.input(within(popover).getByRole('textbox', { name: 'Title' }), {
    target: { value: 'Standup' },
  })
  await fireEvent.input(within(popover).getByLabelText('Day'), { target: { value: '2026-12-19' } })
  await choose(popover, 'Repeat', 'Weekly')
  for (const name of ['Mon', 'Tue', 'Wed', 'Thu', 'Fri'])
    await fireEvent.click(within(popover).getByRole('button', { name }))
  expect(repeatShown(popover)).toContain('Weekly')
  await fireEvent.click(within(popover).getByRole('button', { name: /^Create/ }))
  expect((await within(popover).findByRole('alert')).textContent).toContain(WEEKEND_START)
  expect(sent).toEqual([])
})

test('a weekend start the core refuses reads the same, and keeps the popover open', async () => {
  const { popover } = await openRepeating({ ...WORKDAY_RULE, weekdays: [3] }, 'Weekly', {
    update_event: () => {
      throw { kind: 'validation', message: 'as the core says it', field: 'weekdays' }
    },
  })
  await choose(popover, 'Repeat', 'Every workday')
  await saveAt(popover, /All/)
  expect((await within(popover).findByRole('alert')).textContent?.trim()).toBe(WEEKEND_START)
  expect(repeatShown(popover)).toContain('Every workday')
})

test.each([
  ['All', /All/],
  ['This and following', /This and following/],
] as const)(
  'a workday Series moved by a whole week leaves its rule alone: %s',
  async (_, scope) => {
    // The end date moves along in the core; sent again, it would stay behind.
    const { popover, sent } = await openRepeating(
      { ...WORKDAY_RULE, end: { kind: 'until', date: '2026-12-18' } },
      'Every workday',
    )
    await fireEvent.input(within(popover).getByLabelText('Day'), {
      target: { value: '2026-12-23' },
    })
    await saveAt(popover, scope)
    await waitFor(() => expect(sent).toHaveLength(1))
    expect(sent[0][1].fields).toEqual({ start: '2026-12-23T09:00', end: '2026-12-23T10:00' })
  },
)

test.each([
  ['All', /All/, true],
  ['This and following', /This and following/, true],
  ['This one', /This one/, false],
] as const)('a workday Series moved to another day: %s', async (_, scope, sendsRule) => {
  const { popover, sent } = await openRepeating(WORKDAY_RULE, 'Every workday')
  await fireEvent.input(within(popover).getByLabelText('Day'), { target: { value: '2026-12-17' } })
  await saveAt(popover, scope)
  await waitFor(() => expect(sent).toHaveLength(1))
  const saved = sent[0][1].fields as EventFields
  expect(saved.start).toBe('2026-12-17T09:00')
  expect(saved.recurrence).toEqual(sendsRule ? { action: 'set', rule: WORKDAY_RULE } : undefined)
})

test.each([
  // 23:30 in New York shows at 05:30 the next day in Berlin: an hour later is
  // another day there, though the Day shown stays the same.
  ['a time past its own midnight', 'America/New_York', '2026-12-16', '06:30', true],
  // A new Day here that is still the same one there.
  ['a Day that is no other there', 'Pacific/Auckland', '2026-12-15', '23:30', false],
  // A zone the webview doesn't know is judged by the Day shown.
  ['an unknown zone, Day kept', 'Custom/Office', '2026-12-16', '06:30', false],
  ['an unknown zone, Day changed', 'Custom/Office', '2026-12-17', '05:30', true],
] as const)(
  'a workday Series is kept on its own clock: %s',
  async (_, zoneId, day, from, sendsRule) => {
    const at = (instantUtc: string) => ({ local: '2026-12-15T23:30:00', zoneId, instantUtc })
    const occurrence = timed('Standup', '2026-12-16T04:30:00Z', '2026-12-16T04:45:00Z', {
      id: { calendarId: 1, uid: 'Standup', recurrenceId: '20261215T233000' },
      isSeries: true,
      start: at('2026-12-16T04:30:00Z'),
      end: at('2026-12-16T04:45:00Z'),
    })
    const days = { all: WORKDAY_RULE.weekdays!, thisAndFollowing: WORKDAY_RULE.weekdays! }
    const sent = serve([occurrence], {
      get_occurrence: () =>
        aDetail(occurrence, {
          recurrence: {
            kind: 'editable',
            rule: WORKDAY_RULE,
            summary: aRepeat({}),
            effectiveWeekdays: days,
          },
        }),
    })
    render(WeekView, { zone: 'Europe/Berlin' })
    await screen.findByRole('article', { name: /Standup/ })
    const popover = await openFirst('Standup')
    await waitFor(() => expect(repeatShown(popover)).toContain('Every workday'))
    await fireEvent.input(within(popover).getByLabelText('Day'), { target: { value: day } })
    await setTime(popover, 'Start', from)
    await saveAt(popover, /All/)
    await waitFor(() => expect(sent).toHaveLength(1))
    expect((sent[0][1].fields as EventFields).recurrence).toEqual(
      sendsRule ? { action: 'set', rule: WORKDAY_RULE } : undefined,
    )
  },
)

/** Opens a weekly Series on a Wednesday, optionally picks a day, bumps the
 * interval and saves at `scope`: the weekday list is what the assertions
 * inspect. */
async function saveWeekly(
  scope: 'all' | 'thisAndFollowing',
  {
    editableWeekdays,
    pick,
    bumpInterval = true,
  }: { editableWeekdays?: number[]; pick?: string; bumpInterval?: boolean } = {},
) {
  const wednesday = timed('Weekly', '2026-12-16T09:00:00Z', '2026-12-16T10:00:00Z', {
    id: { calendarId: 1, uid: 'Weekly', recurrenceId: '20261216T090000Z' },
    isSeries: true,
  })
  const sent = serve([wednesday], {
    get_occurrence: () =>
      aDetail(wednesday, {
        recurrence: {
          kind: 'editable',
          rule: {
            freq: 'weekly',
            interval: 1,
            ...(editableWeekdays ? { weekdays: editableWeekdays } : {}),
            end: { kind: 'never' },
          },
          summary: aRepeat({}),
          effectiveWeekdays: editableWeekdays
            ? { all: editableWeekdays, thisAndFollowing: editableWeekdays }
            : { all: [3], thisAndFollowing: [3] },
        },
      }),
  })
  render(WeekView, { zone: 'UTC' })
  await screen.findByRole('article', { name: /Weekly/ })
  const popover = await openFirst('Weekly')
  await waitFor(() =>
    expect(within(popover).getByRole('combobox', { name: 'Repeat' }).textContent).toContain(
      'Weekly',
    ),
  )
  // The day is only hinted: the scope decides the real one.
  const wed = within(popover).getByRole('button', { name: 'Wed' })
  expect(wed.getAttribute('aria-pressed')).toBe(editableWeekdays?.includes(3) ? 'true' : 'false')
  if (editableWeekdays) {
    expect(within(popover).queryByText(/This and following uses this occurrence's day/)).toBeNull()
  } else {
    expect(within(popover).getByText(/All keeps the Series' day \(Wed\)/)).toBeTruthy()
    expect(
      within(popover).getByText(/This and following uses this occurrence's day \(Wed\)/),
    ).toBeTruthy()
  }
  if (pick) await fireEvent.click(within(popover).getByRole('button', { name: pick }))
  if (bumpInterval) {
    await fireEvent.input(within(popover).getByRole('spinbutton', { name: 'Repeat every' }), {
      target: { value: '2' },
    })
  }
  await fireEvent.click(within(popover).getByRole('button', { name: /^Save/ }))
  const prompt = await screen.findByRole('listbox', { name: /Save changes/ })
  if (scope === 'all') await fireEvent.click(within(prompt).getByRole('option', { name: /All/ }))
  else await fireEvent.keyDown(prompt, { key: 'Enter' })
  await waitFor(() => expect(sent).toHaveLength(1))
  return sent[0][1]
}

test('an untouched weekly day is left to the core and resolved by scope', async () => {
  const saved = await saveWeekly('all')
  expect((saved.fields as EventFields).recurrence).toEqual({
    action: 'set',
    rule: { freq: 'weekly', interval: 2, end: { kind: 'never' } },
  })
  expect(saved.scope).toBe('all')
})

test('an untouched weekly day saved for this and following is also left to the core', async () => {
  const saved = await saveWeekly('thisAndFollowing')
  expect((saved.fields as EventFields).recurrence).toEqual({
    action: 'set',
    rule: { freq: 'weekly', interval: 2, end: { kind: 'never' } },
  })
  expect(saved.scope).toBe('thisAndFollowing')
})

test('weekdays of a loaded rule are sent unchanged', async () => {
  const saved = await saveWeekly('all', { editableWeekdays: [1, 3] })
  expect((saved.fields as EventFields).recurrence).toEqual({
    action: 'set',
    rule: { freq: 'weekly', interval: 2, weekdays: [1, 3], end: { kind: 'never' } },
  })
})

test('picking only the start weekday still sends it', async () => {
  // The loaded rule has no weekday list; picking the day it already
  // implies is an explicit choice the change check must not swallow.
  const saved = await saveWeekly('all', { pick: 'Wed', bumpInterval: false })
  expect((saved.fields as EventFields).recurrence).toEqual({
    action: 'set',
    rule: { freq: 'weekly', interval: 1, weekdays: [3], end: { kind: 'never' } },
  })
})

test('moving the occurrence shifts the hinted weekdays with it', async () => {
  const wednesday = timed('Weekly', '2026-12-16T09:00:00Z', '2026-12-16T10:00:00Z', {
    id: { calendarId: 1, uid: 'Weekly', recurrenceId: '20261216T090000Z' },
    isSeries: true,
  })
  serve([wednesday], {
    get_occurrence: () =>
      aDetail(wednesday, {
        recurrence: {
          kind: 'editable',
          rule: { freq: 'weekly', interval: 1, end: { kind: 'never' } },
          summary: aRepeat({}),
          effectiveWeekdays: { all: [3], thisAndFollowing: [3] },
        },
      }),
  })
  render(WeekView, { zone: 'UTC' })
  await screen.findByRole('article', { name: /Weekly/ })
  const popover = await openFirst('Weekly')
  await waitFor(() =>
    expect(within(popover).getByRole('combobox', { name: 'Repeat' }).textContent).toContain(
      'Weekly',
    ),
  )
  expect(within(popover).getByText(/All keeps the Series' day \(Wed\)/)).toBeTruthy()
  // The Day field moves the DTSTART the save resolves from, so the hint
  // moves with it for both scopes.
  await fireEvent.input(within(popover).getByLabelText('Day'), {
    target: { value: '2026-12-17' },
  })
  expect(within(popover).getByText(/All keeps the Series' day \(Thu\)/)).toBeTruthy()
  expect(
    within(popover).getByText(/This and following uses this occurrence's day \(Thu\)/),
  ).toBeTruthy()
})

test('refusing to clear the last weekday is announced as a status', async () => {
  const weekly = timed('Weekly', '2026-12-16T09:00:00Z', '2026-12-16T10:00:00Z', {
    id: { calendarId: 1, uid: 'Weekly', recurrenceId: '20261216T090000Z' },
    isSeries: true,
  })
  serve([weekly], {
    get_occurrence: () =>
      aDetail(weekly, {
        recurrence: {
          kind: 'editable',
          rule: { freq: 'weekly', interval: 1, weekdays: [3], end: { kind: 'never' } },
          summary: aRepeat({}),
          effectiveWeekdays: { all: [3], thisAndFollowing: [3] },
        },
      }),
  })
  render(WeekView, { zone: 'UTC' })
  await screen.findByRole('article', { name: /Weekly/ })
  const popover = await openFirst('Weekly')
  await waitFor(() =>
    expect(within(popover).getByRole('combobox', { name: 'Repeat' }).textContent).toContain(
      'Weekly',
    ),
  )
  await fireEvent.click(within(popover).getByRole('button', { name: 'Wed' }))
  const note = within(popover).getByText(/Pick another day first/)
  expect(note.closest('[role=status]')).toBeTruthy()
})

test('a custom rule shows its summary and can be replaced or removed', async () => {
  const occurrence = standup()
  const sent = serve([occurrence], {
    get_occurrence: () =>
      aDetail(occurrence, {
        recurrence: {
          kind: 'custom',
          rule: null,
          summary: aRepeat(
            { unit: 'month', weekdays: [{ weekday: 1, ordinal: 2 }], count: 3 },
            { extraDates: 2, excludedDates: 1 },
          ),
          effectiveWeekdays: null,
        },
      }),
  })
  render(WeekView, { zone: 'UTC' })
  await screen.findByRole('article', { name: /Standup/ })
  const popover = await openFirst('Standup')
  expect(await within(popover).findByText(/Monthly on the 2nd Monday/)).toBeTruthy()
  expect(within(popover).getByRole('button', { name: 'Remove' })).toBeTruthy()
  // Replace opens the simple editor on a weekly baseline.
  await fireEvent.click(within(popover).getByRole('button', { name: 'Replace…' }))
  expect(within(popover).getByRole('combobox', { name: 'Repeat' }).textContent).toContain('Weekly')
  // Back to no repeat, which removes the rule.
  await choose(popover, 'Repeat', 'Does not repeat')
  await fireEvent.keyDown(within(popover).getByRole('textbox', { name: 'Title' }), {
    key: 'Enter',
  })
  await waitFor(() => expect(sent[0][1].fields).toEqual({ recurrence: { action: 'remove' } }))
})

test('the repeat UI goes by kind, never by the summary text', async () => {
  // A custom rule whose summary happens to read "Does not repeat": the old
  // summary comparison would have hidden it as no repeat at all.
  const occurrence = standup()
  serve([occurrence], {
    get_occurrence: () =>
      aDetail(occurrence, {
        recurrence: {
          kind: 'custom',
          rule: null,
          summary: aRepeat(),
          effectiveWeekdays: null,
        },
      }),
  })
  render(WeekView, { zone: 'UTC' })
  await screen.findByRole('article', { name: /Standup/ })
  const popover = await openFirst('Standup')
  expect(await within(popover).findByText('Does not repeat')).toBeTruthy()
  expect(within(popover).getByRole('button', { name: 'Replace…' })).toBeTruthy()
  expect(within(popover).queryByRole('combobox', { name: 'Repeat' })).toBeNull()
})

test('an Invitation shows its repeat as details, with no Repeat controls', async () => {
  const invite = standup({ isInvitation: true, readOnly: true })
  serve([invite], {
    get_occurrence: () =>
      aDetail(invite, {
        recurrence: {
          kind: 'custom',
          rule: null,
          summary: aRepeat({ count: 6 }),
          effectiveWeekdays: null,
        },
      }),
  })
  render(WeekView, { zone: 'UTC' })
  await screen.findByRole('article', { name: /Standup/ })
  const popover = await openFirst('Standup')
  expect(await within(popover).findByText(/Repeats: Weekly, 6 times/)).toBeTruthy()
  expect(within(popover).queryByRole('combobox', { name: 'Repeat' })).toBeNull()
})

test('an end date before the start keeps the popover open and says so', async () => {
  const sent = serve([])
  render(WeekView, { zone: 'UTC' })
  await screen.findByRole('button', { name: /W51/ })
  await drag(sizeGrid(), point(3, 13), point(3, 14.5))
  const popover = await screen.findByRole('dialog', { name: 'New Event' })
  await choose(popover, 'Repeat', 'Weekly')
  await choose(popover, 'Ends', 'On a date')
  await fireEvent.input(within(popover).getByLabelText('Repeat until'), {
    target: { value: '2026-12-15' },
  })
  await fireEvent.input(within(popover).getByRole('textbox', { name: 'Title' }), {
    target: { value: 'Standup' },
  })
  // Enter saves without the form's native validation, which the date
  // input's min would stop first.
  await fireEvent.keyDown(within(popover).getByRole('textbox', { name: 'Title' }), {
    key: 'Enter',
  })
  expect((await within(popover).findByRole('alert')).textContent).toContain(
    "The repeat can't end before it starts",
  )
  expect(screen.getByRole('dialog', { name: 'New Event' })).toBeTruthy()
  expect(sent).toEqual([])
})

test('an end date before a split tail keeps the popover open', async () => {
  const weekly = timed('Weekly', '2026-12-16T09:00:00Z', '2026-12-16T10:00:00Z', {
    id: { calendarId: 1, uid: 'Weekly', recurrenceId: '20261216T090000Z' },
    isSeries: true,
  })
  const sent = serve([weekly], {
    get_occurrence: () =>
      aDetail(weekly, {
        recurrence: {
          kind: 'editable',
          rule: { freq: 'weekly', interval: 1, end: { kind: 'never' } },
          summary: aRepeat({}),
          effectiveWeekdays: { all: [3], thisAndFollowing: [3] },
        },
      }),
  })
  render(WeekView, { zone: 'UTC' })
  await screen.findByRole('article', { name: /Weekly/ })
  const popover = await openFirst('Weekly')
  await waitFor(() =>
    expect(within(popover).getByRole('combobox', { name: 'Repeat' }).textContent).toContain(
      'Weekly',
    ),
  )
  await choose(popover, 'Ends', 'On a date')
  await fireEvent.input(within(popover).getByLabelText('Repeat until'), {
    target: { value: '2026-12-15' },
  })
  const title = within(popover).getByRole('textbox', { name: 'Title' })
  await fireEvent.input(title, { target: { value: 'Renamed' } })
  await fireEvent.keyDown(title, { key: 'Enter' })
  const scope = await screen.findByRole('listbox', { name: /Save changes/ })
  // This and following is preselected; the tail starts at this Occurrence.
  await fireEvent.keyDown(scope, { key: 'Enter' })
  expect((await within(popover).findByRole('alert')).textContent).toContain(
    "The repeat can't end before it starts",
  )
  expect(sent).toEqual([])
})

// ── On-demand AI spelling (#339) ─────────────────────────────────────────

test('the Event editor offers no AI spelling button without a local model', async () => {
  serve([standup()])
  render(WeekView, { zone: 'UTC' })
  await screen.findByRole('article', { name: /Standup/ })
  const popover = await openFirst('Standup')
  // The availability ask resolves in a microtask: let it, then look.
  await new Promise((resolve) => setTimeout(resolve))
  expect(within(popover).queryByRole('button', { name: /spelling with AI/ })).toBeNull()
})

test('the Event editor checks a field with the model only when its AI button is pressed', async () => {
  const sent = serve([standup()], {
    spell_model_enabled: () => true,
    check_spelling: () => [{ start: 0, end: 7, replacement: 'Meeting' }],
    get_occurrence: () => aDetail(standup(), { location: 'Room 1' }),
  })
  render(WeekView, { zone: 'UTC' })
  await screen.findByRole('article', { name: /Standup/ })
  const popover = await openFirst('Standup')
  const title = within(popover).getByRole('textbox', { name: 'Title' }) as HTMLInputElement
  await waitFor(() => expect(title.value).toBe('Standup'))
  // Title, location and description: one button each, each named for its field.
  const buttons = await within(popover).findAllByRole('button', { name: /spelling with AI/ })
  expect(buttons.map((button) => button.getAttribute('aria-label'))).toEqual([
    'Check Title spelling with AI',
    'Check Location spelling with AI',
    'Check Description spelling with AI',
  ])

  // Typing alone never asks: no debounce, no background request. The fake
  // clock runs past the old debounce, so a reintroduced one would show.
  vi.useFakeTimers({ toFake: ['setTimeout', 'clearTimeout'] })
  await fireEvent.input(title, { target: { value: 'Meating' } })
  await vi.advanceTimersByTimeAsync(1_000)
  expect(sent.filter(([cmd]) => cmd === 'check_spelling')).toEqual([])
  vi.useRealTimers()

  const field = title.closest('.spell-field') as HTMLElement
  await fireEvent.click(within(field).getByRole('button', { name: 'Check Title spelling with AI' }))
  await waitFor(() =>
    expect(sent.filter(([cmd]) => cmd === 'check_spelling')).toEqual([
      ['check_spelling', { text: 'Meating' }],
    ]),
  )

  // The model's suggestion joins the menu and replaces exactly its span.
  await fireEvent.click(title)
  const menu = field.querySelector('.spell-menu') as HTMLElement
  const option = await within(menu).findByRole('option', { name: 'Meeting' })
  await fireEvent.click(option)
  expect(title.value).toBe('Meeting')
  // Accepting only edits the field: nothing was saved or booked.
  expect(sent.filter(([cmd]) => cmd !== 'check_spelling')).toEqual([])
})

test('the Event editor discards a late AI answer for text that has changed', async () => {
  const answers: ((answer: unknown) => void)[] = []
  serve([standup()], {
    spell_model_enabled: () => true,
    check_spelling: () => new Promise((resolve) => answers.push(resolve)),
    get_occurrence: () => aDetail(standup(), { location: 'Room 1' }),
  })
  render(WeekView, { zone: 'UTC' })
  await screen.findByRole('article', { name: /Standup/ })
  const popover = await openFirst('Standup')
  const title = within(popover).getByRole('textbox', { name: 'Title' }) as HTMLInputElement
  await waitFor(() => expect(title.value).toBe('Standup'))
  await fireEvent.input(title, { target: { value: 'Meating' } })

  const field = title.closest('.spell-field') as HTMLElement
  const button = await within(field).findByRole('button', { name: 'Check Title spelling with AI' })
  await fireEvent.click(button)
  await waitFor(() => expect(answers).toHaveLength(1))

  // The user keeps typing before the model answers.
  await fireEvent.input(title, { target: { value: 'Meeting notes' } })
  answers[0]([{ start: 0, end: 7, replacement: 'Old' }])
  await waitFor(() => expect(button.getAttribute('aria-busy')).toBeNull())

  // Put the caret inside the stale span (0–7): a click elsewhere would open
  // no menu at all, and the assertion would pass even if `Old` was kept.
  title.setSelectionRange(4, 4)
  await fireEvent.click(title)
  const menu = field.querySelector('.spell-menu') as HTMLElement
  expect(within(menu).queryByRole('option', { name: 'Old' })).toBeNull()
})

test('the Event editor keeps its dictionary flags when the model does not answer', async () => {
  const answers: ((answer: unknown) => void)[] = []
  const checked: string[] = []
  serve([standup()], {
    spell_model_enabled: () => true,
    check_spelling: (args: Args) => {
      checked.push((args as { text: string }).text)
      return new Promise((resolve) => answers.push(resolve))
    },
    get_occurrence: () => aDetail(standup(), { location: 'Room 1' }),
  })
  render(WeekView, { zone: 'UTC' })
  await screen.findByRole('article', { name: /Standup/ })
  const popover = await openFirst('Standup')
  const title = within(popover).getByRole('textbox', { name: 'Title' }) as HTMLInputElement
  await waitFor(() => expect(title.value).toBe('Standup'))
  await fireEvent.input(title, { target: { value: 'Meating' } })

  const field = title.closest('.spell-field') as HTMLElement
  const button = await within(field).findByRole('button', { name: 'Check Title spelling with AI' })
  await fireEvent.click(button)
  // The press really asked, for the whole field, and waits for the answer.
  await waitFor(() => expect(checked).toEqual(['Meating']))
  expect(button.getAttribute('aria-busy')).toBe('true')
  answers[0](null)
  await waitFor(() => expect(button.getAttribute('aria-busy')).toBeNull())
  // The dictionary's underline is still there, with no error shown.
  expect([...field.querySelectorAll('.spell-flag')].map((flag) => flag.textContent)).toEqual([
    'Meating',
  ])
  expect(within(popover).queryByRole('alert')).toBeNull()
})

test("a read-only Event lists the Reminders that will fire, marking its Calendar's", async () => {
  const occurrence = standup({ readOnly: true, calendarReadOnly: true })
  serve([occurrence], {
    get_occurrence: () =>
      aDetail(occurrence, {
        reminderPlan: [{ minutes: 10, fromCalendar: true }],
      }),
  })
  render(WeekView, { zone: 'UTC' })
  await screen.findByRole('article', { name: /Standup/ })
  const popover = await openFirst('Standup')
  const list = await within(popover).findByRole('list', { name: 'Reminders' })
  expect(within(list).getByText('10 min')).toBeTruthy()
  expect(within(list).getByText('from Calendar')).toBeTruthy()
  // Nothing is editable from here.
  expect(within(popover).queryByRole('button', { name: 'Save reminders' })).toBeNull()
})

/** A meeting the user runs, with one failed and one answered Invitation. */
const hostedDetail = (occurrence: OccurrenceView) =>
  aDetail(occurrence, {
    organizer: { email: 'me@example.com', name: 'Me', isMe: true },
    attendees: [
      {
        email: 'ann@example.com',
        name: 'Ann',
        role: 'optional',
        partstat: 'accepted',
        delivery: 'delivered',
        isMe: false,
      },
      {
        email: 'bob@example.com',
        name: null,
        role: 'required',
        partstat: 'needsAction',
        delivery: 'failed',
        isMe: false,
      },
    ],
  })

async function openHosted(more: Partial<OccurrenceView> = {}) {
  const hosted = standup(more)
  const sent = serve([hosted], { get_occurrence: () => hostedDetail(hosted) })
  render(WeekView, { zone: 'UTC' })
  await screen.findByRole('article', { name: /Standup/ })
  await fireEvent.keyDown(window, { key: 'Tab' })
  await fireEvent.keyDown(window, { key: 'Enter' })
  const popover = await screen.findByRole('dialog', { name: 'Standup' })
  await within(popover).findByRole('list', { name: 'Attendees' })
  return { hosted, sent, popover }
}

test('the organizer sees every answer and delivery, and can retry a failed one', async () => {
  const { hosted, sent, popover } = await openHosted()
  const [ann, bob] = within(within(popover).getByRole('list', { name: 'Attendees' })).getAllByRole(
    'listitem',
  )
  expect(ann.textContent).toContain('Ann <ann@example.com>')
  // The role is shown once, by the control that edits it, not also in the
  // server summary.
  expect(ann.textContent).toContain('accepted, delivered')
  expect(ann.textContent?.match(/optional/g)).toHaveLength(1)
  expect(within(ann).queryByRole('button', { name: /Retry the Invitation/ })).toBeNull()
  expect(bob.textContent).toContain('no answer yet, not delivered')
  await fireEvent.click(
    within(bob).getByRole('button', { name: 'Retry the Invitation to bob@example.com' }),
  )
  await waitFor(() =>
    expect(sent).toEqual([
      ['retry_invitation', { id: hosted.id, address: 'bob@example.com', displayZone: 'UTC' }],
    ]),
  )
  expect(document.activeElement).toBe(
    within(popover).getByRole('combobox', { name: 'Add attendee' }),
  )
})

test('the organizer adds and removes attendees by keyboard, keeping the others', async () => {
  const { sent, popover } = await openHosted()
  const input = within(popover).getByRole('combobox', { name: 'Add attendee' })
  // Backspace on the empty field removes the last one.
  await fireEvent.keyDown(input, { key: 'Backspace' })
  await fireEvent.input(input, { target: { value: 'Cy Lee <cy@example.com>' } })
  await fireEvent.keyDown(input, { key: 'Enter' })
  // The same person twice is one attendee.
  await fireEvent.input(input, { target: { value: 'ANN@example.com' } })
  await fireEvent.keyDown(input, { key: ',' })
  // What is typed when saving counts too.
  await fireEvent.input(input, { target: { value: 'dee@example.com' } })
  await fireEvent.click(within(popover).getByRole('button', { name: /^Save/ }))
  await waitFor(() => expect(sent).toHaveLength(1))
  expect(sent[0][0]).toBe('update_event')
  expect(sent[0][1].fields).toEqual({
    attendees: {
      before: [
        { address: 'ann@example.com', name: 'Ann', role: 'optional' },
        { address: 'bob@example.com', name: null, role: 'required' },
      ],
      after: [
        { address: 'ann@example.com', name: 'Ann', role: 'optional' },
        { address: 'cy@example.com', name: 'Cy Lee', role: 'required' },
        { address: 'dee@example.com', name: null, role: 'required' },
      ],
    },
  })
})

test('an added attendee is required until marked optional', async () => {
  const { sent, popover } = await openHosted()
  const input = within(popover).getByRole('combobox', { name: 'Add attendee' })
  await fireEvent.input(input, { target: { value: 'cy@example.com' } })
  await fireEvent.keyDown(input, { key: 'Enter' })
  const required = within(popover).getByRole('button', { name: 'cy@example.com: required' })
  expect(required.getAttribute('aria-pressed')).toBe('false')
  expect(required.classList.contains('chosen')).toBe(false)
  await fireEvent.click(required)
  const optional = within(popover).getByRole('button', { name: 'cy@example.com: optional' })
  expect(optional.getAttribute('aria-pressed')).toBe('true')
  expect(optional.classList.contains('chosen')).toBe(true)
  // The keyboard stays where it was: the toggle is not replaced by the field.
  optional.focus()
  await fireEvent.click(optional)
  const again = within(popover).getByRole('button', { name: 'cy@example.com: required' })
  expect(document.activeElement).toBe(again)
  await fireEvent.click(again)
  await fireEvent.click(within(popover).getByRole('button', { name: /^Save/ }))
  await waitFor(() => expect(sent).toHaveLength(1))
  expect(sent[0][1].fields).toMatchObject({
    attendees: {
      after: [
        { address: 'ann@example.com', role: 'optional' },
        { address: 'bob@example.com', role: 'required' },
        { address: 'cy@example.com', role: 'optional' },
      ],
    },
  })
})

test('switching an attendee back before saving leaves nothing to save', async () => {
  const { sent, popover } = await openHosted()
  await fireEvent.click(within(popover).getByRole('button', { name: 'bob@example.com: required' }))
  await fireEvent.click(within(popover).getByRole('button', { name: 'bob@example.com: optional' }))
  await fireEvent.click(within(popover).getByRole('button', { name: /^Save/ }))
  await waitFor(() => expect(screen.queryByRole('dialog')).toBeNull())
  expect(sent).toEqual([])
})

test('a chair or informed attendee shows its role but cannot be switched', async () => {
  const hosted = standup()
  const detail = aDetail(hosted, {
    organizer: { email: 'me@example.com', name: 'Me', isMe: true },
    attendees: [
      {
        email: 'chair@example.com',
        name: null,
        role: 'chair',
        partstat: 'accepted',
        delivery: 'delivered',
        isMe: false,
      },
    ],
  })
  serve([hosted], { get_occurrence: () => detail })
  render(WeekView, { zone: 'UTC' })
  await screen.findByRole('article', { name: /Standup/ })
  const popover = await openFirst('Standup')
  const list = await within(popover).findByRole('list', { name: 'Attendees' })
  // The role itself, not just the address that happens to contain it.
  expect(within(list).getByText('chair')).toBeTruthy()
  expect(
    within(list).queryByRole('button', { name: /chair@example.com: (required|optional)/ }),
  ).toBeNull()
})

test('an attendee added again with another name or role is a change', async () => {
  const { sent, popover } = await openHosted()
  const input = within(popover).getByRole('combobox', { name: 'Add attendee' })
  await fireEvent.keyDown(input, { key: 'Backspace' })
  await fireEvent.input(input, { target: { value: 'Bob Ray <bob@example.com>' } })
  await fireEvent.click(within(popover).getByRole('button', { name: /^Save/ }))
  await waitFor(() => expect(sent).toHaveLength(1))
  expect(sent[0][1].fields).toMatchObject({
    attendees: { after: [{ name: 'Ann' }, { address: 'bob@example.com', name: 'Bob Ray' }] },
  })
})

const period = (start: string, end: string): BusyPeriod => ({
  start,
  end,
  startUtc: `${start}:00Z`,
  endUtc: `${end}:00Z`,
})

const availability = (
  address: string,
  busy: [string, string][],
  more: Partial<AttendeeAvailability> = {},
): AttendeeAvailability => ({
  address,
  name: null,
  busy: busy.map(([start, end]) => ({
    start,
    end,
    startUtc: `${start}:00Z`,
    endUtc: `${end}:00Z`,
  })),
  unknown: null,
  required: true,
  ...more,
})

async function openFinder(view: FreeBusyView) {
  const hosted = standup({ end: zoned('2026-12-16T10:00:00Z') })
  const sent = serve([hosted], {
    get_occurrence: () => hostedDetail(hosted),
    get_free_busy: () => view,
  })
  render(WeekView, { zone: 'UTC' })
  await screen.findByRole('article', { name: /Standup/ })
  await fireEvent.keyDown(window, { key: 'Tab' })
  await fireEvent.keyDown(window, { key: 'Enter' })
  const popover = await screen.findByRole('dialog', { name: 'Standup' })
  await within(popover).findByRole('list', { name: 'Attendees' })
  await fireEvent.click(within(popover).getByRole('button', { name: 'Find a time…' }))
  return { sent, popover }
}

test('the finder button toggles the finder and never steals the keyboard', async () => {
  const { popover } = await openFinder({
    own: [],
    attendees: [availability('bob@example.com', [], { name: 'Bob' })],
    from: '2026-12-16T00:00',
    to: '2026-12-23T00:00',
    unavailable: null,
  })
  const finder = within(popover).getByRole('region', { name: 'Find a time' })
  // Opened from the attendee editor: the section does not take focus.
  expect(document.activeElement).not.toBe(finder)
  const button = within(popover).getByRole('button', { name: 'Find a time…' })
  expect(button.getAttribute('aria-expanded')).toBe('true')
  expect(button.getAttribute('aria-controls')).toBe('find-a-time')
  await fireEvent.click(button)
  expect(within(popover).queryByRole('region', { name: 'Find a time' })).toBeNull()
  expect(button.getAttribute('aria-expanded')).toBe('false')
  expect(button.getAttribute('aria-controls')).toBeNull()
})

test('the palette finder takes the keyboard into it', async () => {
  const hosted = standup({ end: zoned('2026-12-16T10:00:00Z') })
  serve([hosted], {
    get_occurrence: () => hostedDetail(hosted),
    get_free_busy: () => ({
      own: [],
      attendees: [],
      from: '2026-12-16T00:00',
      to: '2026-12-23T00:00',
      unavailable: null,
    }),
  })
  render(WeekView, { zone: 'UTC' })
  await screen.findByRole('article', { name: /Standup/ })
  await fireEvent.keyDown(window, { key: 'Tab' })
  await fireEvent.keyDown(window, { key: 'k', ctrlKey: true })
  await fireEvent.click(await screen.findByRole('option', { name: /Find a time for “Standup”/ }))
  const finder = await screen.findByRole('region', { name: 'Find a time' })
  await waitFor(() => expect(document.activeElement).toBe(finder))
})

test('the finder shows each attendee’s busy time and never shows unknown as free', async () => {
  const { sent, popover } = await openFinder({
    own: [period('2026-12-16T08:00', '2026-12-16T09:00')],
    attendees: [
      availability('ann@example.com', [['2026-12-16T09:00', '2026-12-16T10:00']], {
        name: 'Ann',
        required: false,
      }),
      availability('bob@example.com', [], {
        unknown: 'the server gave no answer for this attendee',
      }),
    ],
    from: '2026-12-16T00:00',
    to: '2026-12-23T00:00',
    unavailable: null,
  })
  // The button says the finder is open, and what it controls.
  const toggle = within(popover).getByRole('button', { name: 'Find a time…' })
  expect(toggle.getAttribute('aria-expanded')).toBe('true')
  expect(toggle.getAttribute('aria-controls')).toBe('find-a-time')
  const mine = await within(popover).findByRole('group', { name: /^You/ })
  expect(mine.getAttribute('aria-label')).toContain('busy 08:00–09:00')
  const ann = within(popover).getByRole('group', { name: /^Ann/ })
  expect(ann.getAttribute('aria-label')).toContain('(ann@example.com)')
  expect(ann.getAttribute('aria-label')).toContain('busy 09:00–10:00')
  const bob = within(popover).getByRole('group', { name: /^bob@example.com/ })
  expect(bob.getAttribute('aria-label')).toContain('availability unknown')
  expect(bob.getAttribute('aria-label')).not.toContain('free')
  expect(bob.textContent).toContain('?')
  // Only the user's own server is asked, about the attendees in the form.
  const call = sent.find(([command]) => command === 'get_free_busy')
  expect(call?.[1]).toMatchObject({
    calendarId: 1,
    displayZone: 'UTC',
    from: '2026-12-16T00:00',
    to: '2026-12-23T00:00',
  })
  expect((call?.[1].attendees as { address: string }[]).map((one) => one.address)).toEqual([
    'ann@example.com',
    'bob@example.com',
  ])
})

test('next free time respects required attendees and the user’s own Events', async () => {
  const { popover } = await openFinder({
    own: [period('2026-12-16T09:00', '2026-12-16T11:00')],
    attendees: [
      availability('ann@example.com', [['2026-12-16T11:00', '2026-12-16T12:00']], {
        name: 'Ann',
        required: false,
      }),
      availability('bob@example.com', [['2026-12-16T09:00', '2026-12-16T11:00']], {
        name: 'Bob',
      }),
    ],
    from: '2026-12-16T00:00',
    to: '2026-12-23T00:00',
    unavailable: null,
  })
  await fireEvent.click(within(popover).getByRole('button', { name: 'Next free' }))
  // 11:00 is free for Bob and the user; Ann is optional, so she doesn't block.
  expect(within(popover).getByRole('button', { name: 'Use 11:00–12:00' })).toBeTruthy()
})

test('taking a time over fills the form and sends nothing until Save', async () => {
  const { sent, popover } = await openFinder({
    own: [period('2026-12-16T09:00', '2026-12-16T11:00')],
    attendees: [availability('bob@example.com', [], { name: 'Bob' })],
    from: '2026-12-16T00:00',
    to: '2026-12-23T00:00',
    unavailable: null,
  })
  await fireEvent.click(within(popover).getByRole('button', { name: 'Next free' }))
  await fireEvent.click(within(popover).getByRole('button', { name: /^Use / }))
  expect(within(popover).getByRole('button', { name: /^Start/ }).textContent).toContain('11:00')
  expect(within(popover).getByRole('button', { name: /^End/ }).textContent).toContain('12:00')
  expect(sent.filter(([command]) => command === 'update_event')).toEqual([])
  await fireEvent.click(within(popover).getByRole('button', { name: /^Save/ }))
  await waitFor(() =>
    expect(sent).toContainEqual([
      'update_event',
      expect.objectContaining({
        fields: expect.objectContaining({ start: '2026-12-16T11:00', end: '2026-12-16T12:00' }),
      }),
    ]),
  )
})

test('an unavailable server leaves the finder usable and says what is missing', async () => {
  const { popover } = await openFinder({
    own: [],
    attendees: [
      availability('ann@example.com', [], { unknown: 'offline' }),
      availability('bob@example.com', [], { unknown: 'offline' }),
    ],
    from: '2026-12-16T00:00',
    to: '2026-12-23T00:00',
    unavailable: 'the server didn’t answer (offline or timed out)',
  })
  expect(popover.textContent).toContain('the server didn’t answer')
  // Every row is unknown, and each still says so in words.
  for (const address of ['ann@example.com', 'bob@example.com']) {
    const row = within(popover).getByRole('group', { name: new RegExp(`^${address}`) })
    expect(row.getAttribute('aria-label')).toContain('availability unknown')
  }
  // Still usable: the buttons are there, and taking the planned time works.
  expect(within(popover).getByRole('button', { name: /^Use / })).toBeTruthy()
  await fireEvent.click(within(popover).getByRole('button', { name: 'Next free' }))
  // Nothing could be checked, so the found time is possible, not free.
  const finder = within(popover).getByRole('region', { name: 'Find a time' })
  expect(within(finder).getByRole('status').textContent).toContain(
    'Possible time (availability unknown)',
  )
})

test('Escape in the finder closes only the finder, not the popover', async () => {
  const { popover } = await openFinder({
    own: [],
    attendees: [availability('bob@example.com', [], { name: 'Bob' })],
    from: '2026-12-16T00:00',
    to: '2026-12-23T00:00',
    unavailable: null,
  })
  const finder = within(popover).getByRole('region', { name: 'Find a time' })
  await fireEvent.keyDown(finder, { key: 'Escape' })
  expect(within(popover).queryByRole('region', { name: 'Find a time' })).toBeNull()
  expect(screen.getByRole('dialog', { name: 'Standup' })).toBeTruthy()
  // Reopened from the button, the keyboard stays there: Escape still leaves
  // only the finder.
  const button = within(popover).getByRole('button', { name: 'Find a time…' })
  await fireEvent.click(button)
  expect(within(popover).getByRole('region', { name: 'Find a time' })).toBeTruthy()
  await fireEvent.keyDown(button, { key: 'Escape' })
  expect(within(popover).queryByRole('region', { name: 'Find a time' })).toBeNull()
  expect(screen.getByRole('dialog', { name: 'Standup' })).toBeTruthy()
  // A second Escape now reaches the form and closes it.
  await fireEvent.keyDown(button, { key: 'Escape' })
  await waitFor(() => expect(screen.queryByRole('dialog', { name: 'Standup' })).toBeNull())
})

test('a comma in a name is part of it, one after an address ends it', async () => {
  const { popover } = await openHosted()
  const input = within(popover).getByRole('combobox', { name: 'Add attendee' }) as HTMLInputElement
  const comma = async (value: string) => {
    await fireEvent.input(input, { target: { value } })
    return !(await fireEvent.keyDown(input, { key: ',' }))
  }
  expect(await comma('Lee')).toBe(false)
  expect(within(popover).queryByRole('alert')).toBeNull()
  expect(await comma('Lee, Cy <cy@example.com>')).toBe(true)
  expect(within(popover).getByRole('list', { name: 'Attendees' }).textContent).toContain('Lee, Cy')
})

test('adding the first attendee takes back a Calendar chosen before', async () => {
  const event = standup()
  const calendars = [aCalendar({ id: 1, name: 'Work' }), aCalendar({ id: 2, name: 'Home' })]
  const sent = serve([event], { list_calendars: calendars })
  render(WeekView, { zone: 'UTC' })
  await screen.findByRole('article', { name: /Standup/ })
  await fireEvent.keyDown(window, { key: 'Tab' })
  await fireEvent.keyDown(window, { key: 'Enter' })
  const popover = await screen.findByRole('dialog', { name: 'Standup' })
  const picker = within(popover).getByRole('combobox', { name: 'Calendar' })
  await fireEvent.click(picker)
  await fireEvent.click(within(popover).getByRole('option', { name: 'Home' }))
  const input = await within(popover).findByRole('combobox', { name: 'Add attendee' })
  await fireEvent.input(input, { target: { value: 'cy@example.com' } })
  await fireEvent.keyDown(input, { key: 'Enter' })
  expect(picker.textContent).toContain('Work')
  await fireEvent.click(within(popover).getByRole('button', { name: /^Save/ }))
  await waitFor(() => expect(sent).toHaveLength(1))
  expect(Object.keys(sent[0][1].fields as object)).toEqual(['attendees'])
})

test('a removed attendee leaves the focus in the field', async () => {
  const { popover } = await openHosted()
  await fireEvent.click(
    within(popover).getByRole('button', { name: 'Remove attendee ann@example.com' }),
  )
  expect(document.activeElement).toBe(
    within(popover).getByRole('combobox', { name: 'Add attendee' }),
  )
  expect(within(popover).queryByText(/ann@example.com/)).toBeNull()
})

test('something that is no address keeps the popover open and says so', async () => {
  const { sent, popover } = await openHosted()
  const input = within(popover).getByRole('combobox', { name: 'Add attendee' })
  await fireEvent.input(input, { target: { value: 'the whole team' } })
  await fireEvent.click(within(popover).getByRole('button', { name: /^Save/ }))
  expect(within(popover).getByRole('alert').textContent).toContain('is not an email address')
  expect((input as HTMLInputElement).value).toBe('the whole team')
  expect(input.getAttribute('aria-invalid')).toBe('true')
  expect(input.getAttribute('aria-describedby')).toBe(within(popover).getByRole('alert').id)
  expect(sent).toEqual([])
})

test('changing the attendees of a Series asks for the scope', async () => {
  const { sent, popover } = await openHosted({
    isSeries: true,
    id: { calendarId: 1, uid: 'Standup', recurrenceId: '20261216T090000Z' },
  })
  await fireEvent.click(
    within(popover).getByRole('button', { name: 'Remove attendee bob@example.com' }),
  )
  await fireEvent.click(within(popover).getByRole('button', { name: /^Save/ }))
  await fireEvent.click(await screen.findByRole('option', { name: /^This one/ }))
  await waitFor(() => expect(sent).toHaveLength(1))
  expect(sent[0][1]).toMatchObject({
    scope: 'thisOne',
    fields: { attendees: { after: [{ address: 'ann@example.com' }] } },
  })
})

test('an Event with attendees offers no other Calendar', async () => {
  const hosted = standup()
  const calendars = [aCalendar({ id: 1, name: 'Work' }), aCalendar({ id: 2, name: 'Home' })]
  serve([hosted], { get_occurrence: () => hostedDetail(hosted), list_calendars: calendars })
  render(WeekView, { zone: 'UTC' })
  await screen.findByRole('article', { name: /Standup/ })
  await fireEvent.keyDown(window, { key: 'Tab' })
  await fireEvent.keyDown(window, { key: 'Enter' })
  const popover = await screen.findByRole('dialog', { name: 'Standup' })
  await within(popover).findByRole('list', { name: 'Attendees' })
  await fireEvent.click(within(popover).getByRole('combobox', { name: 'Calendar' }))
  const list = within(popover).getByRole('listbox', { name: 'Calendar' })
  const offered = within(list).getAllByRole('option')
  expect(offered.map((option) => option.textContent?.trim())).toEqual(['Work'])
  expect(popover.textContent).toContain("can't move to another Calendar")
})

test('the palette opens an Event at its attendees', async () => {
  const hosted = standup()
  serve([hosted], {
    get_occurrence: () => hostedDetail(hosted),
    list_attendee_suggestions: () => [
      { email: 'ANN@example.com', name: 'Ann' },
      { email: 'cy@example.com', name: 'Cy Fox' },
    ],
  })
  render(WeekView, { zone: 'UTC' })
  await screen.findByRole('article', { name: /Standup/ })
  await fireEvent.keyDown(window, { key: 'Tab' })
  await fireEvent.keyDown(window, { key: 'k', ctrlKey: true })
  await fireEvent.click(await screen.findByRole('option', { name: /Attendees of “Standup”/ }))
  const input = await screen.findByRole('combobox', { name: 'Add attendee' })
  await waitFor(() => expect(document.activeElement).toBe(input))
  // Its suggestions are there at once, without the people already invited.
  const list = await screen.findByRole('listbox', { name: 'Attendee suggestions' })
  expect(
    within(list)
      .getAllByRole('option')
      .map((option) => option.textContent?.trim()),
  ).toEqual(['Cy Fox <cy@example.com>'])
})

test('the palette finder says to add an attendee when there is none', async () => {
  serve([standup()])
  render(WeekView, { zone: 'UTC' })
  await screen.findByRole('article', { name: /Standup/ })
  await fireEvent.keyDown(window, { key: 'Tab' })
  await fireEvent.keyDown(window, { key: 'k', ctrlKey: true })
  await fireEvent.click(await screen.findByRole('option', { name: /Find a time for “Standup”/ }))
  expect(await screen.findByText('Add an attendee to find a time.')).toBeTruthy()
})

test('the palette falls back to the title where nobody can be invited', async () => {
  const theirs = standup()
  serve([theirs], {
    get_occurrence: () => ({
      ...hostedDetail(theirs),
      organizer: { name: null, email: 'boss@example.com', isMe: false },
      attendees: [],
    }),
  })
  render(WeekView, { zone: 'UTC' })
  await screen.findByRole('article', { name: /Standup/ })
  await fireEvent.keyDown(window, { key: 'Tab' })
  await fireEvent.keyDown(window, { key: 'k', ctrlKey: true })
  await fireEvent.click(await screen.findByRole('option', { name: /Attendees of “Standup”/ }))
  const title = await screen.findByRole('textbox', { name: 'Title' })
  await waitFor(() => expect(document.activeElement).toBe(title))
  expect(screen.queryByRole('combobox', { name: 'Add attendee' })).toBeNull()
})

test('a new Event invites the attendees typed for it', async () => {
  const sent = serve([])
  render(WeekView, { zone: 'UTC' })
  await screen.findByRole('button', { name: /W51/ })
  await drag(sizeGrid(), point(3, 13), point(3, 14.5))
  const popover = await screen.findByRole('dialog', { name: 'New Event' })
  await fireEvent.input(within(popover).getByRole('textbox', { name: 'Title' }), {
    target: { value: 'Kick-off' },
  })
  await fireEvent.input(within(popover).getByRole('combobox', { name: 'Add attendee' }), {
    target: { value: 'ann@example.com' },
  })
  await fireEvent.click(within(popover).getByRole('button', { name: /^Create/ }))
  await waitFor(() => expect(sent).toHaveLength(1))
  expect(sent[0]).toMatchObject([
    'create_event',
    { event: { attendees: [{ address: 'ann@example.com', name: null, role: 'required' }] } },
  ])
})

test.each([
  ['name and address', 'Boss', 'Organized by Boss <boss@example.com>'],
  ['address alone when nameless', null, 'Organized by boss@example.com'],
])('an Invitation shows its organizer by %s', async (_, name, line) => {
  const invite = standup({ isInvitation: true, readOnly: true })
  serve([invite], {
    get_occurrence: () => ({
      ...hostedDetail(invite),
      organizer: { email: 'boss@example.com', name, isMe: false },
    }),
  })
  render(WeekView, { zone: 'UTC' })
  const popover = await openInvitation('Standup')
  expect(await within(popover).findByText(line)).toBeTruthy()
})

test('an Event without an organizer shows no organizer line', async () => {
  const invite = standup({ isInvitation: true, readOnly: true })
  serve([invite], {
    get_occurrence: () => ({ ...hostedDetail(invite), organizer: null }),
  })
  render(WeekView, { zone: 'UTC' })
  const popover = await openInvitation('Standup')
  await within(popover).findByRole('list', { name: 'Attendees' })
  expect(within(popover).queryByText(/Organized by/)).toBeNull()
})

test('an Invitation lists the attendees in order, with role, answer and delivery', async () => {
  const invite = standup({ isInvitation: true, readOnly: true })
  serve([invite], {
    get_occurrence: () => ({
      ...hostedDetail(invite),
      organizer: { email: 'boss@example.com', name: 'Boss', isMe: false },
    }),
  })
  render(WeekView, { zone: 'UTC' })
  const popover = await openInvitation('Standup')
  const list = await within(popover).findByRole('list', { name: 'Attendees' })
  const rows = within(list).getAllByRole('listitem')
  expect(rows.map((row) => row.textContent?.replace(/\s+/g, ' ').trim())).toEqual([
    'Ann optional, accepted, delivered',
    'bob@example.com no answer yet, not delivered',
  ])
  // Another organizer's list is not the user's to edit.
  expect(within(popover).queryByRole('combobox', { name: 'Add attendee' })).toBeNull()
})

test.each([
  { state: { conflict: true }, says: 'Not synced: a Conflict waits for you' },
  { state: { pending: true, deliveryFailed: true }, says: 'Not synced yet' },
  { state: { deliveryFailed: true }, says: 'An Invitation could not be delivered' },
  {
    state: { deliveryFailed: true, isInvitation: true, readOnly: true },
    says: 'Your Reply could not be delivered',
  },
])('a card marks what is unsettled: $says', async ({ state, says }) => {
  serve([
    standup(state),
    timed('Offsite', '', '', { ...state, allDay: true, start: '2026-12-16', end: '2026-12-17' }),
  ])
  render(WeekView, { zone: 'UTC' })
  for (const name of [/Standup/, /Offsite/]) {
    const card = await screen.findByRole('article', { name })
    expect(card.title).toBe(says)
    // The label names what needs the user, not a change on its way.
    const label = card.getAttribute('aria-label')!.toLowerCase()
    expect(label.includes(says.toLowerCase())).toBe(says !== 'Not synced yet')
    // The mark agrees with the words: waiting to be sent is no failure yet.
    expect(card.classList.contains('conflict')).toBe(says !== 'Not synced yet')
    expect(card.classList.contains('pending')).toBe(says === 'Not synced yet')
  }
})

test('a cancelled Invitation says so and offers no Reply', async () => {
  const invite = standup({ isInvitation: true, readOnly: true, cancelled: true })
  serve([invite], {
    get_occurrence: () => ({
      ...hostedDetail(invite),
      organizer: { email: 'boss@example.com', name: 'Boss', isMe: false },
      attendees: [{ ...hostedDetail(invite).attendees[0], isMe: true }],
      // Loaded before the cancellation: the Occurrence alone must do.
      replySupported: true,
    }),
  })
  render(WeekView, { zone: 'UTC' })
  const popover = await openInvitation('Standup')
  expect(screen.getByRole('article', { name: /Standup.*, cancelled/ })).toBeTruthy()
  const accept = await within(popover).findByRole('button', { name: /Accept/ })
  expect((accept as HTMLButtonElement).disabled).toBe(true)
  expect(popover.textContent).toContain('Its organizer cancelled it; Delete removes it.')
  expect(popover.textContent).not.toContain('Only a Reply')
  expect(within(popover).getByRole('button', { name: 'Delete' })).toBeTruthy()
})

test('a Calendar whose server cannot invite says so before anyone is added', async () => {
  const mine = standup()
  serve([mine], { list_calendars: [aCalendar({ id: 1, name: 'Work', schedules: false })] })
  render(WeekView, { zone: 'UTC' })
  await screen.findByRole('article', { name: /Standup/ })
  await fireEvent.keyDown(window, { key: 'Tab' })
  await fireEvent.keyDown(window, { key: 'Enter' })
  const popover = await screen.findByRole('dialog', { name: 'Standup' })
  const input = await within(popover).findByRole('combobox', { name: 'Add attendee' })
  expect((input as HTMLInputElement).readOnly).toBe(true)
  expect(input.getAttribute('aria-disabled')).toBe('true')
  const why = document.getElementById(input.getAttribute('aria-describedby') ?? '')
  expect(why?.textContent).toContain('nobody can be invited here')
  expect(popover.textContent).toContain("server can't send Invitations")
  expect(within(popover).queryByRole('button', { name: /Find a time/ })).toBeNull()
})

test('a Meeting on a server without scheduling is read-only but can be deleted', async () => {
  const hosted = standup({ readOnly: true, unscheduled: true })
  const sent = serve([hosted], { get_occurrence: () => hostedDetail(hosted) })
  render(WeekView, { zone: 'UTC' })
  const popover = await openInvitation('Standup')
  await waitFor(() => expect(popover.textContent).toContain("attendees wouldn't hear of a change"))
  expect(popover.textContent).toContain('Delete removes it without telling them')
  expect(within(popover).queryByRole('textbox', { name: 'Title' })).toBeNull()
  await fireEvent.click(within(popover).getByRole('button', { name: 'Delete' }))
  await waitFor(() => expect(sent.map(([command]) => command)).toEqual(['delete_event']))
})

test.each([
  { button: 'Try again', command: 'retry_pending_change', says: 'Sending the change again' },
  {
    button: 'Discard my change',
    command: 'discard_pending_change',
    says: 'Discarded the change, reloading the Calendar',
  },
])(
  'a refused meeting explains itself, and “$button” settles it',
  async ({ button, command, says }) => {
    const hosted = standup({ conflict: true })
    const sent = serve([hosted], {
      get_occurrence: () => ({
        ...hostedDetail(hosted),
        conflict: { changeId: 7, reason: 'scheduling-refused' },
      }),
    })
    render(WeekView, { zone: 'UTC' })
    await screen.findByRole('article', { name: /Standup/ })
    await fireEvent.keyDown(window, { key: 'Tab' })
    await fireEvent.keyDown(window, { key: 'Enter' })
    const popover = await screen.findByRole('dialog', { name: 'Standup' })
    const conflict = await within(popover).findByRole('group', { name: 'Conflict' })
    const why = document.getElementById(conflict.getAttribute('aria-describedby') ?? '')
    expect(why?.textContent).toContain('refused to schedule this Meeting')
    expect(why?.closest('[role=status]')).toBeTruthy()
    const choice = within(conflict).getByRole('button', { name: button })
    const other = within(conflict)
      .getAllByRole('button')
      .find((one) => one !== choice)!
    // Both at once: only the first counts, and both say they wait.
    const clicks = Promise.all([fireEvent.click(choice), fireEvent.click(other)])
    await waitFor(() => expect(other.getAttribute('aria-disabled')).toBe('true'))
    await clicks
    await waitFor(() => expect(sent).toEqual([[command, { changeId: 7 }]]))
    await waitFor(() => expect(screen.queryByRole('dialog', { name: 'Standup' })).toBeNull())
    expect(await screen.findByText(says)).toBeTruthy()
  },
)

test('a moved Invitation is marked, tells old and new, and is settled by “Got it”', async () => {
  const invite = standup({ isInvitation: true, readOnly: true, changed: true })
  const week = [invite]
  const span = (start: string, end: string) => ({ start: zoned(start), end: zoned(end) })
  const changes = [
    {
      part: 'occurrence',
      recurrenceId: '20261214T080000Z',
      before: span('2026-12-14T08:00:00Z', '2026-12-14T08:15:00Z'),
      time: {
        from: span('2026-12-14T08:00:00Z', '2026-12-14T08:15:00Z'),
        to: span('2026-12-14T23:50:00Z', '2026-12-15T00:05:00Z'),
      },
      location: { from: 'Room 1', to: null },
      repeat: null,
    },
    {
      part: 'series',
      recurrenceId: null,
      before: span('2026-12-14T08:00:00Z', '2026-12-14T08:15:00Z'),
      time: null,
      location: null,
      repeat: {
        from: aRepeat({
          weekdays: [
            { weekday: 1, ordinal: null },
            { weekday: 4, ordinal: null },
          ],
        }),
        to: aRepeat({
          weekdays: [
            { weekday: 1, ordinal: null },
            { weekday: 5, ordinal: null },
          ],
        }),
      },
    },
    // A second one on the same day.
    {
      part: 'occurrence',
      recurrenceId: '20261214T100000Z',
      before: span('2026-12-14T10:00:00Z', '2026-12-14T10:15:00Z'),
      time: null,
      location: { from: 'Room 1', to: 'Room 2' },
      repeat: null,
    },
  ]
  let waiting = changes
  const sent = serve(week, {
    get_occurrence: () => ({ ...hostedDetail(week[0]), invitationChanges: waiting }),
    dismiss_invitation_changes: () => {
      week[0] = { ...invite, changed: false }
      waiting = []
      return null
    },
  })
  render(WeekView, { zone: 'UTC' })
  const popover = await openInvitation('Standup')
  const card = screen.getByRole('article', { name: /Standup.*, time, place or repeat changed/ })
  expect(card.classList.contains('changed')).toBe(true)
  const button = await within(popover).findByRole('button', { name: 'Got it' })
  const note = document.getElementById(button.getAttribute('aria-describedby') ?? '')
  expect(note?.closest('[role=status]')).toBeTruthy()
  expect(note?.textContent).toContain(
    'Occurrence of Mon, 14 Dec 2026: Time: Mon, 14 Dec 2026, 08:00–08:15',
  )
  expect(note?.textContent).toContain('Mon, 14 Dec 2026, 23:50 – Tue, 15 Dec 2026, 00:05')
  expect(note?.textContent).toContain('Room 1')
  expect(note?.textContent).toContain('no place')
  expect(note?.textContent).toContain('Series: Repeat: Weekly on Mon, Thu → Weekly on Mon, Fri')

  await fireEvent.click(button)
  await waitFor(() =>
    expect(sent).toEqual([
      ['dismiss_invitation_changes', { id: invite.id, shown: changes, displayZone: 'UTC' }],
    ]),
  )
  await waitFor(() => expect(within(popover).queryByRole('button', { name: 'Got it' })).toBeNull())
  expect(screen.queryByRole('article', { name: /time, place or repeat changed/ })).toBeNull()
  // The popover stays open, and so does its keyboard.
  expect(popover.contains(document.activeElement)).toBe(true)
})

test('a marked card tells what changed beside what is unsettled', async () => {
  serve([standup({ isInvitation: true, readOnly: true, changed: true, conflict: true })])
  render(WeekView, { zone: 'UTC' })
  const card = await screen.findByRole('article', { name: /Standup/ })
  expect(card.title).toBe(
    'Not synced: a Conflict waits for you. The organizer changed its time, place or repeat',
  )
})

test('an open popover follows an Invitation that is cancelled meanwhile', async () => {
  const invite = standup({ isInvitation: true, readOnly: true })
  const week = [invite]
  serve(week, {
    get_occurrence: () => ({
      ...hostedDetail(invite),
      organizer: { email: 'boss@example.com', name: 'Boss', isMe: false },
      attendees: [{ ...hostedDetail(invite).attendees[0], isMe: true }],
      replySupported: true,
    }),
  })
  render(WeekView, { zone: 'UTC' })
  const popover = await openInvitation('Standup')
  const accept = await within(popover).findByRole<HTMLButtonElement>('button', { name: /Accept/ })
  expect(accept.disabled).toBe(false)
  expect(popover.textContent).not.toContain('Cancelled')
  week[0] = { ...invite, cancelled: true }
  await core!.emit('calendarChanged', { calendarIds: [1] })
  await waitFor(() => expect(popover.textContent).toContain('Its organizer cancelled it'))
  expect(accept.disabled).toBe(true)
})

test('Backspace still removes an attendee once the Calendar cannot invite', async () => {
  serve([], {
    list_calendars: [
      aCalendar({ id: 1, name: 'Work' }),
      aCalendar({ id: 2, name: 'Plain', schedules: false }),
    ],
  })
  render(WeekView, { zone: 'UTC' })
  await screen.findByRole('button', { name: /W51/ })
  const grid = sizeGrid()
  await drag(grid, point(3, 13), point(3, 14))
  const popover = await screen.findByRole('dialog')
  const input = within(popover).getByRole('combobox', { name: 'Add attendee' })
  await fireEvent.input(input, { target: { value: 'cy@example.com' } })
  await fireEvent.keyDown(input, { key: 'Enter' })
  expect(
    within(popover).getByRole('button', { name: /Remove attendee cy@example.com/ }),
  ).toBeTruthy()
  await fireEvent.click(within(popover).getByRole('combobox', { name: 'Calendar' }))
  await fireEvent.click(within(popover).getByRole('option', { name: 'Plain' }))
  await fireEvent.keyDown(input, { key: 'Backspace' })
  expect(
    within(popover).queryByRole('button', { name: /Remove attendee cy@example.com/ }),
  ).toBeNull()
})

test('an address typed before picking a Calendar that cannot invite is refused at the field', async () => {
  const sent = serve([], {
    list_calendars: [
      aCalendar({ id: 1, name: 'Work' }),
      aCalendar({ id: 2, name: 'Plain', schedules: false }),
    ],
  })
  render(WeekView, { zone: 'UTC' })
  await screen.findByRole('button', { name: /W51/ })
  const grid = sizeGrid()
  await drag(grid, point(3, 13), point(3, 14))
  const popover = await screen.findByRole('dialog')
  await fireEvent.input(within(popover).getByRole('textbox', { name: 'Title' }), {
    target: { value: 'Lunch' },
  })
  const input = within(popover).getByRole('combobox', { name: 'Add attendee' }) as HTMLInputElement
  await fireEvent.input(input, { target: { value: 'cy@example.com' } })
  await fireEvent.click(within(popover).getByRole('combobox', { name: 'Calendar' }))
  await fireEvent.click(within(popover).getByRole('option', { name: 'Plain' }))
  await fireEvent.click(within(popover).getByRole('button', { name: /^(Save|Create)/ }))
  expect((await within(popover).findByRole('alert')).textContent).toContain(
    "can't send Invitations",
  )
  expect(input.getAttribute('aria-invalid')).toBe('true')
  expect(sent).toEqual([])
  // It can still be cleared, and then the Event is created.
  expect(input.readOnly).toBe(false)
  expect(input.getAttribute('aria-disabled')).toBe('false')
  // Enter and Escape belong to the text being composed, not to the form.
  await fireEvent.keyDown(input, { key: 'Escape', isComposing: true })
  expect(screen.queryByRole('dialog')).toBe(popover)
  expect(await fireEvent.keyDown(input, { key: 'Enter', isComposing: true })).toBe(false)
  await fireEvent.input(input, { target: { value: '' } })
  await fireEvent.click(within(popover).getByRole('button', { name: /^(Save|Create)/ }))
  await waitFor(() => expect(sent.map(([command]) => command)).toEqual(['create_event']))
})

test('the place a Conflict is announced in is there before there is one', async () => {
  const event = standup()
  serve([event], { get_occurrence: () => new Promise<never>(() => {}) })
  render(WeekView, { zone: 'UTC' })
  await screen.findByRole('article', { name: /Standup/ })
  await fireEvent.keyDown(window, { key: 'Tab' })
  await fireEvent.keyDown(window, { key: 'Enter' })
  const popover = await screen.findByRole('dialog', { name: 'Standup' })
  expect(popover.querySelector('.conflict-note[role=status]')?.textContent?.trim()).toBe('')
})

const ANN = { email: 'ann@example.org', name: 'Ann Lee' }
const BOB = { email: 'bob@example.org', name: null }
const CY = { email: 'cy@work.example', name: 'Cy Fox' }

/** A new Event's form, with `people` suggested per Calendar. */
async function openSuggesting(people: (calendarId: number) => unknown) {
  const asked: Args[] = []
  const sent = serve([], {
    list_attendee_suggestions: (args: Args) => {
      asked.push(args)
      return people(args.calendarId as number)
    },
  })
  render(WeekView, { zone: 'UTC' })
  await screen.findByRole('button', { name: /W51/ })
  await drag(sizeGrid(), point(3, 13), point(3, 14))
  const popover = await screen.findByRole('dialog')
  const input = within(popover).getByRole('combobox', { name: 'Add attendee' }) as HTMLInputElement
  const offered = () =>
    within(popover)
      .queryAllByRole('option')
      .map((option) => option.textContent?.trim())
  const chips = () =>
    within(popover)
      .queryAllByRole('button', { name: /^Remove attendee/ })
      .map((button) => button.getAttribute('aria-label')!.replace('Remove attendee ', ''))
  return { asked, sent, popover, input, offered, chips }
}

test('the attendee field suggests people of the Calendar, by name or address', async () => {
  const { asked, popover, input, offered } = await openSuggesting(() => [ANN, BOB, CY])
  // Nothing is read before the field is used.
  expect(asked).toEqual([])
  input.focus()
  const list = await within(popover).findByRole('listbox', { name: 'Attendee suggestions' })
  expect(asked).toEqual([{ calendarId: 1, now: expect.stringMatching(/^\d{4}-\d\d-\d\dT.*Z$/) }])
  expect(input.getAttribute('aria-expanded')).toBe('true')
  expect(input.getAttribute('aria-controls')).toBe(list.id)
  expect(offered()).toEqual([
    'Ann Lee <ann@example.org>',
    'bob@example.org',
    'Cy Fox <cy@work.example>',
  ])
  await fireEvent.input(input, { target: { value: 'fOX' } })
  expect(offered()).toEqual(['Cy Fox <cy@work.example>'])
  await fireEvent.input(input, { target: { value: 'EXAMPLE.org' } })
  expect(offered()).toEqual(['Ann Lee <ann@example.org>', 'bob@example.org'])
})

test('a suggested attendee is taken by keyboard or click, and offered again once removed', async () => {
  const { sent, popover, input, offered, chips } = await openSuggesting(() => [ANN, BOB, CY])
  input.focus()
  await within(popover).findByRole('listbox', { name: 'Attendee suggestions' })
  await fireEvent.keyDown(input, { key: 'ArrowDown' })
  const first = within(popover).getByRole('option', { name: /Ann Lee/ })
  expect(first.getAttribute('aria-selected')).toBe('true')
  expect(input.getAttribute('aria-activedescendant')).toBe(first.id)
  await fireEvent.keyDown(input, { key: 'Enter' })
  expect(chips()).toEqual(['ann@example.org'])
  expect(input.value).toBe('')
  expect(document.activeElement).toBe(input)

  await fireEvent.input(input, { target: { value: 'cy' } })
  await fireEvent.click(within(popover).getByRole('option', { name: /Cy Fox/ }))
  expect(chips()).toEqual(['ann@example.org', 'cy@work.example'])
  expect(input.value).toBe('')
  expect(offered()).toEqual(['bob@example.org'])

  await fireEvent.click(within(popover).getByRole('button', { name: /Remove attendee ann/ }))
  expect(offered()).toEqual(['Ann Lee <ann@example.org>', 'bob@example.org'])

  await fireEvent.input(within(popover).getByRole('textbox', { name: 'Title' }), {
    target: { value: 'Lunch' },
  })
  await fireEvent.click(within(popover).getByRole('button', { name: /^(Save|Create)/ }))
  await waitFor(() => expect(sent).toHaveLength(1))
  expect(JSON.stringify(sent[0][1])).toContain(
    JSON.stringify({ address: 'cy@work.example', name: 'Cy Fox', role: 'required' }),
  )
})

test('Enter adds the typed address while no suggestion is highlighted', async () => {
  const { popover, input, chips } = await openSuggesting(() => [ANN])
  input.focus()
  await within(popover).findByRole('listbox', { name: 'Attendee suggestions' })
  await fireEvent.input(input, { target: { value: 'ann@example.or' } })
  // A pointer resting on the list highlights nothing.
  await fireEvent.mouseEnter(within(popover).getByRole('option', { name: /Ann Lee/ }))
  await fireEvent.keyDown(input, { key: 'Enter' })
  expect(chips()).toEqual(['ann@example.or'])
})

test.each([
  ['nobody', () => []],
  ['a failed read', () => Promise.reject(new Error('no'))],
])('with %s to suggest no list is drawn and typing still adds', async (_, answer) => {
  const { asked, popover, input, chips } = await openSuggesting(answer)
  input.focus()
  await waitFor(() => expect(asked).toHaveLength(1))
  await fireEvent.input(input, { target: { value: 'new@example.org' } })
  expect(within(popover).queryByRole('listbox')).toBeNull()
  expect(input.getAttribute('aria-expanded')).toBe('false')
  await fireEvent.keyDown(input, { key: 'Enter' })
  expect(chips()).toEqual(['new@example.org'])
})

test('another Calendar asks for its own people and drops a late answer', async () => {
  let answerWork!: (people: unknown) => void
  const work = new Promise((resolve) => (answerWork = resolve))
  const { asked, popover, input, offered } = await openSuggesting((id) => (id === 1 ? work : [BOB]))
  input.focus()
  await waitFor(() => expect(asked).toHaveLength(1))
  await fireEvent.click(within(popover).getByRole('combobox', { name: 'Calendar' }))
  await fireEvent.click(within(popover).getByRole('option', { name: 'Home' }))
  await waitFor(() => expect(asked.map((one) => one.calendarId)).toEqual([1, 2]))
  input.focus()
  await waitFor(() => expect(offered()).toEqual(['bob@example.org']))
  answerWork([ANN])
  await new Promise((resolve) => setTimeout(resolve))
  expect(offered()).toEqual(['bob@example.org'])
})

test('another Calendar starts with no attendee highlighted', async () => {
  const { popover, input, offered } = await openSuggesting((id) => (id === 1 ? [ANN] : [BOB, ANN]))
  input.focus()
  await waitFor(() => expect(offered()).toHaveLength(1))
  await fireEvent.keyDown(input, { key: 'ArrowDown' })
  expect(input.getAttribute('aria-activedescendant')).toBeTruthy()
  // The field keeps the focus, as when a sync takes the Calendar away.
  await fireEvent.click(within(popover).getByRole('combobox', { name: 'Calendar' }))
  await fireEvent.click(within(popover).getByRole('option', { name: 'Home' }))
  await waitFor(() => expect(offered()).toHaveLength(2))
  expect(input.getAttribute('aria-activedescendant')).toBeNull()
})

test('Escape closes the attendee suggestions, then the popover', async () => {
  const { popover, input } = await openSuggesting(() => [ANN])
  input.focus()
  await within(popover).findByRole('listbox', { name: 'Attendee suggestions' })
  await fireEvent.keyDown(input, { key: 'Escape' })
  expect(within(popover).queryByRole('listbox')).toBeNull()
  expect(screen.getByRole('dialog')).toBe(popover)
  await fireEvent.keyDown(input, { key: 'Escape' })
  await waitFor(() => expect(screen.queryByRole('dialog')).toBeNull())
})

const ME_INVITED = {
  email: 'me@example.com',
  name: null,
  role: 'required',
  partstat: 'needsAction',
  delivery: null,
  isMe: true,
} as const

test.each([
  [
    'is cancelled',
    { cancelled: true },
    'Its organizer cancelled it, so there is nothing to answer.',
  ],
  [
    'is in a read-only Calendar',
    { calendarReadOnly: true },
    'Its Calendar is read-only, so answering is disabled.',
  ],
  [
    'is in a Calendar gone from the server',
    { gone: true },
    'Its Calendar is gone from the server, so answering is disabled.',
  ],
])(
  'an Invitation that %s cannot be answered and says why',
  async (_, { gone = false, ...blocked }: { gone?: boolean } & Partial<OccurrenceView>, reason) => {
    const invite = timed('Board', '2026-12-16T13:00:00Z', '2026-12-16T14:00:00Z', {
      isInvitation: true,
      readOnly: true,
      ...blocked,
    })
    const sent = serve([invite], {
      list_calendars: [
        aCalendar({
          id: 1,
          name: 'Work',
          readOnly: invite.calendarReadOnly,
          gone,
        }),
      ],
      get_occurrence: () => aDetail(invite, { attendees: [ME_INVITED], replySupported: true }),
    })
    render(WeekView, { zone: 'UTC' })
    const popover = await openInvitation('Board')
    const accept = await within(popover).findByRole('button', { name: /Accept/ })
    expect(accept).toHaveProperty('disabled', true)
    expect(popover.textContent).toContain(reason)
    await fireEvent.keyDown(popover.querySelector('.details')!, { key: 'a' })
    expect(sent).toEqual([])
  },
)

test('an Event whose details cannot be read closes its popover and says why', async () => {
  let broken = true
  const occurrence = standup()
  serve([occurrence], {
    get_occurrence: () => {
      if (broken) throw { kind: 'internal', message: 'detail boom', tried: [] }
      return aDetail(occurrence)
    },
  })
  render(WeekView, { zone: 'UTC' })
  await screen.findByRole('article', { name: /Standup/ })
  await fireEvent.keyDown(window, { key: 'Tab' })
  await fireEvent.keyDown(window, { key: 'Enter' })
  expect((await findToast()).textContent).toContain('detail boom')
  await waitFor(() => expect(screen.queryByRole('dialog')).toBeNull())

  // The next try is not held back by the failed one.
  broken = false
  await fireEvent.keyDown(window, { key: 'Enter' })
  expect(await screen.findByRole('dialog', { name: 'Standup' })).toBeTruthy()
})

test('ArrowUp starts at the last suggested Category and Escape closes only the list', async () => {
  serve([standup({ categories: [] })], {
    get_category_colors: () => [
      { name: 'Personal', color: '#0b8fd6' },
      { name: 'Errands', color: '#12a37f' },
    ],
  })
  render(WeekView, { zone: 'UTC' })
  await screen.findByRole('article', { name: /Standup/ })
  const popover = await openFirst('Standup')
  const input = within(popover).getByRole('combobox', { name: 'Category' })
  const selected = () => within(popover).getByRole('option', { selected: true }).textContent?.trim()
  await fireEvent.focus(input)
  await fireEvent.keyDown(input, { key: 'ArrowUp' })
  expect(selected()).toBe('Personal')
  await fireEvent.keyDown(input, { key: 'ArrowUp' })
  expect(selected()).toBe('Errands')

  await fireEvent.keyDown(input, { key: 'Escape' })
  expect(within(popover).queryByRole('listbox', { name: 'Category suggestions' })).toBeNull()
  expect(screen.getByRole('dialog', { name: 'Standup' })).toBe(popover)
})

test('ArrowUp starts at the last suggested attendee', async () => {
  const { popover, input } = await openSuggesting(() => [ANN, BOB, CY])
  input.focus()
  await within(popover).findByRole('listbox', { name: 'Attendee suggestions' })
  const selected = () => within(popover).getByRole('option', { selected: true }).textContent
  await fireEvent.keyDown(input, { key: 'ArrowUp' })
  expect(selected()).toContain('Cy Fox')
  await fireEvent.keyDown(input, { key: 'ArrowUp' })
  expect(selected()).toContain('bob@example.org')
})

test('a monthly repeat from the 31st says that shorter months are skipped', async () => {
  const last = timed('Report', '2026-12-31T09:00:00Z', '2026-12-31T10:00:00Z')
  vi.setSystemTime(new Date('2026-12-30T10:00:00Z'))
  serve([last])
  render(WeekView, { zone: 'UTC' })
  await screen.findByRole('article', { name: /Report/ })
  const popover = await openFirst('Report')
  await choose(popover, 'Repeat', 'Monthly')
  expect(within(popover).getByText(en.calendar.repeat.monthsSkipped)).toBeTruthy()
  await choose(popover, 'Repeat', 'Yearly')
  expect(within(popover).queryByText(en.calendar.repeat.monthsSkipped)).toBeNull()
})

test('a weekly repeat keeps its last weekday and asks for another first', async () => {
  serve([])
  render(WeekView, { zone: 'UTC' })
  const popover = await openNewEvent()
  await choose(popover, 'Repeat', 'Weekly')
  const thu = within(popover).getByRole('button', { name: 'Thu' })
  await fireEvent.click(thu)
  expect(thu.getAttribute('aria-pressed')).toBe('true')
  await fireEvent.click(thu)
  expect(thu.getAttribute('aria-pressed')).toBe('true')
  expect(
    within(popover).getByText('Pick another day first: a weekly repeat needs at least one.'),
  ).toBeTruthy()
})

test('invalid repeat intervals, counts and dates keep the new Event dialog open', async () => {
  const sent = serve([])
  render(WeekView, { zone: 'UTC' })
  const popover = await openNewEvent()
  ;(popover.querySelector('form') as HTMLFormElement).noValidate = true
  await fireEvent.input(within(popover).getByRole('textbox', { name: 'Title' }), {
    target: { value: 'Focus' },
  })
  await choose(popover, 'Repeat', 'Daily')
  const interval = within(popover).getByLabelText('Repeat every')
  for (const value of ['0', '100']) {
    await fireEvent.input(interval, { target: { value } })
    await fireEvent.click(within(popover).getByRole('button', { name: /^Create/ }))
    expect((await within(popover).findByRole('alert')).textContent).toContain('1 to 99')
  }
  await fireEvent.input(interval, { target: { value: '1' } })
  await choose(popover, 'Ends', 'After a number of times')
  const times = within(popover).getByLabelText('Repeat times')
  for (const value of ['0', '1000']) {
    await fireEvent.input(times, { target: { value } })
    await fireEvent.click(within(popover).getByRole('button', { name: /^Create/ }))
    expect((await within(popover).findByRole('alert')).textContent).toContain('1 to 999')
  }
  await fireEvent.input(times, { target: { value: '2' } })
  await choose(popover, 'Ends', 'On a date')
  await fireEvent.click(within(popover).getByRole('button', { name: /^Create/ }))
  expect((await within(popover).findByRole('alert')).textContent).toContain('needs an end date')
  expect(sent).toEqual([])
})

test('a foreign-zone Event says which time zone wrote it', async () => {
  const occurrence = timed('Foreign', '2026-12-16T09:00:00Z', '2026-12-16T10:00:00Z', {
    foreignZone: true,
  })
  serve([occurrence], {
    get_occurrence: () => aDetail(occurrence, { originalZone: 'America/New_York' }),
  })
  render(WeekView, { zone: 'UTC' })
  await screen.findByRole('article', { name: /Foreign/ })
  const popover = await openFirst('Foreign')
  await waitFor(() => expect(popover.textContent).toContain('Written in America/New_York'))
})
