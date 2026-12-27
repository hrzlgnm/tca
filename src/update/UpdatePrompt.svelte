<!-- Copyright 2026 hrzlgnm -->
<!-- SPDX-License-Identifier: MIT -->

<script lang="ts">
  import { t } from '../i18n/i18n.svelte'
  import { onMount, tick } from 'svelte'
  import { findUpdate, installUpdate, type Update } from './updater'

  const m = $derived(t().update)

  // Raw: a proxy would hide the plugin's private fields from its methods.
  let update = $state.raw<Update | null>(null)
  let installing = $state(false)
  /** Why installing failed, as it was reported. */
  let error = $state<string | null>(null)
  let installButton = $state<HTMLButtonElement>()

  // One look per launch; "Later" lasts until the next one.
  onMount(async () => {
    update = await findUpdate()
  })

  async function install() {
    if (!update || installing) return
    const focused = document.activeElement === installButton
    installing = true
    error = null
    try {
      // Still installing once this resolves: tca is about to restart.
      await installUpdate(update)
    } catch (err) {
      error = err instanceof Error ? err.message : String(err)
      installing = false
      // Disabling the button dropped its focus: back to it, for the retry,
      // unless the user has moved on.
      await tick()
      if (focused && document.activeElement === document.body) installButton?.focus()
    }
  }

  /** The Week view's window handler takes these keys for its Events: a
   * focused button here keeps them. */
  function keepKeys(event: KeyboardEvent) {
    if (['Enter', ' ', 'Tab'].includes(event.key)) event.stopPropagation()
  }
</script>

<!-- Always mounted, so the live region announces the offer reliably. -->
<div
  class={{ offered: update }}
  role={update ? 'region' : undefined}
  aria-label={update ? m.title : undefined}
>
  <p aria-live="polite">{update ? m.available(update.version) : ''}</p>
  {#if update}
    <button
      class="action primary"
      disabled={installing}
      onclick={install}
      onkeydown={keepKeys}
      bind:this={installButton}
    >
      {installing ? m.installing : m.install}
    </button>
    <!-- Not while installing: it would hide how that ends. -->
    <button
      class="action"
      disabled={installing}
      onclick={() => (update = null)}
      onkeydown={keepKeys}
    >
      {m.later}
    </button>
    {#if error !== null}<p class="error" role="alert">{m.failed(error)}</p>{/if}
  {/if}
</div>

<style>
  .offered {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: 8px;
    padding: 8px 16px;
    border-bottom: 1px solid var(--line2);
    background: var(--surface);
  }
  p {
    margin: 0;
  }
  .error {
    color: var(--danger);
    overflow-wrap: anywhere;
  }
</style>
