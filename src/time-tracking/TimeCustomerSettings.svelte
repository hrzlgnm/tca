<!-- Copyright 2026 hrzlgnm -->
<!-- SPDX-License-Identifier: MIT -->

<script lang="ts">
  import { onMount } from 'svelte'
  import {
    commands,
    events,
    apiError,
    onCoreEvent,
    type CustomerBookingPreference,
    type Pickers,
    type TimeCustomerColorView,
  } from '../contract'
  import {
    customTimeCustomerColorCode,
    TIME_CUSTOMER_COLORS,
    timeCustomerColorHex,
    timeCustomerColorName,
  } from './colors'
  import ListPicker from '../shared/ListPicker.svelte'
  import type { Choice } from '../shared/choice'
  import Spinner from '../Spinner.svelte'

  interface CustomerRow extends CustomerBookingPreference {
    available: boolean
    awaitingPickers: boolean
    configured: boolean
    color: TimeCustomerColorView | null
  }

  let {
    customerColors,
    colorsLoading,
    savingColor,
    colorBusy,
    colorStatusError,
    onChooseCustomerColor,
    saving = $bindable(false),
  }: {
    customerColors: TimeCustomerColorView[]
    colorsLoading: boolean
    savingColor: boolean
    colorBusy: boolean
    colorStatusError: string
    onChooseCustomerColor: (customerId: number, code: number | null) => Promise<void>
    /** Set while a booking preference is written, not while it is read back. */
    saving?: boolean
  } = $props()

  let preferences = $state<CustomerBookingPreference[]>([])
  let pickers = $state<Pickers | null>(null)
  let preferencesLoading = $state(true)
  let pickersLoading = $state(true)
  let preferencesLoaded = $state(false)
  let savingCustomer = $state<number | null>(null)
  let error = $state('')
  let pickerError = $state('')
  let reads = 0

  /** Picker lists are on their way, so saved rows cannot be reconciled yet. */
  const pickersPending = $derived(pickersLoading && !pickers)

  const rows = $derived.by(() => {
    const all = new Map<number, CustomerRow>()
    const colors = new Map(customerColors.map((one) => [one.customerId, one]))
    for (const customer of pickers?.customers ?? []) {
      const saved = preferences.find((one) => one.customerId === customer.id)
      all.set(customer.id, {
        customerId: customer.id,
        customer: customer.name,
        projectDefaultSet: saved?.projectDefaultSet ?? false,
        projectId: saved?.projectId ?? null,
        project: saved?.project ?? null,
        serviceId: saved?.serviceId ?? null,
        service: saved?.service ?? null,
        hiddenFromPicker: saved?.hiddenFromPicker ?? false,
        available: true,
        awaitingPickers: false,
        configured: !!saved,
        color: colors.get(customer.id) ?? null,
      })
    }
    if (!pickers) {
      for (const saved of preferences) {
        if (!all.has(saved.customerId)) {
          all.set(saved.customerId, {
            ...saved,
            available: false,
            awaitingPickers: pickersPending,
            configured: true,
            color: colors.get(saved.customerId) ?? null,
          })
        }
      }
      for (const color of customerColors) {
        if (!all.has(color.customerId)) {
          all.set(color.customerId, {
            customerId: color.customerId,
            customer: color.customer,
            projectDefaultSet: false,
            projectId: null,
            project: null,
            serviceId: null,
            service: null,
            hiddenFromPicker: false,
            available: false,
            awaitingPickers: pickersPending,
            configured: false,
            color,
          })
        }
      }
    }
    return [...all.values()].sort((a, b) => a.customer.localeCompare(b.customer))
  })

  async function refresh() {
    const current = ++reads
    preferencesLoading = true
    pickersLoading = true
    preferencesLoaded = false

    // The two reads have different sources (local store vs Clockodo-backed
    // picker cache), so they run together and settle on their own.
    const preferenceRead = commands
      .getCustomerBookingPreferences()
      .then((saved) => {
        if (current !== reads) return
        preferences = saved
        preferencesLoaded = true
        error = ''
      })
      .catch((err) => {
        if (current !== reads) return
        preferencesLoaded = false
        error = `Could not load saved booking preferences: ${apiError(err).message}`
      })
      .finally(() => {
        if (current === reads) preferencesLoading = false
      })

    const pickerRead = commands
      .getClockodoPickers()
      .then((currentPickers) => {
        if (current !== reads) return
        pickers = currentPickers
        pickerError = ''
      })
      .catch((err) => {
        if (current !== reads) return
        pickers = null
        pickerError = apiError(err).message
      })
      .finally(() => {
        if (current === reads) pickersLoading = false
      })

    await Promise.all([preferenceRead, pickerRead])
  }

  onMount(() => {
    void refresh()
    const stop = onCoreEvent(events.clockodoChanged, () => {
      // Clockodo-scoped state may belong to a previous login: discard it
      // before reading again.
      preferences = []
      pickers = null
      error = ''
      pickerError = ''
      void refresh()
    })
    return () => void stop.then((unlisten) => unlisten())
  })

  async function save(
    customerId: number,
    update: () => Promise<unknown>,
    rollback: () => void = () => {},
  ) {
    if (savingCustomer !== null) return
    savingCustomer = customerId
    error = ''
    saving = true
    try {
      await update()
      saving = false
      await refresh()
    } catch (err) {
      rollback()
      error = apiError(err).message
    } finally {
      saving = false
      savingCustomer = null
    }
  }

  const projectValue = (row: CustomerRow) =>
    !row.projectDefaultSet
      ? 'unset'
      : row.projectId === null
        ? 'no-project'
        : `project:${row.projectId}`
  const serviceValue = (row: CustomerRow) =>
    row.serviceId === null ? 'unset' : `service:${row.serviceId}`

  // The listbox edits a draft: a save refreshes the saved row, and a rejected
  // one puts the draft back. Seeded from the row whenever the saved values
  // settle, never while a save is in flight (the draft is what is being sent).
  let projectDrafts = $state<Record<number, string>>({})
  let serviceDrafts = $state<Record<number, string>>({})
  $effect(() => {
    if (savingCustomer !== null) return
    for (const row of rows) {
      projectDrafts[row.customerId] = projectValue(row)
      serviceDrafts[row.customerId] = serviceValue(row)
    }
  })

  function projectChoices(row: CustomerRow): Choice<string>[] {
    const choices: Choice<string>[] = [
      { value: 'unset', label: 'No default' },
      { value: 'no-project', label: 'No project' },
    ]
    if (row.projectDefaultSet && row.projectId !== null && !hasProject(row)) {
      choices.push({
        value: `project:${row.projectId}`,
        label: row.awaitingPickers
          ? `Saved: ${row.project ?? 'Project'}`
          : `Unavailable: ${row.project ?? 'saved Project'}`,
      })
    }
    for (const project of (pickers?.projects ?? []).filter(
      (project) => project.customerId === row.customerId,
    )) {
      choices.push({ value: `project:${project.id}`, label: project.name })
    }
    return choices
  }

  function serviceChoices(row: CustomerRow): Choice<string>[] {
    const choices: Choice<string>[] = [{ value: 'unset', label: 'No default' }]
    if (row.serviceId !== null && !hasService(row)) {
      choices.push({
        value: `service:${row.serviceId}`,
        label: row.awaitingPickers
          ? `Saved: ${row.service ?? 'Service'}`
          : `Unavailable: ${row.service ?? 'saved Service'}`,
      })
    }
    for (const service of pickers?.services ?? []) {
      choices.push({ value: `service:${service.id}`, label: service.name })
    }
    return choices
  }

  /** Whether the Project and Service listboxes are unavailable: while the
   * preferences or pickers load, for a Customer not in the bookable list,
   * and while a save runs. */
  const bookingDisabled = (row: CustomerRow) =>
    !preferencesLoaded || !row.available || !pickers || savingCustomer !== null || pickersLoading

  function changeProject(row: CustomerRow, value: string) {
    const rollback = () => {
      projectDrafts[row.customerId] = projectValue(row)
    }
    if (value === 'unset') {
      void save(
        row.customerId,
        () => commands.clearCustomerBookingProjectDefault(row.customerId),
        rollback,
      )
    } else {
      const projectId = value === 'no-project' ? null : Number(value.slice('project:'.length))
      void save(
        row.customerId,
        () => commands.setCustomerBookingProjectDefault(row.customerId, projectId),
        rollback,
      )
    }
  }

  function changeService(row: CustomerRow, value: string) {
    const rollback = () => {
      serviceDrafts[row.customerId] = serviceValue(row)
    }
    if (value === 'unset') {
      void save(
        row.customerId,
        () => commands.clearCustomerBookingServiceDefault(row.customerId),
        rollback,
      )
    } else {
      const serviceId = Number(value.slice('service:'.length))
      void save(
        row.customerId,
        () => commands.setCustomerBookingServiceDefault(row.customerId, serviceId),
        rollback,
      )
    }
  }

  const hasProject = (row: CustomerRow) =>
    !!pickers?.projects.some(
      (project) => project.id === row.projectId && project.customerId === row.customerId,
    )
  const hasService = (row: CustomerRow) =>
    !!pickers?.services.some((service) => service.id === row.serviceId)
  const colorName = (code: number | null) => timeCustomerColorName(code) ?? 'No color'
