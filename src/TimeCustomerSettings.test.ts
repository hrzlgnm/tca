// Copyright 2026 hrzlgnm
// SPDX-License-Identifier: MIT

import { clearMocks, mockIPC } from '@tauri-apps/api/mocks'
import { emit } from '@tauri-apps/api/event'
import { cleanup, fireEvent, render, screen, waitFor } from '@testing-library/svelte'
import { afterEach, expect, test } from 'vitest'
import TimeCustomerSettings from './TimeCustomerSettings.svelte'

const acmeColor = {
  customerId: 1,
  customer: 'Acme',
  clockodoColor: 3,
  overrideColor: null,
  colorCode: 3,
}

const colorProps = {
  customerColors: [acmeColor],
  colorsLoading: false,
  savingColor: false,
  colorBusy: false,
  colorStatusError: '',
  onChooseCustomerColor: async () => {},
}

const preferenceFor = (customer: string, customerId: number) => ({
  customerId,
  customer,
  projectDefaultSet: false,
  projectId: null,
  project: null,
  serviceId: null,
  service: null,
  hiddenFromPicker: false,
})

const pickersFor = (customerId: number, customer: string) => ({
  customers: [{ id: customerId, name: customer, billableDefault: true, serviceAssignments: [] }],
  projects: [],
  subprojects: [],
  services: [],
})

afterEach(async () => {
  cleanup()
  await new Promise((resolve) => setTimeout(resolve))
  clearMocks()
})

test('settings show current names, stale saved values and an accessible hide-from-picker control', async () => {
  const calls: [string, Record<string, unknown>][] = []
  let hiddenFromPickerState = true
  mockIPC(
    (cmd, args) => {
      calls.push([cmd, args as Record<string, unknown>])
      switch (cmd) {
        case 'get_customer_booking_preferences':
          return [
            {
              customerId: 1,
              customer: 'Old Acme name',
              projectDefaultSet: true,
              projectId: 10,
              project: 'Old project name',
              serviceId: 99,
              service: 'Archived service',
              hiddenFromPicker: hiddenFromPickerState,
            },
          ]
        case 'get_clockodo_pickers':
          return {
            customers: [{ id: 1, name: 'Acme', billableDefault: true, serviceAssignments: [] }],
            projects: [
              {
                id: 10,
                customerId: 1,
                name: 'Website',
                billableDefault: true,
                serviceAssignments: [],
              },
            ],
            subprojects: [],
            services: [{ id: 5, name: 'Meetings' }],
          }
        case 'set_customer_hidden_from_picker':
          hiddenFromPickerState = (args as { hiddenFromPicker: boolean }).hiddenFromPicker
          return null
      }
      throw new Error(`unexpected command ${cmd}`)
    },
    { shouldMockEvents: true },
  )

  render(TimeCustomerSettings, colorProps)
  expect(await screen.findByText('Acme')).toBeTruthy()
  const hide = screen.getByRole('checkbox', { name: 'Hide Acme from booking picker' })
  await waitFor(() => expect((hide as HTMLInputElement).checked).toBe(true))
  const choices = screen.getByText('Show color and booking choices').closest('details')
  expect(choices?.open).toBe(false)
  await fireEvent.click(hide)
  await waitFor(() => expect(choices?.open).toBe(true))

  const project = await screen.findByRole('combobox', { name: 'Default Project for Acme' })
  expect(project.closest('details')).toBe(choices)
  expect(choices?.querySelector('[aria-label="Magenta for Acme"]')).toBeTruthy()
  expect((project as HTMLSelectElement).value).toBe('project:10')
  expect(screen.getByRole('option', { name: 'Website' })).toBeTruthy()
  const service = screen.getByRole('combobox', { name: 'Default Service for Acme' })
  expect((service as HTMLSelectElement).value).toBe('service:99')
  expect(screen.getByRole('option', { name: 'Unavailable: Archived service' })).toBeTruthy()

  await waitFor(() => {
    expect(calls).toContainEqual([
      'set_customer_hidden_from_picker',
      { customerId: 1, hiddenFromPicker: false },
    ])
  })
})

