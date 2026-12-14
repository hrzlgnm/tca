<!-- Copyright 2026 hrzlgnm -->
<!-- SPDX-License-Identifier: MIT -->

<!-- The week view (ADR 0008, variant C): the grid owns the window, with no
     sidebar. Today's column is wider and weekends narrower; overlapping
     Occurrences stack as floating cards. Navigation lives in a command
     palette and a mini-month popover. -->
<script lang="ts">
  import { onMount, untrack } from 'svelte'
  import { backOut, cubicOut } from 'svelte/easing'
  import { fade, fly, scale } from 'svelte/transition'
  import {
    apiError,
    CoreEvent,
    getRange,
    listCalendars,
    onCoreEvent,
    syncNow,
    type CalendarView,
    type OccurrenceView,
  } from '../api'
  import {
    addDays,
    cardBox,
    calendarColor,
    clockText,
    columns,
    isoWeek,
    MIN_CARD_HOURS,
    monthGrid,
    placeAllDay,
    placeTimed,
    wallClock,
    weekDays,
    type IsoDate,
  } from './layout'
  import Palette, { type Command } from './Palette.svelte'
  import { currentTheme, toggleTheme } from '../theme'

  let {
    zone,
    paused = false,
    syncRequests = 0,
    onaccounts,
  }: {
    zone: string
    /** Another screen (Accounts) is on top: keys are its own. */
    paused?: boolean
    /** Each increase asks for one "Sync now". */
    syncRequests?: number
    /** Opens Account setup, from the palette. */
    onaccounts?: () => void
  } = $props()

  const HOUR = 60

  let now = $state(Date.now())
  const today = $derived(wallClock(now, zone).day)
  // A day of the week shown: this week's at first.
  let anchor = $state(untrack(() => today))
  const days = $derived(weekDays(anchor))
  const cols = $derived(columns(days, today))

  let calendars = $state<CalendarView[]>([])
  let occurrences = $state<OccurrenceView[]>([])
  let error = $state<string | null>(null)

  const colorOf = $derived(
    new Map(calendars.map((calendar, index) => [calendar.id, calendarColor(index)])),
  )
  const cards = $derived(placeTimed(occurrences, days, zone))
  const bars = $derived(placeAllDay(occurrences, days))
  const allDayRows = $derived(Math.max(1, ...bars.map((bar) => bar.row + 1)))
  const nowAt = $derived(wallClock(now, zone))

  // Loads can finish out of order; only the newest may show.
  let loads = 0
  async function load() {
    const current = ++loads
    const week = days
    try {
      const listed = await listCalendars()
      const range = await getRange({
        fromDate: week[0],
        toDate: week[6],
        calendarIds: listed.map((calendar) => calendar.id),
        displayZone: zone,
        includeTimeEntries: false,
      })
      if (current !== loads) return
      calendars = listed
      occurrences = range.occurrences
      error = null
    } catch (err) {
      if (current === loads) error = apiError(err).message
    }
  }

  $effect(() => {
    void days
    load()
  })

  // English UI, day-month order and 24-hour times, as the prototype had.
  /** An Occurrence's identity as one string, for keyed lists. */
  const key = ({ id }: OccurrenceView) => `${id.calendarId}/${id.uid}/${id.recurrenceId ?? ''}`

  const date = (day: IsoDate, options: Intl.DateTimeFormatOptions) =>
    new Date(`${day}T00:00:00Z`).toLocaleDateString('en-GB', { timeZone: 'UTC', ...options })

  // The mini-month: open, and which month it shows (any day of it).
  let picking = $state(false)
  let pickMonth = $state<IsoDate>('')
  const pickDays = $derived(monthGrid(pickMonth || days[3]))
  function togglePicker() {
    pickMonth = days[3]
    picking = !picking
  }
  // Focus starts on today, or on the shown week's Monday when today is
  // in another month.
  const focusStart = (day: IsoDate) => (button: HTMLButtonElement) => {
    if (day === (pickDays.includes(today) ? today : days[0])) button.focus()
  }

  // A click anywhere but the popover and its title closes it.
  function onclick(event: MouseEvent) {
    if (!picking || !(event.target instanceof Element)) return
    if (!event.target.closest('.mm, .month')) picking = false
  }

  function pickWeek(day: IsoDate) {
    anchor = day
    picking = false
  }
  const shiftMonth = (months: number) => {
    const [year, month] = (pickMonth || days[3]).split('-').map(Number)
    const index = year * 12 + month - 1 + months
    pickMonth = `${Math.floor(index / 12)}-${String((index % 12) + 1).padStart(2, '0')}-01`
  }

  let scroller = $state<HTMLDivElement>()

  const go = (weeks: number) => (anchor = addDays(anchor, weeks * 7))
  const goToday = () => (anchor = today)

  /** Whether a key press is for a text field rather than a shortcut. */
  const typing = (target: EventTarget | null) =>
    target instanceof HTMLElement &&
    (target.isContentEditable || ['INPUT', 'TEXTAREA', 'SELECT'].includes(target.tagName))

  let theme = $state(currentTheme())
  const switchTheme = () => (theme = toggleTheme())

  let palette = $state(false)
  function openPalette() {
    picking = false
    palette = true
  }
  const commands = $derived<Command[]>([
    { label: 'Go to today', key: 't', run: goToday },
    { label: 'Next week', key: 'l', run: () => go(1) },
    { label: 'Previous week', key: 'h', run: () => go(-1) },
    { label: 'Pick a week…', key: 'm', run: togglePicker },
    { label: `Switch to ${theme === 'dark' ? 'light' : 'dark'} theme`, key: 'd', run: switchTheme },
    { label: 'Sync now', run: () => sync() },
    ...(onaccounts ? [{ label: 'Accounts…', run: onaccounts }] : []),
  ])

  let syncState = $state('')
  async function sync() {
    syncState = 'Syncing…'
    try {
      const outcomes = await syncNow()
      // Another sync was already running; its end reports.
      if (!outcomes) return
      const needLogin = outcomes.filter((one) => one.outcome === 'needsLogin').length
      const failed = outcomes.find((one) => one.outcome === 'failed')
      syncState = failed
        ? `Sync failed: ${failed.message}`
        : needLogin
          ? `${needLogin} ${needLogin === 1 ? 'Account needs' : 'Accounts need'} login`
          : 'Synced'
    } catch (err) {
      syncState = `Sync failed: ${apiError(err).message}`
    }
  }

  $effect(() => {
    if (syncRequests > 0) sync()
  })

  function onkeydown(event: KeyboardEvent) {
    if (paused || palette || typing(event.target)) return
    if ((event.ctrlKey || event.metaKey) && event.key.toLowerCase() === 'k') {
      event.preventDefault()
      openPalette()
      return
    }
    if (event.key === 'Escape' && picking) {
      picking = false
      return
    }
    if (event.ctrlKey || event.metaKey || event.altKey) return
    const run =
      event.key === '/' ? openPalette : commands.find((command) => command.key === event.key)?.run
    if (!run) return
    event.preventDefault()
    run()
  }

  onMount(() => {
    if (scroller) scroller.scrollTop = HOUR * 7.5
    const tick = setInterval(() => (now = Date.now()), 30_000)
    const stop = onCoreEvent(CoreEvent.calendarChanged, () => load())
    return () => {
      clearInterval(tick)
      stop.then((unlisten) => unlisten())
    }
  })
