// Copyright 2026 hrzlgnm
// SPDX-License-Identifier: MIT

import { clearMocks, mockIPC } from '@tauri-apps/api/mocks'
import { cleanup, fireEvent, render, screen } from '@testing-library/svelte'
import { afterEach, expect, test, vi } from 'vitest'
import type { CalendarView, ImportReport } from '../api'
import ImportDialog from './ImportDialog.svelte'

type Args = Record<string, unknown>

afterEach(() => {
  cleanup()
  clearMocks()
})

function calendar(id: number, name: string, isDefault = false): CalendarView {
  return {
    id,
    accountId: 1,
    name,
    serverName: name,
    displayNameOverride: null,
    defaultReminder: null,
    calendarReminderTimed: null,
    calendarReminderAllDay: null,
    sourceRemindersSilenced: false,
    gone: false,
    disabled: false,
    readOnly: false,
    color: '#6e56cf',
    hidden: false,
    isDefault,
  }
}

const calendars = [calendar(1, 'Work'), calendar(2, 'Home', true)]

const preview = {
  events: [
    {
      uid: 'one@example.org',
      summary: 'Lunch',
      allDay: false,
      series: false,
      start: '2026-12-18T13:00',
      end: '2026-12-18T14:00',
    },
    {
      uid: 'two@example.org',
      summary: '',
      allDay: true,
      series: true,
      start: '2026-12-19',
      end: '2026-12-20',
    },
  ],
  skipped: [{ summary: 'A task', reason: "a task can't be imported" }],
}

const report: ImportReport = {
  imported: [{ uid: 'one@example.org', summary: 'Lunch', href: '/dav/lunch.ics' }],
  skipped: [{ summary: null, reason: 'already in this Calendar' }],
}

function serve(previewAnswer: unknown = preview, reportAnswer: unknown = report) {
  const calls: [string, Args][] = []
  mockIPC((cmd, args) => {
    calls.push([cmd, args as Args])
    if (cmd === 'preview_ics_import') {
      if (previewAnswer instanceof Error) throw previewAnswer
      return previewAnswer
    }
    if (cmd === 'import_ics') return reportAnswer
    throw new Error(`unexpected command ${cmd}`)
  })
  return calls
}

const file = { name: 'invite.ics', bytes: [66, 69], problem: null }

test('the preview lists each Event, its skips, and preselects the default Calendar', async () => {
  const calls = serve()
  render(ImportDialog, {
    beside: null,
    file,
    calendars,
    defaultCalendarId: 2,
    zone: 'UTC',
    onclose: () => {},
  })

  expect(await screen.findByText('Lunch')).toBeTruthy()
  // The keyboard stays inside: the preview's primary action takes focus.
  expect(document.activeElement?.textContent?.trim()).toBe('Import')
  expect(screen.getByText('Untitled Event')).toBeTruthy()
  expect(screen.getByText('All day')).toBeTruthy()
  expect(screen.getByText('Series')).toBeTruthy()
  // A one-day All-day Event shows its day once, not its exclusive end.
  expect(screen.getByText('2026-12-19')).toBeTruthy()
  expect(screen.getByText('A task')).toBeTruthy()
  expect(screen.getByText("a task can't be imported")).toBeTruthy()
  expect(calls[0]).toEqual(['preview_ics_import', { content: [66, 69], displayZone: 'UTC' }])
  // The default Calendar is the one preselected.
  expect(screen.getByRole('combobox', { name: 'Calendar' }).textContent).toContain('Home')

  await fireEvent.click(screen.getByRole('button', { name: 'Import' }))
  expect(await screen.findByText('Imported')).toBeTruthy()
  expect(screen.getByText('already in this Calendar')).toBeTruthy()
  // And the report hands it to Close, not to the document body.
  expect(document.activeElement?.textContent?.trim()).toBe('Close')
  expect(calls[1]).toEqual(['import_ics', { calendarId: 2, content: [66, 69], displayZone: 'UTC' }])
})

test('another Calendar can be chosen before importing', async () => {
  const calls = serve()
  render(ImportDialog, {
    beside: null,
    file,
    calendars,
    defaultCalendarId: 2,
    zone: 'UTC',
    onclose: () => {},
  })
  await screen.findByText('Lunch')
  await fireEvent.click(screen.getByRole('combobox', { name: 'Calendar' }))
  await fireEvent.click(screen.getByRole('option', { name: 'Work' }))
  await fireEvent.click(screen.getByRole('button', { name: 'Import' }))
  expect(await screen.findByText('Imported')).toBeTruthy()
  expect(calls[1]).toEqual(['import_ics', { calendarId: 1, content: [66, 69], displayZone: 'UTC' }])
})

