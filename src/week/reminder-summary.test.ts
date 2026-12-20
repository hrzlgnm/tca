// Copyright 2026 hrzlgnm
// SPDX-License-Identifier: MIT

import { emit } from '@tauri-apps/api/event'
import { clearMocks, mockIPC } from '@tauri-apps/api/mocks'
import { cleanup, fireEvent, render, screen, waitFor, within } from '@testing-library/svelte'
import { afterEach, beforeEach, expect, test, vi } from 'vitest'
import type { OccurrenceView, RangeQuery, ReminderView } from '../api'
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

beforeEach(() => {
  vi.useFakeTimers({ toFake: ['Date'], now: new Date('2026-12-16T10:30:00Z') })
})

afterEach(async () => {
  cleanup()
  await new Promise((resolve) => setTimeout(resolve))
  clearMocks()
  vi.useRealTimers()
})

const reminder = (occurrence: OccurrenceView): ReminderView => ({
  calendarId: occurrence.id.calendarId,
  uid: occurrence.id.uid,
  recurrenceId: occurrence.id.recurrenceId,
  triggerAt: '2026-12-18T13:50:00Z',
  title: occurrence.title,
  location: null,
  meetingUrl: null,
  startAt: typeof occurrence.start === 'string' ? null : occurrence.start.instantUtc,
  endAt: typeof occurrence.end === 'string' ? null : occurrence.end.instantUtc,
})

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

const planning = () => timed('Planning', '2026-12-18T14:00:00Z', '2026-12-18T15:00:00Z')

test('a tapped summary lists its Reminders, and Open opens that Occurrence', async () => {
  const calls = serve(() => [friday(), planning()], {
    get_occurrence: () => detail(planning()),
    summary_reminders: () => [reminder(friday()), reminder(planning())],
  })
  render(WeekView, { zone: 'UTC' })
  await screen.findByRole('article', { name: /Review/ })

  // The event names the summary; the list is asked for (ADR 0007).
  await emit('openReminders', 7)
  const palette = await screen.findByRole('dialog', { name: 'Reminders' })
  const options = within(palette)
    .getAllByRole('option')
    .map((option) => option.textContent?.trim())
  expect(options).toEqual([
    'Open “Review”, Fri 18 Dec 14:00',
    'Snooze “Review”, Fri 18 Dec 14:00',
    'Open “Planning”, Fri 18 Dec 14:00',
    'Snooze “Planning”, Fri 18 Dec 14:00',
  ])
  // Assistive technology hears the list it is on, not the commands.
  expect(within(palette).getByRole('combobox', { name: 'Reminder' })).toBeTruthy()
  expect(within(palette).getByRole('listbox', { name: 'Matching Reminders' })).toBeTruthy()
  await fireEvent.input(within(palette).getByRole('combobox'), { target: { value: 'zzz' } })
  expect(within(palette).getByText('No matching Reminder')).toBeTruthy()
  await fireEvent.input(within(palette).getByRole('combobox'), { target: { value: '' } })

  await fireEvent.click(within(palette).getByRole('option', { name: /Open “Planning”/ }))
  expect(await screen.findByRole('dialog', { name: 'Planning' })).toBeTruthy()
  expect(screen.queryByRole('dialog', { name: 'Reminders' })).toBeNull()
  expect(calls.filter(([cmd]) => cmd === 'summary_reminders').map(([, args]) => args)).toEqual([
    { id: 7 },
  ])
})

test('after opening one from a summary, the rest stay listed under Recent Reminders', async () => {
  serve(() => [friday(), planning()], {
    get_occurrence: () => detail(friday()),
    summary_reminders: () => [reminder(friday()), reminder(planning())],
    recent_reminders: () => [reminder(friday()), reminder(planning())],
  })
  render(WeekView, { zone: 'UTC' })
  await screen.findByRole('article', { name: /Review/ })

  await emit('openReminders', 7)
  let palette = await screen.findByRole('dialog', { name: 'Reminders' })
  await fireEvent.click(within(palette).getByRole('option', { name: /Open “Review”/ }))
  const popover = await screen.findByRole('dialog', { name: 'Review' })
  await fireEvent.keyDown(within(popover).getByRole('textbox', { name: /Title/ }), {
    key: 'Escape',
  })

  await fireEvent.click(screen.getByRole('button', { name: /Commands/ }))
  const commands = await screen.findByRole('dialog', { name: 'Commands' })
  await fireEvent.click(within(commands).getByRole('option', { name: 'Recent Reminders…' }))
  palette = await screen.findByRole('dialog', { name: 'Reminders' })
  expect(within(palette).getByRole('option', { name: /Open “Planning”/ })).toBeTruthy()
})

