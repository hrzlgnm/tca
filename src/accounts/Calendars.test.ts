// Copyright 2026 hrzlgnm
// SPDX-License-Identifier: MIT

import { mdiEye } from '@mdi/js'
import { fireEvent, render, screen, within } from '@testing-library/svelte'
import { expect, test, vi } from 'vitest'
import Accounts from '../Accounts.svelte'
import { layOutListboxes } from '../testing/listbox-layout'
import { calendarRow, oneAccount, useFakeCore, type Args } from './testing'

const { serve, core } = useFakeCore()

test('a Calendar row shows badges, the differing server name, and toggles Disabled', async () => {
  let calendars = [
    calendarRow({
      name: 'My Work',
      serverName: 'Work',
      displayNameOverride: 'My Work',
      hidden: true,
    }),
    calendarRow({ id: 2, name: 'Old', gone: true }),
    calendarRow({ id: 3, name: 'Shared', readOnly: true }),
  ]
  const calls = serve({
    list_accounts: () => [oneAccount],
    list_calendars: () => calendars,
    set_calendar_disabled: (args: Args) => {
      calendars = calendars.map((c) =>
        c.id === (args as Args).calendarId
          ? { ...c, disabled: (args as Args).disabled as boolean }
          : c,
      )
      return null
    },
  })
  render(Accounts)

  expect(await screen.findByText('My Work')).toBeTruthy()
  expect(document.querySelector('.calendars')?.textContent).toContain('Server name: Work')
  expect(screen.getByText('Hidden')).toBeTruthy()
  // A read-only Calendar keeps its words and gains the legend's eye.
  const readOnlyBadge = screen.getByText(/Read-only/)
  expect(readOnlyBadge.querySelector('[aria-hidden="true"] path')?.getAttribute('d')).toBe(mdiEye)
  // A gone Calendar keeps its frozen name but gets no toggle and no editor.
  expect(screen.getByText('Gone')).toBeTruthy()
  expect(screen.queryByLabelText('Enable Old')).toBeNull()
  expect(screen.queryByLabelText('Display name for Old')).toBeNull()
  expect(screen.queryByLabelText('Default for new Events: Old')).toBeNull()
  expect(screen.queryByLabelText('Default Reminder for Old')).toBeNull()

  const toggle = screen.getByLabelText('Enable My Work') as HTMLInputElement
  expect(toggle.checked).toBe(true)
  await fireEvent.click(toggle)
  await vi.waitFor(() =>
    expect(calls).toContainEqual(['set_calendar_disabled', { calendarId: 1, disabled: true }]),
  )
  await vi.waitFor(() => expect(screen.getByText('Disabled')).toBeTruthy())
})

test('a rejected toggle restores the checkbox to the persisted state', async () => {
  serve({
    list_accounts: () => [oneAccount],
    list_calendars: () => [calendarRow()],
    set_calendar_disabled: () => {
      throw new Error('toggle boom')
    },
  })
  render(Accounts)

  const toggle = (await screen.findByLabelText('Enable Work')) as HTMLInputElement
  expect(toggle.checked).toBe(true)
  await fireEvent.click(toggle)
  await screen.findByRole('alert')
  await vi.waitFor(() => expect(toggle.checked).toBe(true))
})

test('a Calendar stays locked until every overlapping run settles', async () => {
  let releaseSave!: () => void
  const saveGate = new Promise<void>((resolve) => (releaseSave = resolve))
  serve({
    list_accounts: () => [oneAccount],
    list_calendars: () => [calendarRow()],
    set_calendar_display_name: async () => {
      await saveGate
      return null
    },
    set_calendar_disabled: () => null,
  })
  render(Accounts)

  await fireEvent.input(await screen.findByLabelText('Display name for Work'), {
    target: { value: 'Mine' },
  })
  await fireEvent.click(screen.getByRole('button', { name: 'Save' }))
  // While the save hangs, a toggle runs and finishes first.
  await fireEvent.click(screen.getByLabelText('Enable Work'))
  const radio = screen.getByLabelText('Default for new Events: Work')
  await vi.waitFor(() => expect(radio.getAttribute('aria-disabled')).toBe('true'))
  await vi.waitFor(() =>
    expect(core().calls()).toContainEqual(expect.arrayContaining(['set_calendar_disabled'])),
  )
  expect(radio.getAttribute('aria-disabled')).toBe('true')
  releaseSave()
  await vi.waitFor(() => expect(radio.getAttribute('aria-disabled')).toBe('false'))
})

test('saving a Display name sends it for that Calendar; blank clears it server-side', async () => {
  let calendars = [calendarRow()]
  const calls = serve({
    list_accounts: () => [oneAccount],
    list_calendars: () => calendars,
    set_calendar_display_name: (args: Args) => {
      const { calendarId, displayName } = args as Args
      calendars = calendars.map((c) =>
        c.id === calendarId
          ? {
              ...c,
              name: (displayName as string) || c.serverName,
              displayNameOverride: (displayName as string) || null,
            }
          : c,
      )
      return null
    },
  })
  render(Accounts)

  await fireEvent.input(await screen.findByLabelText('Display name for Work'), {
    target: { value: '  Mine  ' },
  })
  await fireEvent.click(screen.getByRole('button', { name: 'Save' }))
  await vi.waitFor(() =>
    expect(calls).toContainEqual([
      'set_calendar_display_name',
      { calendarId: 1, displayName: 'Mine' },
    ]),
  )
})

