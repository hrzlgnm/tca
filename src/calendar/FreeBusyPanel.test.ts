// Copyright 2026 hrzlgnm
// SPDX-License-Identifier: MIT

// The finder's own edges, rendered directly: a real fall-back, where the
// wall clock repeats and a busy block can read end-before-start.

import { cleanup, fireEvent, render, screen, within } from '@testing-library/svelte'
import { afterEach, expect, test } from 'vitest'
import type { FreeBusyView } from '../contract'
import { fakeCore, type FakeCore } from '../testing/fake-core'
import { showLanguage } from '../i18n/i18n.svelte'
import FreeBusyPanel from './FreeBusyPanel.svelte'

let core: FakeCore | undefined

afterEach(() => {
  cleanup()
  core?.close()
  core = undefined
})

const view = (overrides: Partial<FreeBusyView> = {}): FreeBusyView => ({
  own: [],
  attendees: [],
  from: '2026-10-25T00:00',
  to: '2026-11-01T00:00',
  unavailable: null,
  ...overrides,
})

async function finder(
  answer: FreeBusyView,
  taken: string[] = [],
  start = '2026-10-25T02:30',
  end = '2026-10-25T03:30',
) {
  core = fakeCore({ get_free_busy: () => answer })
  render(FreeBusyPanel, {
    attendees: [{ address: 'ann@example.com', name: 'Ann', role: 'required' }],
    calendarId: 1,
    start,
    end,
    zone: 'Europe/Berlin',
    onclose: () => {},
    ontake: (from: string, to: string) => taken.push(`${from}/${to}`),
  })
  return { taken }
}

test('across a real fall-back, a busy block that reads backwards still blocks', async () => {
  const { taken } = await finder(
    view({
      attendees: [
        {
          address: 'ann@example.com',
          name: 'Ann',
          // 02:45 CEST to 02:15 CET: the wall clock runs backwards, the
          // instants do not.
          busy: [
            {
              start: '2026-10-25T02:45',
              end: '2026-10-25T02:15',
              startUtc: '2026-10-25T00:45:00Z',
              endUtc: '2026-10-25T01:15:00Z',
            },
          ],
          unknown: null,
          required: true,
        },
      ],
    }),
  )
  const row = await screen.findByRole('group', { name: /^Ann/ })
  expect(row.getAttribute('aria-label')).toContain('busy 02:45–02:15 (30 min)')
  await fireEvent.click(screen.getByRole('button', { name: 'Next free' }))
  // The block is over at 01:15Z, after the repeated hour: the next slot
  // starts past it, not inside the fold.
  const use = screen.getByRole('button', { name: 'Use 03:00–04:00' })
  await fireEvent.click(use)
  expect(taken).toEqual(['2026-10-25T03:00/2026-10-25T04:00'])
})

test('an ordered wall pair that crosses the fall-back still blocks every pass', async () => {
  await finder(
    view({
      attendees: [
        {
          address: 'ann@example.com',
          name: 'Ann',
          busy: [
            {
              // 02:10 CEST to 02:20 CET: the labels are in order, but the
              // block really runs 00:10-01:20Z.
              start: '2026-10-25T02:10',
              end: '2026-10-25T02:20',
              startUtc: '2026-10-25T00:10:00Z',
              endUtc: '2026-10-25T01:20:00Z',
            },
          ],
          unknown: null,
          required: true,
        },
      ],
    }),
  )
  await screen.findByRole('group', { name: /^Ann/ })
  await fireEvent.click(screen.getByRole('button', { name: 'Next free' }))
  // 02:30 on the form's first pass is 00:30Z, inside the block: the next
  // suggested slot is after the repeated hour.
  expect(screen.getByRole('button', { name: 'Use 03:00–04:00' })).toBeTruthy()
})

test('an off-grid kept start still searches the nearest grid time', async () => {
  await finder(
    view({
      attendees: [
        {
          address: 'ann@example.com',
          name: 'Ann',
          busy: [],
          unknown: null,
          required: true,
        },
      ],
    }),
    [],
    // 10:07-11:07: an off-grid time carried in from another client.
    '2026-10-25T10:07',
    '2026-10-25T11:07',
  )
  await screen.findByRole('group', { name: /^Ann/ })
  await fireEvent.click(screen.getByRole('button', { name: 'Next free' }))
  // The nearest grid candidate after 10:07 is 10:15, not 10:30.
  expect(screen.getByRole('button', { name: /^Use 10:15/ })).toBeTruthy()
  await fireEvent.click(screen.getByRole('button', { name: 'Previous free' }))
  // And the nearest one before 10:15 is 10:00.
  expect(screen.getByRole('button', { name: /^Use 10:00/ })).toBeTruthy()
})

test('Longer from an off-grid start keeps the moved end on the quarter hour', async () => {
  const { taken } = await finder(
    view({
      attendees: [
        {
          address: 'ann@example.com',
          name: 'Ann',
          busy: [],
          unknown: null,
          required: true,
        },
      ],
    }),
    [],
    '2026-10-25T10:07',
    '2026-10-25T11:07',
  )
  await screen.findByRole('group', { name: /^Ann/ })
  await fireEvent.click(screen.getByRole('button', { name: 'Longer' }))
  await fireEvent.click(screen.getByRole('button', { name: /^Use / }))
  // The kept start stays 10:07; the moved end is snapped to 11:30 so the
  // form's quarter-hour rule accepts it.
  expect(taken).toEqual(['2026-10-25T10:07/2026-10-25T11:30'])
})

