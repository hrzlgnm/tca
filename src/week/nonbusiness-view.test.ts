// Copyright 2026 hrzlgnm
// SPDX-License-Identifier: MIT

// Nonbusiness days in the day lane (#600).

import { cleanup, fireEvent, render, screen, waitFor } from '@testing-library/svelte'
import { afterEach, beforeEach, expect, test, vi } from 'vitest'
import type { AbsenceView, NonbusinessDayView, TimeEntryView, TimeTrackerStatus } from '../contract'
import {
  aCalendar,
  aNonbusinessDay,
  anAbsence,
  aTimeEntry,
  fakeCore,
  rangeReads,
} from '../testing/fake-core'
import type { FakeCore } from '../testing/fake-core'
import { columns, weekDays } from '../shared/layout'
import WeekView from './WeekView.svelte'

const ada: TimeTrackerStatus = {
  email: 'ada@example.org',
  userName: 'Ada',
  needsLogin: false,
  editLock: null,
}

let core: FakeCore | undefined

/** Renders the week of Monday 2026-12-14 with `days` in it. */
function show(
  days: NonbusinessDayView[],
  served: {
    tracker?: TimeTrackerStatus | null
    entries?: TimeEntryView[]
    absences?: AbsenceView[]
  } = {},
) {
  core = fakeCore({
    list_calendars: [aCalendar({ id: 1, name: 'Work' })],
    ...rangeReads(() => ({
      timeEntries: served.entries ?? [],
      absences: served.absences,
      nonbusinessDays: days,
    })),
    get_clockodo_status: served.tracker === undefined ? ada : served.tracker,
  })
  render(WeekView, { zone: 'UTC' })
}

const mark = (name: string) => screen.findByTitle(name)
const backdrop = (label: HTMLElement) => label.closest<HTMLElement>('.nonbusiness')!
const settled = () => waitFor(() => expect(core!.calls('get_time_tracking_range')).not.toEqual([]))

beforeEach(() => {
  vi.useFakeTimers({ toFake: ['Date'], now: new Date('2026-12-15T10:00:00Z') })
  localStorage.clear()
})
/** Unmounts and closes the fake, once the listeners are gone. */
async function leave() {
  cleanup()
  await new Promise((resolve) => setTimeout(resolve))
  core?.close()
  core = undefined
}
afterEach(async () => {
  await leave()
  localStorage.clear()
  vi.useRealTimers()
})

test('the combined view names a Nonbusiness day without Time entries, and tracks no total on it', async () => {
  show([aNonbusinessDay()])
  expect((await mark('Founders Day')).textContent).toContain('Founders Day')
  expect(screen.queryByText('half day')).toBeNull()
  expect(screen.queryByTitle(/^Tracked/)).toBeNull()
})

test('a day with Time entries keeps them and its total beside the mark', async () => {
  show([aNonbusinessDay({ date: '2026-12-14' })], { entries: [aTimeEntry()] })
  await mark('Founders Day')
  expect(await screen.findByRole('button', { name: /Mockups/ })).toBeTruthy()
  expect(screen.getByTitle('Tracked 1h')).toBeTruthy()
})

test('the Time entries view gives the mark the whole day', async () => {
  localStorage.setItem('tca.weekView', 'entries')
  show([aNonbusinessDay()])
  const wide = parseFloat(backdrop(await mark('Founders Day')).style.width)
  await leave()
  localStorage.setItem('tca.weekView', 'combined')
  show([aNonbusinessDay()])
  expect(parseFloat(backdrop(await mark('Founders Day')).style.width)).toBeLessThan(wide)
})

test('a half day says so', async () => {
  show([aNonbusinessDay({ halfDay: true })])
  expect((await mark('Founders Day, half day')).textContent).toMatch(/Founders Day.*half day/s)
})

test('two Nonbusiness days on one date show both names', async () => {
  show([aNonbusinessDay(), aNonbusinessDay({ name: 'Harbour Day' })])
  expect((await mark('Founders Day · Harbour Day')).textContent).toContain('Harbour Day')
})

test('the Calendar view draws no mark', async () => {
  localStorage.setItem('tca.weekView', 'calendar')
  show([aNonbusinessDay()])
  await settled()
  await waitFor(() => expect(screen.queryByText('Loading week…')).toBeNull())
  expect(screen.queryByText('Founders Day')).toBeNull()
})

test('without a Time tracker nothing is drawn', async () => {
  show([aNonbusinessDay()], { tracker: null })
  await settled()
  await waitFor(() => expect(screen.queryByText('Loading week…')).toBeNull())
  expect(screen.queryByText('Founders Day')).toBeNull()
})

test('a tracker that needs login dims the mark', async () => {
  show([aNonbusinessDay()], { tracker: { ...ada, needsLogin: true } })
  expect(backdrop(await mark('Founders Day')).className).toContain('stale')
})

