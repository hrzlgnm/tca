<!-- Copyright 2026 hrzlgnm -->
<!-- SPDX-License-Identifier: MIT -->

<!-- A time field on the quarter-hour grid (#207): the value opens a menu of
     hours and quarter-hour minutes. A time carried in off the grid keeps
     its minute offered, so opening the form does not rewrite it. -->
<script lang="ts">
  import { t } from '../i18n/i18n.svelte'
  import Popover from './Popover.svelte'

  let {
    label,
    value = $bindable(''),
    onpick,
  }: { label: string; value: string; onpick?: (value: string) => void } = $props()

  const pad = (n: number) => String(n).padStart(2, '0')
  const hours = Array.from({ length: 24 }, (_, hour) => pad(hour))
  const quarters = ['00', '15', '30', '45']
  const hour = $derived(value.slice(0, 2))
  const minute = $derived(value.slice(3, 5))
  /** An off-grid minute already carried in stays offered, so opening the
   * form does not rewrite it. */
  const minutes = $derived(quarters.includes(minute) ? quarters : [...quarters, minute].sort())

  let open = $state(false)
  let trigger = $state<HTMLButtonElement>()

  function pickHour(next: string) {
    value = `${next}:${minute}`
    onpick?.(value)
    open = false
    trigger?.focus()
  }
  function pickMinute(next: string) {
    value = `${hour}:${next}`
    onpick?.(value)
    open = false
    trigger?.focus()
  }
  function onMenuKey(event: KeyboardEvent) {
    // Escape closes the menu, not the whole form around it.
    if (event.key !== 'Escape') return
    event.preventDefault()
    event.stopPropagation()
    open = false
    trigger?.focus()
  }
</script>

<span class="time-field">
  <button
    type="button"
    class="clock"
    bind:this={trigger}
    aria-haspopup="dialog"
    aria-expanded={open}
    onclick={() => (open = !open)}
  >
    <span class="name">{label}</span>
    <span class="value">{hour}:{minute}</span>
    <span class="caret" aria-hidden="true"></span>
  </button>
  {#if open}
    <Popover
      anchor={trigger ?? null}
      label={t().common.timeOf(label)}
      width={188}
      onclose={() => (open = false)}
      onkeydown={onMenuKey}
    >
      <div class="menu">
        <div class="grid" role="group" aria-label={t().common.hours}>
          {#each hours as each (each)}
            <button
              type="button"
              class={{ on: each === hour }}
              aria-pressed={each === hour}
              onclick={() => pickHour(each)}
            >
              {each}
            </button>
          {/each}
        </div>
        <div class="rule" aria-hidden="true"></div>
        <div class="grid" role="group" aria-label={t().common.minutes}>
          {#each minutes as each (each)}
            <button
              type="button"
              class={{ on: each === minute }}
              aria-pressed={each === minute}
              onclick={() => pickMinute(each)}
            >
              {each}
            </button>
          {/each}
        </div>
      </div>
    </Popover>
  {/if}
</span>

<style>
  .time-field {
    display: flex;
    align-items: center;
    width: 100%;
  }
  .clock {
    box-sizing: border-box;
    display: inline-flex;
    align-items: center;
    gap: 6px;
    width: 100%;
    padding: 6px 8px;
    border: 1px solid var(--muted);
    border-radius: 8px;
    background: transparent;
    color: var(--fg);
    font: inherit;
    font-variant-numeric: tabular-nums;
    cursor: pointer;
  }
  .clock:hover {
    background: var(--line);
  }
  .clock[aria-expanded='true'] {
    border-color: var(--accent);
  }
  .caret {
    width: 5px;
    height: 5px;
    border-right: 1.5px solid var(--muted);
    border-bottom: 1.5px solid var(--muted);
    transform: translateY(-2px) rotate(45deg);
  }
  .name {
    color: var(--muted);
    font-size: 12px;
  }
  .menu {
    display: flex;
    flex-direction: column;
    gap: 8px;
  }
  .grid {
    display: grid;
    grid-template-columns: repeat(6, 1fr);
    gap: 2px;
  }
  .grid button {
    padding: 5px 0;
    border: 0;
    border-radius: 7px;
    background: transparent;
    color: var(--muted);
    font: inherit;
    font-size: 12px;
    font-variant-numeric: tabular-nums;
    cursor: pointer;
  }
  .grid button:hover {
    background: var(--line);
    color: var(--fg);
  }
  .grid button.on {
    background: color-mix(in srgb, var(--accent) 18%, transparent);
    color: var(--fg);
    box-shadow: inset 0 0 0 1px color-mix(in srgb, var(--accent) 45%, transparent);
  }
  .rule {
    height: 1px;
    background: var(--line2);
  }
</style>
