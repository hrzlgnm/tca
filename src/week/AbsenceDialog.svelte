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
  import { tick, untrack } from 'svelte'
  import {
    commands,
    apiError,
    type AbsenceBooking,
    type AbsenceView,
    type TimeEntryView,
  } from '../contract'
  import { ABSENCE_TYPES, absenceDateText, absenceTypeInfo } from './absence'
  import { addDays, wallAt, zonedInstant, type IsoDate } from './layout'
  import Popover from './Popover.svelte'

  let {
    anchor,
    start,
    login,
    zone,
    onbooked,
    onremoved,
    onfailed,
    onclose,
  }: {
    anchor: Element | null
    /** The day the form opens on, as a plain calendar date. */
    start: IsoDate
    /** The connected Clockodo login: the booking is refused if it changes. */
    login: string | null
    zone: string
    onbooked: (absence: AbsenceView) => void
    /** A clashing Time entry was deleted from the tracker. */
    onremoved?: (entryId: number) => void
    /** A write failed without a usable answer (a removal or a booking):
     * the lane must resync from Clockodo. */
    onfailed?: () => void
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
  /** The sick note menu is open: the same app-styled list as the type's. */
  let sickNoteOpen = $state(false)
  let sickNoteTrigger = $state<HTMLButtonElement>()
  let note = $state('')
  let publicNote = $state('')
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
  /** The two states of a sick note, as the dropdown offers them: Clockodo's
   * field is a boolean, nothing else. */
  const SICK_NOTE_OPTIONS = [
    { value: false, label: 'Without sick note' },
    { value: true, label: 'With sick note' },
  ] as const
  const sickNoteLabel = $derived(
    SICK_NOTE_OPTIONS.find((option) => option.value === sickNote)?.label ?? '',
  )

  function pickType(type: number) {
    absenceType = type
    if (!absenceTypeInfo(type).sickNote) sickNote = false
    if (absenceTypeInfo(type).hourBased) halfDay = false
    // The sick note menu, if open, belongs to the old type: never leave it
    // open behind a field that may unmount.
    sickNoteOpen = false
    typeOpen = false
    typeTrigger?.focus()
  }
  function pickSickNote(value: boolean) {
    sickNote = value
    sickNoteOpen = false
    sickNoteTrigger?.focus()
  }

  /** Tracked Time entries already on the span (#128, story 20), listed
   * with a Remove each: the warning informs but never blocks the booking,
   * and removing the work is the user's own choice. The entries are read
   * fresh for the dates actually picked (#268), never taken from the shown
   * week, and only a landed read may show the warning. */
  let spanRead = $state<'reading' | 'ready' | 'failed'>('reading')
  let spanEntries = $state<TimeEntryView[]>([])
  let spanError = $state<string | null>(null)
  $effect(() => {
    const from = startDate
    const to = resolvedEnd
    const readZone = zone
    const iso = /^\d{4}-\d{2}-\d{2}$/
    if (!iso.test(from) || !iso.test(to) || to < from) {
      spanRead = 'ready'
      spanEntries = []
      spanError = null
      return
    }
    spanRead = 'reading'
    spanEntries = []
    spanError = null
    let cancelled = false
    // Coalesce rapid date edits: only the latest span starts a refresh.
    const timer = setTimeout(() => {
      void (async () => {
        try {
          // The lane's own range query over a refreshed span: Clockodo is
          // the authority on what sits on these dates.
          await commands.refreshTimeEntries(from, to, readZone)
          if (cancelled) return
          const range = await commands.getRange({
            fromDate: from,
            toDate: to,
            calendarIds: [],
            displayZone: readZone,
            includeTimeEntries: true,
          })
          if (cancelled) return
          spanEntries = range.timeEntries ?? []
          spanRead = 'ready'
        } catch (err) {
          if (cancelled) return
          spanError = apiError(err).message
          spanRead = 'failed'
        }
      })()
    }, 200)
    return () => {
      cancelled = true
      clearTimeout(timer)
    }
  })
  const clashing = $derived.by(() => {
    if (spanRead !== 'ready') return []
    const iso = /^\d{4}-\d{2}-\d{2}$/
    if (!iso.test(startDate) || !iso.test(resolvedEnd) || resolvedEnd < startDate) {
      return []
    }
    const from = Date.parse(zonedInstant(`${startDate}T00:00`, zone))
    // A half day covers only the morning: an afternoon entry doesn't clash.
    const to =
      halfDay && startDate === resolvedEnd
        ? Date.parse(zonedInstant(`${startDate}T12:00`, zone))
        : Date.parse(zonedInstant(`${addDays(resolvedEnd, 1)}T00:00`, zone))
    return spanEntries
      .filter((entry) => Date.parse(entry.start) < to && Date.parse(entry.end) > from)
      .sort((a, b) => Date.parse(a.start) - Date.parse(b.start))
  })
  const clashDays = $derived([
    ...new Set(clashing.map((entry) => wallAt(entry.start, zone).slice(0, 10))),
  ])
  const warning = $derived.by(() => {
    if (spanRead !== 'ready' || !clashDays.length) return null
    const shown = clashDays.slice(0, 3).map(absenceDateText).join(', ')
    const more = clashDays.length > 3 ? ` and ${clashDays.length - 3} more` : ''
    return `You already have tracked time on ${shown}${more}. Booking the Absence does not remove it.`
  })

  /** Entries whose removal is in flight, and why the last one failed. */
  let removing = $state<ReadonlySet<number>>(new Set())
  let removalError = $state<string | null>(null)
  let warningBox = $state<HTMLDivElement>()
  let startInput = $state<HTMLInputElement>()
  /** After a removal, focus the next Remove, else the warning, else the
   * start date: never the body the unmounted button drops to. */
  async function focusAfterRemoval(at: number) {
    await tick()
    const buttons = warningBox?.querySelectorAll<HTMLButtonElement>('button:not([disabled])')
    const next = buttons?.[Math.max(0, Math.min(at, buttons.length - 1))]
    if (next) next.focus()
    else if (warningBox) warningBox.focus()
    else startInput?.focus()
  }
  async function removeEntry(entry: TimeEntryView) {
    // A projection is not in Clockodo yet: nothing to delete.
    if (entry.id < 0 || removing.has(entry.id)) return
    const at = clashing.findIndex((one) => one.id === entry.id)
    removing = new Set(removing).add(entry.id)
    removalError = null
    try {
      await commands.deleteTimeEntry(entry.id, zone)
      spanEntries = spanEntries.filter((one) => one.id !== entry.id)
      onremoved?.(entry.id)
      await focusAfterRemoval(at)
    } catch (err) {
      removalError = apiError(err).message
      // The DELETE may have landed without an answer: reconcile from
      // Clockodo, keeping the error visible if that fails too.
      onfailed?.()
    } finally {
      const next = new Set(removing)
      next.delete(entry.id)
      removing = next
    }
  }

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
    if ([...publicNote.trim()].length > 512) {
      return 'public note is too long: at most 512 characters'
    }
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
      publicNote: publicNote.trim(),
      expectedLogin: login,
    }
    try {
      onbooked(await commands.bookAbsence(booking))
    } catch (err) {
      const failure = apiError(err)
      if (failure.kind === 'bookingUncertain') {
        uncertain = true
        // The POST may have landed: resync the lane instead of leaving it stale.
        onfailed?.()
      }
      error = failure.message
      busy = false
    }
  }

  /** Escape closes an open menu first - wherever its focus is, on the
   * options or back on the trigger - and the form only when none is open. */
  function onkeydown(event: KeyboardEvent) {
    if (event.key !== 'Escape') return
    if (typeOpen) {
      event.preventDefault()
      typeOpen = false
      typeTrigger?.focus()
    } else if (sickNoteOpen) {
      event.preventDefault()
      sickNoteOpen = false
      sickNoteTrigger?.focus()
    } else if (!busy) {
      onclose()
    }
  }
