// Copyright 2026 hrzlgnm
// SPDX-License-Identifier: MIT

import { clearMocks, mockIPC } from '@tauri-apps/api/mocks'
import { emit } from '@tauri-apps/api/event'
import { cleanup, fireEvent, render, screen, waitFor } from '@testing-library/svelte'
import { afterEach, expect, test } from 'vitest'
import type { TimeCustomerColorView } from './api'
import TimeTracker from './TimeTracker.svelte'

type Args = Record<string, unknown>

function serve(handlers: Record<string, (args: Args) => unknown>) {
  const calls: [string, Args][] = []
  const defaults: Record<string, (args: Args) => unknown> = {
    get_customer_booking_preferences: () => [],
    get_clockodo_pickers: () => ({
      customers: [],
      projects: [],
      subprojects: [],
      services: [],
    }),
  }
  mockIPC(
    (cmd, args) => {
      calls.push([cmd, args as Args])
      const handler = handlers[cmd] ?? defaults[cmd]
      if (!handler) throw new Error(`unexpected command ${cmd}`)
      return handler(args as Args)
    },
    { shouldMockEvents: true },
  )
  return calls
}

afterEach(async () => {
  cleanup()
  await new Promise((resolve) => setTimeout(resolve))
  clearMocks()
})

const field = (name: RegExp) => screen.getByLabelText(name) as HTMLInputElement
const ada = { email: 'ada@example.org', userName: 'Ada Lovelace', needsLogin: false }
const pickerFor = (id: number, name: string) => ({
  customers: [{ id, name, billableDefault: true, serviceAssignments: [] }],
  projects: [],
  subprojects: [],
  services: [],
})

test('connecting sends the email and API key, then shows who is connected and clears the key', async () => {
  let connected: typeof ada | null = null
  const calls = serve({
    get_clockodo_status: () => connected,
    get_time_customer_colors: () => [],
    connect_clockodo: () => (connected = ada),
  })
  render(TimeTracker)
  await fireEvent.input(await screen.findByLabelText(/clockodo email/i), {
    target: { value: 'ada@example.org' },
  })
  await fireEvent.input(field(/api key/i), { target: { value: 'secret' } })
  await fireEvent.click(screen.getByRole('button', { name: 'Connect' }))

  expect(await screen.findByText(/Ada Lovelace/)).toBeTruthy()
  expect(calls).toContainEqual(['connect_clockodo', { email: 'ada@example.org', apiKey: 'secret' }])
  expect(screen.queryByLabelText(/api key/i)).toBeNull()
})

test('a refused key keeps the form and says why', async () => {
  serve({
    get_clockodo_status: () => null,
    connect_clockodo: () => {
      throw { kind: 'wrongLogin', message: 'Clockodo refused the email or API key', tried: [] }
    },
  })
  render(TimeTracker)
  await fireEvent.input(await screen.findByLabelText(/clockodo email/i), {
    target: { value: 'ada@example.org' },
  })
  await fireEvent.input(field(/api key/i), { target: { value: 'wrong' } })
  await fireEvent.click(screen.getByRole('button', { name: 'Connect' }))

  expect((await screen.findByRole('alert')).textContent).toContain('refused the email or API key')
  expect(field(/clockodo email/i).value).toBe('ada@example.org')
})

test('a tracker that needs login asks for the API key again, keeping its email', async () => {
  let current = { ...ada, needsLogin: true }
  const calls = serve({
    get_clockodo_status: () => current,
    get_time_customer_colors: () => [],
    connect_clockodo: () => (current = ada),
  })
  render(TimeTracker)
  expect(await screen.findByText('Needs login')).toBeTruthy()
  await fireEvent.input(field(/api key/i), { target: { value: 'new' } })
  await fireEvent.click(screen.getByRole('button', { name: 'Log in' }))

  await waitFor(() => expect(screen.queryByText('Needs login')).toBeNull())
  expect(calls).toContainEqual(['connect_clockodo', { email: 'ada@example.org', apiKey: 'new' }])
})