test('stale defaults can be cleared when current Clockodo picker data is unavailable', async () => {
  const calls: string[] = []
  let projectDefaultSet = true
  mockIPC(
    (cmd) => {
      calls.push(cmd)
      switch (cmd) {
        case 'get_customer_booking_preferences':
          return [
            {
              customerId: 7,
              customer: 'Former customer',
              projectDefaultSet,
              projectId: projectDefaultSet ? 88 : null,
              project: projectDefaultSet ? 'Archived project' : null,
              serviceId: null,
              service: null,
              hiddenFromPicker: false,
            },
          ]
        case 'get_clockodo_pickers':
          throw { kind: 'network', message: 'Clockodo is offline' }
        case 'clear_customer_booking_project_default':
          projectDefaultSet = false
          return null
      }
      throw new Error(`unexpected command ${cmd}`)
    },
    { shouldMockEvents: true },
  )

  render(TimeCustomerSettings, { ...colorProps, customerColors: [] })
  expect(await screen.findByText(/Clockodo is offline/)).toBeTruthy()
  expect(screen.getByText('Unavailable: Archived project')).toBeTruthy()
  const clear = screen.getByRole('button', {
    name: 'Clear Project default for Former customer',
  }) as HTMLButtonElement
  await waitFor(() => expect(clear.disabled).toBe(false))
  await fireEvent.click(clear)

  await waitFor(() => expect(calls).toContain('clear_customer_booking_project_default'))
})

test('customers missing from the current bookable list are not customizable', async () => {
  mockIPC(
    (cmd) => {
      switch (cmd) {
        case 'get_customer_booking_preferences':
          return [
            {
              customerId: 7,
              customer: 'Former customer',
              projectDefaultSet: true,
              projectId: 88,
              project: 'Old project',
              serviceId: null,
              service: null,
              hiddenFromPicker: false,
            },
          ]
        case 'get_clockodo_pickers':
          return {
            customers: [
              { id: 8, name: 'Current customer', billableDefault: true, serviceAssignments: [] },
            ],
            projects: [],
            subprojects: [],
            services: [],
          }
      }
      throw new Error(`unexpected command ${cmd}`)
    },
    { shouldMockEvents: true },
  )

  render(TimeCustomerSettings, {
    ...colorProps,
    customerColors: [
      {
        customerId: 7,
        customer: 'Former customer',
        clockodoColor: 3,
        overrideColor: null,
        colorCode: 3,
      },
    ],
  })

  expect(await screen.findByText('Current customer')).toBeTruthy()
  await waitFor(() => {
    expect(screen.queryByText('Former customer')).toBeNull()
    expect(
      screen.queryByRole('checkbox', { name: 'Hide Former customer from booking choices' }),
    ).toBeNull()
  })
})

test('rejected preference changes restore their controls', async () => {
  mockIPC(
    (cmd) => {
      switch (cmd) {
        case 'get_customer_booking_preferences':
          return [
            {
              customerId: 1,
              customer: 'Acme',
              projectDefaultSet: true,
              projectId: 10,
              project: 'Website',
              serviceId: 5,
              service: 'Meetings',
              hiddenFromPicker: false,
            },
          ]
        case 'get_clockodo_pickers':
          return {
            customers: [{ id: 1, name: 'Acme', billableDefault: true, serviceAssignments: [] }],
            projects: [
              {
                id: 10,
                customerId: 1,
                name: 'Website',
                billableDefault: true,
                serviceAssignments: [],
              },
              {
                id: 11,
                customerId: 1,
                name: 'Support',
                billableDefault: true,
                serviceAssignments: [],
              },
            ],
            subprojects: [],
            services: [
              { id: 5, name: 'Meetings' },
              { id: 6, name: 'Development' },
            ],
          }
        case 'set_customer_booking_project_default':
        case 'set_customer_booking_service_default':
        case 'set_customer_hidden_from_picker':
          throw { kind: 'validation', message: 'Preference rejected' }
      }
      throw new Error(`unexpected command ${cmd}`)
    },
    { shouldMockEvents: true },
  )

  render(TimeCustomerSettings, { ...colorProps, customerColors: [] })

  const project = (await screen.findByRole('combobox', {
    name: 'Default Project for Acme',
  })) as HTMLSelectElement
  await fireEvent.change(project, { target: { value: 'project:11' } })
  await screen.findByText('Preference rejected')
  await waitFor(() => expect(project.value).toBe('project:10'))

  const service = screen.getByRole('combobox', {
    name: 'Default Service for Acme',
  }) as HTMLSelectElement
  await fireEvent.change(service, { target: { value: 'service:6' } })
  await screen.findByText('Preference rejected')
  await waitFor(() => expect(service.value).toBe('service:5'))

  const hide = screen.getByRole('checkbox', {
    name: 'Hide Acme from booking picker',
  }) as HTMLInputElement
  await fireEvent.click(hide)
  await screen.findByText('Preference rejected')
  await waitFor(() => expect(hide.checked).toBe(false))
})

