// Copyright 2026 hrzlgnm
// SPDX-License-Identifier: MIT

// The week view with German active (#750): what tca says is German, what the
// user, a server or the core wrote stays as it is.

import { cleanup, fireEvent, render, screen, waitFor, within } from '@testing-library/svelte'
import { afterEach, beforeEach, expect, test, vi } from 'vitest'
import { parseQuick } from '../calendar/quick'
import { de, en } from '../i18n/catalogs'
import { ENGLISH, showLanguage } from '../i18n/i18n.svelte'
import {
  aCalendar,
  aDetail,
  anAbsence,
  anOccurrence,
  aTimeEntry,
  fakeCore,
  rangeReads,
  zoned,
  type FakeCore,
  type FakeOverrides,
} from '../testing/fake-core'
import WeekView from './WeekView.svelte'

const planning = anOccurrence({
  title: 'Planning',
  isSeries: true,
  start: zoned('2026-12-16T13:00:00Z'),
  end: zoned('2026-12-16T14:00:00Z'),
})
const absence = anAbsence({ startDate: '2026-12-18', endDate: '2026-12-18' })
const entry = aTimeEntry()

let core: FakeCore | undefined

async function open(overrides: FakeOverrides = {}) {
  core = fakeCore({
    list_calendars: [aCalendar({ id: 1, name: 'Work' })],
    ...rangeReads(() => ({
      occurrences: [planning],
      timeEntries: [entry],
      absences: [absence],
    })),
    get_occurrence: aDetail(planning),
    get_clockodo_status: {
      email: 'ada@example.org',
      userName: 'Ada',
      needsLogin: false,
      editLock: null,
    },
    refresh_time_entries: null,
    ...overrides,
  })
  render(WeekView, { zone: 'UTC' })
  await screen.findByRole('article', { name: /^Planning/ })
}

/** Selects and opens the one Event by keyboard. */
async function openPlanning() {
  await fireEvent.keyDown(window, { key: 'Tab' })
  await fireEvent.keyDown(window, { key: 'Enter' })
  await screen.findByRole('dialog', { name: 'Planning' })
}

const german = () => showLanguage({ preference: 'de', locale: 'de-DE' })
const openPalette = () => fireEvent.click(screen.getByRole('button', { name: /Befehle/ }))

beforeEach(() => {
  localStorage.clear()
  // Wednesday, December 16th, 2026, 10:30 UTC.
  vi.useFakeTimers({ toFake: ['Date'], now: new Date('2026-12-16T10:30:00Z') })
  german()
})

afterEach(async () => {
  cleanup()
  await new Promise((resolve) => setTimeout(resolve))
  core?.close()
  core = undefined
  vi.useRealTimers()
})

test('the header, views and lane read in German', async () => {
  await open()
  expect(screen.getByRole('button', { name: /Dezember.*KW 51/s })).toBeTruthy()
  expect(screen.getAllByRole('columnheader')[2].textContent).toContain('Mittwoch')
  expect(screen.getByRole('list', { name: 'Kalender' }).textContent).toContain('Work')
  const views = screen.getByRole('group', { name: 'Wochenansicht' })
  expect(within(views).getByRole('button', { name: 'Kalender + Zeiterfassung' })).toBeTruthy()
  await fireEvent.click(within(views).getByRole('button', { name: 'Zeiterfassung' }))
  expect(await screen.findByTitle(/^Diese Woche erfasst: /)).toBeTruthy()
  await fireEvent.click(screen.getByRole('button', { name: /KW 51/ }))
  expect(screen.getByRole('dialog', { name: 'Woche auswählen' }).textContent).toContain(
    'Dezember 2026',
  )
  expect(screen.getByRole('button', { name: 'Mittwoch, 16. Dezember 2026' })).toBeTruthy()
})

test('the palette lists German commands, its shortcuts unchanged', async () => {
  await open()
  await openPalette()
  expect(screen.getByPlaceholderText(de.week.palette.commands.placeholder)).toBeTruthy()
  const today = screen.getByRole('option', { name: /^Zu heute/ })
  expect(today.querySelector('kbd')?.textContent).toBe('t')
  await fireEvent.input(screen.getByRole('combobox', { name: 'Befehl' }), {
    target: { value: 'Zahnarzt morgen um 9' },
  })
  expect(
    await screen.findByRole('option', { name: '„Zahnarzt“ erstellen, Do 09:00–10:00 in „Work“' }),
  ).toBeTruthy()
})

test.each([
  ['English', en, /“(.+)”/, 'Lunch'],
  ['German', de, /„(.+)“/, 'Mittagessen'],
] as const)('the %s palette example is one quick create accepts', (_, catalog, quoted, title) => {
  const example = quoted.exec(catalog.week.palette.commands.placeholder)![1]
  expect(parseQuick(example, '2026-12-16', [])).toMatchObject({
    title,
    start: '2026-12-18T13:00',
    end: '2026-12-18T14:00',
    location: 'Café',
  })
})