test('a Default Reminder saves for its Calendar and Clear sends none', async () => {
  let calendars = [calendarRow({ defaultReminder: 15 })]
  const calls = serve({
    list_accounts: () => [oneAccount],
    list_calendars: () => calendars,
    set_calendar_default_reminder: (args: Args) => {
      const { calendarId, defaultReminder } = args as Args
      calendars = calendars.map((calendar) =>
        calendar.id === calendarId
          ? { ...calendar, defaultReminder: defaultReminder as number | null }
          : calendar,
      )
      return null
    },
  })
  render(Accounts)

  const field = (await screen.findByLabelText('Default Reminder for Work')) as HTMLInputElement
  expect(field.value).toBe('15')
  expect(screen.getByText('15 min before start')).toBeTruthy()

  await fireEvent.input(field, { target: { value: '90' } })
  expect(screen.getByText('1 h 30 min before start')).toBeTruthy()
  await fireEvent.click(
    within(field.closest('form')!).getByRole('button', { name: 'Save Default Reminder for Work' }),
  )
  await vi.waitFor(() =>
    expect(calls).toContainEqual([
      'set_calendar_default_reminder',
      { calendarId: 1, defaultReminder: 90 },
    ]),
  )

  const clear = await screen.findByRole('button', { name: 'Clear Default Reminder for Work' })
  await fireEvent.click(clear)
  await vi.waitFor(() =>
    expect(calls).toContainEqual([
      'set_calendar_default_reminder',
      { calendarId: 1, defaultReminder: null },
    ]),
  )
  await vi.waitFor(() =>
    expect(screen.queryByRole('button', { name: 'Clear Default Reminder for Work' })).toBeNull(),
  )
  // The button unmounted: focus stays in the field it belonged to.
  await vi.waitFor(() => expect(document.activeElement).toBe(field))
})

test('a refused Clear restores the stored Default Reminder', async () => {
  serve({
    list_accounts: () => [oneAccount],
    list_calendars: () => [calendarRow({ defaultReminder: 15 })],
    set_calendar_default_reminder: () => {
      throw { kind: 'readOnly', message: 'that Calendar is gone', tried: [] }
    },
  })
  render(Accounts)

  const field = (await screen.findByLabelText('Default Reminder for Work')) as HTMLInputElement
  expect(field.value).toBe('15')
  await fireEvent.click(screen.getByRole('button', { name: 'Clear Default Reminder for Work' }))
  expect((await screen.findByRole('alert')).textContent).toContain('gone')
  await vi.waitFor(() => expect(field.value).toBe('15'))
})

test('a Default Reminder the core refuses is reported', async () => {
  const calls = serve({
    list_accounts: () => [oneAccount],
    list_calendars: () => [calendarRow()],
    set_calendar_default_reminder: () => {
      throw {
        kind: 'validation',
        message: 'a Default Reminder must be within 366 days of the start',
        tried: [],
      }
    },
  })
  render(Accounts)

  const field = (await screen.findByLabelText('Default Reminder for Work')) as HTMLInputElement
  await fireEvent.input(field, { target: { value: '999999' } })
  await fireEvent.click(
    within(field.closest('form')!).getByRole('button', { name: 'Save Default Reminder for Work' }),
  )
  expect(calls).toContainEqual([
    'set_calendar_default_reminder',
    { calendarId: 1, defaultReminder: 999999 },
  ])
  expect((await screen.findByRole('alert')).textContent).toContain('within 366 days')
  // The refused draft gives way to the value still stored.
  await vi.waitFor(() => expect(field.value).toBe(''))
})

test('typing that starts while Clear is pending is kept', async () => {
  let release!: () => void
  const gate = new Promise<void>((resolve) => (release = resolve))
  let calendars = [calendarRow({ defaultReminder: 15 })]
  serve({
    list_accounts: () => [oneAccount],
    list_calendars: () => calendars,
    set_calendar_default_reminder: async (args: Args) => {
      await gate
      calendars = calendars.map((calendar) =>
        calendar.id === 1
          ? { ...calendar, defaultReminder: (args as Args).defaultReminder as number | null }
          : calendar,
      )
      return null
    },
  })
  render(Accounts)

  const field = (await screen.findByLabelText('Default Reminder for Work')) as HTMLInputElement
  await fireEvent.click(screen.getByRole('button', { name: 'Clear Default Reminder for Work' }))
  await fireEvent.input(field, { target: { value: '90' } })
  release()
  // The settled Clear does not erase what was typed after it was pressed.
  await vi.waitFor(() => expect(field.value).toBe('90'))
})

test('a refused save restores the value an overlapping save stored', async () => {
  let release!: () => void
  const gate = new Promise<void>((resolve) => (release = resolve))
  let calendars = [calendarRow({ defaultReminder: 15 })]
  serve({
    list_accounts: () => [oneAccount],
    list_calendars: () => calendars,
    set_calendar_default_reminder: async (args: Args) => {
      const value = (args as Args).defaultReminder as number | null
      if (value === 999999) {
        throw { kind: 'validation', message: 'too far from the start', tried: [] }
      }
      // The core stores before its answer settles.
      calendars = calendars.map((calendar) =>
        calendar.id === 1 ? { ...calendar, defaultReminder: value } : calendar,
      )
      await gate
      return null
    },
  })
  render(Accounts)

  const field = (await screen.findByLabelText('Default Reminder for Work')) as HTMLInputElement
  await fireEvent.input(field, { target: { value: '90' } })
  await fireEvent.click(
    within(field.closest('form')!).getByRole('button', { name: 'Save Default Reminder for Work' }),
  )
  await fireEvent.input(field, { target: { value: '999999' } })
  await fireEvent.click(
    within(field.closest('form')!).getByRole('button', { name: 'Save Default Reminder for Work' }),
  )
  await screen.findByRole('alert')
  // Not the stale 15 this row was captured with: the first save's 90.
  await vi.waitFor(() => expect(field.value).toBe('90'))
  release()
})

