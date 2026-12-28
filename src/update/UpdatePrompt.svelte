<!-- Copyright 2026 hrzlgnm -->
<!-- SPDX-License-Identifier: MIT -->

<script lang="ts">
  import { t } from '../i18n/i18n.svelte'
  import { tick } from 'svelte'
  import type { Updates } from './updates.svelte'

  let { updates }: { updates: Updates } = $props()

  const m = $derived(t().update)

  let installButton = $state<HTMLButtonElement>()

  async function install() {
    const focused = document.activeElement === installButton
    await updates.install()
    // Disabling the button dropped its focus: back to it, for the retry,
    // unless the user has moved on.
    await tick()
    if (focused && document.activeElement === document.body) installButton?.focus()
  }

  /** The Week view's window handler takes these keys for its Events: a
   * focused button here keeps them. */
  function keepKeys(event: KeyboardEvent) {
    if (['Enter', ' ', 'Tab'].includes(event.key)) event.stopPropagation()
  }
</script>

<!-- Always mounted, so the live region announces what it shows reliably. -->
<div
  class={{ shown: updates.update || updates.status }}
  role={updates.update ? 'region' : undefined}
  aria-label={updates.update ? m.title : undefined}
>
  <p class="news" aria-live="polite">
    <!-- Keyed: found again while still on offer, it is announced again. -->
    {#key updates.update}{updates.update ? m.available(updates.update.version) : ''}{/key}
    {#if updates.status}<span>{m.check[updates.status]}</span>{/if}
  </p>
  {#if updates.update}
    <button
      class="action primary"
      disabled={updates.installing}
      onclick={install}
      onkeydown={keepKeys}
      bind:this={installButton}
    >
      {updates.installing ? m.installing : m.install}
    </button>
    <!-- Not while installing: it would hide how that ends. -->
    <button
      class="action"
      disabled={updates.installing}
      onclick={updates.later}
      onkeydown={keepKeys}
    >
      {m.later}
    </button>
    {#if updates.error !== null}<p class="error" role="alert">{m.failed(updates.error)}</p>{/if}
  {/if}
</div>

<style>
  .shown {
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
  .news {
    display: flex;
    flex-wrap: wrap;
    gap: 8px;
  }
  .error {
    color: var(--danger);
    overflow-wrap: anywhere;
  }
</style>
