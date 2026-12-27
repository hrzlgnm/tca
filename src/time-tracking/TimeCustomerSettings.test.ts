// Copyright 2026 hrzlgnm
// SPDX-License-Identifier: MIT

import { cleanup, fireEvent, render, screen, waitFor } from '@testing-library/svelte'
import { afterEach, expect, test } from 'vitest'
import { fakeCore, type FakeCore } from '../testing/fake-core'
import { showLanguage } from '../i18n/i18n.svelte'
import TimeCustomerSettings from './TimeCustomerSettings.svelte'

/** The fake serving the current test, closed after it. */
let core: FakeCore | undefined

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
  core?.close()
  core = undefined
})

test('settings show current names, stale saved values and an accessible hide-from-picker control', async () => {
  let hiddenFromPickerState = true
  core = fakeCore({
    get_customer_booking_preferences: () => [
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
    ],
    get_clockodo_pickers: {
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
    },
    set_customer_hidden_from_picker: (args: Record<string, unknown>) => {
      hiddenFromPickerState = (args as { hiddenFromPicker: boolean }).hiddenFromPicker
      return null
    },
  })
  const calls = core.calls()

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
  await waitFor(() => expect(project.textContent).toContain('Website'))
  await fireEvent.click(project)
  expect(screen.getByRole('option', { name: 'Website' })).toBeTruthy()
  await fireEvent.keyDown(project, { key: 'Escape' })
  const service = screen.getByRole('combobox', { name: 'Default Service for Acme' })
  await waitFor(() => expect(service.textContent).toContain('Unavailable: Archived service'))
  await fireEvent.click(service)
  expect(screen.getByRole('option', { name: 'Unavailable: Archived service' })).toBeTruthy()
  await fireEvent.keyDown(service, { key: 'Escape' })

  await waitFor(() => {
    expect(calls).toContainEqual([
      'set_customer_hidden_from_picker',
      { customerId: 1, hiddenFromPicker: false },
    ])
  })
})

test('stale defaults can be cleared when current Clockodo picker data is unavailable', async () => {
  let projectDefaultSet = true
  core = fakeCore({
    get_customer_booking_preferences: () => [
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
    ],
    get_clockodo_pickers: () => {
      throw { kind: 'network', message: 'Clockodo is offline' }
    },
    clear_customer_booking_project_default: () => {
      projectDefaultSet = false
      return null
    },
  })

  render(TimeCustomerSettings, { ...colorProps, customerColors: [] })
  expect(await screen.findByText(/Clockodo is offline/)).toBeTruthy()
  expect(await screen.findByText('Unavailable: Archived project')).toBeTruthy()
  const clear = screen.getByRole('button', {
    name: 'Clear Project default for Former customer',
  }) as HTMLButtonElement
  await waitFor(() => expect(clear.disabled).toBe(false))
  await fireEvent.click(clear)

  await waitFor(() =>
    expect(core!.calls().map(([cmd]) => cmd)).toContain('clear_customer_booking_project_default'),
  )
})

test('customers missing from the current bookable list are not customizable', async () => {
  core = fakeCore({
    get_customer_booking_preferences: [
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
    ],
    get_clockodo_pickers: {
      customers: [
        { id: 8, name: 'Current customer', billableDefault: true, serviceAssignments: [] },
      ],
      projects: [],
      subprojects: [],
      services: [],
    },
  })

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
  const rejected = () => {
    throw { kind: 'validation', message: 'Preference rejected' }
  }
  core = fakeCore({
    get_customer_booking_preferences: [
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
    ],
    get_clockodo_pickers: {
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
    },
    set_customer_booking_project_default: rejected,
    set_customer_booking_service_default: rejected,
    set_customer_hidden_from_picker: rejected,
  })

  render(TimeCustomerSettings, { ...colorProps, customerColors: [] })

  const project = (await screen.findByRole('combobox', {
    name: 'Default Project for Acme',
  })) as HTMLButtonElement
  await waitFor(() => expect(project.textContent).toContain('Website'))
  await fireEvent.click(project)
  await fireEvent.click(screen.getByRole('option', { name: 'Support' }))
  await screen.findByText('Preference rejected')
  await waitFor(() => expect(project.textContent).toContain('Website'))

  const service = screen.getByRole('combobox', {
    name: 'Default Service for Acme',
  }) as HTMLButtonElement
  await waitFor(() => expect(service.textContent).toContain('Meetings'))
  await fireEvent.click(service)
  await fireEvent.click(screen.getByRole('option', { name: 'Development' }))
  await screen.findByText('Preference rejected')
  await waitFor(() => expect(service.textContent).toContain('Meetings'))

  const hide = screen.getByRole('checkbox', {
    name: 'Hide Acme from booking picker',
  }) as HTMLInputElement
  await fireEvent.click(hide)
  await screen.findByText('Preference rejected')
  await waitFor(() => expect(hide.checked).toBe(false))
})