test('previous free never steps before the loaded week in an eastern zone', async () => {
  core = fakeCore({
    get_free_busy: () =>
      view({
        attendees: [
          {
            address: 'ann@example.com',
            name: 'Ann',
            // 00:00-00:45 wall in Tokyo, so the search walks back to the
            // range start and no further.
            busy: [
              {
                start: '2026-10-25T00:00',
                end: '2026-10-25T00:45',
                startUtc: '2026-10-24T15:00:00Z',
                endUtc: '2026-10-24T15:45:00Z',
              },
            ],
            unknown: null,
            required: true,
          },
        ],
      }),
  })
  render(FreeBusyPanel, {
    attendees: [{ address: 'ann@example.com', name: 'Ann', role: 'required' }],
    calendarId: 1,
    start: '2026-10-25T00:45',
    end: '2026-10-25T01:45',
    zone: 'Asia/Tokyo',
    onclose: () => {},
    ontake: () => {},
  })
  await screen.findByRole('group', { name: /^Ann/ })
  await fireEvent.click(screen.getByRole('button', { name: 'Previous free' }))
  // The loaded week starts at 00:00 wall; nothing before it is searched and
  // announced as free.
  expect(screen.getByRole('status').textContent).toContain('No free time before this')
})

test('a busy block over a fall-back keeps its written wall extent', async () => {
  await finder(
    view({
      attendees: [
        {
          address: 'ann@example.com',
          name: 'Ann',
          busy: [
            {
              // 01:45 CEST to 03:15 CET: four real hours across the repeat,
              // already in wall order.
              start: '2026-10-25T01:45',
              end: '2026-10-25T03:15',
              startUtc: '2026-10-24T23:45:00Z',
              endUtc: '2026-10-25T02:15:00Z',
            },
          ],
          unknown: null,
          required: true,
        },
      ],
    }),
  )
  const row = await screen.findByRole('group', { name: /^Ann/ })
  expect(row.getAttribute('aria-label')).toContain('busy 01:45–03:15')
})

test('the finder reads in German when German is active', async () => {
  showLanguage({ preference: 'de', locale: 'de-DE' })
  await finder(view())
  expect(await screen.findByRole('group', { name: /^Du \(deine eigenen Termine\)/ })).toBeTruthy()
  await fireEvent.click(screen.getByRole('button', { name: 'Nächste freie Zeit' }))
  expect(await screen.findByText(/^Freie Zeit: /)).toBeTruthy()
})

test('the finder shows its loading status and a failure, accepting a missing time', async () => {
  let reject!: (error: unknown) => void
  core = fakeCore({
    get_free_busy: () => new Promise((_, fail) => (reject = fail)),
  })
  render(FreeBusyPanel, {
    attendees: [{ address: 'ann@example.com', name: 'Ann', role: 'required' }],
    calendarId: 1,
    start: '2026-10-25',
    end: '2026-10-25T01:00',
    zone: 'UTC',
    onclose: () => {},
    ontake: () => {},
  })
  expect(screen.getByRole('status').textContent).toContain('Asking when everyone is free')
  reject({ kind: 'internal', message: 'free/busy failed' })
  expect((await screen.findByRole('alert')).textContent).toContain('free/busy failed')
})

test('unknown time beside known busy time, optional rows, and a fully blocked week', async () => {
  await finder(
    view({
      attendees: [
        {
          address: 'ann@example.com',
          name: 'Ann',
          busy: [
            {
              start: '2026-10-25T09:00',
              end: '2026-10-25T10:00',
              startUtc: '2026-10-25T09:00:00Z',
              endUtc: '2026-10-25T10:00:00Z',
            },
          ],
          unknown: 'the rest is unknown',
          required: false,
        },
      ],
    }),
  )
  const row = await screen.findByRole('group', { name: /^Ann/ })
  expect(row.getAttribute('aria-label')).toContain('busy 10:00–11:00; the rest is unknown')
  expect(screen.getByText(/optional/)).toBeTruthy()
  expect(screen.getByText(/What is unknown does not count as busy/)).toBeTruthy()
})

test('next free says when the whole loaded week is busy', async () => {
  await finder(
    view({
      attendees: [
        {
          address: 'ann@example.com',
          name: 'Ann',
          busy: [
            {
              start: '2026-10-25T00:00',
              end: '2026-11-01T00:00',
              startUtc: '2026-10-25T00:00:00Z',
              endUtc: '2026-11-01T00:00:00Z',
            },
          ],
          unknown: null,
          required: true,
        },
      ],
    }),
  )
  await screen.findByRole('group', { name: /^Ann/ })
  await fireEvent.click(screen.getByRole('button', { name: 'Next free' }))
  expect(screen.getByRole('status').textContent).toContain('No free time after this')
})

test('Escape closes the finder', async () => {
  let closed = 0
  core = fakeCore({ get_free_busy: () => view() })
  render(FreeBusyPanel, {
    attendees: [{ address: 'ann@example.com', name: 'Ann', role: 'required' }],
    calendarId: 1,
    start: '2026-10-25T02:30',
    end: '2026-10-25T03:30',
    zone: 'Europe/Berlin',
    onclose: () => closed++,
    ontake: () => {},
  })
  const panel = await screen.findByLabelText('Find a time')
  await fireEvent.keyDown(panel, { key: 'Escape' })
  expect(closed).toBe(1)
  await fireEvent.keyDown(panel, { key: 'x' })
  expect(closed).toBe(1)
})

test('an open finder follows a language change', async () => {
  await finder(
    view({
      attendees: [
        {
          address: 'ann@example.com',
          name: 'Ann',
          busy: [],
          unknown: null,
          required: true,
        },
      ],
    }),
  )
  showLanguage({ preference: 'de', locale: 'de-DE' })
  expect(await screen.findByText(/Zeit finden/)).toBeTruthy()
  showLanguage({ preference: 'en', locale: 'en-GB' })
  expect(await screen.findByText(/Find a time/)).toBeTruthy()
})
