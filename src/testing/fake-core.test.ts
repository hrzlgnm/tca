// Copyright 2026 hrzlgnm
// SPDX-License-Identifier: MIT

// The shared IPC fake: defaults, overrides, call recording, event emission
// and the loud failure for anything unconfigured.

import { invoke } from '@tauri-apps/api/core'
import { afterEach, expect, test, vi } from 'vitest'
import { commands, events, onCoreEvent, type CalendarChanged } from '../contract'
import {
  aCalendar,
  aDetail,
  anAbsence,
  anOccurrence,
  aTimeEntry,
  fakeCore,
  type FakeCore,
} from './fake-core'

/** The fake serving the current test, closed after it. */
let current: FakeCore | undefined

const make = (...args: Parameters<typeof fakeCore>) => (current = fakeCore(...args))

afterEach(() => {
  current?.close()
  current = undefined
})

test('common reads answer with defaults', async () => {
  const fake = make()
  expect(await commands.listCalendars()).toEqual([])
})

test('an override replaces the default', async () => {
  const work = aCalendar({ name: 'Work' })
  const fake = make({ list_calendars: [work] })
  expect(await commands.listCalendars()).toEqual([work])
})

test('a handler is called with the command args', async () => {
  const seen: unknown[] = []
  const fake = make({
    set_calendar_hidden: (args: Record<string, unknown>) => {
      seen.push(args)
      return null
    },
  })
  await commands.setCalendarHidden(3, true)
  expect(seen).toEqual([{ calendarId: 3, hidden: true }])
})

test('a handler for a no-argument command still gets an object', async () => {
  const seen: unknown[] = []
  make({
    list_calendars: (args: Record<string, unknown>) => {
      seen.push(args)
      return []
    },
  })
  await commands.listCalendars()
  expect(seen).toEqual([{}])
})

test('calls records every command, and filters by name', async () => {
  const fake = make({ set_calendar_hidden: null })
  await commands.listCalendars()
  await commands.listCalendars()
  await commands.setCalendarHidden(1, false)
  expect(fake.calls().map(([cmd]) => cmd)).toEqual([
    'list_calendars',
    'list_calendars',
    'set_calendar_hidden',
  ])
  expect(fake.calls('list_calendars')).toHaveLength(2)
})

test('emit delivers a core event to the app', async () => {
  const fake = make()
  const heard: CalendarChanged[] = []
  const stop = await onCoreEvent(events.calendarChanged, (payload) => heard.push(payload))
  await fake.emit('calendarChanged', { calendarIds: [1, 2] })
  await vi.waitFor(() => expect(heard).toEqual([{ calendarIds: [1, 2] }]))
  stop()
})

test('acknowledging an outcome answers null, as the core does', async () => {
  make()
  expect(await commands.acknowledgeSyncOutcome(7)).toBeNull()
})

test('an inherited object property is not a command', async () => {
  make()
  await expect(invoke('toString')).rejects.toThrow('unexpected command toString')
})

test('ignored commands are answered but not recorded', async () => {
  const fake = fakeCore({}, { ignore: ['list_calendars'] })
  expect(await commands.listCalendars()).toEqual([])
  expect(fake.calls()).toEqual([])
  fake.close()
})

test('an unconfigured command fails loudly, naming it', async () => {
  const fake = make()
  await expect(
    commands.createEvent(
      {
        calendarId: 1,
        title: 'New Event',
        start: '2026-12-14T09:00',
        end: '2026-12-14T10:00',
      },
      'UTC',
    ),
  ).rejects.toThrow('create_event')
})

test('builders fill every required field, and overrides win', () => {
  const occurrence = anOccurrence({ title: 'Standup' })
  expect(occurrence.title).toBe('Standup')
  expect(occurrence.id).toEqual({ calendarId: 1, uid: 'Standup', recurrenceId: null })
  expect(occurrence.start).toMatchObject({ instantUtc: expect.any(String) })
  expect(aDetail(occurrence).occurrence).toBe(occurrence)
  expect(aCalendar().serverName).toBe(aCalendar().name)
  expect(aTimeEntry().customerId).toBe(1)
  expect(anAbsence().status).toBe('approved')
})
