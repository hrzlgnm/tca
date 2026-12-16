<!-- Copyright 2026 hrzlgnm -->
<!-- SPDX-License-Identifier: MIT -->

<!-- The Clockodo Time tracker (decision #26): connected with the login email
     and a personal API key, which goes to the core once and is never shown
     again. A refused key puts it in "needs login" until the key is entered
     again. -->
<script lang="ts">
  import { onMount } from 'svelte'
  import {
    connectClockodo,
    CoreEvent,
    disconnectClockodo,
    failure,
    getTimeCustomerColors,
    getClockodoStatus,
    onCoreEvent,
    setTimeCustomerColor,
    type TimeTrackerStatus,
    type TimeCustomerColorView,
  } from './api'
  import {
    customTimeCustomerColorCode,
    TIME_CUSTOMER_COLORS,
    timeCustomerColorHex,
    timeCustomerColorName,
  } from './week/layout'
  import TimeCustomerBookingPreferences from './TimeCustomerBookingPreferences.svelte'

  let tracker = $state<TimeTrackerStatus | null>(null)
  let customerColors = $state<TimeCustomerColorView[]>([])
  let loaded = $state(false)
  let email = $state('')
  let apiKey = $state('')
  let busy = $state(false)
  let colorsLoading = $state(false)
  let savingColor = $state(false)
  /** Busy connecting or disconnecting: the sheet holding this stays open. */
  let { working = $bindable(false), compact = false }: { working?: boolean; compact?: boolean } =
    $props()
  $effect(() => {
    working = busy
  })
  /** A failed connect or disconnect. */
  let error = $state('')
  /** A failed status lookup, gone with the next that succeeds. */
  let statusError = $state('')

  // Status reads can finish out of order; only the newest may show.
  let reads = 0
  async function refresh() {
    const current = ++reads
    if (tracker) colorsLoading = true
    try {
      const status = await getClockodoStatus()
      if (current !== reads) return
      if (tracker?.email !== status?.email) customerColors = []
      tracker = status
      loaded = true
      colorsLoading = status !== null
      const colors = status ? await getTimeCustomerColors() : []
      if (current !== reads) return
      statusError = ''
      customerColors = colors
    } catch (err) {
      if (current === reads) statusError = failure(err).message
    } finally {
      if (current === reads) colorsLoading = false
    }
  }

  onMount(() => {
    void refresh()
    const stops = [
      onCoreEvent(CoreEvent.clockodoChanged, () => {
        customerColors = []
        void refresh()
      }),
      onCoreEvent(CoreEvent.timeEntriesChanged, () => void refresh()),
    ]
    return () =>
      void Promise.all(stops).then((unlisteners) => unlisteners.forEach((unlisten) => unlisten()))
  })

  async function run(step: () => Promise<void>) {
    if (busy) return
    busy = true
    error = ''
    try {
      await step()
      await refresh()
    } catch (err) {
      error = failure(err).message
    } finally {
      busy = false
    }
  }

  const connect = (login: string) =>
    run(async () => {
      const connected = await connectClockodo(login.trim(), apiKey)
      customerColors = []
      tracker = connected
      apiKey = ''
    })

  const disconnect = () =>
    run(async () => {
      await disconnectClockodo()
      tracker = null
      customerColors = []
      email = ''
      apiKey = ''
    })

  const colorName = (code: number | null) => timeCustomerColorName(code) ?? 'No color'

  async function chooseCustomerColor(customerId: number, code: number | null) {
    if (busy || colorsLoading || statusError) return
    savingColor = true
    try {
      await run(async () => {
        await setTimeCustomerColor(customerId, code)
      })
    } finally {
      savingColor = false
    }
  }
</script>

<section class="tracker" class:compact aria-labelledby="tracker-title">
  <h2 id="tracker-title">Time tracker</h2>

  {#if tracker}
    <div class="name">Clockodo · {tracker.userName}</div>
    <div class="meta">{tracker.email}</div>
    {#if savingColor || colorsLoading}
      <p class="color-status" role="status">
        <span class="spinner" aria-hidden="true"></span>
        {savingColor ? 'Saving customer color…' : 'Loading customer colors…'}
      </p>
    {/if}
    {#if customerColors.length}
      <fieldset class="customer-colors" disabled={busy || colorsLoading || !!statusError}>
        <legend>Customer colors</legend>
        {#each customerColors as customer (customer.customerId)}
          <div class="customer-color">
            <span
              class="swatch"
              aria-hidden="true"
              style:background={timeCustomerColorHex(customer.colorCode) ?? 'var(--muted)'}
            ></span>
            <span class="customer-name">
              <span>{customer.customer}</span>
              <small>
                Current: {customer.overrideColor !== null
                  ? `tca override · ${colorName(customer.overrideColor)}`
                  : customer.clockodoColor !== null
                    ? `Clockodo · ${colorName(customer.clockodoColor)}`
                    : 'No Clockodo color'}
              </small>
            </span>
            <div class="color-options" role="group" aria-label="Colors for {customer.customer}">
              {#each TIME_CUSTOMER_COLORS as color (color.code)}
                <button
                  type="button"
                  class="color-option"
                  style="--color: {color.hex}"
                  aria-label="{color.name} for {customer.customer}"
                  aria-pressed={customer.overrideColor === color.code}
                  title={color.name}
                  onclick={() => chooseCustomerColor(customer.customerId, color.code)}
                ></button>
              {/each}
              <input
                type="color"
                aria-label="Custom color for {customer.customer}"
                title="Custom color"
                value={timeCustomerColorHex(customer.colorCode) ?? '#808080'}
                onchange={(event) =>
                  chooseCustomerColor(
                    customer.customerId,
                    customTimeCustomerColorCode(event.currentTarget.value),
                  )}
              />
              <button
                type="button"
                class="reset-color"
                aria-label="Use Clockodo's color for {customer.customer}"
                disabled={customer.overrideColor === null}
                onclick={() => chooseCustomerColor(customer.customerId, null)}
              >
                Use Clockodo's color
              </button>
            </div>
          </div>
        {/each}
      </fieldset>
    {:else if !colorsLoading && !statusError}
      <p class="hint">Customer colors appear after the first Time-entry refresh.</p>
    {/if}
    <TimeCustomerBookingPreferences />
    {#if tracker.needsLogin}
      <form
        class="row"
        onsubmit={(e) => {
          e.preventDefault()
          if (tracker) connect(tracker.email)
        }}
      >
        <span class="badge">Needs login</span>
        <fieldset class="row" disabled={busy}>
          <input
            type="password"
            aria-label="New Clockodo API key"
            autocomplete="off"
            bind:value={apiKey}
            required
          />
          <button type="submit">Log in</button>
        </fieldset>
      </form>
    {/if}
    <button class="quiet" onclick={disconnect} disabled={busy}>Disconnect Clockodo</button>
  {:else if loaded}
    <form
      class="setup"
      onsubmit={(e) => {
        e.preventDefault()
        connect(email)
      }}
    >
      <fieldset disabled={busy}>
        <label>
          Clockodo email
          <input bind:value={email} type="email" autocomplete="email" required />
        </label>
        <label>
          API key
          <input bind:value={apiKey} type="password" autocomplete="off" required />
        </label>
        <p class="hint">Find it in Clockodo under Personal data.</p>
        <button type="submit">Connect</button>
      </fieldset>
    </form>
  {/if}

  {#if statusError}<p class="error" role="alert">{statusError}</p>{/if}
  {#if error}<p class="error" role="alert">{error}</p>{/if}
  {#if statusError}
    <button class="quiet" onclick={() => void refresh()}>Try again</button>
  {/if}
</section>

<style>
  .tracker {
    max-width: 36rem;
    margin: 2rem auto;
    padding: 0 1rem;
  }
  .tracker.compact {
    max-width: none;
    margin: 18px 0 0;
    padding: 16px 0 0;
    border-top: 1px solid var(--line);
  }
  .tracker.compact h2 {
    margin: 0 0 10px;
  }
  .meta,
  .hint {
    color: var(--muted);
    font-size: 0.9em;
  }
  .customer-colors {
    display: grid;
    gap: 0.5rem;
    border: 0;
    padding: 0;
    margin: 1rem 0;
  }
  .customer-colors legend {
    margin-bottom: 0.5rem;
    font-weight: 600;
  }
  .color-status {
    display: flex;
    align-items: center;
    gap: 0.5rem;
    color: var(--muted);
    font-size: 0.9em;
  }
  .spinner {
    width: 0.9rem;
    height: 0.9rem;
    flex: none;
    box-sizing: border-box;
    border: 2px solid color-mix(in srgb, var(--accent) 30%, transparent);
    border-top-color: var(--accent);
    border-radius: 50%;
    animation: spin 0.9s linear infinite;
  }
  @keyframes spin {
    to {
      transform: rotate(360deg);
    }
  }
  @media (prefers-reduced-motion: reduce) {
    .spinner {
      animation: none;
    }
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
  .row {
    display: flex;
    flex-wrap: wrap;
    gap: 0.5rem;
    align-items: center;
    border: 0;
    padding: 0;
    margin: 0.5rem 0;
  }
  .setup fieldset {
    display: grid;
    gap: 0.75rem;
    border: 0;
    padding: 0;
  }
  label {
    display: grid;
    gap: 0.25rem;
  }
  .badge {
    color: var(--accent);
    font-weight: 600;
  }
  .quiet {
    margin-top: 0.5rem;
  }
  .error {
    color: var(--danger);
  }
</style>