test('saved booking preferences show before the Clockodo pickers arrive', async () => {
  let resolvePreferences!: (value: unknown) => void
  let resolvePickers!: (value: unknown) => void
  const pendingPreferences = new Promise((resolve) => (resolvePreferences = resolve))
  const pendingPickers = new Promise((resolve) => (resolvePickers = resolve))
  core = fakeCore({
    get_customer_booking_preferences: () => pendingPreferences,
    get_clockodo_pickers: () => pendingPickers,
  })

  render(TimeCustomerSettings, { ...colorProps, customerColors: [acmeColor] })
  await waitFor(() =>
    expect(core!.calls().map(([cmd]) => cmd)).toEqual([
      'get_customer_booking_preferences',
      'get_clockodo_pickers',
    ]),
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
  }) as HTMLButtonElement
  expect(project.disabled).toBe(true)
  expect(project.getAttribute('aria-disabled')).toBe('true')
  await waitFor(() => expect(project.textContent).toContain('Saved: Website'))
  // A disabled listbox keeps showing its saved choice but never opens.
  await fireEvent.click(project)
  expect(screen.queryByRole('listbox')).toBeNull()
  const service = screen.getByRole('combobox', {
    name: 'Default Service for Acme',
  }) as HTMLButtonElement
  expect(service.disabled).toBe(true)
  expect(service.getAttribute('aria-disabled')).toBe('true')
  await waitFor(() => expect(service.textContent).toContain('Saved: Meetings'))
  await fireEvent.click(service)
  expect(screen.queryByRole('listbox')).toBeNull()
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
  await fireEvent.click(project)
  expect(screen.getByRole('option', { name: 'Website' })).toBeTruthy()
  await waitFor(() => expect(service.disabled).toBe(false))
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
  core = fakeCore({
    get_customer_booking_preferences: () => pendingPreferences,
    get_clockodo_pickers: () => pendingPickers,
  })

  render(TimeCustomerSettings, { ...colorProps, colorsLoading: true, customerColors: [] })
  resolvePreferences([])
  expect(await screen.findByText('Loading customer colors…')).toBeTruthy()
  expect(screen.queryByText('Loading current Clockodo choices…')).toBeNull()
  resolvePickers(pickersFor(1, 'Acme'))
})

test('a failed preference read does not prevent the Clockodo customer list from showing', async () => {
  core = fakeCore({
    get_customer_booking_preferences: () => {
      throw { kind: 'internal', message: 'Local store unavailable' }
    },
    get_clockodo_pickers: {
      customers: [
        { id: 8, name: 'Current customer', billableDefault: true, serviceAssignments: [] },
      ],
      projects: [],
      subprojects: [],
      services: [],
    },
  })

  render(TimeCustomerSettings, { ...colorProps, customerColors: [] })

  expect(
    await screen.findByText(/Could not load saved booking preferences: Local store unavailable/),
  ).toBeTruthy()
  expect(await screen.findByText('Current customer')).toBeTruthy()
})

