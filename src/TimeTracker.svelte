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
  import { TIME_CUSTOMER_COLORS, timeCustomerColorHex } from './week/layout'

  let tracker = $state<TimeTrackerStatus | null>(null)
  let customerColors = $state<TimeCustomerColorView[]>([])
  let loaded = $state(false)
  let email = $state('')
  let apiKey = $state('')
  let busy = $state(false)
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
    try {
      const status = await getClockodoStatus()
      if (current !== reads) return
      tracker = status
      loaded = true
      const colors = status ? await getTimeCustomerColors() : []
      if (current !== reads) return
      statusError = ''
      customerColors = colors
    } catch (err) {
      if (current === reads) statusError = failure(err).message
    }
  }

  onMount(() => {
    void refresh()
    const stops = [
      onCoreEvent(CoreEvent.clockodoChanged, () => void refresh()),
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
      tracker = await connectClockodo(login.trim(), apiKey)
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

  const colorName = (code: number | null) =>
    TIME_CUSTOMER_COLORS.find((color) => color.code === code)?.name ?? 'No color'

  const chooseCustomerColor = (customerId: number, value: string) =>
    run(async () => {
      await setTimeCustomerColor(customerId, value === 'clockodo' ? null : Number(value))
    })
</script>

<section class="tracker" class:compact aria-labelledby="tracker-title">
  <h2 id="tracker-title">Time tracker</h2>

  {#if tracker}
    <div class="name">Clockodo · {tracker.userName}</div>
    <div class="meta">{tracker.email}</div>
    {#if customerColors.length}
      <fieldset class="customer-colors" disabled={busy}>
        <legend>Customer colors</legend>
        {#each customerColors as customer (customer.customerId)}
          <label class="customer-color">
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
            <select
              aria-label="Color for {customer.customer}"
              value={customer.overrideColor ?? 'clockodo'}
              onchange={(event) =>
                chooseCustomerColor(customer.customerId, event.currentTarget.value)}
            >
              <option value="clockodo">Use Clockodo's color</option>
              {#each TIME_CUSTOMER_COLORS as color (color.code)}
                <option value={color.code}>Override · {color.name}</option>
              {/each}
            </select>
          </label>
        {/each}
      </fieldset>
    {:else}
      <p class="hint">Customer colors appear after the first Time-entry refresh.</p>
    {/if}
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
  {#if statusError && !loaded}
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
  .customer-color {
    display: grid;
    grid-template-columns: 0.8rem minmax(0, 1fr) auto;
    gap: 0.6rem;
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
