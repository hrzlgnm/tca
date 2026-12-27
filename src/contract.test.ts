// Copyright 2026 hrzlgnm
// SPDX-License-Identifier: MIT

import { clearMocks, mockIPC } from '@tauri-apps/api/mocks'
import { afterEach, expect, test } from 'vitest'
import { apiError, commands, displayZone, type AbsenceBooking, type OccurrenceId } from './contract'
import { showLanguage } from './i18n/i18n.svelte'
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
  }
  await commands.getCalendarRange(query)
  await commands.getOccurrence(standup, 'Europe/Berlin')
  await commands.updateEvent(standup, { title: 'Daily' }, 'all', 'Europe/Berlin')
  const lunch = {
    calendarId: 1,
    title: 'Lunch',
    allDay: false,
    start: '2026-12-18T13:00',
    end: '2026-12-18T14:00',
  }
  await commands.createEvent(lunch, 'Europe/Berlin')
  await commands.deleteEvent(standup, 'all', 'Europe/Berlin')
  expect(calls).toEqual([
    ['get_calendar_range', { query }],
    ['get_occurrence', { id: standup, displayZone: 'Europe/Berlin' }],
    [
      'update_event',
      { id: standup, fields: { title: 'Daily' }, scope: 'all', displayZone: 'Europe/Berlin' },
    ],
    ['create_event', { event: lunch, displayZone: 'Europe/Berlin' }],
    ['delete_event', { id: standup, scope: 'all', displayZone: 'Europe/Berlin' }],
  ])
})

test('the app version is read without arguments', async () => {
  const calls = record({ get_app_version: '9.8.7' })
  expect(await commands.getAppVersion()).toBe('9.8.7')
  expect(calls.map(([command, args]) => [command, args ?? {}])).toEqual([['get_app_version', {}]])
})

test('the display zone is the system zone', () => {
  expect(displayZone()).toBe(Intl.DateTimeFormat().resolvedOptions().timeZone)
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
  await commands.bookAbsence(booking)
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
  expect(await commands.bookAbsence(booking)).toEqual(absence)
})

test('a rejection forwards only structure, never its message', async () => {
  const sent: unknown[] = []
  mockIPC((cmd, args) => {
    if (cmd === 'forward_frontend_log') sent.push(args)
    return null
  })
  const failure = { kind: 'internal', message: 'CANARY secret title' }
  apiError(failure)
  // Displayed again: no second record for the same failure.
  apiError(failure)
  await Promise.resolve()
  await Promise.resolve()
  expect(sent).toHaveLength(1)
  expect(JSON.stringify(sent[0])).not.toContain('CANARY')
  expect(sent[0]).toMatchObject({
    level: 'error',
    category: 'frontend',
    operation: 'command',
    errorKind: 'internal',
  })
  clearMocks()
})

test('a rejected command reads as its kind and message', () => {
  expect(apiError({ kind: 'network', message: 'offline' })).toEqual({
    kind: 'network',
    message: 'offline',
  })
  expect(apiError(new Error('boom'))).toEqual({ kind: 'internal', message: 'Error: boom' })
  expect(
    apiError({ kind: 'validation', message: 'bad', field: 'weekdays', tried: ['https://a'] }),
  ).toEqual({ kind: 'validation', message: 'bad', field: 'weekdays', tried: ['https://a'] })
  // An internal failure with a reference shows the generic message and it.
  expect(
    apiError({ kind: 'internal', message: 'local store: disk on fire', diagnosticId: '4f2a' }),
  ).toEqual({
    kind: 'internal',
    message: 'Something went wrong inside tca (ref 4f2a).',
    diagnosticId: '4f2a',
  })
  // A reference the log cannot hold is dropped, and the message stays hidden.
  for (const diagnosticId of ['4F2A', 'not hex', '', '0123456789abcdef0'])
    expect(apiError({ kind: 'internal', message: 'disk secret', diagnosticId })).toEqual({
      kind: 'internal',
      message: 'Something went wrong inside tca.',
    })
  // Without one, the frontend wrote the message itself.
  expect(apiError({ kind: 'internal', message: 'The file could not be read.' })).toEqual({
    kind: 'internal',
    message: 'The file could not be read.',
  })
  // Only internal failures have one.
  expect(apiError({ kind: 'readOnly', message: 'no', diagnosticId: '4f2a' })).toEqual({
    kind: 'readOnly',
    message: 'no',
  })
  // An unknown field is dropped; the kind passes through as the core sent it.
  expect(apiError({ kind: 'readOnly', message: 'no', field: 'nope' })).toEqual({
    kind: 'readOnly',
    message: 'no',
  })
  // Inherited object names are not fields either.
  expect(apiError({ kind: 'readOnly', message: 'no', field: 'toString' })).toEqual({
    kind: 'readOnly',
    message: 'no',
  })
})

