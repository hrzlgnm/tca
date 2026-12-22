<!-- Copyright 2026 hrzlgnm -->
<!-- SPDX-License-Identifier: MIT -->

<!-- Importing an .ics file (issue #359): a modal preview of what the file
     holds, a Calendar to import into, and afterwards the report of what
     landed and what did not. Cancel, Escape or the scrim write nothing. -->
<script lang="ts">
  import { untrack } from 'svelte'
  import {
    commands,
    apiError,
    type CalendarView,
    type ImportPreview,
    type ImportPreviewEvent,
    type ImportReport,
    type OpenedIcs,
  } from '../contract'
  import Spinner from '../Spinner.svelte'
  import ListPicker from '../shared/ListPicker.svelte'
  import { addDays } from '../shared/layout'
  import Popover from '../shared/Popover.svelte'
  import type { Choice } from '../shared/choice'
  let {
    beside,
    busy = $bindable(false),
    file,
    calendars,
    defaultCalendarId,
    zone,
    onclose,
  }: {
    /** What the dialog is anchored beside, as Accounts is anchored. */
    beside: Element | null
    /** An import is running: closing would hide its report. Bound so the
     * week view's own Escape waits for it too. */
    busy?: boolean
    /** The opened file: its name, bytes, or why they could not be read. */
    file: OpenedIcs
    /** The Calendars an import may write to. */
    calendars: CalendarView[]
    /** Where a new Event would start, preselected here too. */
    defaultCalendarId: number | null
    zone: string
    onclose: () => void
  } = $props()

  const choices = $derived<Choice<number>[]>(
    calendars.map((calendar) => ({
      value: calendar.id,
      label: calendar.name,
      color: calendar.color,
    })),
  )
  let calendarId = $state(untrack(() => defaultCalendarId ?? calendars[0]?.id ?? 0))
  // The list can change while the dialog is open (a Calendar turns writable):
  // the choice must stay one the picker offers, never the 0 sentinel.
  $effect(() => {
    if (choices.length && !choices.some((choice) => choice.value === calendarId)) {
      calendarId = choices[0].value
    }
  })
  let preview = $state<ImportPreview | null>(null)
  let previewError = $state('')
  let report = $state<ImportReport | null>(null)
  let importError = $state('')
  let body = $state<HTMLElement>()
  // An async state replaces the controls that had focus (loading's Cancel,
  // the disabled Import): keep the keyboard inside the modal.
  $effect(() => {
    void preview
    void report
    void previewError
    void importError
    void busy
    if (busy || !body || body.contains(document.activeElement)) return
    const target =
      body.querySelector<HTMLElement>('button.primary:not(:disabled)') ??
      body.querySelector<HTMLElement>('button:not(:disabled), [role="combobox"]')
    target?.focus()
  })

  $effect(() => {
    let current = true
    if (file.problem || !file.bytes) return
    // A new attempt replaces the last answer, error included: a recovered
    // preview must not stay hidden behind an older error.
    previewError = ''
    commands.previewIcsImport(file.bytes, zone).then(
      (answer) => {
        if (!current) return
        preview = answer
        previewError = ''
      },
      (cause) => current && (previewError = apiError(cause).message),
    )
    return () => {
      current = false
    }
  })

  async function runImport() {
    if (!file.bytes || busy) return
    busy = true
    importError = ''
    try {
      report = await commands.importIcs(calendarId, file.bytes, zone)
    } catch (cause) {
      importError = apiError(cause).message
    } finally {
      busy = false
    }
  }

  /** Cancel, Escape and the scrim: nothing is written. */
  function close() {
    if (busy) return
    onclose()
  }

  const STOPS =
    'button:not(:disabled), input:not(:disabled), select:not(:disabled), textarea:not(:disabled), a[href], [tabindex]:not([tabindex="-1"])'

  function onkeydown(event: KeyboardEvent) {
    if (event.key === 'Escape') {
      event.stopPropagation()
      close()
      return
    }
    if (event.key !== 'Tab') return
    const stops = [...(event.currentTarget as HTMLElement).querySelectorAll<HTMLElement>(STOPS)]
    if (!stops.length) return
    const [first, last] = [stops[0], stops[stops.length - 1]]
    const at = document.activeElement
    if (event.shiftKey && (at === first || !stops.includes(at as HTMLElement))) {
      event.preventDefault()
      last.focus()
    } else if (!event.shiftKey && (at === last || !stops.includes(at as HTMLElement))) {
      event.preventDefault()
      first.focus()
    }
  }

  /** `2026-12-18T13:00` as `2026-12-18 13:00`, a date alone unchanged. */
  const shown = (text: string) => text.replace('T', ' ')
  /** A row's time: an All-day Event's exclusive end as the last day it
   * covers, shown as a range only when it spans more than one day. */
  function timeText(event: ImportPreviewEvent): string {
    if (!event.allDay) return `${shown(event.start)} – ${shown(event.end)}`
    const last = addDays(event.end, -1)
    return last > event.start ? `${event.start} – ${last}` : event.start
  }
</script>

<div class="scrim" onclick={close} role="presentation"></div>
<Popover
  anchor={beside}
  label="Import {file.name}"
  width={560}
  onclose={close}
  closeOnOutsidePointer={false}
  modal={true}
  initialFocus={true}
  {onkeydown}
  className="import"
>
  <div bind:this={body}>
    <h2>Import “{file.name}”</h2>

    {#if file.problem}
      <p class="problem" role="alert">{file.problem}</p>
      <div class="actions">
        <button onclick={close}>Close</button>
      </div>
    {:else if report}
      <section class="part">
        <h3>Imported</h3>
        {#if report.imported.length}
          <ul class="rows">
            {#each report.imported as event (event.uid)}
              <li><span class="summary">{event.summary || 'Untitled Event'}</span></li>
            {/each}
          </ul>
        {:else}
          <p>Nothing was imported.</p>
        {/if}
      </section>
      {#if report.skipped.length}
        <section class="part">
          <h3>Skipped</h3>
          <ul class="rows skipped">
            {#each report.skipped as skip, index (index)}
              <li>
                {#if skip.summary}<span class="summary">{skip.summary}</span>{/if}
                <span class="reason">{skip.reason}</span>
              </li>
            {/each}
          </ul>
        </section>
      {/if}
      <div class="actions">
        <button onclick={close}>Close</button>
      </div>
    {:else if previewError}
      <p class="problem" role="alert">{previewError}</p>
      <div class="actions">
        <button onclick={close}>Close</button>
      </div>
    {:else if preview && preview.events.length === 0}
      <p>Nothing in this file can be imported.</p>
      {#if preview.skipped.length}
        <ul class="rows skipped">
          {#each preview.skipped as skip, index (index)}
            <li>
              {#if skip.summary}<span class="summary">{skip.summary}</span>{/if}
              <span class="reason">{skip.reason}</span>
            </li>
          {/each}
        </ul>
      {/if}
      <div class="actions">
        <button onclick={close}>Close</button>
      </div>
    {:else if preview}
      <ul class="rows">
        {#each preview.events as event (event.uid)}
          <li>
            <span class="summary">{event.summary || 'Untitled Event'}</span>
            {#if event.allDay}<span class="badge">All day</span>{/if}
            {#if event.series}<span class="badge">Series</span>{/if}
            <span class="time">{timeText(event)}</span>
          </li>
        {/each}
      </ul>
      {#if preview.skipped.length}
        <section class="part">
          <h3>Skipped</h3>
          <ul class="rows skipped">
            {#each preview.skipped as skip, index (index)}
              <li>
                {#if skip.summary}<span class="summary">{skip.summary}</span>{/if}
                <span class="reason">{skip.reason}</span>
              </li>
            {/each}
          </ul>
        </section>
      {/if}
      <div class="field">
        <span class="label">Calendar</span>
        {#if choices.length}
          <ListPicker {choices} bind:value={calendarId} label="Calendar" />
        {:else}
          <p>There is no Calendar to import into.</p>
        {/if}
      </div>
      {#if importError}<p class="problem" role="alert">{importError}</p>{/if}
      <div class="actions">
        <button onclick={close} disabled={busy}>Cancel</button>
        <button class="primary" onclick={runImport} disabled={busy || choices.length === 0}>
          {#if busy}<Spinner />{/if}
          Import
        </button>
      </div>
    {:else}
      <p role="status"><Spinner /> Reading the file…</p>
      <div class="actions">
        <button onclick={close}>Cancel</button>
      </div>
    {/if}
  </div>
</Popover>

<style>
  :global(.pop.import) {
    padding: 18px 20px 16px;
  }
  /* Under the popover (z-index 90), over the week: a modal's pointer block. */
  .scrim {
    position: fixed;
    inset: 0;
    z-index: 89;
    background: rgb(0 0 0 / 0.25);
    backdrop-filter: blur(2px);
  }
  h2 {
    margin: 0 0 12px;
    font-size: 16px;
    font-weight: 600;
  }
  h3 {
    margin: 0 0 6px;
    font-size: 12px;
    font-weight: 600;
    text-transform: uppercase;
    letter-spacing: 0.04em;
  }
  .part {
    margin-top: 12px;
  }
  .rows {
    list-style: none;
    margin: 0;
    padding: 0;
    display: flex;
    flex-direction: column;
    gap: 4px;
  }
  .rows li {
    display: flex;
    align-items: baseline;
    gap: 8px;
    padding: 6px 8px;
    border-radius: 8px;
    background: color-mix(in srgb, var(--fg) 4%, transparent);
    font-size: 13px;
  }
  .summary {
    min-width: 0;
    overflow: hidden;
    white-space: nowrap;
    text-overflow: ellipsis;
  }
  .skipped .reason {
    font-size: 12px;
  }
  .time {
    margin-left: auto;
    flex: none;
    font-variant-numeric: tabular-nums;
    font-size: 12px;
  }
  .badge {
    flex: none;
    padding: 1px 6px;
    border-radius: 999px;
    border: 1px solid var(--line2);
    font-size: 11px;
  }
  .field {
    margin-top: 16px;
    display: flex;
    flex-direction: column;
    gap: 6px;
  }
  .label {
    font-size: 12px;
  }
  .problem {
    margin: 0;
    color: var(--danger);
  }
  .actions {
    margin-top: 16px;
    display: flex;
    justify-content: flex-end;
    gap: 8px;
  }
  button {
    box-sizing: border-box;
    min-height: 32px;
    padding: 6px 12px;
    border: 1px solid var(--muted);
    border-radius: 8px;
    background: transparent;
    color: var(--fg);
    font: inherit;
    font-size: 12.5px;
    cursor: pointer;
  }
  button:hover {
    border-color: color-mix(in srgb, var(--accent) 40%, var(--muted));
  }
  button:focus-visible {
    outline: 2px solid var(--accent);
    outline-offset: 1px;
  }
  button:disabled {
    /* The palette's softened foreground: 0.55 blends below AA (ADR 0014). */
    opacity: 0.75;
    cursor: not-allowed;
  }
  button.primary {
    border-color: var(--accent);
    background: color-mix(in srgb, var(--accent) 14%, transparent);
  }
</style>