test('saved booking preferences show before the Clockodo pickers arrive', async () => {
  const calls: string[] = []
  let resolvePreferences!: (value: unknown) => void
  let resolvePickers!: (value: unknown) => void
  const pendingPreferences = new Promise((resolve) => (resolvePreferences = resolve))
  const pendingPickers = new Promise((resolve) => (resolvePickers = resolve))
  mockIPC(
    (cmd) => {
      calls.push(cmd)
      switch (cmd) {
        case 'get_customer_booking_preferences':
          return pendingPreferences
        case 'get_clockodo_pickers':
          return pendingPickers
      }
      throw new Error(`unexpected command ${cmd}`)
    },
    { shouldMockEvents: true },
  )

  render(TimeCustomerSettings, { ...colorProps, customerColors: [acmeColor] })
  await waitFor(() =>
    expect(calls).toEqual(['get_customer_booking_preferences', 'get_clockodo_pickers']),
  )
  expect(screen.getByRole('status').textContent).toContain('Loading customer choices')

  resolvePreferences([
    {
      customerId: 1,
      customer: 'Acme',
      projectDefaultSet: true,
      projectId: 10,
      project: 'Website',
      serviceId: 5,
      service: 'Meetings',
      hiddenFromPicker: false,
    },
  ])

  expect(await screen.findByText('Acme')).toBeTruthy()
  expect(await screen.findByText('Loading current Clockodo choices…')).toBeTruthy()
  const project = screen.getByRole('combobox', {
    name: 'Default Project for Acme',
  }) as HTMLSelectElement
  expect(project.disabled).toBe(true)
  expect(screen.getByRole('option', { name: 'Saved: Website' })).toBeTruthy()
  expect(screen.queryByRole('button', { name: 'Clear Project default for Acme' })).toBeNull()
  expect(screen.queryByRole('button', { name: 'Clear Service default for Acme' })).toBeNull()
  expect(
    (screen.getByRole('button', { name: 'Magenta for Acme' }) as HTMLButtonElement).disabled,
  ).toBe(true)
  expect(
    (screen.getByRole('checkbox', { name: 'Hide Acme from booking picker' }) as HTMLInputElement)
      .disabled,
  ).toBe(true)

  resolvePickers({
    customers: [{ id: 1, name: 'Acme', billableDefault: true, serviceAssignments: [] }],
    projects: [
      { id: 10, customerId: 1, name: 'Website', billableDefault: true, serviceAssignments: [] },
    ],
    subprojects: [],
    services: [{ id: 5, name: 'Meetings' }],
  })

  await waitFor(() => expect(project.disabled).toBe(false))
  expect(screen.queryByText('Loading current Clockodo choices…')).toBeNull()
  expect(screen.getByRole('option', { name: 'Website' })).toBeTruthy()
  await waitFor(() =>
    expect(
      (screen.getByRole('button', { name: 'Magenta for Acme' }) as HTMLButtonElement).disabled,
    ).toBe(false),
  )
  await waitFor(() =>
    expect(
      (screen.getByRole('checkbox', { name: 'Hide Acme from booking picker' }) as HTMLInputElement)
        .disabled,
    ).toBe(false),
  )
})

