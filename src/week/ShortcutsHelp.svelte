<!-- Copyright 2026 hrzlgnm -->
<!-- SPDX-License-Identifier: MIT -->

<!-- The keyboard shortcuts help (`?`, #761): the week view's keys by what
     they are for. What the setup lacks is left out; what only the moment
     lacks (nothing to undo, nothing selected) is listed all the same. For
     reference only: the week view holds the keys while it is open. -->
<script lang="ts">
  import { t } from '../i18n/i18n.svelte'
  import {
    absenceKey,
    copyChord,
    helpKey,
    newEntryKey,
    newEventKey,
    nextViewKey,
    nextWeekKey,
    paletteChord,
    paletteKey,
    pasteChord,
    pickWeekKey,
    previousWeekKey,
    redoChord,
    settingsChord,
    themeKey,
    todayKey,
    trackKey,
    undoChord,
    weekendKey,
  } from '../keys'
  import '../shared/key-badge.css'
  import Popover from '../shared/Popover.svelte'

  let {
    anchor,
    hasTracker,
    canBook,
    absenceBookable,
    onclose,
  }: {
    anchor: Element | null
    /** A Time tracker is connected. */
    hasTracker: boolean
    /** It is logged in, so it takes new Time entries. */
    canBook: boolean
    absenceBookable: boolean
    onclose: () => void
  } = $props()

  /** What the keys do, and each key that does it. */
  type Row = [does: string, ...keys: string[]]

  const m = $derived(t().week)
  const groups = $derived<{ heading: string; rows: Row[] }[]>([
    {
      heading: m.help.groups.general,
      rows: [
        [m.palette.commands.title, paletteChord.label, paletteKey.label],
        [m.help.settings, settingsChord.label],
        [m.undo.undo, undoChord.label],
        [m.help.redo, redoChord.label],
        [m.help.theme, themeKey.label],
        [m.help.title, helpKey.label],
      ],
    },
    {
      heading: m.help.groups.week,
      rows: [
        [m.palette.today, todayKey.label],
        [m.palette.previousWeek, previousWeekKey.label],
        [m.palette.nextWeek, nextWeekKey.label],
        [m.pickWeek, pickWeekKey.label],
        [m.help.weekend, weekendKey.label],
        ...(hasTracker ? [[m.palette.nextView, nextViewKey.label] satisfies Row] : []),
      ],
    },
    {
      heading: m.help.groups.create,
      rows: [
        [m.palette.newEvent, newEventKey.label],
        ...(canBook ? [[m.palette.newEntry, newEntryKey.label] satisfies Row] : []),
        ...(absenceBookable ? [[m.palette.bookAbsence, absenceKey.label] satisfies Row] : []),
        [m.help.paste, pasteChord.label],
      ],
    },
    // The keys of a selection are printed as the status line prints them.
    {
      heading: m.help.groups.event,
      rows: [
        [m.help.stepEvents, 'Tab', 'Shift Tab'],
        [m.help.open, 'Enter'],
        [m.help.move, 'Alt ←↑↓→'],
        [m.help.length, 'Alt ⇧ ↑↓'],
        [m.help.copy, copyChord.label],
        [t().common.delete, 'Del'],
        ...(hasTracker ? [[m.help.track, trackKey.label] satisfies Row] : []),
        [m.help.deselect, 'Esc'],
      ],
    },
    ...(hasTracker
      ? [
          {
            heading: m.help.groups.entry,
            rows: [
              [m.help.stepEntries, 'Tab', 'Shift Tab'],
              [m.help.open, 'Enter'],
              [m.help.move, 'Alt ←↑↓→'],
              [m.help.length, 'Alt ⇧ ↑↓'],
              [m.help.copy, copyChord.label],
              [m.help.leave, 'Esc'],
            ] satisfies Row[],
          },
        ]
      : []),
  ])

  let closeButton = $state<HTMLButtonElement>()
  /** Focuses the Close button, the only stop. */
  export const focus = () => closeButton?.focus()
</script>

<!-- The week behind takes no mouse either, as it takes no keys. -->
<div class="layer">
  <!-- A press on it leaves the focus on Close. -->
  <div class="scrim" role="presentation" onmousedown={(event) => event.preventDefault()}></div>
  <Popover
    {anchor}
    label={m.help.title}
    width={680}
    {onclose}
    closeOnOutsidePointer={false}
    modal={true}
    className="config"
  >
    <header>
      <h2>{m.help.title}</h2>
      <button class="action" bind:this={closeButton} onclick={onclose}>{t().common.close}</button>
    </header>
    <div class="groups">
      {#each groups as { heading, rows } (heading)}
        <section>
          <h3>{heading}</h3>
          <dl>
            {#each rows as [does, ...keys] (does)}
              <div>
                {#each keys as key (key)}<dt><kbd class="key-badge">{key}</kbd></dt>{/each}
                <dd>{does}</dd>
              </div>
            {/each}
          </dl>
        </section>
      {/each}
    </div>
  </Popover>
</div>

<style>
  /* Over all of the week, the toast and its Undo button (95) included. */
  .layer {
    position: relative;
    z-index: 96;
  }
  .scrim {
    position: fixed;
    inset: 0;
  }
  header {
    display: flex;
    justify-content: space-between;
    align-items: center;
    margin-bottom: 14px;
  }
  h2,
  h3,
  dl,
  dd {
    margin: 0;
  }
  h2 {
    font-size: 16px;
  }
  h3 {
    font-size: 13px;
    margin-bottom: 6px;
  }
  /* Two columns where they fit; a group never breaks across them. */
  .groups {
    columns: 260px 2;
    column-gap: 28px;
  }
  section {
    break-inside: avoid;
    padding-bottom: 16px;
  }
  dl > div {
    display: flex;
    align-items: baseline;
    gap: 6px;
    padding: 4px 0;
    font-size: 13px;
  }
  /* The keys at the end, as in the palette, though named first. */
  dd {
    order: -1;
    flex: 1;
  }
  /* Keys to be read, not a hint beside a command: --muted misses AA on the
     dark surface (ADR 0014). */
  kbd {
    color: var(--fg);
  }
</style>