test('the default Calendar radio reflects the list and choosing another replaces it across Accounts', async () => {
  let calendars = [
    calendarRow({ id: 1, accountId: 7, name: 'Work', isDefault: true }),
    calendarRow({ id: 2, accountId: 8, name: 'Home', isDefault: false }),
  ]
  const calls = serve({
    list_accounts: () => [oneAccount, { ...oneAccount, id: 8, emailAddress: 'Home' }],
    list_calendars: () => calendars,
    set_calendar_default: (args: Args) => {
      calendars = calendars.map((c) => ({ ...c, isDefault: c.id === (args as Args).calendarId }))
      return null
    },
  })
  render(Accounts)

  const work = (await screen.findByLabelText('Default for new Events: Work')) as HTMLInputElement
  const home = screen.getByLabelText('Default for new Events: Home') as HTMLInputElement
  expect(work.checked).toBe(true)
  expect(home.checked).toBe(false)

  await fireEvent.click(home)
  await vi.waitFor(() => expect(calls).toContainEqual(['set_calendar_default', { calendarId: 2 }]))
  // After the refreshed list exactly one radio is checked in the whole view.
  await vi.waitFor(() => expect(home.checked).toBe(true))
  expect(work.checked).toBe(false)
})

test('a refused default change reports an error and keeps the persisted radio', async () => {
  serve({
    list_accounts: () => [oneAccount],
    list_calendars: () => [
      calendarRow({ id: 1, name: 'Work', isDefault: true }),
      calendarRow({ id: 2, name: 'Home' }),
    ],
    set_calendar_default: () => {
      throw { kind: 'internal', message: 'default boom' }
    },
  })
  render(Accounts)

  const home = (await screen.findByLabelText('Default for new Events: Home')) as HTMLInputElement
  await fireEvent.click(home)
  expect((await screen.findByRole('alert')).textContent?.trim()).toBe('default boom')
  await vi.waitFor(() => expect(home.checked).toBe(false))
  expect((screen.getByLabelText('Default for new Events: Work') as HTMLInputElement).checked).toBe(
    true,
  )
})

test('the default radio stays focusable while busy and ignores activation', async () => {
  let releaseSave!: () => void
  const saveGate = new Promise<void>((resolve) => (releaseSave = resolve))
  const calls = serve({
    list_accounts: () => [oneAccount],
    list_calendars: () => [
      calendarRow({ id: 1, name: 'Work', isDefault: true }),
      calendarRow({ id: 2, name: 'Home' }),
    ],
    set_calendar_display_name: async () => {
      await saveGate
      return null
    },
  })
  render(Accounts)

  const name = await screen.findByLabelText('Display name for Work')
  await fireEvent.input(name, { target: { value: 'Mine' } })
  await fireEvent.click(within(name.closest('form')!).getByRole('button', { name: 'Save' }))

  const home = (await screen.findByLabelText('Default for new Events: Home')) as HTMLInputElement
  await vi.waitFor(() => expect(home.getAttribute('aria-disabled')).toBe('true'))
  expect(home.disabled).toBe(false)
  await fireEvent.click(home)
  // The activation was cancelled: the group still shows the persisted choice.
  expect(home.checked).toBe(false)
  expect(calls.some(([cmd]) => cmd === 'set_calendar_default')).toBe(false)

  releaseSave()
  await vi.waitFor(() =>
    expect(
      (screen.getByLabelText('Default for new Events: Home') as HTMLInputElement).checked,
    ).toBe(false),
  )
})

test('picking a Calendar colour saves it at once and leaves other Calendars alone', async () => {
  let calendars = [
    calendarRow({ id: 1, name: 'Work', color: '#6e56cf' }),
    calendarRow({ id: 2, name: 'Home', color: '#0b8fd6' }),
  ]
  const calls = serve({
    list_accounts: () => [oneAccount],
    list_calendars: () => calendars,
    set_calendar_color: (args: Args) => {
      const { calendarId, color } = args as Args
      calendars = calendars.map((c) => (c.id === calendarId ? { ...c, color: color as string } : c))
      return null
    },
  })
  render(Accounts)

  const work = await screen.findByRole('group', { name: 'Colour of Work' })
  expect(
    within(work)
      .getByRole('button', { name: 'Use colour Violet for Work' })
      .getAttribute('aria-pressed'),
  ).toBe('true')
  await fireEvent.click(within(work).getByRole('button', { name: 'Use colour Pink for Work' }))

  await vi.waitFor(() =>
    expect(calls).toContainEqual(['set_calendar_color', { calendarId: 1, color: '#d63f8c' }]),
  )
  await vi.waitFor(() =>
    expect(
      within(screen.getByRole('group', { name: 'Colour of Work' }))
        .getByRole('button', {
          name: 'Use colour Pink for Work',
        })
        .getAttribute('aria-pressed'),
    ).toBe('true'),
  )
  // The other Calendar keeps its own stored colour.
  expect(
    within(screen.getByRole('group', { name: 'Colour of Home' }))
      .getByRole('button', {
        name: 'Use colour Blue for Home',
      })
      .getAttribute('aria-pressed'),
  ).toBe('true')
})