test('a summary the app no longer keeps opens nothing', async () => {
  serve(() => [friday()], { summary_reminders: () => [] })
  render(WeekView, { zone: 'UTC' })
  await screen.findByRole('article', { name: /Review/ })

  await emit('openReminders', 7)
  await new Promise((resolve) => setTimeout(resolve))
  expect(screen.queryByRole('dialog', { name: 'Reminders' })).toBeNull()
})

test('Snooze in a summary list snoozes that Reminder and leaves the rest listed', async () => {
  const calls = serve(() => [friday(), planning()], {
    snooze_reminder: () => null,
    summary_reminders: () => [reminder(friday()), reminder(planning())],
  })
  render(WeekView, { zone: 'UTC' })
  await screen.findByRole('article', { name: /Review/ })

  await emit('openReminders', 7)
  let palette = await screen.findByRole('dialog', { name: 'Reminders' })
  await fireEvent.click(within(palette).getByRole('option', { name: /Snooze “Review”/ }))
  await waitFor(() => expect(within(palette).queryByRole('option', { name: /Review/ })).toBeNull())
  const snoozed = calls.filter(([cmd]) => cmd === 'snooze_reminder').map(([, args]) => args)
  // The deadline is the notification's rule, decided by the core.
  expect(snoozed).toEqual([
    {
      calendarId: 1,
      uid: 'Review',
      recurrenceId: null,
      triggerAt: '2026-12-18T13:50:00Z',
      startAt: '2026-12-18T14:00:00Z',
    },
  ])

  palette = screen.getByRole('dialog', { name: 'Reminders' })
  await fireEvent.click(within(palette).getByRole('option', { name: /Snooze “Planning”/ }))
  await waitFor(() => expect(screen.queryByRole('dialog', { name: 'Reminders' })).toBeNull())
})

test('filtering the Reminders never previews an Event behind the palette', async () => {
  serve(() => [friday()], {
    summary_reminders: () => [reminder(friday()), reminder(planning())],
  })
  render(WeekView, { zone: 'UTC' })
  await screen.findByRole('article', { name: /Review/ })

  // The commands list does preview a typed Event...
  await fireEvent.click(screen.getByRole('button', { name: /Commands/ }))
  let input = within(await screen.findByRole('dialog', { name: 'Commands' })).getByRole('combobox')
  await fireEvent.input(input, { target: { value: 'Lunch thu 13-14' } })
  await waitFor(() => expect(document.querySelector('.ev.ghost')).not.toBeNull())
  await fireEvent.keyDown(input, { key: 'Escape' })
  await waitFor(() => expect(document.querySelector('.ev.ghost')).toBeNull())

  // ...the Reminder list filters only.
  await emit('openReminders', 7)
  input = within(await screen.findByRole('dialog', { name: 'Reminders' })).getByRole('combobox')
  await fireEvent.input(input, { target: { value: 'Lunch thu 13-14' } })
  await new Promise((resolve) => setTimeout(resolve))
  expect(document.querySelector('.ev.ghost')).toBeNull()
  expect(screen.getByText('No matching Reminder')).toBeTruthy()
})

test('arrowing through a long Reminder list keeps the chosen row in view', async () => {
  // jsdom has no layout, so no scrollIntoView: record what asks for it.
  const scrolled: string[] = []
  Element.prototype.scrollIntoView = function (this: Element) {
    scrolled.push(this.textContent?.trim() ?? '')
  }
  serve(() => [friday()], {
    summary_reminders: () => [reminder(friday()), reminder(planning())],
  })
  render(WeekView, { zone: 'UTC' })
  await screen.findByRole('article', { name: /Review/ })

  await emit('openReminders', 7)
  const input = within(await screen.findByRole('dialog', { name: 'Reminders' })).getByRole(
    'combobox',
  )
  await fireEvent.keyDown(input, { key: 'ArrowDown' })
  await fireEvent.keyDown(input, { key: 'ArrowDown' })
  await waitFor(() => expect(scrolled.at(-1)).toBe('Open “Planning”, Fri 18 Dec 14:00'))
  delete (Element.prototype as Partial<Element>).scrollIntoView
})