test('a slower earlier refresh does not overwrite a newer answer', async () => {
  const preferenceResolvers: Array<(value: unknown) => void> = []
  const pickerResolvers: Array<(value: unknown) => void> = []
  core = fakeCore({
    get_customer_booking_preferences: () =>
      new Promise((resolve) => preferenceResolvers.push(resolve)),
    get_clockodo_pickers: () => new Promise((resolve) => pickerResolvers.push(resolve)),
  })

  render(TimeCustomerSettings, { ...colorProps, customerColors: [] })
  await waitFor(() => expect(preferenceResolvers).toHaveLength(1))
  await core!.emit('clockodoChanged', null)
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
  core = fakeCore({
    get_customer_booking_preferences: () =>
      new Promise((resolve) => preferenceResolvers.push(resolve)),
    get_clockodo_pickers: () => new Promise((resolve) => pickerResolvers.push(resolve)),
  })

  render(TimeCustomerSettings, { ...colorProps, customerColors: [] })
  await waitFor(() => expect(preferenceResolvers).toHaveLength(1))
  preferenceResolvers[0]([preferenceFor('Old customer', 1)])
  pickerResolvers[0](pickersFor(1, 'Old customer'))
  expect(await screen.findByText('Old customer')).toBeTruthy()

  await core!.emit('clockodoChanged', null)
  await waitFor(() => expect(preferenceResolvers).toHaveLength(2))
  expect(screen.queryByText('Old customer')).toBeNull()

  preferenceResolvers[1]([preferenceFor('New customer', 2)])
  pickerResolvers[1](pickersFor(2, 'New customer'))
  expect(await screen.findByText('New customer')).toBeTruthy()
  expect(screen.queryByText('Old customer')).toBeNull()
})

test('booking default choices keep the exact values the selects used', async () => {
  core = fakeCore({
    get_customer_booking_preferences: () => [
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
    ],
    get_clockodo_pickers: {
      customers: [{ id: 1, name: 'Acme', billableDefault: true, serviceAssignments: [] }],
      projects: [
        { id: 10, customerId: 1, name: 'Website', billableDefault: true, serviceAssignments: [] },
      ],
      subprojects: [],
      services: [
        { id: 5, name: 'Meetings' },
        { id: 6, name: 'Development' },
      ],
    },
    set_customer_booking_project_default: () => null,
    clear_customer_booking_project_default: () => null,
    set_customer_booking_service_default: () => null,
    clear_customer_booking_service_default: () => null,
  })
  const calls = core.calls()
  render(TimeCustomerSettings, { ...colorProps, customerColors: [] })

  const project = (await screen.findByRole('combobox', {
    name: 'Default Project for Acme',
  })) as HTMLButtonElement
  const service = screen.getByRole('combobox', {
    name: 'Default Service for Acme',
  }) as HTMLButtonElement

  await waitFor(() => expect(project.disabled).toBe(false))
  await fireEvent.click(project)
  await fireEvent.click(screen.getByRole('option', { name: 'No project' }))
  expect(screen.queryByRole('listbox')).toBeNull()
  await waitFor(() =>
    expect(calls).toContainEqual([
      'set_customer_booking_project_default',
      { customerId: 1, projectId: null },
    ]),
  )

  await waitFor(() => expect(project.disabled).toBe(false))
  await fireEvent.click(project)
  await fireEvent.click(screen.getByRole('option', { name: 'No default' }))
  await waitFor(() =>
    expect(calls).toContainEqual(['clear_customer_booking_project_default', { customerId: 1 }]),
  )

  await waitFor(() => expect(service.disabled).toBe(false))
  await fireEvent.click(service)
  await fireEvent.click(screen.getByRole('option', { name: 'Development' }))
  await waitFor(() =>
    expect(calls).toContainEqual([
      'set_customer_booking_service_default',
      { customerId: 1, serviceId: 6 },
    ]),
  )

  await waitFor(() => expect(service.disabled).toBe(false))
  await fireEvent.click(service)
  await fireEvent.click(screen.getByRole('option', { name: 'No default' }))
  await waitFor(() =>
    expect(calls).toContainEqual(['clear_customer_booking_service_default', { customerId: 1 }]),
  )
})

test('Customer settings read in German, Customer names as they are', async () => {
  showLanguage({ preference: 'de', locale: 'de-DE' })
  core = fakeCore({
    get_customer_booking_preferences: () => [preferenceFor('Acme', 1)],
    get_clockodo_pickers: pickersFor(1, 'Acme'),
  })
  render(TimeCustomerSettings, colorProps)
  expect(
    await screen.findByRole('checkbox', { name: '„Acme“ in der Buchungsauswahl ausblenden' }),
  ).toBeTruthy()
  expect(screen.getByRole('heading', { name: 'Kunden' })).toBeTruthy()
  expect(screen.getByRole('button', { name: 'Blutorange für „Acme“' })).toBeTruthy()
})

