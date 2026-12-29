<!-- Copyright 2026 hrzlgnm -->
<!-- SPDX-License-Identifier: MIT -->

<script lang="ts">
  import { t } from '../i18n/i18n.svelte'
  import { tick } from 'svelte'
  import type { Updates } from './updates.svelte'

  let { updates }: { updates: Updates } = $props()

  const m = $derived(t().update)

  /** Why a restart failed: `validation` says there is nothing to restart into. */
  const restartReason = $derived(
    updates.restartError?.kind === 'validation' ? m.noNewVersion : updates.restartError?.message,
  )

  /** The one offer shown: only an install that leaves updates to pacman
   * ever has a restart to offer. */
  const offer = $derived.by(() => {
    if (updates.update)
      return {
        news: m.available(updates.update.version),
        action: updates.installing ? m.installing : m.install,
        busy: updates.installing,
        accept: updates.install,
        later: updates.later,
        error: updates.error === null ? null : m.failed(updates.error),
      }
    if (updates.restartOffered)
      return {
        news: m.replaced,
        action: updates.restarting ? m.restarting : m.restart,
        busy: updates.restarting,
        accept: updates.restart,
        later: updates.restartLater,
        error: restartReason === undefined ? null : m.restartFailed(restartReason),
      }
    return null
  })

  let acceptButton = $state<HTMLButtonElement>()

  async function accept() {
    const focused = document.activeElement === acceptButton
    await offer?.accept()
    // Disabling the button dropped its focus: back to it, for the retry,
    // unless the user has moved on.
    await tick()
    if (focused && document.activeElement === document.body) acceptButton?.focus()
  }

  /** The Week view's window handler takes these keys for its Events: a
   * focused button here keeps them. */
  function keepKeys(event: KeyboardEvent) {
    if (['Enter', ' ', 'Tab'].includes(event.key)) event.stopPropagation()
  }
</script>

<!-- Always mounted, so the live region announces what it shows reliably. -->
<div
  class={{ shown: offer || updates.status }}
  role={offer ? 'region' : undefined}
  aria-label={offer ? m.title : undefined}
>
  <p class="news" aria-live="polite">
    <!-- Keyed: found again while still on offer, it is announced again. -->
    {#key updates.update}{offer?.news ?? ''}{/key}
    {#if updates.status}<span>{m.check[updates.status]}</span>{/if}
  </p>
  {#if offer}
    <button
      class="action primary"
      disabled={offer.busy}
      onclick={accept}
      onkeydown={keepKeys}
      bind:this={acceptButton}
    >
      {offer.action}
    </button>
    <!-- Not while busy: it would hide how that ends. -->
    <button class="action" disabled={offer.busy} onclick={offer.later} onkeydown={keepKeys}>
      {m.later}
    </button>
    {#if offer.error !== null}<p class="error" role="alert">{offer.error}</p>{/if}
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
