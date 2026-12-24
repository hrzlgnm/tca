<!-- Copyright 2026 hrzlgnm -->
<!-- SPDX-License-Identifier: MIT -->

<!-- A choice as an in-app listbox (issue #222): a select-only combobox
     following the WAI-ARIA APG pattern. The trigger keeps focus; the open
     list is followed through aria-activedescendant, and is drawn with the
     same tokens and active-row treatment as the command palette and the
     scope prompt. -->
<script lang="ts" module>
  let count = 0
</script>

<script lang="ts" generics="T extends string | number">
  import { tick } from 'svelte'
  import { cubicOut } from 'svelte/easing'
  import { fly } from 'svelte/transition'
  import type { Choice } from './choice'
  import { motion } from './motion'

  let {
    choices,
    value = $bindable(),
    label,
    disabled = false,
    onchange,
  }: {
    /** The choices to offer, in order. */
    choices: Choice<T>[]
    /** The chosen value. */
    value: T
    /** The accessible name of the picker. */
    label: string
    /** Whether the picker is unavailable: it keeps showing its value but
     * cannot be opened, like a disabled select. */
    disabled?: boolean
    /** Called with the new value after the user changes it, like a
     * select's change event. */
    onchange?: (value: T) => void
  } = $props()

  const uid = ++count
  const listId = `picker-${uid}-listbox`
  const optionId = (index: number) => `picker-${uid}-option-${index}`

  let open = $state(false)
  let active = $state(0)
  let trigger = $state<HTMLButtonElement>()
  let typed = ''
  let typedAt = 0
  const chosenIndex = $derived(choices.findIndex((choice) => choice.value === value))
  const chosen = $derived(chosenIndex >= 0 ? choices[chosenIndex] : undefined)
  // A choice can leave the list while it is open (a Calendar turned
  // read-only): the active row must stay on one that is still there.
  $effect(() => {
    if (active >= choices.length) setActive(choices.length - 1)
  })
  // A picker that becomes unavailable while its list is open (its host
  // started loading or saving) closes it, so no stale option can be picked.
  $effect(() => {
    if (disabled) hide()
  })

  // The list is fixed to the window, so the popover's own scrolling
  // cannot clip it; it flips above the field when there is no room below.
  let place = $state({
    left: 0,
    minWidth: 0,
    maxWidth: 0,
    top: 0,
    bottom: 0,
    maxHeight: 240,
    below: true,
  })

  // The list is as wide as its widest choice, at least its field and at
  // most the window; CSS sizes it, and it shifts left where that width
  // would leave the window.
  const SIDE_MARGIN = 8
  let menu = $state<HTMLUListElement>()
  let menuWidth = $state(0)
  const left = $derived(
    Math.max(SIDE_MARGIN, Math.min(place.left, place.maxWidth + SIDE_MARGIN - menuWidth)),
  )
  $effect(() => {
    void [choices, place]
    if (menu) menuWidth = menu.offsetWidth
  })

  function measure() {
    if (!trigger) return
    const box = trigger.getBoundingClientRect()
    const gap = 4
    const margin = 12
    const maxWidth = innerWidth - 2 * SIDE_MARGIN
    const roomBelow = innerHeight - box.bottom - gap - margin
    const roomAbove = box.top - gap - margin
    const below = !(roomBelow < 160 && roomAbove > roomBelow)
    // Never taller than the room it has, so no row is cut off by the window.
    const maxHeight = Math.max(0, Math.min(240, below ? roomBelow : roomAbove))
    place = {
      left: box.left,
      minWidth: Math.min(box.width, maxWidth),
      maxWidth,
      top: box.bottom + gap,
      bottom: innerHeight - box.top + gap,
      maxHeight,
      below,
    }
  }

  function show() {
    if (disabled) return
    open = true
    setActive(Math.max(chosenIndex, 0), false)
    measure()
    watchLayout()
    // The options render on the next update: scroll to the active one then.
    void tick().then(scrollActive)
  }

  function hide() {
    open = false
    typed = ''
    layout?.disconnect()
    layout = undefined
  }

  /** Sets the value the user chose, telling the host when it changed. */
  function choose(next: T) {
    if (next === value) return
    value = next
    onchange?.(next)
  }

  function pick(index: number) {
    if (disabled) {
      hide()
      return
    }
    const choice = choices[index]
    if (!choice) return
    choose(choice.value)
    hide()
  }

  function step(by: 1 | -1) {
    if (choices.length === 0) return
    const from = chosenIndex >= 0 ? chosenIndex : 0
    const next = (from + by + choices.length) % choices.length
    choose(choices[next].value)
  }

  function scrollActive() {
    if (!open) return
    document.getElementById(optionId(active))?.scrollIntoView?.({ block: 'nearest' })
  }

  /** Moves the highlight, keeping the row in view (unless the list is
   * still rendering, as when it just opened). */
  function setActive(index: number, scroll = true) {
    if (choices.length === 0) {
      active = 0
      return
    }
    active = Math.max(0, Math.min(index, choices.length - 1))
    if (scroll) scrollActive()
  }

  function move(by: 1 | -1) {
    if (choices.length === 0) return
    setActive((active + by + choices.length) % choices.length)
  }

  /** Typeahead over the labels, from the current one and wrapping. */
  function jump(key: string) {
    const now = Date.now()
    typed = now - typedAt > 600 ? key : typed + key
    typedAt = now
    const from = (open ? active : Math.max(chosenIndex, 0)) + 1
    const ordered = [...choices.slice(from), ...choices.slice(0, from)]
    const matches = (needle: string) =>
      ordered.find((choice) => choice.label.toLowerCase().startsWith(needle))
    const found =
      matches(typed.toLowerCase()) ?? (typed.length > 1 ? matches(key.toLowerCase()) : undefined)
    if (!found) return
    if (open) setActive(choices.findIndex((choice) => choice.value === found.value))
    else choose(found.value)
  }

  function onkeydown(event: KeyboardEvent) {
    if (disabled) return
    const { key, altKey } = event
    const typeahead = key.length === 1 && key !== ' '
    if (open) {
      // The open list owns these keys: Escape closes it, not the popover.
      if (key === 'Escape') {
        hide()
        event.preventDefault()
        event.stopPropagation()
      } else if (key === 'Tab') {
        hide()
      } else if (key === 'ArrowDown') {
        move(1)
        event.preventDefault()
        event.stopPropagation()
      } else if (key === 'ArrowUp') {
        move(-1)
        event.preventDefault()
        event.stopPropagation()
      } else if (key === 'Home') {
        setActive(0)
        event.preventDefault()
        event.stopPropagation()
      } else if (key === 'End') {
        setActive(choices.length - 1)
        event.preventDefault()
        event.stopPropagation()
      } else if (key === 'Enter' || key === ' ') {
        pick(active)
        event.preventDefault()
        event.stopPropagation()
      } else if (typeahead) {
        jump(key)
        event.preventDefault()
        event.stopPropagation()
      }
      return
    }
    if (key === 'Enter' || key === ' ') {
      show()
      // The trigger is a button: keep its own click from firing too.
      event.preventDefault()
    } else if (key === 'ArrowDown' && altKey) {
      show()
      event.preventDefault()
    } else if (key === 'ArrowDown') {
      step(1)
      event.preventDefault()
    } else if (key === 'ArrowUp') {
      step(-1)
      event.preventDefault()
    } else if (typeahead) {
      jump(key)
      event.preventDefault()
    }
  }

  function outside(event: PointerEvent) {
    if (!open) return
    if (trigger && !trigger.parentElement?.contains(event.target as Node)) hide()
  }

  // The popover follows its anchor on a scroll in the same event, and the
  // DOM moves a moment later: measure after that update, not during it.
  let frame = 0
  function follow() {
    if (!open) return
    cancelAnimationFrame(frame)
    frame = requestAnimationFrame(measure)
  }

  // Late Event details can grow the popover above the field, moving it
  // without a scroll or a window resize: watch the container it scrolls in.
  let layout: ResizeObserver | undefined
  function scrollContainer(element: HTMLElement | undefined) {
    for (let node = element?.parentElement; node; node = node.parentElement) {
      if (/(auto|scroll)/.test(getComputedStyle(node).overflowY)) return node
    }
    return null
  }
  function watchLayout() {
    layout?.disconnect()
    layout = undefined
    if (typeof ResizeObserver === 'undefined') return
    const container = scrollContainer(trigger)
    if (!container) return
    layout = new ResizeObserver(follow)
    layout.observe(container)
    // A popover capped at its max height keeps its size while its content
    // grows: watch everything between the field and the container too.
    for (let node = trigger?.parentElement; node && node !== container; node = node.parentElement) {
      layout.observe(node)
    }
  }

  $effect(() => () => {
    cancelAnimationFrame(frame)
    layout?.disconnect()
  })
</script>

<svelte:window onpointerdown={outside} onresize={follow} onscrollcapture={follow} />

<div class="picker">
  <button
    bind:this={trigger}
    type="button"
    class="field"
    role="combobox"
    aria-label={label}
    aria-haspopup="listbox"
    aria-expanded={open}
    aria-disabled={disabled || undefined}
    aria-controls={open ? listId : undefined}
    aria-activedescendant={open && choices[active] ? optionId(active) : undefined}
    {disabled}
    onclick={() => {
      if (disabled) return
      open ? hide() : show()
    }}
    {onkeydown}
  >
    {#if chosen?.color !== undefined}
      <span class="dot" style="--c:{chosen.color}" aria-hidden="true"></span>
    {/if}
    <span class="name">{chosen?.label ?? ''}</span>
    <span class="chevron" aria-hidden="true">▾</span>
  </button>
  {#if open}
    <ul
      id={listId}
      class="menu"
      role="listbox"
      aria-label={label}
      bind:this={menu}
      style="left:{left}px; min-width:{place.minWidth}px; max-width:{place.maxWidth}px; max-height:{place.maxHeight}px; {place.below
        ? `top:${place.top}px`
        : `bottom:${place.bottom}px`}"
      transition:fly={{ y: place.below ? -4 : 4, duration: motion(120), easing: cubicOut }}
      onmousedown={(event) => event.preventDefault()}
    >
      {#each choices as choice, index (choice.value)}
        <li
          id={optionId(index)}
          role="option"
          aria-selected={choice.value === value}
          class={{ active: index === active }}
          onmouseenter={() => (active = index)}
          onclick={() => pick(index)}
          onkeydown={() => {}}
        >
          {#if choice.color !== undefined}
            <span class="dot" style="--c:{choice.color}" aria-hidden="true"></span>
          {/if}
          <span class="name">{choice.label}</span>
        </li>
      {/each}
    </ul>
  {/if}
</div>

<style>
  .picker {
    display: block;
    min-width: 0;
  }
  .field {
    box-sizing: border-box;
    display: flex;
    align-items: center;
    gap: 8px;
    width: 100%;
    padding: 6px 8px;
    border: 1px solid var(--muted);
    border-radius: 8px;
    background: transparent;
    color: var(--fg);
    font: inherit;
    font-size: 13px;
    text-align: left;
    cursor: pointer;
  }
  .field:hover {
    border-color: color-mix(in srgb, var(--accent) 40%, var(--muted));
  }
  .field:disabled {
    opacity: 0.75;
    cursor: not-allowed;
  }
  .field:focus-visible {
    outline: 2px solid var(--accent);
    outline-offset: 1px;
  }
  .dot {
    flex: none;
    width: 10px;
    height: 10px;
    border-radius: 50%;
    background: var(--c, var(--muted));
  }
  .name {
    flex: 1;
    min-width: 0;
    overflow: hidden;
    white-space: nowrap;
    text-overflow: ellipsis;
  }
  .chevron {
    flex: none;
    color: var(--muted);
    font-size: 10px;
  }
  .menu {
    position: fixed;
    width: max-content;
    box-sizing: border-box;
    z-index: 95;
    margin: 0;
    padding: 4px;
    overflow-y: auto;
    list-style: none;
    background: var(--surface);
    border: 1px solid var(--muted);
    border-radius: 10px;
    box-shadow: 0 18px 50px rgb(0 0 0 / 0.3);
  }
  [role='option'] {
    display: flex;
    align-items: center;
    gap: 8px;
    padding: 7px 8px;
    border-radius: 7px;
    font-size: 13px;
    cursor: pointer;
  }
  [role='option'].active {
    background: color-mix(in srgb, var(--accent) 14%, transparent);
  }
  [role='option'][aria-selected='true'] .name {
    font-weight: 500;
  }
</style>