test('a summary answering late leaves a palette opened meanwhile alone', async () => {
  let answer: (reminders: ReminderView[]) => void = () => {}
  serve(() => [friday()], {
    summary_reminders: () => new Promise((resolve) => (answer = resolve)),
  })
  render(WeekView, { zone: 'UTC' })
  await screen.findByRole('article', { name: /Review/ })

  await emit('openReminders', 7)
  await fireEvent.click(screen.getByRole('button', { name: /Commands/ }))
  const commands = await screen.findByRole('dialog', { name: 'Commands' })
  const input = within(commands).getByRole('combobox')
  await fireEvent.input(input, { target: { value: 'Next' } })
  answer([reminder(friday())])
  await new Promise((resolve) => setTimeout(resolve))

  expect(screen.queryByRole('dialog', { name: 'Reminders' })).toBeNull()
  expect((within(commands).getByRole('combobox') as HTMLInputElement).value).toBe('Next')
  await fireEvent.input(input, { target: { value: '' } })
  expect(within(commands).getByRole('option', { name: 'Recent Reminders…' })).toBeTruthy()
})

test('a Snooze finishing late closes only the Reminder list that asked', async () => {
  let snoozed: () => void = () => {}
  serve(() => [friday()], {
    summary_reminders: () => [reminder(friday())],
    snooze_reminder: () => new Promise<null>((resolve) => (snoozed = () => resolve(null))),
  })
  render(WeekView, { zone: 'UTC' })
  await screen.findByRole('article', { name: /Review/ })

  await emit('openReminders', 7)
  const list = await screen.findByRole('dialog', { name: 'Reminders' })
  await fireEvent.click(within(list).getByRole('option', { name: /Snooze “Review”/ }))
  await fireEvent.keyDown(within(list).getByRole('combobox'), { key: 'Escape' })
  await fireEvent.click(screen.getByRole('button', { name: /Commands/ }))
  await screen.findByRole('dialog', { name: 'Commands' })
  snoozed()
  await new Promise((resolve) => setTimeout(resolve))
  expect(screen.getByRole('dialog', { name: 'Commands' })).toBeTruthy()
})

test('a summary over a long-arrowed command list starts on its first row', async () => {
  serve(() => [friday()], {
    summary_reminders: () => [reminder(friday())],
  })
  render(WeekView, { zone: 'UTC' })
  await screen.findByRole('article', { name: /Review/ })

  await fireEvent.click(screen.getByRole('button', { name: /Commands/ }))
  const commands = await screen.findByRole('dialog', { name: 'Commands' })
  for (let i = 0; i < 12; i++)
    await fireEvent.keyDown(within(commands).getByRole('combobox'), { key: 'ArrowDown' })

  await emit('openReminders', 7)
  const list = await screen.findByRole('dialog', { name: 'Reminders' })
  await waitFor(() =>
    expect(
      within(list)
        .getAllByRole('option')
        .filter((option) => option.getAttribute('aria-selected') === 'true')
        .map((option) => option.textContent?.trim()),
    ).toEqual(['Open “Review”, Fri 18 Dec 14:00']),
  )
})

test('filtering keeps the chosen row in view even when it stays the first', async () => {
  const scrolled: string[] = []
  Element.prototype.scrollIntoView = function (this: Element) {
    scrolled.push(this.textContent?.trim() ?? '')
  }
  serve(() => [friday()], {
    summary_reminders: () => [reminder(friday()), reminder(planning())],
  })
  render(WeekView, { zone: 'UTC' })
  await screen.findByRole('article', { name: /Review/ })

  await emit('openReminders', 7)
  const input = within(await screen.findByRole('dialog', { name: 'Reminders' })).getByRole(
    'combobox',
  )
  scrolled.length = 0
  await fireEvent.input(input, { target: { value: 'Planning' } })
  await waitFor(() => expect(scrolled.at(-1)).toBe('Open “Planning”, Fri 18 Dec 14:00'))
  delete (Element.prototype as Partial<Element>).scrollIntoView
})

test('Recent Reminders lists those shown lately, without any notification', async () => {
  // As after a restart: no summary is known, the store still has them.
  const calls = serve(() => [friday(), planning()], {
    get_occurrence: () => detail(planning()),
    recent_reminders: () => [reminder(planning()), reminder(friday())],
  })
  render(WeekView, { zone: 'UTC' })
  await screen.findByRole('article', { name: /Review/ })

  await fireEvent.click(screen.getByRole('button', { name: /Commands/ }))
  const commands = await screen.findByRole('dialog', { name: 'Commands' })
  await fireEvent.click(within(commands).getByRole('option', { name: 'Recent Reminders…' }))
  const palette = await screen.findByRole('dialog', { name: 'Reminders' })
  expect(calls.filter(([cmd]) => cmd === 'recent_reminders').map(([, args]) => args)).toEqual([
    { zoneName: 'UTC' },
  ])
  await fireEvent.click(within(palette).getByRole('option', { name: /Open “Planning”/ }))
  expect(await screen.findByRole('dialog', { name: 'Planning' })).toBeTruthy()
})

