// Copyright 2026 hrzlgnm
// SPDX-License-Identifier: MIT

import { fireEvent, render, screen, within } from '@testing-library/svelte'
import { expect, test, vi } from 'vitest'
import Accounts from '../Accounts.svelte'
import type { CalendarView } from '../contract'
import { useFakeCore } from './testing'

const { serve } = useFakeCore()

// Subscriptions (#366): public calendars followed by URL, listed apart
// from Accounts.

const subscribed = (over: Partial<CalendarView> = {}): CalendarView => ({
  id: 7,
  accountId: null,
  subscription: {
    url: 'https://example.org/holidays.ics?token=s3cret',
    kind: 'feed',
    lastRefresh: '2026-12-15T08:00:00Z',
    lastError: null,
  },
  name: 'Holidays',
  serverName: 'Holidays',
  displayNameOverride: null,
  defaultReminder: null,
  calendarReminderTimed: null,
  calendarReminderAllDay: null,
  sourceRemindersSilenced: false,
  gone: false,
  disabled: false,
  readOnly: true,
  schedules: false,
  color: '#0b8fd6',
  hidden: false,
  isDefault: false,
  ...over,
})

const subscriptions = () => screen.getByRole('region', { name: 'Subscriptions' })

test('Check shows the detected kind and name, and Subscribe sends the URL and optional name', async () => {
  let calendars: CalendarView[] = []
  const calls = serve({
    list_accounts: () => [],
    list_calendars: () => calendars,
    preview_subscription: () => ({
      url: 'https://example.org/holidays.ics',
      kind: 'feed',
      name: 'Holidays',
      events: 12,
    }),
    add_subscription: () => {
      calendars = [subscribed()]
      return { calendarId: 7, kind: 'feed', name: 'Holidays' }
    },
  })
  render(Accounts)
  const region = await screen.findByRole('region', { name: 'Subscriptions' })
  const url = within(region).getByLabelText(/calendar url/i) as HTMLInputElement
  // Nothing to subscribe to before Check found something.
  expect(within(region).queryByRole('button', { name: /^subscribe$/i })).toBeNull()
  await fireEvent.input(url, { target: { value: ' webcal://example.org/holidays.ics ' } })
  await fireEvent.click(within(region).getByRole('button', { name: /^check$/i }))
  const found = await within(region).findByRole('status')
  expect(found.textContent).toContain('iCalendar feed')
  expect(found.textContent).toContain('Holidays')
  expect(found.textContent).toContain('12 Events')
  expect(found.textContent).toContain('read-only')
  expect(calls).toContainEqual([
    'preview_subscription',
    { url: ' webcal://example.org/holidays.ics ' },
  ])

  await fireEvent.input(within(region).getByLabelText(/name \(optional\)/i), {
    target: { value: 'Days off' },
  })
  await fireEvent.click(within(region).getByRole('button', { name: /^subscribe$/i }))
  await vi.waitFor(() =>
    expect(calls).toContainEqual([
      'add_subscription',
      { url: ' webcal://example.org/holidays.ics ', name: 'Days off' },
    ]),
  )
  expect(await within(region).findByText('Holidays')).toBeTruthy()
  expect(url.value).toBe('')
})

test('editing the URL after Check asks for another Check before Subscribe', async () => {
  serve({
    list_accounts: () => [],
    preview_subscription: () => ({
      url: 'https://example.org/a.ics',
      kind: 'caldav',
      name: 'Team',
      events: null,
    }),
  })
  render(Accounts)
  const region = await screen.findByRole('region', { name: 'Subscriptions' })
  const url = within(region).getByLabelText(/calendar url/i)
  await fireEvent.input(url, { target: { value: 'https://example.org/a.ics' } })
  await fireEvent.click(within(region).getByRole('button', { name: /^check$/i }))
  expect((await within(region).findByRole('status')).textContent).toContain('CalDAV')
  await fireEvent.input(url, { target: { value: 'https://example.org/b.ics' } })
  expect(within(region).queryByRole('button', { name: /^subscribe$/i })).toBeNull()
})