test('disconnecting returns to the connect form, and clockodoChanged refreshes it', async () => {
  let current: typeof ada | null = ada
  serve({
    get_clockodo_status: () => current,
    get_time_customer_colors: () => [],
    disconnect_clockodo: () => ((current = null), null),
  })
  render(TimeTracker)
  await fireEvent.click(await screen.findByRole('button', { name: /disconnect/i }))
  expect(await screen.findByLabelText(/clockodo email/i)).toBeTruthy()

  current = { ...ada, needsLogin: true }
  await emit('clockodoChanged', null)
  expect(await screen.findByText('Needs login')).toBeTruthy()
})

test('disconnecting from the login form leaves no API key behind', async () => {
  let current: typeof ada | null = { ...ada, needsLogin: true }
  serve({
    get_clockodo_status: () => current,
    get_time_customer_colors: () => [],
    disconnect_clockodo: () => ((current = null), null),
  })
  render(TimeTracker)
  await screen.findByText('Needs login')
  await fireEvent.input(field(/api key/i), { target: { value: 'typed-then-abandoned' } })
  await fireEvent.click(screen.getByRole('button', { name: /disconnect/i }))

  await screen.findByLabelText(/clockodo email/i)
  expect(field(/^api key/i).value).toBe('')
})

test('a failed first status lookup can be tried again', async () => {
  let fail = true
  serve({
    get_clockodo_status: () => {
      if (fail) throw { kind: 'store', message: 'The store could not be read', tried: [] }
      return null
    },
  })
  render(TimeTracker)
  expect((await screen.findByRole('alert')).textContent).toContain('could not be read')

  fail = false
  await fireEvent.click(screen.getByRole('button', { name: 'Try again' }))
  expect(await screen.findByLabelText(/clockodo email/i)).toBeTruthy()
  expect(screen.queryByRole('alert')).toBeNull()
  expect(screen.queryByRole('button', { name: 'Try again' })).toBeNull()
})

test('a later status lookup that fails shows its error until one succeeds', async () => {
  let fail = false
  serve({
    get_clockodo_status: () => {
      if (fail) throw { kind: 'store', message: 'The store could not be read', tried: [] }
      return ada
    },
    get_time_customer_colors: () => [],
  })
  render(TimeTracker)
  await screen.findByText(/Ada Lovelace/)

  fail = true
  await emit('clockodoChanged', null)
  expect((await screen.findByRole('alert')).textContent).toContain('could not be read')

  fail = false
  await emit('clockodoChanged', null)
  await waitFor(() => expect(screen.queryByRole('alert')).toBeNull())
  expect(screen.getByText(/Ada Lovelace/)).toBeTruthy()
})

test('a login change drops old customer controls even if the new color read fails', async () => {
  const bob = { email: 'bob@example.org', userName: 'Bob', needsLogin: false }
  let current = ada
  let rejectColors!: (error: unknown) => void
  const pending = new Promise<TimeCustomerColorView[]>((_, reject) => (rejectColors = reject))
  let fail = true
  serve({
    get_clockodo_status: () => current,
    get_clockodo_pickers: () => pickerFor(1, current === ada ? 'Acme' : 'Bob customer'),
    get_time_customer_colors: () =>
      current === ada
        ? [{ customerId: 1, customer: 'Acme', clockodoColor: 3, overrideColor: null, colorCode: 3 }]
        : fail
          ? pending
          : [
              {
                customerId: 1,
                customer: 'Bob customer',
                clockodoColor: 5,
                overrideColor: null,
                colorCode: 5,
              },
            ],
  })
  render(TimeTracker)
  await screen.findByRole('button', { name: 'Magenta for Acme' })
  current = bob
  await emit('clockodoChanged', null)

  await screen.findByText('Clockodo · Bob')
  expect(screen.queryByRole('button', { name: 'Magenta for Acme' })).toBeNull()
  rejectColors({ kind: 'internal', message: 'Color read failed' })
  expect((await screen.findByRole('alert')).textContent).toContain('Color read failed')
  expect(screen.queryByRole('button', { name: 'Magenta for Acme' })).toBeNull()

  fail = false
  await emit('clockodoChanged', null)
  expect(await screen.findByRole('button', { name: 'Magenta for Bob customer' })).toBeTruthy()
})

