<!-- Copyright 2026 hrzlgnm -->
<!-- SPDX-License-Identifier: MIT -->

<!-- Finding a time when the attendees are free (#574): the busy times the
     server answers for each of them, the user's own Events, and the planned
     time across all rows. Next/previous free time searches the loaded week;
     taking one over only fills the popover's form. -->
<script lang="ts">
  import { formatList, t } from '../i18n/i18n.svelte'
  import { untrack } from 'svelte'
  import {
    commands,
    messageOf,
    type AttendeeInput,
    type FreeBusyView,
    type OccurrenceId,
  } from '../contract'
  import type { WallTime } from '../shared/layout'
  import { addDays, wallAt, wallExists, zonedInstant, zonedInstants } from '../shared/layout'
  import Spinner from '../Spinner.svelte'

  const m = $derived(t().calendar.freeBusy)

  let {
    attendees,
    calendarId,
    exclude = null,
    start,
    end,
    zone,
    onclose,
    ontake,
    focusOnOpen = false,
  }: {
    attendees: AttendeeInput[]
    calendarId: number
    /** The Occurrence being planned: its own busy time doesn't count. */
    exclude?: OccurrenceId | null
    /** The planned time, wall clock in `zone`. */
    start: WallTime
    end: WallTime
    zone: string
    onclose: () => void
    /** Takes a found time over into the form; nothing is saved here. */
    ontake: (start: WallTime, end: WallTime) => void
    /** Opened from the palette: take the keyboard into the finder. */
    focusOnOpen?: boolean
  } = $props()

  /** A wall clock as minutes on one absolute scale, so rows and the planned
   * time can be laid out together whatever the zone. */
  const stamp = (wall: string) => {
    const [date, time] = wall.split('T')
    const [year, month, day] = date.split('-').map(Number)
    const [hour, minute] = (time ?? '00:00').split(':').map(Number)
    return Date.UTC(year, month - 1, day, hour, minute) / 60_000
  }
  const wallOf = (at: number) => new Date(at * 60_000).toISOString().slice(0, 16)

  const day = $derived(start.slice(0, 10))
  // A week from the planned time's day: room to look around, inside the
  // core's 31-day cap.
  const from = $derived(`${day}T00:00`)
  const to = $derived(`${addDays(day, 7)}T00:00`)
  /// The timeline is real time, so a fall-back day is an hour wider than
  /// its wall clock suggests; the labels are placed by their instants.
  const instantOf = (wall: string) => Date.parse(zonedInstant(wall, zone)) / 60_000
  const rangeStart = $derived(instantOf(from))
  const rangeEnd = $derived(instantOf(to))
  const total = $derived(rangeEnd - rangeStart)
  // The wall-clock ends of the range, for moving the slot around.
  const wallStart = $derived(stamp(from))
  const wallEnd = $derived(stamp(to))

  let view = $state<FreeBusyView | null>(null)
  let failure = $state<(() => string) | null>(null)
  let loading = $state(false)
  let searchedFor = ''
  const attendeesKey = $derived(attendees.map((one) => `${one.address}/${one.role}`).join('\u0000'))
  const excludeKey = $derived(
    exclude ? `${exclude.calendarId}/${exclude.uid}/${exclude.recurrenceId}` : '',
  )

  // Only the newest request may land: a slow earlier one must not
  // overwrite a newer range or attendee list.
  let request = 0
  async function load() {
    const mine = ++request
    loading = true
    failure = null
    try {
      const answer = await commands.getFreeBusy(calendarId, attendees, from, to, zone, exclude)
      if (mine !== request) return
      view = answer
    } catch (err) {
      if (mine !== request) return
      view = null
      failure = messageOf(err)
    } finally {
      if (mine === request) loading = false
    }
  }

  $effect(() => {
    const key = `${calendarId}|${from}|${zone}|${attendeesKey}|${excludeKey}`
    if (key === searchedFor) return
    searchedFor = key
    void load()
  })

  /** One busy block, as real instants (minutes): across a fall-back the
   * wall clock repeats, so only these are unambiguous. */
  interface Busy {
    from: number
    to: number
  }

  interface Row {
    key: string
    label: string
    detail: string
    required: boolean
    busy: Busy[]
    unknown: string | null
  }

  const minutes = (periods: { startUtc: string; endUtc: string }[]): Busy[] =>
    periods
      .map((one): Busy => ({
        from: Date.parse(one.startUtc) / 60_000,
        to: Date.parse(one.endUtc) / 60_000,
      }))
      .filter((one) => one.to > one.from)

  const rows = $derived.by((): Row[] => {
    if (!view) return []
    const found: Row[] = [
      {
        key: 'me',
        label: m.you,
        detail: m.ownEvents,
        required: true,
        busy: minutes(view.own),
        unknown: null,
      },
    ]
    for (const one of view.attendees) {
      found.push({
        key: one.address,
        label: one.name ?? one.address,
        detail: one.address,
        required: one.required,
        busy: minutes(one.busy),
        unknown: one.unknown ?? null,
      })
    }
    return found
  })

  const fromWall = (at: number) => {
    const [date, time] = wallAt(at * 60_000, zone).split('T')
    return date === day ? time : `${t().common.numericMonthDay(date)} ${time}`
  }
  /** A block in words. When the wall clock repeats, the two readings can
   * be reversed or span less than the real time: say the real length too. */
  const span = ({ from, to }: Busy) => {
    const wallSpan = stamp(wallAt(to * 60_000, zone)) - stamp(wallAt(from * 60_000, zone))
    const length = to - from
    return `${fromWall(from)}–${fromWall(to)}${wallSpan === length ? '' : ` (${m.length(length)})`}`
  }

  /** A row as one sentence: who, and either their busy times or why nothing
   * is known. Never "free" for an unknown. */
  const rowText = (row: Row) =>
    [
      `${row.label} (${row.detail})`,
      row.unknown
        ? row.busy.length
          ? m.busyRestUnknown(formatList(row.busy.map(span)), row.unknown)
          : m.unknown(row.unknown)
        : row.busy.length
          ? m.busy(formatList(row.busy.map(span)))
          : m.free,
    ].join(': ')

  const leftOf = (at: number) => ((at - rangeStart) / total) * 100
  const widthOf = (from: number, to: number) =>
    ((Math.min(to, rangeEnd) - Math.max(from, rangeStart)) / total) * 100
  const position = ({ from, to }: Busy) =>
    `left:${leftOf(from)}%;width:${Math.max(0.2, widthOf(from, to))}%`

  let duration = $state(untrack(() => Math.max(15, stamp(end) - stamp(start))))
  let slot = $state(untrack(() => stamp(start)))
  // A new planned time (the form changed under the finder) re-centres it.
  $effect.pre(() => {
    void start
    void end
    slot = stamp(start)
    duration = Math.max(15, stamp(end) - stamp(start))
  })

  // Known busy time blocks, even from an attendee whose answer is partly
  // unknown; what is unknown can't be checked and so can't block.
  // On the wall clock, the scale the slots are searched on: each block's
  // real length from its wall start keeps a fall-back interval whole.
  // Real instants: across a fall-back the wall clock repeats, so wall
  // minutes alone would understate a block that crosses the change.
  const blocking = $derived(
    rows
      .filter((row) => row.required)
      .flatMap((row) => row.busy.map(({ from, to }): [number, number] => [from, to])),
  )

  const passes = (wall: string) =>
    zonedInstants(wall, zone).map((instant) => Date.parse(instant) / 60_000)

  /** The real spans a slot may occupy: every pass the form could pick for
   * its start and end. */
  const spansOf = (at: number, length: number): [number, number][] => {
    const spans: [number, number][] = []
    for (const from of passes(wallOf(at))) {
      for (const to of passes(wallOf(at + length))) {
        if (to > from) spans.push([from, to])
      }
    }
    return spans
  }

  /** Whether a slot misses every blocking period on every pass the form
   * could use for it. */
  const fits = (at: number, length: number) => {
    const spans = spansOf(at, length)
    return (
      spans.length > 0 &&
      spans.every(
        ([from, to]) => !blocking.some(([busyFrom, busyTo]) => from < busyTo && busyFrom < to),
      )
    )
  }

  let announced = $state('')
  function search(direction: 1 | -1) {
    const step = 15
    // The form refuses off-grid times, so a suggested slot and its length
    // are on the quarter hour - even from an Event that is not.
    const length = Math.ceil(duration / step) * step
    const last = wallEnd - length
    // The nearest grid candidate strictly after (or before) the slot, even
    // from an off-grid kept time: 10:07 looks at 10:15 next, 10:00 back.
    const edge =
      direction > 0 ? Math.floor(slot / step) * step + step : Math.ceil(slot / step) * step - step
    for (let at = edge; at >= wallStart && at <= last; at += direction * step) {
      // A spring-forward gap skips an hour: the form refuses times that
      // never happen, so never suggest one.
      if (
        fits(at, length) &&
        wallExists(wallOf(at), zone) &&
        wallExists(wallOf(at + length), zone)
      ) {
        slot = at
        duration = length
        const unverified = unknown.some((row) => row.required)
        const found = `${clockOf(at)}–${clockOf(at + length)}`
        announced = unverified ? m.possibleTime(found) : m.freeTime(found)
        return
      }
    }
    announced = direction > 0 ? m.noneAfter : m.noneBefore
  }

  const resize = (by: number) => {
    // The form refuses off-grid times: from an off-grid kept start, snap the
    // moved end to the quarter hour in the direction of the change.
    const step = 15
    const end = slot + duration + by
    const snapped = (by < 0 ? Math.floor(end / step) : Math.ceil(end / step)) * step
    // Shrinking never clamps to the week's end: only growing is bounded.
    duration =
      by < 0
        ? Math.max(step, snapped - slot)
        : Math.max(step, Math.min(snapped - slot, wallEnd - slot))
  }

  const unknown = $derived(rows.filter((row) => row.unknown))
  const days = $derived(Array.from({ length: 7 }, (_, i) => addDays(day, i)))

  /** A moment as the timeline words it: the time alone on the planned day,
   * the date too when it is another. */
  const clockOf = (at: number) => {
    const text = wallOf(at)
    return text.slice(0, 10) === day
      ? text.slice(11)
      : `${t().common.numericMonthDay(text.slice(0, 10))} ${text.slice(11)}`
  }
  const slotLabel = $derived(`${clockOf(slot)}–${clockOf(slot + duration)}`)
  // The band shows the first real span the form could use for the slot.
  const band = $derived(
    spansOf(slot, duration)[0] ?? [instantOf(wallOf(slot)), instantOf(wallOf(slot)) + duration],
  )

  // Opened from the palette, the finder is the starting field: take the
  // keyboard into it. Opened from the attendee editor, the button keeps it.
  let section = $state<HTMLElement>()
  $effect(() => {
    if (focusOnOpen) section?.focus()
  })
</script>

<!-- svelte-ignore a11y_no_noninteractive_element_interactions -->
<section
  id="find-a-time"
  class="finder"
  aria-label={m.title}
  bind:this={section}
  tabindex="-1"
  onkeydown={(event) => {
    if (event.key !== 'Escape') return
    // Escape leaves the finder only: the popover form would otherwise
    // close with it and drop the unsaved edits.
    event.stopPropagation()
    event.preventDefault()
    onclose()
  }}
>
  <div class="head">
    <h2>{m.title}</h2>
    <button type="button" class="pill" aria-label={m.close} onclick={onclose}>×</button>
  </div>
  {#if loading}
    <p class="note" role="status"><Spinner size="0.9rem" /> {m.loading}</p>
  {:else if failure}
    <p class="failure" role="alert">{failure()}</p>
  {:else if view}
    {#if view.unavailable}
      <p class="note">{view.unavailable}</p>
    {/if}
    <div class="timeline">
      <div class="axis-row" aria-hidden="true">
        <span class="who-spacer"></span>
        <div class="axis">
          {#each days as one (one)}
            <span style="left:{leftOf(instantOf(`${one}T00:00`))}%">
              {t().common.numericMonthDay(one)}
            </span>
          {/each}
        </div>
      </div>
      {#each rows as row (row.key)}
        <div
          class={['row', { unknown: !!row.unknown, optional: !row.required }]}
          role="group"
          aria-label={rowText(row)}
        >
          <span class="who" title={`${row.label} (${row.detail})`}>
            {row.label}{row.required ? '' : ' (optional)'}
          </span>
          <span class="track">
            {#if row.unknown}
              <span class="question" aria-hidden="true">?</span>
            {/if}
            {#each row.busy as busy (busy.from)}
              <span class="busy" style={position(busy)} title={span(busy)}></span>
            {/each}
          </span>
        </div>
      {/each}
      <div class="slot" aria-hidden="true">
        <span
          class="slot-band"
          style="--left:{leftOf(band[0])}%;--width:{widthOf(band[0], band[1])}%"
        ></span>
      </div>
    </div>
    <div class="actions">
      <button type="button" class="pill" onclick={() => search(-1)}>{m.previous}</button>
      <button type="button" class="pill" onclick={() => search(1)}>{m.next}</button>
      <button type="button" class="pill" disabled={duration <= 15} onclick={() => resize(-15)}>
        {m.shorter}
      </button>
      <button
        type="button"
        class="pill"
        disabled={slot + duration >= wallEnd}
        onclick={() => resize(15)}
      >
        {m.longer}
      </button>
      <button
        type="button"
        class="pill chosen"
        onclick={() => ontake(wallOf(slot), wallOf(slot + duration))}
      >
        {m.use(slotLabel)}
      </button>
    </div>
    {#if announced}
      <p class="note" role="status">{announced}</p>
    {/if}
    <details class="as-text">
      <summary>{m.asText}</summary>
      <ul>
        {#each rows as row (row.key)}
          <li>{rowText(row)}</li>
        {/each}
      </ul>
    </details>
    {#if unknown.length}
      <p class="note">
        {m.unknownNote(unknown.map((row) => `${row.label}: ${row.unknown}`).join('; '))}
      </p>
    {/if}
    <p class="note">
      {m.note(zone)}
    </p>
  {/if}
</section>

<style>
  .finder {
    border-top: 1px solid var(--line);
    margin-top: 0.5rem;
    padding-top: 0.5rem;
  }
  .finder:focus-visible {
    border-radius: 4px;
    outline: 2px solid var(--accent);
    outline-offset: 2px;
  }
  .head {
    align-items: center;
    display: flex;
    justify-content: space-between;
  }
  h2 {
    font-size: 0.9rem;
    margin: 0;
  }
  .timeline {
    position: relative;
  }
  /* The axis and the planned band line up with the tracks, past the name
   * column every row shares. The spacer shares the name column's flex so
   * both shrink together on a narrow popover. */
  .axis-row {
    display: flex;
    gap: 0.4rem;
  }
  .who-spacer {
    flex: 0 1 7rem;
    min-width: 3.5rem;
  }
  .axis {
    flex: 1;
    height: 1.1rem;
    position: relative;
  }
  .axis span {
    font-size: 0.7rem;
    position: absolute;
    transform: translateX(-50%);
  }
  .row {
    align-items: center;
    display: flex;
    gap: 0.4rem;
    height: 1.5rem;
  }
  .who {
    flex: 0 1 7rem;
    font-size: 0.75rem;
    min-width: 3.5rem;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .track {
    background: var(--surface);
    /* The control's own border, not a divider: the track's extent must be
     * perceivable on the same-coloured surface (ADR 0014). */
    border: 1px solid var(--muted);
    border-radius: 3px;
    flex: 1;
    height: 0.9rem;
    position: relative;
  }
  .busy {
    background: var(--accent);
    border-radius: 2px;
    bottom: 1px;
    position: absolute;
    top: 1px;
  }
  /* Optional attendees still show their busy time, told apart by a hatch
   * rather than by a weaker contrast (ADR 0014). */
  .row.optional .busy {
    background: repeating-linear-gradient(
      45deg,
      var(--accent),
      var(--accent) 2px,
      transparent 2px,
      transparent 4px
    );
  }
  .row.unknown .track {
    background: repeating-linear-gradient(
      45deg,
      transparent,
      transparent 4px,
      var(--muted) 4px,
      var(--muted) 6px
    );
  }
  .question {
    font-size: 0.7rem;
    left: 0.3rem;
    position: absolute;
    top: 0;
  }
  .slot {
    bottom: 0;
    left: 7.4rem;
    pointer-events: none;
    position: absolute;
    right: 0;
    top: 1.1rem;
  }
  .slot-band {
    border: 2px solid var(--accent);
    border-radius: 3px;
    bottom: 0;
    left: var(--left);
    position: absolute;
    top: 0;
    width: var(--width);
  }
  .actions {
    display: flex;
    flex-wrap: wrap;
    gap: 0.4rem;
    margin-top: 0.4rem;
  }
  .as-text {
    font-size: 12.5px;
    margin: 0.4rem 0;
  }
  .as-text ul {
    margin: 0.2rem 0;
    padding-left: 1.1rem;
  }
  /* Readable text, not secondary decoration: --muted misses AA on the dark
   * surface (ADR 0014). */
  .note {
    color: var(--fg);
    font-size: 12.5px;
  }
  .failure {
    color: var(--danger);
    font-size: 12.5px;
  }
</style>