test('Read-only and Disabled Calendars keep colour choices, gone Calendars have none', async () => {
  const calls = serve({
    list_accounts: () => [oneAccount],
    list_calendars: () => [
      calendarRow({ id: 1, name: 'Shared', readOnly: true }),
      calendarRow({ id: 2, name: 'Off', disabled: true }),
      calendarRow({ id: 3, name: 'Old', gone: true }),
    ],
    set_calendar_color: () => null,
  })
  render(Accounts)

  const shared = await screen.findByRole('group', { name: 'Colour of Shared' })
  const off = screen.getByRole('group', { name: 'Colour of Off' })
  expect(screen.queryByRole('group', { name: 'Colour of Old' })).toBeNull()

  await fireEvent.click(within(shared).getByRole('button', { name: 'Use colour Pink for Shared' }))
  await fireEvent.click(within(off).getByRole('button', { name: 'Use colour Amber for Off' }))
  await vi.waitFor(() =>
    expect(calls).toContainEqual(['set_calendar_color', { calendarId: 1, color: '#d63f8c' }]),
  )
  await vi.waitFor(() =>
    expect(calls).toContainEqual(['set_calendar_color', { calendarId: 2, color: '#d98a0b' }]),
  )
  // The custom picker is a local display preference too: read-only is
  // fine, once the swatch save has settled.
  await vi.waitFor(() =>
    expect(
      within(shared)
        .getByRole('button', { name: 'Use colour Pink for Shared' })
        .getAttribute('aria-disabled'),
    ).toBe('false'),
  )
  await fireEvent.change(
    within(screen.getByRole('group', { name: 'Colour of Shared' })).getByLabelText(
      'Custom colour for Shared',
    ),
    { target: { value: '#123456' } },
  )
  await vi.waitFor(() =>
    expect(calls).toContainEqual(['set_calendar_color', { calendarId: 1, color: '#123456' }]),
  )
})

test('a Calendar keeps its swatches disabled while its colour save is in flight', async () => {
  let color = '#6e56cf'
  let settle: ((value: unknown) => void) | undefined
  const calls = serve({
    list_accounts: () => [oneAccount],
    list_calendars: () => [calendarRow({ color })],
    set_calendar_color: (args: Args) => {
      color = (args as Args).color as string
      return new Promise((resolve) => (settle = resolve))
    },
  })
  render(Accounts)

  const swatch = async (name: string) =>
    within(await screen.findByRole('group', { name: 'Colour of Work' })).getByRole('button', {
      name,
    })
  const next = await swatch('Use colour Pink for Work')
  next.focus()
  await fireEvent.click(next)
  // The swatch stays focusable while its save runs, so keyboard focus
  // is not dropped to the body.
  expect(next.getAttribute('aria-disabled')).toBe('true')
  expect(document.activeElement).toBe(next)
  // Picking the displayed colour again would be compared against the stale
  // list and dropped: it waits instead.
  await fireEvent.click(await swatch('Use colour Violet for Work'))
  expect(calls.filter(([cmd]) => cmd === 'set_calendar_color')).toHaveLength(1)

  settle?.(null)
  await vi.waitFor(() =>
    expect(
      within(screen.getByRole('group', { name: 'Colour of Work' }))
        .getByRole('button', { name: 'Use colour Pink for Work' })
        .getAttribute('aria-pressed'),
    ).toBe('true'),
  )
  await vi.waitFor(() =>
    expect(
      within(screen.getByRole('group', { name: 'Colour of Work' }))
        .getByRole('button', { name: 'Use colour Violet for Work' })
        .getAttribute('aria-disabled'),
    ).toBe('false'),
  )
})

test('a saved colour stays shown when the refreshed list fails', async () => {
  let lists = 0
  serve({
    list_accounts: () => [oneAccount],
    list_calendars: () => {
      lists++
      if (lists > 1) throw new Error('calendars boom')
      return [calendarRow()]
    },
    set_calendar_color: () => null,
  })
  render(Accounts)

  const work = await screen.findByRole('group', { name: 'Colour of Work' })
  await fireEvent.click(within(work).getByRole('button', { name: 'Use colour Pink for Work' }))

  // The save succeeded; a failed re-read must not bring the stale colour back.
  await vi.waitFor(() =>
    expect(
      within(screen.getByRole('group', { name: 'Colour of Work' }))
        .getByRole('button', { name: 'Use colour Pink for Work' })
        .getAttribute('aria-pressed'),
    ).toBe('true'),
  )
})

test('a failed colour save is reported and the stored colour stays selected', async () => {
  serve({
    list_accounts: () => [oneAccount],
    list_calendars: () => [calendarRow()],
    set_calendar_color: () => {
      throw { kind: 'internal', message: 'colour boom' }
    },
  })
  render(Accounts)

  const work = await screen.findByRole('group', { name: 'Colour of Work' })
  await fireEvent.click(within(work).getByRole('button', { name: 'Use colour Pink for Work' }))

  expect((await screen.findByRole('alert')).textContent?.trim()).toBe('colour boom')
  expect(
    within(screen.getByRole('group', { name: 'Colour of Work' }))
      .getByRole('button', {
        name: 'Use colour Violet for Work',
      })
      .getAttribute('aria-pressed'),
  ).toBe('true')
})