test('a failed Check shows its message and saves nothing', async () => {
  const calls = serve({
    list_accounts: () => [],
    preview_subscription: () => {
      throw {
        kind: 'needsLogin',
        message: 'this calendar on example.org needs a login; add it as an Account',
        tried: [],
      }
    },
  })
  render(Accounts)
  const region = await screen.findByRole('region', { name: 'Subscriptions' })
  await fireEvent.input(within(region).getByLabelText(/calendar url/i), {
    target: { value: 'https://example.org/private.ics' },
  })
  await fireEvent.click(within(region).getByRole('button', { name: /^check$/i }))
  expect((await within(region).findByRole('alert')).textContent).toContain('add it as an Account')
  expect(calls.some(([cmd]) => cmd === 'add_subscription')).toBe(false)
})

test('a Subscription is listed apart from Accounts with only the controls that apply', async () => {
  serve({
    list_accounts: () => [
      {
        id: 1,
        emailAddress: 'ada@example.org',
        aliasAddresses: [],
        url: 'https://dav.example.org/',
        username: 'ada',
        calendars: 1,
        needsLogin: false,
        unsyncedChanges: 0,
      },
    ],
    list_calendars: () => [
      subscribed(),
      { ...subscribed({ id: 3, accountId: 1, subscription: null, readOnly: false }), name: 'Work' },
    ],
  })
  render(Accounts)
  const region = await screen.findByRole('region', { name: 'Subscriptions' })
  const row = (await within(region).findByText('Holidays')).closest('li') as HTMLElement
  expect(within(region).queryByText('Work')).toBeNull()
  // The Account's list does not show the Subscription.
  const account = screen.getByText('ada@example.org').closest('li') as HTMLElement
  expect(within(account).queryByText('Holidays')).toBeNull()
  // Enable, Display name, colour and hide remain.
  expect(within(row).getByRole('checkbox', { name: 'Enable Holidays' })).toBeTruthy()
  expect(within(row).getByLabelText('Display name for Holidays')).toBeTruthy()
  expect(within(row).getByRole('group', { name: 'Colour of Holidays' })).toBeTruthy()
  expect(within(row).getByRole('checkbox', { name: 'Show Holidays in the week' })).toBeTruthy()
  // Nothing can be created there: no Default Reminder or default choice.
  expect(within(row).queryByLabelText(/default reminder/i)).toBeNull()
  expect(within(row).queryByLabelText(/default for new events/i)).toBeNull()
  // The secret URL is never shown, only its host.
  expect(row.textContent).toContain('example.org')
  expect(row.textContent).not.toContain('s3cret')
})

test('hiding a Subscription keeps it enabled', async () => {
  const calls = serve({
    list_accounts: () => [],
    list_calendars: () => [subscribed()],
    set_calendar_hidden: () => null,
  })
  render(Accounts)
  const region = await screen.findByRole('region', { name: 'Subscriptions' })
  await fireEvent.click(
    await within(region).findByRole('checkbox', { name: 'Show Holidays in the week' }),
  )
  await vi.waitFor(() =>
    expect(calls).toContainEqual(['set_calendar_hidden', { calendarId: 7, hidden: true }]),
  )
  expect(calls.some(([cmd]) => cmd === 'set_calendar_disabled')).toBe(false)
})

test('a refresh error shows with its host and Retry queues a refresh', async () => {
  const calls = serve({
    list_accounts: () => [],
    list_calendars: () => [
      subscribed({
        subscription: {
          url: 'https://example.org/holidays.ics',
          kind: 'feed',
          lastRefresh: null,
          lastError: 'example.org could not be refreshed: the server answered 500',
        },
      }),
    ],
    refresh_subscription: () => null,
  })
  render(Accounts)
  const region = await screen.findByRole('region', { name: 'Subscriptions' })
  expect((await within(region).findByRole('alert')).textContent).toContain('example.org')
  await fireEvent.click(within(region).getByRole('button', { name: 'Retry Holidays' }))
  expect(calls).toContainEqual(['refresh_subscription', { calendarId: 7 }])
})