</script>

<svelte:window {onkeydown} {onclick} />

<div class="week">
  <header>
    <button class="month" aria-expanded={picking} aria-haspopup="dialog" onclick={togglePicker}>
      {date(days[3], { month: 'long' })}
      <span class="sub">{days[3].slice(0, 4)} · W{isoWeek(days[0])}</span>
      <span class="caret" class:open={picking} aria-hidden="true">⌄</span>
    </button>
    {#if picking}
      <div
        class="mm"
        role="dialog"
        aria-label="Pick a week"
        transition:scale={{ start: 0.96, duration: 160, easing: cubicOut }}
      >
        <div class="mmhead">
          <button aria-label="Previous month" onclick={() => shiftMonth(-1)}>‹</button>
          <span>{date(pickDays[15], { month: 'long', year: 'numeric' })}</span>
          <button aria-label="Next month" onclick={() => shiftMonth(1)}>›</button>
        </div>
        {#each ['M', 'T', 'W', 'T', 'F', 'S', 'S'] as initial, i (i)}
          <span class="dow" aria-hidden="true">{initial}</span>
        {/each}
        {#each pickDays as day (day)}
          <button
            class="mmd"
            class:other={day.slice(0, 7) !== pickDays[15].slice(0, 7)}
            class:inweek={days.includes(day)}
            class:today={day === today}
            aria-label={date(day, {
              weekday: 'long',
              day: 'numeric',
              month: 'long',
              year: 'numeric',
            })}
            aria-current={day === today ? 'date' : undefined}
            {@attach focusStart(day)}
            onclick={() => pickWeek(day)}
          >
            {+day.slice(8)}
          </button>
        {/each}
      </div>
    {/if}
    <ul class="legend" aria-label="Calendars">
      {#each calendars as calendar (calendar.id)}
        <li style="--c:{colorOf.get(calendar.id)}">{calendar.name}</li>
      {/each}
    </ul>
    <span class="sync" role="status">{syncState}</span>
    <button class="cmd" onclick={openPalette}><kbd>Ctrl K</kbd> Commands</button>
  </header>

  {#if error}<p class="error" role="alert">{error}</p>{/if}

  <div class="heads" role="row">
    <div class="gutter"></div>
    <div class="hrow">
      {#each cols as column, i (i)}
        <div
          class="head"
          class:today={column.day === today}
          role="columnheader"
          aria-current={column.day === today ? 'date' : undefined}
          style="left:{column.left}%; width:{column.width}%"
        >
          <span class="num">{+column.day.slice(8)}</span>
          <span class="dn">
            {date(column.day, { weekday: column.day === today ? 'long' : 'short' })}
          </span>
        </div>
      {/each}
    </div>
  </div>

  <div class="allday">
    <div class="gutter"></div>
    <div class="adrow" style="height:{allDayRows * 24 + 8}px">
      {#each bars as bar (key(bar.occurrence) + '/all-day')}
        {@const first = cols[bar.first]}
        {@const last = cols[bar.first + bar.span - 1]}
        <article
          class="ad"
          aria-label="{bar.occurrence.title}, all day"
          style="left:calc({first.left}% + 3px); width:calc({last.left +
            last.width -
            first.left}% - 6px); top:{bar.row * 24 + 4}px; --c:{colorOf.get(
            bar.occurrence.id.calendarId,
          )}"
        >
          {bar.occurrence.title}
        </article>
      {/each}
    </div>
  </div>

  <div class="scroll" bind:this={scroller}>
    <div class="body">
      <div class="gutter hours" aria-hidden="true">
        {#each { length: 24 } as _, hour (hour)}
          <span style="top:{hour * HOUR}px">{hour ? clockText(hour) : ''}</span>
        {/each}
      </div>
      <div class="grid" style="height:{24 * HOUR}px; --hour:{HOUR}px">
        <!-- Columns are kept across weeks, so their widths slide. -->
        {#each cols as column, i (i)}
          <div
            class="col"
            class:today={column.day === today}
            style="left:{column.left}%; width:{column.width}%"
          ></div>
        {/each}
        {#key days[0]}
          <div class="cards" in:fade={{ duration: 120 }}>
            {#each cards as card, i (`${key(card.occurrence)}/${card.day}`)}
              {@const box = cardBox(card, cols[card.day])}
              {@const from = clockText(card.start)}
              {@const to = clockText(card.end)}
              <article
                class="ev"
                class:stacked={card.lane > 0 && card.lanes === 2}
                class:short={card.end - card.start < 0.5}
                class:pending={card.occurrence.pending}
                class:conflict={card.occurrence.conflict}
                aria-label="{card.occurrence.title}, {from}–{to}"
                title={card.occurrence.conflict
                  ? 'Not synced: a Conflict waits for you'
                  : card.occurrence.pending
                    ? 'Not synced yet'
                    : undefined}
                style="top:{card.start * HOUR + 1}px; height:{Math.max(
                  card.end - card.start,
                  MIN_CARD_HOURS,
                ) *
                  HOUR -
                  3}px; left:calc({box.left}% + 3px); width:calc({box.width}% - 6px); z-index:{card.lane +
                  1}; --c:{colorOf.get(card.occurrence.id.calendarId)}"
                in:fly={{ y: 10, duration: 260, delay: Math.min(i, 30) * 10, easing: backOut }}
              >
                <div class="t">{card.occurrence.title}</div>
                {#if card.end - card.start >= 0.75}
                  <div class="m">{from} – {to}</div>
                {/if}
              </article>
            {/each}
          </div>
        {/key}
        {#if days.includes(nowAt.day)}
          {@const column = cols[days.indexOf(nowAt.day)]}
          <div class="nowall" style="top:{nowAt.hours * HOUR}px"></div>
          <div
            class="now"
            style="top:{nowAt.hours * HOUR}px; left:{column.left}%; width:{column.width}%"
          >
            <span>{clockText(nowAt.hours)}</span>
          </div>
        {/if}
      </div>
    </div>
  </div>

  {#if palette}
    <Palette {commands} onclose={() => (palette = false)} />
  {/if}
</div>

<style>
  .week {
    height: 100vh;
    display: flex;
    flex-direction: column;
    position: relative;
  }
  button {
    all: unset;
    cursor: pointer;
  }
  button:focus-visible {
    outline: 2px solid var(--accent);
    outline-offset: 2px;
    border-radius: 6px;
  }

  header {
    display: flex;
    align-items: center;
    gap: 20px;
    padding: 18px 24px 6px;
    position: relative;
  }
  .month {
    flex: none;
    white-space: nowrap;
    font-size: 30px;
    font-weight: 650;
    letter-spacing: -0.035em;
    display: flex;
    align-items: baseline;
    gap: 10px;
  }
  .sub {
    font-size: 13px;
    font-weight: 500;
    letter-spacing: 0;
    color: var(--muted);
    font-variant-numeric: tabular-nums;
  }
  .caret {
    font-size: 16px;
    color: var(--muted);
    transition: transform 0.2s;
  }
  .caret.open {
    transform: rotate(180deg);
  }
  .mm {
    position: absolute;
    top: 64px;
    left: 20px;
    z-index: 50;
    display: grid;
    grid-template-columns: repeat(7, 32px);
    gap: 2px;
    padding: 12px;
    background: var(--surface);
    border: 1px solid var(--line2);
    border-radius: 14px;
    box-shadow: 0 20px 50px rgb(0 0 0 / 0.18);
    transform-origin: top left;
  }
  .mmhead {
    grid-column: 1 / -1;
    display: flex;
    justify-content: space-between;
    align-items: center;
    padding: 0 4px 8px;
    font-weight: 600;
  }
  .mmhead button {
    padding: 0 8px;
    color: var(--muted);
    font-size: 16px;
  }
  .dow {
    text-align: center;
    color: var(--muted);
    font-size: 10.5px;
    padding-bottom: 4px;
  }
  .mmd {
    height: 30px;
    display: grid;
    place-items: center;
    border-radius: 8px;
    font-variant-numeric: tabular-nums;
    font-size: 12.5px;
  }
  .mmd:hover {
    background: var(--line2);
  }
  .mmd.other {
    color: var(--muted);
    opacity: 0.5;
  }
  .mmd.inweek {
    background: var(--todaybg);
    color: var(--accent);
  }
  .mmd.today {
    background: var(--accent);
    color: #fff;
    font-weight: 600;
  }
  /* A narrow window shortens Calendar names rather than wrapping them. */
  .legend {
    display: flex;
    min-width: 0;
    overflow: hidden;
    gap: 14px;
    font-size: 12px;
    color: var(--muted);
    list-style: none;
    margin: 0;
    padding: 0;
  }
  .legend li {
    min-width: 0;
    white-space: nowrap;
    overflow: hidden;
    text-overflow: ellipsis;
  }
  .legend li::before {
    content: '';
    display: inline-block;
    width: 7px;
    height: 7px;
    border-radius: 50%;
    background: var(--c);
    margin-right: 6px;
    vertical-align: 1px;
  }
  .sync {
    margin-left: auto;
    white-space: nowrap;
    font-size: 12px;
    color: var(--muted);
  }
  .cmd {
    flex: none;
    white-space: nowrap;
    display: flex;
    align-items: center;
    gap: 8px;
    color: var(--muted);
    font-size: 12px;
    padding: 6px 10px;
    border-radius: 9px;
    border: 1px solid var(--line2);
  }
  .cmd:hover {
    color: var(--fg);
    background: var(--surface);
  }
  kbd {
    font:
      500 10.5px var(--font),
      ui-monospace,
      monospace;
    padding: 2px 5px;
    border-radius: 5px;
    border: 1px solid var(--line2);
    color: var(--muted);
  }
  .error {
    margin: 0 24px;
    color: #d9473f;
  }

  .heads,
  .allday {
    display: flex;
    padding-right: 6px;
  }
  .gutter {
    width: 58px;
    flex: none;
  }
  .hrow,
  .adrow {
    flex: 1;
    position: relative;
  }
  .hrow {
    height: 52px;
  }
  .head {
    position: absolute;
    top: 0;
    bottom: 0;
    display: flex;
    align-items: baseline;
    gap: 8px;
    padding: 12px 10px 0;
    box-sizing: border-box;
    transition:
      left 0.25s,
      width 0.25s;
  }
  .num {
    font-size: 22px;
    font-weight: 600;
    letter-spacing: -0.03em;
    font-variant-numeric: tabular-nums;
  }
  .dn {
    white-space: nowrap;
    color: var(--muted);
    font-size: 12px;
  }
  .head.today .num {
    color: var(--accent);
  }
  .head.today .dn {
    color: var(--fg);
    font-weight: 500;
  }
  .adrow {
    border-bottom: 1px solid var(--line2);
  }
  /* Filled like the Event cards, so a bar reads as an Event, not a tab. */
  .ad {
    position: absolute;
    height: 21px;
    padding: 0 9px;
    box-sizing: border-box;
    line-height: 19px;
    font-size: 11.5px;
    font-weight: 600;
    border-radius: 99px;
    background: color-mix(in srgb, var(--c) 26%, var(--surface));
    color: color-mix(in srgb, var(--c) 30%, var(--fg));
    border: 1px solid color-mix(in srgb, var(--c) 50%, transparent);
    white-space: nowrap;
    overflow: hidden;
    text-overflow: ellipsis;
  }

  .scroll {
    flex: 1;
    overflow-y: auto;
  }
  .scroll::-webkit-scrollbar {
    width: 6px;
  }
  .scroll::-webkit-scrollbar-thumb {
    background: var(--line2);
    border-radius: 3px;
  }
  .body {
    display: flex;
  }
  .hours {
    position: relative;
  }
  .hours span {
    position: absolute;
    right: 10px;
    transform: translateY(-50%);
    font-size: 10.5px;
    color: var(--muted);
    font-variant-numeric: tabular-nums;
  }
  .grid {
    flex: 1;
    position: relative;
    background: repeating-linear-gradient(
      to bottom,
      var(--line2) 0 1px,
      transparent 1px var(--hour)
    );
  }
  .col {
    position: absolute;
    top: 0;
    bottom: 0;
    border-left: 1px solid var(--line);
    transition:
      left 0.25s,
      width 0.25s;
  }
  .cards {
    position: absolute;
    inset: 0;
  }
  .col.today {
    background: var(--todaybg);
  }

  .ev {
    position: absolute;
    overflow: hidden;
    box-sizing: border-box;
    border-radius: 10px;
    padding: 5px 9px;
    user-select: none;
    background: color-mix(in srgb, var(--c) 14%, var(--surface));
    border: 1px solid color-mix(in srgb, var(--c) 30%, transparent);
    color: color-mix(in srgb, var(--c) 45%, var(--fg));
    transition:
      transform 0.18s,
      box-shadow 0.18s;
  }
  .ev.short {
    padding: 0 9px;
    display: flex;
    align-items: center;
  }
  .ev.short .t {
    font-size: 11px;
  }
  .ev.stacked {
    box-shadow: -6px 0 14px -6px rgb(0 0 0 / 0.25);
  }
  .ev:hover {
    transform: translateY(-1px);
    box-shadow: 0 6px 16px rgb(0 0 0 / 0.12);
  }
  .ev.pending::after,
  .ev.conflict::after {
    content: '';
    position: absolute;
    top: 6px;
    right: 6px;
    width: 6px;
    height: 6px;
    border-radius: 50%;
    background: var(--muted);
  }
  .ev.conflict {
    border-color: #d9473f;
  }
  .ev.conflict::after {
    background: #d9473f;
  }
  .t {
    font-weight: 600;
    font-size: 12.5px;
    line-height: 1.25;
    letter-spacing: -0.01em;
    white-space: nowrap;
    overflow: hidden;
    text-overflow: ellipsis;
    color: color-mix(in srgb, var(--c) 30%, var(--fg));
  }
  .m {
    white-space: nowrap;
    overflow: hidden;
    text-overflow: ellipsis;
    font-size: 11px;
    color: var(--muted);
    font-variant-numeric: tabular-nums;
    margin-top: 1px;
  }
  .nowall {
    position: absolute;
    left: 0;
    right: 0;
    height: 1px;
    background: color-mix(in srgb, var(--accent) 30%, transparent);
    pointer-events: none;
    z-index: 30;
  }
  .now {
    position: absolute;
    height: 2px;
    margin-top: -0.5px;
    background: var(--accent);
    box-shadow: 0 0 12px var(--accent);
    pointer-events: none;
    z-index: 31;
    border-radius: 2px;
  }
  .now span {
    position: absolute;
    right: 4px;
    top: -18px;
    font-size: 10px;
    font-weight: 600;
    color: var(--accent);
    font-variant-numeric: tabular-nums;
  }
</style>
