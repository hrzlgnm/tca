<!-- Copyright 2026 hrzlgnm -->
<!-- SPDX-License-Identifier: MIT -->

<script lang="ts">
  import { onMount } from 'svelte'
  import { findUpdate, installUpdate, type Update } from './updater'

  // Raw: a proxy would hide the plugin's private fields from its methods.
  let update = $state.raw<Update | null>(null)
  let installing = $state(false)
  let error = $state('')

  // One look per launch; "Later" lasts until the next one.
  onMount(async () => {
    update = await findUpdate()
  })

  async function install() {
    if (!update || installing) return
    installing = true
    error = ''
    try {
      await installUpdate(update)
    } catch (err) {
      error = `The update failed: ${err instanceof Error ? err.message : String(err)}`
    } finally {
      installing = false
    }
  }

  /** The Week view's window handler takes these keys for its Events: a
   * focused button here keeps them. */
  function keepKeys(event: KeyboardEvent) {
    if (['Enter', ' ', 'Tab'].includes(event.key)) event.stopPropagation()
  }
</script>

{#if update}
  <section aria-label="Update">
    <p role="status">tca {update.version} is available.</p>
    <button class="primary" disabled={installing} onclick={install} onkeydown={keepKeys}>
      {installing ? 'Installing update…' : 'Install update'}
    </button>
    <!-- Not while installing: it would hide how that ends. -->
    <button disabled={installing} onclick={() => (update = null)} onkeydown={keepKeys}>
      Later
    </button>
    {#if error}<p class="error" role="alert">{error}</p>{/if}
  </section>
{/if}

<style>
  section {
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
  button {
    box-sizing: border-box;
    min-height: 32px;
    padding: 6px 12px;
    border: 1px solid var(--muted);
    border-radius: 8px;
    background: transparent;
    color: var(--fg);
    font: inherit;
    font-size: 12.5px;
    cursor: pointer;
  }
  button:hover {
    border-color: color-mix(in srgb, var(--accent) 40%, var(--muted));
  }
  button:focus-visible {
    outline: 2px solid var(--accent);
    outline-offset: 1px;
  }
  button:disabled {
    /* The palette's softened foreground: 0.55 blends below AA (ADR 0014). */
    opacity: 0.75;
    cursor: not-allowed;
  }
  .primary {
    border-color: var(--accent);
    background: color-mix(in srgb, var(--accent) 14%, transparent);
  }
</style>