test('a running Retry marks its row unavailable and ignores a second click', async () => {
  let release!: () => void
  const gate = new Promise<void>((resolve) => (release = resolve))
  const calls = serve({
    list_accounts: () => [],
    list_calendars: () => [
      subscribed({
        subscription: {
          url: 'https://example.org/holidays.ics',
          kind: 'feed',
          lastRefresh: null,
          lastError: 'example.org could not be refreshed: the server answered 500',
        },
      }),
    ],
    refresh_subscription: async () => {
      await gate
      return null
    },
  })
  render(Accounts)
  const region = await screen.findByRole('region', { name: 'Subscriptions' })
  const retry = await within(region).findByRole('button', { name: 'Retry Holidays' })
  const remove = within(region).getByRole('button', { name: 'Remove Holidays' })
  await fireEvent.click(retry)
  await vi.waitFor(() => expect(retry.getAttribute('aria-disabled')).toBe('true'))
  expect(remove.getAttribute('aria-disabled')).toBe('true')
  await fireEvent.click(retry)
  expect(calls.filter(([cmd]) => cmd === 'refresh_subscription')).toHaveLength(1)
  release()
  await vi.waitFor(() => expect(retry.getAttribute('aria-disabled')).toBe('false'))
})

test('Remove asks first, saying the Events go and booked Time tracking stays', async () => {
  let calendars = [subscribed()]
  const calls = serve({
    list_accounts: () => [],
    list_calendars: () => calendars,
    remove_subscription: () => {
      calendars = []
      return null
    },
  })
  const confirm = vi.spyOn(window, 'confirm').mockReturnValueOnce(false).mockReturnValueOnce(true)
  render(Accounts)
  const region = await screen.findByRole('region', { name: 'Subscriptions' })
  const remove = await within(region).findByRole('button', { name: 'Remove Holidays' })
  await fireEvent.click(remove)
  expect(confirm.mock.calls[0][0]).toMatch(/Its Events go/)
  expect(confirm.mock.calls[0][0]).toMatch(/Time tracking stays in Clockodo/)
  expect(calls.some(([cmd]) => cmd === 'remove_subscription')).toBe(false)
  await fireEvent.click(remove)
  await vi.waitFor(() => expect(calls).toContainEqual(['remove_subscription', { calendarId: 7 }]))
  await vi.waitFor(() => expect(within(subscriptions()).queryByText('Holidays')).toBeNull())
})

test('a Disabled Subscription shows its last error but offers no Retry', async () => {
  serve({
    list_accounts: () => [],
    list_calendars: () => [
      subscribed({
        disabled: true,
        subscription: {
          url: 'https://example.org/holidays.ics',
          kind: 'feed',
          lastRefresh: null,
          lastError: 'example.org could not be refreshed: the server answered 500',
        },
      }),
    ],
  })
  render(Accounts)
  const region = await screen.findByRole('region', { name: 'Subscriptions' })
  expect((await within(region).findByRole('alert')).textContent).toContain('example.org')
  expect(within(region).queryByRole('button', { name: 'Retry Holidays' })).toBeNull()
})

test('removing a Subscription leaves focus on the URL field, not the page', async () => {
  let calendars = [subscribed()]
  serve({
    list_accounts: () => [],
    list_calendars: () => calendars,
    remove_subscription: () => {
      calendars = []
      return null
    },
  })
  vi.spyOn(window, 'confirm').mockReturnValue(true)
  render(Accounts)
  const region = await screen.findByRole('region', { name: 'Subscriptions' })
  const remove = await within(region).findByRole('button', { name: 'Remove Holidays' })
  remove.focus()
  await fireEvent.click(remove)
  const url = within(region).getByLabelText(/calendar url/i)
  await vi.waitFor(() => expect(document.activeElement).toBe(url))
})

test('focus follows the Subscription form when Check and Subscribe settle', async () => {
  serve({
    list_accounts: () => [],
    list_calendars: () => [],
    preview_subscription: () => ({
      url: 'https://example.org/holidays.ics',
      kind: 'feed',
      name: 'Holidays',
      events: 12,
    }),
    add_subscription: () => ({ calendarId: 7, kind: 'feed', name: 'Holidays' }),
  })
  render(Accounts)
  const region = await screen.findByRole('region', { name: 'Subscriptions' })
  const url = within(region).getByLabelText(/calendar url/i) as HTMLInputElement
  await fireEvent.input(url, { target: { value: 'https://example.org/holidays.ics' } })
  const check = within(region).getByRole('button', { name: /^check$/i })
  check.focus()
  await fireEvent.click(check)
  // The Check button is gone: the keyboard lands on what replaced it.
  const subscribe = await within(region).findByRole('button', { name: /^subscribe$/i })
  await vi.waitFor(() => expect(document.activeElement).toBe(subscribe))
  await fireEvent.click(subscribe)
  // Done: back to the empty URL field for the next one.
  await vi.waitFor(() => expect(document.activeElement).toBe(url))
})