test('the Event popover, its choices and refusals read in German', async () => {
  await open()
  await openPlanning()
  const popover = await screen.findByRole('dialog', { name: 'Planning' })
  const inside = within(popover)
  expect(inside.getByRole('textbox', { name: 'Ort' })).toBeTruthy()
  expect(inside.getByRole('group', { name: 'Erinnerungen' })).toBeTruthy()
  expect(inside.getByRole('combobox', { name: 'Sichtbarkeit' }).textContent).toContain('Öffentlich')
  expect(inside.getByRole('combobox', { name: 'Anzeigen als' }).textContent).toContain(
    'Beschäftigt',
  )
  await fireEvent.input(inside.getByRole('textbox', { name: 'Titel' }), { target: { value: '' } })
  await fireEvent.click(inside.getByRole('button', { name: /^Speichern/ }))
  expect((await inside.findByRole('alert')).textContent).toContain('Gib einen Titel ein')
})

test('every workday and its weekend refusal read in German', async () => {
  await open({
    update_event: () => {
      throw { kind: 'validation', message: 'as the core says it', field: 'weekdays' }
    },
  })
  await openPlanning()
  const inside = within(await screen.findByRole('dialog', { name: 'Planning' }))
  await fireEvent.click(inside.getByRole('combobox', { name: 'Wiederholung' }))
  await fireEvent.click(inside.getByRole('option', { name: 'Jeden Arbeitstag' }))
  await fireEvent.click(inside.getByRole('button', { name: /^Speichern/ }))
  await fireEvent.keyDown(await screen.findByRole('listbox'), { key: 'Enter' })
  expect((await inside.findByRole('alert')).textContent).toContain(
    'Wähle einen Tag von Montag bis Freitag.',
  )
})

test('an Invitation names you among its attendees in German', async () => {
  const invited = { ...planning, isInvitation: true, readOnly: true }
  const me = { email: 'ada@example.org', name: 'Ada', partstat: 'accepted', role: 'required' }
  await open({
    ...rangeReads(() => ({ occurrences: [invited], timeEntries: [], absences: [] })),
    get_occurrence: {
      ...aDetail(invited),
      occurrence: invited,
      attendees: [{ ...me, isMe: true, delivery: null }],
    },
  })
  await openPlanning()
  const attendees = await screen.findByRole('list', { name: 'Teilnehmende' })
  expect(attendees.textContent).toMatch(/Ada \(du\)\s+zugesagt/)
})

test('the scope prompt asks in German', async () => {
  await open()
  await openPlanning()
  await screen.findByRole('dialog', { name: 'Planning' })
  await fireEvent.click(screen.getByRole('button', { name: 'Löschen' }))
  const prompt = await screen.findByRole('dialog', { name: '„Planning“ löschen' })
  expect(prompt.textContent).toContain('Löschen: welche Vorkommen?')
  expect(prompt.textContent).toContain('Nur dieses')
  expect(prompt.textContent).toContain('Dieses und alle folgenden')
})

test('an open popover follows a language change', async () => {
  await open()
  await openPlanning()
  await screen.findByRole('dialog', { name: 'Planning' })
  expect(screen.getByRole('textbox', { name: 'Beschreibung' })).toBeTruthy()
  showLanguage(ENGLISH)
  await waitFor(() => expect(screen.getByRole('textbox', { name: 'Description' })).toBeTruthy())
  expect(screen.getByRole('button', { name: /December.*W51/s })).toBeTruthy()
})

test('the Absence dialog and an Absence read in German', async () => {
  await open()
  await fireEvent.click(screen.getByRole('button', { name: 'Abwesenheit buchen' }))
  const dialog = await screen.findByRole('dialog', { name: 'Abwesenheit in Clockodo buchen' })
  expect(within(dialog).getByText('Urlaub aus Kontingent')).toBeTruthy()
  expect(within(dialog).getByLabelText(/Startdatum/)).toBeTruthy()
  expect(within(dialog).getByRole('button', { name: 'Abwesenheit buchen' })).toBeTruthy()
})

test('the Track dialog reads in German, Clockodo’s names as they are', async () => {
  const pickers = {
    customers: [{ id: 1, name: 'Acme', billableDefault: true, serviceAssignments: [] }],
    projects: [],
    subprojects: [],
    services: [{ id: 5, name: 'Meetings' }],
  }
  await open({
    get_clockodo_pickers: pickers,
    get_clockodo_booking_pickers: pickers,
    get_last_used_choice: null,
    get_customer_booking_preferences: [],
  })
  await openPalette()
  await fireEvent.click(screen.getByRole('option', { name: /^Neuer Zeiteintrag/ }))
  const dialog = await screen.findByRole('dialog', { name: 'Zeiteintrag in Clockodo buchen' })
  expect(await within(dialog).findByRole('textbox', { name: 'Kunde suchen' })).toBeTruthy()
  expect(within(dialog).getByRole('button', { name: 'Acme' })).toBeTruthy()
})