test('the pending picker status does not stack on another loading status', async () => {
  let resolvePreferences!: (value: unknown) => void
  let resolvePickers!: (value: unknown) => void
  const pendingPreferences = new Promise((resolve) => (resolvePreferences = resolve))
  const pendingPickers = new Promise((resolve) => (resolvePickers = resolve))
  mockIPC(
    (cmd) => {
      switch (cmd) {
        case 'get_customer_booking_preferences':
          return pendingPreferences
        case 'get_clockodo_pickers':
          return pendingPickers
      }
      throw new Error(`unexpected command ${cmd}`)
    },
    { shouldMockEvents: true },
  )

  render(TimeCustomerSettings, { ...colorProps, colorsLoading: true, customerColors: [] })
  resolvePreferences([])
  expect(await screen.findByText('Loading customer colors…')).toBeTruthy()
  expect(screen.queryByText('Loading current Clockodo choices…')).toBeNull()
  resolvePickers(pickersFor(1, 'Acme'))
})

test('a failed preference read does not prevent the Clockodo customer list from showing', async () => {
  mockIPC(
    (cmd) => {
      switch (cmd) {
        case 'get_customer_booking_preferences':
          throw { kind: 'internal', message: 'Local store unavailable' }
        case 'get_clockodo_pickers':
          return {
            customers: [
              { id: 8, name: 'Current customer', billableDefault: true, serviceAssignments: [] },
            ],
            projects: [],
            subprojects: [],
            services: [],
          }
      }
      throw new Error(`unexpected command ${cmd}`)
    },
    { shouldMockEvents: true },
  )

  render(TimeCustomerSettings, { ...colorProps, customerColors: [] })

  expect(
    await screen.findByText(/Could not load saved booking preferences: Local store unavailable/),
  ).toBeTruthy()
  expect(await screen.findByText('Current customer')).toBeTruthy()
})

test('a slower earlier refresh does not overwrite a newer answer', async () => {
  const preferenceResolvers: Array<(value: unknown) => void> = []
  const pickerResolvers: Array<(value: unknown) => void> = []
  mockIPC(
    (cmd) => {
      switch (cmd) {
        case 'get_customer_booking_preferences':
          return new Promise((resolve) => preferenceResolvers.push(resolve))
        case 'get_clockodo_pickers':
          return new Promise((resolve) => pickerResolvers.push(resolve))
      }
      throw new Error(`unexpected command ${cmd}`)
    },
    { shouldMockEvents: true },
  )

  render(TimeCustomerSettings, { ...colorProps, customerColors: [] })
  await waitFor(() => expect(preferenceResolvers).toHaveLength(1))
  await emit('clockodoChanged', null)
  await waitFor(() => expect(preferenceResolvers).toHaveLength(2))

  preferenceResolvers[1]([preferenceFor('New customer', 2)])
  pickerResolvers[1](pickersFor(2, 'New customer'))
  expect(await screen.findByText('New customer')).toBeTruthy()

  preferenceResolvers[0]([preferenceFor('Old customer', 1)])
  pickerResolvers[0](pickersFor(1, 'Old customer'))
  await new Promise((resolve) => setTimeout(resolve))

  expect(screen.queryByText('Old customer')).toBeNull()
  expect(screen.getByText('New customer')).toBeTruthy()
})

test('clockodoChanged discards the previous login before the new reads settle', async () => {
  const preferenceResolvers: Array<(value: unknown) => void> = []
  const pickerResolvers: Array<(value: unknown) => void> = []
  mockIPC(
    (cmd) => {
      switch (cmd) {
        case 'get_customer_booking_preferences':
          return new Promise((resolve) => preferenceResolvers.push(resolve))
        case 'get_clockodo_pickers':
          return new Promise((resolve) => pickerResolvers.push(resolve))
      }
      throw new Error(`unexpected command ${cmd}`)
    },
    { shouldMockEvents: true },
  )

  render(TimeCustomerSettings, { ...colorProps, customerColors: [] })
  await waitFor(() => expect(preferenceResolvers).toHaveLength(1))
  preferenceResolvers[0]([preferenceFor('Old customer', 1)])
  pickerResolvers[0](pickersFor(1, 'Old customer'))
  expect(await screen.findByText('Old customer')).toBeTruthy()

  await emit('clockodoChanged', null)
  await waitFor(() => expect(preferenceResolvers).toHaveLength(2))
  expect(screen.queryByText('Old customer')).toBeNull()

  preferenceResolvers[1]([preferenceFor('New customer', 2)])
  pickerResolvers[1](pickersFor(2, 'New customer'))
  expect(await screen.findByText('New customer')).toBeTruthy()
  expect(screen.queryByText('Old customer')).toBeNull()
})
