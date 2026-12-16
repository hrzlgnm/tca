// Copyright 2026 hrzlgnm
// SPDX-License-Identifier: MIT

import { clearMocks, mockIPC } from '@tauri-apps/api/mocks'
import { afterEach, expect, test } from 'vitest'
import {
  apiError,
  deleteEvent,
  getOccurrence,
  getRange,
  createEvent,
  updateEvent,
  undoChange,
  type OccurrenceId,
} from './api'

type Args = Record<string, unknown>

afterEach(() => clearMocks())

function record(answer: unknown = null) {
  const calls: [string, Args][] = []
  mockIPC((cmd, args) => {
    calls.push([cmd, args as Args])
    return answer
  })
  return calls
}

const standup: OccurrenceId = { calendarId: 1, uid: 'standup@tca', recurrenceId: null }

test('calendar commands send the argument names the core reads', async () => {
  const calls = record()
  const query = {
    fromDate: '2026-12-14',
    toDate: '2026-12-20',
    calendarIds: [1],
    displayZone: 'Europe/Berlin',
    includeTimeEntries: false,
  }
  await getRange(query)
  await getOccurrence(standup, 'Europe/Berlin')
  await updateEvent(standup, { title: 'Daily' }, 'all', 'Europe/Berlin')
  const lunch = {
    calendarId: 1,
    title: 'Lunch',
    allDay: false,
    start: '2026-12-18T13:00',
    end: '2026-12-18T14:00',
  }
  await createEvent(lunch, 'Europe/Berlin')
  await deleteEvent(standup, 'all', 'Europe/Berlin')
  await undoChange(7)
  expect(calls).toEqual([
    ['get_range', { query }],
    ['get_occurrence', { id: standup, displayZone: 'Europe/Berlin' }],
    [
      'update_event',
      { id: standup, fields: { title: 'Daily' }, scope: 'all', displayZone: 'Europe/Berlin' },
    ],
    ['create_event', { event: lunch, displayZone: 'Europe/Berlin' }],
    ['delete_event', { id: standup, scope: 'all', displayZone: 'Europe/Berlin' }],
    ['undo_change', { changeId: 7 }],
  ])
})

test('the display zone defaults to the system zone', async () => {
  const calls = record()
  await getOccurrence(standup)
  const zone = Intl.DateTimeFormat().resolvedOptions().timeZone
  expect(calls[0][1].displayZone).toBe(zone)
})

test('a rejected command reads as its kind and message', async () => {
  mockIPC(() => {
    throw { kind: 'alreadySynced', message: 'this change already reached the server' }
  })
  const err = await undoChange(1).catch(apiError)
  expect(err).toEqual({
    kind: 'alreadySynced',
    message: 'this change already reached the server',
  })
  expect(apiError(new Error('boom'))).toEqual({ kind: 'internal', message: 'Error: boom' })
})
