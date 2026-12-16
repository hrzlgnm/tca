<!-- Copyright 2026 hrzlgnm -->
<!-- SPDX-License-Identifier: MIT -->

<script lang="ts">
  import { onMount } from 'svelte'
  import {
    clearCustomerBookingProjectDefault,
    clearCustomerBookingServiceDefault,
    CoreEvent,
    failure,
    getClockodoPickers,
    getCustomerBookingPreferences,
    onCoreEvent,
    setCustomerBookingDisabled,
    setCustomerBookingProjectDefault,
    setCustomerBookingServiceDefault,
    type CustomerBookingPreference,
    type Pickers,
  } from './api'

  interface CustomerRow extends CustomerBookingPreference {
    available: boolean
    configured: boolean
  }

  let preferences = $state<CustomerBookingPreference[]>([])
  let pickers = $state<Pickers | null>(null)
  let loading = $state(true)
  let preferencesLoaded = $state(false)
  let savingCustomer = $state<number | null>(null)
  let error = $state('')
  let pickerError = $state('')
  let reads = 0

  const rows = $derived.by(() => {
    const all = new Map<number, CustomerRow>()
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
        disabled: saved?.disabled ?? false,
        available: true,
        configured: !!saved,
      })
    }
    for (const saved of preferences) {
      if (!all.has(saved.customerId)) {
        all.set(saved.customerId, { ...saved, available: false, configured: true })
      }
    }
    return [...all.values()].sort((a, b) => a.customer.localeCompare(b.customer))
  })

  async function refresh() {
    const current = ++reads
    loading = true
    preferencesLoaded = false
    try {
      const saved = await getCustomerBookingPreferences()
      if (current === reads) {
        preferences = saved
        preferencesLoaded = true
        error = ''
      }
    } catch (err) {
      if (current === reads) {
        preferencesLoaded = false
        error = failure(err).message
      }
    }
    try {
      const currentPickers = await getClockodoPickers()
      if (current === reads) {
        pickers = currentPickers
        pickerError = ''
      }
    } catch (err) {
      if (current === reads) {
        pickers = null
        pickerError = failure(err).message
      }
    } finally {
      if (current === reads) loading = false
    }
  }

  onMount(() => {
    void refresh()
    const stop = onCoreEvent(CoreEvent.clockodoChanged, () => void refresh())
    return () => void stop.then((unlisten) => unlisten())
  })

  async function save(customerId: number, update: () => Promise<unknown>) {
    if (savingCustomer !== null) return
    savingCustomer = customerId
    error = ''
    try {
      await update()
      await refresh()
    } catch (err) {
      error = failure(err).message
    } finally {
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

  function changeProject(row: CustomerRow, value: string) {
    if (value === 'unset') {
      void save(row.customerId, () => clearCustomerBookingProjectDefault(row.customerId))
    } else {
      const projectId = value === 'no-project' ? null : Number(value.slice('project:'.length))
      void save(row.customerId, () => setCustomerBookingProjectDefault(row.customerId, projectId))
    }
  }

  function changeService(row: CustomerRow, value: string) {
    if (value === 'unset') {
      void save(row.customerId, () => clearCustomerBookingServiceDefault(row.customerId))
    } else {
      const serviceId = Number(value.slice('service:'.length))
      void save(row.customerId, () => setCustomerBookingServiceDefault(row.customerId, serviceId))
    }
  }

  const hasProject = (row: CustomerRow) =>
    !!pickers?.projects.some(
      (project) => project.id === row.projectId && project.customerId === row.customerId,
    )
  const hasService = (row: CustomerRow) =>
    !!pickers?.services.some((service) => service.id === row.serviceId)
</script>

<section class="booking-preferences" aria-labelledby="booking-preferences-title">
  <h3 id="booking-preferences-title">Customer booking preferences</h3>
  <p class="hint">
    Defaults are stored on this device for this Clockodo login. Project and Service assignments are
    checked again when booking.
  </p>
  {#if loading}<p class="hint" role="status">Loading customer booking preferences…</p>{/if}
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
        <fieldset class="customer" disabled={savingCustomer !== null || loading}>
          <legend>{row.customer}</legend>
          {#if !row.available}
            <p class="hint">This Customer is no longer in Clockodo’s bookable list.</p>
          {/if}
          <label>
            Default Project
            <select
              aria-label="Default Project for {row.customer}"
              value={projectValue(row)}
              disabled={!preferencesLoaded || !row.available || !pickers}
              onchange={(event) => changeProject(row, event.currentTarget.value)}
            >
              <option value="unset">No default</option>
              <option value="no-project">No project</option>
              {#if row.projectDefaultSet && row.projectId !== null && !hasProject(row)}
                <option value="project:{row.projectId}">
                  Unavailable: {row.project ?? 'saved Project'}
                </option>
              {/if}
              {#each (pickers?.projects ?? []).filter((project) => project.customerId === row.customerId) as project (project.id)}
                <option value="project:{project.id}">{project.name}</option>
              {/each}
            </select>
          </label>
          {#if preferencesLoaded && row.projectDefaultSet && (!row.available || !pickers)}
            <button
              type="button"
              class="clear"
              aria-label="Clear Project default for {row.customer}"
              onclick={() =>
                save(row.customerId, () => clearCustomerBookingProjectDefault(row.customerId))}
            >
              Clear Project default
            </button>
          {/if}

          <label>
            Default Service
            <select
              aria-label="Default Service for {row.customer}"
              value={serviceValue(row)}
              disabled={!preferencesLoaded || !row.available || !pickers}
              onchange={(event) => changeService(row, event.currentTarget.value)}
            >
              <option value="unset">No default</option>
              {#if row.serviceId !== null && !hasService(row)}
                <option value="service:{row.serviceId}">
                  Unavailable: {row.service ?? 'saved Service'}
                </option>
              {/if}
              {#each pickers?.services ?? [] as service (service.id)}
                <option value="service:{service.id}">{service.name}</option>
              {/each}
            </select>
          </label>
          {#if preferencesLoaded && row.serviceId !== null && (!row.available || !pickers)}
            <button
              type="button"
              class="clear"
              aria-label="Clear Service default for {row.customer}"
              onclick={() =>
                save(row.customerId, () => clearCustomerBookingServiceDefault(row.customerId))}
            >
              Clear Service default
            </button>
          {/if}

          <label class="disabled">
            <input
              type="checkbox"
              aria-label="Hide {row.customer} from booking choices"
              checked={row.disabled}
              disabled={!preferencesLoaded || (!row.available && !row.configured)}
              onchange={(event) =>
                save(row.customerId, () =>
                  setCustomerBookingDisabled(row.customerId, event.currentTarget.checked),
                )}
            />
            Hide from booking choices
          </label>
        </fieldset>
      {/each}
    </div>
  {:else if !loading && !pickerError}
    <p class="hint">No bookable Customers are available.</p>
  {/if}
</section>

<style>
  .booking-preferences {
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
  .customers {
    display: grid;
    gap: 0.75rem;
  }
  .customer {
    display: grid;
    gap: 0.5rem;
    border: 1px solid var(--line);
    border-radius: 0.5rem;
    padding: 0.75rem;
  }
  .customer legend {
    padding: 0 0.25rem;
    font-weight: 600;
  }
  label {
    display: grid;
    gap: 0.25rem;
    font-size: 0.9em;
  }
  select {
    min-width: 0;
    padding: 0.4rem;
    border: 1px solid var(--line2);
    border-radius: 0.4rem;
    background: var(--bg);
    color: var(--fg);
    font: inherit;
  }
  .disabled {
    display: flex;
    align-items: center;
    gap: 0.5rem;
  }
  .clear {
    justify-self: start;
  }
</style>