test('Cancel and Escape close and write nothing', async () => {
  const calls = serve()
  const closed = vi.fn()
  render(ImportDialog, {
    beside: null,
    file,
    calendars,
    defaultCalendarId: null,
    zone: 'UTC',
    onclose: closed,
  })
  await screen.findByText('Lunch')
  await fireEvent.click(screen.getByRole('button', { name: 'Cancel' }))
  expect(closed).toHaveBeenCalledTimes(1)
  await fireEvent.keyDown(screen.getByRole('dialog'), { key: 'Escape' })
  expect(closed).toHaveBeenCalledTimes(2)
  expect(calls.map(([cmd]) => cmd)).toEqual(['preview_ics_import'])
})

test('a file that cannot be read says why, with only Close', async () => {
  const calls = serve()
  render(ImportDialog, {
    beside: null,
    file: { name: 'broken.ics', bytes: null, problem: 'The file can’t be read: gone' },
    calendars,
    defaultCalendarId: null,
    zone: 'UTC',
    onclose: () => {},
  })
  expect(screen.getByText('The file can’t be read: gone')).toBeTruthy()
  expect(screen.getByRole('button', { name: 'Close' })).toBeTruthy()
  expect(screen.queryByRole('button', { name: 'Import' })).toBeNull()
  expect(calls).toEqual([])
})

test('a file with nothing importable explains instead of showing an empty list', async () => {
  serve({ events: [], skipped: [{ summary: null, reason: 'The file holds no Events' }] })
  render(ImportDialog, {
    beside: null,
    file,
    calendars,
    defaultCalendarId: null,
    zone: 'UTC',
    onclose: () => {},
  })
  expect(await screen.findByText('The file holds no Events')).toBeTruthy()
  expect(screen.getByText('Nothing in this file can be imported.')).toBeTruthy()
  expect(screen.queryByRole('button', { name: 'Import' })).toBeNull()
  expect(screen.getByRole('button', { name: 'Close' })).toBeTruthy()
})

test('an unreadable preview is an error message, not a crash', async () => {
  mockIPC((cmd) => {
    if (cmd === 'preview_ics_import') throw { kind: 'validation', message: 'not a calendar' }
    throw new Error(`unexpected command ${cmd}`)
  })
  render(ImportDialog, {
    beside: null,
    file,
    calendars,
    defaultCalendarId: null,
    zone: 'UTC',
    onclose: () => {},
  })
  expect(await screen.findByText('not a calendar')).toBeTruthy()
  expect(screen.getByRole('button', { name: 'Close' })).toBeTruthy()
})

test('a failed import keeps the preview and shows the reason', async () => {
  mockIPC((cmd) => {
    if (cmd === 'preview_ics_import') return preview
    if (cmd === 'import_ics') throw { kind: 'readOnly', message: 'Work is a read-only Calendar' }
    throw new Error(`unexpected command ${cmd}`)
  })
  render(ImportDialog, {
    beside: null,
    file,
    calendars,
    defaultCalendarId: 1,
    zone: 'UTC',
    onclose: () => {},
  })
  await screen.findByText('Lunch')
  await fireEvent.click(screen.getByRole('button', { name: 'Import' }))
  expect(await screen.findByText('Work is a read-only Calendar')).toBeTruthy()
  expect(screen.getByRole('button', { name: 'Import' })).toBeTruthy()
  expect(screen.queryByText('Imported')).toBeNull()
})

test('a recovered preview replaces the error', async () => {
  let attempts = 0
  mockIPC((cmd) => {
    if (cmd !== 'preview_ics_import') throw new Error(`unexpected command ${cmd}`)
    attempts += 1
    if (attempts === 1) throw { kind: 'validation', message: 'not a calendar' }
    return {
      events: [
        {
          uid: 'u@example.org',
          summary: 'Lunch',
          allDay: false,
          series: false,
          start: '2026-12-18T13:00',
          end: '2026-12-18T14:00',
        },
      ],
      skipped: [],
    }
  })
  const shown = render(ImportDialog, {
    beside: null,
    file,
    calendars,
    defaultCalendarId: null,
    zone: 'UTC',
    onclose: () => {},
  })
  expect(await screen.findByText('not a calendar')).toBeTruthy()
  // A new zone is a new attempt: its answer replaces the error.
  await shown.rerender({ zone: 'Europe/Berlin' })
  expect(await screen.findByText('Lunch')).toBeTruthy()
  expect(screen.queryByText('not a calendar')).toBeNull()
})
