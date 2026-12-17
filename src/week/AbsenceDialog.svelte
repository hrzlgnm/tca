<!-- Copyright 2026 hrzlgnm -->
<!-- SPDX-License-Identifier: MIT -->

<!-- Booking an Absence in Clockodo (#128): a small form over plain
     calendar dates — type, start and optional end date, a half-day
     choice for a single day, hours for overtime reduction instead,
     a sick-note flag only where the type allows one, and an optional
     note. Nothing is booked until confirmed; Esc books nothing. The
     approval status is never sent: Clockodo assigns it, and the
     answer's status is what the caller shows. -->
<script lang="ts">
  import { untrack } from 'svelte'
  import {
    apiError,
    bookAbsence,
    type AbsenceBooking,
    type AbsenceView,
    type TimeEntryView,
  } from '../api'
  import { ABSENCE_TYPES, absenceDateText, absenceTypeInfo } from './absence'
  import { addDays, wallAt, type IsoDate } from './layout'
  import Popover from './Popover.svelte'

  let {
    anchor,
    start,
    entries,
    zone,
    onbooked,
    onclose,
  }: {
    anchor: Element | null
    /** The day the form opens on, as a plain calendar date. */
    start: IsoDate
    /** The lane's Time entries, for the already-tracked warning. */
    entries: TimeEntryView[]
    zone: string
    onbooked: (absence: AbsenceView) => void
    onclose: () => void
  } = $props()

  let absenceType = $state(1)
  /** The type menu is open: an app-styled list, not the platform's. */
  let typeOpen = $state(false)
  let typeTrigger = $state<HTMLButtonElement>()
  let startDate = $state<string>(untrack(() => start))
  /** Empty means a single-day Absence: no end date is sent. */
  let endDate = $state('')
  let halfDay = $state(false)
  let hours = $state('')
  let sickNote = $state(false)
  let note = $state('')
  let busy = $state(false)
  let error = $state<string | null>(null)
  /** A booking Clockodo never answered for: never offer it again from
   * this form — the lane resync shows what the tracker holds. */
  let uncertain = $state(false)

  const info = $derived(absenceTypeInfo(absenceType))
  const resolvedEnd = $derived(endDate || startDate)
  const isMultiDay = $derived(/^\d{4}-\d{2}-\d{2}$/.test(startDate) && resolvedEnd > startDate)
  /** The half-day choice exists only where it can be booked (#128). */
  const showHalfDay = $derived(!info.hourBased && !isMultiDay)
  const showHours = $derived(info.hourBased)
  const showSickNote = $derived(info.sickNote)

  function pickType(type: number) {
    absenceType = type
    if (!absenceTypeInfo(type).sickNote) sickNote = false
    if (absenceTypeInfo(type).hourBased) halfDay = false
    typeOpen = false
    typeTrigger?.focus()
  }
  function onTypeKey(event: KeyboardEvent) {
    // Escape closes the type menu, not the whole form around it.
    if (event.key !== 'Escape') return
    event.preventDefault()
    event.stopPropagation()
    typeOpen = false
    typeTrigger?.focus()
  }

  /** Tracked Time entries already on the span (#128, story 20): a
   * warning that informs but never blocks. */
  const warning = $derived.by(() => {
    const iso = /^\d{4}-\d{2}-\d{2}$/
    if (!iso.test(startDate) || !iso.test(resolvedEnd) || resolvedEnd < startDate) return null
    const trackedDays = new Set<string>()
    for (const entry of entries) {
      const from = wallAt(entry.start, zone).slice(0, 10)
      const to = wallAt(entry.end, zone).slice(0, 10)
      for (let day = from; day <= to; day = addDays(day, 1)) trackedDays.add(day)
    }
    const clash: string[] = []
    for (let day = startDate; day <= resolvedEnd && clash.length <= 31; day = addDays(day, 1)) {
      if (trackedDays.has(day)) clash.push(day)
    }
    if (!clash.length) return null
    const shown = clash.slice(0, 3).map(absenceDateText).join(', ')
    const more = clash.length > 3 ? ` and ${clash.length - 3} more` : ''
    return `You already have tracked time on ${shown}${more}. Booking the Absence does not remove it.`
  })

  /** The form's own refusals, in the core's words (#128): what the form
   * lets through, the core refuses again before asking Clockodo. */
  function invalid(): string | null {
    const iso = /^\d{4}-\d{2}-\d{2}$/
    if (!iso.test(startDate)) return 'start date is not a valid date'
    if (endDate && !iso.test(endDate)) return 'end date is not a valid date'
    if (resolvedEnd < startDate) return 'end date is before the start date'
    if (resolvedEnd.slice(0, 4) !== startDate.slice(0, 4))
      return 'end date must be in the same calendar year as the start date; book each year separately'
    if (info.hourBased) {
      const value = Number(hours)
      if (!hours || !Number.isFinite(value) || value < 0.01 || value > 1000)
        return 'hours: enter a number of hours between 0.01 and 1000'
    }
    // Counted as the core counts: characters, not UTF-16 units.
    if ([...note.trim()].length > 512) return 'note is too long: at most 512 characters'
    return null
  }

  async function submit(event: SubmitEvent) {
    event.preventDefault()
    if (busy || uncertain) return
    const refusal = invalid()
    if (refusal) {
      error = refusal
      return
    }
    error = null
    busy = true
    const booking: AbsenceBooking = {
      absenceType,
      startDate,
      endDate: endDate || null,
      halfDay: showHalfDay && halfDay,
      countHours: showHours ? Number(hours) : null,
      sickNote: showSickNote && sickNote,
      note: note.trim(),
    }
    try {
      onbooked(await bookAbsence(booking))
    } catch (err) {
      const failure = apiError(err)
      if (failure.kind === 'bookingUncertain') uncertain = true
      error = failure.message
      busy = false
    }
  }

  function onkeydown(event: KeyboardEvent) {
    if (event.key === 'Escape' && !busy && !typeOpen) onclose()
  }
</script>

<Popover
  {anchor}
  label="Book an Absence in Clockodo"
  width={340}
  initialFocus
  {onclose}
  {onkeydown}
>
  <form class="absence" onsubmit={submit}>
    <h2>Book an Absence</h2>
    <div class="field">
      <span class="label" id="absence-type">Type</span>
      <button
        type="button"
        class="choose"
        bind:this={typeTrigger}
        aria-haspopup="dialog"
        aria-expanded={typeOpen}
        aria-labelledby="absence-type"
        onclick={() => (typeOpen = !typeOpen)}
      >
        <span class="current">{info.label}</span>
        <span class="caret" aria-hidden="true"></span>
      </button>
      {#if typeOpen}
        <Popover
          anchor={typeTrigger ?? null}
          label="Absence type"
          width={260}
          onclose={() => (typeOpen = false)}
          onkeydown={onTypeKey}
        >
          <div class="type-menu">
            {#each ABSENCE_TYPES as one (one.type)}
              <button
                type="button"
                class:on={one.type === absenceType}
                aria-pressed={one.type === absenceType}
                onclick={() => pickType(one.type)}
              >
                {one.label}
              </button>
            {/each}
          </div>
        </Popover>
      {/if}
    </div>
    <div class="dates">
      <label>
        Start date
        <input type="date" bind:value={startDate} required />
      </label>
      <label>
        End date
        <input type="date" bind:value={endDate} />
        <span class="hint">Leave empty for a single day</span>
      </label>
    </div>
    {#if showHalfDay}
      <label class="check">
        <input type="checkbox" bind:checked={halfDay} />
        Half day
      </label>
    {/if}
    {#if showHours}
      <label>
        Hours
        <input type="number" step="any" min="0.01" max="1000" bind:value={hours} required />
        <span class="hint">Hours of overtime reduction</span>
      </label>
    {/if}
    {#if showSickNote}
      <label class="check">
        <input type="checkbox" bind:checked={sickNote} />
        Sick note
      </label>
    {/if}
    <label>
      Note
      <input type="text" bind:value={note} placeholder="Optional" maxlength="512" />
    </label>
    {#if warning}<p class="warn" role="status">{warning}</p>{/if}
    {#if error}<p class="error" role="alert">{error}</p>{/if}
    <div class="actions">
      <button type="button" disabled={busy} onclick={onclose}>Cancel</button>
      <button type="submit" disabled={busy || uncertain}>
        {busy ? 'Booking…' : 'Book Absence'}
      </button>
    </div>
  </form>
</Popover>

<style>
  .absence {
    display: flex;
    flex-direction: column;
    gap: 10px;
    font-size: 13px;
  }
  .absence h2 {
    margin: 0;
    font-size: 1rem;
  }
  .absence label,
  .absence .field {
    position: relative;
    display: flex;
    flex-direction: column;
    gap: 3px;
    font-weight: 600;
  }
  .absence label.check {
    flex-direction: row;
    align-items: center;
    font-weight: 400;
  }
  .absence input[type='date'],
  .absence input[type='number'],
  .absence input[type='text'] {
    box-sizing: border-box;
    width: 100%;
    font: inherit;
    font-weight: 400;
    padding: 4px 6px;
    border: 1px solid var(--line2);
    border-radius: 6px;
    background: var(--surface);
    color: var(--fg);
  }
  /* The type dropdown in the app's own language (as TimeField): a bordered
   * trigger with a caret, opening a list of plain buttons. */
  .absence .choose {
    box-sizing: border-box;
    display: inline-flex;
    align-items: center;
    gap: 6px;
    width: 100%;
    padding: 6px 8px;
    border: 1px solid var(--line2);
    border-radius: 8px;
    background: transparent;
    color: var(--fg);
    font: inherit;
    font-weight: 400;
    text-align: left;
    cursor: pointer;
  }
  .absence .choose:hover {
    background: var(--line);
  }
  .absence .choose[aria-expanded='true'] {
    border-color: var(--accent);
  }
  .absence .current {
    flex: 1;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .absence .caret {
    width: 5px;
    height: 5px;
    border-right: 1.5px solid var(--muted);
    border-bottom: 1.5px solid var(--muted);
    transform: translateY(-2px) rotate(45deg);
  }
  .absence .type-menu {
    display: flex;
    flex-direction: column;
    gap: 2px;
  }
  .absence .type-menu button {
    padding: 5px 8px;
    border: 0;
    border-radius: 7px;
    background: transparent;
    color: var(--muted);
    font: inherit;
    font-size: 12px;
    text-align: left;
    cursor: pointer;
  }
  .absence .type-menu button:hover {
    background: var(--line);
    color: var(--fg);
  }
  .absence .type-menu button.on {
    background: color-mix(in srgb, var(--accent) 18%, transparent);
    color: var(--fg);
    box-shadow: inset 0 0 0 1px color-mix(in srgb, var(--accent) 45%, transparent);
  }
  .absence .dates {
    display: grid;
    grid-template-columns: 1fr 1fr;
    gap: 10px;
  }
  .absence .hint {
    font-weight: 400;
    font-size: 0.92em;
    color: var(--muted);
  }
  .absence .warn {
    margin: 0;
    padding: 6px 8px;
    border-radius: 6px;
    background: color-mix(in srgb, #d97706 16%, transparent);
    color: var(--warn);
  }
  .absence .error {
    margin: 0;
    padding: 6px 8px;
    border-radius: 6px;
    background: color-mix(in srgb, #d9473f 14%, transparent);
    color: #d9473f;
  }
  .absence .actions {
    display: flex;
    justify-content: flex-end;
    gap: 8px;
  }
  .absence .actions button {
    padding: 6px 14px;
    border: 1px solid var(--line2);
    border-radius: 8px;
    color: var(--muted);
    font: inherit;
    font-weight: 500;
  }
  .absence .actions button:hover {
    background: var(--line);
    color: var(--fg);
  }
  .absence .actions button[type='submit'] {
    border-color: color-mix(in srgb, var(--accent) 55%, transparent);
    background: color-mix(in srgb, var(--accent) 18%, transparent);
    color: var(--fg);
    font-weight: 600;
  }
  .absence .actions button[type='submit']:hover {
    background: color-mix(in srgb, var(--accent) 26%, transparent);
  }
  .absence .actions button:disabled {
    opacity: 0.5;
    cursor: default;
  }
</style>
