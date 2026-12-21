<!-- Copyright 2026 hrzlgnm -->
<!-- SPDX-License-Identifier: MIT -->

<!-- The command palette (Ctrl K or /): every action has a keyboard path
     through it (ADR 0008). Type to filter, arrows to choose, Enter to run.
     Text that reads as a new Event (decision #12) offers to create it
     first. -->
<script lang="ts" module>
  import type { Shortcut } from '../keys'

  export interface Command {
    label: string
    /** The Material Design Icon path shown in the fixed slot before the
     *  label; decoration only, never part of the name or the filter. */
    icon: string
    /** The shortcut that runs it outside the palette, if any: the badge and
     *  the handler read this one declaration. */
    shortcut?: Shortcut
    /** Runs without closing, so the palette can swap in a second list. */
    stayOpen?: boolean
    /** Listed but not runnable: the action exists but has nothing to act on. */
    disabled?: boolean
    run: () => void
  }
</script>

<script lang="ts">
  import { cubicOut } from 'svelte/easing'
  import { fade, fly } from 'svelte/transition'
  import { motion } from './motion'

  let {
    commands,
    create,
    query = $bindable(''),
    noun = 'command',
    resetKey,
    placeholder = 'Type a command, or an Event like “Lunch fri 13-14 @Café”',
    onclose,
  }: {
    commands: Command[]
    /** What one row is ("command", "Reminder"): the dialog, input, list
     *  and empty row are named after it for assistive technology. */
    noun?: string
    /** Changed when the view replaces the list from outside (a tapped
     *  summary): the first row is chosen again. */
    resetKey?: unknown
    placeholder?: string
    /** What is typed; bound, so the view can preview it. */
    query?: string
    /** The command creating what `query` describes, if it reads as one. */
    create?: (query: string) => Command | null
    onclose: () => void
  } = $props()

  const Noun = $derived(noun.charAt(0).toUpperCase() + noun.slice(1))
  let chosen = $state(0)
  // A command typed out in full runs, even when it also reads as an
  // Event ("Edit “Friday planning”" names a day).
  const exact = $derived(
    commands.some(
      (command) => command.label.replace(/^✓ /, '').toLowerCase() === query.trim().toLowerCase(),
    ),
  )
  const creating = $derived(exact ? null : (create?.(query) ?? null))
  const matches = $derived([
    ...(creating ? [creating] : []),
    ...commands.filter((command) =>
      command.label.toLowerCase().includes(query.trim().toLowerCase()),
    ),
  ])

  $effect.pre(() => {
    void resetKey
    chosen = 0
  })

  // What the last pass saw: when the same list changes under the palette
  // (a listed Reminder's row goes), the chosen command keeps its row
  // rather than its index, so Enter never runs the row that slid into it.
  // Labels can repeat (two Events alike in title and time), so the row is
  // its label and which of the rows so labelled it was. Typing and a new
  // list (`resetKey`) choose by index as before.
  let seen: { commands?: Command[]; resetKey?: unknown; label?: string; nth?: number } = {}

  /** The indices of `list`'s rows labelled `label`, in order. */
  const labelled = (list: Command[], label: string) =>
    list.flatMap((command, i) => (command.label === label ? [i] : []))

  // The chosen row stays a row when the list shrinks or is replaced
  // (a summary's Reminders over the commands), and in view when the arrows
  // move or filtering changes what is listed: a long list scrolls.
  $effect(() => {
    const last = Math.max(matches.length - 1, 0)
    if (commands !== seen.commands && resetKey === seen.resetKey && seen.label !== undefined) {
      const rows = labelled(matches, seen.label)
      // Fewer rows so labelled now: the last of them. None left: the row
      // before it, rather than whichever slid into its place (a Reminder's
      // Snooze row follows its own Open row).
      if (rows.length) chosen = rows[Math.min(seen.nth ?? 0, rows.length - 1)]
      else chosen = Math.max(chosen - 1, 0)
    }
    if (chosen > last) chosen = last
    const label = matches[chosen]?.label
    seen = {
      commands,
      resetKey,
      label,
      nth: label === undefined ? undefined : labelled(matches, label).indexOf(chosen),
    }
    document.getElementById(`palette-${chosen}`)?.scrollIntoView?.({ block: 'nearest' })
  })

  function run(command: Command) {
    if (command.disabled) return
    if (command.stayOpen) {
      chosen = 0
      command.run()
      return
    }
    onclose()
    command.run()
  }

  function onkeydown(event: KeyboardEvent) {
    // Keys typed here are the palette's, never the week view's shortcuts.
    event.stopPropagation()
    // The input is the palette's only stop: Tab never leaves it for the
    // calendar behind.
    if (event.key === 'Tab') {
      event.preventDefault()
      return
    }
    if (event.key === 'Escape') onclose()
    else if (event.key === 'ArrowDown') chosen = Math.min(chosen + 1, matches.length - 1)
    else if (event.key === 'ArrowUp') chosen = Math.max(chosen - 1, 0)
    else if (event.key === 'Enter' && matches[chosen]) run(matches[chosen])
    else return
    event.preventDefault()
  }

  const focus = (element: HTMLInputElement) => element.focus()
  let input = $state<HTMLInputElement>()
  /** Focuses on every intro, including one that reverses a closing
   * transition. The attachment alone runs only when the element is
   * created, so a palette reopened mid-close would stay open but deaf. */
  const refocus = () => input?.focus()
</script>

<div
  class="scrim"
  transition:fade={{ duration: motion(120) }}
  onclick={onclose}
  role="presentation"
></div>
<div
  class="palette"
  role="dialog"
  aria-label={`${Noun}s`}
  onintrostart={refocus}
  transition:fly={{ x: '-50%', y: -8, duration: motion(160), easing: cubicOut }}
>
  <input
    bind:this={input}
    {@attach focus}
    bind:value={query}
    oninput={() => (chosen = 0)}
    {onkeydown}
    role="combobox"
    aria-label={Noun}
    aria-expanded="true"
    aria-controls="palette-matches"
    aria-activedescendant={matches[chosen] ? `palette-${chosen}` : undefined}
    {placeholder}
    autocomplete="off"
  />
  <!-- No key on the rows: a label is not an identity (two Calendars can
       share a name), and every command is rebuilt on each change anyway. -->
  <ul id="palette-matches" role="listbox" aria-label={`Matching ${noun}s`}>
    {#each matches as command, i}
      <li
        id="palette-{i}"
        role="option"
        aria-selected={i === chosen}
        aria-disabled={command.disabled || undefined}
        class:chosen={i === chosen}
        class:disabled={command.disabled}
        onmouseenter={() => (chosen = i)}
        onclick={(event) => {
          event.stopPropagation()
          run(command)
        }}
        onkeydown={() => {}}
      >
        <span class="label-group">
          <svg class="icon" viewBox="0 0 24 24" aria-hidden="true" focusable="false">
            <path d={command.icon} fill="currentColor" />
          </svg>
          <span class="label">{command.label}</span>
        </span>
        {#if command.shortcut}<kbd>{command.shortcut.label}</kbd>{/if}
      </li>
    {/each}
  </ul>
  <!-- Outside the listbox, which holds only options; announced as it
       appears. -->
  <p class="empty" role="status">
    {#if !matches.length}No matching {noun}{/if}
  </p>
</div>

<style>
  .scrim {
    position: fixed;
    inset: 0;
    background: rgb(0 0 0 / 0.25);
    backdrop-filter: blur(2px);
    z-index: 100;
  }
  .palette {
    position: fixed;
    top: 16vh;
    left: 50%;
    width: min(520px, calc(100vw - 32px));
    transform: translateX(-50%);
    z-index: 101;
    padding: 8px;
    box-sizing: border-box;
    background: var(--surface);
    /* --fg, not --muted: the border's exterior is the scrim, a mid grey in
     * light and near black in dark; --fg flips the other way and clears 3:1
     * against both. The input underline stays --muted: it sits on --surface. */
    border: 1px solid var(--fg);
    border-radius: 16px;
    box-shadow: 0 30px 80px rgb(0 0 0 / 0.35);
  }
  input {
    all: unset;
    display: block;
    width: 100%;
    box-sizing: border-box;
    padding: 10px 12px 12px;
    font-size: 15px;
    border-bottom: 1px solid var(--muted);
    margin-bottom: 6px;
  }
  ul {
    list-style: none;
    margin: 0;
    padding: 0;
    /* A catch-up summary lists two rows per Reminder: never past the
       window, so every row stays reachable. */
    max-height: 60vh;
    overflow-y: auto;
  }
  li {
    display: flex;
    justify-content: space-between;
    align-items: center;
    padding: 9px 12px;
    border-radius: 9px;
    cursor: pointer;
  }
  li.chosen {
    background: color-mix(in srgb, var(--accent) 14%, transparent);
  }
  li.disabled {
    /* --fg softened by opacity, not --muted: a muted label fails AA at
       this size (ADR 0014), and 75% of --fg stays well above it. */
    color: var(--fg);
    opacity: 0.75;
    cursor: default;
  }
  .label-group {
    display: flex;
    align-items: center;
    gap: 8px;
    flex: 1;
    min-width: 0;
  }
  .icon {
    flex: none;
    width: 20px;
    height: 20px;
  }
  .label {
    min-width: 0;
    overflow: hidden;
    white-space: nowrap;
    text-overflow: ellipsis;
  }
  .empty {
    margin: 0;
    /* As a disabled row: --muted fails AA at this size (ADR 0014). */
    color: var(--fg);
    opacity: 0.75;
    cursor: default;
  }
  .empty:not(:empty) {
    padding: 9px 12px;
  }
  kbd {
    /* The shortcut never shrinks away while a long label truncates. */
    flex: none;
    font:
      500 10.5px var(--font),
      ui-monospace,
      monospace;
    padding: 2px 5px;
    border-radius: 5px;
    border: 1px solid var(--line2);
    color: var(--muted);
  }
</style>
