<!-- Copyright 2026 hrzlgnm -->
<!-- SPDX-License-Identifier: MIT -->

<!-- Which Occurrences of a Series a change reaches (decisions #8, #12):
     "This one" first and chosen; 1, 2 or 3 picks, arrows and Enter too,
     Escape takes the change back. A scope the core can't apply yet shows
     disabled, and the first one it can is chosen. -->
<script lang="ts" module>
  import type { Scope } from '../api'

  export const SCOPES: { scope: Scope; label: string }[] = [
    { scope: 'thisOne', label: 'This one' },
    { scope: 'thisAndFollowing', label: 'This and following' },
    { scope: 'all', label: 'All' },
  ]

  /** The scopes the core applies: only a whole Event until Series
   * editing (#37) lands. */
  export const AVAILABLE: Scope[] = ['all']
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

  const usable = (i: number) => available.includes(SCOPES[i].scope)
  let chosen = $state(
    untrack(() =>
      Math.max(
        0,
        SCOPES.findIndex(({ scope }) => available.includes(scope)),
      ),
    ),
  )
  /** The next usable option from `i`, `by` steps at a time. */
  function next(i: number, by: 1 | -1) {
    for (let step = 1; step <= SCOPES.length; step++) {
      const at = (i + by * step + SCOPES.length * step) % SCOPES.length
      if (usable(at)) return at
    }
    return i
  }
  function pick(i: number) {
    if (usable(i)) onpick(SCOPES[i].scope)
  }

  function onkeydown(event: KeyboardEvent) {
    // Keys pressed here are the prompt's, never the week view's.
    event.stopPropagation()
    const digit = /^[1-9]$/.test(event.key) ? +event.key - 1 : -1
    if (event.key === 'Escape') oncancel()
    else if (event.key === 'ArrowDown') chosen = next(chosen, 1)
    else if (event.key === 'ArrowUp') chosen = next(chosen, -1)
    else if (event.key === 'Enter') pick(chosen)
    else if (SCOPES[digit]) pick(digit)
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
  {#each SCOPES as { scope, label }, i (scope)}
    <div
      id="scope-{i}"
      role="option"
      tabindex="-1"
      aria-selected={i === chosen}
      aria-disabled={!usable(i)}
      class:chosen={i === chosen}
      onmouseenter={() => usable(i) && (chosen = i)}
      onclick={() => pick(i)}
      onkeydown={() => {}}
    >
      <span>
        {label}{#if !usable(i)}<small> · with Series editing</small>{/if}
      </span><kbd>{i + 1}</kbd>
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
  [aria-disabled='true'] {
    opacity: 0.45;
    cursor: default;
  }
  small {
    font-size: 11px;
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
