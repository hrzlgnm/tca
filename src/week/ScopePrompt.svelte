<!-- Copyright 2026 hrzlgnm -->
<!-- SPDX-License-Identifier: MIT -->

<!-- Which Occurrences of a Series a change reaches (decisions #8, #12):
     "This one" first and chosen; 1, 2 or 3 picks, arrows and Enter too,
     Escape takes the change back. A scope the core can't apply yet shows
     disabled, and the first one it can is chosen. -->
<script lang="ts" module>
  import type { Scope } from '../contract'

  export const SCOPES: { scope: Scope; label: string }[] = [
    { scope: 'thisOne', label: 'This one' },
    { scope: 'thisAndFollowing', label: 'This and following' },
    { scope: 'all', label: 'All' },
  ]

  /** Every scope the core applies (decision #8). */
  export const AVAILABLE: Scope[] = ['thisOne', 'thisAndFollowing', 'all']
</script>

<script lang="ts">
  import { untrack } from 'svelte'
  let {
    title,
    available = AVAILABLE,
    onpick,
    oncancel,
  }: {
    title: string
    available?: Scope[]
    onpick: (scope: Scope) => void
    oncancel: () => void
  } = $props()

  // Only the offered scopes render, numbered as offered: on a Series'
  // first Occurrence there is no "this and following" to number past.
  const shown = SCOPES.filter(({ scope }) => available.includes(scope))
  let chosen = $state(untrack(() => 0))
  function next(i: number, by: 1 | -1) {
    return (i + by + shown.length) % shown.length
  }
  function pick(i: number) {
    if (shown[i]) onpick(shown[i].scope)
  }

  function onkeydown(event: KeyboardEvent) {
    // Keys pressed here are the prompt's, never the week view's.
    event.stopPropagation()
    const digit = /^[1-9]$/.test(event.key) ? +event.key - 1 : -1
    if (event.key === 'Escape') oncancel()
    else if (event.key === 'ArrowDown') chosen = next(chosen, 1)
    else if (event.key === 'ArrowUp') chosen = next(chosen, -1)
    else if (event.key === 'Enter') pick(chosen)
    else if (shown[digit]) pick(digit)
    else if (event.key !== 'Tab') return
    event.preventDefault()
  }

  const focus = (element: HTMLElement) => element.focus()
</script>

<div
  class="scope"
  role="listbox"
  aria-label={title}
  tabindex="-1"
  aria-activedescendant="scope-{chosen}"
  {onkeydown}
  {@attach focus}
>
  <div class="title">{title}</div>
  {#each shown as { scope, label }, i (scope)}
    <div
      id="scope-{i}"
      role="option"
      tabindex="-1"
      aria-selected={i === chosen}
      class={{ chosen: i === chosen }}
      onmouseenter={() => (chosen = i)}
      onclick={() => pick(i)}
      onkeydown={() => {}}
    >
      <span>{label}</span><kbd>{i + 1}</kbd>
    </div>
  {/each}
  <div class="keys"><kbd>Enter</kbd> apply · <kbd>Esc</kbd> take back</div>
</div>

<style>
  .scope {
    outline: none;
  }
  .title {
    padding: 2px 8px 6px;
    font-size: 11.5px;
    color: var(--muted);
  }
  [role='option'] {
    display: flex;
    justify-content: space-between;
    align-items: center;
    padding: 7px 8px;
    border-radius: 8px;
    font-size: 13px;
    cursor: pointer;
  }
  .chosen {
    background: color-mix(in srgb, var(--accent) 14%, transparent);
  }
  .keys {
    margin-top: 4px;
    padding: 8px 8px 2px;
    border-top: 1px solid var(--line2);
    font-size: 11px;
    color: var(--muted);
  }
  kbd {
    font: 500 10.5px var(--font);
    padding: 1px 5px;
    border: 1px solid var(--line2);
    border-radius: 5px;
    color: var(--muted);
  }
</style>