test('a custom Calendar colour is active when it is not a preset, and saves on commit', async () => {
  let calendars = [calendarRow({ color: '#123456' })]
  const calls = serve({
    list_accounts: () => [oneAccount],
    list_calendars: () => calendars,
    set_calendar_color: (args: Args) => {
      const { calendarId, color } = args as Args
      calendars = calendars.map((c) => (c.id === calendarId ? { ...c, color: color as string } : c))
      return null
    },
  })
  render(Accounts)

  const work = await screen.findByRole('group', { name: 'Colour of Work' })
  const custom = () => within(work).getByLabelText('Custom colour for Work') as HTMLInputElement
  expect(custom().value).toBe('#123456')
  // A stored colour that is no preset belongs to the custom picker.
  expect(custom().classList.contains('active')).toBe(true)
  expect(custom().getAttribute('aria-current')).toBe('true')
  expect(
    within(work)
      .getByRole('button', { name: 'Use colour Violet for Work' })
      .getAttribute('aria-pressed'),
  ).toBe('false')

  await fireEvent.change(custom(), { target: { value: '#d63f8c' } })
  await vi.waitFor(() =>
    expect(calls).toContainEqual(['set_calendar_color', { calendarId: 1, color: '#d63f8c' }]),
  )
  await vi.waitFor(() =>
    expect(
      within(screen.getByRole('group', { name: 'Colour of Work' }))
        .getByRole('button', { name: 'Use colour Pink for Work' })
        .getAttribute('aria-pressed'),
    ).toBe('true'),
  )
  expect(custom().classList.contains('active')).toBe(false)
  expect(custom().getAttribute('aria-current')).toBeNull()
})

test('a custom colour picker waits while its save is in flight', async () => {
  let settle: ((value: unknown) => void) | undefined
  const calls = serve({
    list_accounts: () => [oneAccount],
    list_calendars: () => [calendarRow({ color: '#6e56cf' })],
    set_calendar_color: () => new Promise((resolve) => (settle = resolve)),
  })
  render(Accounts)

  await screen.findByRole('group', { name: 'Colour of Work' })
  const custom = () =>
    within(screen.getByRole('group', { name: 'Colour of Work' })).getByLabelText(
      'Custom colour for Work',
    ) as HTMLInputElement
  await fireEvent.change(custom(), { target: { value: '#123456' } })
  expect(custom().getAttribute('aria-disabled')).toBe('true')
  // A second pick while the first is in flight would race and lose one.
  await fireEvent.change(custom(), { target: { value: '#654321' } })
  expect(calls.filter(([cmd]) => cmd === 'set_calendar_color')).toHaveLength(1)

  settle?.(null)
  await vi.waitFor(() => expect(custom().getAttribute('aria-disabled')).toBe('false'))
})

test('a failed custom colour save falls back to the stored colour', async () => {
  serve({
    list_accounts: () => [oneAccount],
    list_calendars: () => [calendarRow({ color: '#6e56cf' })],
    set_calendar_color: () => {
      throw { kind: 'internal', message: 'colour boom' }
    },
  })
  render(Accounts)

  await screen.findByRole('group', { name: 'Colour of Work' })
  const custom = () =>
    within(screen.getByRole('group', { name: 'Colour of Work' })).getByLabelText(
      'Custom colour for Work',
    ) as HTMLInputElement
  await fireEvent.change(custom(), { target: { value: '#123456' } })

  expect((await screen.findByRole('alert')).textContent?.trim()).toBe('colour boom')
  await vi.waitFor(() => expect(custom().value).toBe('#6e56cf'))
})

test('Calendar Reminder controls show on Read-only Calendars and Subscriptions, never beside a Default Reminder', async () => {
  serve({
    list_accounts: () => [oneAccount],
    list_calendars: () => [
      calendarRow({ readOnly: true }),
      calendarRow({
        id: 2,
        name: 'Holidays',
        accountId: null,
        readOnly: true,
        subscription: {
          url: 'https://example.org/holidays.ics',
          kind: 'feed',
          lastRefresh: null,
          lastError: null,
        },
      }),
      calendarRow({ id: 3, name: 'Writable' }),
    ],
  })
  render(Accounts)

  expect(await screen.findByLabelText('Reminder for timed Events in Work')).toBeTruthy()
  expect(screen.getByLabelText('Reminder for All-day Events in Work')).toBeTruthy()
  expect(screen.getAllByText("Silence the source's Reminders").length).toBe(2)
  expect(screen.queryByLabelText('Default Reminder for Work')).toBeNull()

  expect(screen.getByLabelText('Reminder for timed Events in Holidays')).toBeTruthy()
  expect(screen.queryByLabelText('Default Reminder for Holidays')).toBeNull()

  expect(screen.queryByLabelText('Reminder for timed Events in Writable')).toBeNull()
  expect(screen.getByLabelText('Default Reminder for Writable')).toBeTruthy()
})