test('Recent Reminders with none says so and closes the palette', async () => {
  serve(() => [friday()], { recent_reminders: () => [] })
  render(WeekView, { zone: 'UTC' })
  await screen.findByRole('article', { name: /Review/ })

  await fireEvent.click(screen.getByRole('button', { name: /Commands/ }))
  const commands = await screen.findByRole('dialog', { name: 'Commands' })
  await fireEvent.click(within(commands).getByRole('option', { name: 'Recent Reminders…' }))
  expect(await screen.findByText('No Reminders shown in the last day')).toBeTruthy()
  await waitFor(() => expect(screen.queryByRole('dialog', { name: 'Commands' })).toBeNull())
  expect(screen.queryByRole('dialog', { name: 'Reminders' })).toBeNull()
})

test('a recent Reminder whose Event has ended can be opened but not snoozed', async () => {
  // Snoozing it would clear it here, and the planner delivers nothing for
  // an Event that is over.
  const ended = timed('Standup', '2026-12-16T09:00:00Z', '2026-12-16T09:30:00Z')
  serve(() => [ended, friday()], {
    recent_reminders: () => [reminder(ended), reminder(friday())],
  })
  render(WeekView, { zone: 'UTC' })
  await screen.findByRole('article', { name: /Review/ })

  await fireEvent.click(screen.getByRole('button', { name: /Commands/ }))
  const commands = await screen.findByRole('dialog', { name: 'Commands' })
  await fireEvent.click(within(commands).getByRole('option', { name: 'Recent Reminders…' }))
  const palette = await screen.findByRole('dialog', { name: 'Reminders' })
  expect(within(palette).getByRole('option', { name: /Open “Standup”/ })).toBeTruthy()
  expect(within(palette).queryByRole('option', { name: /Snooze “Standup”/ })).toBeNull()
  expect(within(palette).getByRole('option', { name: /Snooze “Review”/ })).toBeTruthy()
})

test('Recent Reminders answering late never replaces a summary tapped since', async () => {
  let answer: (reminders: ReminderView[]) => void = () => {}
  serve(() => [friday(), planning()], {
    recent_reminders: () => new Promise((resolve) => (answer = resolve)),
    summary_reminders: () => [reminder(planning())],
  })
  render(WeekView, { zone: 'UTC' })
  await screen.findByRole('article', { name: /Review/ })

  await fireEvent.click(screen.getByRole('button', { name: /Commands/ }))
  const commands = await screen.findByRole('dialog', { name: 'Commands' })
  await fireEvent.click(within(commands).getByRole('option', { name: 'Recent Reminders…' }))
  await emit('openReminders', 7)
  const palette = await screen.findByRole('dialog', { name: 'Reminders' })
  answer([reminder(friday()), reminder(planning())])
  await new Promise((resolve) => setTimeout(resolve))

  expect(within(palette).queryByRole('option', { name: /Review/ })).toBeNull()
  expect(within(palette).getByRole('option', { name: /Open “Planning”/ })).toBeTruthy()
})

test('typing while Recent Reminders loads keeps the typing and drops the list', async () => {
  let answer: (reminders: ReminderView[]) => void = () => {}
  serve(() => [friday()], {
    recent_reminders: () => new Promise((resolve) => (answer = resolve)),
  })
  render(WeekView, { zone: 'UTC' })
  await screen.findByRole('article', { name: /Review/ })

  await fireEvent.click(screen.getByRole('button', { name: /Commands/ }))
  const commands = await screen.findByRole('dialog', { name: 'Commands' })
  await fireEvent.click(within(commands).getByRole('option', { name: 'Recent Reminders…' }))
  const input = within(commands).getByRole('combobox')
  await fireEvent.input(input, { target: { value: 'Next' } })
  answer([reminder(friday())])
  await new Promise((resolve) => setTimeout(resolve))

  expect(screen.queryByRole('dialog', { name: 'Reminders' })).toBeNull()
  expect((within(commands).getByRole('combobox') as HTMLInputElement).value).toBe('Next')
})

