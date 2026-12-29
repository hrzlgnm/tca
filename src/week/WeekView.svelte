<!-- Copyright 2026 hrzlgnm -->
<!-- SPDX-License-Identifier: MIT -->

<!-- The week view (ADR 0008, variant C): the grid owns the window, with no
     sidebar. Today's column is wider and weekends narrower; overlapping
     Occurrences stack as floating cards. Navigation lives in a command
     palette and a mini-month popover.

     Editing (decision #12): a click or Tab selects an Event and the status
     line names its keys; Enter or a click opens its popover, the only
     form. Dragging on the grid creates, dragging a card moves or resizes
     it, and Alt+arrows nudge the selection. A Series asks the scope after
     a save or a delete; it can't be moved until Series editing (#37).
     Every change reports its result without a recovery action. -->
<script lang="ts">
  import { formatDay, formatNumber, t } from '../i18n/i18n.svelte'
  import { onDestroy, onMount, tick, untrack } from 'svelte'
  import type { AccountsFocus } from '../Accounts.svelte'
  import type { SettingsTab } from '../Settings.svelte'
  import { backOut, cubicOut } from 'svelte/easing'
  import { fade, fly, scale } from 'svelte/transition'
  import {
    commands,
    apiError,
    messageOf,
    events,
    idleSyncActivity,
    onCoreEvent,
    timeEntrySnapshot,
    type AbsenceView,
    type ApiError,
    type CalendarView,
    type CategoryColorView,
    type EventFields,
    type MutationResult,
    type NewEvent,
    type OccurrenceDetail,
    type OccurrenceId,
    type InvitationChange,
    type NonbusinessDayView,
    type TargetHoursView,
    type OccurrenceView,
    type OpenedIcs,
    type ReminderView,
    type Partstat,
    type TimeTrackingRangeView,
    type Scope,
    type SyncOutcome,
    type SyncActivity,
    type TimeEntryView,
    type TimeTrackerStatus,
    type Booked,
    type Choice,
    type EntryEdit,
    type EventClass,
    type EventTransparency,
    type UndoState,
  } from '../contract'
  import { datedInWeek, timeTrackingRange } from '../time-tracking/range'
  import {
    addDays,
    clockText,
    columns,
    isWeekendDay,
    localeWeekRule,
    MIN_CARD_HOURS,
    monthGrid,
    resolveWeekRule,
    shiftWall,
    splitWall,
    shownWeekTitle,
    wallAt,
    wallClock,
    wallMinutes,
    wallTime,
    weekday,
    weekDays,
    weekStartChoice,
    zonedInstant,
    type IsoDate,
    type WallTime,
    type WeekRule,
    type WeekStartChoice,
  } from '../shared/layout'
  import { placeAllDay } from './all-day'
  import { cardBox, placeTimed, touchesDays } from '../calendar/placement'
  import { timeCustomerColorHex } from '../time-tracking/colors'
  import EventPopover, { type Draft, type Saved } from '../calendar/EventPopover.svelte'
  import { readOnlyReason as whyReadOnly } from '../calendar/explain'
  import {
    LANE_SHARE,
    dayTotals,
    duration,
    laneBox,
    moveEntry,
    placeRuns,
    resizeEdge,
    resizeEntry,
    squeezed,
    weekSummary,
    type LaneRun,
    type ResizeEdge,
  } from '../time-tracking/lane'
  import AbsenceDialog from '../time-tracking/AbsenceDialog.svelte'
  import { nonbusinessMarks } from '../time-tracking/nonbusiness'
  import {
    absenceIsSick,
    absenceSpanText,
    absenceStatusText,
    absenceTypeLabel,
    blockedDays,
    blockingAbsence,
    bookedAbsenceText,
  } from '../time-tracking/absence'
  import { motion } from '../shared/motion'
  import Palette, { type Command } from './Palette.svelte'
  import ShortcutsHelp from './ShortcutsHelp.svelte'
  import Popover from '../shared/Popover.svelte'
  import { parseQuick } from '../calendar/quick'
  import { startingReminders } from '../calendar/default-reminder'
  import { CLASS_ICON, classMark } from '../calendar/event-class'
  import { TRANSPARENCY_ICON, transparencyMark } from '../calendar/event-transparency'
  import { calendarEntry, leadingCategory } from '../calendar/trackable'
  import {
    mdiAccountMultiple,
    mdiAirplaneTakeoff,
    mdiAlarm,
    mdiArrowLeft,
    mdiArrowRight,
    mdiBellOutline,
    mdiCalendar,
    mdiCalendarClock,
    mdiCalendarPlus,
    mdiCalendarWeek,
    mdiClockOutline,
    mdiClockPlus,
    mdiCog,
    mdiContentCopy,
    mdiContentPaste,
    mdiDelete,
    mdiEye,
    mdiEyeOff,
    mdiFileImport,
    mdiInformationOutline,
    mdiKeyboardOutline,
    mdiLock,
    mdiCalendarToday,
    mdiPencil,
    mdiPlus,
    mdiPower,
    mdiSync,
    mdiViewSequential,
    mdiWeatherNight,
    mdiWeatherSunny,
    mdiRedo,
    mdiRestart,
    mdiUndo,
    mdiUpdate,
  } from '@mdi/js'
  import Icon from '../Icon.svelte'
  import Billable from '../time-tracking/Billable.svelte'
  import ScopePrompt from '../calendar/ScopePrompt.svelte'
  import ImportDialog from '../calendar/ImportDialog.svelte'
  import Spinner from '../Spinner.svelte'
  import {
    bookedText,
    choiceOfEntry,
    createChoiceCache,
    editLockFor,
    entryReadOnlyReason,
    entryReadOnlyText,
    overlapText,
    type CoveredOutcome,
    type PendingFailure,
    type RequestedEntry,
    type TrackTarget,
  } from '../time-tracking/track'
  import { createDetailReader } from '../calendar/detail-read'
  import { createEntryWrites } from '../time-tracking/entry-writes'
  import { calendarRange } from '../calendar/range'
  import { createRangeLoader } from '../shared/range-load'
  import TrackDialog from '../time-tracking/TrackDialog.svelte'
  import { currentTheme, toggleTheme } from '../theme'
  import '../shared/key-badge.css'
  import { TOAST_MS } from '../shared/toast'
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
  import { offerText, outcomeText } from './undo-text'

  const m = $derived(t().week)

  let {
    zone,
    paused = false,
    onsettings,
    onabout,
    oncheckforupdates,
    updateBusy = false,
    onrestart,
    localeRule: pinnedRule,
  }: {
    zone: string
    /** Another screen (Settings, About) is on top: keys are its own. */
    paused?: boolean
    /** Opens Settings on a tab, from the palette; `subscribe` lands on the
     * Subscription form. */
    onsettings?: (anchor: Element | null, tab: SettingsTab, focus?: AccountsFocus) => void
    /** Opens the About dialog, from the palette. */
    onabout?: (anchor: Element | null) => void
    /** Looks for a newer tca, from the palette; absent where the install
     * leaves updates to pacman. */
    oncheckforupdates?: () => void
    /** An update is being looked for or installed: no new check. */
    updateBusy?: boolean
    /** Restarts tca, from the palette; absent until pacman replaced it. */
    onrestart?: () => void
    /** The locale's week rule; tests pin one instead. */
    localeRule?: WeekRule
  } = $props()

  /** Follows the interface's language. */
  const localeRule = $derived(pinnedRule ?? localeWeekRule())

  /** The working day the view opens on and fits on screen. */
  const DAY_FROM = 8
  const DAY_TO = 18
  /** The scroller's height, for fitting the working day. */
  let viewHeight = $state(0)
  /** Pixels per hour: the working day fills the view, never below 60
   * (whole pixels, so the hour lines stay crisp). */
  const HOUR = $derived(Math.max(60, Math.floor(viewHeight / (DAY_TO - DAY_FROM))))

  // The week rule: the active locale's, with the first day overridable
  // from the palette and remembered across starts (ADR 0007: view state
  // stays in the frontend). The weekend always stays the locale's.
  const WEEK_START_KEY = 'tca.weekStart'
  let weekStart = $state<WeekStartChoice>(savedWeekStart())
  const weekRule = $derived(resolveWeekRule(localeRule, weekStart))
  /** Which list the palette shows: the commands, the week-start choices,
   *  or a tapped summary notification's Reminders (#370). */
  let paletteList = $state<'commands' | 'weekStarts' | 'reminders'>('commands')
  /** The last tapped summary's Reminders not yet snoozed, each to open or
   *  snooze; kept after one is opened, so the rest stay reachable. */
  let listedReminders = $state<ReminderView[]>([])
  /** Counts palette openings and closings, so an answer that arrives
   *  late (a summary lookup, a Snooze) never takes over a newer one. */
  let paletteSession = $state(0)
  function savedWeekStart(): WeekStartChoice {
    try {
      return weekStartChoice(localStorage.getItem(WEEK_START_KEY))
    } catch {
      // Storage refused: follow the locale.
      return 'auto'
    }
  }
  function setWeekStart(choice: WeekStartChoice) {
    weekStart = choice
    paletteList = 'commands'
    try {
      localStorage.setItem(WEEK_START_KEY, choice)
    } catch {
      // Storage refused: the choice lasts for this run.
    }
  }

  let now = $state(Date.now())
  const today = $derived(wallClock(now, zone).day)
  // A day of the week shown: this week's at first.
  let anchor = $state(untrack(() => today))
  // When today moves on (past midnight, or a new Display zone), a view
  // showing today's week moves along; one showing another week stays.
  let lastToday = untrack(() => today)
  $effect(() => {
    const current = today
    untrack(() => {
      if (current === lastToday) return
      if (weekDays(lastToday, weekRule).includes(anchor)) anchor = current
      lastToday = current
    })
  })
  const days = $derived(weekDays(anchor, weekRule))

  // Whether the locale weekend days are drawn (`Shift+W`), remembered
  // across starts. Hiding them is presentation only: the full week is
  // still fetched, so Reminders and sync don't see the option.
  const WEEKEND_KEY = 'tca.showWeekend'
  let weekendPreference = $state(savedWeekend())
  function savedWeekend() {
    try {
      return localStorage.getItem(WEEKEND_KEY) !== 'false'
    } catch {
      // Storage refused: the weekend shows.
      return true
    }
  }
  /** A weekend shown for this week only, unsaved (openOccurrence). */
  let weekendRevealed = $state(false)
  const weekStartDay = $derived(days[0])
  $effect(() => {
    // A new visible week starts from the saved choice again; picking
    // another date in the same week keeps a reveal.
    void weekStartDay
    weekendRevealed = false
  })
  let weekendAnnouncement = $state('')
  function setWeekend(shown: boolean) {
    // Hiding can remove the focused button: keep the keyboard somewhere
    // real, as a view switch does.
    const focused = document.activeElement instanceof HTMLElement ? document.activeElement : null
    weekendPreference = shown
    weekendRevealed = false
    // Hiding must not leave a card selected that no longer shows.
    if (
      !shown &&
      selected &&
      touchesDays(selected, days, zone).every((day) => isWeekendDay(weekRule, day))
    )
      select(null)
    // Nor a focused entry whose run is no longer drawn: WebKit fires no
    // blur when the button is removed (#516 CodeRabbit).
    if (!shown && focusedId !== null && focusedDay && isWeekendDay(weekRule, focusedDay))
      focusedId = null
    weekendAnnouncement = shown ? m.weekendShown : m.weekendHidden
    void keepFocus(focused)
    try {
      localStorage.setItem(WEEKEND_KEY, String(shown))
    } catch {
      // Storage refused: the choice lasts for this run.
    }
  }
  const weekendDrawn = $derived(weekendPreference || weekendRevealed)
  /** The days actually drawn: the whole week, or it without its weekend. */
  const visibleDays = $derived(
    weekendDrawn ? days : days.filter((day) => !isWeekendDay(weekRule, day)),
  )
  const visibleDaySet = $derived(new Set(visibleDays))
  const cols = $derived(columns(visibleDays, today, weekRule))
  /** The shown week's Thursday with its ISO year and week: the title. */
  const weekTitle = $derived(shownWeekTitle(days))

  let calendars = $state<CalendarView[]>([])
  /** Until the first load lands, no Calendars means "not known yet", not "no Account". */
  let calendarsLoaded = $state(false)
  /** The Calendar list has loaded and holds none: the week is the Time
   * tracker's alone, and calendar-only actions would do nothing. */
  const noCalendars = $derived(calendarsLoaded && calendars.length === 0)
  const writableCalendars = $derived(
    calendars.filter((calendar) => !calendar.gone && !calendar.readOnly && !calendar.disabled),
  )
  /** Where a new Event goes unless a Calendar is named: the writable ones
   * the user has not hidden, with the default Calendar (#238) first. A
   * default that is gone, disabled, read-only or hidden is not in the list,
   * so creation falls back to the first one exactly as before. The
   * popover's picker still offers every writable Calendar. */
  const defaultCalendars = $derived.by(() => {
    const shown = writableCalendars.filter((calendar) => !calendar.hidden)
    const at = shown.findIndex((calendar) => calendar.isDefault)
    if (at > 0) shown.unshift(...shown.splice(at, 1))
    return shown
  })

  /** .ics files opened by the desktop or picked in the palette, waiting for
   * their dialog: one at a time, oldest first. */
  let importQueue = $state<OpenedIcs[]>([])
  const importFile = $derived(importQueue[0] ?? null)
  let icsInput = $state<HTMLInputElement>()
  /** Reads the files the shell queued, once there is a Calendar to import
   * into: before that they wait, so a fresh install does not drop them.
   * Every drain takes what waits, so none needs to know of another: a file
   * advertised during a drain is taken by that drain's next take. */
  async function drainOpenedIcs() {
    if (!calendarsLoaded || calendars.length === 0) return
    try {
      const opened = await commands.takeOpenedIcs()
      if (opened.length) importQueue = [...importQueue, ...opened]
    } catch {
      // The queue could not be read: nothing to import this time.
    }
  }
  // A file arriving before the webview listened is kept by the shell's
  // queue: drain whenever the Calendar list changes, once it is ready.
  $effect(() => {
    if (calendarsLoaded && calendars.length) void drainOpenedIcs()
  })
  /** An import is running in the dialog: closing now would hide its report. */
  let importBusy = $state(false)
  function closeImport() {
    importBusy = false
    importQueue = importQueue.slice(1)
    // The dialog's last control is gone: back to a control that stays, as
    // Accounts does when it closes.
    if (importQueue.length === 0) commandsButton?.focus()
  }
  function pickIcs() {
    if (!icsInput) return
    icsInput.value = ''
    icsInput.click()
  }
  async function icsPicked(event: Event) {
    const input = event.currentTarget as HTMLInputElement
    const file = input.files?.[0]
    if (!file) return
    let entry: OpenedIcs
    try {
      const bytes = Array.from(new Uint8Array(await file.arrayBuffer()))
      entry = { name: file.name, bytes, problem: null }
    } catch (err) {
      // The file vanished or changed since it was picked: say so in the
      // dialog, as the shell does for a file it cannot read.
      entry = {
        name: file.name,
        bytes: null,
        get problem() {
          return m.unreadableFile(String(err))
        },
      }
    }
    importQueue = [...importQueue, entry]
  }
  let occurrences = $state<OccurrenceView[]>([])
  /** The signed-in login's Absences (#128), read with the lane. */
  let absences = $state<AbsenceView[]>([])
  /** The signed-in login's Nonbusiness days (#600), read with the lane. */
  let nonbusinessDays = $state<NonbusinessDayView[]>([])
  /** The signed-in login's Target hours (#601), read with the lane. */
  let targets = $state<TargetHoursView[]>([])
  /** The lane's Time entries and the writes Clockodo is still processing
   * (#221), mirrored from the module that owns their settling. */
  const entryWrites = createEntryWrites({ bookTracking: commands.bookTracking })
  let lane = $state.raw(entryWrites.snapshot())
  entryWrites.onChange((snapshot) => (lane = snapshot))
  const timeEntries = $derived(lane.entries)
  const shownTimeEntries = $derived(lane.shown)
  const advisoryEntries = $derived(lane.advisory)
  const projectedIds = $derived(lane.projectedIds)
  const deletingIds = $derived(lane.deletingIds)
  /** The Clockodo Time tracker, `null` when none is connected. */
  let tracker = $state<TimeTrackerStatus | null>(null)
  /** The facts the shared read-only rule reads (#616), built once for the
   * lane and the Track dialog, so they can never disagree. */
  const readOnlyContext = $derived({
    zone,
    needsLogin: tracker?.needsLogin,
    editLock: tracker?.editLock,
    projectedIds,
  })
  /** The tracking dialog's choice lists for this login (#243): a
   * presentation cache, never authoritative, dropped whenever Clockodo's
   * data may have changed. */
  const choiceCache = createChoiceCache({
    pickers: (kind) =>
      kind === 'full' ? commands.getClockodoPickers() : commands.getClockodoBookingPickers(),
    preferences: () => commands.getCustomerBookingPreferences(),
  })
  // The Settings dialog can change Customer booking preferences or the
  // login itself: coming back to the calendar drops the cached choices.
  let wasPaused = untrack(() => paused)
  $effect(() => {
    const nowPaused = paused
    if (wasPaused && !nowPaused) choiceCache.invalidate()
    untrack(() => (wasPaused = nowPaused))
  })
  // The week view (`w` cycles it), remembered across starts (#134):
  // Calendar, Calendar + Time entries, or Time entries alone.
  type WeekViewMode = 'calendar' | 'combined' | 'entries'
  const VIEW_KEY = 'tca.weekView'
  const LANE_KEY = 'tca.timeLane'
  let storedView = $state<WeekViewMode>(savedView())
  function savedView(): WeekViewMode {
    try {
      const view = localStorage.getItem(VIEW_KEY)
      if (view === 'calendar' || view === 'combined' || view === 'entries') return view
      // First read under the new key: the old lane toggle's choice.
      return localStorage.getItem(LANE_KEY) === 'off' ? 'calendar' : 'combined'
    } catch {
      // Storage refused: the lane shows, as it always has.
      return 'combined'
    }
  }
  // Without a connected tracker the stored view is kept but the week
  // behaves as Calendar (#134); a tracker that needs login still counts
  // as connected, so its Time-entry views stay. With no Calendar at all,
  // a stored Calendar view falls back to the Time entries but is not
  // overwritten: it applies again once a Calendar appears (#280).
  const view = $derived<WeekViewMode>(
    tracker ? (noCalendars && storedView === 'calendar' ? 'combined' : storedView) : 'calendar',
  )
  const laneShare = $derived(view === 'entries' ? 1 : LANE_SHARE)
  let laneOpen = $state<{ run: LaneRun; anchor: Element } | null>(null)
  let sync = $state<SyncActivity>(idleSyncActivity)
  const syncing = $derived(sync.active)
  const activeCalendarIds = $derived(new Set(sync.calendarIds))
  // A known plan with no units (nothing eligible) has nothing to count.
  const syncLabel = $derived(
    sync.planned != null && sync.planned > 0
      ? m.sync.finished(sync.completed, sync.planned)
      : m.sync.syncing,
  )
  // The visible label is short; assistive technology hears what it counts.
  // A unit is finished however its work ended, so this never claims success.
  const syncCountText = $derived(
    sync.planned != null && sync.planned > 0 ? m.sync.count(sync.completed, sync.planned) : '',
  )
  // The live region speaks only start and finish: a count that changed with
  // every Calendar would interrupt assistive-technology speech each time.
  let syncAnnouncement = $state('')
  function applySync(next: SyncActivity) {
    if (next.active && !sync.active) syncAnnouncement = m.sync.started
    else if (!next.active && sync.active) syncAnnouncement = m.sync.done
    sync = next
  }
  let outcomeStatus = $state<(() => string) | null>(null)
  let outcomeTimer: ReturnType<typeof setTimeout> | undefined

  const colorOf = $derived(new Map(calendars.map((calendar) => [calendar.id, calendar.color])))

  // Category colours are local display preferences: read with the Calendars
  // and re-read whenever one changes (a colour edit announces calendarChanged
  // with no Calendar id).
  let categoryColors = $state<CategoryColorView[]>([])
  const categoryColorOf = $derived(
    new Map(categoryColors.map((category) => [category.name.toLowerCase(), category.color])),
  )
  const categoryColor = (name: string) => categoryColorOf.get(name.toLowerCase())
  /** Suggestions for the popover's Category field: configured ones plus the
   * distinct Categories already on the loaded Occurrences, case aside. */
  const categorySuggestions = $derived.by(() => {
    const names: string[] = []
    for (const name of [
      ...categoryColors.map((c) => c.name),
      ...occurrences.flatMap((o) => o.categories ?? []),
    ]) {
      if (!names.some((seen) => seen.toLowerCase() === name.toLowerCase())) names.push(name)
    }
    return names.sort((a, b) => a.localeCompare(b, undefined, { sensitivity: 'base' }))
  })

  /** Calendars kept out of the grid: hidden ones (view-only: sync,
   * Reminders, search and the explicit Calendar pickers ignore hiding;
   * only implicit defaults skip them) and Disabled ones (dormant: nothing
   * shows, syncs or is picked). */
  const hiddenIds = $derived(
    new Set(calendars.filter((c) => c.hidden || c.disabled).map((c) => c.id)),
  )
  /** Enabled Calendars: not switched off. */
  const enabledCalendars = $derived(calendars.filter((c) => !c.disabled))
  const allHidden = $derived(
    enabledCalendars.some((c) => !c.gone) && enabledCalendars.every((c) => c.gone || c.hidden),
  )
  /** No enabled Calendar at all: every live Calendar is switched off. */
  const allDisabled = $derived(
    calendars.some((c) => c.disabled) && calendars.every((c) => c.gone || c.disabled),
  )
  /** Shows or hides Calendars at once; if the store refuses any, the
   * legend and grid are re-read from it, so overlapping refusals can't
   * leave them showing the opposite of what is stored. */
  async function setHidden(ids: number[], hidden: boolean) {
    // Hiding must not leave a card selected that no longer shows.
    if (hidden && selected && ids.includes(selected.id.calendarId)) select(null)
    calendars = calendars.map((c) => (ids.includes(c.id) ? { ...c, hidden } : c))
    const results = await Promise.allSettled(
      ids.map((id) => commands.setCalendarHidden(id, hidden)),
    )
    const failure = results.find((result) => result.status === 'rejected')
    if (!failure) return
    fail(failure.reason)
    void reloadCalendar()
  }
  const toggleHidden = (calendar: CalendarView) => setHidden([calendar.id], !calendar.hidden)
  const showAll = () =>
    setHidden(
      calendars.filter((c) => c.hidden && !c.gone && !c.disabled).map((c) => c.id),
      false,
    )
  const nowAt = $derived(wallClock(now, zone))

  /** Each domain's range load for the shown week and the month preload
   * behind it, mirrored from the module that owns their generations. */
  const calendarLoader = createRangeLoader(calendarRange(commands))
  const trackingLoader = createRangeLoader(timeTrackingRange(commands))
  let calendarWeek = $state.raw(calendarLoader.snapshot())
  let trackingWeek = $state.raw(trackingLoader.snapshot())
  /** Bumped whenever the connection may have changed: a write begun under
   * an older one is not this view's to show. */
  const loginEpoch = $derived(trackingWeek.epoch)
  /** True while the newest read of the shown week is in flight: only a real
   * read sets it, never the month preload, the tracker refresh or sync. The
   * Calendar view shows no Time tracking, so it never waits for its read. */
  const weekLoading = $derived(
    calendarWeek.loading || (view !== 'calendar' && trackingWeek.loading),
  )
  /** Why the shown week could not be read. */
  const error = $derived.by(() => {
    const failure = calendarWeek.failure ?? (view === 'calendar' ? null : trackingWeek.failure)
    return failure && apiError(failure.error).message
  })
  calendarLoader.onChange((next) => {
    const was = calendarWeek
    calendarWeek = next
    if (next.listed && next.listed !== was.listed) {
      calendars = next.listed.value
      calendarsLoaded = true
      if (next.listed.retire) retireUnlisted(next.listed.value)
    }
    if (next.painted && next.painted !== was.painted) {
      occurrences = next.painted.occurrences
      refreshOpen(next.painted.occurrences)
    }
  })
  trackingLoader.onChange((next) => {
    const was = trackingWeek
    trackingWeek = next
    if (next.painted && next.painted !== was.painted) paintTracking(next.painted)
  })
  // Pending until the calendarChanged listener is registered (onMount
  // resolves it once registration completes); the load effect waits on
  // this very promise — one created up front, so an effect running
  // before onMount still captures the pending one — so a change
  // announced during the registration gap is picked up by that first
  // load, not missed.
  let resolveCalendarReady: () => void = () => {}
  const calendarReady = new Promise<void>((resolve) => {
    resolveCalendarReady = resolve
  })
  /** The same gate for Time tracking's own listeners. */
  let resolveTrackingReady: () => void = () => {}
  const trackingReady = new Promise<void>((resolve) => {
    resolveTrackingReady = resolve
  })

  /** The last day of `day`'s month. */
  function lastDayOfMonth(day: IsoDate): IsoDate {
    const [year, month] = day.split('-').map(Number)
    return new Date(Date.UTC(year, month, 0)).toISOString().slice(0, 10)
  }
  /** The displayed weeks overlapping `day`'s month, as one date span: a
   * week straddling a month boundary is still covered whole. */
  function monthSpan(day: IsoDate): { from: IsoDate; to: IsoDate } {
    const first = `${day.slice(0, 7)}-01`
    return {
      from: weekDays(first, weekRule)[0],
      to: weekDays(lastDayOfMonth(first), weekRule)[6],
    }
  }
  /** Bumped by every category-colour read: an older answer is dropped, but a
   * week switch does not own these reads. */
  let colorReads = 0
  async function readCategoryColors() {
    const read = ++colorReads
    try {
      const colors = await commands.getCategoryColors()
      if (read === colorReads && Array.isArray(colors)) categoryColors = colors
    } catch {
      // A failed read keeps the colours already shown.
    }
  }

  /** Paints a week's Time tracking: the core's answer, live or preloaded. */
  function paintTracking(range: TimeTrackingRangeView) {
    entryWrites.load(range.timeEntries)
    // Queued keyboard writes stay drawn until they land (#518).
    for (const [id, run] of entrySpanRuns) if (!run.lost) entryWrites.patch(id, run.span)
    absences = range.absences
    nonbusinessDays = range.nonbusinessDays
    targets = range.targets
  }

  /** Drops Occurrences whose Calendar is no longer listed: an authoritative
   * Calendar list can arrive after a range read failed (or was cached), and
   * its old rows must not linger under No Calendars. */
  function retireUnlisted(listed: CalendarView[]) {
    const ids = new Set(listed.map((calendar) => calendar.id))
    occurrences = occurrences.filter((occurrence) => ids.has(occurrence.id.calendarId))
  }

  const shownRange = (explicit: boolean) => ({
    week: days,
    zone,
    month: monthSpan(anchor),
    explicit,
  })
  async function loadCalendar(explicit = false) {
    // Display preferences are re-read on every load, cached or not: a cache
    // hit skips the range read, not the local colour read.
    void readCategoryColors()
    await calendarLoader.load(shownRange(explicit))
  }
  const loadTracking = (explicit = false) => trackingLoader.load(shownRange(explicit))
  /** Authoritative reloads, one per domain: each drops its own preload, then
   * reads the week. */
  const reloadCalendar = () => loadCalendar(true)
  const reloadTracking = () => loadTracking(true)

  // The Time tracker: read on mount and on clockodoChanged. Its entries
  // are refreshed from Clockodo for the shown week on open, on a new week,
  // on focus and every few minutes (decision #15); the core says
  // timeEntriesChanged when they changed.
  const REFRESH_EVERY_MS = 5 * 60_000
  let trackerReads = 0
  async function readTracker() {
    const current = ++trackerReads
    try {
      const status = await commands.getClockodoStatus()
      // Assign only on change: a fresh-but-equal status would retrigger
      // the effect that refreshes entries, which reads the status again.
      if (current === trackerReads && JSON.stringify(status) !== JSON.stringify(tracker)) {
        tracker = status
      }
    } catch {
      if (current === trackerReads) tracker = null
    }
  }
  function refreshEntries() {
    // A failed status read nulls the tracker; retry it here or the
    // guard below would never read status again (#126 review).
    if (!tracker) {
      void readTracker()
      return
    }
    // The Calendar view refreshes no Time entries (#134).
    if (view === 'calendar' || tracker.needsLogin) return
    // Status too: the rolling edit-lock boundary moves with the day,
    // and a cached status would keep yesterday's answer (#126 review).
    void readTracker()
    // A failed refresh keeps the cached lane; the next one tries again.
    commands.refreshTimeEntries(days[0], days[6], zone).catch(() => {})
  }
  /** Resync from Clockodo, then reload (#126 review): a mutation that
   * failed without a usable answer may still have landed elsewhere, and
   * a reload alone would reread the stale cache and show it again. */
  async function resync() {
    // At once: a week switch while Clockodo is re-read must not paint the
    // pre-write rows from the cache.
    trackingLoader.invalidate()
    void readTracker()
    await commands.refreshTimeEntries(visibleDays[0], visibleDays.at(-1)!, zone).catch(() => {})
    await reloadTracking()
  }
  const calendarOnly = $derived(view === 'calendar')
  $effect(() => {
    void days
    void zone
    // Leaving Calendar refreshes the lane it skipped (#134 review).
    void calendarOnly
    if (tracker && !tracker.needsLogin) untrack(refreshEntries)
  })

  async function focusRuns() {
    await tick()
    document.querySelector<HTMLElement>('button.run')?.focus()
  }

  /** Clears what belongs to the view being left (#134): a press begun there
   * must not act in the new one, Calendar has no tracking surfaces, and the
   * Time tracking view draws no Event to keep selected or to book. */
  function leaveView(next: WeekViewMode) {
    cancelGestures()
    // WebKit does not fire blur when the focused button is removed, so the
    // status would outlive its entry: clear the selection with the view.
    focusedId = null
    // An entry editor still waiting on a drop belongs to the view left.
    entryOpenings += 1
    if (next === 'calendar') {
      laneOpen = null
      tracking = null
      bookingAbsence = null
      absenceOpen = null
    }
    if (next === 'entries') {
      select(null)
      // Booking from an Event is the combined view's (#568); a booking
      // begun on the lane itself stays open.
      if (tracking?.occurrence) tracking = null
    }
  }
  async function setView(next: WeekViewMode) {
    const focused = document.activeElement instanceof HTMLElement ? document.activeElement : null
    storedView = next
    try {
      localStorage.setItem(VIEW_KEY, next)
      localStorage.removeItem(LANE_KEY)
    } catch {
      // Storage refused: the choice holds until the app closes.
    }
    leaveView(next)
    await keepFocus(focused)
  }
  /** A switch can unmount the focused control (an Absence bar when Calendar
   * alone takes the lane away), or leave it in a popover playing its outro:
   * keep keyboard users on a control that remains. Only popovers outro; a
   * dialog the switch keeps open (the mini-month) keeps its focus. */
  async function keepFocus(focused: HTMLElement | null) {
    await tick()
    if (focused && (!focused.isConnected || focused.closest('.pop'))) {
      viewSwitch?.querySelector<HTMLButtonElement>('button[aria-pressed="true"]')?.focus()
    }
  }
  // The effective view also changes without setView: a Calendar appearing
  // ends the empty-Calendar fallback (#280), and a tracker read can land or
  // lose the connection. The same cleanup applies, or an entry editor would
  // stay open over a lane that is gone.
  let lastView = untrack(() => view)
  $effect(() => {
    const current = view
    untrack(() => {
      if (current === lastView) return
      lastView = current
      const focused = document.activeElement instanceof HTMLElement ? document.activeElement : null
      leaveView(current)
      void keepFocus(focused)
    })
  })
  // With no Calendar, `w` cycles only the Time-entry views: never onto an
  // empty grid (#280).
  const cycleView = () => {
    const order: WeekViewMode[] = noCalendars
      ? ['combined', 'entries']
      : ['combined', 'entries', 'calendar']
    setView(order[(order.indexOf(view) + 1) % order.length])
  }

  /** An open popover follows a reload's read-only state, its class (which
   * decides its tracking offer) and its Categories (which decide the
   * mapping a booking keeps); its draft stays.
   * A Calendar that turns Disabled closes the popover and the tracking
   * dialog for its Occurrences outright: dormant means not shown. */
  function refreshOpen(fresh: OccurrenceView[]) {
    const current = editing
    if (current?.occurrence) {
      const open = current.occurrence
      const now = fresh.find((one) => key(one) === key(open))
      if (now?.calendarDisabled) {
        // closePopover, not just `editing = null`: a detail request still
        // pending from openPopover must not reopen the popover when it
        // lands — closing starts a new detail-reader session, which drops it.
        closePopover()
      } else if (
        now &&
        (now.class !== open.class ||
          now.transparency !== open.transparency ||
          now.categories.join('\u0000') !== open.categories.join('\u0000') ||
          now.isInvitation !== open.isInvitation ||
          now.readOnly !== open.readOnly ||
          now.cancelled !== open.cancelled ||
          now.unscheduled !== open.unscheduled ||
          now.calendarReadOnly !== open.calendarReadOnly)
      ) {
        editing = {
          ...current,
          occurrence: {
            ...open,
            class: now.class,
            transparency: now.transparency,
            categories: now.categories,
            isInvitation: now.isInvitation,
            readOnly: now.readOnly,
            cancelled: now.cancelled,
            unscheduled: now.unscheduled,
            calendarReadOnly: now.calendarReadOnly,
            calendarDisabled: now.calendarDisabled,
          },
          // The badge and the class picker read the class from the details
          // and the draft; the popover keeps a class the user has picked.
          detail: current.detail && {
            ...current.detail,
            occurrence: {
              ...current.detail.occurrence,
              class: now.class,
              transparency: now.transparency,
            },
          },
          draft: { ...current.draft, class: now.class, transparency: now.transparency },
        }
      }
    }
    const trackedFrom = tracking?.occurrence
    if (trackedFrom) {
      const tracked = fresh.find((one) => key(one) === key(trackedFrom))
      // A Calendar that turns Disabled, or an Event that stops being
      // Trackable, takes the tracking offer away: dormant means not shown,
      // and a non-public Event must not reach the Time tracker.
      if (tracked?.calendarDisabled || (tracked && !calendarEntry(tracked).trackable())) {
        // The dialog unmounts under the keyboard: keep its user on a
        // control that remains, as a view switch does.
        const focused = document.activeElement as HTMLElement | null
        tracking = null
        void keepFocus(focused)
      }
    }
  }

  // A new Display zone makes every preloaded time and day boundary stale.
  let lastZone = untrack(() => zone)
  $effect(() => {
    const current = zone
    untrack(() => {
      if (current === lastZone) return
      lastZone = current
      calendarLoader.invalidate()
      trackingLoader.invalidate()
    })
  })

  $effect(() => {
    void days
    void zone
    void calendarReady.then(() => loadCalendar())
    void trackingReady.then(() => loadTracking())
  })

  /** An Occurrence's identity as one string, for keyed lists. */
  const keyOf = (id: OccurrenceId) => `${id.calendarId}/${id.uid}/${id.recurrenceId ?? ''}`
  const key = ({ id }: { id: OccurrenceId }) => keyOf(id)

  const date = (day: IsoDate, options: Intl.DateTimeFormatOptions) => formatDay(day, options)

  // The mini-month: open, and which month it shows (any day of it).
  let picking = $state(false)
  let pickMonth = $state<IsoDate>('')
  let pickGrid = $state<HTMLDivElement>()
  // The title is the picker's trigger: focus returns to it when it closes,
  // so keyboard shortcuts (the palette included) keep working.
  let monthButton = $state<HTMLButtonElement>()
  const pickDays = $derived(monthGrid(pickMonth || weekTitle.thursday, weekRule))
  /** The mini-month's weekday initials, from its own first row. */
  const pickInitials = $derived(pickDays.slice(0, 7).map((day) => date(day, { weekday: 'narrow' })))
  function togglePicker() {
    pickMonth = weekTitle.thursday
    picking = !picking
    if (!picking) monthButton?.focus()
  }
  // Focus starts on today, or on the shown week's first day when today is
  // in another month.
  const focusStart = (day: IsoDate) => (button: HTMLButtonElement) => {
    if (day === (pickDays.includes(today) ? today : days[0])) button.focus()
  }
  // Arrows walk the day grid a row (week) at a time; Home and End stay on
  // the focused row.
  function pickKeys(event: KeyboardEvent) {
    const day = (event.target as Element | null)?.closest<HTMLElement>('.mmd')?.dataset.day
    const index = day ? pickDays.indexOf(day) : -1
    if (index < 0) return
    const moves: Record<string, number> = {
      ArrowLeft: -1,
      ArrowRight: 1,
      ArrowUp: -7,
      ArrowDown: 7,
    }
    let next: number
    if (event.key in moves) next = index + moves[event.key]
    else if (event.key === 'Home') next = index - (index % 7)
    else if (event.key === 'End') next = index + 6 - (index % 7)
    else return
    event.preventDefault()
    // A move past the grid's edge keeps focus where it is rather than
    // clamping sideways to another row.
    if (next < 0 || next >= pickDays.length) return
    pickGrid?.querySelectorAll<HTMLButtonElement>('.mmd')[next]?.focus()
  }

  // A click anywhere but the mini-month popover closes it.
  function onclick(event: MouseEvent) {
    if (!(event.target instanceof Element)) return
    if (picking && !event.target.closest('.mm, .month')) picking = false
  }

  function pickWeek(day: IsoDate) {
    anchor = day
    picking = false
    monthButton?.focus()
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

  let palette = $state(false)
  let commandsButton = $state<HTMLButtonElement>()
  /** The Calendar / Calendar + Time entries / Time entries switch. */
  let viewSwitch = $state<HTMLElement>()

  // ---- Editing (decision #12) ----

  /** Snap for drags and nudges, in minutes. */
  const SNAP = 15
  const GHOST: OccurrenceId = { calendarId: -1, uid: 'new', recurrenceId: null }

  /** Occurrences drawn somewhere other than the core has them: a drag's
   * preview, a Series staged on its card, or a keyboard nudge whose write
   * has not settled. Each keeps the length it was drawn with, so a press
   * after it reads back the same length even across a fall-back. */
  interface Preview {
    card: OccurrenceView
    length: number
  }
  let moved = $state(new Map<string, Preview>())
  /** The dashed preview of a draft: while dragging one out, or typed into
   * the palette. A create in flight holds its own preview, not this one
   * (#241 review). */
  let ghost = $state<{
    title: string
    start: WallTime
    end: WallTime
    allDay?: boolean
    /** Explicit instants a saved repeated-hour choice named (#241 review). */
    instants?: { start: string; end: string }
  } | null>(null)
  /** Event creates the core is still applying (#221): each owns its
   * preview, so a completing create clears only what it owns (#241 review). */
  let pendingCreates = $state<{ key: number; card: OccurrenceView }[]>([])
  let createKey = 0
  const ghosts = $derived<OccurrenceView[]>([
    ...pendingCreates.map((one) => one.card),
    ...(ghost ? [ghostCard(ghost)] : []),
  ])
  /** The preview as a drawable Occurrence: an all-day one takes dates, not
   * wall times, as its ends; a repeated-hour choice keeps the instants it
   * named, where resolving the wall labels again would collapse the span
   * onto the first pass (#241 review). */
  function ghostCard(preview: NonNullable<typeof ghost>): OccurrenceView {
    const card = {
      ...placeholder(preview.start, preview.end),
      title: preview.title || t().calendar.event.new,
    }
    if (preview.instants) {
      const at = (instant: string, wall: WallTime) => ({
        local: `${wall}:00`,
        zoneId: zone,
        instantUtc: instant,
      })
      return {
        ...card,
        start: at(preview.instants.start, preview.start),
        end: at(preview.instants.end, preview.end),
      }
    }
    if (!preview.allDay) return card
    return {
      ...card,
      allDay: true,
      start: preview.start.slice(0, 10),
      end: preview.end.slice(0, 10),
    }
  }
  const isGhost = (occurrence: OccurrenceView) => occurrence.id.calendarId === GHOST.calendarId

  /** Event deletes the core is still applying (#221), one entry per
   * confirmed request: the hidden set is each request's scope over whatever
   * the range holds — another week's pull is covered too — and a request
   * retires only its own hide (#241 review). Raw state: the request is
   * settled by identity, which deep proxies would break. */
  let deletingScopes = $state.raw<{ id: OccurrenceId; scope: Scope }[]>([])
  /** Keys hidden by the in-flight deletes above. */
  const deletingOccurrences = $derived(
    new Set(deletingScopes.flatMap((request) => coveredBy(request.id, request.scope))),
  )

  /** What the grid draws: the core's Occurrences as moved here, and the
   * ghost. */
  const shown = $derived(
    occurrences
      .filter((occurrence) => !hiddenIds.has(occurrence.id.calendarId))
      .filter((occurrence) => !deletingOccurrences.has(key(occurrence)))
      .map((occurrence) => {
        const preview = moved.get(key(occurrence))?.card
        // A preview keeps its dragged times but never a stale class or
        // Busy/Free mark: a refresh can change either while the move is
        // pending.
        return preview
          ? {
              ...preview,
              class: occurrence.class,
              transparency: occurrence.transparency,
            }
          : occurrence
      }),
  )

  const hiddenDaySet = $derived(new Set(days.filter((day) => !visibleDaySet.has(day))))
  /** Occurrences with a part on a hidden day and none on a drawn one. */
  const hiddenOnly = $derived(
    weekendDrawn
      ? []
      : shown.filter((occurrence) => {
          const touched = touchesDays(occurrence, days, zone)
          return (
            touched.some((day) => hiddenDaySet.has(day)) &&
            !touched.some((day) => visibleDaySet.has(day))
          )
        }),
  )
  const cards = $derived(placeTimed([...shown, ...ghosts], visibleDays, zone))
  // The lane: in the combined view only on days with Time entries or a
  // Nonbusiness day (#600), which squeeze their Events; in the Time entries
  // view on every day (#134).
  const runs = $derived(
    tracker && view !== 'calendar' ? placeRuns(shownTimeEntries, visibleDays, zone) : [],
  )
  const nonbusiness = $derived(
    tracker && view !== 'calendar' ? nonbusinessMarks(nonbusinessDays, visibleDays) : [],
  )
  /** Days whose header shows a tracked total: a Nonbusiness day alone adds
   * none in the combined view. */
  const totalDays = $derived(
    view === 'entries'
      ? new Set(visibleDays.map((_, day) => day))
      : new Set(runs.map((run) => run.day)),
  )
  const laneDays = $derived(new Set([...totalDays, ...nonbusiness.map((mark) => mark.day)]))
  /** Days a non-working Absence blocks (#128): drawn over the lane with a
   * not-allowed cursor, so the refusal is visible before a press. */
  const blocked = $derived(
    tracker && view !== 'calendar'
      ? blockedDays(absences, visibleDays).filter(({ day }) => laneDays.has(day))
      : [],
  )
  const totals = $derived(totalDays.size ? dayTotals(shownTimeEntries, visibleDays, zone) : [])
  /** The Time tracking view's week total (#601): all seven days, a hidden
   * weekend included. Targets of a week just left don't count. */
  const summary = $derived(
    tracker && view === 'entries'
      ? weekSummary(shownTimeEntries, datedInWeek(targets, days), days, zone)
      : null,
  )
  const eventColumn = (day: number) =>
    view === 'combined' && laneDays.has(day) ? squeezed(cols[day]) : cols[day]
  // The all-day row draws the core's Occurrences and a ghost preview alike
  // (#241 review): a preview stands in until the core answers. Absences
  // live here too (#128): they cover calendar dates, so they share the
  // strip's rows with All-day Events rather than the timed lane. Absences
  // are Time-tracker data, drawn only where tracking is: no tracker or
  // Calendar alone (#134), no Absences to draw.
  const allDayStrip = $derived(
    placeAllDay(
      view === 'entries' ? [] : [...shown, ...ghosts],
      tracker && view !== 'calendar' ? absences : [],
      visibleDays,
    ),
  )
  const bars = $derived(allDayStrip.events)
  const absenceBars = $derived(allDayStrip.absences)
  const allDayRows = $derived(Math.max(1, ...[...bars, ...absenceBars].map((bar) => bar.row + 1)))

  /** A timed view of `start`..`end` with nothing else known. */
  function placeholder(start: WallTime, end: WallTime): OccurrenceView {
    const at = (wall: WallTime) => ({
      local: `${wall}:00`,
      zoneId: zone,
      instantUtc: zonedInstant(wall, zone),
    })
    return {
      id: GHOST,
      title: '',
      description: null,
      categories: [],
      class: 'public',
      transparency: 'busy',
      allDay: false,
      start: at(start),
      end: at(end),
      isSeries: false,
      isFirst: false,
      isOverride: false,
      isInvitation: false,
      foreignZone: false,
      readOnly: false,
      calendarReadOnly: false,
      calendarDisabled: false,
      declined: false,
      pending: true,
      cancelled: false,
      unscheduled: false,
      deliveryFailed: false,
      changed: false,
      conflict: false,
    }
  }

  /** An instant as the core writes it: whole seconds, in UTC. */
  const instantAt = (ms: number) => new Date(ms).toISOString().replace(/\.000Z$/, 'Z')

  /** `occurrence` drawn at `start`..`end`. */
  const at = (occurrence: OccurrenceView, start: WallTime, end: WallTime): OccurrenceView => ({
    ...occurrence,
    start: placeholder(start, end).start,
    end: placeholder(start, end).end,
  })

  /** Wall start and end of a timed Occurrence, as shown, and how long it
   * really lasts: across a fall-back the shown end can read before the
   * start. `length` is in whole minutes, `elapsed` in exact milliseconds. */
  function span(
    occurrence: OccurrenceView,
  ): { start: WallTime; end: WallTime; length: number; elapsed: number } | null {
    if (typeof occurrence.start === 'string' || typeof occurrence.end === 'string') return null
    const { instantUtc: from } = occurrence.start
    const { instantUtc: to } = occurrence.end
    const elapsed = Date.parse(to) - Date.parse(from)
    return {
      start: wallAt(from, zone),
      end: wallAt(to, zone),
      length: Math.round(elapsed / 60_000),
      elapsed,
    }
  }

  /** How long a wall span on `occurrence` really lasts, for a drag
   * preview: the resolved span, or the labels when it doesn't resolve. */
  const spanLength = (occurrence: OccurrenceView, start: WallTime, end: WallTime): number =>
    span(at(occurrence, start, end))?.length ?? wallMinutes(start, end)

  /** The shown day and times of a timed Occurrence, for the live status
   * line: a keyboard move or resize is announced as it is drawn. */
  function whenText(occurrence: OccurrenceView): string | null {
    const times = span(occurrence)
    if (!times) return null
    const day = (wall: WallTime) =>
      date(wall.slice(0, 10), { weekday: 'short', day: 'numeric', month: 'short' })
    const clock = (wall: WallTime) => clockText(splitWall(wall).minutes / 60)
    const endDay = times.end.slice(0, 10) !== times.start.slice(0, 10) ? `${day(times.end)} ` : ''
    return `${day(times.start)} ${clock(times.start)}–${endDay}${clock(times.end)}`
  }
  /** A Time entry's span with its day, and the end day when it differs. */
  function entryWhen(entry: TimeEntryView): string {
    const start = wallAt(entry.start, zone)
    const end = wallAt(entry.end, zone)
    const day = (wall: WallTime) =>
      date(wall.slice(0, 10), { weekday: 'short', day: 'numeric', month: 'short' })
    const endDay = end.slice(0, 10) !== start.slice(0, 10) ? `${day(end)} ` : ''
    return `${day(start)} ${start.slice(11, 16)}–${endDay}${end.slice(11, 16)}`
  }

  // A Series moves with Series editing (#37), All-day Events with #38.
  const lowerFirst = (text: string) => text.charAt(0).toLowerCase() + text.slice(1)
  const calendarGone = (occurrence: OccurrenceView) =>
    calendars.some((calendar) => calendar.id === occurrence.id.calendarId && calendar.gone)
  /** Why a read-only Occurrence can't change. */
  const readOnlyReason = (occurrence: OccurrenceView) =>
    whyReadOnly(occurrence, calendarGone(occurrence))
  /** What has not reached the server as it should. */
  const unsettled = (occurrence: OccurrenceView) =>
    occurrence.conflict
      ? m.card.conflict
      : occurrence.pending
        ? m.card.pending
        : occurrence.deliveryFailed
          ? occurrence.isInvitation
            ? m.card.replyFailed
            : m.card.invitationFailed
          : undefined
  /** What a card's mark stands for, as its tooltip. */
  const markTitle = (occurrence: OccurrenceView) =>
    [unsettled(occurrence), occurrence.changed && m.card.organizerChanged]
      .filter(Boolean)
      .join('. ') || undefined
  /** The same for the end of the card's accessible name, unless the change
   * is merely on its way. */
  const unsettledLabel = (occurrence: OccurrenceView) => {
    const changed = occurrence.changed ? `, ${m.card.changed}` : ''
    if (occurrence.pending && !occurrence.conflict) return changed
    if (!occurrence.conflict && !occurrence.deliveryFailed) return changed
    return `, ${lowerFirst(unsettled(occurrence) ?? '')}${changed}`
  }
  /** Its Calendar is listed and still on the server. */
  const calendarPresent = (occurrence: OccurrenceView) =>
    calendars.some((calendar) => calendar.id === occurrence.id.calendarId && !calendar.gone)
  /** Whether the Occurrence can be deleted: its Calendar is writable,
   * enabled and present, whoever organizes it. The core still refuses
   * another organizer's when it knows no address for the user. */
  const deletable = (occurrence: OccurrenceView) =>
    !occurrence.readOnly ||
    (!occurrence.calendarReadOnly && !occurrence.calendarDisabled && calendarPresent(occurrence))
  const movable = (occurrence: OccurrenceView) =>
    !occurrence.allDay && !occurrence.readOnly && !isGhost(occurrence)
  const unmovable = (occurrence: OccurrenceView) =>
    occurrence.readOnly ? readOnlyReason(occurrence) : m.card.allDayUnmovable

  // Selection: an Occurrence by its key, kept across re-pulls.
  let selectedKey = $state<string | null>(null)
  const selected = $derived(shown.find((occurrence) => key(occurrence) === selectedKey) ?? null)
  const select = (occurrence: OccurrenceView | null) =>
    (selectedKey = occurrence ? key(occurrence) : null)
  /** The Time entry whose run button has focus: the lane's selection, which
   * has no other state of its own (#508). Kept as an id and derived from the
   * entries, so a reload or week change updates it, as the Event selection
   * is derived by key. */
  let focusedId = $state<number | null>(null)
  /** The day of the focused run part: an entry is cut into per-day parts
   * sharing one id, so the part's day, not the entry's start, decides
   * whether it is drawn (#516 review). */
  let focusedDay = $state<IsoDate | null>(null)
  const focusedEntry = $derived(
    focusedId === null ? null : (timeEntries.find((one) => one.id === focusedId) ?? null),
  )

  /** What a Time entry is called here: its text, else whom it is for. */
  const entryTitle = (entry: TimeEntryView) =>
    entry.text || [entry.customer, entry.project].filter(Boolean).join(' · ')
  const entryDay = (entry: TimeEntryView) => splitWall(wallAt(entry.start, zone)).day
  /** The day the selected Event starts on; an All-day one's start is its date
   * itself (#126 review). */
  const selectedDay = $derived.by(() => {
    if (!selected) return null
    if (typeof selected.start === 'string') return selected.start.slice(0, 10) as IsoDate
    return splitWall(wallAt(selected.start.instantUtc, zone)).day
  })

  /** How long error toasts stay visible; the others, `TOAST_MS`. */
  const ERROR_TOAST_MS = 12_000
  /** `undo` is the action the toast's Undo button reverses. */
  type ToastContent = {
    /** Worded where it is shown, so it follows a language change. */
    message: () => string
    kind: 'ordinary' | 'error'
    undo?: number | null
  }
  type Toast = ToastContent
  let toast = $state<Toast | null>(null)
  let toastRemaining = $state(TOAST_MS)
  let toastExpiresAt = 0
  let toastTimer: ReturnType<typeof setTimeout> | undefined
  function dismissToast() {
    clearTimeout(toastTimer)
    toastTimer = undefined
    toastExpiresAt = 0
    toast = null
  }
  function pauseToast() {
    if (toastTimer === undefined) return
    toastRemaining = Math.max(0, toastExpiresAt - Date.now())
    clearTimeout(toastTimer)
    toastTimer = undefined
  }
  function resumeToast(event: Event) {
    if (!toast || toastTimer !== undefined) return
    // Leaving with the pointer keeps it while focused, and the reverse.
    const container = event.currentTarget as Element
    if (container.matches(event.type === 'focusout' ? ':hover' : ':focus-within')) return
    const remaining = toastRemaining
    if (remaining <= 0) {
      dismissToast()
      return
    }
    toastExpiresAt = Date.now() + remaining
    toastTimer = setTimeout(dismissToast, remaining)
  }
  function onToastFocusOut(event: FocusEvent) {
    const container = event.currentTarget
    const next = event.relatedTarget
    if (!(container instanceof Element) || !(next instanceof Node) || !container.contains(next)) {
      resumeToast(event)
    }
  }
  function showToast(content: ToastContent) {
    dismissToast()
    const startedAt = Date.now()
    const duration = content.kind === 'error' ? ERROR_TOAST_MS : TOAST_MS
    toastRemaining = duration
    toastExpiresAt = startedAt + duration
    toast = content
    toastTimer = setTimeout(dismissToast, duration)
  }
  const say = (message: () => string, undo?: number | null) =>
    showToast({ message, kind: 'ordinary', undo })
  const sayError = (message: () => string, undo?: number | null) =>
    showToast({ message, kind: 'error', undo })
  const fail = (err: unknown) => sayError(messageOf(err))

  const removedBy = (id: OccurrenceId, occurrence: OccurrenceView) =>
    occurrence.id.calendarId === id.calendarId &&
    occurrence.id.uid === id.uid &&
    (id.recurrenceId === null || occurrence.id.recurrenceId === id.recurrenceId)

  /** The core's answer, shown until the next pull brings the same. */
  function absorb(result: MutationResult, selectStart?: string) {
    let next = occurrences.filter(
      (occurrence) => !result.removed.some((id) => removedBy(id, occurrence)),
    )
    for (const view of result.upserted) {
      const index = next.findIndex((occurrence) => key(occurrence) === key(view))
      next = index < 0 ? [...next, view] : next.map((one, i) => (i === index ? view : one))
    }
    const wasSelected = selected
    occurrences = next
    // A Calendar move removes the selected card under its source
    // identity and inserts it under the target's: keep the selection
    // (and with it the keyboard actions) on the moved card.
    if (
      wasSelected &&
      selectedKey &&
      !next.some((occurrence) => key(occurrence) === selectedKey) &&
      result.removed.some((id) => removedBy(id, wasSelected))
    ) {
      // Match the replacement to the selected occurrence, not just
      // its Series: a moved Series returns every Occurrence under
      // the new Calendar, all sharing the UID. Only when no exact
      // recurrence match exists (identities shifted) fall back to a
      // UID match that is unambiguous.
      const sameUid = result.upserted.filter((view) => view.id.uid === wasSelected.id.uid)
      const byStart = selectStart
        ? sameUid.filter(
            (view) =>
              typeof view.start === 'object' &&
              (wallAt(view.start.instantUtc, zone) === selectStart ||
                view.start.instantUtc.startsWith(selectStart)),
          )
        : []
      // The requested start wins over the identity match when the
      // caller told us where the occurrence was sent: after a
      // day-shifting move, the preceding occurrence can acquire the
      // selected one's old recurrence ID.
      const moved =
        (selectStart && byStart.length === 1 ? byStart[0] : undefined) ??
        sameUid.find((view) => view.id.recurrenceId === wasSelected.id.recurrenceId) ??
        (byStart.length === 1 ? byStart[0] : undefined) ??
        (sameUid.length === 1 && sameUid[0].id.calendarId !== wasSelected.id.calendarId
          ? sameUid[0]
          : undefined)
      if (moved) selectedKey = key(moved)
    }
    reloadCalendar()
  }

  /** Applies a core mutation and reports its result. */
  async function change(
    /** Worded where it is shown: the language may change meanwhile. */
    label: () => string,
    apply: () => Promise<MutationResult>,
    selectStart?: string,
  ) {
    try {
      const result = await apply()
      absorb(result, selectStart)
      say(label, result.undo)
      return result
    } catch (err) {
      fail(err)
      reloadCalendar()
      return null
    }
  }

  /** Creates an Event. */
  function create(label: () => string, event: NewEvent) {
    return change(label, () => commands.createEvent(event, zone))
  }

  /** Creates an Event that is drawn at once: a preview of its own, held until
   * the core answers, then the real Occurrence replaces it (#221, #241
   * review). An all-day preview is drawn from dates; a timed one keeps the
   * instants a repeated-hour choice named. */
  async function createDrawn(label: () => string, event: NewEvent) {
    const { title, start, end, allDay } = event
    const wallOf = (moment: typeof start) => {
      const wall = typeof moment === 'string' ? moment : moment.local
      return allDay || !wall.includes('T') ? `${wall.slice(0, 10)}T00:00` : wall.slice(0, 16)
    }
    const instantOf = (moment: typeof start) =>
      typeof moment === 'string' ? zonedInstant(moment, zone) : moment.instantUtc
    const exact = typeof start === 'object' || typeof end === 'object'
    const mine = --createKey
    pendingCreates = [
      ...pendingCreates,
      {
        key: mine,
        card: ghostCard({
          title,
          start: wallOf(start),
          end: wallOf(end),
          ...(allDay ? { allDay: true } : {}),
          ...(exact ? { instants: { start: instantOf(start), end: instantOf(end) } } : {}),
        }),
      },
    ]
    try {
      return await create(label, event)
    } finally {
      pendingCreates = pendingCreates.filter((one) => one.key !== mine)
    }
  }

  // Booking a Time entry from an Event (#44): the dialog at its card.
  /** What the tracking dialog books: see `TrackTarget` in TrackDialog. */
  let tracking = $state<{
    target: TrackTarget
    anchor: Element | null
    opening?: number
    /** The Occurrence it was opened from: the week's own, to close the
     * dialog with it. The dialog never sees it (ADR 0024). */
    occurrence?: OccurrenceView
  } | null>(null)
  /** Numbers each editor opening: an answer belongs to the one that asked. */
  let editorOpening = 0
  /** Entry-editor openings a view leave supersedes: an `openEntry` still
   * waiting on a drop compares it before assigning `tracking`. */
  let entryOpenings = 0
  /** Refuses a work booking over a non-working Absence, naming it
   * (#128): home office and work out of office never block. Says whether
   * it blocked. */
  function blockedByAbsence(start: string, end: string): boolean {
    const blocking = blockingAbsence(absences, start, end, zone)
    if (!blocking) return false
    sayError(() =>
      t().tracking.absences.blocksWork(
        absenceSpanText(blocking),
        absenceTypeLabel(blocking.absenceType),
      ),
    )
    return true
  }
  /** Books a Time entry with no Event involved (#126). */
  function bookManual(span: { start: string; end: string }, anchor: Element | null) {
    if (!tracker || tracker.needsLogin) return
    if (blockedByAbsence(span.start, span.end)) return
    const lock = lockFor(splitWall(wallAt(span.start, zone)).day)
    if (lock) {
      say(() => t().tracking.entry.lockedBefore(lock))
      return
    }
    tracking = { target: { kind: 'manual', span }, anchor }
  }
  /** A Calendar-view booking read is in flight: repeats (key auto-repeat,
   * the command again) start no second read, and the week shows it busy
   * (#218 review). */
  let bookingManual = $state(false)
  /** Whether another surface owns the screen while the Calendar read runs:
   * the booking dialog must never open over or behind one (#218 review). */
  const anotherSurfaceOpen = () =>
    !!(tracking || bookingAbsence || editing || palette || laneOpen || absenceOpen || asking)
  /** The palette/shortcut span: the selected day (else today's, else the
   * first shown) at the current time for one hour (#126). Offered in every
   * view mode: booking needs no Time-entry lane to be visible (#218). */
  async function bookManualNow() {
    if (bookingManual) return
    if (view === 'calendar' && tracker && !tracker.needsLogin) {
      bookingManual = true
      try {
        // Calendar skips the periodic Clockodo refresh (#134): read the shown
        // week and the rolling edit lock before the booking gates below, as
        // resync does, so the dialog never opens on a stale cache (#218).
        // Navigating during a read moves the shown week: repeat until it stays.
        // The week is captured right before the refresh: a move during the
        // tracker read is part of the week read, not a reason to exit early.
        while (true) {
          await readTracker()
          const week = `${days[0]}/${days[6]}`
          try {
            await commands.refreshTimeEntries(days[0], days[6], zone)
          } catch (err) {
            // No dialog on an unverified cache: saying why beats booking blind.
            fail(err)
            return
          }
          await reloadTracking()
          if (week === `${days[0]}/${days[6]}`) break
        }
        // The refresh can lose the connection: say why nothing opens instead
        // of discarding the command silently (#218 review).
        if (!tracker) {
          sayError(() => m.lane.noTracker)
          return
        }
        if (tracker.needsLogin) {
          sayError(() => m.lane.needsLoginToBook)
          return
        }
        // The week shown is still the old one: no booking on it. The Calendar
        // view shows no Time tracking failure of its own, so say it here.
        if (trackingWeek.failure) {
          fail(trackingWeek.failure.error)
          return
        }
      } finally {
        bookingManual = false
      }
      // A surface opened while the read ran owns the screen: do not stack
      // another on top of it (#218 review).
      if (anotherSurfaceOpen()) return
    }
    const clock = splitWall(wallAt(new Date(now).toISOString(), zone))
    const day = selectedDay ?? (visibleDays.includes(clock.day) ? clock.day : visibleDays[0])
    if (day === clock.day) {
      // Preserve the current instant: rebuilding it from wall labels
      // picks the first of a repeated hour (#126 review).
      const startMs = Math.floor(now / 60000) * 60000
      bookManual({ start: instantAt(startMs), end: instantAt(startMs + 3_600_000) }, grid ?? null)
      return
    }
    const start = wallTime(day, clock.minutes)
    bookManual(
      { start: zonedInstant(start, zone), end: zonedInstant(shiftWall(start, 60), zone) },
      grid ?? null,
    )
  }
  // Booking an Absence (#128): the same gate as manual Time entries —
  // a connected tracker that does not need login, outside the Calendar
  // view. The form opens on the selected Event's day, else today's, from
  // the week header's button (#615), the palette or the shortcut.
  let bookingAbsence = $state<{
    start: IsoDate
    anchor: Element | null
    /** The login the form opened under: an answer from a superseded one
     * is not this view's to show. */
    login: string | null
    /** The connection epoch the form opened under. */
    epoch: number
  } | null>(null)
  /** The Absence whose details are open, by id: the refreshed row is what
   * shows, never a captured copy. */
  let absenceOpen = $state<{ id: number; anchor: Element } | null>(null)
  const absenceShown = $derived.by(() => {
    const open = absenceOpen
    if (!open) return null
    return absences.find((one) => one.id === open.id) ?? null
  })
  const absenceBookable = $derived(!!tracker && !tracker.needsLogin && view !== 'calendar')
  /** Opens the form beside `anchor` on the selected Event's day, else
   * today's when shown, else the first shown day (#128). */
  function bookAbsenceNow(anchor: Element | null) {
    if (!absenceBookable) return
    // The form's anchor stays pressable while it is open: a new form would
    // drop the draft, and let an uncertain booking be sent again.
    if (bookingAbsence) return
    const clock = splitWall(wallAt(new Date(now).toISOString(), zone))
    const day =
      selectedDay && visibleDays.includes(selectedDay)
        ? selectedDay
        : visibleDays.includes(clock.day)
          ? clock.day
          : visibleDays[0]
    const lock = lockFor(day)
    if (lock) {
      say(() => t().tracking.entry.absencesLockedBefore(lock))
      return
    }
    absenceOpen = null
    bookingAbsence = { start: day, anchor, login: tracker?.email ?? null, epoch: loginEpoch }
  }
  /** An Absence booked (#128): shown at once with the status Clockodo
   * assigned it. Read-only afterwards, like a Time entry in the lane.
   * `opening` is the form that asked: a later form opened meanwhile (the
   * first one dismissed by an outside press) is not closed by this
   * answer, so its draft survives. */
  function absenceBooked(absence: AbsenceView, opening: NonNullable<typeof bookingAbsence>) {
    if (bookingAbsence === opening) bookingAbsence = null
    // An answer from a superseded connection is not this view's to show:
    // the reload below reconciles whatever the new one holds.
    if (opening.epoch === loginEpoch && opening.login === (tracker?.email ?? null)) {
      absences = [...absences.filter((one) => one.id !== absence.id), absence]
      say(() => bookedAbsenceText(absence))
    }
    reloadTracking()
  }

  // Only the combined view tracks from an Event (#134, #568): `c`, the
  // palette's and popover's tracking commands all read this one gate.
  // It asks Calendar facts and whether a tracker is connected; login, edit
  // lock and Absences are the dialog's to refuse (ADR 0024).
  // `c` books from an Event; it never opens an entry (ADR 0019).
  const offersTracking = (occurrence: OccurrenceView) =>
    view === 'combined' &&
    !!tracker &&
    calendarEntry(occurrence).trackable() &&
    !occurrence.allDay &&
    !isGhost(occurrence)

  /** Opens the booking dialog at the Event's card. */
  async function track(occurrence: OccurrenceView) {
    if (!offersTracking(occurrence)) return
    if (typeof occurrence.start === 'string' || typeof occurrence.end === 'string') return
    select(occurrence)
    closePopover()
    tracking = {
      target: {
        kind: 'mapping',
        span: { start: occurrence.start.instantUtc, end: occurrence.end.instantUtc },
        category: leadingCategory(occurrence),
      },
      anchor: cardElement(occurrence),
      occurrence,
    }
  }

  function booked(result: Booked, key: number | null, outcome?: CoveredOutcome) {
    // This answer, and only it, confirms the entry it named (#241 review).
    entryWrites.booked(result.entry, key)
    outcome?.deleted.forEach(entryWrites.deleted)
    tracking = null
    // The lists and last-used choice may have moved with this booking.
    choiceCache.invalidate()
    // A covered deletion that stopped the run gets the one toast (#616):
    // the booking stands, the entry comes back from Clockodo.
    if (outcome?.failure) {
      sayError(outcome.failure, result.undo)
      void resync()
      return
    }
    say(() => bookedText(result.entry, 'Booked', outcome?.deleted.length ?? 0), result.undo)
    // The reload below is newer than any pull begun before this answer, so
    // it reconciles from Clockodo instead of undoing it.
    reloadTracking()
  }

  /** The edit lock's first editable day, when a Display-zone day falls
   * before it; null when it is editable, no lock is known, or the tracker
   * needs login (its stored lock may be stale). Core pre-flights the same
   * days from the zone every write carries (#126 review), so the lane, the
   * editor and a drop agree. */
  const lockFor = (day: string): string | null =>
    tracker?.needsLogin ? null : editLockFor(day, tracker?.editLock)
  const entryLock = (entry: TimeEntryView): string | null =>
    lockFor(splitWall(wallAt(entry.start, zone)).day)

  /** Lane days a new Time entry cannot start on, with the lock that refuses
   * them (#331). The lane's surface there is not-allowed; Time entries drawn
   * above it stay clickable for their details. */
  const lockedLane = $derived(
    [...laneDays].flatMap((day) => {
      const lock = lockFor(visibleDays[day])
      return lock ? [{ day, lock }] : []
    }),
  )

  /** Why a lane entry is read-only here, if it is (#126): shown in the
   * editor, and refused again core-side. The one shared rule lives in the
   * Time tracking domain (#616), so the booking dialog offers no deletion
   * the lane would refuse. */
  const entryReason = (entry: TimeEntryView) => entryReadOnlyReason(entry, readOnlyContext)

  const entryById = (id: number) => shownTimeEntries.find((one) => one.id === id)

  const entryChoiceOf = choiceOfEntry

  /** Opens the editor on a lane entry, or a copy of it (#126). */
  async function openEntry(
    entry: TimeEntryView,
    apply: 'update' | 'create',
    anchor: Element | null = grid ?? null,
    prior: TimeEntryView = entry,
  ) {
    // A preceding drop applies first, so this opens on settled fields;
    // a pending placement passed in (prior !== entry) keeps its fields
    // (#126 review).
    const placedByDrag = prior !== entry
    const opening = entryOpenings
    await entryDrops
    // The view was left while waiting: this opening is obsolete, and a
    // newer one (if any) owns the editor now.
    if (opening !== entryOpenings) return
    if (!placedByDrag) {
      const settled = entryById(entry.id) ?? entry
      entry = apply === 'update' ? settled : entry
      prior = settled
    }
    tracking = {
      target: { kind: 'entry', entry, prior, apply, reason: entryReason(entry) },
      anchor,
      opening: ++editorOpening,
    }
  }

  /** An edit landed (#126). */
  function edited(result: Booked, opening?: number, outcome?: CoveredOutcome) {
    // An answer belongs to the opening that asked: a later editor stays
    // open, and a reopened entry is not focused by an older save (#517).
    const current = tracking?.opening === opening
    if (current) tracking = null
    choiceCache.invalidate()
    outcome?.deleted.forEach(entryWrites.deleted)
    const returnFocus = current && dismissedOutsideOpening !== opening
    if (dismissedOutsideOpening === opening) dismissedOutsideOpening = null
    // A covered deletion that stopped the run gets the one toast (#616),
    // as in `booked` above.
    if (outcome?.failure) {
      sayError(outcome.failure, result.undo)
      void resync().then(() => {
        if (returnFocus) void focusEntry(result.entry.id)
      })
      return
    }
    say(() => bookedText(result.entry, 'Updated', outcome?.deleted.length ?? 0), result.undo)
    void reloadTracking().then(() => {
      if (returnFocus) void focusEntry(result.entry.id)
    })
  }

  /** The editor opening dismissed by an outside press: its late save
   * returns no focus. Tied to the opening, not the entry, so reopening the
   * same entry starts clean. */
  let dismissedOutsideOpening: number | null = null

  /** Hands the keyboard back to an entry's run button, once drawn: the
   * pressed part when it survived, else the first part of that entry. */
  const focusEntry = (id: number, anchor?: Element | null, closing?: Element | null) =>
    tick().then(() => {
      // Never yank focus from where the user moved it meanwhile. The editor
      // being closed is still mounted during its outro, so focus inside it
      // counts as here; another popover does not (#517 review).
      const active = document.activeElement as HTMLElement | null
      if (
        active &&
        active !== document.body &&
        active.dataset?.key !== `${LANE_PREFIX}${id}` &&
        !(closing && closing.contains(active))
      )
        return
      const target =
        anchor instanceof HTMLElement &&
        anchor.isConnected &&
        anchor.dataset.key === `${LANE_PREFIX}${id}`
          ? anchor
          : document.querySelector<HTMLElement>(`[data-key="${LANE_PREFIX}${id}"]`)
      target?.focus()
    })

  /** Closes the entry editor: the entry that opened it takes the focus
   * back, so the keyboard keeps working on it (WebKit does not focus a
   * button on click). An outside press means the user moved on. */
  function closeTracking(cause?: 'outside') {
    const target = tracking?.target
    const anchor = tracking?.anchor
    // Captured before the dialog goes: the outro keeps it mounted.
    const closing = (document.activeElement as HTMLElement | null)?.closest('.pop') ?? null
    dismissedOutsideOpening = cause === 'outside' ? (tracking?.opening ?? null) : null
    tracking = null
    if (target?.kind === 'entry' && cause !== 'outside')
      void focusEntry(target.entry.id, anchor, closing)
  }

  /** The deletion landed: settle it for good (#221). Only the editor that
   * asked closes: one opened meanwhile stays (#588). */
  function deleted(entryId: number, undo: number | null, opening?: number) {
    entryWrites.deleted(entryId)
    if (tracking?.opening === opening) tracking = null
    choiceCache.invalidate()
    say(() => m.toast.deletedEntry, undo)
    // The reload below is newer than any pull begun before this answer.
    reloadTracking()
  }

  /** A Time-entry write failed: never keep claiming it, and reconcile from
   * the authority (Clockodo), which may still have landed it (#221). Only
   * the failed operation is settled; another in flight keeps its display. */
  function pendingFailed(failed: PendingFailure) {
    entryWrites.failed(failed)
    void resync()
  }

  // The popover: an existing Occurrence's, or a new Event's.
  let editing = $state<{
    occurrence: OccurrenceView | null
    detail: OccurrenceDetail | null
    draft: Draft
    focusOn?: 'title' | 'attendees' | 'find-time'
  } | null>(null)
  let anchorOf = $state<Element | null>(null)
  // A core refusal of the last save, shown in the popover it kept open.
  let saveError = $state<ApiError | null>(null)
  const cardElement = (occurrence: OccurrenceView | null) =>
    document.querySelector(`[data-key="${CSS.escape(occurrence ? key(occurrence) : 'ghost')}"]`)

  /** The open popover's detail reads, and its session: every open and
   * close starts a new one, so whatever waited across it can tell. */
  const detailReader = createDetailReader({ getOccurrence: commands.getOccurrence })
  const popoverSession = () => detailReader.snapshot().session
  detailReader.onChange(({ detail, failure }) => {
    const current = editing
    if (!current?.occurrence) return
    if (failure) {
      // With no detail at all the popover would be empty: a failed open
      // closes it and reports. After a Reply's refresh, a deleted
      // Invitation takes its Reply with it and closes quietly; a failure
      // there with no detail closes and reports too. A transient error
      // keeps the detail already shown.
      if (failure.during === 'open') {
        if (current.detail === null) {
          editing = null
          fail(failure.error)
        }
      } else if (apiError(failure.error).kind === 'notFound') {
        closePopover()
      } else if (current.detail === null) {
        closePopover()
        fail(failure.error)
      }
    } else if (detail && detail !== current.detail) {
      // The first detail seeds the draft; a later one never overwrites a
      // draft the user has worked on. A reload while the read was pending
      // may have refreshed the Occurrence (its read-only state): `current`
      // keeps that one.
      editing =
        current.detail === null
          ? {
              ...current,
              detail,
              draft: {
                ...current.draft,
                location: detail.location ?? '',
                description: detail.description ?? '',
                categories: detail.occurrence.categories,
                class: detail.occurrence.class,
                transparency: detail.occurrence.transparency,
                reminders: detail.reminders,
              },
            }
          : { ...current, detail }
    }
  })

  function openPopover(
    occurrence: OccurrenceView,
    focusOn: 'title' | 'attendees' | 'find-time' = 'title',
  ) {
    select(occurrence)
    const times = span(occurrence) ?? {
      start: `${occurrence.start}T00:00`,
      end: `${occurrence.end}T00:00`,
    }
    const draft: Draft = {
      title: occurrence.title,
      location: '',
      description: occurrence.description ?? '',
      categories: occurrence.categories,
      class: occurrence.class,
      transparency: occurrence.transparency,
      calendarId: occurrence.id.calendarId,
      ...times,
    }
    anchorOf = cardElement(occurrence)
    saveError = null
    editing = { occurrence, detail: null, draft, focusOn }
    return detailReader.open(occurrence.id, zone)
  }

  /** Why no new Event can be made: nothing shown is writable, nothing is
   * writable at all (only Subscriptions, say), or there is no Calendar. */
  const noWritableReason = () =>
    writableCalendars.length
      ? () => m.toast.noneShown
      : calendars.length
        ? () => m.toast.noneWritable
        : () => m.toast.noAccount

  /** Opens a new Event's popover on the ghost. */
  function openNew(start: WallTime, end: WallTime, title = '', calendarId?: number) {
    const chosen = writableCalendars.some((calendar) => calendar.id === calendarId)
    if (!chosen && defaultCalendars.length === 0) {
      ghost = null
      if (!calendarsLoaded) return
      return say(noWritableReason())
    }
    ghost = { title, start, end }
    detailReader.close()
    saveError = null
    select(null)
    const target = chosen ? calendarId! : defaultCalendars[0].id
    editing = {
      occurrence: null,
      detail: null,
      draft: {
        title,
        location: '',
        description: '',
        categories: [],
        class: 'public',
        transparency: 'busy',
        start,
        end,
        reminders: startingReminders(calendars, target),
        calendarId: target,
      },
    }
    // The ghost card is drawn after this tick.
    anchorOf = null
    queueMicrotask(() => (anchorOf = cardElement(null)))
  }

  function closePopover() {
    detailReader.close()
    editing = null
    ghost = null
    saveError = null
  }

  async function saveEdit(saved: Saved) {
    const current = editing
    // An explicit save supersedes any staged move on the card: take
    // its preview back and disarm the timer, or the timer would ask
    // about the obsolete staged times after this save lands.
    if (stagedTimer) clearTimeout(stagedTimer)
    if (staged) {
      unmove(staged.occurrence)
      staged = null
    }
    if (!current) return
    if (!current.occurrence) {
      closePopover()
      const {
        title: savedTitle,
        location,
        description,
        categories,
        class: eventClass,
        transparency,
        start: savedStart,
        end: savedEnd,
        reminders,
        recurrence,
        attendees,
      } = saved.fields
      const title = savedTitle ?? ''
      const start = savedStart ?? ''
      const end = savedEnd ?? ''
      const event = {
        calendarId: saved.calendarId,
        title,
        start,
        end,
        ...(reminders ? { reminders } : {}),
        ...(recurrence?.action === 'set' ? { recurrence: recurrence.rule } : {}),
        ...(saved.allDay ? { allDay: true } : {}),
        ...(location ? { location } : {}),
        ...(description ? { description } : {}),
        ...(categories?.length ? { categories } : {}),
        ...(attendees?.after.length ? { attendees: attendees.after } : {}),
        ...(eventClass && eventClass !== 'public' ? { class: eventClass } : {}),
        ...(transparency && transparency !== 'busy' ? { transparency } : {}),
      }
      ghost = null
      const result = await createDrawn(() => m.toast.created(title), event)
      if (result?.upserted[0]) select(result.upserted[0])
      return
    }
    const id = current.occurrence.id
    const title = saved.fields.title ?? current.occurrence.title
    // The popover stays open until the core answers: a refusal (an end date
    // before the Series start, say) keeps the rule and the other draft
    // edits, and shows the reason there. A popover opened meanwhile is
    // newer and is left alone.
    const mine = popoverSession()
    try {
      const result = await commands.updateEvent(id, saved.fields, saved.scope, zone)
      absorb(
        result,
        typeof saved.fields.start === 'string'
          ? saved.fields.start
          : saved.fields.start?.local.slice(0, 16),
      )
      say(() => m.toast.saved(title), result.undo)
      if (mine === popoverSession()) closePopover()
    } catch (err) {
      if (mine === popoverSession()) {
        saveError = apiError(err)
      } else {
        fail(err)
      }
      reloadCalendar()
    }
  }

  /** Re-reads the open popover's detail after a Reply changed its state. */
  function refreshDetail() {
    if (!editing?.occurrence) return
    return detailReader.refresh(zone)
  }

  /** Replies and retries go out in the order they were asked: the backend's
   * mutex serializes acquisition, not the user's clicks. */
  let replying: Promise<unknown> = Promise.resolve()
  function inReplyOrder<T>(work: () => Promise<T>): Promise<T> {
    const run = replying.then(work)
    replying = run.catch(() => {})
    return run
  }

  /** What Undo and Redo would turn next, for the palette to name. */
  let undoState = $state<UndoState>({})
  let undoReads = 0
  async function readUndoState() {
    const read = ++undoReads
    try {
      const state = await commands.getUndoState()
      if (read === undoReads) undoState = state
    } catch {
      // Naming the action is a convenience; undoing it reports its errors.
    }
  }

  let undoing = false
  /** Undoes or redoes `action`, or with none named, whatever is next once
   * every move already made has been sent. */
  async function turn(verb: 'undo' | 'redo', action?: number) {
    if (undoing) {
      sayError(() => m.undo.running)
      return
    }
    undoing = true
    const focused = document.activeElement
    try {
      await moving
      const id = action ?? (await commands.getUndoState())[verb]?.id
      if (id === undefined) return
      const { outcome, changed } = await commands[verb](id, zone)
      if (changed) absorb(changed)
      const message = () => outcomeText(verb, outcome).message
      if (outcomeText(verb, outcome).refused) sayError(message)
      else say(message)
    } catch (err) {
      fail(err)
    } finally {
      undoing = false
      void readUndoState()
    }
    // The toast's button, or the card, went away with the focus on it - unless
    // the user has moved on meanwhile.
    await tick()
    const lost = !document.activeElement || document.activeElement === document.body
    if (lost && focused && focused !== document.body && !focused.isConnected)
      grid?.focus({ preventScroll: true })
  }

  /** Answers an Invitation, at one Occurrence or the whole Series. */
  async function reply(occurrence: OccurrenceView, partstat: Partstat, scope: Scope) {
    const answered =
      partstat === 'accepted' || partstat === 'tentative' ? partstat : ('declined' as const)
    const result = await inReplyOrder(() =>
      change(
        () => m.toast.answered[answered](occurrence.title),
        () => commands.replyEvent(occurrence.id, partstat, scope, zone),
      ),
    )
    if (result) await refreshDetail()
  }

  /** Re-sends a failed Reply exactly as it was queued. */
  async function retry(occurrence: OccurrenceView) {
    const result = await inReplyOrder(() =>
      change(
        () => m.toast.retriedReply(occurrence.title),
        () => commands.retryReply(occurrence.id, zone),
      ),
    )
    if (result) await refreshDetail()
  }

  /** Asks the server to send an attendee's failed Invitation again. */
  async function resend(occurrence: OccurrenceView, address: string) {
    const result = await change(
      () => m.toast.resending(address),
      () => commands.retryInvitation(occurrence.id, address, zone),
    )
    if (result) await refreshDetail()
  }

  /** Names the Occurrence only: the shell looks its link up (ADR 0012). */
  async function runMeetingAction({ id }: OccurrenceView, action: 'join' | 'copy') {
    const joins = action === 'join'
    try {
      await (joins ? commands.joinMeeting(id, zone) : commands.copyMeeting(id, zone))
      if (!joins) say(() => m.toast.copiedLink)
    } catch (err) {
      const reason = messageOf(err)
      sayError(() => (joins ? m.toast.openFailed(reason()) : m.toast.copyFailed(reason())))
    }
  }

  /** Settles a Conflict; the core's announcement re-reads the week. */
  let settling = $state(false)
  async function settle(changeId: number, how: 'retry' | 'discard') {
    // One decision per Conflict: a second click must not send the other one.
    if (settling) return
    settling = true
    try {
      await (how === 'retry'
        ? commands.retryPendingChange(changeId)
        : commands.discardPendingChange(changeId))
      closePopover()
      say(() => (how === 'retry' ? m.toast.retriedChange : m.toast.discardedChange))
    } catch (err) {
      fail(err)
    } finally {
      settling = false
    }
    reloadCalendar()
  }

  /** The user has seen what the organizer changed. */
  async function dismissChanges(occurrence: OccurrenceView, shown: InvitationChange[]) {
    try {
      await commands.dismissInvitationChanges(occurrence.id, shown, zone)
    } catch (err) {
      fail(err)
    }
    await reloadCalendar()
    await refreshDetail()
  }

  // Scope asked at a card before a Series is deleted.
  let asking = $state<{
    occurrence: OccurrenceView
    action: 'move' | 'delete'
    /** Asked for the whole Meeting, instead of which Occurrences. */
    whole?: boolean
    /** The scopes to offer, when not every one applies. */
    available?: Scope[]
    apply: (scope: Scope) => void
    revert: () => void
  } | null>(null)

  /** Saves new times. The copy drawn while dragging goes as the change
   * is sent: from then on the grid shows what the core answers (ADR 0007). */
  // Moves go out one after another: two quick drops are absolute times,
  // and the later one must land last. A move's preview stays until the
  // core has answered, so a drag started meanwhile starts where it shows.
  let moving: Promise<unknown> = Promise.resolve()

  /** A Series move staged on its card, scope not yet asked: keyboard
   * nudges accumulate here (one question for several), a drop lands
   * here too. The card shows the staged times via `moved`. */
  let staged: {
    occurrence: OccurrenceView
    start: WallTime
    end: WallTime
    length: number
  } | null = null
  let stagedTimer: ReturnType<typeof setTimeout> | null = null

  /** A cancelled drag took its preview away with `unmove`; if the
   * dragged card is the staged one, put its staged preview back so
   * the displayed time and the staged target stay together. */
  function restoreStagedPreview(occurrence: OccurrenceView) {
    if (staged && key(staged.occurrence) === key(occurrence)) {
      show(occurrence, staged.start, staged.end, staged.length)
    }
  }

  function askStaged() {
    if (!staged) return
    // Never replace an open popover or another prompt (e.g. Delete):
    // ask again once that surface closes.
    if (asking || editing || palette || drag || paused) {
      if (stagedTimer) clearTimeout(stagedTimer)
      stagedTimer = setTimeout(askStaged, 600)
      return
    }
    const pending = staged
    anchorOf = cardElement(pending.occurrence)
    asking = {
      occurrence: pending.occurrence,
      action: 'move',
      apply: (scope) => {
        asking = null
        if (staged === pending) staged = null
        if (stagedTimer) clearTimeout(stagedTimer)
        void commitMove(pending.occurrence, pending.start, pending.end, scope, pending.length)
      },
      revert: () => {
        asking = null
        if (staged === pending) staged = null
        unmove(pending.occurrence)
      },
    }
  }

  function commitMove(
    occurrence: OccurrenceView,
    start: WallTime,
    end: WallTime,
    scope?: Scope,
    length: number = wallMinutes(start, end),
  ) {
    // A drop never lands its start on a day that isn't drawn.
    if (!weekendDrawn && isWeekendDay(weekRule, start.slice(0, 10) as IsoDate)) {
      unmove(occurrence)
      return say(() => m.toast.showWeekendFirst) ?? Promise.resolve()
    }
    // A Series asks its scope at the card first (decision #8); the
    // preview stays drawn until the scope lands or is taken back.
    if (occurrence.isSeries && !scope) {
      // One question at a time: a drop while another move's scope is
      // being asked takes its own preview back instead of replacing it.
      if (asking) {
        unmove(occurrence)
        return Promise.resolve()
      }
      // A different card is already staged: ask about it first and
      // take this drop's preview back, so neither preview is orphaned.
      if (staged && key(staged.occurrence) !== key(occurrence)) {
        unmove(occurrence)
        if (stagedTimer) clearTimeout(stagedTimer)
        askStaged()
        return Promise.resolve()
      }
      staged = { occurrence, start, end, length }
      askStaged()
      return Promise.resolve()
    }
    return queueMove(occurrence, start, end, scope ?? 'all', length)
  }

  /** Draws a move at once and queues its write behind every earlier one:
   * each carries absolute times, so the last press lands last. The write
   * clears only the preview it drew, never a later press's. */
  function queueMove(
    occurrence: OccurrenceView,
    start: WallTime,
    end: WallTime,
    scope: Scope,
    length: number,
  ) {
    // The wall times were computed in this zone; keep it even if the
    // display zone changes while the write waits behind earlier ones.
    const targetZone = zone
    const owner = show(occurrence, start, end, length)
    queuedPreviews.set(key(occurrence), { owner, preview: moved.get(key(occurrence))! })
    const fields: EventFields = { start, end }
    const sent = moving.then(() =>
      change(
        () => m.toast.moved(occurrence.title),
        () => commands.updateEvent(occurrence.id, fields, scope, targetZone),
        start,
      ).finally(() => settlePreview(occurrence, owner)),
    )
    moving = sent.catch(() => {})
    return sent
  }

  /** The keys of every Occurrence a Delete's scope covers, over what the
   * range holds (#241 review): just the one; the whole Series by uid; or,
   * for "this and following", every Occurrence whose recurrence identity is
   * at or after the chosen one's — as the core's truncate cuts, wherever a
   * move took it. */
  function coveredBy(id: OccurrenceId, scope: Scope): string[] {
    if (scope === 'thisOne') return [keyOf(id)]
    const series = occurrences.filter(
      (one) => one.id.calendarId === id.calendarId && one.id.uid === id.uid,
    )
    if (scope === 'all') return series.map(key)
    const cut = id.recurrenceId ?? ''
    return series.filter((one) => (one.id.recurrenceId ?? '') >= cut).map(key)
  }

  /** Deletes the Occurrence, asking first where more than its card goes or
   * the Meeting is someone else's; `reask` asks about an Invitation too. */
  function remove(occurrence: OccurrenceView, reask = false) {
    if (!deletable(occurrence)) return say(() => readOnlyReason(occurrence))
    // A staged move's timer must not replace this Delete prompt.
    if (stagedTimer) clearTimeout(stagedTimer)
    if (staged) {
      unmove(staged.occurrence)
      staged = null
    }
    const run = (scope: Scope) => {
      // Gone at once, before the core answers (#221): every Occurrence the
      // chosen scope covers, and only this request's hide (#241 review).
      const request = { id: occurrence.id, scope }
      deletingScopes = [...deletingScopes, request]
      return change(
        () => m.toast.deleted(occurrence.title),
        () => commands.deleteEvent(occurrence.id, scope, zone),
      ).finally(() => {
        deletingScopes = deletingScopes.filter((one) => one !== request)
      })
    }
    closePopover()
    // An Invitation is the organizer's Series: the whole resource goes,
    // never a scope that would rewrite their Event. A retained Override
    // (a card of its own in a resource that no longer repeats) goes alone;
    // the former Primary stays.
    if (occurrence.isInvitation && !reask) return run('all')
    // Any other read-only Event that can be deleted, and that the user does
    // not organize, is someone else's Meeting. It goes whole too, but never
    // unasked: they are not in it, and the server may tell those who are.
    const isTheirs = (one: OccurrenceView) => one.readOnly && !one.unscheduled
    const theirs = isTheirs(occurrence)
    if (!occurrence.isSeries && !theirs) return run(occurrence.isOverride ? 'thisOne' : 'all')
    anchorOf = cardElement(occurrence)
    asking = {
      occurrence,
      action: 'delete',
      whole: theirs,
      available: theirs ? ['all'] : undefined,
      apply: (scope) => {
        asking = null
        // A sync may have made it someone else's Meeting while this asked:
        // the answer was not given for that, so ask again.
        const now = occurrences.find(
          ({ id }) => id.calendarId === occurrence.id.calendarId && id.uid === occurrence.id.uid,
        )
        if (now && !theirs && isTheirs(now)) return remove(now, true)
        select(null)
        run(scope)
      },
      revert: () => (asking = null),
    }
  }

  /** A new one-off Event with the fields a copy keeps: never the repeat, the
   * attendees or an answer to an Invitation. */
  const copyOfEvent = (
    title: string,
    { occurrence, location, description, reminders }: OccurrenceDetail,
    placed: Pick<NewEvent, 'calendarId' | 'start' | 'end' | 'allDay'>,
  ): NewEvent => ({
    ...placed,
    title,
    ...(location ? { location } : {}),
    ...(description ? { description } : {}),
    // One line each: the core reads a newline in a Category but writes none.
    ...(occurrence.categories.length
      ? { categories: occurrence.categories.map((one) => one.replace(/\p{Cc}+/gu, ' ')) }
      : {}),
    // An absent class reads as Public: a Private Event's copy must name it.
    ...(occurrence.class !== 'public' ? { class: occurrence.class } : {}),
    ...(occurrence.transparency !== 'busy' ? { transparency: occurrence.transparency } : {}),
    ...(reminders.length ? { reminders } : {}),
  })

  /** Ends for a new Event that starts at `start` and really lasts `elapsed`
   * milliseconds. Wall times, but an end they can't name is given as its
   * instant: one off the full minute, or in a repeated hour's second pass. */
  function endsOf(start: WallTime, elapsed: number): Pick<NewEvent, 'start' | 'end'> {
    const from = zonedInstant(start, zone)
    const named = (instantUtc: string) => {
      const wall = wallAt(instantUtc, zone)
      return zonedInstant(wall, zone) === instantUtc
        ? wall
        : { local: `${wall}:${instantUtc.slice(17, 19)}`, zoneId: zone, instantUtc }
    }
    return { start: named(from), end: named(instantAt(Date.parse(from) + elapsed)) }
  }

  function duplicateTomorrow(occurrence: OccurrenceView) {
    const times = span(occurrence)
    if (!times) return
    const placed = {
      calendarId: occurrence.id.calendarId,
      ...endsOf(shiftWall(times.start, 24 * 60), times.elapsed),
    }
    commands
      .getOccurrence(occurrence.id, zone)
      .then((detail) =>
        create(
          () => m.toast.duplicated(occurrence.title),
          copyOfEvent(occurrence.title, detail, placed),
        ),
      )
      .catch(fail)
  }

  // Copy and paste (#759): one copied item, as it was when copied. It stays
  // in tca: the system clipboard is neither read nor written.
  type Copied = { title: string } & (
    | { kind: 'event'; occurrence: OccurrenceView; detail: OccurrenceDetail }
    | { kind: 'entry'; entry: TimeEntryView }
  )
  let copied = $state.raw<Copied | null>(null)
  /** The copies still being read, settled in the order they were made: a paste
   * waits for them, and learns whether the last one succeeded. */
  let copying: Promise<boolean> | null = null
  function settleCopy(read: Promise<Copied>) {
    const settle = read.then(
      (item) => () => {
        copied = item
        say(() => m.toast.copied(item.title))
        return true
      },
      (err: unknown) => () => {
        fail(err)
        return false
      },
    )
    const mine = Promise.resolve(copying).then(async () => (await settle)())
    copying = mine
    void mine.then(() => {
      if (copying === mine) copying = null
    })
  }
  function copyEvent(occurrence: OccurrenceView) {
    const { title } = occurrence
    settleCopy(
      commands
        .getOccurrence(occurrence.id, zone)
        .then((detail) => ({ kind: 'event', title, occurrence, detail })),
    )
  }
  /** Copies the focused Time entry, else the selected Event: whether there
   * was one. */
  function copySelection(entry: TimeEntryView | null): boolean {
    if (entry) copyEntry(entry)
    else if (selected) copyEvent(selected)
    else return false
    return true
  }
  /** Why a Time entry can't be copied. The edit lock and a login still owed
   * keep it from changing, not from being repeated on another day. */
  function copyRefusal(entry: TimeEntryView) {
    const reason = entryReason(entry)
    return reason && reason.why !== 'locked' && reason.why !== 'needsLogin' ? reason : null
  }
  function copyEntry(entry: TimeEntryView) {
    const refusal = copyRefusal(entry)
    if (refusal) return say(() => entryReadOnlyText(refusal))
    settleCopy(Promise.resolve({ kind: 'entry', title: entryTitle(entry), entry }))
  }

  /** Where the pointer is while it is over the week, for a paste: kept as a
   * screen position, so scrolling or another week moves what it points at. */
  let pointer: { x: number; y: number; over: 'grid' | 'allDay' } | null = null
  const pointing = (over: 'grid' | 'allDay') => (event: PointerEvent) =>
    (pointer = { x: event.clientX, y: event.clientY, over })
  const pointingAway = () => (pointer = null)

  /** What the last paste selected: the paste after it may select its own. */
  let pastedKey: string | null = null
  /** Watches the view, the selection and the focus from now on. The answer
   * says whether they are still the paste's to move, not where the user moved
   * them meanwhile. */
  function watchSelection() {
    const [chosen, focus, left] = [selectedKey, document.activeElement, view]
    return () => {
      const active = document.activeElement as HTMLElement | null
      return (
        view === left &&
        (selectedKey === chosen || selectedKey === pastedKey) &&
        (!active ||
          active === focus ||
          active === document.body ||
          active.dataset.key === pastedKey)
      )
    }
  }

  /** Pastes the copied item where the pointer is, else at its own time of day
   * on the day of the selection, or today. The palette has no pointer to go
   * by. */
  async function paste(focused: TimeEntryView | null, byPointer: boolean) {
    // Everything the key press meant is read now: a copy may still be loading.
    const pointed = byPointer && pointer ? pointAt(pointer.x, pointer.y, Math.floor) : null
    const slot = pointer?.over === 'grid' ? pointed : null
    const day = pointed
      ? splitWall(pointed).day
      : focused
        ? entryDay(focused)
        : (selectedDay ?? today)
    const week = days
    const untouched = watchSelection()
    // The copy this paste was for failed, and said so: an older one is not
    // what was asked for.
    if (copying && !(await copying)) return
    const item = copied
    if (!item) return
    /** Shows the week the paste lands in, unless the user has gone to another
     * since: nothing is pasted out of sight. Says whether it moved. */
    const showWeekOf = (target: IsoDate) => {
      if (days !== week || days.includes(target)) return false
      anchor = target
      return true
    }
    if (item.kind === 'event') {
      if (view === 'entries') return say(() => m.toast.eventsNotShown(m.views.combined))
      const times = span(item.occurrence)
      const start = times && (slot ?? wallTime(day, splitWall(times.start).minutes))
      const onDay = start ? splitWall(start).day : day
      if (hiddenWeekend(onDay)) return
      const own = item.occurrence.id.calendarId
      const calendarId = writableCalendars.some((one) => one.id === own)
        ? own
        : defaultCalendars[0]?.id
      if (calendarId === undefined) return say(noWritableReason())
      showWeekOf(onDay)
      const placed = start
        ? endsOf(start, times.elapsed)
        : { allDay: true, start: onDay, end: addDays(onDay, allDayLength(item.occurrence)) }
      const result = await createDrawn(
        () => m.toast.pasted(item.title),
        copyOfEvent(item.title, item.detail, { calendarId, ...placed }),
      )
      const made = result?.upserted[0]
      if (!made || !untouched()) return
      // A focused Time entry would still be the one the keys act on.
      if (focusedId !== null) (document.activeElement as HTMLElement | null)?.blur()
      select(made)
      pastedKey = key(made)
      return
    }
    if (!tracker) return sayError(() => m.lane.noTracker)
    if (view === 'calendar') return say(() => m.toast.entriesNotShown(m.views.combined))
    if (tracker.needsLogin) return sayError(() => m.lane.needsLoginToBook)
    const { entry } = item
    const wall = slot ?? wallTime(day, splitWall(wallAt(entry.start, zone)).minutes)
    const start = zonedInstant(wall, zone)
    // Elapsed, not wall-clock, as a dragged copy keeps it (#126 review).
    const end = instantAt(Date.parse(start) + Date.parse(entry.end) - Date.parse(entry.start))
    const onDay = splitWall(wall).day
    if (splitWall(wallAt(end, zone)).day !== onDay) return say(() => m.lane.staysOnDay)
    const lock = lockFor(onDay)
    if (lock) return say(() => t().tracking.entry.lockedBefore(lock))
    if (hiddenWeekend(onDay)) return
    if (showWeekOf(onDay)) {
      // Only the shown week's Absences are known: read the new one's first.
      await tick()
      await reloadTracking()
    }
    if (blockedByAbsence(start, end)) return
    const choice = entryChoiceOf(entry)
    if (!choice) return openEntry({ ...entry, start, end }, 'create', grid ?? null, entry)
    const booked = await bookCopy(entry, choice, { start, end })
    if (!booked) return
    await tick()
    if (!untouched()) return
    pastedKey = `${LANE_PREFIX}${booked.id}`
    document.querySelector<HTMLElement>(`[data-key="${pastedKey}"]`)?.focus()
  }

  /** Refuses a paste onto a weekend day that isn't drawn, saying so. */
  function hiddenWeekend(day: IsoDate): boolean {
    if (weekendDrawn || !isWeekendDay(weekRule, day)) return false
    say(() => m.toast.showWeekendFirst)
    return true
  }
  const allDayLength = ({ start, end }: OccurrenceView) =>
    Math.round((Date.parse(String(end)) - Date.parse(String(start))) / 86_400_000)

  /** The preview generation each drawn card belongs to: a queued write
   * settles only the preview it drew. */
  const previewOwners = new Map<string, number>()
  let previewGeneration = 0
  /** The preview of each write still queued, so a cancelled drag can put
   * it back instead of leaving the core's older position. */
  const queuedPreviews = new Map<string, { owner: number; preview: Preview }>()

  function unmove(occurrence: OccurrenceView) {
    previewOwners.delete(key(occurrence))
    const next = new Map(moved)
    next.delete(key(occurrence))
    moved = next
  }
  function show(
    occurrence: OccurrenceView,
    start: WallTime,
    end: WallTime,
    length: number,
  ): number {
    const owner = ++previewGeneration
    previewOwners.set(key(occurrence), owner)
    moved = new Map(moved).set(key(occurrence), { card: at(occurrence, start, end), length })
    return owner
  }
  function settlePreview(occurrence: OccurrenceView, owner: number) {
    const k = key(occurrence)
    if (queuedPreviews.get(k)?.owner === owner) queuedPreviews.delete(k)
    if (previewOwners.get(k) === owner) unmove(occurrence)
  }
  /** Puts back the preview a cancelled drag took away: a staged Series
   * first, else the write still queued for the card. */
  function restorePreview(occurrence: OccurrenceView) {
    restoreStagedPreview(occurrence)
    const k = key(occurrence)
    if (moved.has(k)) return
    const queued = queuedPreviews.get(k)
    if (!queued) return
    moved = new Map(moved).set(k, queued.preview)
    previewOwners.set(k, queued.owner)
  }

  // Keyboard nudges draw at once and save in order: the next press reads
  // the drawn card, so quick presses accumulate without waiting for the
  // core to answer the previous one.

  /** Whether a nudge's landing would put it on an undrawn day. */
  const landsHidden = (start: WallTime, end: WallTime, resize: boolean) =>
    !weekendDrawn &&
    (isWeekendDay(weekRule, start.slice(0, 10) as IsoDate) ||
      (resize && isWeekendDay(weekRule, end.slice(0, 10) as IsoDate) && end.slice(11) !== '00:00'))

  function nudge(occurrence: OccurrenceView, startBy: number, endBy: number) {
    if (!movable(occurrence)) return say(() => unmovable(occurrence))
    const now = shown.find((one) => key(one) === key(occurrence))
    const times = now && span(now)
    if (!times) return
    const resize = startBy !== endBy
    // Read the length back from the drawn preview when there is one: its
    // spans can collapse in a repeated hour, but the length it kept is
    // the one the next press must move.
    const length = moved.get(key(occurrence))?.length ?? times.length
    const start = shiftWall(times.start, startBy)
    // A move keeps its real length; a resize goes by the shown end.
    const end = resize ? shiftWall(times.end, endBy) : shiftWall(start, length)
    // A nudge never puts the Event on a day that isn't drawn; showing
    // the weekend first is the way there.
    if (landsHidden(start, end, resize)) return say(() => m.toast.showWeekendFirst)
    // A fall-back resize can read its end before its start: refuse it.
    if (end <= start) return
    // The length a following move keeps: the real drawn span, not the wall
    // difference a spring-forward would overstate.
    const drawnLength = resize
      ? (span(at(occurrence, start, end))?.length ?? wallMinutes(start, end))
      : length
    if (occurrence.isSeries) {
      if (asking) return
      // Staging a different card settles the previous card's question
      // first, so no staged preview is ever silently replaced.
      if (staged && key(staged.occurrence) !== key(occurrence)) {
        if (stagedTimer) clearTimeout(stagedTimer)
        askStaged()
        return
      }
      // Staged on the card: several nudges are one change and one
      // question, asked when the nudging settles (or on Enter).
      show(occurrence, start, end, drawnLength)
      staged = { occurrence, start, end, length: drawnLength }
      if (stagedTimer) clearTimeout(stagedTimer)
      stagedTimer = setTimeout(askStaged, 600)
      return
    }
    void queueMove(occurrence, start, end, 'all', drawnLength)
  }

  // Pointer drags on the grid: create on empty space, move or resize a
  // card. A press that does not travel is a click.
  let grid = $state<HTMLDivElement>()
  /** A press in a drawn lane's empty strip (#126): click books one hour,
   * a drag books its span. Entries themselves keep their popover —
   * editing them is the stacked follow-up. */
  let laneDrag = $state<{
    start: WallTime
    end: WallTime
    x: number
    y: number
    travelled: boolean
  } | null>(null)
  /** The span a lane press books: the drag's (either direction) once it
   * travels, else one hour from the press. Shared by the drop and the
   * preview drawn while dragging, as a new Event's ghost is (#126). */
  function laneSpan(pending: NonNullable<typeof laneDrag>) {
    const backwards = pending.travelled && pending.end < pending.start
    return {
      from: backwards ? pending.end : pending.start,
      to: pending.travelled
        ? backwards
          ? pending.start
          : pending.end
        : shiftWall(pending.start, 60),
    }
  }
  const lanePreview = $derived.by(() => {
    if (!laneDrag) return null
    const { from, to } = laneSpan(laneDrag)
    const day = splitWall(from).day
    const column = visibleDays.indexOf(day)
    if (column < 0) return null
    const start = splitWall(from).minutes / 60
    const end = splitWall(to).day === day ? splitWall(to).minutes / 60 : 24
    return end > start ? { column, start, end } : null
  })
  let drag: {
    kind: 'create' | 'move' | 'resize'
    /** Which end a resize grabbed (#550); null for every other kind. */
    edge: ResizeEdge | null
    occurrence: OccurrenceView | null
    x: number
    y: number
    /** Minutes from the pointer to the card's start, for a move. */
    grip: number
    origin: { start: WallTime; end: WallTime; length: number }
    travelled: boolean
  } | null = null
  /** The Event end a drag is resizing, whose handle stays strong while the
   * pointer is off the card (#622). */
  let grabbed = $state<{ key: string; edge: ResizeEdge } | null>(null)

  /** A grid x as a percentage of its width, or null not yet laid out. */
  function acrossPct(x: number): number | null {
    const box = grid?.getBoundingClientRect()
    return box && box.width > 0 ? ((x - box.left) / box.width) * 100 : null
  }

  /** The wall time under a point of the grid, snapped to the nearest step, or
   * with `Math.floor` to the start of the slot it is in. */
  function pointAt(x: number, y: number, snap = Math.round): WallTime | null {
    if (!grid) return null
    const box = grid.getBoundingClientRect()
    if (box.width <= 0) return null
    const across = acrossPct(x)!
    const column = cols.findIndex(
      (column) => across >= column.left && across < column.left + column.width,
    )
    if (column < 0) return null
    const minutes = snap((((y - box.top) / HOUR) * 60) / SNAP) * SNAP
    return wallTime(visibleDays[column], Math.max(0, Math.min(24 * 60, minutes)))
  }

  /** The `data-key` prefix lane entries carry in the grid. */
  const LANE_PREFIX = 'lane:'

  /** A press on a lane entry (#126): drag to move or copy it, drag its
   * bottom edge to resize it, click to edit. Read-only entries never start
   * a drag. */
  type EntryDrag = {
    entry: TimeEntryView
    /** What the gesture changes: a move keeps the length, a resize one
     * end (#508, #550). */
    kind: 'move' | 'resize'
    /** Which end a resize grabbed; null for a move. */
    edge: ResizeEdge | null
    /** Minutes from the press point back to the entry's start. */
    offset: number
    /** The pointer's wall time at the press: a resize moves by the
     * snapped delta from it, not by the drawn box. */
    press: WallTime
    x: number
    y: number
    travelled: boolean
    /** The latest pointer point on the grid, for the drag preview. */
    point: WallTime | null
    /** Ctrl is held: a copy, which gets no "already on this Absence"
     * exception, so the preview agrees with the drop. */
    copy: boolean
  }
  let entryDrag = $state<EntryDrag | null>(null)
  /** Where a drag of `pending.entry` to `point` places it, or null when that
   * placement leaves its day. Shared by the drop and the preview drawn
   * while dragging (#126, #508). */
  function entryPlacement(pending: EntryDrag, point: WallTime) {
    const { entry } = pending
    if (pending.kind === 'resize') {
      const delta = Math.round(wallMinutes(pending.press, point) / SNAP) * SNAP
      const placed = resizeEntry(entry, delta, zone, pending.edge ?? 'end')
      if (!placed) return null
      return { startWall: wallAt(placed.start, zone), start: placed.start, end: placed.end }
    }
    const startWall = shiftWall(point, -pending.offset)
    // Move by elapsed delta from the entry's own instant, not by
    // rebuilding wall labels: in a repeated hour the labels cannot
    // tell first from second pass, but the grab's pass is the entry's
    // own (#126 review). An unchanged placement falls out as entry.start.
    const startMs =
      Date.parse(entry.start) +
      (Date.parse(zonedInstant(startWall, zone)) -
        Date.parse(zonedInstant(wallAt(entry.start, zone), zone)))
    const start = instantAt(startMs)
    // Elapsed, not wall-clock, duration: across a DST transition the
    // wall labels stretch or fold, the span of work must not (#126 review).
    const end = instantAt(startMs + (Date.parse(entry.end) - Date.parse(entry.start)))
    if (splitWall(wallAt(end, zone)).day !== splitWall(startWall).day) return null
    return { startWall, start, end }
  }
  const entryPreview = $derived.by(() => {
    if (!entryDrag?.travelled || !entryDrag.point) return null
    const placed = entryPlacement(entryDrag, entryDrag.point)
    if (!placed) return null
    // Over a blocked day nothing previews (#128): the drop would be refused.
    const landsOn = blockingAbsence(absences, placed.start, placed.end, zone)
    const alreadyOn = entryDrag.copy
      ? null
      : blockingAbsence(absences, entryDrag.entry.start, entryDrag.entry.end, zone)
    if (landsOn && landsOn.id !== alreadyOn?.id) return null
    // From the placed instant, as the drop books it, not the pointer's
    // wall label: they differ across a DST transition (#134 review).
    const startAt = splitWall(wallAt(placed.start, zone))
    const column = visibleDays.indexOf(startAt.day)
    if (column < 0) return null
    const start = startAt.minutes / 60
    const endWall = splitWall(wallAt(placed.end, zone)).minutes / 60
    const elapsed = (Date.parse(placed.end) - Date.parse(placed.start)) / 3_600_000
    const end = Math.min(24, Math.max(endWall, start + elapsed))
    return end > start ? { column, start, end } : null
  })
  /** Set by a travelled entry drag, so its trailing click does not
   * reopen the editor it just applied. */
  let suppressLaneClick = false

  /** Where a press on a Nonbusiness day's label (#600) lands in the lane it
   * covers, in hours: unsnapped, since it asks what is drawn there. Null
   * for a press on anything else. */
  function underLabel(event: MouseEvent): { column: number; hour: number } | null {
    if (!grid || !(event.target as Element).closest('.nonbusiness-label')) return null
    const across = acrossPct(event.clientX)
    if (across === null) return null
    const column = cols.findIndex(({ left, width }) => across >= left && across < left + width)
    if (column < 0) return null
    return { column, hour: (event.clientY - grid.getBoundingClientRect().top) / HOUR }
  }

  /** Whether a press landed on a refusing lane surface, or on a Nonbusiness
   * day's label over one. */
  function refusedBy(event: MouseEvent, surface: 'absence-block' | 'edit-lock'): boolean {
    if ((event.target as Element).closest(`.${surface}`)) return true
    const under = underLabel(event)
    if (!under) return false
    if (surface === 'edit-lock') return !!lockFor(visibleDays[under.column])
    return blocked.some(({ day }) => day === under.column)
  }

  /** Whether a press landed on a Nonbusiness day's label where it covers a
   * Time entry, as tall as it is drawn: neither the entry nor empty lane. */
  function coversEntry(event: MouseEvent): boolean {
    const under = underLabel(event)
    return (
      !!under &&
      runs.some(
        (run) =>
          run.day === under.column &&
          under.hour >= run.start &&
          under.hour < Math.max(run.end, run.start + MIN_CARD_HOURS),
      )
    )
  }

  function onGridDown(event: PointerEvent) {
    if (event.button !== 0 || asking || coversEntry(event)) return
    // A blocked day refuses the gesture itself (#128): its not-allowed
    // overlay is the cursor, and no lane drag starts under it.
    if (refusedBy(event, 'absence-block')) return
    // A day before the edit lock takes no new Time entry (#331): its lane
    // surface carries the not-allowed cursor too.
    if (refusedBy(event, 'edit-lock')) return
    const card = (event.target as Element).closest<HTMLElement>('[data-key]')
    // A lane entry's press owns the gesture before the card logic below
    // dismisses data-key elements that are not Occurrences (#126).
    // A fresh press consumes any stale click suppression (#126 review).
    suppressLaneClick = false
    if (card?.dataset.key?.startsWith(LANE_PREFIX) && tracker && !tracker.needsLogin && !tracking) {
      const entry = entryById(Number(card.dataset.key.slice(LANE_PREFIX.length)))
      const pressPoint = entry ? pointAt(event.clientX, event.clientY) : null
      if (entry && pressPoint && !entryReason(entry) && !dropping.has(entry.id)) {
        // An edge strip resizes that end, the rest moves (#508, #550).
        const box = card.getBoundingClientRect()
        const edge = resizeEdge(box, event.clientY)
        entryDrag = {
          entry,
          kind: edge ? 'resize' : 'move',
          edge,
          offset: wallMinutes(wallAt(entry.start, zone), pressPoint),
          press: pressPoint,
          x: event.clientX,
          y: event.clientY,
          travelled: false,
          point: null,
          copy: false,
        }
        // Capture on the pressed entry itself: capturing the whole
        // grid retargets the release and eats its click (#126 review).
        card.setPointerCapture?.(event.pointerId)
        return
      }
    }
    const occurrence = card ? (shown.find((one) => key(one) === card.dataset.key) ?? null) : null
    if (card && !occurrence) return
    const point = pointAt(event.clientX, event.clientY)
    if (!point) return
    // Empty lane strip on a day whose lane is drawn: a Time entry, not
    // an Event (#126). The shortest press is a click: one hour from it.
    if (!occurrence && tracker && !tracker.needsLogin && !tracking) {
      const column = visibleDays.indexOf(splitWall(point).day)
      const pct = acrossPct(event.clientX)
      if (column >= 0 && laneDays.has(column) && pct !== null) {
        const lane = laneBox(cols[column], laneShare)
        if (pct >= lane.left && pct <= lane.left + lane.width) {
          laneDrag = {
            start: point,
            end: point,
            x: event.clientX,
            y: event.clientY,
            travelled: false,
          }
          grid?.setPointerCapture?.(event.pointerId)
          return
        }
      }
    }
    // The Time entries view draws no Events (#134): a press the lane
    // above did not take (a needs-login lane) starts nothing there.
    if (view === 'entries') return
    let kind: 'create' | 'move' | 'resize' = 'create'
    let edge: ResizeEdge | null = null
    let origin = { start: point, end: shiftWall(point, SNAP), length: SNAP }
    if (occurrence) {
      const times = span(occurrence)
      if (!times) return
      // A keyboard preview keeps a length its wall span may not show
      // across a fall-back; the drag must start from that length.
      origin = { ...times, length: moved.get(key(occurrence))?.length ?? times.length }
      const box = card!.getBoundingClientRect()
      const grabbed = movable(occurrence) ? resizeEdge(box, event.clientY) : null
      // A continuation piece has no strip for the end it does not hold.
      const allowed = card!.dataset.edges?.split(' ').filter(Boolean) ?? []
      edge = grabbed && allowed.includes(grabbed) ? grabbed : null
      kind = edge ? 'resize' : 'move'
    }
    // Days count too: the press may be on a later day's piece of the card.
    const grip = wallMinutes(origin.start, point)
    drag = {
      kind,
      edge,
      occurrence,
      x: event.clientX,
      y: event.clientY,
      grip,
      origin,
      travelled: false,
    }
    grid?.setPointerCapture?.(event.pointerId)
  }

  /** Ends every pending press without applying it: a touch the browser
   * took over (scroll, gesture) (#126 review), or a view change. */
  function cancelGestures() {
    if (drag || laneDrag || entryDrag) window.getSelection()?.removeAllRanges()
    entryDrag = null
    laneDrag = null
    suppressLaneClick = false
    if (drag?.occurrence) {
      unmove(drag.occurrence)
      restorePreview(drag.occurrence)
    } else if (drag) ghost = null
    drag = null
    grabbed = null
  }

  /** Applies a dropped entry drag (#126): modifiers are read at the
   * drop — plain moves, `Ctrl` copies, either with `Shift` opens the
   * editor on the pending placement instead. A drop ending after
   * midnight, or an immediate one onto the edit lock, applies nothing. */
  /** Entry mutations apply one at a time, in drop order, so each drop
   * reads the fields left by the preceding one (#126 review). */
  let entryDrops: Promise<unknown> = Promise.resolve()
  /** Entries with a drop still applying: a fresh press on one waits
   * for the editor path instead of capturing stale fields. */
  const dropping = new Set<number>()

  async function dropEntry(event: PointerEvent) {
    const pending = entryDrag!
    entryDrag = null
    suppressLaneClick = true
    dropping.add(pending.entry.id)
    entryDrops = entryDrops
      .then(() => applyDrop(event, pending))
      .finally(() => {
        dropping.delete(pending.entry.id)
      })
    await entryDrops
  }

  async function applyDrop(event: PointerEvent, pending: NonNullable<typeof entryDrag>) {
    const point = pointAt(event.clientX, event.clientY)
    if (!point) return
    // Re-read the entry as the preceding drop left it.
    const fresh = entryById(pending.entry.id)
    if (!fresh) return
    pending = { ...pending, entry: fresh }
    const { entry } = pending
    // A resize never copies: Ctrl has no meaning there (#508).
    const copy = pending.kind === 'move' && event.ctrlKey
    const placement = entryPlacement(pending, point)
    if (!placement) return
    const { startWall, start, end } = placement
    const span = { start, end }
    // A drop onto a blocked day is refused, naming the Absence (#128) —
    // unless the entry already lies on that same Absence, which is only an
    // edit within its day. The press itself is blocked by the overlay.
    const landsOn = blockingAbsence(absences, start, end, zone)
    // Only a move is covered by the exception: a copy (Ctrl) is new work.
    const alreadyOn = copy ? null : blockingAbsence(absences, entry.start, entry.end, zone)
    if (landsOn && landsOn.id !== alreadyOn?.id) {
      sayError(() =>
        t().tracking.absences.blocksMove(
          absenceSpanText(landsOn),
          absenceTypeLabel(landsOn.absenceType),
        ),
      )
      return
    }
    const placed = { ...entry, ...span }
    if (event.shiftKey) {
      openEntry(placed, copy ? 'create' : 'update', grid ?? null, entry)
      return
    }
    const choice = entryChoiceOf(entry)
    if (!choice) {
      openEntry(placed, copy ? 'create' : 'update', grid ?? null, entry)
      return
    }
    const lock = lockFor(splitWall(startWall).day)
    if (lock) {
      say(() => t().tracking.entry.lockedBefore(lock))
      return
    }
    if (copy) {
      await bookCopy(entry, choice, span)
      return
    }
    try {
      const result = await commands.updateTimeEntry({
        entryId: entry.id,
        expected: timeEntrySnapshot(entry),
        choice,
        ...span,
        text: entry.text ?? '',
        zone,
      })
      // Patch the lane from the returned entry at once: the reload
      // below may lag, and a queued drop re-reads from here (#126 review).
      entryWrites.replace(result.entry.id, result.entry)
      say(
        withOverlap(() => bookedText(result.entry, 'Updated'), span, entry.id),
        result.undo,
      )
    } catch (err) {
      fail(err)
      // The drop may have landed without an answer: resync from
      // Clockodo before reloading, or the stale cache shows again.
      await resync()
      return
    }
    // A drop is an edit too: the next dialog reads again.
    choiceCache.invalidate()
    // Awaited: a queued second drop re-reads the entry as this one
    // left it, never the stale pre-move fields (#126 review).
    await reloadTracking()
  }

  /** `text`, and what of the span is tracked already by other entries. */
  function withOverlap(
    text: () => string,
    span: { start: string; end: string },
    excludeId: number,
  ) {
    const others = advisoryEntries.filter((one) => one.id !== excludeId)
    return () => [text(), overlapText(others, span.start, span.end)].filter(Boolean).join(' · ')
  }

  /** Books a copy of `entry` at `span`: new work, with no Category mapping.
   * The copy is drawn while Clockodo books it, then settled by the answer
   * (#221). Null when it failed, which is said here. */
  async function bookCopy(
    entry: TimeEntryView,
    choice: Choice,
    span: { start: string; end: string },
  ): Promise<TimeEntryView | null> {
    let result: Booked
    try {
      const fields: RequestedEntry = {
        ...span,
        customer: entry.customer,
        project: entry.project,
        service: entry.service,
        text: entry.text,
        billable: entry.billable,
        customerId: choice.customerId,
        projectId: choice.projectId,
        subprojectId: choice.subprojectId,
        serviceId: choice.serviceId,
      }
      result = await entryWrites.copy(fields, {
        category: null,
        choice,
        ...span,
        text: entry.text ?? '',
        zone,
      })
    } catch (err) {
      fail(err)
      // It may have been booked without an answer: resync from Clockodo.
      await resync()
      return null
    }
    // The copy is already in the lane: it must not overlap itself.
    say(
      withOverlap(() => bookedText(result.entry), span, result.entry.id),
      result.undo,
    )
    // The next dialog reads the lists and last-used choice again.
    choiceCache.invalidate()
    await reloadTracking()
    return result.entry
  }

  /** Keyboard writes queued per entry (#508, #518). `expected` starts as
   * what Clockodo holds at the first press and follows each write's answer,
   * so the next queued write matches it. `span` is the latest press's span,
   * drawn again over any range painted before the last write lands. A lost
   * write ends its run: the presses queued behind it are dropped, and new
   * ones are refused until the resync has drawn what Clockodo holds. */
  const entrySpanRuns = new Map<
    number,
    {
      expected: ReturnType<typeof timeEntrySnapshot>
      span: { start: string; end: string }
      queued: number
      lost: boolean
    }
  >()

  /** Alt+arrows on a focused Time entry (#508): move by a snap step or a
   * day, or with Shift resize, written like a drop. */
  function nudgeEntry(button: HTMLElement, event: KeyboardEvent) {
    const id = Number(button.dataset.key?.slice(LANE_PREFIX.length))
    const entry = entryById(id)
    if (!entry) return
    const reason = entryReason(entry)
    if (reason) return say(() => entryReadOnlyText(reason))
    let placed: { start: string; end: string } | null
    const resizing = event.shiftKey && (event.key === 'ArrowUp' || event.key === 'ArrowDown')
    if (resizing) {
      placed = resizeEntry(entry, event.key === 'ArrowUp' ? -SNAP : SNAP, zone)
    } else if (event.key === 'ArrowLeft' || event.key === 'ArrowRight') {
      // A day move lands on the next drawn day, never a hidden one.
      const from = wallClock(entry.start, zone).day
      const dir = event.key === 'ArrowRight' ? 1 : -1
      let day = from
      for (let skipped = 0; skipped < 7; skipped++) {
        day = addDays(day, dir)
        if (!isWeekendDay(weekRule, day)) break
      }
      if (!weekendDrawn && isWeekendDay(weekRule, day)) return say(() => m.toast.showWeekendFirst)
      // Elapsed minutes between the two midnights: 23 or 25 hours across a
      // DST change, so the wall clock stays put (#513 review).
      const delta =
        (Date.parse(zonedInstant(`${day}T00:00`, zone)) -
          Date.parse(zonedInstant(`${from}T00:00`, zone))) /
        60_000
      placed = moveEntry(entry, Math.round(delta), zone)
    } else {
      placed = moveEntry(entry, event.key === 'ArrowUp' ? -SNAP : SNAP, zone)
    }
    if (!placed) return say(() => (resizing ? m.lane.atLeast : m.lane.staysOnDay))
    writeEntrySpan(entry, placed)
  }

  /** Writes a keyboard move or resize (#508): the drawn entry is patched at
   * once, the write queues behind earlier entry writes, and a failure
   * resyncs and reloads. */
  function writeEntrySpan(entry: TimeEntryView, span: { start: string; end: string }) {
    const choice = entryChoiceOf(entry)
    if (!choice) return openEntry({ ...entry, ...span }, 'update', grid ?? null, entry)
    const lock = lockFor(wallClock(span.start, zone).day)
    if (lock) return say(() => t().tracking.entry.lockedBefore(lock))
    // The same Absence rule as a drop (#513 review): a move or resize never
    // lands on a blocking Absence, except one the entry already overlaps.
    const landsOn = blockingAbsence(absences, span.start, span.end, zone)
    const alreadyOn = blockingAbsence(absences, entry.start, entry.end, zone)
    if (landsOn && landsOn.id !== alreadyOn?.id)
      return sayError(() =>
        t().tracking.absences.blocksMove(
          absenceSpanText(landsOn),
          absenceTypeLabel(landsOn.absenceType),
        ),
      )
    const id = entry.id
    let run = entrySpanRuns.get(id)
    // The drawn entry is the lost write's until the resync repaints it.
    if (run?.lost) return say(() => m.lane.reloading)
    if (!run) {
      run = { expected: timeEntrySnapshot(entry), span, queued: 0, lost: false }
      entrySpanRuns.set(id, run)
    }
    run.span = span
    run.queued++
    const mine = run
    dropping.add(id)
    entryWrites.patch(id, span)
    entryDrops = entryDrops
      .then(async () => {
        // An earlier write of this run was lost: this press goes with it.
        if (mine.lost) return
        const result = await commands.updateTimeEntry({
          entryId: id,
          expected: mine.expected,
          choice,
          start: span.start,
          end: span.end,
          text: entry.text ?? '',
          zone,
        })
        mine.expected = timeEntrySnapshot(result.entry)
        // Later presses stay drawn until the last of them lands.
        if (--mine.queued > 0) return
        entrySpanRuns.delete(id)
        entryWrites.replace(id, result.entry)
        say(() => bookedText(result.entry, 'Updated'), result.undo)
        await reloadTracking()
      })
      .catch(async (err) => {
        mine.lost = true
        fail(err)
        await resync()
        entrySpanRuns.delete(id)
      })
      .finally(() => {
        // Drags stay off the entry until its last queued write settles.
        if (!entrySpanRuns.has(id)) dropping.delete(id)
        // Repeated presses keep the keyboard, but never yank focus back from
        // where the user moved it meanwhile (#513 review).
        const active = document.activeElement as HTMLElement | null
        const stillHere =
          !active || active === document.body || active.dataset?.key === `${LANE_PREFIX}${id}`
        if (stillHere)
          document.querySelector<HTMLElement>(`[data-key="${LANE_PREFIX}${id}"]`)?.focus()
      })
  }

  function onGridMove(event: PointerEvent) {
    if (entryDrag) {
      // Only a move copies; a resize has no Ctrl meaning (#508).
      if (entryDrag.kind === 'move') entryDrag.copy = event.ctrlKey
      if (Math.hypot(event.clientX - entryDrag.x, event.clientY - entryDrag.y) >= 4) {
        entryDrag.travelled = true
        const point = pointAt(event.clientX, event.clientY)
        if (point) entryDrag.point = point
      }
      return
    }
    if (laneDrag) {
      if (Math.hypot(event.clientX - laneDrag.x, event.clientY - laneDrag.y) >= 4) {
        laneDrag.travelled = true
        const point = pointAt(event.clientX, event.clientY)
        // The lane day's closing midnight is next-day 00:00: accepting
        // it books up to midnight instead of discarding the drag.
        if (
          point &&
          (splitWall(point).day === splitWall(laneDrag.start).day ||
            (splitWall(point).minutes === 0 &&
              splitWall(point).day === addDays(splitWall(laneDrag.start).day, 1)))
        ) {
          laneDrag.end = point
        }
      }
      return
    }
    if (!drag) return
    if (!drag.travelled && Math.hypot(event.clientX - drag.x, event.clientY - drag.y) < 4) return
    drag.travelled = true
    const point = pointAt(event.clientX, event.clientY)
    if (!point) return
    const { origin, occurrence } = drag
    if (drag.kind === 'create') {
      // Upward, the press point is the end: the same span either way.
      const [start, end] = point < origin.start ? [point, origin.start] : [origin.start, point]
      ghost = { title: '', start, end: end > start ? end : shiftWall(start, SNAP) }
    } else if (occurrence && movable(occurrence)) {
      if (drag.edge) grabbed = { key: key(occurrence), edge: drag.edge }
      if (drag.kind === 'resize' && drag.edge === 'start') {
        // The start keeps at most one snap step before the fixed end, and
        // never past where it already is: an Event shorter than a snap
        // step can only be extended, never lengthened by a shrink.
        const oneBefore = shiftWall(origin.end, -SNAP)
        const latest = origin.start > oneBefore ? origin.start : oneBefore
        const start = point < latest ? point : latest
        show(occurrence, start, origin.end, spanLength(occurrence, start, origin.end))
      } else if (drag.kind === 'resize') {
        const end = point > origin.start ? point : shiftWall(origin.start, SNAP)
        show(occurrence, origin.start, end, spanLength(occurrence, origin.start, end))
      } else {
        const start = shiftWall(point, -drag.grip)
        show(occurrence, start, shiftWall(start, origin.length), origin.length)
      }
    }
  }

  function onGridUp(event: PointerEvent) {
    // A gesture's press is not a text selection: drop whatever is selected
    // (a leftover from an earlier drag included).
    if (drag || laneDrag || entryDrag) window.getSelection()?.removeAllRanges()
    if (entryDrag?.travelled) {
      void dropEntry(event)
      // The trailing click may never reach the captured button; the
      // suppression is time-boxed so it cannot swallow a later click.
      setTimeout(() => (suppressLaneClick = false), 350)
      return
    }
    if (entryDrag) entryDrag = null
    if (laneDrag) {
      const pending = laneDrag
      laneDrag = null
      const { from, to } = laneSpan(pending)
      if (to > from) {
        bookManual({ start: zonedInstant(from, zone), end: zonedInstant(to, zone) }, grid ?? null)
      }
      return
    }
    const was = drag
    drag = null
    grabbed = null
    if (!was) return
    const point = pointAt(event.clientX, event.clientY)
    if (!was.travelled) {
      // A click: a card opens its popover; empty grid clears the selection.
      if (was.occurrence) openPopover(was.occurrence)
      else if (!editing) select(null)
      return
    }
    if (was.kind === 'create') {
      // Released off the grid: no new Event, as a move off it is none.
      if (!point) ghost = null
      else if (ghost) openNew(ghost.start, ghost.end)
      return
    }
    const occurrence = was.occurrence
    if (!occurrence) return
    // Released off the grid: no drop. A staged move on this card
    // keeps its preview (restored below by the caller shape).
    if (!point) {
      unmove(occurrence)
      return restorePreview(occurrence)
    }
    const preview = moved.get(key(occurrence))
    const times = span(preview?.card ?? occurrence)
    select(occurrence)
    if (!times || (times.start === was.origin.start && times.end === was.origin.end)) {
      unmove(occurrence)
      return restorePreview(occurrence)
    }
    commitMove(occurrence, times.start, times.end, undefined, preview?.length)
  }

  function onGridDouble(event: MouseEvent) {
    if (view === 'entries' || coversEntry(event)) return
    if (refusedBy(event, 'absence-block')) return
    if ((event.target as Element).closest('[data-key]')) return
    const point = pointAt(event.clientX, event.clientY)
    if (!point) return
    const { day, minutes } = splitWall(point)
    const start = wallTime(day, Math.floor(minutes / 60) * 60)
    openNew(start, shiftWall(start, 60))
  }

  // Quick create from the palette's text.
  let paletteQuery = $state('')
  const quickDraft = (query: string) => {
    const draft = parseQuick(query, today, calendars)
    if (draft?.calendarId != null) {
      if (writableCalendars.some((calendar) => calendar.id === draft.calendarId)) return draft
      // The name matched a Calendar that can't be written to (Disabled,
      // read-only or gone) — an enabled same-prefix Calendar may still
      // match. If none does, the explicit name stands and no draft is made.
      const retry = parseQuick(query, today, writableCalendars)
      return retry?.calendarId != null ? retry : null
    }
    return calendars.length && defaultCalendars.length === 0 ? null : draft
  }
  // Only the commands list reads typing as an Event: filtering the
  // Reminders or the week starts previews nothing behind the palette.
  const quick = $derived(palette && paletteList === 'commands' ? quickDraft(paletteQuery) : null)
  $effect(() => {
    const draft = quick
    untrack(() => {
      if (editing) return
      ghost = draft ? { title: draft.title, start: draft.start, end: draft.end } : null
      if (draft && !days.includes(draft.start.slice(0, 10))) anchor = draft.start.slice(0, 10)
    })
  })
  const createFromPalette = (query: string): Command | null => {
    const draft = quickDraft(query)
    if (!draft) return null
    const calendarId = draft.calendarId ?? defaultCalendars[0]?.id
    const name = calendars.find((calendar) => calendar.id === calendarId)?.name
    return {
      icon: mdiPlus,
      label: m.palette.create(
        draft.title,
        `${date(draft.start.slice(0, 10), { weekday: 'short' })} ${draft.start.slice(11)}–${draft.end.slice(11)}`,
        name,
      ),
      run: () => {
        if (calendarId === undefined) {
          ghost = null
          return say(noWritableReason())
        }
        const reminders = startingReminders(calendars, calendarId)
        const event = { ...draft, calendarId, ...(reminders.length ? { reminders } : {}) }
        // The draft's preview becomes the create's own.
        ghost = null
        void createDrawn(() => m.toast.created(draft.title), event).then(
          (result) => result?.upserted[0] && select(result.upserted[0]),
        )
      },
    }
  }

  /** Every Occurrence in time order, for Tab: only those on drawn days.
   * The Time entries view draws none, so Tab is the lane's there (#134). */
  function step(by: 1 | -1) {
    if (view === 'entries') return
    const tabbable = shown.filter((occurrence) =>
      touchesDays(occurrence, days, zone).some((day) => visibleDaySet.has(day)),
    )
    if (tabbable.length === 0) return
    const index = tabbable.findIndex((occurrence) => key(occurrence) === selectedKey)
    const next =
      index < 0
        ? by > 0
          ? 0
          : tabbable.length - 1
        : (index + by + tabbable.length) % tabbable.length
    select(tabbable[next])
    cardElement(tabbable[next])?.scrollIntoView?.({ block: 'nearest' })
  }

  /** The selection's keys, for the status line and onkeydown. */
  function selectionKey(event: KeyboardEvent): boolean {
    if (view === 'entries') return false
    const occurrence = selected
    if (!occurrence) return false
    const arrows: Record<string, [number, number]> = {
      ArrowUp: [-SNAP, -SNAP],
      ArrowDown: [SNAP, SNAP],
      ArrowLeft: [-24 * 60, -24 * 60],
      ArrowRight: [24 * 60, 24 * 60],
    }
    if (event.altKey && event.shiftKey && (event.key === 'ArrowUp' || event.key === 'ArrowDown')) {
      nudge(occurrence, 0, event.key === 'ArrowUp' ? -SNAP : SNAP)
    } else if (event.altKey && arrows[event.key]) {
      const times = span(occurrence)
      if (times && (event.key === 'ArrowLeft' || event.key === 'ArrowRight') && !weekendDrawn) {
        // A day move lands on the next drawn day, never a hidden one.
        const dir = event.key === 'ArrowRight' ? 1 : -1
        const from = splitWall(times.start).day
        let day = from
        for (let skipped = 0; skipped < 7; skipped++) {
          day = addDays(day, dir)
          if (!isWeekendDay(weekRule, day)) break
        }
        if (!isWeekendDay(weekRule, day)) {
          const delta = (Date.parse(day) - Date.parse(from)) / 60_000
          nudge(occurrence, delta, delta)
        }
      } else {
        nudge(occurrence, ...arrows[event.key])
      }
    } else if (event.altKey || event.ctrlKey || event.metaKey) {
      return false
    } else if (event.key === 'Enter' && staged && key(staged.occurrence) === key(occurrence)) {
      if (stagedTimer) clearTimeout(stagedTimer)
      askStaged()
    } else if (event.key === 'Escape' && staged) {
      if (stagedTimer) clearTimeout(stagedTimer)
      unmove(staged.occurrence)
      staged = null
    } else if (event.key === 'Enter') {
      openPopover(occurrence)
    } else if (event.key === 'Delete') {
      remove(occurrence)
    } else {
      return false
    }
    return true
  }

  let theme = $state(currentTheme())
  const switchTheme = () => (theme = toggleTheme())
  // Whether tca starts at login; not known until the system answers, so the
  // palette offers the command only then. Changed by command.
  let autostart = $state(false)
  let autostartLoaded = $state(false)
  // Reads are numbered: one that lands after a newer one is stale.
  let autostartReads = 0
  async function readAutostart() {
    const read = ++autostartReads
    try {
      const on = await commands.getAutostart()
      if (read !== autostartReads) return
      autostart = on
      autostartLoaded = true
    } catch (err) {
      if (read === autostartReads) fail(err)
    }
  }
  async function toggleAutostart() {
    try {
      // Ask the system first: the command must never act on an assumed state.
      const current = await commands.getAutostart()
      // This read is newer than any in flight: an older one may not
      // overwrite it, even when the write below fails.
      autostartReads++
      autostart = current
      const wanted = !current
      const kept = await commands.setAutostart(wanted)
      autostart = kept
      say(() =>
        kept === wanted
          ? kept
            ? m.toast.startsAtLogin
            : m.toast.notAtLogin
          : kept
            ? m.toast.keptAtLogin
            : m.toast.keptNotAtLogin,
      )
    } catch (err) {
      fail(err)
    }
  }

  /** The Time entry that had the focus when the palette opened. */
  let paletteEntryId = $state<number | null>(null)
  const paletteEntry = $derived(timeEntries.find((one) => one.id === paletteEntryId) ?? null)
  /** The open palette's input, the only stop that types commands. */
  const paletteInput = () => document.querySelector<HTMLInputElement>('.palette input')
  function closePalette() {
    paletteSession++
    palette = false
    paletteList = 'commands'
    paletteQuery = ''
    // The Commands button is the palette's trigger: give it the focus back.
    // A command that opens another surface moves it on afterwards.
    commandsButton?.focus()
  }
  function openPalette() {
    picking = false
    // Already open (e.g. its input lost focus to another surface): bring
    // the keyboard back to it, keeping the list it was showing.
    if (palette) {
      paletteInput()?.focus()
      return
    }
    // The palette takes the focus: remember which Time entry had it.
    paletteEntryId = focusedId
    paletteSession++
    paletteList = 'commands'
    palette = true
    // Closing and reopening in one tick (Palette.run closes before running
    // its command) leaves the palette mounted with no intro: take the focus
    // back from the Commands button that closePalette handed it to.
    paletteInput()?.focus()
  }

  /** The keyboard shortcuts help (#761). */
  let help = $state(false)
  let helpDialog = $state<ShortcutsHelp>()
  /** What had the focus when the help opened. */
  let helpOpener: Element | null = null
  async function openHelp() {
    picking = false
    // A drag still held must not land behind it.
    cancelGestures()
    helpOpener = document.activeElement
    help = true
    // Here rather than as it mounts: reopened while it fades out, it never
    // left the document.
    await tick()
    helpDialog?.focus()
  }
  function closeHelp() {
    // Pressed again as it fades out: the focus is already back.
    if (!help) return
    help = false
    if (helpOpener === document.body) {
      // Nothing had the focus: nor may the Close button keep it as it fades,
      // or Enter would press it instead of opening the selected Event.
      if (document.activeElement instanceof HTMLElement) document.activeElement.blur()
    } else if (helpOpener instanceof HTMLElement && helpOpener.isConnected) helpOpener.focus()
    // A reload took it away: a control that stays.
    else commandsButton?.focus()
    helpOpener = null
  }
  // What opens by itself (a notification's Event, a move's scope prompt, an
  // .ics file) takes the help's place, never opens under it.
  $effect(() => {
    if (palette || editing || asking || tracking || bookingAbsence || importFile) help = false
  })

  const paletteCommands = $derived<Command[]>([
    ...(selected
      ? [
          ...(!selected.readOnly
            ? [
                {
                  label: m.palette.edit(selected.title),
                  icon: mdiPencil,
                  run: () => selected && openPopover(selected),
                },
                {
                  label: m.palette.moveToCalendar,
                  icon: mdiCalendar,
                  run: () => selected && openPopover(selected),
                },
                {
                  label: m.palette.attendees(selected.title),
                  icon: mdiAccountMultiple,
                  run: () => selected && openPopover(selected, 'attendees'),
                },
                ...(selected.allDay ||
                !calendars.some((one) => one.id === selected.id.calendarId && one.schedules)
                  ? []
                  : [
                      {
                        label: m.palette.findTime(selected.title),
                        icon: mdiClockOutline,
                        run: () => selected && openPopover(selected, 'find-time'),
                      },
                    ]),
                ...(selected.allDay
                  ? []
                  : [
                      {
                        label: m.palette.duplicate(selected.title),
                        icon: mdiContentCopy,
                        run: () => selected && duplicateTomorrow(selected),
                      },
                    ]),
              ]
            : []),
          ...(selected.isInvitation && !selected.cancelled
            ? [
                {
                  label: m.palette.reply(selected.title),
                  icon: mdiAccountMultiple,
                  run: () => selected && openPopover(selected),
                },
              ]
            : []),
          ...(deletable(selected)
            ? [
                {
                  label: m.palette.delete(selected.title),
                  icon: mdiDelete,
                  run: () => selected && remove(selected),
                },
              ]
            : []),
        ]
      : []),
    ...(paletteEntry || selected
      ? [
          {
            label: m.palette.copy(paletteEntry ? entryTitle(paletteEntry) : selected!.title),
            icon: mdiContentCopy,
            shortcut: copyChord,
            run: () => copySelection(paletteEntry),
          },
        ]
      : []),
    ...(copied
      ? [
          {
            label: m.palette.paste(copied.title),
            icon: mdiContentPaste,
            shortcut: pasteChord,
            run: () => void paste(paletteEntry, false),
          },
        ]
      : []),
    ...(selected && offersTracking(selected)
      ? [
          {
            label: m.palette.track(selected.title),
            icon: mdiClockOutline,
            shortcut: trackKey,
            run: () => selected && track(selected),
          },
        ]
      : []),
    ...(['undo', 'redo'] as const).flatMap((verb) => {
      const action = undoState[verb]
      if (!action) return []
      return {
        label: offerText(verb, action),
        icon: verb === 'undo' ? mdiUndo : mdiRedo,
        shortcut: verb === 'undo' ? undoChord : redoChord,
        run: () => void turn(verb, action.id),
      }
    }),
    // With only Subscriptions (read-only by being one), nothing can take a
    // new Event: say so instead of opening a create that can only fail.
    calendars.length && writableCalendars.length === 0
      ? {
          label: m.palette.newEventBlocked,
          icon: mdiPlus,
          shortcut: newEventKey,
          disabled: true,
          run: () => say(noWritableReason()),
        }
      : { label: m.palette.newEvent, icon: mdiPlus, shortcut: newEventKey, run: openPalette },
    // Nothing to import into without a writable Calendar (#280's rule).
    {
      label: m.palette.import,
      icon: mdiFileImport,
      disabled: writableCalendars.length === 0,
      run: pickIcs,
    },
    { label: m.palette.today, icon: mdiCalendarToday, shortcut: todayKey, run: goToday },
    { label: m.palette.nextWeek, icon: mdiArrowRight, shortcut: nextWeekKey, run: () => go(1) },
    {
      label: m.palette.previousWeek,
      icon: mdiArrowLeft,
      shortcut: previousWeekKey,
      run: () => go(-1),
    },
    { label: m.palette.pickWeek, icon: mdiCalendar, shortcut: pickWeekKey, run: togglePicker },
    {
      label: m.palette.weekStart,
      icon: mdiCalendar,
      // Opens the second list in the same palette; no single-key shortcut.
      stayOpen: true,
      run: () => {
        paletteList = 'weekStarts'
        paletteQuery = ''
      },
    },
    {
      label: m.palette.recentReminders,
      icon: mdiBellOutline,
      // Read from the store, not a notification, so a Reminder shown
      // before a restart is still reachable (#374).
      stayOpen: true,
      run: () =>
        void listReminders(
          () => commands.recentReminders(zone),
          () => m.palette.noReminders,
        ),
    },
    ...(tracker
      ? [
          // The cycle owns `w`; the View commands jump directly.
          {
            label: m.palette.nextView,
            icon: mdiViewSequential,
            shortcut: nextViewKey,
            run: cycleView,
          },
          // Still listed with no Calendar, so the switcher stays
          // predictable, but it would open an empty grid (#280).
          {
            label: m.palette.view(m.views.calendar),
            icon: mdiCalendar,
            disabled: noCalendars,
            run: () => setView('calendar'),
          },
          {
            label: m.palette.view(m.views.combined),
            icon: mdiCalendarClock,
            run: () => setView('combined'),
          },
          {
            label: m.palette.view(m.views.entries),
            icon: mdiClockOutline,
            run: () => setView('entries'),
          },
        ]
      : []),
    ...(tracker && !tracker.needsLogin
      ? [
          {
            label: m.palette.newEntry,
            icon: mdiClockPlus,
            shortcut: newEntryKey,
            run: bookManualNow,
          },
        ]
      : []),
    ...(absenceBookable
      ? [
          {
            label: m.palette.bookAbsence,
            icon: mdiAirplaneTakeoff,
            shortcut: absenceKey,
            run: () => bookAbsenceNow(grid ?? null),
          },
        ]
      : []),
    {
      label: weekendDrawn ? m.palette.hideWeekend : m.palette.showWeekend,
      icon: weekendDrawn ? mdiEyeOff : mdiEye,
      shortcut: weekendKey,
      run: () => setWeekend(!weekendDrawn),
    },
    // The legend's toggles, for the keyboard: Tab walks the grid, not the header.
    ...calendars
      .filter((calendar) => !calendar.gone && !calendar.disabled)
      .map((calendar) => ({
        label: calendar.hidden
          ? m.palette.showCalendar(calendar.name)
          : m.palette.hideCalendar(calendar.name),
        icon: calendar.hidden ? mdiEye : mdiEyeOff,
        run: () => toggleHidden(calendar),
      })),
    ...(calendars.some((calendar) => calendar.hidden && !calendar.gone && !calendar.disabled)
      ? [{ label: m.palette.showAllCalendars, icon: mdiEye, run: showAll }]
      : []),
    // From the first run, Tab and Shift+Tab move between runs.
    ...(runs.length
      ? [{ label: m.palette.goToTracking, icon: mdiClockOutline, run: focusRuns }]
      : []),
    {
      label: theme === 'dark' ? m.palette.lightTheme : m.palette.darkTheme,
      icon: theme === 'dark' ? mdiWeatherSunny : mdiWeatherNight,
      shortcut: themeKey,
      run: switchTheme,
    },
    ...(autostartLoaded
      ? [
          {
            label: autostart ? m.palette.notAtLogin : m.palette.startAtLogin,
            icon: mdiCog,
            run: toggleAutostart,
          },
        ]
      : []),
    // Nothing to sync without a Calendar (#280).
    ...(noCalendars
      ? []
      : [
          {
            label: m.palette.syncNow,
            icon: mdiSync,
            // Fire-and-forget (ADR 0007): outcomes arrive as events, and the
            // syncing note is the feedback.
            run: () => void commands.syncNow(),
          },
        ]),
    ...(onsettings
      ? [
          {
            label: m.palette.settings,
            icon: mdiCog,
            shortcut: settingsChord,
            run: () => onsettings?.(commandsButton ?? null, 'preferences'),
          },
          {
            label: m.palette.accounts,
            icon: mdiAccountMultiple,
            run: () => onsettings?.(commandsButton ?? null, 'accounts'),
          },
          {
            label: m.palette.subscribe,
            icon: mdiCalendarPlus,
            run: () => onsettings?.(commandsButton ?? null, 'accounts', 'subscribe'),
          },
        ]
      : []),
    ...calendars
      .filter((calendar) => calendar.gone)
      .map((calendar) => ({
        label: m.palette.removeGone(calendar.name),
        icon: mdiDelete,
        run: async () => {
          try {
            await commands.removeCalendar(calendar.id)
          } catch (cause) {
            fail(cause)
          }
        },
      })),
    {
      label: m.help.title,
      icon: mdiKeyboardOutline,
      shortcut: helpKey,
      run: openHelp,
    },
    ...(oncheckforupdates
      ? [
          {
            label: m.palette.checkForUpdates,
            icon: mdiUpdate,
            disabled: updateBusy,
            run: oncheckforupdates,
          },
        ]
      : []),
    ...(onrestart ? [{ label: m.palette.restart, icon: mdiRestart, run: onrestart }] : []),
    ...(onabout
      ? [
          {
            label: m.palette.about,
            icon: mdiInformationOutline,
            run: () => onabout?.(commandsButton ?? null),
          },
        ]
      : []),
    // Last, and always there: closing the window may only hide it, and the
    // tray's Quit needs a tray icon in reach.
    { label: m.palette.quit, icon: mdiPower, run: () => void commands.quit() },
  ])

  /** A weekday's long name, from the week of Monday, December 14th, 2026. */
  const weekdayName = (iso: number) => date(addDays('2026-12-14', iso - 1), { weekday: 'long' })
  /** The palette's second list: the current choice marked, the rest plain. */
  const weekStartCommands = $derived<Command[]>(
    (
      [
        ['auto', m.palette.automatic(weekdayName(localeRule.firstDay))],
        ['monday', weekdayName(1)],
        ['sunday', weekdayName(7)],
        ['saturday', weekdayName(6)],
      ] as [WeekStartChoice, string][]
    ).map(([choice, label]) => ({
      label: `${weekStart === choice ? '✓ ' : ''}${label}`,
      icon: mdiCalendarWeek,
      run: () => setWeekStart(choice),
    })),
  )

  /** Goes to an Occurrence's week, shows its weekend if that is all it
   *  falls on (for this week only, unsaved), and opens its popover there:
   *  a notification's Open, or a listed Reminder's. */
  async function revealOccurrence(id: OccurrenceId) {
    const current = detailReader.reserve()
    // Asked to open an Occurrence: go to its week, show its weekend if
    // that is all it falls on (for this week only, unsaved), and open
    // its popover there.
    let target = shown.find(
      (occurrence) =>
        occurrence.id.calendarId === id.calendarId &&
        occurrence.id.uid === id.uid &&
        occurrence.id.recurrenceId === id.recurrenceId,
    )
    if (!target) {
      try {
        target = (await commands.getOccurrence(id, zone)).occurrence
      } catch {
        return
      }
      // A newer open (or one by hand) has taken over since the lookup
      // started: leave its popover, week and reveal alone.
      if (!current()) return
    }
    const startDay =
      typeof target.start === 'string'
        ? target.start
        : splitWall(wallAt(target.start.instantUtc, zone)).day
    if (!days.includes(startDay)) anchor = startDay
    await tick()
    const touched = touchesDays(target, weekDays(startDay, weekRule), zone)
    if (
      !weekendPreference &&
      touched.length > 0 &&
      touched.every((day) => isWeekendDay(weekRule, day))
    )
      weekendRevealed = true
    await tick()
    if (!current()) return
    void openPopover(target)
  }

  /** Lists Reminders in the palette: a tapped summary notification's, or
   * the recently shown ones. With none, says `none` if given and closes the
   * palette that asked. */
  async function listReminders(load: () => Promise<ReminderView[]>, none?: () => string) {
    const mine = ++paletteSession
    const asked = paletteQuery
    const shown = paletteList
    let reminders: ReminderView[]
    try {
      reminders = await load()
    } catch (err) {
      fail(err)
      return
    }
    // The palette was opened, closed, given another list or typed in
    // meanwhile: leave it and its list be; Recent Reminders still reaches
    // these. Another list (the week starts) can leave the query as it was.
    if (mine !== paletteSession || paletteQuery !== asked || paletteList !== shown) return
    if (!reminders.length) {
      if (none) {
        if (palette) closePalette()
        say(none)
      }
      return
    }
    listedReminders = reminders
    // A row arrowed to while it loaded named a command: start on the first
    // Reminder.
    paletteSession++
    picking = false
    paletteList = 'reminders'
    paletteQuery = ''
    palette = true
    await tick()
    paletteInput()?.focus()
  }

  /** When a listed Reminder's Event starts, as the palette names it. */
  function reminderWhen(reminder: ReminderView): string {
    if (!reminder.startAt) return ''
    const { day, minutes } = splitWall(wallAt(reminder.startAt, zone))
    const on = date(day, { weekday: 'short', day: 'numeric', month: 'short' })
    return `, ${on} ${clockText(minutes / 60)}`
  }

  async function snoozeListed(reminder: ReminderView) {
    const mine = paletteSession
    try {
      await commands.snoozeReminder(
        reminder.calendarId,
        reminder.uid,
        reminder.recurrenceId ?? null,
        reminder.triggerAt,
        reminder.startAt ?? null,
      )
    } catch (err) {
      fail(err)
      return
    }
    listedReminders = listedReminders.filter((listed) => listed !== reminder)
    // Only the palette that asked closes, never one opened since.
    if (!listedReminders.length && mine === paletteSession && paletteList === 'reminders')
      closePalette()
  }

  /** The palette's Reminder list: each to open or snooze. */
  const reminderCommands = $derived<Command[]>(
    listedReminders.flatMap((reminder) => [
      {
        label: m.palette.openReminder(reminder.title, reminderWhen(reminder)),
        icon: mdiBellOutline,
        run: () =>
          void revealOccurrence({
            calendarId: reminder.calendarId,
            uid: reminder.uid,
            recurrenceId: reminder.recurrenceId,
          }),
      },
      // The planner delivers nothing for an Event that is over, so a
      // Snooze there would only drop it from the list. `now` ticks, so the
      // row goes when the Event ends while listed.
      ...(reminder.endAt && Date.parse(reminder.endAt) <= now
        ? []
        : [
            {
              label: m.palette.snoozeReminder(reminder.title, reminderWhen(reminder)),
              icon: mdiAlarm,
              stayOpen: true,
              run: () => void snoozeListed(reminder),
            },
          ]),
    ]),
  )

  /** What the palette shows for the list it is on. */
  // Only the commands list reads typing as an Event to create.
  const paletteView = $derived(
    paletteList === 'reminders'
      ? { commands: reminderCommands, wording: m.palette.reminders }
      : paletteList === 'weekStarts'
        ? { commands: weekStartCommands, wording: m.palette.weekStarts }
        : { commands: paletteCommands, create: createFromPalette },
  )

  function onkeydown(event: KeyboardEvent) {
    // Before every early return below: a focused lane button's Escape
    // must still abandon a pending drag (#126 round-3 review).
    if (event.key === 'Escape') {
      if (entryDrag || laneDrag) window.getSelection()?.removeAllRanges()
      entryDrag = null
      laneDrag = null
    }
    // The help holds every key: trying one there never changes the week.
    if (help) {
      if (event.key === 'Escape' || (helpKey.match(event) && !event.repeat)) {
        event.preventDefault()
        closeHelp()
      } else if (event.key === 'Tab') {
        // Its Close button is the only stop.
        event.preventDefault()
        helpDialog?.focus()
      }
      return
    }
    // One press of Escape leaves one thing: held down, it never goes on to
    // clear the selection behind what it closed.
    if (event.key === 'Escape' && event.repeat) return
    if (laneOpen) {
      if (event.key === 'Escape') laneOpen = null
      return
    }
    if (absenceOpen) {
      if (event.key === 'Escape') absenceOpen = null
      return
    }
    if (importFile) {
      // The dialog takes its own keys; Escape there cancels the import, but
      // never one still running (its report would be lost).
      if (event.key === 'Escape' && !importBusy) closeImport()
      return
    }
    // A focused run keeps a button's own keys; Escape leaves the lane
    // (#134).
    const onRun = (event.target as Element | null)?.closest?.<HTMLElement>('button.run')
    if (onRun && ['Enter', ' ', 'Tab'].includes(event.key)) return
    if (onRun && event.key === 'Escape') {
      onRun.blur()
      return
    }
    // Alt+arrows on a focused Time entry move or resize it (#508), as they
    // do for an Event.
    const onRunEntry = (event.target as Element | null)?.closest?.<HTMLElement>('button.run')
    if (onRunEntry && event.altKey && event.key.startsWith('Arrow')) {
      event.preventDefault()
      nudgeEntry(onRunEntry, event)
      return
    }
    // So do the focused legend and Show all buttons.
    const onToggle = (event.target as Element | null)?.closest?.(
      '.legend button, .allhidden button',
    )
    // Tab too, so the No Calendars action stays reachable from Commands.
    if (onToggle && ['Enter', ' ', 'Tab'].includes(event.key)) return
    // The view switch keeps Tab too: it moves on through the header
    // (#134 review).
    const onSwitch = (event.target as Element | null)?.closest?.('.viewswitch button')
    if (onSwitch && ['Enter', ' ', 'Tab'].includes(event.key)) return
    // The Commands button keeps its native keys too: closing the palette
    // hands it the focus, and Enter there must reopen it, not act on the
    // selected Event.
    const onCommands = (event.target as Element | null)?.closest?.('button.cmd')
    // Tab moves on into the header/notice instead of stepping the grid.
    if (onCommands && ['Enter', ' ', 'Tab'].includes(event.key)) return
    // The header's first button lets Shift+Tab go too: back from it is the
    // update prompt above the Week view (#653).
    if (event.key === 'Tab' && event.shiftKey && !picking && event.target === monthButton) return
    // Absence buttons keep their native keys too: Enter opens the Absence
    // (or the form), never the selected Event (#128 review).
    const onAbsence = (event.target as Element | null)?.closest?.(
      'button.ad.absence, button.book-absence',
    )
    if (onAbsence && ['Enter', ' ', 'Tab'].includes(event.key)) return
    // The palette owns Escape and Ctrl+K even when its input lost focus
    // (to the mini-month, say): it is the topmost surface, so these must
    // reach it rather than be swallowed as "the palette is open".
    if (
      palette &&
      !paused &&
      !editing &&
      !asking &&
      !tracking &&
      !bookingAbsence &&
      !typing(event.target)
    ) {
      if (event.key === 'Escape') {
        // The mini-month can be open over it: close that first, as Ctrl+K
        // does, keeping the palette and what was typed in it.
        if (picking) {
          picking = false
          paletteInput()?.focus()
        } else closePalette()
        return
      }
      if (paletteChord.match(event)) {
        event.preventDefault()
        openPalette()
        return
      }
      // Tab stays in the palette, as it does from its own input.
      if (event.key === 'Tab') {
        event.preventDefault()
        paletteInput()?.focus()
        return
      }
    }
    // The popover and the scope prompt take their own keys.
    if (
      paused ||
      palette ||
      editing ||
      asking ||
      tracking ||
      bookingAbsence ||
      typing(event.target)
    )
      return
    if (paletteChord.match(event)) {
      event.preventDefault()
      openPalette()
      return
    }
    if (undoChord.match(event)) {
      event.preventDefault()
      // The mini-month is a dialog, as those above.
      if (picking) return
      // A move still being nudged was never made: this takes it back.
      if (staged) {
        if (stagedTimer) clearTimeout(stagedTimer)
        unmove(staged.occurrence)
        staged = null
      } else if (!event.repeat) void turn('undo')
      return
    }
    if (redoChord.match(event)) {
      event.preventDefault()
      if (picking) return
      if (!event.repeat) void turn('redo')
      return
    }
    if (copyChord.match(event)) {
      // Selected text is what Ctrl+C means then, and the webview copies it.
      if (picking || window.getSelection()?.toString()) return
      if (event.repeat || copySelection(focusedEntry)) event.preventDefault()
      return
    }
    if (pasteChord.match(event)) {
      event.preventDefault()
      if (picking) return
      if (!event.repeat) void paste(focusedEntry, true)
      return
    }
    if (event.key === 'Escape') {
      if (staged && selected && key(staged.occurrence) === key(selected)) {
        if (stagedTimer) clearTimeout(stagedTimer)
        unmove(staged.occurrence)
        staged = null
      } else if (picking) {
        picking = false
        monthButton?.focus()
      } else select(null)
      return
    }
    // Enter presses the toast's button and Tab leaves it: neither is the
    // selected Event's there.
    if (
      ['Enter', ' ', 'Tab'].includes(event.key) &&
      event.target instanceof Element &&
      event.target.closest('.toast button')
    )
      return
    if (event.key === 'Tab' && !picking) {
      // No Events to step to in the Time entries view: Tab walks the lane.
      if (view === 'entries') return
      event.preventDefault()
      step(event.shiftKey ? -1 : 1)
      return
    }
    if (!picking && selectionKey(event)) {
      event.preventDefault()
      return
    }
    if (event.ctrlKey || event.metaKey || event.altKey) return
    if (paletteKey.match(event)) {
      event.preventDefault()
      openPalette()
      return
    }
    // Not over the mini-month, a dialog too; and held down, `?` would reopen
    // the help it just closed.
    if (helpKey.match(event) && (picking || event.repeat)) return
    // One dispatch path: a command's shortcut is the badge the palette
    // shows, so a key that runs something is always the one named there.
    const command = paletteCommands.find((candidate) => candidate.shortcut?.match(event))
    if (!command) return
    event.preventDefault()
    command.run()
  }

  onDestroy(() => {
    if (stagedTimer) clearTimeout(stagedTimer)
    staged = null
  })

  // Open on the working day, and keep the same hour at the top when a
  // resize changes the hour height.
  let shownHour = 0
  $effect(() => {
    const hour = HOUR
    if (!scroller || !viewHeight) return
    scroller.scrollTop = shownHour ? (scroller.scrollTop * hour) / shownHour : hour * DAY_FROM
    shownHour = hour
  })

  onMount(() => {
    const clock = setInterval(() => (now = Date.now()), 30_000)
    // Until the user picks a theme, the label follows the system's.
    const system = window.matchMedia?.('(prefers-color-scheme: dark)')
    const followSystem = () => (theme = currentTheme())
    system?.addEventListener?.('change', followSystem)
    // The login entry is the system's, so read it rather than remember it.
    void readAutostart()
    const stopOpen = onCoreEvent<OccurrenceId>(events.openOccurrence, revealOccurrence)
    const stopReminders = onCoreEvent<number>(events.openReminders, (id) =>
      listReminders(() => commands.summaryReminders(id)),
    )
    const stopIcs = onCoreEvent(events.icsOpened, () => void drainOpenedIcs())
    // The range reload keeps an open popover's occurrence but not its
    // detail: a Reply settled in the background must refresh it too, or it
    // would stay "pending" (and hide Retry) until reopened.
    const stopCalendar = onCoreEvent(events.calendarChanged, async () => {
      await reloadCalendar()
      await refreshDetail()
    })
    const stopUndo = onCoreEvent(events.undoStateChanged, readUndoState)
    void readUndoState()
    const stopEntries = onCoreEvent(events.timeEntriesChanged, () => reloadTracking())
    const stopTracker = onCoreEvent(events.clockodoChanged, async () => {
      // Another login (or none): the old account's choices never show.
      choiceCache.invalidate()
      // The rows may belong to the previous login: drop them, and ignore
      // any answer started under it (a reconnect is not always to a new
      // login, but the reload restores a kept cache either way).
      // At once, not when the reload below runs: a week switch in between
      // must not resurface the previous login's data.
      trackingLoader.reset()
      absences = []
      nonbusinessDays = []
      targets = []
      tracking = null
      bookingAbsence = null
      absenceOpen = null
      await readTracker()
      void reloadTracking()
    })
    // Listen first, then read the tracker, which starts the first refresh:
    // Tauri drops an event no listener hears yet.
    void Promise.allSettled([stopEntries, stopTracker]).then(() => {
      resolveTrackingReady()
      void readTracker()
    })
    const every = setInterval(refreshEntries, REFRESH_EVERY_MS)
    window.addEventListener('focus', refreshEntries)
    void stopCalendar.then(
      () => resolveCalendarReady(),
      () => resolveCalendarReady(),
    )
    // Subscribe first, then ask for the current state: a sync that started
    // before this view mounted turned the note on before we could hear it.
    // An event arriving in between wins over the fetched value.
    let syncEventSeen = false
    const showOutcomes = (outcomes: SyncOutcome[]) => {
      const changes = outcomes.flatMap((outcome) =>
        outcome.accounts.flatMap((account) => account.calendars),
      )
      const removed = changes.filter(
        (change) => change.change === 'removed' || change.change === 'gone',
      )
      const failed = changes.filter((change) => change.change === 'failed')
      const parts: (() => string)[] = []
      if (removed.length) {
        parts.push(() => m.sync.deleted(removed.map((change) => change.name)))
      }
      if (failed.length) {
        parts.push(() => m.sync.failed(failed.length))
      }
      if (!parts.length) return
      const message = () => parts.map((part) => part()).join('; ')
      clearTimeout(outcomeTimer)
      if (failed.length) {
        outcomeStatus = null
        outcomeTimer = undefined
        sayError(message)
        return
      }
      outcomeStatus = message
      outcomeTimer = outcomeStatus
        ? setTimeout(() => {
            outcomeStatus = null
          }, 8000)
        : undefined
    }
    let drainingOutcomes = true
    let liveDuringDrain: SyncOutcome[] = []
    const stopOutcome = onCoreEvent<SyncOutcome>(events.syncOutcome, (outcome) => {
      void commands.acknowledgeSyncOutcome(outcome.id).catch(() => {})
      if (drainingOutcomes) liveDuringDrain.push(outcome)
      showOutcomes([outcome])
    })
    // Subscribe first, then drain outcomes missed before this view mounted.
    // Buffer live outcomes while the query is in flight: a late drain must
    // not replace the newer notification.
    void stopOutcome
      .then(() => commands.syncOutcomes())
      .then((outcomes) => {
        const combined = [...outcomes, ...liveDuringDrain].filter(
          (outcome, index, all) => all.findIndex((other) => other.id === outcome.id) === index,
        )
        liveDuringDrain = []
        drainingOutcomes = false
        showOutcomes(combined)
      })
      .catch(() => {
        drainingOutcomes = false
        liveDuringDrain = []
      })
    const stopSync = onCoreEvent<SyncActivity>(events.syncStatusChanged, (activity) => {
      syncEventSeen = true
      applySync(activity)
    })
    // Only ask once the listener is actually registered: a fetch answered
    // earlier could read active work and then miss its ending edge.
    void stopSync
      .then(() => commands.syncActivity())
      .then((activity) => {
        if (!syncEventSeen) applySync(activity)
      })
      .catch(() => {})
    return () => {
      clearInterval(clock)
      clearInterval(every)
      window.removeEventListener('focus', refreshEntries)
      stopUndo.then((unlisten) => unlisten())
      stopEntries.then((unlisten) => unlisten())
      stopTracker.then((unlisten) => unlisten())
      clearTimeout(toastTimer)
      clearTimeout(outcomeTimer)
      system?.removeEventListener?.('change', followSystem)
      stopOpen.then((unlisten) => unlisten())
      stopReminders.then((unlisten) => unlisten())
      stopIcs.then((unlisten) => unlisten())
      stopCalendar.then((unlisten) => unlisten())
      stopSync.then((unlisten) => unlisten())
      stopOutcome.then((unlisten) => unlisten())
    }
  })
</script>

<svelte:window {onkeydown} {onclick} />

<!-- The handle of an end that can be resized: decoration, the press is the
     card's. -->
{#snippet resizeHandle(edge: ResizeEdge, held = false)}
  <span class={['grip', edge, { grabbed: held }]} aria-hidden="true">
    <span class="bar"></span>
  </span>
{/snippet}

{#snippet classBadge(eventClass: EventClass)}
  {#if CLASS_ICON[eventClass]}<span
      class="lock"
      aria-hidden="true"
      title={t().calendar.classes[eventClass]}
    >
      <Icon path={CLASS_ICON[eventClass]} size={12} />
    </span>{/if}
{/snippet}

{#snippet freeBadge(transparency: EventTransparency)}
  {#if TRANSPARENCY_ICON[transparency]}<span
      class="lock"
      aria-hidden="true"
      title={t().calendar.transparency[transparency]}
    >
      <Icon path={TRANSPARENCY_ICON[transparency]} size={12} />
    </span>{/if}
{/snippet}

{#snippet categoryDots(categories: string[])}
  {#if categories.length}
    <span class="catdots" aria-hidden="true">
      {#each categories.slice(0, 3) as category (category)}
        <span class="catdot" style="--cat:{categoryColor(category) ?? 'var(--muted)'}"></span>
      {/each}
    </span>
  {/if}
{/snippet}

<div class="week">
  <header>
    <button
      class="month"
      bind:this={monthButton}
      aria-expanded={picking}
      aria-haspopup="dialog"
      onclick={togglePicker}
    >
      {date(weekTitle.thursday, { month: 'long' })}
      <span class="sub">{weekTitle.year} · {m.weekNumber(weekTitle.week)}</span>
      <span class={['caret', { open: picking }]} aria-hidden="true">⌄</span>
    </button>
    {#if picking}
      <div
        class="mm"
        bind:this={pickGrid}
        role="dialog"
        aria-label={m.pickWeek}
        transition:scale={{ start: 0.96, duration: motion(160), easing: cubicOut }}
      >
        <div class="mmhead">
          <button aria-label={m.previousMonth} onclick={() => shiftMonth(-1)}>‹</button>
          <span>{date(pickDays[15], { month: 'long', year: 'numeric' })}</span>
          <button aria-label={m.nextMonth} onclick={() => shiftMonth(1)}>›</button>
        </div>
        {#each pickInitials as initial, i (i)}
          <span class="dow" aria-hidden="true">{initial}</span>
        {/each}
        {#each pickDays as day (day)}
          <button
            class={[
              'mmd',
              {
                other: day.slice(0, 7) !== pickDays[15].slice(0, 7),
                inweek: days.includes(day),
                today: day === today,
              },
            ]}
            data-day={day}
            onkeydown={pickKeys}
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
    <ul class="legend" aria-label={t().common.calendars}>
      {#each enabledCalendars as calendar (calendar.id)}
        <li
          style="--c:{colorOf.get(calendar.id)}"
          class={{ gone: calendar.gone, hidden: !calendar.gone && calendar.hidden }}
          title={calendar.gone ? m.legend.gone : calendar.readOnly ? m.legend.readOnly : undefined}
        >
          <span class="cdot" aria-hidden="true"></span>{#if calendar.gone}{calendar.name}
            {m.legend.goneSuffix}{:else}<button
              class="cname"
              aria-pressed={!calendar.hidden}
              aria-describedby="calendar-sync-{calendar.id}"
              onclick={() => toggleHidden(calendar)}
            >
              {#if calendar.readOnly}<span aria-hidden="true" title={m.legend.readOnly}>
                  <Icon path={mdiEye} />
                </span>{' '}
                <span class="sronly">{m.legend.readOnlyPrefix} </span>{/if}{calendar.name}
            </button>
            <!-- The slot is always there, so a spinner never reflows the legend. -->
            <span class="syncmark" aria-hidden="true">
              {#if activeCalendarIds.has(calendar.id)}<Spinner size="10px" />{/if}
            </span>
            <span class="sronly" id="calendar-sync-{calendar.id}">
              {activeCalendarIds.has(calendar.id) ? m.sync.started : ''}
            </span>{/if}
        </li>
      {/each}
    </ul>
    <!-- Always mounted so the live region announces reliably, and inside the
         header so a sync never shifts the grid. -->
    <span class="syncing">
      {#if syncing}
        <Spinner size="12px" />
        <span class="label" aria-hidden="true">{syncLabel}</span>
        {#if syncCountText}<span class="sronly">{syncCountText}</span>{/if}
      {/if}
      <span class="sronly" role="status">{syncAnnouncement}</span>
    </span>
    <!-- The view switch, weekly total, Absence and Commands: one group, so a
         narrow window moves them off the Calendar names' row together. -->
    <div class="controls">
      {#if tracker}
        <span class="viewswitch" role="group" aria-label={m.views.label} bind:this={viewSwitch}>
          <button
            aria-pressed={view === 'calendar'}
            disabled={noCalendars}
            onclick={() => setView('calendar')}
          >
            {m.views.calendar}
          </button>
          <button aria-pressed={view === 'combined'} onclick={() => setView('combined')}>
            {m.views.combined}
          </button>
          <button
            aria-pressed={view === 'entries'}
            aria-describedby="time-entries-sync"
            onclick={() => setView('entries')}
          >
            {m.views.entries}
            <span class="syncmark" aria-hidden="true">
              {#if sync.timeTracking}<Spinner size="10px" />{/if}
            </span>
          </button>
          <span class="sronly" id="time-entries-sync">
            {sync.timeTracking ? m.sync.tracking : ''}
          </span>
        </span>
      {/if}
      {#if summary}
        <span class="weeksummary" title={summary.label}>
          <span class="sronly">{summary.label}</span>
          <span aria-hidden="true">{summary.text}</span>
        </span>
      {/if}
      {#if absenceBookable}
        <button
          class="book-absence"
          aria-label={m.bookAbsence}
          title="{m.bookAbsence} (a)"
          onclick={(event) => bookAbsenceNow(event.currentTarget)}
        >
          <span aria-hidden="true"><Icon path={mdiAirplaneTakeoff} /></span>
          <span class="word">{m.absence}</span>
        </button>
      {/if}
      <button class="cmd" bind:this={commandsButton} onclick={openPalette}>
        <kbd class="key-badge">{paletteChord.label}</kbd>
        {m.commands}
      </button>
    </div>
  </header>

  {#if error}<p class="error" role="alert">{error}</p>{/if}
  {#if outcomeStatus}<p class="syncoutcome" role="status">{outcomeStatus()}</p>{/if}
  {#if !weekendDrawn && hiddenOnly.length}
    <button class="weekendhint" onclick={() => setWeekend(true)}>
      {m.hiddenOnWeekend(hiddenOnly.length)}
    </button>
  {/if}
  {#if noCalendars}
    <p class="allhidden">
      {m.noCalendars}
      {#if onsettings}
        <button onclick={() => onsettings?.(commandsButton ?? null, 'accounts')}>
          {m.addAccount}
        </button>
        <button onclick={() => onsettings?.(commandsButton ?? null, 'accounts', 'subscribe')}>
          {m.subscribe}
        </button>
      {/if}
    </p>
  {:else if allDisabled}
    <p class="allhidden">{m.allDisabled}</p>
  {:else if allHidden}
    <p class="allhidden">
      {m.allHidden} <button onclick={showAll}>{m.showAll}</button>
    </p>
  {/if}
  <p class="sronly" role="status">{weekendAnnouncement}</p>

  <div class="heads" role="row">
    <div class="gutter"></div>
    <div class="hrow">
      {#each cols as column, i (i)}
        <div
          class={['head', { today: column.day === today }]}
          role="columnheader"
          aria-current={column.day === today ? 'date' : undefined}
          style="left:{column.left}%; width:{column.width}%"
        >
          <span class="num">{+column.day.slice(8)}</span>
          <span class="dn">
            {date(column.day, { weekday: column.day === today ? 'long' : 'short' })}
          </span>
          {#if totalDays.has(i)}
            <span class="tracked" title="{m.tracked} {duration(totals[i])}">
              <span class="sronly">{m.tracked}</span> <b>{duration(totals[i])}</b>
            </span>
          {/if}
        </div>
      {/each}
    </div>
  </div>

  <div class="allday" aria-busy={weekLoading || bookingManual}>
    <div class="gutter"></div>
    <div
      class="adrow"
      role="presentation"
      onpointermove={pointing('allDay')}
      onpointerleave={pointingAway}
      style="height:{view === 'entries' && absenceBars.length === 0 ? 0 : allDayRows * 24 + 8}px"
    >
      {#each absenceBars as bar (bar.absence.id + '/' + bar.first)}
        {const first = $derived(cols[bar.first])}
        {const last = $derived(cols[bar.first + bar.span - 1])}
        {const absence = $derived(bar.absence)}
        {const ruledOut = $derived(
          absence.status === 'declined' ||
            absence.status === 'cancelled' ||
            absence.status === 'approvalCancelled',
        )}
        <button
          type="button"
          class={[
            'ad absence',
            {
              sick: absenceIsSick(absence.absenceType),
              enquired: absence.status === 'enquired',
              'ruled-out': ruledOut,
              stale: tracker?.needsLogin,
            },
          ]}
          aria-label="{absenceTypeLabel(absence.absenceType)}, {absenceStatusText(absence.status)}"
          title="{absenceTypeLabel(absence.absenceType)}: {absenceStatusText(absence.status)}"
          onclick={(event) => (absenceOpen = { id: absence.id, anchor: event.currentTarget })}
          style="left:calc({first.left}% + 3px); width:calc({last.left +
            last.width -
            first.left}% - 6px); top:{bar.row * 24 + 4}px"
        >
          {bar.continuesBefore ? '‹' : ''}{absenceTypeLabel(absence.absenceType)}{bar.continuesAfter
            ? ' ›'
            : ''}
        </button>
      {/each}
      {#each bars as bar (key(bar.occurrence) + '/all-day')}
        {const first = $derived(cols[bar.first])}
        {const last = $derived(cols[bar.first + bar.span - 1])}
        {const ghostBar = $derived(isGhost(bar.occurrence))}
        {const classOf = $derived(classMark(bar.occurrence.class))}
        {const freeOf = $derived(transparencyMark(bar.occurrence.transparency))}
        <!-- svelte-ignore a11y_click_events_have_key_events, a11y_no_noninteractive_element_interactions -->
        <article
          class={[
            'ad',
            {
              ghost: ghostBar,
              declined: bar.occurrence.declined,
              selected: key(bar.occurrence) === selectedKey,
              cancelled: bar.occurrence.cancelled,
              changed: bar.occurrence.changed,
              pending: bar.occurrence.pending,
              conflict:
                bar.occurrence.conflict ||
                (bar.occurrence.deliveryFailed && !bar.occurrence.pending),
            },
          ]}
          title={markTitle(bar.occurrence)}
          data-key={key(bar.occurrence)}
          aria-label="{bar.continuesBefore ? '‹' : ''}{bar.occurrence.title}{bar.continuesAfter
            ? ' ›'
            : ''}, {m.card.allDay}{bar.occurrence.categories.length
            ? `, ${bar.occurrence.categories.join(', ')}`
            : ''}{classOf ? `, ${classOf}` : ''}{freeOf ? `, ${freeOf}` : ''}{bar.occurrence
            .declined
            ? `, ${m.card.declined}`
            : ''}{bar.occurrence.cancelled ? `, ${m.card.cancelled}` : ''}{unsettledLabel(
            bar.occurrence,
          )}"
          aria-current={key(bar.occurrence) === selectedKey || undefined}
          onclick={() => ghostBar || openPopover(bar.occurrence)}
          style="left:calc({first.left}% + 3px); width:calc({last.left +
            last.width -
            first.left}% - 6px); top:{bar.row * 24 + 4}px; --c:{ghostBar
            ? 'var(--accent)'
            : colorOf.get(bar.occurrence.id.calendarId)}"
        >
          {@render categoryDots(bar.occurrence.categories)}
          {@render classBadge(bar.occurrence.class)}{@render freeBadge(
            bar.occurrence.transparency,
          )}{bar.continuesBefore ? '‹' : ''}{bar.occurrence.title}{bar.continuesAfter ? ' ›' : ''}
        </article>
      {/each}
    </div>
  </div>

  <div class="scroll" bind:this={scroller} bind:clientHeight={viewHeight}>
    <!-- Kept mounted so the live region announces reliably; the chip only
         shows while the newest read is in flight. -->
    <div class="weekloading" role="status">
      {#if weekLoading || bookingManual}
        <span class="chip">
          <Spinner size="0.9rem" />{bookingManual ? m.readingClockodo : m.loadingWeek}
        </span>
      {/if}
    </div>
    <div class="body" aria-busy={weekLoading || bookingManual}>
      <div class="gutter hours" aria-hidden="true">
        {#each { length: 24 } as _, hour (hour)}
          <span style="top:{hour * HOUR}px">{hour ? clockText(hour) : ''}</span>
        {/each}
      </div>
      <!-- svelte-ignore a11y_no_static_element_interactions -->
      <div
        class={['grid', { entries: view === 'entries' }]}
        style="height:{24 * HOUR}px; --hour:{HOUR}px; --step:{(HOUR * SNAP) / 60}px"
        bind:this={grid}
        tabindex="-1"
        role="group"
        aria-label={view === 'entries' ? m.gridEntries : m.gridWeek}
        onpointerdown={onGridDown}
        onpointermove={(event) => {
          pointing('grid')(event)
          onGridMove(event)
        }}
        onpointerleave={pointingAway}
        onpointerup={onGridUp}
        onpointercancel={cancelGestures}
        ondblclick={onGridDouble}
      >
        <!-- Columns are kept across weeks, so their widths slide. -->
        {#each cols as column, i (i)}
          <div
            class={['col', { today: column.day === today }]}
            style="left:{column.left}%; width:{column.width}%"
          ></div>
        {/each}
        <!-- A non-working Absence's days (#128): the lane's not-allowed
             surface, below the Time entries. -->
        {#each blocked as { day, absence } (absence.id + '/block/' + day)}
          {const box = $derived(laneBox(cols[day], laneShare))}
          <div
            class="absence-block"
            title={t().tracking.absences.blocksDay(absenceTypeLabel(absence.absenceType))}
            style="top:0; height:{24 * HOUR}px; left:{box.left}%; width:{box.width}%"
          ></div>
        {/each}
        {#key days[0]}
          {#if view !== 'entries'}
            <div class="cards" in:fade={{ duration: motion(120) }}>
              {#each cards as card, i (`${key(card.occurrence)}/${card.day}`)}
                {const box = $derived(cardBox(card, eventColumn(card.day)))}
                {const from = $derived(clockText(card.start))}
                {const to = $derived(clockText(card.endLabel))}
                {const ghostly = $derived(isGhost(card.occurrence))}
                {const classOf = $derived(classMark(card.occurrence.class))}
                {const freeOf = $derived(transparencyMark(card.occurrence.transparency))}
                {const times = $derived(span(card.occurrence))}
                {const day = $derived(visibleDays[card.day])}
                <!-- Only the piece holding an end may resize it: a
                     continuation piece starts at 0 or ends at 24. -->
                {const startHere = $derived(!!times && splitWall(times.start).day === day)}
                {const endHere = $derived(
                  !!times &&
                    (splitWall(times.end).day === day ||
                      (splitWall(times.end).minutes === 0 &&
                        addDays(day, 1) === splitWall(times.end).day)),
                )}
                {const grabbedEnd = $derived(
                  grabbed?.key === key(card.occurrence) ? grabbed.edge : null,
                )}
                <article
                  class={[
                    'ev',
                    {
                      ghost: ghostly,
                      declined: card.occurrence.declined,
                      selected: key(card.occurrence) === selectedKey,
                      movable: movable(card.occurrence),
                      stacked: card.lane > 0 && card.lanes === 2,
                      behind: card.lane === 0 && card.lanes === 2,
                      short: card.end - card.start < 0.5,
                      cancelled: card.occurrence.cancelled,
                      changed: card.occurrence.changed,
                      pending: card.occurrence.pending,
                      conflict:
                        card.occurrence.conflict ||
                        (card.occurrence.deliveryFailed && !card.occurrence.pending),
                    },
                  ]}
                  data-key={ghostly ? 'ghost' : key(card.occurrence)}
                  data-edges={`${startHere ? 'start' : ''} ${endHere ? 'end' : ''}`.trim()}
                  aria-current={key(card.occurrence) === selectedKey || undefined}
                  aria-label="{card.occurrence.title}, {from}–{to}{card.occurrence.categories.length
                    ? `, ${card.occurrence.categories.join(', ')}`
                    : ''}{classOf ? `, ${classOf}` : ''}{freeOf ? `, ${freeOf}` : ''}{card
                    .occurrence.declined
                    ? `, ${m.card.declined}`
                    : ''}{card.occurrence.cancelled ? `, ${m.card.cancelled}` : ''}{unsettledLabel(
                    card.occurrence,
                  )}"
                  title={markTitle(card.occurrence)}
                  style="top:{card.start * HOUR + 1}px; height:{Math.max(
                    card.end - card.start,
                    MIN_CARD_HOURS,
                  ) *
                    HOUR -
                    3}px; left:calc({box.left}% + 3px); width:calc({box.width}% - 6px); z-index:{card.lane +
                    1}; --c:{ghostly
                    ? 'var(--accent)'
                    : colorOf.get(card.occurrence.id.calendarId)}"
                  in:fly={moved.has(key(card.occurrence))
                    ? { duration: 0 }
                    : {
                        y: 10,
                        duration: motion(260),
                        delay: motion(Math.min(i, 30) * 10),
                        easing: backOut,
                      }}
                >
                  <div class="t">
                    {@render categoryDots(card.occurrence.categories)}
                    {@render classBadge(card.occurrence.class)}
                    {@render freeBadge(card.occurrence.transparency)}
                    {card.occurrence.title}
                  </div>
                  {#if card.end - card.start >= 0.75}
                    <div class="m">{from} – {to}</div>
                  {/if}
                  {#if card.occurrence.description && card.end - card.start >= 1}
                    <div class="d">{card.occurrence.description}</div>
                  {/if}
                  {#if movable(card.occurrence)}
                    {#if startHere}{@render resizeHandle('start', grabbedEnd === 'start')}{/if}
                    {#if endHere}{@render resizeHandle('end', grabbedEnd === 'end')}{/if}
                  {/if}
                </article>
              {/each}
            </div>
          {/if}
        {/key}
        {#each runs as run (`${run.day}/${run.ids[0]}`)}
          {const box = $derived(laneBox(cols[run.day], laneShare))}
          {const label = $derived([run.customer, run.project].filter(Boolean).join(' · '))}
          {const height = $derived(run.end - run.start)}
          {const customerColor = $derived(timeCustomerColorHex(run.colorCode))}
          <div
            class={['lane', { stale: tracker?.needsLogin, colored: !!customerColor }]}
            style:--customer-color={customerColor}
            style="top:{run.start * HOUR + 1}px; height:{Math.max(height, MIN_CARD_HOURS) * HOUR -
              2}px; left:calc({box.left}% + 2px); width:calc({box.width}% - 4px)"
          >
            {#each run.parts as part, pi (part.id)}
              {const partHeight = $derived(part.end - part.start)}
              {const nextPart = $derived(run.parts[pi + 1])}
              {const targetHeight = $derived(
                nextPart
                  ? Math.min(
                      Math.max(partHeight, MIN_CARD_HOURS),
                      Math.max(nextPart.start - part.start, partHeight),
                    )
                  : Math.max(partHeight, MIN_CARD_HOURS),
              )}
              {const heading = $derived(part.text || label)}
              {const projected = $derived(projectedIds.has(part.id))}
              {const entry = $derived(entryById(part.id))}
              {const lock = $derived(entry && !projected ? entryLock(entry) : null)}
              <button
                class={[
                  'run part',
                  {
                    unbillable: !run.billable,
                    short: partHeight < 0.5,
                    tight: partHeight >= 0.5 && partHeight < 0.75,
                    projected,
                    locked: !!lock,
                  },
                ]}
                data-key="{LANE_PREFIX}{part.id}"
                aria-busy={projected}
                disabled={projected}
                onfocus={() => {
                  focusedId = entry?.id ?? null
                  focusedDay = visibleDays[run.day] ?? null
                }}
                onblur={() => {
                  focusedId = null
                  focusedDay = null
                }}
                style="top:{(part.start - run.start) * HOUR}px; height:{targetHeight * HOUR -
                  (nextPart ? 0 : 2)}px"
                aria-label="{[part.text, label, run.service]
                  .filter(Boolean)
                  .join(', ')}, {clockText(part.startLabel)}–{clockText(part.endLabel)}{lock
                  ? `, ${m.lane.lockedSuffix(lock)}`
                  : ''}{entry && !lock && !projected && !entryReason(entry)
                  ? `, ${m.lane.keys}`
                  : ''}"
                title={projected
                  ? m.lane.booking
                  : tracker?.needsLogin
                    ? m.lane.needsLogin
                    : lock
                      ? m.lane.lockedEntry(lock)
                      : label}
                onclick={(event) => {
                  if (suppressLaneClick) {
                    suppressLaneClick = false
                    return
                  }
                  // A click selects the entry: WebKit does not focus a
                  // button on click, and the keyboard gestures need it.
                  event.currentTarget.focus()
                  if (entry) openEntry(entry, 'update', event.currentTarget)
                }}
              >
                <span class="t">
                  {#if lock}<span class="lock" role="img" aria-label={m.lane.locked}>
                      <Icon path={mdiLock} />
                    </span>{/if}{heading}
                </span>
                {#if partHeight >= 0.5}
                  <span class="m">
                    {clockText(part.startLabel)} · {duration(part.to - part.from)}{#if run.billable}
                      <Billable />{/if}
                  </span>
                {/if}
                {#if entry && !lock && !projected && !entryReason(entry)}
                  {@render resizeHandle('start')}
                  {@render resizeHandle('end')}
                {/if}
              </button>
            {/each}
          </div>
        {/each}
        {#each lockedLane as { day, lock } (day)}
          {const box = $derived(laneBox(cols[day], laneShare))}
          <div
            class="edit-lock"
            title={m.lane.lockedDay(lock)}
            style="left:{box.left}%; width:{box.width}%"
          ></div>
        {/each}
        <!-- Nonbusiness days (#600): a tint under everything in the lane. Only
             its label is above, so the name and its title stay readable over
             refusing surfaces and Time entries scrolled beneath it. -->
        {#each nonbusiness as mark (mark.day)}
          {const box = $derived(laneBox(cols[mark.day], laneShare))}
          <div
            class={['nonbusiness', { stale: tracker?.needsLogin }]}
            style="left:{box.left}%; width:{box.width}%"
          >
            <div
              class="nonbusiness-label"
              title="{mark.name}{mark.halfDay ? `, ${m.lane.halfDay}` : ''}"
            >
              <span class="name">{mark.name}</span>
              {#if mark.halfDay}<span>{m.lane.halfDay}</span>{/if}
            </div>
          </div>
        {/each}
        {#if lanePreview}
          {const box = $derived(laneBox(cols[lanePreview.column], laneShare))}
          <div
            class="lane booking"
            data-testid="lane-preview"
            style="top:{lanePreview.start * HOUR + 1}px; height:{(lanePreview.end -
              lanePreview.start) *
              HOUR -
              2}px; left:calc({box.left}% + 2px); width:calc({box.width}% - 4px)"
          >
            {#if lanePreview.end - lanePreview.start >= 0.5}
              <span>{clockText(lanePreview.start)} – {clockText(lanePreview.end)}</span>
            {/if}
          </div>
        {/if}
        {#if entryPreview && entryDrag}
          {const box = $derived(laneBox(cols[entryPreview.column], laneShare))}
          {const moving = $derived(entryDrag.entry)}
          <div
            class={['lane booking moving', { short: entryPreview.end - entryPreview.start < 0.5 }]}
            data-testid="entry-preview"
            style="top:{entryPreview.start * HOUR + 1}px; height:{(entryPreview.end -
              entryPreview.start) *
              HOUR -
              2}px; left:calc({box.left}% + 2px); width:calc({box.width}% - 4px)"
          >
            <span class="t">
              {entryTitle(moving)}
            </span>
            {#if entryPreview.end - entryPreview.start >= 0.5}
              <span>{clockText(entryPreview.start)} – {clockText(entryPreview.end)}</span>
            {/if}
            {#if entryDrag.kind === 'resize'}{@render resizeHandle(
                entryDrag.edge ?? 'end',
                true,
              )}{/if}
          </div>
        {/if}
        {#if visibleDays.includes(nowAt.day)}
          {const column = $derived(cols[visibleDays.indexOf(nowAt.day)])}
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

  {#if focusedEntry}
    {const reason = $derived(entryReason(focusedEntry))}
    <p class="status entry" aria-live="polite">
      <b>
        {entryTitle(focusedEntry)}
      </b>
      <span class="when">{entryWhen(focusedEntry)}</span>
      {#if reason}
        <span>{m.status.readOnly(entryReadOnlyText(reason))}</span><kbd class="key-badge">
          Enter
        </kbd>
        {m.status.details}
      {:else}
        <kbd class="key-badge">Alt ←↑↓→</kbd>
        {m.status.move} <kbd class="key-badge">Alt ⇧ ↑↓</kbd>
        {m.status.length} <kbd class="key-badge">Enter</kbd>
        {m.status.edit}
      {/if}
      {#if !copyRefusal(focusedEntry)}
        <kbd class="key-badge">{copyChord.label}</kbd>
        {m.status.copy}
      {/if}
    </p>
  {:else if selected}
    {const when = $derived(whenText(selected))}
    <p class="status" aria-live="polite">
      <b>{selected.title}</b>
      {#if when}<span class="when">{when}</span>{/if}
      {#if selected.readOnly}
        <span>
          {m.status.readOnly(lowerFirst(readOnlyReason(selected)))}
        </span><kbd class="key-badge">Enter</kbd>
        {m.status.details}
        {#if deletable(selected)}<kbd class="key-badge">Del</kbd>
          {m.status.delete}{/if}
      {:else}
        {#if movable(selected)}<kbd class="key-badge">Alt ←↑↓→</kbd>
          {m.status.move} <kbd class="key-badge">Alt ⇧ ↑↓</kbd>
          {m.status.length}{/if}
        <kbd class="key-badge">Enter</kbd>
        {m.status.edit} <kbd class="key-badge">Del</kbd>
        {m.status.delete}
      {/if}
      <kbd class="key-badge">{copyChord.label}</kbd>
      {m.status.copy}
      {#if offersTracking(selected)}
        <kbd class="key-badge">{trackKey.label}</kbd>
        {m.status.track}
      {/if}
      <kbd class="key-badge">Esc</kbd>
      {m.status.deselect}
    </p>
  {/if}

  {#if toast}
    <div
      class={['toast', { 'toast-error': toast.kind === 'error' }]}
      role={toast.kind === 'error' ? 'alert' : 'status'}
      data-testid="toast"
      onfocusin={pauseToast}
      onfocusout={onToastFocusOut}
      onpointerenter={pauseToast}
      onpointerleave={resumeToast}
      transition:fly={{ y: 12, duration: motion(180) }}
    >
      {#if toast.kind === 'error'}<strong class="toast-error-cue">{m.toast.error}</strong>{/if}
      <span>{toast.message()}</span>
      {#if toast.undo != null}
        {const action = $derived(toast.undo)}
        <button title={undoChord.label} onclick={() => turn('undo', action)}>{m.undo.undo}</button>
      {/if}
      {#if toast.kind === 'error'}
        <button onclick={dismissToast}>{t().common.dismiss}</button>
      {/if}
    </div>
  {/if}

  {#if laneOpen}
    {const run = $derived(laneOpen.run)}
    <Popover
      anchor={laneOpen.anchor}
      label={m.lane.popover(run.customer)}
      width={260}
      onclose={() => (laneOpen = null)}
    >
      <div class="entry">
        <h2>{run.customer}</h2>
        {#if run.project || run.service}
          <p>{[run.project, run.service].filter(Boolean).join(' · ')}</p>
        {/if}
        <p>
          {clockText(run.start)} – {clockText(run.endLabel)} · {duration(run.ms)}{#if run.billable}
            <Billable />{/if}
        </p>
        {#each run.texts as text, i (i)}<p class="text">{text}</p>{/each}
      </div>
    </Popover>
  {/if}

  {#if absenceOpen && absenceShown}
    {const absence = $derived(absenceShown)}
    <Popover
      anchor={absenceOpen.anchor}
      label={t().tracking.absences.popover(absenceTypeLabel(absence.absenceType))}
      width={270}
      onclose={() => (absenceOpen = null)}
    >
      <div class="entry">
        <h2>{absenceTypeLabel(absence.absenceType)}</h2>
        <p>{absenceSpanText(absence)}</p>
        <p>{absenceStatusText(absence.status)}</p>
        {#if absence.halfDay}<p>{t().tracking.absences.halfDay}</p>{/if}
        {#if absence.countHours != null}<p>
            {t().tracking.absences.overtimeHours(formatNumber(absence.countHours))}
          </p>{/if}
        {#if absence.sickNote}<p>{t().tracking.absences.sickNoteRecorded}</p>{/if}
        {#if absence.note}<p class="text">{absence.note}</p>{/if}
        {#if absence.publicNote}<p class="text public">{absence.publicNote}</p>{/if}
      </div>
    </Popover>
  {/if}

  {#if bookingAbsence}
    {#key bookingAbsence}
      <!-- Fixed for this form's life, so not a $derived: a late answer must
           name the form that asked, not the one open by then, if any. -->
      <!-- svelte-ignore state_referenced_locally -->
      {const opening = bookingAbsence}
      <AbsenceDialog
        anchor={opening.anchor}
        start={opening.start}
        login={tracker?.email ?? null}
        {zone}
        onbooked={(absence) => absenceBooked(absence, opening)}
        onremoved={(entryId) => {
          entryWrites.remove(entryId)
          reloadTracking()
        }}
        onfailed={() => void resync()}
        onclose={() => (bookingAbsence = null)}
      />
    {/key}
  {/if}

  {#if editing}
    {#key editing.occurrence ? key(editing.occurrence) : editing.draft}
      <EventPopover
        anchor={anchorOf}
        occurrence={editing.occurrence}
        detail={editing.detail}
        draft={editing.draft}
        {zone}
        calendars={writableCalendars}
        calendarGone={!!editing.occurrence && calendarGone(editing.occurrence)}
        {categorySuggestions}
        categoryColors={categoryColorOf}
        suggestAttendees={(calendarId) =>
          commands.listAttendeeSuggestions(calendarId, new Date().toISOString())}
        {saveError}
        focusOn={editing.focusOn}
        deletable={editing.occurrence ? deletable(editing.occurrence) : false}
        onsave={saveEdit}
        ondelete={() => editing?.occurrence && remove(editing.occurrence)}
        onclose={closePopover}
        ontrack={editing.occurrence && offersTracking(editing.occurrence)
          ? () => editing?.occurrence && track(editing.occurrence)
          : undefined}
        onreply={editing.occurrence?.isInvitation
          ? (partstat, scope) => editing?.occurrence && reply(editing.occurrence, partstat, scope)
          : undefined}
        onretry={editing.occurrence?.isInvitation
          ? () => editing?.occurrence && retry(editing.occurrence)
          : undefined}
        onsettle={settle}
        ondismisschanges={(shown) =>
          editing?.occurrence && void dismissChanges(editing.occurrence, shown)}
        {settling}
        onresend={(address) => editing?.occurrence && resend(editing.occurrence, address)}
        onmeeting={(action) =>
          editing?.occurrence && void runMeetingAction(editing.occurrence, action)}
      />
    {/key}
  {/if}

  {#if tracking}
    {#key tracking.occurrence ? key(tracking.occurrence) : tracking.target.kind !== 'entry' ? `${tracking.target.span.start}/${tracking.target.span.end}` : `entry:${tracking.opening}`}
      <!-- Fixed for this dialog's life, so not a $derived: a late answer must
           name the opening that asked, not the one open by then (#517). -->
      <!-- svelte-ignore state_referenced_locally -->
      {const opening = tracking.opening}
      <TrackDialog
        anchor={tracking.anchor}
        target={tracking.target}
        entries={advisoryEntries}
        {readOnlyContext}
        {deletingIds}
        {absences}
        {tracker}
        {zone}
        choices={choiceCache}
        onpending={entryWrites.project}
        onbooked={booked}
        onedited={(result, outcome) => edited(result, opening, outcome)}
        ondeleting={entryWrites.deleting}
        ondeleted={(entryId, undo) => deleted(entryId, undo, opening)}
        onfailed={pendingFailed}
        onclose={closeTracking}
      />
    {/key}
  {/if}

  {#if asking}
    {const prompt = $derived(asking)}
    <Popover
      anchor={anchorOf}
      label={m.scope[prompt.action].label(prompt.occurrence.title)}
      width={240}
      onclose={prompt.revert}
    >
      {#key prompt}
        <ScopePrompt
          title={prompt.whole ? m.scope.deleteMeeting : m.scope[prompt.action].question}
          available={prompt.available ??
            (prompt.occurrence.isFirst ? ['thisOne', 'all'] : undefined)}
          onpick={prompt.apply}
          oncancel={prompt.revert}
        />
      {/key}
    </Popover>
  {/if}

  {#if palette}
    <Palette
      {...paletteView}
      resetKey={paletteSession}
      bind:query={paletteQuery}
      onclose={closePalette}
    />
  {/if}

  {#if help}
    <ShortcutsHelp
      bind:this={helpDialog}
      anchor={commandsButton ?? null}
      hasTracker={!!tracker}
      canBook={!!tracker && !tracker.needsLogin}
      {absenceBookable}
      onclose={closeHelp}
    />
  {/if}

  {#if importFile && calendars.length}
    {#key importFile}
      <ImportDialog
        beside={commandsButton ?? null}
        bind:busy={importBusy}
        file={importFile}
        calendars={writableCalendars}
        defaultCalendarId={defaultCalendars[0]?.id ?? null}
        {zone}
        onclose={closeImport}
      />
    {/key}
  {/if}

  <input
    class="icsinput"
    bind:this={icsInput}
    type="file"
    accept=".ics,.ical,text/calendar"
    onchange={icsPicked}
    tabindex="-1"
    aria-hidden="true"
  />
</div>

<style>
  .week {
    height: 100%;
    display: flex;
    flex-direction: column;
    position: relative;
  }
  /* The palette's file chooser: a hidden input, no extra plugin. */
  .icsinput {
    display: none;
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
    flex-wrap: wrap;
    align-items: center;
    gap: 6px 20px;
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
    border: 1px solid var(--muted);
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
  .legend {
    /* Fills the middle, pinning the controls to the right edge. With less
       than this left beside them, the controls move to the next row. */
    flex: 1 1 16em;
    display: flex;
    /* Wraps onto more rows rather than hiding names: each one is a toggle. */
    flex-wrap: wrap;
    min-width: 0;
    gap: 4px 14px;
    font-size: 12px;
    color: var(--muted);
    list-style: none;
    margin: 0;
    padding: 0;
  }
  /* A single name, or none, needs only its own width. */
  .legend:not(:has(> li + li)) {
    flex-basis: auto;
  }
  .legend li {
    display: flex;
    align-items: center;
    gap: 4px;
    min-width: 0;
    max-width: 100%;
    white-space: nowrap;
    overflow: hidden;
    text-overflow: ellipsis;
  }
  .legend li.gone {
    text-decoration: line-through;
  }
  /* Hidden: a faded ring instead of the filled dot. The name keeps its
     colour, so it keeps its contrast. */
  .legend li.hidden .cdot {
    background: transparent;
    box-shadow: inset 0 0 0 1.5px var(--c);
    opacity: 0.6;
  }
  .legend .cname {
    /* A 24px-high target (WCAG 2.5.8) without growing the 12px text. */
    display: inline-block;
    /* Shrinks and truncates on its own, so the sync slot stays visible. */
    min-width: 0;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
    font: inherit;
    line-height: 24px;
    color: inherit;
    background: none;
    border: none;
    padding: 0;
    cursor: pointer;
  }
  .allhidden {
    margin: 0 24px;
    color: var(--muted);
    font-size: 0.85em;
  }
  .allhidden button {
    font: inherit;
    color: inherit;
    background: none;
    border: none;
    padding: 0;
    text-decoration: underline;
    cursor: pointer;
  }
  .legend .cdot {
    display: inline-block;
    flex: none;
    width: 7px;
    height: 7px;
    border-radius: 50%;
    background: var(--c);
    /* The legend row's 4px gap makes up the rest of the 6px name offset. */
    margin-right: 2px;
    vertical-align: 1px;
    padding: 0;
  }
  .controls {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    justify-content: flex-end;
    gap: inherit;
    margin-left: auto;
  }
  .cmd,
  .book-absence {
    flex: none;
    white-space: nowrap;
    display: flex;
    align-items: center;
    gap: 8px;
    color: var(--muted);
    font-size: 12px;
    padding: 6px 10px;
    border-radius: 9px;
    border: 1px solid var(--muted);
  }
  .cmd:hover,
  .book-absence:hover {
    color: var(--fg);
    background: var(--surface);
  }
  /* A narrow window: the Absence button makes room for itself, so Commands
   * stays as reachable as without it (#615). */
  @media (max-width: 1100px) {
    header {
      column-gap: 10px;
    }
    .book-absence .word {
      display: none;
    }
  }
  .error {
    margin: 0 24px;
    color: #d9473f;
  }
  .syncoutcome {
    margin: 0 24px;
    color: var(--muted);
    font-size: 0.85em;
  }
  .weekendhint {
    margin: 0 24px;
    color: var(--muted);
    font-size: 0.85em;
    text-decoration: underline;
    cursor: pointer;
  }
  .sronly {
    position: absolute;
    width: 1px;
    height: 1px;
    overflow: hidden;
    clip-path: inset(50%);
    white-space: nowrap;
  }
  .syncing {
    display: flex;
    align-items: center;
    justify-content: flex-end;
    gap: 4px;
    /* Room for the spinner and "12 of 12 Calendars" even while empty, so a
       sync never reflows the header; the height matters once the slot has
       a row to itself. */
    flex: none;
    width: 9em;
    min-height: 1lh;
    overflow: hidden;
    text-align: end;
    white-space: nowrap;
    /* A message read at 12px: --muted fails AA on the dark surface
       (ADR 0014), so the status uses the foreground token. */
    color: var(--fg);
    font-size: 12px;
  }
  .syncing .label {
    min-width: 0;
    overflow: hidden;
    text-overflow: ellipsis;
  }

  /* An indicator's slot, kept even while idle so transitions never reflow. */
  .syncmark {
    display: inline-flex;
    width: 10px;
    height: 10px;
    flex: none;
    vertical-align: middle;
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
    /* A narrow column never spills into the next one: the tracked total
     * shrinks (with an ellipsis) before anything overflows. */
    overflow: hidden;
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
  /* Category dots: a decoration beside the title; the aria-label names them. */
  .catdots {
    display: inline-flex;
    gap: 2px;
    margin-right: 4px;
    vertical-align: middle;
  }
  .catdot {
    width: 6px;
    height: 6px;
    border-radius: 50%;
    background: var(--cat);
  }
  /* The class mark: one lock for any non-public Event; the card's
   * aria-label and the mark's title say which class. */
  .lock {
    margin-right: 3px;
    vertical-align: middle;
  }
  /* A preview stands in for an Event the core is still creating (#241
   * review): drawn, never clicked. */
  .ad.ghost {
    background: color-mix(in srgb, var(--accent) 8%, transparent);
    border: 1.5px dashed color-mix(in srgb, var(--accent) 60%, transparent);
    color: var(--fg);
    pointer-events: none;
  }
  /* An Absence in the strip (#128): date-based like an All-day Event but
   * never one. Events are solid pills in a Calendar's colour; an Absence
   * is a squared, striped band in the app's accent (red for the sick-day
   * family) with a solid left edge, so no Calendar colour can make it
   * pass for an Event: denser once approved, lighter and dashed while
   * still enquired, faded once ruled out, dimmed when the tracker needs
   * login. */
  .ad.absence {
    --absence: var(--accent);
    text-align: left;
    cursor: pointer;
    border-radius: 6px;
    border: 1px solid color-mix(in srgb, var(--absence) 55%, transparent);
    border-left: 3px solid var(--absence);
    background: repeating-linear-gradient(
      135deg,
      color-mix(in srgb, var(--absence) 18%, transparent) 0 5px,
      transparent 5px 10px
    );
    color: color-mix(in srgb, var(--absence) 35%, var(--fg));
  }
  .ad.absence.sick {
    --absence: var(--danger);
  }
  .ad.absence.enquired {
    border-style: dashed;
    border-left-style: solid;
    background: repeating-linear-gradient(
      135deg,
      color-mix(in srgb, var(--absence) 11%, transparent) 0 5px,
      transparent 5px 10px
    );
  }
  .ad.absence.ruled-out {
    opacity: 0.55;
    text-decoration: line-through;
  }
  .ad.absence.stale {
    opacity: 0.45;
  }

  .scroll {
    flex: 1;
    overflow-y: auto;
  }
  .weekloading {
    /* A zero-height overlay: it never reflows the grid and never blocks it. */
    position: sticky;
    top: 8px;
    z-index: 5;
    height: 0;
    display: flex;
    align-items: flex-start;
    justify-content: center;
    pointer-events: none;
  }
  .chip {
    display: inline-flex;
    align-items: center;
    gap: 0.5rem;
    padding: 4px 10px;
    border: 1px solid var(--line2);
    border-radius: 999px;
    background: color-mix(in srgb, var(--accent) 8%, var(--surface));
    color: var(--fg);
    font-size: 12px;
    font-weight: 600;
    box-shadow: 0 2px 8px rgb(0 0 0 / 12%);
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
    /* A drag on the grid moves or books, it never selects text: a selection
     * left behind would stay highlighted over the cards the pointer crossed.
     * The prefixed property covers older WebKitGTK. */
    user-select: none;
    -webkit-user-select: none;
    /* The ruler the gestures snap to (#549): the hour line, then the half
     * hour, then both quarter hours, each fainter and placed by the step the
     * pointer and keyboard share. Every line has a tile of its own, an hour
     * high, and opens it: WebKitGTK loses, doubles or smears a 1px stop
     * further down a repeating gradient. */
    background-image:
      linear-gradient(to bottom, var(--grid-hour) 1px, transparent 1px),
      linear-gradient(to bottom, var(--grid-half) 1px, transparent 1px),
      linear-gradient(to bottom, var(--grid-quarter) 1px, transparent 1px),
      linear-gradient(to bottom, var(--grid-quarter) 1px, transparent 1px);
    background-size: 100% var(--hour);
    background-position:
      0 0,
      0 calc(var(--step) * 2),
      0 var(--step),
      0 calc(var(--step) * 3);
  }
  /* It gets the focus after an Undo. The ring is a layer of its own: the
   * columns would cover the grid's outline, and the scroller cuts off what is
   * outside it. */
  .grid:focus-visible {
    outline: none;
  }
  .grid:focus-visible::after {
    content: '';
    position: absolute;
    inset: 0;
    outline: 2px solid var(--accent);
    outline-offset: -2px;
    pointer-events: none;
  }
  .col {
    position: absolute;
    top: 0;
    bottom: 0;
    border-left: 1px solid var(--grid-half);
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
    border-radius: 4px;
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
  .ev.cancelled,
  .ad.cancelled {
    text-decoration: line-through;
  }
  /* A declined Invitation stays visible, muted: still there to re-answer.
   * Its colours are mixed down instead of the whole element's opacity, so
   * the title and time keep their contrast in both themes. */
  .ev.declined,
  .ad.declined {
    background: color-mix(in srgb, var(--c) 5%, var(--surface));
    border-color: color-mix(in srgb, var(--c) 14%, transparent);
    color: var(--muted);
  }
  .ev.movable {
    cursor: grab;
    /* A finger drags it rather than scrolling the grid. */
    touch-action: none;
  }
  /* Both ends of a movable card and of an editable entry resize it
   * (#508, #550): a strip along the whole edge takes the press, and the bar
   * inside it shows that it does, at rest too (#622). One rule for both,
   * tinted per surface. */
  .ev {
    --grip-color: var(--c);
  }
  .lane {
    --grip-color: var(--customer-color, var(--muted));
  }
  .grip {
    position: absolute;
    left: 0;
    right: 0;
    /* A sliver of an entry gives each end its half, so the two stay apart. */
    height: 6px;
    max-height: 50%;
    cursor: ns-resize;
  }
  .grip.start {
    top: 0;
  }
  .grip.end {
    bottom: 0;
  }
  /* No heavier than it has to be: a wash that keeps 3:1 against the surface
   * under it on every Calendar and Customer color in both themes (ADR 0014).
   * It lies behind the text. */
  .grip .bar {
    position: absolute;
    left: 0;
    top: 50%;
    z-index: -1;
    width: 100%;
    height: 50%;
    transform: translateY(-50%);
    background: color-mix(
      in srgb,
      color-mix(in srgb, var(--grip-color) 25%, var(--fg)) var(--wash, 65%),
      transparent
    );
  }
  /* The entry's own fade takes the rest. */
  .run.unbillable {
    --wash: 100%;
  }
  /* A card is never focused itself: its keyboard state is the selection. */
  .ev:hover .bar,
  .ev.selected .bar,
  .run:hover .bar,
  .run:focus-visible .bar,
  .grip.grabbed .bar {
    height: 67%;
    background: var(--fg);
  }
  /* An entry's text starts right under its edge, and a one-line card has no
   * room beside its title: there the bar lies on the very edge, clear of
   * the text (ADR 0014), and only its color strengthens. */
  .lane .grip .bar,
  .short .grip .bar {
    height: min(3px, 67%);
    transform: none;
  }
  .short .grip .bar,
  .tight .grip .bar {
    height: min(2px, 67%);
  }
  .lane .grip.start .bar,
  .short .grip.start .bar {
    top: 0;
  }
  .lane .grip.end .bar,
  .short .grip.end .bar {
    top: auto;
    bottom: 0;
  }
  /* Forced colors would paint every state's own color as the background. */
  @media (forced-colors: active) {
    .grip .bar,
    .ev:hover .bar,
    .ev.selected .bar,
    .run:hover .bar,
    .run:focus-visible .bar,
    .grip.grabbed .bar {
      background: CanvasText;
    }
  }
  .ev.selected,
  .ad.selected {
    outline: 2px solid var(--accent);
    outline-offset: 1px;
  }
  /* The back card of a stacked pair stays there: it is as wide as the day,
     so raised it would hide the front one (#806). */
  .ev.selected:not(.behind),
  .ad.selected {
    z-index: 50 !important;
  }
  .ev.ghost {
    background: color-mix(in srgb, var(--accent) 8%, transparent);
    border: 1.5px dashed color-mix(in srgb, var(--accent) 60%, transparent);
    pointer-events: none;
  }
  .status {
    position: fixed;
    left: 50%;
    bottom: 14px;
    transform: translateX(-50%);
    z-index: 60;
    margin: 0;
    display: flex;
    align-items: center;
    justify-content: center;
    flex-wrap: wrap;
    gap: 6px;
    max-width: calc(100vw - 28px);
    padding: 6px 12px;
    border-radius: 10px;
    background: var(--surface);
    border: 1px solid var(--line2);
    box-shadow: 0 10px 30px rgb(0 0 0 / 0.18);
    font-size: 12px;
    color: var(--muted);
    white-space: nowrap;
  }
  .status b {
    color: var(--fg);
    font-weight: 600;
    margin-right: 4px;
  }
  /* An entry's read-only reason is a long sentence: let it wrap. */
  .status.entry {
    white-space: normal;
    text-align: left;
  }
  .toast {
    position: fixed;
    right: 16px;
    bottom: 14px;
    z-index: 95;
    display: grid;
    grid-template-columns: auto auto;
    align-items: center;
    gap: 10px;
    padding: 8px 12px;
    border-radius: 10px;
    background: var(--fg);
    color: var(--bg);
    font-size: 12.5px;
  }
  .toast.toast-error {
    /* One row, with one button or two. */
    grid-template-columns: auto minmax(0, 1fr);
    grid-auto-flow: column;
    background: var(--surface);
    color: var(--fg);
    border: 1px solid var(--danger);
    border-left-width: 4px;
  }
  .toast-error-cue {
    color: var(--danger);
    font-weight: 700;
  }
  .toast button {
    border: 0;
    background: transparent;
    color: inherit;
    font: inherit;
    font-weight: 600;
    cursor: pointer;
  }
  /* The accent is too faint on the toast's own ground (ADR 0014). */
  .toast button:focus-visible {
    outline-color: currentColor;
  }
  .ev.changed::after,
  .ad.changed::after,
  .ev.pending::after,
  .ev.conflict::after,
  .ad.pending::after,
  .ad.conflict::after {
    content: '';
    position: absolute;
    top: 6px;
    right: 6px;
    width: 6px;
    height: 6px;
    border-radius: 50%;
    background: var(--muted);
  }
  /* Keeps the title and its continuation mark clear of the dot. */
  .ev.changed,
  .ad.changed,
  .ad.pending,
  .ad.conflict {
    padding-right: 16px;
  }
  .ev.changed::after,
  .ad.changed::after {
    background: var(--accent);
    /* Its edge stays 3:1 on any Calendar's tint (ADR 0014). */
    box-shadow: 0 0 0 1.5px var(--surface);
  }
  .ev.conflict,
  .ad.conflict {
    border-color: var(--danger);
  }
  .ev.conflict::after,
  .ad.conflict::after {
    background: var(--danger);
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
  .d {
    white-space: nowrap;
    overflow: hidden;
    text-overflow: ellipsis;
    font-size: 11px;
    color: var(--muted);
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

  /* The Time-entry lane (decision #16): quieter than Events. */
  .head .tracked {
    min-width: 0;
    margin-left: auto;
    overflow: hidden;
    font-size: 0.75em;
    color: var(--muted);
    font-variant-numeric: tabular-nums;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .head .tracked b {
    color: var(--fg);
    font-weight: 600;
  }
  .lane {
    position: absolute;
    z-index: 2;
  }
  .lane.stale {
    opacity: 0.45;
  }
  /* The span a lane press will book, drawn while dragging — the lane's
   * counterpart to a new Event's ghost card (#126). */
  .lane.booking {
    box-sizing: border-box;
    z-index: 3;
    border: 1.5px dashed color-mix(in srgb, var(--accent) 60%, transparent);
    border-radius: 4px;
    background: color-mix(in srgb, var(--accent) 8%, transparent);
    color: var(--muted);
    font-size: 0.72em;
    font-variant-numeric: tabular-nums;
    padding: 2px 5px;
    overflow: hidden;
    pointer-events: none;
  }
  .lane.booking.moving {
    display: flex;
    flex-direction: column;
    align-items: flex-start;
  }
  .lane.booking .t {
    font-weight: 600;
    white-space: nowrap;
    overflow: hidden;
    text-overflow: ellipsis;
    max-width: 100%;
  }
  .run {
    /* Keeps the handles' bars above its own surface. */
    isolation: isolate;
    /* Explicit, as on .ev: the `button { all: unset }` reset leaves it
     * content-box, growing every entry by its padding and border into
     * the next one. */
    box-sizing: border-box;
    display: flex;
    flex-direction: column;
    align-items: flex-start;
    gap: 1px;
    width: 100%;
    height: 100%;
    overflow: hidden;
    padding: 2px 5px;
    border: 1px solid color-mix(in srgb, var(--customer-color, var(--muted)) 40%, transparent);
    border-radius: 4px;
    background: color-mix(in srgb, var(--customer-color, var(--muted)) 16%, transparent);
    color: var(--fg);
    font: inherit;
    font-size: 0.72em;
    text-align: left;
    cursor: pointer;
  }
  .run.unbillable {
    opacity: 0.65;
  }
  /* A booking Clockodo has not confirmed yet (#221): drawn, but plainly
   * not settled. */
  .run.projected {
    opacity: 0.7;
    border-style: dashed;
  }
  /* Each entry in a merged run is its own drag surface (#126 review):
   * absolutely placed over its segment, never touch-panned away. */
  .run.part {
    position: absolute;
    left: 0;
    width: 100%;
    touch-action: none;
  }
  /* A focused entry is the selected one (#508): the app's accent ring,
   * inset so neighbouring parts cannot cover it, and a lifted surface so
   * it reads at a glance. The global button ring sits 2px outside. */
  .run:focus-visible {
    outline: 2px solid var(--accent);
    outline-offset: -2px;
    background: color-mix(in srgb, var(--customer-color, var(--muted)) 30%, transparent);
    z-index: 1;
  }
  /* Drawn at its real length, like a short Event, so it never spills
   * over the entry after it. */
  .run.short {
    flex-direction: row;
    align-items: center;
    padding-block: 0;
  }
  /* A Time entry before the edit lock stays readable, never editable
   * (#331): the dashed edge, the quieter surface and the lock say so.
   * The text keeps its contrast, as ADR 0014 requires: muting text that
   * carries meaning is a defect, not a style. */
  .run.locked {
    border-style: dashed;
    background: color-mix(in srgb, var(--customer-color, var(--muted)) 8%, transparent);
  }
  /* Two lines on half an hour: closer together, off the handles. */
  .run.tight {
    gap: 0;
    line-height: 12px;
  }
  .run .t {
    font-weight: 600;
    white-space: nowrap;
    overflow: hidden;
    text-overflow: ellipsis;
    max-width: 100%;
  }
  /* The tighter line would clip its descenders. */
  .run.tight .t {
    margin-bottom: -2px;
    padding-bottom: 2px;
  }
  .run .m {
    color: var(--muted);
    font-variant-numeric: tabular-nums;
    max-width: 100%;
  }
  /* A day a non-working Absence blocks (#128): quietly hatched, with the
   * not-allowed cursor saying the refusal before a press. */
  .absence-block {
    position: absolute;
    z-index: 1;
    cursor: not-allowed;
    background: repeating-linear-gradient(
      135deg,
      color-mix(in srgb, var(--muted) 9%, transparent) 0 4px,
      transparent 4px 8px
    );
  }
  /* A day before the edit lock (#331): the lane's not-allowed surface for
   * new Time entries. Under the Time entries, whose parts stay clickable for their details. */
  .edit-lock {
    position: absolute;
    inset-block: 0;
    z-index: 1;
    cursor: not-allowed;
    background: repeating-linear-gradient(
      135deg,
      color-mix(in srgb, var(--muted) 7%, transparent) 0 4px,
      transparent 4px 8px
    );
  }
  /* A Nonbusiness day (#600) informs and never refuses: a plain tint, not
   * the hatching of the two surfaces above, and no cursor of its own. */
  .nonbusiness {
    position: absolute;
    inset-block: 0;
    pointer-events: none;
    --tint: 11%;
    background: color-mix(in srgb, var(--accent) var(--tint), transparent);
  }
  /* Only the tint dims: a faded label would fail AA (ADR 0014). */
  .nonbusiness.stale {
    --tint: 5%;
  }
  /* Stays at the top of the lane while the week scrolls. It takes the
   * pointer for its title only: a press on it still books the lane. */
  .nonbusiness-label {
    position: sticky;
    top: 0;
    z-index: 3;
    display: grid;
    padding: 3px 5px;
    background: color-mix(in srgb, var(--accent) var(--tint), var(--bg));
    pointer-events: auto;
    font-size: 11px;
    line-height: 1.3;
    color: var(--fg);
  }
  .nonbusiness-label span {
    min-width: 0;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .nonbusiness-label .name {
    font-weight: 600;
  }
  .viewswitch {
    flex: none;
    display: inline-flex;
    gap: 2px;
    padding: 2px;
    border: 1px solid var(--muted);
    border-radius: 9px;
  }
  .weeksummary {
    color: var(--fg);
    font-size: 12px;
    font-variant-numeric: tabular-nums;
  }
  .viewswitch button {
    display: inline-flex;
    align-items: center;
    gap: 4px;
    min-height: 24px;
    padding: 4px 10px;
    border-radius: 7px;
    color: var(--muted);
    font-size: 12px;
    white-space: nowrap;
  }
  .viewswitch button:hover {
    color: var(--fg);
  }
  .viewswitch button:disabled,
  .viewswitch button:disabled:hover {
    /* --fg softened by opacity, not --muted: a muted label already fails
       AA at this size (ADR 0014), and half of it much more. */
    color: var(--fg);
    opacity: 0.75;
    cursor: not-allowed;
  }
  .viewswitch button[aria-pressed='true'] {
    color: var(--accent);
    background: color-mix(in srgb, var(--accent) 14%, transparent);
  }
  /* The Time entries view keeps the lane's own width, tinted by Customer. */
  .grid.entries .lane.colored .run {
    border: 2px solid var(--customer-color);
  }
  /* A locked entry keeps its dashed edge there too (#331), color and
   * width from the tint above. */
  .grid.entries .lane.colored .run.locked {
    border-style: dashed;
  }
  .entry h2 {
    margin: 0 0 0.25rem;
    font-size: 1rem;
  }
  .entry p {
    margin: 0.2rem 0;
  }
  .entry .text {
    white-space: pre-wrap;
  }
</style>
