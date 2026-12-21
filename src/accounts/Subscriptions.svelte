<script lang="ts">
  // Subscriptions (#366): public calendars followed by URL. A URL is
  // checked before anything is saved; each row keeps its own failure.
  import { tick } from 'svelte'
  import {
    addSubscription,
    previewSubscription,
    refreshSubscription,
    removeSubscription,
    type CalendarView,
    type SubscriptionPreview,
    SUBSCRIPTION_KIND_LABELS,
  } from '../api'
  import CalendarRow from './CalendarRow.svelte'
  import type { Calendars } from './calendars.svelte'
  import { createPending } from './pending.svelte'

  /** `subscribed` are the subscribed Calendars, drawn as rows of the
   * Calendars feature with this feature's own controls last. `working` is
   * set while a check, subscribe, retry or removal runs. */
  let {
    subscribed,
    calendars,
    refresh,
    working = $bindable(false),
  }: {
    subscribed: CalendarView[]
    calendars: Calendars
    refresh: () => Promise<void>
    working?: boolean
  } = $props()

  const pending = createPending<number>()
  $effect(() => {
    working = pending.working
  })

  let url = $state('')
  let name = $state('')
  let preview = $state<SubscriptionPreview | null>(null)
  let form = $state<HTMLFormElement | null>(null)

  async function formRun(step: () => Promise<void>) {
    await pending.run(step)
    // The disabled fieldset dropped focus, and Check may have become
    // Subscribe: give the keyboard the next step, unless it moved on.
    await tick()
    const active = document.activeElement
    if (active && active !== document.body && !form?.contains(active)) return
    const next = preview
      ? form?.querySelector<HTMLElement>('button[type="submit"]')
      : document.getElementById('subscription-url')
    next?.focus()
  }

  const check = () =>
    formRun(async () => {
      preview = await previewSubscription(url)
    })

  const subscribe = () =>
    formRun(async () => {
      if (!preview) return
      const added = await addSubscription(url, name.trim() || null)
      pending.notice = `Subscribed to ${added.name}.`
      url = name = ''
      preview = null
      await refresh()
    })

  // One run per Subscription: a second Retry or Remove would race it.
  const retry = (calendar: CalendarView) => {
    if (pending.running(calendar.id)) return
    return pending.runFor(calendar.id, async () => {
      await refreshSubscription(calendar.id)
    })
  }

  async function unsubscribe(calendar: CalendarView) {
    if (pending.running(calendar.id)) return
    const ok = window.confirm(
      `Remove ${calendar.name}? Its Events go; booked Time tracking stays in Clockodo.`,
    )
    if (!ok) return
    await pending.runFor(calendar.id, async () => {
      await removeSubscription(calendar.id)
      await refresh()
    })
    // The focused Remove button left with its row: keep the keyboard
    // in the section instead of on the page.
    await tick()
    if (document.activeElement === document.body) {
      document.getElementById('subscription-url')?.focus()
    }
  }
</script>

{#snippet controls(calendar: CalendarView)}
  {@const subscription = calendar.subscription}
  {@const failure = pending.failure(calendar.id)}
  {#if subscription?.lastError}
    <p class="error" role="alert">{subscription.lastError}</p>
  {/if}
  {#if failure}
    <p class="error" role="alert">{failure.message}</p>
  {/if}
  <div class="row">
    <!-- A Disabled Subscription is not refreshed, so Retry would do nothing. -->
    {#if subscription?.lastError && !calendar.disabled}
      <button
        type="button"
        aria-label={`Retry ${calendar.name}`}
        aria-disabled={pending.running(calendar.id)}
        onclick={() => retry(calendar)}
      >
        Retry
      </button>
    {/if}
    <button
      type="button"
      class="quiet"
      aria-label={`Remove ${calendar.name}`}
      aria-disabled={pending.running(calendar.id)}
      onclick={() => unsubscribe(calendar)}
    >
      Remove
    </button>
  </div>
{/snippet}

<section class="subscriptions" aria-labelledby="subscriptions-title">
  <h2 id="subscriptions-title">Subscriptions</h2>
  <p class="meta">
    Public calendars followed by URL, such as holidays or a team feed: read-only, refreshed in the
    background, with no login.
  </p>
  {#if subscribed.length}
    <ul class="calendars">
      {#each subscribed as calendar (calendar.id)}
        <CalendarRow {calendar} {calendars}>{@render controls(calendar)}</CalendarRow>
      {/each}
    </ul>
  {/if}
  <form
    class="setup"
    bind:this={form}
    onsubmit={(e) => {
      e.preventDefault()
      if (preview) subscribe()
      else check()
    }}
  >
    <fieldset disabled={pending.busy}>
      <label>
        Calendar URL
        <input
          id="subscription-url"
          bind:value={url}
          oninput={() => (preview = null)}
          type="text"
          inputmode="url"
          autocomplete="off"
          spellcheck="false"
          placeholder="https://example.org/calendar.ics or webcal://…"
          required
        />
      </label>
      <label>
        Name (optional)
        <input bind:value={name} placeholder="The calendar's own name" />
      </label>
      {#if preview}
        <p class="resolved" role="status">
          Found: {SUBSCRIPTION_KIND_LABELS[preview.kind]}
          <strong>{preview.name}</strong>{preview.events === null
            ? ''
            : `, ${preview.events} ${preview.events === 1 ? 'Event' : 'Events'}`}. It will be
          read-only.
        </p>
        <button type="submit">Subscribe</button>
      {:else}
        <button type="submit">Check</button>
      {/if}
    </fieldset>
    {#if pending.error}
      <p class="error" role="alert">{pending.error.message}</p>
    {/if}
    {#if pending.notice}<p role="status">{pending.notice}</p>{/if}
  </form>
</section>