test('a day outside the shown week is not drawn', async () => {
  show([aNonbusinessDay(), aNonbusinessDay({ date: '2026-12-25', name: 'Christmas Day' })])
  await mark('Founders Day')
  expect(screen.queryByText('Christmas Day')).toBeNull()
})

/** Drags down the lane from the mark's own label, `minutes` to 14:00. */
async function dragFrom(label: HTMLElement, minutes = 12 * 60) {
  const grid = document.querySelector<HTMLElement>('.grid')!
  grid.getBoundingClientRect = () => new DOMRect(0, 0, 700, 24 * 60)
  const column = columns(weekDays('2026-12-16'), '2026-12-15')[2]
  const clientX = ((column.left + column.width * 0.82) / 100) * 700
  await fireEvent.pointerDown(label, { clientX, clientY: minutes, button: 0, pointerId: 1 })
  await fireEvent.pointerMove(grid, { clientX, clientY: 14 * 60, pointerId: 1 })
}

test('a press on the mark books the lane like any other day', async () => {
  show([aNonbusinessDay()])
  await dragFrom(await mark('Founders Day'))
  expect((await screen.findByTestId('lane-preview')).textContent).toContain('12:00 – 14:00')
})

test('the mark lifts no refusal: a locked day still starts no booking under it', async () => {
  show([aNonbusinessDay()], { tracker: { ...ada, editLock: '2026-12-17' } })
  await dragFrom(await mark('Founders Day'))
  expect(screen.queryByTestId('lane-preview')).toBeNull()
})

test('the mark lifts no refusal: an Absence still blocks presses under it', async () => {
  show([aNonbusinessDay()], {
    absences: [anAbsence({ startDate: '2026-12-16', endDate: '2026-12-16' })],
  })
  const label = await mark('Founders Day')
  await dragFrom(label)
  expect(screen.queryByTestId('lane-preview')).toBeNull()
  await fireEvent.dblClick(label, { clientX: 300, clientY: 12 * 60 })
  expect(screen.queryByRole('dialog')).toBeNull()
})

test('a half-day Absence leaves the afternoon bookable from the mark', async () => {
  show([aNonbusinessDay()], { absences: [anAbsence({ halfDay: true })] })
  await dragFrom(await mark('Founders Day'))
  expect((await screen.findByTestId('lane-preview')).textContent).toContain('12:00 – 14:00')
})

test('a press on the mark over a Time entry books nothing on top of it', async () => {
  show([aNonbusinessDay()], {
    entries: [aTimeEntry({ start: '2026-12-16T11:00:00Z', end: '2026-12-16T13:00:00Z' })],
  })
  await screen.findByRole('button', { name: /Mockups/ })
  const label = await mark('Founders Day')
  await dragFrom(label)
  expect(screen.queryByTestId('lane-preview')).toBeNull()
  await fireEvent.dblClick(label, { clientX: 300, clientY: 12 * 60 })
  expect(screen.queryByRole('dialog')).toBeNull()
})

test('a hidden weekend takes its marks along', async () => {
  localStorage.setItem('tca.showWeekend', 'false')
  show([aNonbusinessDay(), aNonbusinessDay({ date: '2026-12-19', name: 'Saturday Fair' })])
  await mark('Founders Day')
  expect(screen.queryByText('Saturday Fair')).toBeNull()
})

test('a press on the mark goes by where it lands, not the snapped quarter hour', async () => {
  show([aNonbusinessDay()], {
    entries: [aTimeEntry({ start: '2026-12-16T12:00:00Z', end: '2026-12-16T13:00:00Z' })],
  })
  await screen.findByRole('button', { name: /Mockups/ })
  const label = await mark('Founders Day')
  // Still on the entry, though it snaps to its end.
  await dragFrom(label, 12 * 60 + 56)
  expect(screen.queryByTestId('lane-preview')).toBeNull()
  // Empty lane, though it snaps to the entry's start.
  await dragFrom(label, 11 * 60 + 56)
  expect(await screen.findByTestId('lane-preview')).toBeTruthy()
})

test('a half-day Absence refuses up to noon itself, not the snapped quarter hour', async () => {
  show([aNonbusinessDay()], { absences: [anAbsence({ halfDay: true })] })
  await dragFrom(await mark('Founders Day'), 11 * 60 + 56)
  expect(screen.queryByTestId('lane-preview')).toBeNull()
})

test('a half-day Absence on a half Nonbusiness day blocks its morning only, and the mark still says half day', async () => {
  show([aNonbusinessDay({ halfDay: true })], { absences: [anAbsence({ halfDay: true })] })
  const label = await mark('Founders Day, half day')
  expect(label.textContent).toMatch(/Founders Day.*half day/s)
  await dragFrom(label, 9 * 60)
  expect(screen.queryByTestId('lane-preview')).toBeNull()
  await dragFrom(label, 12 * 60)
  expect((await screen.findByTestId('lane-preview')).textContent).toContain('12:00 – 14:00')
})