</script>

<section class="customer-settings" aria-labelledby="customer-settings-title">
  <h3 id="customer-settings-title">Customers</h3>
  <p class="hint">
    Colors and booking choices are stored on this device for this Clockodo login. Project and
    Service assignments are checked again when booking.
  </p>
  {#if preferencesLoading || colorsLoading || savingColor}
    <p class="loading" role="status">
      <Spinner size="0.9rem" />
      {savingColor
        ? 'Saving customer color…'
        : colorsLoading
          ? 'Loading customer colors…'
          : 'Loading customer choices…'}
    </p>
  {/if}
  {#if pickersPending && !preferencesLoading && !colorsLoading && !savingColor && savingCustomer === null}
    <p class="loading" role="status">
      <Spinner size="0.9rem" />
      Loading current Clockodo choices…
    </p>
  {/if}
  {#if !customerColors.length && !colorsLoading && !colorStatusError}
    <p class="hint">Customer color choices appear after the first Time-entry refresh.</p>
  {/if}
  {#if pickerError}
    <p class="error" role="alert">
      Could not load current Clockodo choices: {pickerError}. Existing defaults can still be
      cleared.
    </p>
    <button type="button" class="retry" onclick={() => void refresh()}>Retry picker choices</button>
  {/if}
  {#if error}
    <p class="error" role="alert">{error}</p>
    {#if !preferencesLoaded}
      <button type="button" class="retry" onclick={() => void refresh()}>Retry settings</button>
    {/if}
  {/if}
  {#if savingCustomer !== null}
    <p class="hint" role="status">Saving customer booking preference…</p>
  {/if}

  {#if rows.length}
    <div class="customers">
      {#each rows as row (row.customerId)}
        <fieldset class="customer">
          <legend>{row.customer}</legend>
          {#if !row.available && !row.awaitingPickers}
            <p class="hint">This Customer is no longer in Clockodo’s bookable list.</p>
          {/if}
          <label class="hidden-from-picker">
            <input
              type="checkbox"
              aria-label="Hide {row.customer} from booking picker"
              checked={row.hiddenFromPicker}
              disabled={!preferencesLoaded ||
                (!row.available && !row.configured) ||
                row.awaitingPickers ||
                savingCustomer !== null ||
                preferencesLoading}
              onchange={(event) => {
                const checkbox = event.currentTarget
                void save(
                  row.customerId,
                  () => commands.setCustomerHiddenFromPicker(row.customerId, checkbox.checked),
                  () => {
                    checkbox.checked = row.hiddenFromPicker
                  },
                )
              }}
            />
            Hide from booking picker
          </label>
          <details class="customer-choices" open={!row.hiddenFromPicker}>
            <summary>
              {row.hiddenFromPicker
                ? 'Show color and booking choices'
                : 'Color and booking choices'}
            </summary>
            {#if row.color}
              <div class="customer-color">
                <span
                  class="swatch"
                  aria-hidden="true"
                  style:background={timeCustomerColorHex(row.color.colorCode) ?? 'var(--muted)'}
                ></span>
                <span class="customer-name">
                  <span>Customer color</span>
                  <small>
                    Current: {row.color.overrideColor != null
                      ? `tca override · ${colorName(row.color.overrideColor)}`
                      : row.color.clockodoColor != null
                        ? `Clockodo · ${colorName(row.color.clockodoColor)}`
                        : 'No Clockodo color'}
                  </small>
                </span>
                <div class="color-options" role="group" aria-label="Colors for {row.customer}">
                  {#each TIME_CUSTOMER_COLORS as color (color.code)}
                    <button
                      type="button"
                      class="color-option"
                      style="--color: {color.hex}"
                      aria-label="{color.name} for {row.customer}"
                      aria-pressed={row.color.overrideColor === color.code}
                      title={color.name}
                      disabled={colorBusy ||
                        colorsLoading ||
                        !!colorStatusError ||
                        row.awaitingPickers}
                      onclick={() => void onChooseCustomerColor(row.customerId, color.code)}
                    ></button>
                  {/each}
                  <input
                    type="color"
                    aria-label="Custom color for {row.customer}"
                    title="Custom color"
                    value={timeCustomerColorHex(row.color.colorCode) ?? '#808080'}
                    disabled={colorBusy ||
                      colorsLoading ||
                      !!colorStatusError ||
                      row.awaitingPickers}
                    onchange={(event) =>
                      void onChooseCustomerColor(
                        row.customerId,
                        customTimeCustomerColorCode(event.currentTarget.value),
                      )}
                  />
                  <button
                    type="button"
                    class="reset-color"
                    aria-label="Use Clockodo's color for {row.customer}"
                    disabled={colorBusy ||
                      colorsLoading ||
                      !!colorStatusError ||
                      row.awaitingPickers ||
                      row.color.overrideColor === null}
                    onclick={() => void onChooseCustomerColor(row.customerId, null)}
                  >
                    Use Clockodo's color
                  </button>
                </div>
              </div>
            {/if}

            <div class="booking-defaults">
              <div class="booking-field">
                <span>Default Project</span>
                <ListPicker
                  label="Default Project for {row.customer}"
                  choices={projectChoices(row)}
                  bind:value={projectDrafts[row.customerId]}
                  disabled={bookingDisabled(row)}
                  onchange={(value) => changeProject(row, value)}
                />
              </div>
              {#if preferencesLoaded && row.projectDefaultSet && !row.awaitingPickers && (!row.available || !pickers)}
                <button
                  type="button"
                  class="clear"
                  aria-label="Clear Project default for {row.customer}"
                  disabled={savingCustomer !== null || preferencesLoading || pickersLoading}
                  onclick={() =>
                    save(row.customerId, () =>
                      commands.clearCustomerBookingProjectDefault(row.customerId),
                    )}
                >
                  Clear Project default
                </button>
              {/if}

              <div class="booking-field">
                <span>Default Service</span>
                <ListPicker
                  label="Default Service for {row.customer}"
                  choices={serviceChoices(row)}
                  bind:value={serviceDrafts[row.customerId]}
                  disabled={bookingDisabled(row)}
                  onchange={(value) => changeService(row, value)}
                />
              </div>
              {#if preferencesLoaded && row.serviceId !== null && !row.awaitingPickers && (!row.available || !pickers)}
                <button
                  type="button"
                  class="clear"
                  aria-label="Clear Service default for {row.customer}"
                  disabled={savingCustomer !== null || preferencesLoading || pickersLoading}
                  onclick={() =>
                    save(row.customerId, () =>
                      commands.clearCustomerBookingServiceDefault(row.customerId),
                    )}
                >
                  Clear Service default
                </button>
              {/if}
            </div>
          </details>
        </fieldset>
      {/each}
    </div>
  {:else if !preferencesLoading && !pickersLoading && !pickerError}
    <p class="hint">No bookable Customers are available.</p>
  {/if}
</section>

<style>
  .customer-settings {
    margin: 1.25rem 0;
  }
  h3 {
    margin: 0 0 0.4rem;
  }
  .hint,
  .error {
    color: var(--muted);
    font-size: 0.9em;
  }
  .error {
    color: var(--danger);
  }
  .loading {
    display: flex;
    align-items: center;
    gap: 0.5rem;
    color: var(--muted);
    font-size: 0.9em;
  }
  .customers {
    display: grid;
    gap: 0.6rem;
  }
  .customer {
    display: grid;
    gap: 0.65rem;
    border: 1px solid var(--line);
    border-radius: 0.5rem;
    padding: 0.75rem;
  }
  .customer legend {
    padding: 0 0.25rem;
    font-weight: 600;
  }
  .customer-color {
    display: grid;
    grid-template-columns: 0.8rem minmax(0, 1fr);
    gap: 0.3rem 0.6rem;
    align-items: center;
  }
  .swatch {
    width: 0.8rem;
    height: 0.8rem;
    border: 1px solid color-mix(in srgb, currentColor 25%, transparent);
    border-radius: 50%;
  }
  .customer-name {
    display: grid;
  }
  .customer-name small {
    color: var(--muted);
    font-size: 0.8em;
  }
  .color-options {
    grid-column: 2;
    display: flex;
    flex-wrap: wrap;
    gap: 0.125rem;
    align-items: center;
  }
  .color-option {
    flex: 0 0 24px;
    width: 24px;
    height: 32px;
    box-sizing: border-box;
    padding: 0;
    border: 0;
    background: transparent;
  }
  .color-option::before {
    content: '';
    display: block;
    width: 16px;
    height: 16px;
    box-sizing: border-box;
    margin: auto;
    border: 1px solid color-mix(in srgb, currentColor 35%, transparent);
    border-radius: 50%;
    background: var(--color);
  }
  .color-option[aria-pressed='true']::before {
    outline: 2px solid var(--accent);
    outline-offset: 2px;
  }
  .color-option:focus-visible,
  .color-options input:focus-visible {
    outline: 2px solid var(--accent);
    outline-offset: 2px;
  }
  .color-options input[type='color'] {
    width: 2rem;
    height: 1.7rem;
    padding: 0;
    cursor: pointer;
  }
  .reset-color {
    font-size: 0.8em;
  }
  .booking-defaults {
    display: grid;
    grid-template-columns: repeat(2, minmax(0, 1fr));
    gap: 0.5rem;
  }
  label,
  .booking-field {
    display: grid;
    gap: 0.25rem;
    font-size: 0.9em;
  }
  .hidden-from-picker {
    display: flex;
    align-items: center;
    gap: 0.5rem;
  }
  .clear {
    justify-self: start;
  }
  @media (max-width: 32rem) {
    .booking-defaults {
      grid-template-columns: 1fr;
    }
  }
</style>
