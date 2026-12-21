// Copyright 2026 hrzlgnm
// SPDX-License-Identifier: MIT

import { afterEach, expect, test } from 'vitest'
import {
  apiError,
  bookAbsence,
  checkSpelling,
  deleteEvent,
  getOccurrence,
  getRange,
  importIcs,
  previewIcsImport,
  takeOpenedIcs,
  createEvent,
  updateEvent,
  spellModelEnabled,
  type AbsenceBooking,
  type OccurrenceId,
} from './api'
import { fakeCore, type FakeCore } from './testing/fake-core'

/** The fake serving the current test, closed after it. */
let core: FakeCore | undefined

afterEach(() => {
  core?.close()
  core = undefined
})

function record(overrides: Record<string, unknown> = {}) {
  core = fakeCore(overrides)
  return core.calls()
}

const standup: OccurrenceId = { calendarId: 1, uid: 'standup@tca', recurrenceId: null }

test('calendar commands send the argument names the core reads', async () => {
  const calls = record({ update_event: null, create_event: null, delete_event: null })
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
  expect(calls).toEqual([
    ['get_range', { query }],
    ['get_occurrence', { id: standup, displayZone: 'Europe/Berlin' }],
    [
      'update_event',
      { id: standup, fields: { title: 'Daily' }, scope: 'all', displayZone: 'Europe/Berlin' },
    ],
    ['create_event', { event: lunch, displayZone: 'Europe/Berlin' }],
    ['delete_event', { id: standup, scope: 'all', displayZone: 'Europe/Berlin' }],
  ])
})

test('the display zone defaults to the system zone', async () => {
  const calls = record()
  await getOccurrence(standup)
  const zone = Intl.DateTimeFormat().resolvedOptions().timeZone
  expect(calls[0][1].displayZone).toBe(zone)
})

test('absence commands send the fields the core reads, nulls included', async () => {
  const calls = record({ book_absence: null })
  const booking: AbsenceBooking = {
    absenceType: 3,
    startDate: '2026-12-21',
    endDate: null,
    halfDay: false,
    countHours: 2.5,
    sickNote: false,
    note: '',
    publicNote: '',
    expectedLogin: null,
  }
  await bookAbsence(booking)
  expect(calls).toEqual([['book_absence', { booking }]])
})

test('an Absence result round-trips through the typed client', async () => {
  const absence = {
    id: 77,
    startDate: '2026-12-21',
    endDate: '2026-12-21',
    absenceType: 3,
    status: 'approved' as const,
    halfDay: false,
    countHours: 2.5,
    countDays: 0.5,
  }
  core = fakeCore({ book_absence: absence })
  const booking = {
    absenceType: 3,
    startDate: '2026-12-21',
    endDate: null,
    halfDay: false,
    countHours: 2.5,
    sickNote: false,
    note: '',
    publicNote: '',
    expectedLogin: null,
  }
  expect(await bookAbsence(booking)).toEqual(absence)
})

test('a rejected mutation reads as its kind and message', async () => {
  core = fakeCore({
    update_event: () => {
      throw { kind: 'network', message: 'offline' }
    },
  })
  const err = await updateEvent(standup, { title: 'Daily' }, 'all').catch(apiError)
  expect(err).toEqual({
    kind: 'network',
    message: 'offline',
  })
  expect(apiError(new Error('boom'))).toEqual({ kind: 'internal', message: 'Error: boom' })
  expect(
    apiError({ kind: 'validation', message: 'bad', field: 'weekdays', tried: ['https://a'] }),
  ).toEqual({ kind: 'validation', message: 'bad', field: 'weekdays', tried: ['https://a'] })
  // An unknown field is dropped; the kind passes through as the core sent it.
  expect(apiError({ kind: 'readOnly', message: 'no', field: 'nope' })).toEqual({
    kind: 'readOnly',
    message: 'no',
  })
})

test('the spelling check sends only the text, and takes the model answer as is', async () => {
  const calls = record({ check_spelling: [{ start: 2, end: 5, replacement: 'Haus' }] })
  expect(await checkSpelling('Das Haus')).toEqual([{ start: 2, end: 5, replacement: 'Haus' }])
  expect(calls).toEqual([['check_spelling', { text: 'Das Haus' }]])
})

test('no model answer reads as null', async () => {
  record()
  expect(await checkSpelling('Das Haus')).toBeNull()
})

test('the AI availability ask answers only a boolean, carrying nothing', async () => {
  const calls = record({ spell_model_enabled: true })
  expect(await spellModelEnabled()).toBe(true)
  expect(calls).toEqual([['spell_model_enabled', {}]])
})

test('import commands send the file bytes and the target Calendar', async () => {
  const calls = record({
    preview_ics_import: { imported: [], skipped: [] },
    import_ics: { imported: [], skipped: [] },
  })
  await previewIcsImport([66, 69], 'Europe/Berlin')
  await importIcs(7, [66, 69], 'Europe/Berlin')
  await takeOpenedIcs()
  expect(calls).toEqual([
    ['preview_ics_import', { content: [66, 69], displayZone: 'Europe/Berlin' }],
    ['import_ics', { calendarId: 7, content: [66, 69], displayZone: 'Europe/Berlin' }],
    ['take_opened_ics', {}],
  ])
})