test('toasts read in German, with the Undo beside them', async () => {
  await open({
    create_event: {
      upserted: [anOccurrence({ title: 'Zahnarzt' })],
      removed: [],
      undo: { id: 1, kind: 'create', title: 'Zahnarzt', reversible: true },
    },
  })
  await openPalette()
  await fireEvent.input(screen.getByRole('combobox', { name: 'Befehl' }), {
    target: { value: 'Zahnarzt morgen um 9' },
  })
  await fireEvent.click(await screen.findByRole('option', { name: /^„Zahnarzt“ erstellen/ }))
  expect(await screen.findByText('„Zahnarzt“ erstellt')).toBeTruthy()
  expect(screen.getByRole('button', { name: 'Rückgängig' })).toBeTruthy()
})

test('a US system shows days in US order', async () => {
  showLanguage({ preference: 'system', locale: 'en-US' })
  await open()
  await fireEvent.click(screen.getByRole('button', { name: /W51/ }))
  expect(screen.getByRole('button', { name: 'Wednesday, December 16, 2026' })).toBeTruthy()
})

test('refusals, read-only reasons and late toasts follow a language change', async () => {
  showLanguage(ENGLISH)
  let answer = () => {}
  await open({
    create_event: async () => {
      await new Promise<void>((resolve) => (answer = resolve))
      return { upserted: [anOccurrence({ title: 'Dentist' })], removed: [] }
    },
  })
  await fireEvent.click(screen.getByRole('button', { name: 'Book an Absence' }))
  const absence = await screen.findByRole('dialog')
  await fireEvent.input(within(absence).getByLabelText(/Start date/), { target: { value: '' } })
  await fireEvent.submit(absence.querySelector('form')!)
  const refusal = await within(absence).findByRole('alert')
  expect(refusal.textContent).toBe('start date is not a valid date')
  german()
  await waitFor(() => expect(refusal.textContent).toBe('Das Startdatum ist ungültig'))
  await fireEvent.keyDown(absence, { key: 'Escape' })

  showLanguage(ENGLISH)
  await fireEvent.click(await screen.findByRole('button', { name: /Commands/ }))
  await fireEvent.input(screen.getByRole('combobox', { name: 'Command' }), {
    target: { value: 'Dentist tomorrow at 9' },
  })
  await fireEvent.click(await screen.findByRole('option', { name: /^Create “Dentist”/ }))
  german()
  answer()
  expect(await screen.findByText('„Dentist“ erstellt')).toBeTruthy()
})

test('the open Track dialog rewords why its entry is read-only', async () => {
  await open({
    get_clockodo_status: {
      email: 'ada@example.org',
      userName: 'Ada',
      needsLogin: false,
      editLock: '2026-12-31',
    },
    get_customer_booking_preferences: [],
  })
  await fireEvent.click(await screen.findByRole('button', { name: /Acme · Website/ }))
  const dialog = await screen.findByRole('dialog', { name: /Zeiteintrag/ })
  expect(within(dialog).getByRole('note').textContent).toContain('vor der Bearbeitungssperre')
  showLanguage(ENGLISH)
  await waitFor(() =>
    expect(screen.getByRole('note').textContent).toContain('is before the edit lock'),
  )
})

test('a toast on screen follows a language change', async () => {
  showLanguage(ENGLISH)
  const answers = [
    () => {
      throw { kind: 'internal', message: 'raw', tried: [], diagnosticId: 'a1' }
    },
    () => ({ upserted: [anOccurrence({ title: 'Dentist' })], removed: [] }),
  ]
  await open({ create_event: () => answers.shift()!() })
  const create = async () => {
    await fireEvent.click(screen.getByRole('button', { name: /Commands/ }))
    await fireEvent.input(screen.getByRole('combobox', { name: 'Command' }), {
      target: { value: 'Dentist tomorrow at 9' },
    })
    await fireEvent.click(await screen.findByRole('option', { name: /^Create “Dentist”/ }))
  }
  await create()
  expect(await screen.findByText('Something went wrong inside tca (ref a1).')).toBeTruthy()
  german()
  expect(await screen.findByText('In tca ist etwas schiefgelaufen (Ref. a1).')).toBeTruthy()

  showLanguage(ENGLISH)
  await waitFor(() => expect(screen.getByRole('button', { name: /Commands/ })).toBeTruthy())
  await create()
  expect(await screen.findByText('Created “Dentist”')).toBeTruthy()
  german()
  expect(await screen.findByText('„Dentist“ erstellt')).toBeTruthy()
})