test('both Calendar Reminder lists are as wide as their choices, on a Read-only Calendar and a Subscription', async () => {
  layOutListboxes(() => 180)
  serve({
    list_accounts: () => [oneAccount],
    list_calendars: () => [
      calendarRow({ readOnly: true }),
      calendarRow({
        id: 2,
        name: 'Holidays',
        accountId: null,
        readOnly: true,
        subscription: {
          url: 'https://example.org/holidays.ics',
          kind: 'feed',
          lastRefresh: null,
          lastError: null,
        },
      }),
    ],
  })
  render(Accounts)
  await screen.findByLabelText('Reminder for timed Events in Work')

  for (const calendar of ['Work', 'Holidays']) {
    for (const kind of ['timed', 'All-day']) {
      const name = `Reminder for ${kind} Events in ${calendar}`
      const picker = screen.getByRole('combobox', { name })
      vi.spyOn(picker, 'getBoundingClientRect').mockReturnValue(new DOMRect(200, 100, 90, 30))
      await fireEvent.click(picker)
      const list = screen.getByRole('listbox', { name })
      expect(list.offsetWidth).toBe(180)
      if (kind === 'All-day') {
        const labels = within(list)
          .getAllByRole('option')
          .map((option) => option.textContent?.trim())
        expect(labels).toEqual(
          expect.arrayContaining([
            'On the day, 09:00',
            '1 day before, 09:00',
            '1 week before, 09:00',
          ]),
        )
      }
      await fireEvent.keyDown(picker, { key: 'Escape' })
    }
    expect(screen.getByLabelText(`Silence the source's Reminders for ${calendar}`)).toBeTruthy()
  }
})

test('Calendar Reminder choices and Off are sent', async () => {
  let calendars = [calendarRow({ readOnly: true })]
  const calls = serve({
    list_accounts: () => [oneAccount],
    list_calendars: () => calendars,
    set_calendar_reminder: (args: Args) => {
      const { calendarId, timed, allDay, silenced } = args as Args
      calendars = calendars.map((calendar) =>
        calendar.id === calendarId
          ? {
              ...calendar,
              calendarReminderTimed: timed as number | null,
              calendarReminderAllDay: allDay as number | null,
              sourceRemindersSilenced: silenced as boolean,
            }
          : calendar,
      )
      return null
    },
  })
  render(Accounts)

  const timed = await screen.findByLabelText('Reminder for timed Events in Work')
  await fireEvent.click(timed)
  await fireEvent.click(screen.getByRole('option', { name: '15 min' }))
  await fireEvent.click(screen.getByRole('button', { name: 'Save Reminders for Work' }))
  await vi.waitFor(() =>
    expect(calls).toContainEqual([
      'set_calendar_reminder',
      { calendarId: 1, timed: 15, allDay: null, silenced: false },
    ]),
  )

  await fireEvent.click(timed)
  await fireEvent.click(screen.getByRole('option', { name: 'Off' }))
  await fireEvent.click(screen.getByRole('button', { name: 'Save Reminders for Work' }))
  await vi.waitFor(() =>
    expect(calls).toContainEqual([
      'set_calendar_reminder',
      { calendarId: 1, timed: null, allDay: null, silenced: false },
    ]),
  )

  const allDay = screen.getByLabelText('Reminder for All-day Events in Work')
  await fireEvent.click(allDay)
  await fireEvent.click(screen.getByRole('option', { name: '1 day before, 09:00' }))
  await fireEvent.click(screen.getByLabelText("Silence the source's Reminders for Work"))
  await fireEvent.click(screen.getByRole('button', { name: 'Save Reminders for Work' }))
  await vi.waitFor(() =>
    expect(calls).toContainEqual([
      'set_calendar_reminder',
      { calendarId: 1, timed: null, allDay: 900, silenced: true },
    ]),
  )

  // A custom offset is a string draft until it is sent as minutes.
  await fireEvent.click(timed)
  await fireEvent.click(screen.getByRole('option', { name: 'Custom…' }))
  await fireEvent.input(screen.getByLabelText('Custom minutes for timed Events in Work'), {
    target: { value: '90' },
  })
  await fireEvent.click(screen.getByRole('button', { name: 'Save Reminders for Work' }))
  await vi.waitFor(() =>
    expect(calls).toContainEqual([
      'set_calendar_reminder',
      { calendarId: 1, timed: 90, allDay: 900, silenced: true },
    ]),
  )

  // A blank Custom field is incomplete input, not a silent clear.
  await fireEvent.click(screen.getByLabelText('Reminder for timed Events in Work'))
  await fireEvent.click(screen.getByRole('option', { name: 'Custom…' }))
  await fireEvent.input(screen.getByLabelText('Custom minutes for timed Events in Work'), {
    target: { value: '' },
  })
  await fireEvent.click(screen.getByRole('button', { name: 'Save Reminders for Work' }))
  expect((await screen.findByRole('alert')).textContent).toContain('Enter the custom minutes')
})

/** A Read-only Calendar and a Subscription, both storing `allDay`. */
const remindingRows = (allDay: number | null) => [
  calendarRow({ readOnly: true, calendarReminderAllDay: allDay }),
  calendarRow({
    id: 2,
    name: 'Holidays',
    accountId: null,
    readOnly: true,
    calendarReminderAllDay: allDay,
    subscription: {
      url: 'https://example.org/holidays.ics',
      kind: 'feed',
      lastRefresh: null,
      lastError: null,
    },
  }),
]
const customDays = (name: string) =>
  screen.getByLabelText(
    `Custom reminder days before for All-day Events in ${name}`,
  ) as HTMLInputElement
const customTime = (name: string) =>
  screen.getByLabelText(`Custom reminder time for All-day Events in ${name}`) as HTMLInputElement
const pickAllDay = async (name: string, option: string) => {
  await fireEvent.click(await screen.findByLabelText(`Reminder for All-day Events in ${name}`))
  await fireEvent.click(screen.getByRole('option', { name: option }))
}
const saveReminders = (name: string) =>
  fireEvent.click(screen.getByRole('button', { name: `Save Reminders for ${name}` }))