test('arrowing while Recent Reminders loads still opens the list on its first row', async () => {
  let answer: (reminders: ReminderView[]) => void = () => {}
  serve(() => [friday(), planning()], {
    recent_reminders: () => new Promise((resolve) => (answer = resolve)),
  })
  render(WeekView, { zone: 'UTC' })
  await screen.findByRole('article', { name: /Review/ })

  await fireEvent.click(screen.getByRole('button', { name: /Commands/ }))
  const commands = await screen.findByRole('dialog', { name: 'Commands' })
  await fireEvent.click(within(commands).getByRole('option', { name: 'Recent Reminders…' }))
  const input = within(commands).getByRole('combobox')
  for (let i = 0; i < 3; i++) await fireEvent.keyDown(input, { key: 'ArrowDown' })
  answer([reminder(friday()), reminder(planning())])

  const palette = await screen.findByRole('dialog', { name: 'Reminders' })
  await waitFor(() =>
    expect(within(palette).getAllByRole('option')[0].getAttribute('aria-selected')).toBe('true'),
  )
})

test('a listed Reminder loses its Snooze once its Event ends while listed', async () => {
  vi.useFakeTimers({
    toFake: ['Date', 'setInterval', 'clearInterval'],
    now: new Date('2026-12-16T10:30:00Z'),
  })
  const standup = timed('Standup', '2026-12-16T10:00:00Z', '2026-12-16T10:45:00Z')
  serve(() => [standup], { recent_reminders: () => [reminder(standup)] })
  render(WeekView, { zone: 'UTC' })
  await screen.findByRole('article', { name: /Standup/ })

  await fireEvent.click(screen.getByRole('button', { name: /Commands/ }))
  const commands = await screen.findByRole('dialog', { name: 'Commands' })
  await fireEvent.click(within(commands).getByRole('option', { name: 'Recent Reminders…' }))
  const palette = await screen.findByRole('dialog', { name: 'Reminders' })
  expect(within(palette).getByRole('option', { name: /Snooze “Standup”/ })).toBeTruthy()

  vi.advanceTimersByTime(16 * 60_000)
  await waitFor(() =>
    expect(within(palette).queryByRole('option', { name: /Snooze “Standup”/ })).toBeNull(),
  )
  expect(within(palette).getByRole('option', { name: /Open “Standup”/ })).toBeTruthy()
})

test('the chosen row stays on its command when a row above it goes', async () => {
  vi.useFakeTimers({
    toFake: ['Date', 'setInterval', 'clearInterval'],
    now: new Date('2026-12-16T10:30:00Z'),
  })
  const standup = timed('Standup', '2026-12-16T10:00:00Z', '2026-12-16T10:45:00Z')
  serve(() => [standup, friday()], {
    recent_reminders: () => [reminder(standup), reminder(friday())],
  })
  render(WeekView, { zone: 'UTC' })
  await screen.findByRole('article', { name: /Standup/ })

  await fireEvent.click(screen.getByRole('button', { name: /Commands/ }))
  const commands = await screen.findByRole('dialog', { name: 'Commands' })
  await fireEvent.click(within(commands).getByRole('option', { name: 'Recent Reminders…' }))
  const palette = await screen.findByRole('dialog', { name: 'Reminders' })
  const input = within(palette).getByRole('combobox')
  // Open Standup, Snooze Standup, Open Review: choose Open Review.
  await fireEvent.keyDown(input, { key: 'ArrowDown' })
  await fireEvent.keyDown(input, { key: 'ArrowDown' })
  const chosen = () =>
    within(palette)
      .getAllByRole('option')
      .find((option) => option.getAttribute('aria-selected') === 'true')?.textContent
  expect(chosen()).toMatch(/Open “Review”/)

  // Standup ends: its Snooze row goes, and Open Review stays chosen.
  vi.advanceTimersByTime(16 * 60_000)
  await waitFor(() =>
    expect(within(palette).queryByRole('option', { name: /Snooze “Standup”/ })).toBeNull(),
  )
  expect(chosen()).toMatch(/Open “Review”/)
})