test('customer controls stay disabled when the connected login cannot be verified', async () => {
  let rejectStatus!: (error: unknown) => void
  const pending = new Promise<typeof ada>((_, reject) => (rejectStatus = reject))
  let fail = false
  serve({
    get_clockodo_status: () => (fail ? pending : ada),
    get_clockodo_pickers: () => pickerFor(1, 'Acme'),
    get_time_customer_colors: () => [
      { customerId: 1, customer: 'Acme', clockodoColor: 3, overrideColor: null, colorCode: 3 },
    ],
  })
  render(TimeTracker)
  const button = await screen.findByRole('button', { name: 'Magenta for Acme' })
  fail = true
  await emit('timeEntriesChanged', null)
  await waitFor(() => expect(button.matches(':disabled')).toBe(true))
  rejectStatus({ kind: 'internal', message: 'Status read failed' })
  expect((await screen.findByRole('alert')).textContent).toContain('Status read failed')
  expect(button.matches(':disabled')).toBe(true)
  fail = false
  await fireEvent.click(screen.getByRole('button', { name: 'Try again' }))
  await waitFor(() => expect(button.matches(':disabled')).toBe(false))
  expect(screen.queryByRole('alert')).toBeNull()
})

test('reconnecting clears old customer controls before reading colors again', async () => {
  const reconnecting = { ...ada, needsLogin: true }
  let current = reconnecting
  let fail = false
  serve({
    get_clockodo_status: () => current,
    get_clockodo_pickers: () => pickerFor(1, 'Acme'),
    get_time_customer_colors: () => {
      if (fail) throw { kind: 'internal', message: 'Color read failed' }
      return [
        { customerId: 1, customer: 'Acme', clockodoColor: 3, overrideColor: null, colorCode: 3 },
      ]
    },
    connect_clockodo: () => {
      current = ada
      fail = true
      return ada
    },
  })
  render(TimeTracker)
  await screen.findByRole('button', { name: 'Magenta for Acme' })
  await fireEvent.input(field(/api key/i), { target: { value: 'new-key' } })
  await fireEvent.click(screen.getByRole('button', { name: 'Log in' }))

  expect((await screen.findByRole('alert')).textContent).toContain('Color read failed')
  expect(screen.queryByRole('button', { name: 'Magenta for Acme' })).toBeNull()
})

test('customer colors show a loading indication until the first read finishes', async () => {
  let resolveColors!: (colors: TimeCustomerColorView[]) => void
  const pending = new Promise<TimeCustomerColorView[]>((resolve) => (resolveColors = resolve))
  serve({
    get_clockodo_status: () => ada,
    get_clockodo_pickers: () => pickerFor(1, 'Acme'),
    get_time_customer_colors: () => pending,
  })
  render(TimeTracker)

  const loading = await screen.findByRole('status')
  expect(loading.textContent).toContain('Loading customer colors')
  expect(loading.querySelector('.spinner')).toBeTruthy()
  expect(screen.queryByText(/appear after the first Time-entry refresh/)).toBeNull()
  resolveColors([])
  expect(await screen.findByText(/appear after the first Time-entry refresh/)).toBeTruthy()
  expect(screen.queryByRole('status')).toBeNull()
})

test('saving a customer color shows progress and clears it on failure', async () => {
  let rejectSave!: (error: unknown) => void
  const pending = new Promise<null>((_, reject) => (rejectSave = reject))
  serve({
    get_clockodo_status: () => ada,
    get_clockodo_pickers: () => pickerFor(1, 'Acme'),
    get_time_customer_colors: () => [
      { customerId: 1, customer: 'Acme', clockodoColor: 3, overrideColor: null, colorCode: 3 },
    ],
    set_time_customer_color: () => pending,
  })
  render(TimeTracker)
  await fireEvent.click(await screen.findByRole('button', { name: 'Magenta for Acme' }))

  expect((await screen.findByRole('status')).textContent).toContain('Saving customer color')
  expect(screen.getByRole('button', { name: 'Magenta for Acme' }).matches(':disabled')).toBe(true)
  rejectSave({ kind: 'internal', message: 'Could not save color' })
  expect((await screen.findByRole('alert')).textContent).toContain('Could not save color')
  expect(screen.queryByRole('status')).toBeNull()
  expect(screen.getByRole('button', { name: 'Magenta for Acme' }).matches(':disabled')).toBe(false)
})