test('a failed read shown before a language change is reworded, its reason kept', async () => {
  core = fakeCore({
    get_customer_booking_preferences: () => {
      throw { kind: 'store', message: 'Local store unavailable', tried: [] }
    },
    get_clockodo_pickers: pickersFor(1, 'Acme'),
  })
  render(TimeCustomerSettings, colorProps)
  await screen.findByText(/^Could not load saved booking preferences: Local store/)
  showLanguage({ preference: 'de', locale: 'de-DE' })
  expect(
    await screen.findByText(
      'Gespeicherte Buchungsvorgaben konnten nicht geladen werden: Local store unavailable',
    ),
  ).toBeTruthy()
})

test('open customer settings follow a language change', async () => {
  core = fakeCore({
    get_customer_booking_preferences: () => [preferenceFor('Acme', 1)],
    get_clockodo_pickers: pickersFor(1, 'Acme'),
  })
  render(TimeCustomerSettings, colorProps)
  await screen.findByText('Acme')
  showLanguage({ preference: 'de', locale: 'de-DE' })
  expect(await screen.findByRole('heading', { name: 'Kunden' })).toBeTruthy()
  showLanguage({ preference: 'en', locale: 'en-GB' })
  expect(await screen.findByRole('heading', { name: 'Customers' })).toBeTruthy()
  showLanguage({ preference: 'system', locale: 'en-US' })
  await Promise.resolve()
})

test('a stale Service default can be cleared when Clockodo pickers are offline', async () => {
  let serviceDefaultSet = true
  core = fakeCore({
    get_customer_booking_preferences: () => [
      {
        customerId: 7,
        customer: 'Former customer',
        projectDefaultSet: false,
        projectId: null,
        project: null,
        serviceId: serviceDefaultSet ? 88 : null,
        service: serviceDefaultSet ? 'Archived service' : null,
        hiddenFromPicker: false,
      },
    ],
    get_clockodo_pickers: () => {
      throw { kind: 'network', message: 'Clockodo is offline' }
    },
    clear_customer_booking_service_default: () => {
      serviceDefaultSet = false
      return null
    },
  })
  render(TimeCustomerSettings, { ...colorProps, customerColors: [] })
  expect(await screen.findByText('Unavailable: Archived service')).toBeTruthy()
  const clear = screen.getByRole('button', { name: 'Clear Service default for Former customer' })
  await fireEvent.click(clear)
  await waitFor(() =>
    expect(core!.calls().map(([cmd]) => cmd)).toContain('clear_customer_booking_service_default'),
  )
})

test('loading statuses distinguish colors, choices and pending pickers', async () => {
  let resolvePickers!: (value: unknown) => void
  core = fakeCore({
    get_customer_booking_preferences: () => [],
    get_clockodo_pickers: () => new Promise((resolve) => (resolvePickers = resolve)),
  })
  const { rerender } = render(TimeCustomerSettings, {
    ...colorProps,
    colorsLoading: true,
    customerColors: [],
  })
  expect(screen.getByRole('status').textContent).toContain('Loading customer colors')
  await rerender({ ...colorProps, colorsLoading: false, customerColors: [] })
  await waitFor(() =>
    expect(screen.getByRole('status').textContent).toContain('Loading current Clockodo choices'),
  )
  await rerender({
    ...colorProps,
    colorsLoading: false,
    savingColor: true,
    customerColors: [],
  })
  expect(screen.getByRole('status').textContent).toContain('Saving customer color')
  resolvePickers(pickersFor(1, 'Acme'))
})

test('a customer whose name or service has no colour shows the neutral color name', async () => {
  core = fakeCore({
    get_customer_booking_preferences: () => [preferenceFor('Acme', 1)],
    get_clockodo_pickers: () => pickersFor(1, 'Acme'),
  })
  render(TimeCustomerSettings, {
    ...colorProps,
    customerColors: [
      {
        customerId: 1,
        customer: 'Acme',
        clockodoColor: null,
        overrideColor: 99,
        colorCode: 3,
      },
    ],
  })
  expect(await screen.findByText('Acme')).toBeTruthy()
  expect(screen.getByText(/No color/)).toBeTruthy()
})
