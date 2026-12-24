<!-- Copyright 2026 hrzlgnm -->
<!-- SPDX-License-Identifier: MIT -->

<!-- A popover anchored beside an element (decision #12): on its right,
     flipping to its left near the window's edge. A press outside both
     closes it. -->
<script lang="ts">
  import type { Snippet } from 'svelte'
  import { cubicOut } from 'svelte/easing'
  import { scale } from 'svelte/transition'
  import { motion } from './motion'

  let {
    anchor,
    label,
    width = 320,
    minWidth = 0,
    onclose,
    closeOnOutsidePointer = true,
    modal = false,
    initialFocus = false,
    onkeydown,
    className = '',
    children,
  }: {
    anchor: Element | null
    label: string
    // A number is a pixel width; a percentage string is that share of the
    // window's inner width, resolved on every placement pass.
    width?: number | `${number}%`
    // In pixels: a small share still wears this much, if the window has it.
    minWidth?: number
    onclose: (cause?: 'outside') => void
    closeOnOutsidePointer?: boolean
    modal?: boolean
    initialFocus?: boolean
    onkeydown?: (event: KeyboardEvent) => void
    className?: string
    children: Snippet
  } = $props()

  const GAP = 10
  // Bumped on any scroll (the grid's own too) or resize, so the popover
  // follows its anchor.
  let moved = $state(0)
  const follow = () => moved++
  const place = $derived.by(() => {
    void moved
    // Its own height, capped to the window by CSS, keeps it on screen.
    const height = root?.offsetHeight ?? 0
    // Never wider than the window, and never past its right edge.
    const requested = typeof width === 'string' ? (parseFloat(width) / 100) * innerWidth : width
    const wide = Math.min(Math.max(requested, minWidth), innerWidth - 24)
    const box = anchor?.getBoundingClientRect()
    if (!box) return { left: 12, top: 12, wide, origin: 'left top' }
    const right = box.right + GAP + wide < innerWidth
    return {
      wide,
      left: Math.min(
        innerWidth - wide - 12,
        right ? box.right + GAP : Math.max(12, box.left - GAP - wide),
      ),
      top: Math.max(12, Math.min(box.top - 8, innerHeight - height - 12)),
      origin: right ? 'left top' : 'right top',
    }
  })

  let root = $state<HTMLDivElement>()
  /** Follows the grid's scrolls (and the window's resizes), but never the
   * popover's own fields scrolling: a long input or list inside must not
   * move the popover. */
  function onscrollcapture(event: Event) {
    if (root?.contains(event.target as Node)) return
    follow()
  }
  // Its content can grow after opening (details arriving): place it again.
  const watch = (element: HTMLElement) => {
    if (typeof ResizeObserver === 'undefined') return
    const observer = new ResizeObserver(follow)
    observer.observe(element)
    return () => observer.disconnect()
  }
  function onpointerdown(event: PointerEvent) {
    if (!closeOnOutsidePointer) return
    const target = event.target as Node
    if (root?.contains(target) || anchor?.contains(target)) return
    onclose('outside')
  }

  const takeFocus = (element: HTMLElement) => {
    if (!initialFocus) return
    const stops =
      'button:not(:disabled), input:not(:disabled), select:not(:disabled), textarea:not(:disabled), a[href], [tabindex]:not([tabindex="-1"])'
    element.querySelector<HTMLElement>(stops)?.focus()
  }
</script>

<svelte:window {onpointerdown} onresize={follow} />
<svelte:document {onscrollcapture} />

<div
  class="pop {className}"
  role="dialog"
  aria-label={label}
  aria-modal={modal ? 'true' : undefined}
  tabindex="-1"
  bind:this={root}
  {@attach watch}
  {@attach takeFocus}
  {onkeydown}
  style="left:{place.left}px; top:{place.top}px; width:{place.wide}px; transform-origin:{place.origin}"
  transition:scale={{ start: 0.96, duration: motion(160), easing: cubicOut }}
>
  {@render children()}
</div>

<style>
  .pop {
    position: fixed;
    z-index: 90;
    box-sizing: border-box;
    padding: 10px;
    border-radius: 14px;
    background: var(--surface);
    border: 1px solid var(--muted);
    box-shadow: 0 24px 60px rgb(0 0 0 / 0.28);
    max-height: calc(100vh - 24px);
    overflow-y: auto;
  }
  .pop.config {
    padding: 18px 20px 20px;
  }
</style>