test('the spelling check sends only the text, and takes the model answer as is', async () => {
  const calls = record({ check_spelling: [{ start: 2, end: 5, replacement: 'Haus' }] })
  expect(await commands.checkSpelling('Das Haus')).toEqual([
    { start: 2, end: 5, replacement: 'Haus' },
  ])
  expect(calls).toEqual([['check_spelling', { text: 'Das Haus' }]])
})

test('no model answer reads as null', async () => {
  record()
  expect(await commands.checkSpelling('Das Haus')).toBeNull()
})

test('the AI availability ask answers only a boolean, carrying nothing', async () => {
  const calls = record({ spell_model_enabled: true })
  expect(await commands.spellModelEnabled()).toBe(true)
  expect(calls).toEqual([['spell_model_enabled', {}]])
})

test('import commands send the file bytes and the target Calendar', async () => {
  const calls = record({
    preview_ics_import: { imported: [], skipped: [] },
    import_ics: { imported: [], skipped: [] },
  })
  await commands.previewIcsImport([66, 69], 'Europe/Berlin')
  await commands.importIcs(7, [66, 69], 'Europe/Berlin')
  await commands.takeOpenedIcs()
  expect(calls).toEqual([
    ['preview_ics_import', { content: [66, 69], displayZone: 'Europe/Berlin' }],
    ['import_ics', { calendarId: 7, content: [66, 69], displayZone: 'Europe/Berlin' }],
    ['take_opened_ics', {}],
  ])
})

test('an internal failure is worded in the language it is read in, a core message never', () => {
  const internal = apiError({ kind: 'internal', message: 'raw', diagnosticId: 'a1' })
  const refusal = apiError({ kind: 'validation', message: 'the title is empty' })
  expect(internal.message).toBe('Something went wrong inside tca (ref a1).')
  showLanguage({ preference: 'de', locale: 'de-DE' })
  expect(internal.message).toBe('In tca ist etwas schiefgelaufen (Ref. a1).')
  expect(refusal.message).toBe('the title is empty')
})

test('a non-object rejection becomes an internal error and an unknown field is dropped', () => {
  const forwarded: unknown[] = []
  mockIPC((cmd, args) => {
    if (cmd === 'forward_frontend_log') forwarded.push(args)
    return null
  })
  expect(apiError('plain failure')).toEqual({ kind: 'internal', message: 'plain failure' })
  expect(apiError(null)).toEqual({ kind: 'internal', message: 'null' })
  expect(
    apiError({ kind: 'validation', message: 'bad', field: 'unknown', tried: [1, 'a'] }),
  ).toEqual({
    kind: 'validation',
    message: 'bad',
    tried: ['1', 'a'],
  })
  expect(
    apiError({ kind: 'internal', message: 'raw', diagnosticId: '1234567890abcdef' }),
  ).toMatchObject({ diagnosticId: '1234567890abcdef' })
  clearMocks()
  expect(forwarded.length).toBeGreaterThanOrEqual(3)
})