</script>

<Popover
  {anchor}
  label="Book an Absence in Clockodo"
  width={340}
  initialFocus
  closeOnOutsidePointer={!busy}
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
        aria-labelledby="absence-type absence-type-value"
        onclick={() => (typeOpen = !typeOpen)}
      >
        <span class="current" id="absence-type-value">{info.label}</span>
        <span class="caret" aria-hidden="true"></span>
      </button>
      {#if typeOpen}
        <Popover
          anchor={typeTrigger ?? null}
          label="Absence type"
          width={260}
          initialFocus
          onclose={() => (typeOpen = false)}
        >
          <div class="menu">
            {#each ABSENCE_TYPES as one (one.type)}
              <button
                type="button"
                class={{ on: one.type === absenceType }}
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
        <input type="date" bind:this={startInput} bind:value={startDate} required />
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
      <div class="field">
        <span class="label" id="absence-sick-note">Sick note</span>
        <button
          type="button"
          class="choose"
          bind:this={sickNoteTrigger}
          aria-haspopup="dialog"
          aria-expanded={sickNoteOpen}
          aria-labelledby="absence-sick-note absence-sick-note-value"
          onclick={() => (sickNoteOpen = !sickNoteOpen)}
        >
          <span class="current" id="absence-sick-note-value">{sickNoteLabel}</span>
          <span class="caret" aria-hidden="true"></span>
        </button>
        {#if sickNoteOpen}
          <Popover
            anchor={sickNoteTrigger ?? null}
            label="Sick note"
            width={220}
            initialFocus
            onclose={() => (sickNoteOpen = false)}
          >
            <div class="menu">
              {#each SICK_NOTE_OPTIONS as option (option.label)}
                <button
                  type="button"
                  class={{ on: option.value === sickNote }}
                  aria-pressed={option.value === sickNote}
                  onclick={() => pickSickNote(option.value)}
                >
                  {option.label}
                </button>
              {/each}
            </div>
          </Popover>
        {/if}
      </div>
    {/if}
    <label>
      Note
      <!-- No maxlength: browsers count UTF-16 units there, the limit is
           characters, checked on submit with a message. -->
      <input type="text" bind:value={note} placeholder="Optional" />
      <span class="hint">Only you and absence admins see it</span>
    </label>
    <label>
      Public note
      <input type="text" bind:value={publicNote} placeholder="Optional" />
      <span class="hint">Visible to co-workers</span>
    </label>
    {#if spanRead === 'reading'}
      <p class="loading" role="status">Reading tracked time on these dates…</p>
    {:else if spanError}
      <p class="error" role="alert">
        Could not read the tracked time on these dates: {spanError}
      </p>
    {/if}
    {#if warning}
      <div class="warn" role="status" bind:this={warningBox} tabindex="-1">
        <p>{warning}</p>
        <ul>
          {#each clashing as entry (entry.id)}
            {const from = $derived(wallAt(entry.start, zone).slice(11, 16))}
            {const to = $derived(wallAt(entry.end, zone).slice(11, 16))}
            {const day = $derived(absenceDateText(wallAt(entry.start, zone).slice(0, 10)))}
            <li>
              <span class="entry-text">
                {day}, {from}–{to} · {[entry.project ?? entry.customer, entry.service]
                  .filter(Boolean)
                  .join(' · ')}
              </span>
              <button
                type="button"
                disabled={entry.id < 0 || removing.has(entry.id) || busy}
                onclick={() => void removeEntry(entry)}
              >
                {entry.id < 0 ? 'Booking…' : removing.has(entry.id) ? 'Removing…' : 'Remove'}
              </button>
            </li>
          {/each}
        </ul>
        {#if removalError}<p class="error" role="alert">{removalError}</p>{/if}
      </div>
    {/if}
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
    border: 1px solid var(--muted);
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
    border: 1px solid var(--muted);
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
  .absence .menu {
    display: flex;
    flex-direction: column;
    gap: 2px;
  }
  .absence .menu button {
    padding: 5px 8px;
    border: 0;
    border-radius: 7px;
    background: transparent;
    /* At 12px, muted falls below 4.5:1 on the surface in the dark theme:
       the foreground keeps the options readable, the selected tint and
       shadow still carry the emphasis. */
    color: var(--fg);
    font: inherit;
    font-size: 12px;
    text-align: left;
    cursor: pointer;
  }
  .absence .menu button:hover {
    background: var(--line);
  }
  .absence .menu button.on {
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
  /* The span read's status: full foreground, since the muted hint falls
   * below 4.5:1 at this size on the dark surface. */
  .absence .loading {
    margin: 0;
    font-size: 12.5px;
    color: var(--fg);
  }
  /* Plain amber text on the surface, as the booking dialog's warning:
   * a tint behind 13px text drops below 4.5:1 in the light theme. */
  .absence .warn {
    margin: 0;
    color: var(--warn);
    font-size: 12.5px;
  }
  /* Focused by the form after a removal, so the key user sees where it
   * landed: the week view's accent outline. */
  .absence .warn:focus {
    outline: 2px solid var(--accent);
    outline-offset: 2px;
  }
  .absence .warn p {
    margin: 0;
  }
  .absence .warn ul {
    margin: 6px 0 0;
    padding: 6px 0 0;
    border-top: 1px solid var(--line2);
    list-style: none;
    display: flex;
    flex-direction: column;
    gap: 4px;
  }
  .absence .warn li {
    display: flex;
    align-items: center;
    gap: 8px;
    color: var(--fg);
    font-weight: 400;
  }
  .absence .warn .entry-text {
    flex: 1;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  /* An enabled action, not a disabled one: full-strength text and edge,
   * turning to the danger tone on hover, since it deletes. */
  .absence .warn li button {
    flex: none;
    padding: 2px 8px;
    border: 1px solid color-mix(in srgb, var(--fg) 25%, transparent);
    border-radius: 6px;
    background: color-mix(in srgb, var(--surface) 70%, transparent);
    color: var(--fg);
    font: inherit;
    font-size: 0.92em;
    font-weight: 500;
    cursor: pointer;
  }
  .absence .warn li button:hover:not(:disabled) {
    background: color-mix(in srgb, var(--danger) 10%, transparent);
    border-color: color-mix(in srgb, var(--danger) 55%, transparent);
    color: var(--danger);
  }
  .absence .warn li button:disabled {
    opacity: 0.5;
    cursor: default;
  }
  .absence .warn .error {
    margin-top: 6px;
  }
  .absence .error {
    margin: 0;
    padding: 6px 8px;
    border-radius: 6px;
    background: color-mix(in srgb, var(--danger) 14%, transparent);
    color: var(--danger);
  }
  .absence .actions {
    display: flex;
    justify-content: flex-end;
    gap: 8px;
  }
  /* The app's action idiom (as the booking dialog): a muted border,
   * transparent fill and fg text for both, the primary's border alone in
   * the accent. */
  .absence .actions button {
    padding: 5px 10px;
    border: 1px solid var(--muted);
    border-radius: 8px;
    background: transparent;
    color: var(--fg);
    font: inherit;
    font-size: 12.5px;
    cursor: pointer;
  }
  .absence .actions button:hover {
    background: var(--line);
  }
  .absence .actions button[type='submit'] {
    border-color: var(--accent);
  }
  .absence .actions button:disabled {
    opacity: 0.5;
    cursor: default;
  }
</style>