const sentReminders = (calls: [string, unknown][]) =>
  calls.filter(([command]) => command === 'set_calendar_reminder').map(([, args]) => args)

test.each([
  ['Work', 1, 'Holidays'],
  ['Holidays', 2, 'Work'],
])(
  'a custom All-day Reminder on %s is days before and a 24-hour time',
  async (name, calendarId, other) => {
    const calls = serve({
      list_accounts: () => [oneAccount],
      list_calendars: () => remindingRows(null),
      set_calendar_reminder: () => null,
    })
    render(Accounts)
    await pickAllDay(name, 'Custom…')

    expect(customTime(name).value).toBe('09:00')
    // A native time input would read AM/PM under a 12-hour locale.
    expect(customTime(name).type).toBe('text')
    // Cut to five characters, a pasted `06:00 PM` would pass as the morning.
    expect(customTime(name).maxLength).toBe(-1)
    const hint = customTime(name).getAttribute('aria-describedby')
    expect(document.getElementById(hint!)?.textContent).toBe('24-hour time, HH:MM')
    expect(screen.queryByLabelText(/minutes from midnight/)).toBeNull()
    expect(
      screen.queryByLabelText(`Custom reminder days before for All-day Events in ${other}`),
    ).toBeNull()

    const sent: unknown[] = []
    for (const [days, time, allDay] of [
      ['0', '12:00', -720],
      ['1', '18:00', 360],
      ['0', '00:00', 0],
    ] as const) {
      await fireEvent.input(customDays(name), { target: { value: days } })
      await fireEvent.input(customTime(name), { target: { value: time } })
      await saveReminders(name)
      sent.push({ calendarId, timed: null, allDay, silenced: false })
      await vi.waitFor(() => expect(sentReminders(calls)).toEqual(sent))
    }

    await pickAllDay(name, 'Off')
    expect(screen.queryByLabelText(`Custom reminder time for All-day Events in ${name}`)).toBeNull()
    await saveReminders(name)
    sent.push({ calendarId, timed: null, allDay: null, silenced: false })
    await vi.waitFor(() => expect(sentReminders(calls)).toEqual(sent))
  },
)

test('a stored custom All-day Reminder fills the fields and saves unchanged', async () => {
  const calls = serve({
    list_accounts: () => [oneAccount],
    list_calendars: () => remindingRows(360),
    set_calendar_reminder: () => null,
  })
  render(Accounts)
  await screen.findByLabelText('Reminder for All-day Events in Holidays')
  expect(customDays('Holidays').value).toBe('1')
  expect(customTime('Holidays').value).toBe('18:00')
  await saveReminders('Holidays')
  await vi.waitFor(() =>
    expect(sentReminders(calls)).toEqual([
      { calendarId: 2, timed: null, allDay: 360, silenced: false },
    ]),
  )
})

test('a stored All-day preset stays that preset', async () => {
  serve({ list_accounts: () => [oneAccount], list_calendars: () => remindingRows(-540) })
  render(Accounts)
  const picker = await screen.findByLabelText('Reminder for All-day Events in Work')
  expect(picker.textContent).toContain('On the day, 09:00')
  expect(screen.queryByLabelText(/Custom reminder days before/)).toBeNull()
})

test.each([
  ['', '09:00'],
  ['-1', '09:00'],
  ['1.5', '09:00'],
  ['1', ''],
  ['1', '24:00'],
  ['1', '6 PM'],
  ['1', '06:00 PM'],
])('a custom All-day Reminder of "%s" days at "%s" is refused', async (days, time) => {
  const calls = serve({
    list_accounts: () => [oneAccount],
    list_calendars: () => remindingRows(null),
    set_calendar_reminder: () => null,
  })
  render(Accounts)
  await pickAllDay('Work', 'Custom…')
  await fireEvent.input(customDays('Work'), { target: { value: days } })
  await fireEvent.input(customTime('Work'), { target: { value: time } })
  await saveReminders('Work')
  expect((await screen.findByRole('alert')).textContent).toContain('whole number of days before')
  expect(sentReminders(calls)).toEqual([])
})

test('a stored offset past the first day is shown as it is and refused until changed', async () => {
  const calls = serve({
    list_accounts: () => [oneAccount],
    list_calendars: () => remindingRows(-1500),
    set_calendar_reminder: () => null,
  })
  render(Accounts)
  await screen.findByLabelText('Reminder for All-day Events in Work')
  expect(customDays('Work').value).toBe('-1')
  expect(customTime('Work').value).toBe('01:00')
  await saveReminders('Work')
  expect((await screen.findByRole('alert')).textContent).toContain('whole number of days before')
  expect(sentReminders(calls)).toEqual([])
})