test('the chosen row stays on its own command among rows with the same label', async () => {
  vi.useFakeTimers({
    toFake: ['Date', 'setInterval', 'clearInterval'],
    now: new Date('2026-12-16T10:30:00Z'),
  })
  const standup = timed('Standup', '2026-12-16T10:00:00Z', '2026-12-16T10:45:00Z')
  // Two Events alike in title and time: their rows read the same.
  const twin = { ...friday(), id: { calendarId: 1, uid: 'Review-2', recurrenceId: null } }
  serve(() => [standup, friday(), twin], {
    recent_reminders: () => [reminder(standup), reminder(friday()), reminder(twin)],
  })
  render(WeekView, { zone: 'UTC' })
  await screen.findByRole('article', { name: /Standup/ })

  await fireEvent.click(screen.getByRole('button', { name: /Commands/ }))
  const commands = await screen.findByRole('dialog', { name: 'Commands' })
  await fireEvent.click(within(commands).getByRole('option', { name: 'Recent Reminders…' }))
  const palette = await screen.findByRole('dialog', { name: 'Reminders' })
  const input = within(palette).getByRole('combobox')
  // Open Standup, Snooze Standup, Open Review, Snooze Review, Open Review:
  // choose the second Open Review.
  for (let i = 0; i < 4; i++) await fireEvent.keyDown(input, { key: 'ArrowDown' })
  const chosen = () =>
    within(palette)
      .getAllByRole('option')
      .findIndex((option) => option.getAttribute('aria-selected') === 'true')
  expect(chosen()).toBe(4)

  // Standup ends: its Snooze row goes, and the second Open Review, now
  // one row up, stays chosen.
  vi.advanceTimersByTime(16 * 60_000)
  await waitFor(() =>
    expect(within(palette).queryByRole('option', { name: /Snooze “Standup”/ })).toBeNull(),
  )
  expect(within(palette).getAllByRole('option')[3].textContent).toMatch(/Open “Review”/)
  expect(chosen()).toBe(3)
})

test('Recent Reminders answering late never replaces the week-start list', async () => {
  let answer: (reminders: ReminderView[]) => void = () => {}
  serve(() => [friday()], {
    recent_reminders: () => new Promise((resolve) => (answer = resolve)),
  })
  render(WeekView, { zone: 'UTC' })
  await screen.findByRole('article', { name: /Review/ })

  await fireEvent.click(screen.getByRole('button', { name: /Commands/ }))
  const commands = await screen.findByRole('dialog', { name: 'Commands' })
  await fireEvent.click(within(commands).getByRole('option', { name: 'Recent Reminders…' }))
  await fireEvent.click(within(commands).getByRole('option', { name: /Week starts on…/ }))
  expect(screen.getAllByRole('option')[0].textContent).toMatch(/Automatic/)
  answer([reminder(friday())])
  await new Promise((resolve) => setTimeout(resolve))

  expect(screen.queryByRole('dialog', { name: 'Reminders' })).toBeNull()
  expect(screen.getAllByRole('option')[0].textContent).toMatch(/Automatic/)
})

test('a chosen row that goes hands the choice to the row before it', async () => {
  vi.useFakeTimers({
    toFake: ['Date', 'setInterval', 'clearInterval'],
    now: new Date('2026-12-16T10:30:00Z'),
  })
  const standup = timed('Standup', '2026-12-16T10:00:00Z', '2026-12-16T10:45:00Z')
  serve(() => [standup, friday()], {
    recent_reminders: () => [reminder(standup), reminder(friday())],
  })
  render(WeekView, { zone: 'UTC' })
  await screen.findByRole('article', { name: /Standup/ })

  await fireEvent.click(screen.getByRole('button', { name: /Commands/ }))
  const commands = await screen.findByRole('dialog', { name: 'Commands' })
  await fireEvent.click(within(commands).getByRole('option', { name: 'Recent Reminders…' }))
  const palette = await screen.findByRole('dialog', { name: 'Reminders' })
  const input = within(palette).getByRole('combobox')
  // Open Standup, Snooze Standup, Open Review: choose Snooze Standup.
  await fireEvent.keyDown(input, { key: 'ArrowDown' })
  const chosen = () =>
    within(palette)
      .getAllByRole('option')
      .find((option) => option.getAttribute('aria-selected') === 'true')?.textContent
  expect(chosen()).toMatch(/Snooze “Standup”/)

  // Standup ends: the chosen row goes, and its own Reminder's Open row,
  // not the next Event's, is chosen.
  vi.advanceTimersByTime(16 * 60_000)
  await waitFor(() =>
    expect(within(palette).queryByRole('option', { name: /Snooze “Standup”/ })).toBeNull(),
  )
  expect(chosen()).toMatch(/Open “Standup”/)
})