test('saving remains visible until updated customer colors are read', async () => {
  let resolveSave!: (value: null) => void
  let resolveColors!: (colors: TimeCustomerColorView[]) => void
  const pendingSave = new Promise<null>((resolve) => (resolveSave = resolve))
  const pendingColors = new Promise<TimeCustomerColorView[]>((resolve) => (resolveColors = resolve))
  const original = {
    customerId: 1,
    customer: 'Acme',
    clockodoColor: 3,
    overrideColor: null,
    colorCode: 3,
  }
  let reads = 0
  serve({
    get_clockodo_status: () => ada,
    get_clockodo_pickers: () => pickerFor(1, 'Acme'),
    get_time_customer_colors: () => (++reads === 1 ? [original] : pendingColors),
    set_time_customer_color: () => pendingSave,
  })
  render(TimeTracker)
  await fireEvent.click(await screen.findByRole('button', { name: 'Magenta for Acme' }))
  expect((await screen.findByRole('status')).textContent).toContain('Saving customer color')
  resolveSave(null)
  await waitFor(() => expect(reads).toBe(2))
  expect(screen.getByRole('status').textContent).toContain('Saving customer color')
  resolveColors([{ ...original, overrideColor: 8, colorCode: 8 }])
  expect(await screen.findByText('Current: tca override · Magenta')).toBeTruthy()
  await waitFor(() => expect(screen.queryByRole('status')).toBeNull())
})

test('the customer color control shows the active source and applies a local override', async () => {
  let colors: TimeCustomerColorView[] = [
    {
      customerId: 1,
      customer: 'Acme',
      clockodoColor: 3,
      overrideColor: null,
      colorCode: 3,
    },
  ]
  const calls = serve({
    get_clockodo_status: () => ada,
    get_clockodo_pickers: () => pickerFor(1, 'Acme'),
    get_time_customer_colors: () => colors,
    set_time_customer_color: ({ customerId, colorCode }) => {
      const overrideColor = typeof colorCode === 'number' ? colorCode : null
      colors = [
        {
          ...colors[0],
          customerId: customerId as number,
          overrideColor,
          colorCode: overrideColor ?? colors[0].clockodoColor,
        },
      ]
      return null
    },
  })
  render(TimeTracker)

  const magenta = await screen.findByRole('button', { name: 'Magenta for Acme' })
  expect(screen.getByText('Current: Clockodo · Light green')).toBeTruthy()
  expect(magenta.getAttribute('style')).toContain('#fc71d1')
  await fireEvent.click(magenta)

  await waitFor(() =>
    expect(calls).toContainEqual(['set_time_customer_color', { customerId: 1, colorCode: 8 }]),
  )
  expect(await screen.findByText('Current: tca override · Magenta')).toBeTruthy()
  expect((screen.getByLabelText('Custom color for Acme') as HTMLInputElement).value).toBe('#fc71d1')
  await fireEvent.change(screen.getByLabelText('Custom color for Acme'), {
    target: { value: '#123456' },
  })
  await waitFor(() =>
    expect(calls).toContainEqual([
      'set_time_customer_color',
      { customerId: 1, colorCode: 0x1123456 },
    ]),
  )
  expect(await screen.findByText('Current: tca override · #123456')).toBeTruthy()
  await fireEvent.click(screen.getByRole('button', { name: "Use Clockodo's color for Acme" }))
  await waitFor(() =>
    expect(calls).toContainEqual(['set_time_customer_color', { customerId: 1, colorCode: null }]),
  )
  expect(await screen.findByText('Current: Clockodo · Light green')).toBeTruthy()
})

test('a Time-entry refresh updates the customer colors in open settings', async () => {
  let color = 3
  serve({
    get_clockodo_status: () => ada,
    get_clockodo_pickers: () => pickerFor(1, 'Acme'),
    get_time_customer_colors: () => [
      {
        customerId: 1,
        customer: 'Acme',
        clockodoColor: color,
        overrideColor: null,
        colorCode: color,
      },
    ],
  })
  render(TimeTracker)
  expect(await screen.findByText('Current: Clockodo · Light green')).toBeTruthy()

  color = 5
  await emit('timeEntriesChanged', null)

  expect(await screen.findByText('Current: Clockodo · Sky')).toBeTruthy()
})
