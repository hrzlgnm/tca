<!-- Copyright 2026 hrzlgnm -->
<!-- SPDX-License-Identifier: MIT -->

<!-- Settings: Preferences of this installation, Accounts with the Time
     tracker, and Learned contacts, as three tabs. Only the open tab exists,
     so opening one always reads it afresh. -->
<script lang="ts" module>
  export type SettingsTab = 'preferences' | 'accounts' | 'contacts'
</script>

<script lang="ts">
  import { untrack } from 'svelte'
  import Accounts, { type AccountsFocus } from './Accounts.svelte'
  import LearnedContacts from './preferences/LearnedContacts.svelte'
  import Preferences from './preferences/Preferences.svelte'
  import TimeTracker from './time-tracking/TimeTracker.svelte'

  /** `tab` and `focus` say where Settings opens. `working` is set while the
   * open tab still runs something: whoever shows Settings keeps it open. */
  let {
    tab = 'preferences',
    focus = null,
    working = $bindable(false),
  }: { tab?: SettingsTab; focus?: AccountsFocus | null; working?: boolean } = $props()

  const TABS: { id: SettingsTab; label: string }[] = [
    { id: 'preferences', label: 'Preferences' },
    { id: 'accounts', label: 'Accounts' },
    { id: 'contacts', label: 'Learned contacts' },
  ]

  let open = $state(untrack(() => tab))
  let landing = $state(untrack(() => focus))
  let buttons = $state<HTMLButtonElement[]>([])

  let preferencesWorking = $state(false)
  let accountsWorking = $state(false)
  let trackerWorking = $state(false)
  let contactsWorking = $state(false)
  $effect(() => {
    working = preferencesWorking || accountsWorking || trackerWorking || contactsWorking
  })

  function select(id: SettingsTab) {
    // Leaving would hide the answer of what still runs.
    if (working || id === open) return
    // The section asked for on opening is not asked for on coming back.
    landing = null
    open = id
  }

  /** The ARIA tabs pattern: arrows wrap around, Home and End jump. */
  function onkeydown(event: KeyboardEvent) {
    const at = TABS.findIndex((one) => one.id === open)
    const to = {
      ArrowRight: (at + 1) % TABS.length,
      ArrowLeft: (at + TABS.length - 1) % TABS.length,
      Home: 0,
      End: TABS.length - 1,
    }[event.key]
    if (to === undefined) return
    event.preventDefault()
    if (working) return
    select(TABS[to].id)
    buttons[to]?.focus()
  }
</script>

<div class="tabs" role="tablist" aria-label="Settings">
  {#each TABS as { id, label }, at (id)}
    <button
      type="button"
      role="tab"
      id="settings-tab-{id}"
      aria-selected={open === id}
      aria-controls={open === id ? 'settings-panel' : undefined}
      tabindex={open === id ? 0 : -1}
      disabled={working}
      bind:this={buttons[at]}
      onclick={() => select(id)}
      {onkeydown}
    >
      {label}
    </button>
  {/each}
</div>

<div id="settings-panel" role="tabpanel" aria-labelledby="settings-tab-{open}">
  {#if open === 'preferences'}
    <Preferences bind:working={preferencesWorking} />
  {:else if open === 'contacts'}
    <LearnedContacts bind:working={contactsWorking} />
  {:else}
    <Accounts bind:working={accountsWorking} compact={true} focus={landing} />
    <TimeTracker bind:working={trackerWorking} compact={true} />
  {/if}
</div>

<style>
  .tabs {
    display: flex;
    gap: 4px;
    margin-bottom: 16px;
    border-bottom: 1px solid var(--line2);
  }
  /* Both classes outrank the shared `.config button` box. */
  .tabs button[role='tab'] {
    padding: 6px 12px;
    border: 0;
    border-bottom: 2px solid transparent;
    border-radius: 8px 8px 0 0;
    font-size: 13px;
  }
  .tabs button[role='tab']:hover:not(:disabled) {
    background: color-mix(in srgb, var(--accent) 10%, transparent);
  }
  .tabs button[role='tab'][aria-selected='true'] {
    border-bottom-color: var(--accent);
    font-weight: 600;
  }
  .tabs button[role='tab']:focus-visible {
    outline: 2px solid var(--accent);
    outline-offset: -2px;
  }
</style>
