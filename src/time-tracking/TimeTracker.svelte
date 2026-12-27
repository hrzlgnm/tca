<!-- Copyright 2026 hrzlgnm -->
<!-- SPDX-License-Identifier: MIT -->

<!-- The Clockodo Time tracker (decision #26): connected with the login email
     and a personal API key, which goes to the core once and is never shown
     again. A refused key puts it in "needs login" until the key is entered
     again. -->
<script lang="ts">
  import { t } from '../i18n/i18n.svelte'
  import { onMount } from 'svelte'
  import {
    commands,
    events,
    messageOf,
    onCoreEvent,
    type TimeTrackerStatus,
    type TimeCustomerColorView,
  } from '../contract'
  import TimeCustomerSettings from './TimeCustomerSettings.svelte'

  const m = $derived(t().tracking)

  let tracker = $state<TimeTrackerStatus | null>(null)
  let customerColors = $state<TimeCustomerColorView[]>([])
  let loaded = $state(false)
  let email = $state('')
  let apiKey = $state('')
  let busy = $state(false)
  let colorsLoading = $state(false)
  let savingColor = $state(false)
  let savingPreference = $state(false)
  /** Connecting, disconnecting or saving: the sheet holding this stays open. */
  let { working = $bindable(false), compact = false }: { working?: boolean; compact?: boolean } =
    $props()
  $effect(() => {
    working = busy || savingPreference
  })
  /** A failed connect or disconnect. */
  let error = $state<(() => string) | null>(null)
  /** A failed status lookup, gone with the next that succeeds. */
  let statusError = $state<(() => string) | null>(null)

  // Status reads can finish out of order; only the newest may show.
  let reads = 0
  async function refresh() {
    const current = ++reads
    if (tracker) colorsLoading = true
    try {
      const status = await commands.getClockodoStatus()
      if (current !== reads) return
      if (tracker?.email !== status?.email) customerColors = []
      tracker = status
      loaded = true
      colorsLoading = status !== null
      const colors = status ? await commands.getTimeCustomerColors() : []
      if (current !== reads) return
      statusError = null
      customerColors = colors
    } catch (err) {
      if (current === reads) statusError = messageOf(err)
    } finally {
      if (current === reads) colorsLoading = false
    }
  }

  onMount(() => {
    void refresh()
    const stops = [
      onCoreEvent(events.clockodoChanged, () => {
        customerColors = []
        void refresh()
      }),
      onCoreEvent(events.timeEntriesChanged, () => void refresh()),
    ]
    return () =>
      void Promise.all(stops).then((unlisteners) => unlisteners.forEach((unlisten) => unlisten()))
  })

  async function run(step: () => Promise<void>) {
    if (busy) return
    busy = true
    error = null
    try {
      await step()
      await refresh()
    } catch (err) {
      error = messageOf(err)
    } finally {
      busy = false
    }
  }

  const connect = (login: string) =>
    run(async () => {
      const connected = await commands.connectClockodo(login.trim(), apiKey)
      customerColors = []
      tracker = connected
      apiKey = ''
    })

  const disconnect = () =>
    run(async () => {
      await commands.disconnectClockodo()
      tracker = null
      customerColors = []
      email = ''
      apiKey = ''
    })

  async function chooseCustomerColor(customerId: number, code: number | null) {
    if (busy || colorsLoading || statusError) return
    savingColor = true
    try {
      await run(async () => {
        await commands.setTimeCustomerColor(customerId, code)
      })
    } finally {
      savingColor = false
    }
  }
</script>

<section class={['tracker', { compact }]} aria-labelledby="tracker-title">
  <h2 id="tracker-title">{m.title}</h2>

  {#if tracker}
    <div class="name">Clockodo · {tracker.userName}</div>
    <div class="meta">{tracker.email}</div>
    <TimeCustomerSettings
      {customerColors}
      {colorsLoading}
      {savingColor}
      colorBusy={busy}
      colorStatusError={statusError?.() ?? ''}
      onChooseCustomerColor={chooseCustomerColor}
      bind:saving={savingPreference}
    />
    {#if tracker.needsLogin}
      <form
        class="row"
        onsubmit={(e) => {
          e.preventDefault()
          if (tracker) connect(tracker.email)
        }}
      >
        <span class="badge">{t().common.needsLogin}</span>
        <fieldset class="row" disabled={busy}>
          <input
            type="password"
            aria-label={m.apiKeyNew}
            autocomplete="off"
            bind:value={apiKey}
            required
          />
          <button type="submit">{t().common.logIn}</button>
        </fieldset>
      </form>
    {/if}
    <button class="quiet" onclick={disconnect} disabled={busy}>{m.disconnect}</button>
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
          {m.email}
          <input bind:value={email} type="email" autocomplete="email" required />
        </label>
        <label>
          {m.apiKey}
          <input bind:value={apiKey} type="password" autocomplete="off" required />
        </label>
        <p class="hint">{m.apiKeyHint}</p>
        <button type="submit">{m.connect}</button>
      </fieldset>
    </form>
  {/if}

  {#if statusError}<p class="error" role="alert">{statusError()}</p>{/if}
  {#if error}<p class="error" role="alert">{error()}</p>{/if}
  {#if statusError}
    <button class="quiet" onclick={() => void refresh()}>{m.tryAgain}</button>
  {/if}
</section>

<style>
  .tracker {
    max-width: 48rem;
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