test('a refused custom Reminder marks only its own fields, until a save succeeds', async () => {
  const calls = serve({
    list_accounts: () => [oneAccount],
    list_calendars: () => remindingRows(360),
    set_calendar_reminder: () => null,
    set_calendar_disabled: () => {
      throw { kind: 'internal', message: 'toggle boom' }
    },
  })
  render(Accounts)
  await screen.findByLabelText('Reminder for All-day Events in Work')
  await fireEvent.click(screen.getByLabelText('Reminder for timed Events in Work'))
  await fireEvent.click(screen.getByRole('option', { name: 'Custom…' }))
  const timed = screen.getByLabelText('Custom minutes for timed Events in Work')
  const invalid = (field: HTMLElement) => field.getAttribute('aria-invalid') === 'true'
  const marks = () => [timed, customDays('Work'), customTime('Work')].map(invalid)
  const describes = (field: HTMLElement) =>
    (field.getAttribute('aria-describedby') ?? '')
      .split(' ')
      .includes(screen.getByRole('alert').id || 'no id')
  expect(marks()).toEqual([false, false, false])

  // Blank and fractional minutes are the timed field's to fix.
  for (const [value, message] of [
    ['', 'Enter the custom minutes'],
    ['1.5', 'must be whole minutes'],
  ]) {
    await fireEvent.input(timed, { target: { value } })
    await saveReminders('Work')
    await vi.waitFor(() => expect(screen.getByRole('alert').textContent).toContain(message))
    expect(marks()).toEqual([true, false, false])
    expect(describes(timed)).toBe(true)
  }

  await fireEvent.input(timed, { target: { value: '20' } })
  await fireEvent.input(customTime('Work'), { target: { value: '6 PM' } })
  await saveReminders('Work')
  await vi.waitFor(() => expect(marks()).toEqual([false, true, true]))
  expect(describes(customDays('Work'))).toBe(true)
  expect(describes(customTime('Work'))).toBe(true)
  expect(invalid(customTime('Holidays'))).toBe(false)

  // Another failure of the same row is not about these fields.
  const row = screen.getByRole('button', { name: 'Save Reminders for Work' }).closest('li')!
  await fireEvent.click(within(row).getByRole('checkbox', { name: /Enabled|Enable/ }))
  await vi.waitFor(() => expect(screen.getByRole('alert').textContent).toContain('toggle boom'))
  expect(marks()).toEqual([false, false, false])

  await saveReminders('Work')
  await vi.waitFor(() => expect(marks()).toEqual([false, true, true]))
  await fireEvent.input(customTime('Work'), { target: { value: '18:00' } })
  await saveReminders('Work')
  await vi.waitFor(() => expect(sentReminders(calls)).toHaveLength(1))
  expect(marks()).toEqual([false, false, false])
  expect(screen.queryByRole('alert')).toBeNull()
})

test('the custom All-day fields read "day before" for one day', async () => {
  serve({ list_accounts: () => [oneAccount], list_calendars: () => remindingRows(360) })
  render(Accounts)
  await screen.findByLabelText('Reminder for All-day Events in Work')
  const wording = () => customDays('Work').parentElement?.textContent
  expect(wording()).toContain('day before, at')
  for (const [days, text] of [
    ['2', 'days before, at'],
    ['1', 'day before, at'],
    ['0', 'days before, at'],
    ['', 'days before, at'],
  ]) {
    await fireEvent.input(customDays('Work'), { target: { value: days } })
    expect(wording()?.trim().startsWith(text)).toBe(true)
  }
})

test('the Default Reminder summary covers invalid, zero, negative and multi-part values', async () => {
  const calls = serve({
    list_accounts: () => [oneAccount],
    list_calendars: () => [calendarRow({ defaultReminder: null })],
    set_calendar_default_reminder: () => null,
  })
  render(Accounts)
  const field = (await screen.findByLabelText('Default Reminder for Work')) as HTMLInputElement
  const save = within(field.closest('form')!).getByRole('button', {
    name: 'Save Default Reminder for Work',
  })
  field.closest('form')!.noValidate = true
  for (const [value, text] of [
    ['1.5', 'Whole minutes only'],
    ['0', 'At start'],
    ['-90', '1 h 30 min after start'],
    ['1500', '1 day 1 h before start'],
    ['1440', '1 day before start'],
    ['', 'No default'],
  ] as const) {
    await fireEvent.input(field, { target: { value } })
    expect(screen.getByText(text)).toBeTruthy()
  }

  await fireEvent.input(field, { target: { value: '1.5' } })
  await fireEvent.click(save)
  expect((await screen.findByRole('alert')).textContent).toContain('whole minutes')
  expect(calls.some(([cmd]) => cmd === 'set_calendar_default_reminder')).toBe(false)

  await fireEvent.input(field, { target: { value: '' } })
  await fireEvent.click(save)
  await vi.waitFor(() =>
    expect(calls).toContainEqual([
      'set_calendar_default_reminder',
      { calendarId: 1, defaultReminder: null },
    ]),
  )
})

test('a subscription with an unreadable URL or refresh date shows what it can', async () => {
  serve({
    list_accounts: () => [oneAccount],
    list_calendars: () => [
      calendarRow({
        id: 5,
        name: 'Broken feed',
        readOnly: true,
        subscription: {
          url: 'not a url',
          kind: 'feed',
          lastRefresh: 'not a date',
          lastError: null,
        },
      }),
    ],
  })
  render(Accounts)
  const row = (await screen.findByText('Broken feed')).closest('li') as HTMLElement
  expect(row.textContent).toContain('iCalendar feed')
  expect(row.textContent).toContain('Not refreshed yet')
  expect(row.textContent).not.toContain('not a url')
})

test('saving a blank Display name sends an empty name', async () => {
  const calls = serve({
    list_accounts: () => [oneAccount],
    list_calendars: () => [calendarRow({ displayNameOverride: 'Mine' })],
    set_calendar_display_name: () => null,
  })
  render(Accounts)
  const input = await screen.findByLabelText('Display name for Work')
  await fireEvent.input(input, { target: { value: '   ' } })
  await fireEvent.click(within(input.closest('form')!).getByRole('button', { name: 'Save' }))
  await vi.waitFor(() =>
    expect(calls).toContainEqual(['set_calendar_display_name', { calendarId: 1, displayName: '' }]),
  )
})
