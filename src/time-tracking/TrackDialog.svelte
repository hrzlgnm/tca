<!-- Copyright 2026 hrzlgnm -->
<!-- SPDX-License-Identifier: MIT -->

<!-- Booking a Time entry on a span under a Category's Tracking mapping
     (#44, variant T3 of decision #18), or without one (#126): a manual one,
     pre-filled from the most recent successful booking's choice (the
     last-used choice), never a Tracking mapping. Either way, with a
     stored choice it opens as a one-line confirm with its text editable:
     Enter books and c changes the Customer. Without one, or on change, a
     stepper walks customer → project → (subproject) → service with one
     search field; Backspace steps back and a chip jumps to its step. The
     last step edits start, end, text and billable (Alt B). When exactly one
     service is available (#127) the service step collapses on forward
     arrival and that service is preselected, shown in the confirm. -->
<script lang="ts">
  import { tick, untrack } from 'svelte'
  import {
    commands,
    apiError,
    timeEntrySnapshot,
    type AbsenceView,
    type Booked,
    type Choice,
    type CustomerBookingPreference,
    type Pickers,
    type Suggestion,
    type TimeEntryView,
    type TimeTrackerStatus,
  } from '../contract'
  import Billable from './Billable.svelte'
  import { duration } from './lane'
  import { absenceSpanText, absenceTypeLabel, blockingAbsence } from './absence'
  import {
    addDays,
    dayShift,
    keptOrOnQuarterHour,
    quarterHourAfter,
    shiftWall,
    splitWall,
    wallAt,
    wallMinutes,
    zonedInstant,
    type WallTime,
  } from '../shared/layout'
  import Popover from '../shared/Popover.svelte'
  import TimeField from '../shared/TimeField.svelte'
  import { spellcheck } from '../spell/spellcheck'
  import {
    allowedServices,
    choiceOfEntry,
    coveredEntries,
    coveredEntryWord,
    entryLabel,
    entryReadOnlyReason,
    overlapText,
    singletonService,
    stepsFor,
    usableChoice,
    type ChoiceCache,
    type CoveredOutcome,
    type EntryReadOnlyContext,
    type PendingFailure,
    type PickerKind,
    type RequestedEntry,
    type Step,
    type TrackTarget,
  } from './track'

  let {
    anchor,
    target,
    entries,
    readOnlyContext,
    deletingIds,
    absences = [],
    tracker,
    zone,
    choices,
    onpending,
    onbooked,
    onedited,
    ondeleting,
    ondeleted,
    oncovereddeleted,
    onfailed,
    onclose,
  }: {
    anchor: Element | null
    /** A span to book under a Category's mapping, a manual span, or an
     * existing Time entry being edited or copied (#126). */
    target: TrackTarget
    /** The lane's Time entries, for the overlap warning. */
    entries: TimeEntryView[]
    /** The lane's read-only facts (#616): an entry this refuses is never
     * offered as covered, since only entries Clockodo really holds and can
     * change may be deleted. */
    readOnlyContext: EntryReadOnlyContext
    /** Entries whose deletion is already in flight (#616): never offered
     * again. */
    deletingIds?: ReadonlySet<number>
    /** The lane's Absences (#128): a non-working one blocks new spans. */
    absences?: AbsenceView[]
    /** The Time tracker booked on: its login and edit lock can refuse. */
    tracker: TimeTrackerStatus | null
    zone: string
    /** The Week view's presentation read-cache for this login (#243). */
    choices: ChoiceCache
    /** Projects a booking the lane draws until Clockodo answers (#221):
     * returns the operation's key, which `onbooked` settles. */
    onpending?: (entry: RequestedEntry) => number
    onbooked: (booked: Booked, pendingKey: number | null, outcome?: CoveredOutcome) => void
    onedited?: (booked: Booked, outcome?: CoveredOutcome) => void
    /** Hides an entry while Clockodo deletes it (#221). */
    ondeleting?: (entryId: number) => void
    ondeleted?: (entryId: number) => void
    /** A covered entry's deletion landed (#616): settled in the lane, with
     * no toast or close of its own — the booking's one toast counts it. */
    oncovereddeleted?: (entryId: number) => void
    /** A save failed in a way the lane must resync for (#126, #221); the
     * failure names the projection to settle, if one was drawn. */
    onfailed?: (failed: PendingFailure) => void
    onclose: (cause?: 'outside') => void
  } = $props()

  // Read once: the dialog is remounted for each booking ({#key}).
  const mapped = untrack(() => (target.kind === 'mapping' ? target : null))
  /** The Leading Category the mapping is read and written under; null
   * keeps no mapping (ADR 0020). */
  const category = mapped?.category ?? null
  const manualSpan = untrack(() => (target.kind === 'manual' ? target.span : null))
  const entryTarget = untrack(() => (target.kind === 'entry' ? target : null))
  /** The entry's own booked choice: the editor pre-fills from the
   * entry itself, never the last-used. */
  const entryChoice = untrack(() => (entryTarget ? choiceOfEntry(entryTarget.entry) : null))

  /** Which cached picker list this dialog needs: an editor the full one,
   * a new booking the one with disabled Customers already filtered out. */
  const pickerKind: PickerKind = entryTarget?.apply === 'update' ? 'full' : 'booking'

  let pickers = $state<Pickers | null>(untrack(() => choices.cachedPickers(pickerKind)))
  let preferences = $state<CustomerBookingPreference[]>(
    untrack(() => choices.cachedPreferences() ?? []),
  )
  let suggestion = $state<Suggestion | null>(null)
  /** Manual booking's pre-fill: the most recent successful booking's
   * choice (#126), never a Tracking mapping. */
  let lastUsed = $state<Choice | null>(null)
  /** An entry being edited pre-fills from its own choice instead. */
  let changing = $state(false)
  let busy = $state(false)
  let error = $state<string | null>(null)
  /** One message per independently failing list read: a later failure
   * never hides an earlier one (#243). */
  let pickerError = $state<string | null>(null)
  let preferenceError = $state<string | null>(null)
  let hiddenRememberedCustomer = $state(false)
  let hiddenRememberedName = $state('')
  let preferenceNotices = $state<string[]>([])
  let customerPickedExplicitly = $state(false)
  /** Whether the Customer step lists Customers hidden from the booking
   * picker (#254): a local, never persisted escape hatch. */
  let showHiddenCustomers = $state(false)
  /** A reveal's list read is in flight: the checkbox waits for it. */
  let hiddenLoading = $state(false)
  let showHiddenError = $state<string | null>(null)
  /** Bumped on every reveal toggle: a list read started before it answers
   * into a state it no longer describes (#254). */
  let revealEpoch = 0
  /** The remembered choice currently seeding the dialog, before the lists
   * can validate it, and whether the user has changed the choice since:
   * later answers never undo an explicit pick (#243). */
  let remembered = $state<Choice | null>(entryChoice)
  let userPicked = $state(false)
  /** The user set Billable themselves: a late answer must not undo it. */
  let billablePicked = $state(false)
  /** Which list reads failed: kept apart so one success never hides the
   * other's error and Retry (#243). */
  let listFailures = $state({ pickers: false, preferences: false })
  const listsFailed = $derived(listFailures.pickers || listFailures.preferences)
  // Elements for deliberate focus moves: a late answer must not steal
  // focus from a field the user is editing, nor drop it to the page (#243).
  let trackElement = $state<HTMLElement>()
  let descriptionInput = $state<HTMLTextAreaElement>()
  /** The stepper's one search field: `c` returns the keyboard to it. */
  let searchInput = $state<HTMLInputElement>()

  // The choice so far; `undefined` is not chosen yet.
  let customerId = $state<number | undefined>()
  let projectId = $state<number | null | undefined>()
  let subprojectId = $state<number | null | undefined>()
  let serviceId = $state<number | undefined>()
  let billable = $state(entryTarget?.entry.billable ?? true)
  let query = $state('')
  let stepAt = $state(0)

  // The span to book in the Display zone, and its text: both editable.
  // Read once: the dialog is remounted for each booking ({#key}). Only an
  // existing entry brings a text; a new booking starts empty (ADR 0024).
  const seed = untrack(() => {
    const { start, end } = target.kind === 'entry' ? target.entry : target.span
    return {
      startWall: wallAt(start, zone),
      endWall: wallAt(end, zone),
      text: entryTarget?.entry.text ?? '',
    }
  })
  const { startWall, endWall } = seed
  // An entry's seed end-to-start is its elapsed length, not its wall
  // labels: across a DST fold the labels shrink while the work does
  // not. The entered times, not this span, place the end (#126 review).
  /** The Day the times sit on (the stepper's Day field): moving it
   * shifts start and end together, which is how an entry is edited
   * onto another day (#126); seeded from the span or entry. */
  let day = $state(startWall.slice(0, 10))
  /** The day the End time sits on: seeded from the span or entry, moved
   * along with the Day, and written by a rolled-over End pick (#207).
   * Only a mapped span shows it: entries are single-day (ADR 0007), so theirs
   * just follows the Day. */
  let toDay = $state(endWall.slice(0, 10))
  // The day the End date is aligned to: the Day field can be cleared
  // midway, so a shift is computed from the last valid day, not the
  // possibly emptied field (#207).
  let alignedDay = startWall.slice(0, 10)
  let from = $state(startWall.slice(11, 16))
  let to = $state(endWall.slice(11, 16))
  let text = $state(seed.text)

  /** Moving the Day moves the End day with it, so a span keeps its
   * length across midnight (#207). A cleared End date is incomplete
   * input: no arithmetic on it until a valid date is back. */
  function setDay(next: string) {
    const shift = dayShift(alignedDay, next)
    if (shift && toDay && target.kind !== 'manual') toDay = addDays(toDay, shift)
    if (/^\d{4}-\d{2}-\d{2}$/.test(next)) alignedDay = next
    day = next
  }

  /** The wall times the two fields name; the end keeps the Event's
   * midnights, and an end before the start runs into the next day. */
  const times = $derived.by(() => {
    // A field being typed in (or cleared) names no time yet.
    const hhmm = /^\d\d:\d\d$/
    const iso = /^\d{4}-\d{2}-\d{2}$/
    if (
      !hhmm.test(from) ||
      !hhmm.test(to) ||
      !iso.test(day) ||
      (target.kind !== 'manual' && !iso.test(toDay))
    )
      return null
    const start: WallTime = `${day}T${from}`
    // An End of 00:00 before the Start still means the coming midnight.
    // Manual booking: the end stays on the start day (00:00 alone
    // means the coming midnight), so an entered End before Start is
    // refused below, never a near-24h span (#126 review). Event and
    // entry targets sit on their own End day (#207).
    const endDay =
      target.kind === 'manual'
        ? to < from
          ? splitWall(shiftWall(`${day}T00:00`, 1440)).day
          : day
        : toDay
    let end: WallTime = `${endDay}T${to}`
    // A mapped span's end at or before its start rolls to the next day, as
    // before; a manual Time entry is single-day and simply does not
    // book (`length` stays ≤ 0, so `bookable` refuses it) (#126).
    if (mapped && wallMinutes(start, end) <= 0) end = shiftWall(end, 1440)
    // A manual span whose entered End precedes Start does not book —
    // including an unchanged overnight seed like 23:30–00:30 — rather
    // than rolling into a near-24h span (#126 review).
    if (target.kind === 'manual' && to < from && to !== '00:00') return null
    // Unchanged manual times keep the span's own instants: rebuilding
    // them from wall labels would move a repeated-hour span (#126 review).
    if (
      manualSpan &&
      day === startWall.slice(0, 10) &&
      from === startWall.slice(11, 16) &&
      to === endWall.slice(11, 16)
    ) {
      return { start: manualSpan.start, end: manualSpan.end }
    }
    // Each unchanged endpoint keeps the entry's own instant: rebuilding
    // it from wall labels would move a repeated-hour entry, even when
    // only the other endpoint was edited (#126 review).
    const keepStart =
      entryTarget && day === startWall.slice(0, 10) && from === startWall.slice(11, 16)
    // End untouched means its Day and clock field still show the seeded
    // values: across a DST fold the end label can precede the start
    // label, which the endDay rule above would misread as tomorrow —
    // the original instant is the only sane value then.
    const keepEnd = entryTarget && to === endWall.slice(11, 16) && toDay === endWall.slice(0, 10)
    return {
      start: keepStart ? entryTarget!.entry.start : zonedInstant(start, zone),
      end: keepEnd ? entryTarget!.entry.end : zonedInstant(end, zone),
    }
  })
  /** Whether saving deletes the Time entries the span fully covers (#616):
   * a visible choice, defaulting to deleting, kept while stepping back and
   * forth in the dialog. */
  let deleteCovered = $state(true)
  /** The covered list frozen while its booking (and any covered deletions)
   * runs, so hiding entries in the lane cannot unmount the choice — or the
   * focus on it — mid-flight. */
  let coveredAtBook = $state<TimeEntryView[] | null>(null)
  /** The covered choice's checkbox, to give focus back after `busy` disabled
   * it (the show-hidden box's pattern). */
  let coveredCheckbox = $state<HTMLInputElement>()
  /** The entries this span eats up (#616), offered for deletion: fully
   * covered, strictly smaller, never this dialog's own entry, and never one
   * the lane's read-only rule (or a deletion already in flight) refuses. */
  const covered = $derived.by(() => {
    if (!times) return []
    return coveredEntries(entries, times.start, times.end, entryTarget?.entry.id).filter(
      (one) => !deletingIds?.has(one.id) && !entryReadOnlyReason(one, readOnlyContext),
    )
  })
  const shownCovered = $derived(coveredAtBook ?? covered)
  const length = $derived(times ? Date.parse(times.end) - Date.parse(times.start) : 0)
  // Editing one entry never warns about itself (#126).
  const overlap = $derived(
    times
      ? overlapText(
          // Only an update replaces the source entry; a pending copy
          // overlaps it for real and must say so (#126 review).
          entryTarget?.apply === 'update'
            ? entries.filter((one) => one.id !== entryTarget.entry.id)
            : entries,
          times.start,
          times.end,
        )
      : null,
  )
  /** Only a time the user changes must land on the quarter-hour grid: the
   * seeded span or entry time may be off-grid and is kept as it is (#207). */
  const timesOnGrid = $derived(
    keptOrOnQuarterHour(from, startWall.slice(11, 16)) &&
      keptOrOnQuarterHour(to, endWall.slice(11, 16)),
  )
  /** Clockodo may have booked it already (`bookingUncertain`): booking
   * again here could book it twice, so only the lane can tell. */
  let uncertain = $state(false)
  /** Why Time tracking refuses the span, or null. Checked live, so moving
   * the span clears it or brings it up. */
  const refusal = $derived.by(() => {
    // An entry that may not change where it is says so itself (`reason`);
    // any other span, moved or copied, is checked where it lands.
    if (!(entryTarget?.apply === 'update' && entryTarget.reason)) {
      if (tracker?.needsLogin) return 'Clockodo needs login: reconnect before booking.'
      const lock = tracker?.editLock
      if (lock && day && day < lock) return `Entries before ${lock} are locked by the edit lock.`
    }
    if (!times) return null
    // Work never lands on a non-working Absence (#128), the same rule as
    // dragging there. An entry edited in place may stay on the one it is
    // already on; a copy is new work.
    const landsOn = blockingAbsence(absences, times.start, times.end, zone)
    const alreadyOn =
      entryTarget?.apply === 'update'
        ? blockingAbsence(absences, entryTarget.entry.start, entryTarget.entry.end, zone)
        : null
    return landsOn && landsOn.id !== alreadyOn?.id
      ? `Cannot book work on ${absenceSpanText(landsOn)}: ${absenceTypeLabel(landsOn.absenceType)}`
      : null
  })
  /** Whether the span was ever refused: the confirm view then shows its
   * fields, and keeps them while the user moves it somewhere allowed. */
  let wasRefused = $state(false)
  $effect(() => {
    if (refusal) wasRefused = true
  })
  const bookable = $derived(!busy && !uncertain && !refusal && length > 0 && timesOnGrid)

  /** A picked time must leave a span that can book (#207): any other end
   * at or before the start moves to the quarter hour after it — a
   * mapped span's end strictly before its start rolls onto the next day, shown
   * on its End date. An untouched seed is never rewritten, only a pick. */
  function pickedTime(which: 'start' | 'end', next: string) {
    if (which === 'start') from = next
    else to = next
    if (target.kind === 'manual') {
      // The manual rule refuses an end before the start on the same day;
      // midnight alone still means the coming one.
      if (to > from || to === '00:00') return
    } else if (entryTarget) {
      // An entry is single-day: its End day follows the Day, with the
      // next day kept only for the midnight endpoint (ADR 0007). This
      // also drops a next day an earlier clamp carried past midnight
      // once the clocks leave it again (#207).
      toDay = to === '00:00' ? addDays(day, 1) : day
      // The span that would save, with each unchanged endpoint keeping
      // the entry's own instant: across a fall-back the labels can
      // invert while the instants stay ordered (#207).
      const start =
        from === startWall.slice(11, 16) && day === startWall.slice(0, 10)
          ? entryTarget.entry.start
          : zonedInstant(`${day}T${from}`, zone)
      const end =
        to === endWall.slice(11, 16) && toDay === endWall.slice(0, 10)
          ? entryTarget.entry.end
          : zonedInstant(`${toDay}T${to}`, zone)
      if (Date.parse(end) - Date.parse(start) > 0) return
    } else if (mapped) {
      const span = wallMinutes(`${day}T${from}`, `${toDay}T${to}`)
      if (span > 0) return
      // An end strictly before the start rolls into the next day, shown
      // on its End date.
      if (which === 'end' && span < 0) {
        toDay = addDays(day, 1)
        return
      }
    }
    const clamped = quarterHourAfter(from)
    // A clamp past midnight carries the End date with it; a manual span
    // has none, midnight alone still means the coming one (#207).
    if (clamped <= from && target.kind !== 'manual') toDay = addDays(day, 1)
    to = clamped
  }

  /** Accepts a fresh picker answer: the lists shown, and the read's own
   * failure and Retry cleared (#254). */
  function acceptPickers(fresh: Pickers) {
    pickers = fresh
    listFailures = { ...listFailures, pickers: false }
    pickerError = null
  }

  /** Reads (or reuses) the picker lists and preferences; a Retry after a
   * failure calls it again. */
  function readLists() {
    if (pickers) {
      reconcile()
    } else {
      void choices
        .readPickers(pickerKind)
        .then((fresh) => {
          if (!fresh) return
          acceptPickers(fresh)
          reconcile()
        })
        .catch((err) => {
          listFailures = { ...listFailures, pickers: true }
          pickerError = apiError(err).message
        })
    }
    if (choices.cachedPreferences() === null) {
      void choices
        .readPreferences()
        .then((fresh) => {
          if (!fresh) return
          // Only a changed hidden flag can affect the shown seed; an
          // unchanged answer leaves the open dialog untouched (#243).
          const hidden = (prefs: CustomerBookingPreference[]) =>
            remembered
              ? prefs.find(
                  (one) => one.customerId === remembered!.customerId && one.hiddenFromPicker,
                )?.customer
              : undefined
          const before = hidden(preferences)
          preferences = fresh
          listFailures = { ...listFailures, preferences: false }
          preferenceError = null
          // A Customer picked before these arrived missed its saved
          // defaults: replay them, never over a level already chosen.
          replayCustomerDefaults()
          // Without the lists, seedFrom would clear the optimistic ids;
          // only the hidden-Customer notice can be updated yet (#243).
          if (!remembered || userPicked) return
          if (!pickers) showHidden(remembered)
          else if (before !== hidden(fresh)) seedFrom(remembered)
        })
        .catch((err) => {
          listFailures = { ...listFailures, preferences: true }
          preferenceError = `Customer booking preferences could not be loaded: ${apiError(err).message}`
        })
    }
  }

  /** Re-asks Clockodo after a failed list read: never a loop, only on the
   * user's explicit Retry (or the next open). */
  function retryLists() {
    error = null
    pickerError = null
    preferenceError = null
    listFailures = { pickers: false, preferences: false }
    readLists()
  }

  /** Starts the independent answers (#243): each settles what it can, and a
   * slow or failed one never hides content another provides. */
  function readChoices() {
    if (entryChoice) offerSeed(entryChoice)
    readLists()
    if (category) {
      void commands
        .getTrackingSuggestion(category)
        .then((suggested) => {
          suggestion = suggested
          if (suggested) offerSeed(suggested.choice)
        })
        .catch((err) => {
          error = apiError(err).message
        })
    } else if (!entryTarget) {
      void commands
        .getLastUsedChoice()
        .then((choice) => {
          lastUsed = choice
          if (choice) offerSeed(choice)
        })
        .catch((err) => {
          error = apiError(err).message
        })
    }
  }
  // Clockodo refuses every read until the login is back.
  if (untrack(() => !tracker?.needsLogin)) readChoices()

  /** Where the stepper stands relative to what is still unchosen: the index
   * of the first step without a value, or past the last step (confirm). */
  function firstMissingStep(): number {
    if (!pickers) return 0
    const missing = {
      customer: customerId === undefined,
      project: projectId === undefined,
      subproject: subprojectId === undefined,
      service: serviceId === undefined,
    }
    const seq = stepsFor(pickers, projectId ?? null)
    const at = seq.findIndex((each) => missing[each])
    return at < 0 ? seq.length : at
  }

  /** The singleton collapse (#127): with exactly one available service, the
   * service step is skipped by selecting it — but only once every earlier
   * step is chosen, and never on a backward arrival (jump/Backspace never
   * call this), so stepping back shows it selected instead of bouncing. */
  function preselectSingleton() {
    if (!pickers || customerId === undefined) return
    const seq = stepsFor(pickers, projectId ?? null)
    if (firstMissingStep() !== seq.indexOf('service')) return
    const only = singletonService(pickers, customerId, projectId ?? null, subprojectId ?? null)
    if (only) {
      serviceId = only.id
      if (!billablePicked) billable = defaultBillable()
    }
  }

  /** The saved preference hiding a Customer from the booking picker. */
  function hiddenPreferenceOf(choice: Choice) {
    if (entryTarget?.apply === 'update') return undefined
    return preferences.find(
      (preference) => preference.customerId === choice.customerId && preference.hiddenFromPicker,
    )
  }

  /** Says why a remembered Customer is not offered, when it is hidden. */
  function showHidden(choice: Choice) {
    const hidden = hiddenPreferenceOf(choice)
    hiddenRememberedCustomer = !!hidden
    hiddenRememberedName = hidden?.customer ?? ''
  }

  /** Shows a remembered choice before the lists can validate it: the ids are
   * known, the names may still be missing (#243). */
  function seedOptimistic(choice: Choice) {
    showHidden(choice)
    customerId = choice.customerId
    projectId = choice.projectId
    subprojectId = choice.subprojectId
    serviceId = choice.serviceId
    if (!billablePicked) billable = choice.billable
    changing = false
    stepAt = 0
  }

  /** Offers a remembered choice unless the user already changed one: the
   * seeding order decides which answer wins, never a late one (#243). */
  function offerSeed(choice: Choice) {
    if (userPicked) return
    remembered = choice
    if (pickers) seedFrom(choice)
    else seedOptimistic(choice)
  }

  /** Keeps what the user chose while fresh lists arrive: only the options
   * update, and a level Clockodo no longer offers sends the stepper back to
   * it rather than booking a vanished id (#243). */
  function keepPicked(lists: Pickers) {
    const seq = stepsFor(lists, projectId ?? null)
    const fallBack = (to: Step, clear: () => void) => {
      clear()
      changing = true
      stepAt = Math.max(0, seq.indexOf(to))
    }
    if (customerId === undefined || !lists.customers.some((one) => one.id === customerId)) {
      fallBack('customer', () => {
        customerId = undefined
        projectId = subprojectId = serviceId = undefined
      })
      return
    }
    if (
      projectId !== undefined &&
      projectId !== null &&
      !lists.projects.some((one) => one.id === projectId && one.customerId === customerId)
    ) {
      fallBack('project', () => {
        projectId = subprojectId = serviceId = undefined
      })
      return
    }
    if (
      subprojectId !== undefined &&
      subprojectId !== null &&
      !lists.subprojects.some((one) => one.id === subprojectId && one.projectId === projectId)
    ) {
      fallBack(seq.includes('subproject') ? 'subproject' : 'service', () => {
        subprojectId = serviceId = undefined
      })
      return
    }
    if (
      serviceId !== undefined &&
      !allowedServices(lists, customerId, projectId ?? null, subprojectId ?? null).some(
        (one) => one.id === serviceId,
      )
    ) {
      fallBack('service', () => {
        serviceId = undefined
      })
    }
  }

  /** A Customer picked before the preferences arrived missed its saved
   * defaults: replay them once both answers are in, never over a level the
   * user already chose (#243). */
  function replayCustomerDefaults() {
    if (!pickers || !customerPickedExplicitly || customerId === undefined) return
    const beforeProject = projectId
    const beforeService = serviceId
    if (projectId === undefined) applyCustomerProjectDefault(customerId)
    if (serviceId === undefined) applyCustomerServiceDefault()
    if (projectId !== beforeProject || serviceId !== beforeService) advanceAfterChoice()
  }

  /** Fresh lists arrived: revalidate the remembered seed, or keep an
   * explicit pick and only update what it can offer (#243). */
  function reconcile() {
    if (!pickers) return
    if (userPicked) {
      keepPicked(pickers)
      replayCustomerDefaults()
    } else if (remembered) seedFrom(remembered)
    // A late answer may have removed the control that had focus (a time
    // field, an option): keep focus in the dialog instead of on the page.
    void tick().then(() => {
      if (document.activeElement === document.body) trackElement?.focus()
    })
  }

  /** Fill from a remembered choice as far as Clockodo still offers it: a
   * deselected service drops out (and the one remaining service, if any, is
   * preselected instead), then the dialog opens at the first missing step —
   * or, when nothing is missing, as the one-line confirm. */
  function seedFrom(remembered: Choice) {
    customerPickedExplicitly = false
    const usable = pickers ? usableChoice(pickers, remembered) : {}
    showHidden(remembered)
    customerId = usable.customerId
    projectId = usable.projectId
    subprojectId = usable.subprojectId
    serviceId = usable.serviceId
    if (!billablePicked) billable = remembered.billable
    const serviceBefore = serviceId
    preselectSingleton()
    // A singleton replacing a deselected remembered service keeps the
    // remembered billable; only a fresh pick re-defaults it.
    if (!billablePicked && serviceBefore === undefined && serviceId !== undefined)
      billable = remembered.billable
    const seq = pickers ? stepsFor(pickers, projectId ?? null) : []
    const at = firstMissingStep()
    if (at >= seq.length) {
      changing = false
    } else {
      changing = true
      stepAt = at
    }
  }

  const steps = $derived(pickers ? stepsFor(pickers, projectId ?? null) : [])
  const step = $derived<Step | 'confirm'>(steps[stepAt] ?? 'confirm')
  /** Customers a saved preference hides from the booking picker. */
  const hiddenIds = $derived(
    new Set(preferences.filter((one) => one.hiddenFromPicker).map((one) => one.customerId)),
  )
  /** The reveal option belongs to a new booking's Customer step, only when
   * there is something hidden to reveal; an editor already shows its own
   * entry's Customer (#254). */
  const canShowHidden = $derived(
    entryTarget?.apply !== 'update' && step === 'customer' && hiddenIds.size > 0,
  )
  /** Which picker list the dialog is showing: the full one while hidden
   * Customers are revealed (#254). */
  const listKind = $derived(showHiddenCustomers ? 'full' : pickerKind)
  const complete = $derived(customerId !== undefined && serviceId !== undefined)
  const choice = $derived<Choice | null>(
    complete
      ? {
          customerId: customerId!,
          projectId: projectId ?? null,
          subprojectId: subprojectId ?? null,
          serviceId: serviceId!,
          billable,
        }
      : null,
  )
  const changed = $derived(
    !!suggestion && !!choice && JSON.stringify(choice) !== JSON.stringify({ ...suggestion.choice }),
  )
  const confirmOnly = $derived(
    !userPicked && !!(suggestion ?? lastUsed ?? entryChoice) && !changing,
  )
  /** Where a suggestion came from: the Event's Leading Category. */
  const mappingNote = `Mapping from Category ${category}`
  /** The confirm line's note under the choice: why this service, if the
   * suggestion or last-used choice named a different one. */
  const confirmNote = $derived.by(() => {
    if (suggestion) {
      return serviceId !== suggestion.choice.serviceId ? 'Only available service' : mappingNote
    }
    if (lastUsed && serviceId !== lastUsed.serviceId) return 'Only available service'
    return null
  })

  /** The options of the current step, by name, filtered by the query. */
  const options = $derived.by(() => {
    if (!pickers) return []
    const all: { id: number | null; name: string; hidden?: boolean }[] =
      step === 'customer'
        ? pickers.customers
            .filter(
              (customer) =>
                showHiddenCustomers ||
                !hiddenIds.has(customer.id) ||
                (entryTarget?.apply === 'update' && entryTarget.entry.customerId === customer.id),
            )
            .map((customer) => ({
              id: customer.id,
              name: customer.name,
              // Only a revealed Customer is marked: an editor's own entry
              // Customer is shown because it is the entry's, not hidden (#254).
              hidden: showHiddenCustomers && hiddenIds.has(customer.id),
            }))
        : step === 'project'
          ? [
              ...pickers.projects.filter((one) => one.customerId === customerId),
              { id: null, name: 'No project' },
            ]
          : step === 'subproject'
            ? pickers.subprojects.filter((one) => one.projectId === projectId)
            : step === 'service'
              ? allowedServices(pickers, customerId!, projectId ?? null, subprojectId ?? null)
              : []
    const q = query.trim().toLowerCase()
    return q ? all.filter((one) => one.name.toLowerCase().includes(q)) : all
  })

  const nameOf = (
    list: { id: number; name: string }[] | undefined,
    id: number | null | undefined,
  ) => list?.find((one) => one.id === id)?.name
  const names = $derived.by(() => {
    const entry = entryTarget?.entry
    return {
      customer:
        nameOf(pickers?.customers, customerId) ??
        (suggestion && customerId === suggestion.choice.customerId
          ? suggestion.customer
          : undefined) ??
        (entry && customerId === entry.customerId ? entry.customer : undefined),
      project:
        projectId === null
          ? null
          : (nameOf(pickers?.projects, projectId) ??
            (suggestion && projectId === suggestion.choice.projectId
              ? suggestion.project
              : undefined) ??
            (entry && projectId === entry.projectId ? (entry.project ?? undefined) : undefined)),
      subproject:
        subprojectId == null
          ? null
          : (nameOf(pickers?.subprojects, subprojectId) ??
            (suggestion && subprojectId === suggestion.choice.subprojectId
              ? suggestion.subproject
              : undefined)),
      service:
        nameOf(pickers?.services, serviceId) ??
        (suggestion && serviceId === suggestion.choice.serviceId
          ? suggestion.service
          : undefined) ??
        (entry && serviceId === entry.serviceId ? entry.service : undefined),
    }
  })

  /** The service step with nothing available under the winning assignment:
   * booking is blocked for this combination, said plainly. */
  const noService = $derived(
    step === 'service' &&
      !!pickers &&
      customerId !== undefined &&
      allowedServices(pickers, customerId, projectId ?? null, subprojectId ?? null).length === 0,
  )

  /** The billable default of the most specific level picked. */
  function defaultBillable() {
    if (!pickers) return true
    const level =
      pickers.subprojects.find((one) => one.id === subprojectId) ??
      pickers.projects.find((one) => one.id === projectId) ??
      pickers.customers.find((one) => one.id === customerId)
    return level?.billableDefault ?? true
  }

  function pick(id: number | null) {
    query = ''
    userPicked = true
    const from = step
    if (step === 'customer') {
      customerId = id!
      projectId = subprojectId = serviceId = undefined
      customerPickedExplicitly = true
      hiddenRememberedCustomer = false
      hiddenRememberedName = ''
      preferenceNotices = []
      applyCustomerProjectDefault(id!)
    } else if (step === 'project') {
      projectId = id
      subprojectId = serviceId = undefined
    } else if (step === 'subproject') {
      subprojectId = id
      serviceId = undefined
    } else if (step === 'service') {
      serviceId = id!
      billable = defaultBillable()
      stepAt = firstMissingStep()
      focusConfirmField()
      return
    }
    if (from !== 'service') advanceAfterChoice()
    focusConfirmField()
  }

  function applyCustomerProjectDefault(id: number) {
    if (entryTarget?.apply === 'update') return
    const preference = preferences.find((one) => one.customerId === id)
    if (!preference?.projectDefaultSet) return
    if (preference.projectId === null) {
      projectId = null
      return
    }
    const project = pickers?.projects.find(
      (one) => one.id === preference.projectId && one.customerId === id,
    )
    if (project) {
      projectId = project.id
    } else {
      notePreference(
        `Saved Project ${preference.project ?? 'unknown'} is unavailable; choose a Project.`,
      )
    }
  }

  function notePreference(message: string) {
    if (!preferenceNotices.includes(message)) preferenceNotices = [...preferenceNotices, message]
  }

  function applyCustomerServiceDefault() {
    if (
      entryTarget?.apply === 'update' ||
      !pickers ||
      customerId === undefined ||
      !customerPickedExplicitly ||
      projectId === undefined
    ) {
      return
    }
    if (
      projectId !== null &&
      pickers.subprojects.some((one) => one.projectId === projectId) &&
      subprojectId === undefined
    ) {
      return
    }
    const preference = preferences.find((one) => one.customerId === customerId)
    if (preference?.serviceId === null || preference?.serviceId === undefined) return
    const service = allowedServices(pickers, customerId, projectId, subprojectId ?? null).find(
      (one) => one.id === preference.serviceId,
    )
    if (service) {
      serviceId = service.id
      billable = defaultBillable()
    } else {
      notePreference(
        `Saved Service ${preference.service ?? 'unknown'} is unavailable for this Customer, Project and Subproject.`,
      )
    }
  }

  function advanceAfterChoice() {
    if (!pickers || customerId === undefined) return
    let next = firstMissingStep()
    if (stepsFor(pickers, projectId ?? null)[next] === 'service') {
      applyCustomerServiceDefault()
      if (serviceId === undefined) preselectSingleton()
      next = firstMissingStep()
    }
    stepAt = next
  }

  function jump(to: number) {
    query = ''
    // Navigation is intent too: a later answer keeps this step.
    userPicked = true
    stepAt = to
  }

  function change() {
    // The stepper needs the lists; the Change button says so too.
    if (!pickers) return
    changing = true
    userPicked = true
    error = null
    // The search belonged to the step being left: keeping it would filter
    // the Customer list by a Project name (#512 CodeRabbit).
    query = ''
    stepAt = 0
  }

  /** Deletes the entry being edited. */
  async function remove() {
    if (!entryTarget || busy) return
    // Defense in depth (#126 review): a read-only entry never saves
    // or deletes, by keyboard paths the hidden buttons would miss.
    if (entryTarget.reason && entryTarget.apply === 'update') return
    const entryId = entryTarget.entry.id
    busy = true
    error = null
    // It disappears at once; a failure brings it back through the lane's
    // resync (#221).
    ondeleting?.(entryId)
    try {
      await commands.deleteTimeEntry(entryId, zone)
      ondeleted?.(entryId)
    } catch (err) {
      error = apiError(err).message
      busy = false
      onfailed?.({ kind: 'deletion', entryId })
    }
  }

  async function book() {
    // Never book a choice the fresh lists have not validated yet (#243).
    if (!pickers || !choice || !times || !bookable) return
    if (entryTarget?.reason && entryTarget.apply === 'update') return
    const coveredHadFocus = document.activeElement === coveredCheckbox
    busy = true
    error = null
    // The covered set this save applies to, taken before the write: only a
    // covering write that lands may delete any of it (#616).
    const toDelete = deleteCovered ? covered : []
    coveredAtBook = covered
    // A new Time entry is drawn as a temporary one while Clockodo books it;
    // an edit replaces the entry it already has (#221).
    const pendingKey =
      entryTarget?.apply === 'update'
        ? null
        : (onpending?.({
            start: times.start,
            end: times.end,
            customer: names.customer ?? '',
            project: names.project ?? null,
            service: names.service ?? '',
            text: text.trim() || null,
            billable,
            customerId: choice.customerId,
            projectId: choice.projectId,
            subprojectId: choice.subprojectId,
            serviceId: choice.serviceId,
          }) ?? null)
    let result: Booked
    try {
      if (entryTarget?.apply === 'update') {
        result = await commands.updateTimeEntry({
          entryId: entryTarget.entry.id,
          expected: timeEntrySnapshot(entryTarget.prior),
          choice,
          start: times.start,
          end: times.end,
          text: text.trim(),
          zone,
        })
      } else {
        result = await commands.bookTracking({
          category,
          choice,
          start: times.start,
          end: times.end,
          text: text.trim(),
          zone,
        })
      }
      // The covering write landed: only now may the covered entries go, one
      // at a time, each hidden at once and settled by Clockodo's answer
      // (#616). A failed or uncertain write never reaches here, so it
      // deletes nothing. A failed deletion stops the sequence, keeps the
      // booking, and is reported after it — earlier deletions remain.
      let deletedCovered = 0
      let failure: { entryId: number; message: string; remaining: number } | null = null
      for (const coveredEntry of toDelete) {
        ondeleting?.(coveredEntry.id)
        try {
          await commands.deleteTimeEntry(coveredEntry.id, zone)
          oncovereddeleted?.(coveredEntry.id)
          deletedCovered++
        } catch (err) {
          failure = {
            entryId: coveredEntry.id,
            message: apiError(err).message,
            remaining: toDelete.length - deletedCovered,
          }
          break
        }
      }
      // One outcome, one toast (#616): the lane toasts the booking with its
      // deleted count, or this one error when a deletion stopped the run.
      const outcome: CoveredOutcome = { deleted: deletedCovered }
      if (failure) {
        const deletedText = deletedCovered
          ? ` ${deletedCovered} covered ${coveredEntryWord(deletedCovered)} ${deletedCovered === 1 ? 'was' : 'were'} already deleted.`
          : ''
        const remains = `${failure.remaining} covered ${coveredEntryWord(failure.remaining)} ${failure.remaining === 1 ? 'was' : 'were'} not deleted.`
        outcome.failure = {
          entryId: failure.entryId,
          message: `Booking saved, but a covered Time entry could not be deleted: ${failure.message.replace(/\.$/, '')}.${deletedText} ${remains}`,
        }
      }
      if (entryTarget?.apply === 'update') onedited?.(result, outcome)
      else onbooked(result, pendingKey, outcome)
    } catch (err) {
      const failed = apiError(err)
      error = failed.message
      if (failed.kind === 'bookingUncertain') uncertain = true
      // Never keep claiming a write that failed: the lane reconciles from
      // Clockodo, which may still have landed it (#221).
      onfailed?.(pendingKey === null ? null : { kind: 'booking', key: pendingKey })
      // A mapping Clockodo no longer offers: drop the cached copy, refetch
      // the pickers and refill from what remains (#127), opening at the
      // first step still missing.
      if (failed.kind === 'staleMapping') {
        const wanted = choice
        // A reveal toggle while this recovery waits makes its answer
        // obsolete: it must not put back what the toggle just cleared (#254).
        const epoch = revealEpoch
        choices.invalidate()
        try {
          const fresh = await choices.readPickers(listKind)
          if (epoch !== revealEpoch) return
          if (fresh) acceptPickers(fresh)
        } catch {
          // Keep the lists already shown; the stepper re-asks from the top.
        }
        try {
          const saved = await choices.readPreferences()
          if (epoch !== revealEpoch) return
          if (saved) {
            preferences = saved
            listFailures = { ...listFailures, preferences: false }
            preferenceError = null
          }
        } catch {
          // Preferences are optional here.
        }
        if (epoch !== revealEpoch) return
        if (wanted && pickers) {
          seedFrom(wanted)
        } else {
          changing = true
          stepAt = 0
        }
      }
    } finally {
      busy = false
      coveredAtBook = null
      // Disabling the focused covered box dropped focus to the page: give it
      // back once the save settles, unless the user moved focus deliberately
      // or the dialog closed (the show-hidden box's pattern).
      if (coveredHadFocus)
        void tick().then(() => {
          if (document.activeElement === document.body && coveredCheckbox?.isConnected)
            coveredCheckbox.focus()
        })
    }
  }

  /** Reveals or hides the Customers a saved preference keeps out of the
   * booking picker (#254). The list read decides: on failure the shown list
   * and the checkbox stay as they were. */
  async function checkShowHiddenCustomers(input: HTMLInputElement) {
    const next = input.checked
    if (hiddenLoading) {
      input.checked = showHiddenCustomers
      return
    }
    const previous = showHiddenCustomers
    const hadFocus = document.activeElement === input
    revealEpoch += 1
    hiddenLoading = true
    showHiddenError = null
    // Show the user's ask at once: the box stays as they set it while the
    // list loads, and only a failed read puts it back.
    showHiddenCustomers = next
    try {
      const fresh = await choices.readPickers(next ? 'full' : pickerKind)
      if (!fresh) {
        showHiddenCustomers = previous
        return
      }
      acceptPickers(fresh)
      if (
        !next &&
        customerId !== undefined &&
        !fresh.customers.some((one) => one.id === customerId)
      ) {
        // A Customer the list no longer shows is never kept: back to its
        // step with everything below it cleared (#254).
        customerId = projectId = subprojectId = serviceId = undefined
        changing = true
        stepAt = 0
      } else if (userPicked) {
        keepPicked(fresh)
      }
    } catch (err) {
      showHiddenError = apiError(err).message
      showHiddenCustomers = previous
    } finally {
      hiddenLoading = false
      // A failed read leaves the list as it was: the box must say so too.
      input.checked = showHiddenCustomers
      // Disabling the focused box dropped focus to the page: give it back
      // once the read settles, unless the user moved focus deliberately.
      if (hadFocus)
        void tick().then(() => {
          if (document.activeElement === document.body) input.focus()
        })
    }
  }

  function onkeydown(event: KeyboardEvent) {
    if (event.key === 'Escape') {
      event.preventDefault()
      onclose()
      return
    }
    if (event.altKey && event.key.toLowerCase() === 'b') {
      event.preventDefault()
      billable = !billable
      billablePicked = true
      return
    }
    const target = event.target as HTMLElement
    // A textarea is a field being typed in: Enter starts a new line there,
    // and Backspace edits the text.
    const typing =
      target.tagName === 'INPUT' || target.tagName === 'TEXTAREA' || target.tagName === 'SELECT'
    // Enter on a focused button is that button's click (Delete, Close,
    // Change…), never a silent Book/Save underneath it (#126 review).
    if (event.key === 'Enter' && target.tagName === 'BUTTON') return
    // The popover's own key (#519): `c` changes the Customer. Never while
    // typing in a field, with a modifier held, before the lists are there,
    // or on a read-only entry. Lowercased, so Caps Lock does not eat it.
    if (
      event.key.toLowerCase() === 'c' &&
      !typing &&
      !event.ctrlKey &&
      !event.metaKey &&
      !event.altKey &&
      pickers &&
      !(entryTarget?.reason && entryTarget.apply === 'update')
    ) {
      event.preventDefault()
      change()
      // The search field may already be mounted from another step: its
      // focus attachment does not run again, so focus it here (#512 review).
      void tick().then(() => searchInput?.focus())
      return
    }
    if (confirmOnly) {
      if (event.key === 'Enter' && target.tagName !== 'TEXTAREA') {
        event.preventDefault()
        void book()
      }
      return
    }
    if (step === 'confirm') {
      if (event.key === 'Enter' && target.tagName !== 'BUTTON' && target.tagName !== 'TEXTAREA') {
        event.preventDefault()
        void book()
      } else if (event.key === 'Backspace' && !typing && stepAt > 0) {
        // Backward arrival at the service step shows the preselected
        // singleton selected instead of bouncing forward again (#127).
        event.preventDefault()
        jump(stepAt - 1)
      }
      return
    }
    if (event.key === 'Enter' && options.length) {
      event.preventDefault()
      pick(options[0].id)
    } else if (event.key === 'Backspace' && !query && stepAt > 0) {
      event.preventDefault()
      jump(stepAt - 1)
    }
  }

  const focus = (element: HTMLElement) => {
    element.focus()
  }
  /** Focuses a field only when focus is idle or outside the dialog: a late
   * answer must not steal it from a control the user is in (#243). */
  const focusIfIdle = (element: HTMLElement) => {
    const active = document.activeElement
    if (
      active &&
      active !== document.body &&
      active !== trackElement &&
      active.isConnected &&
      trackElement?.contains(active)
    )
      return
    element.focus()
  }
  /** Moves focus to the confirm field after a user-driven pick reaches it. */
  function focusConfirmField() {
    void tick().then(() => {
      if (confirmOnly || step === 'confirm') descriptionInput?.focus()
    })
  }
  /** Focuses the dialog itself only when no field inside claimed focus:
   * attachments run child-first, so the description or search field has
   * already focused by the time this runs (#243). */
  const focusIfEmpty = (element: HTMLElement) =>
    queueMicrotask(() => {
      if (!element.contains(document.activeElement)) element.focus()
    })
  const clock = (instant: string) => wallAt(instant, zone).slice(11, 16)
</script>

{#snippet deleteEntryButton()}
  {#if entryTarget?.apply === 'update'}
    <button type="button" class="delete" onclick={remove}>Delete</button>
  {/if}
{/snippet}

<!-- A failed list read is terminal until the user asks again: an explicit
     Retry, or the next open, never a loop (#243). -->
{#snippet retryButton()}
  {#if listsFailed}
    <button type="button" onclick={() => onclose()}>Close</button>
    <button type="button" onclick={retryLists}>Retry</button>
  {/if}
{/snippet}

{#snippet descriptionField()}
  <!-- The label does not wrap the field: the spelling attachment puts the AI
       button beside it, and a button inside a label would join its name. -->
  <div class="description">
    <label for="track-description">Description</label>
    <textarea
      id="track-description"
      rows={3}
      bind:this={descriptionInput}
      bind:value={text}
      placeholder="What did you work on?"
      {@attach focusIfIdle}
      {@attach spellcheck}></textarea>
  </div>
{/snippet}

<!-- The entries this span eats up (#616), named by duration, time and
     Customer/Project/Service, under the one choice that deletes them after
     the booking lands. Default on, always visible, never silent. -->
{#snippet coveredField()}
  {#if shownCovered.length}
    <div class="covered">
      <label>
        <input
          type="checkbox"
          bind:this={coveredCheckbox}
          bind:checked={deleteCovered}
          disabled={busy}
        />
        Delete {shownCovered.length} covered Time {coveredEntryWord(shownCovered.length)}
      </label>
      <ul aria-label="Covered Time entries">
        {#each shownCovered as one (one.id)}
          <li>
            {duration(Date.parse(one.end) - Date.parse(one.start))} · {clock(one.start)}–{clock(
              one.end,
            )} · {entryLabel(one)}
          </li>
        {/each}
      </ul>
    </div>
  {/if}
{/snippet}

<!-- Everything tca already knows about the span, editable while Clockodo
     is still answering (#243): a slow or failed read never empties the
     dialog, only the choice-dependent action waits. -->
{#snippet whenFields()}
  <div class="when">
    <input
      type="date"
      aria-label="Day"
      value={day}
      oninput={(event) => setDay(event.currentTarget.value)}
    />
    <TimeField label="Start" bind:value={from} onpick={(v) => pickedTime('start', v)} />
    {#if mapped}
      <input type="date" aria-label="End date" bind:value={toDay} min={day} />
    {/if}
    <TimeField label="End" bind:value={to} onpick={(v) => pickedTime('end', v)} />
    <span class="muted length">{duration(length)}</span>
  </div>
  <label class="billable">
    <input type="checkbox" bind:checked={billable} onchange={() => (billablePicked = true)} />
    Billable <kbd>Alt B</kbd>
  </label>
{/snippet}

<Popover
  {anchor}
  label={mapped
    ? 'Track in Clockodo'
    : entryTarget
      ? entryTarget.apply === 'update'
        ? 'Edit a Time entry in Clockodo'
        : 'Copy a Time entry in Clockodo'
      : 'Book a Time entry in Clockodo'}
  width={380}
  {onclose}
>
  <!-- svelte-ignore a11y_no_static_element_interactions -->
  <div class="track" bind:this={trackElement} {onkeydown} tabindex="-1" {@attach focusIfEmpty}>
    {#if entryTarget?.reason && entryTarget.apply === 'update'}
      <p class="path">
        {entryTarget.entry.customer} › <b>{entryTarget.entry.project ?? 'No project'}</b> ›
        <b>{entryTarget.entry.service}</b>
      </p>
      <p class="muted">
        {wallAt(entryTarget.entry.start, zone).slice(0, 10)} · {clock(
          entryTarget.entry.start,
        )}–{clock(entryTarget.entry.end)}{#if entryTarget.entry.billable}
          <Billable />{/if}
        {entryTarget.entry.text ? ` · ${entryTarget.entry.text}` : ''}
      </p>
      <p class="warn" role="note">{entryTarget.reason}</p>
      <div class="actions">
        <button type="button" onclick={() => onclose()}>Close</button>
      </div>
    {:else if confirmOnly && (suggestion || lastUsed || entryChoice)}
      {#if names.customer && names.service}
        <p class="path">
          {names.customer} › <b>{names.project ?? 'No project'}</b>{#if names.subproject}
            › {names.subproject}{/if} › <b>{names.service}</b>
        </p>
        <p class="muted">
          {times ? `${clock(times.start)}–${clock(times.end)}` : ''} · {duration(
            length,
          )}{#if billable}
            <Billable />{/if}
        </p>
        {#if !pickers || listsFailed || wasRefused}
          {@render whenFields()}
        {/if}
      {:else}
        {#if !listsFailed && !refusal}<p class="muted" role="status">Asking Clockodo…</p>{/if}
        {@render whenFields()}
      {/if}
      <!-- An entry being edited opens on its text, editable at once (#519):
           the description's own focus attachment claims the opening focus. -->
      {@render descriptionField()}
      {#if !pickers && !listsFailed && names.customer && names.service}
        <p class="muted" role="status">Waiting for Clockodo’s choices before booking…</p>
      {/if}
      {#if confirmNote}<p class="muted">{confirmNote}</p>{/if}
      {#if entryTarget?.reason && entryTarget.apply === 'create'}<p class="warn" role="note">
          {entryTarget.reason} Copying it here will be refused.
        </p>{/if}
      {#if overlap}<p class="warn" role="note">{overlap}</p>{/if}
      {@render coveredField()}
      <div class="actions">
        {@render deleteEntryButton()}
        {@render retryButton()}
        {#if pickers}
          <button type="button" onclick={change}>Change…<kbd>c</kbd></button>
        {/if}
        {#if pickers}
          <button type="button" class="book" disabled={!bookable || !choice} onclick={book}>
            {entryTarget?.apply === 'update' ? 'Save' : 'Book'}<kbd>Enter</kbd>
          </button>
        {/if}
      </div>
    {:else if pickers}
      <div class="chips">
        {#each steps as each, i (each)}
          {const name = $derived(names[each])}
          <button
            type="button"
            class={['chip', { on: i === stepAt }]}
            disabled={i > stepAt}
            onclick={() => jump(i)}
          >
            {i < stepAt ? (name ?? (each === 'project' ? 'No project' : each)) : each}
          </button>
        {/each}
      </div>
      {#if hiddenRememberedCustomer && !showHiddenCustomers}
        <p class="warn" role="note">
          The remembered Customer {hiddenRememberedName} is hidden from the booking picker. Choose another
          Customer or unhide it in Time tracker settings.
        </p>
      {/if}
      {#each preferenceNotices as notice (notice)}
        <p class="warn" role="note">{notice}</p>
      {/each}
      {#if listsFailed}
        <div class="actions">{@render retryButton()}</div>
      {/if}
      {#if step !== 'confirm'}
        {#if canShowHidden}
          <label class="show-hidden">
            <input
              type="checkbox"
              checked={showHiddenCustomers}
              disabled={hiddenLoading}
              onchange={(event) => checkShowHiddenCustomers(event.currentTarget)}
            />
            Show hidden Customers
          </label>
        {/if}
        <input
          bind:value={query}
          bind:this={searchInput}
          placeholder="Search {step}…"
          aria-label="Search {step}"
          {@attach focus}
        />
        <ul>
          {#each options as option, i (option.id ?? 'none')}
            <li>
              <button type="button" class={{ first: i === 0 }} onclick={() => pick(option.id)}>
                {option.name}{#if option.hidden}<span> · hidden</span>{/if}
              </button>
            </li>
          {:else}
            {#if noService}
              <li class="muted">
                No service is available for this choice — assign one in Clockodo or pick another
                customer.
              </li>
            {:else}
              <li class="muted">Nothing matches</li>
            {/if}
          {/each}
        </ul>
      {:else}
        {@render descriptionField()}
        {@render whenFields()}
        {#if suggestion}
          <p class="muted">
            {changed ? 'Updates the stored mapping' : mappingNote}
          </p>
        {/if}
        {#if entryTarget?.reason && entryTarget.apply === 'create'}<p class="warn" role="note">
            {entryTarget.reason} Copying it here will be refused.
          </p>{/if}
        {#if overlap}<p class="warn" role="note">{overlap}</p>{/if}
        {@render coveredField()}
        <div class="actions">
          {@render deleteEntryButton()}
          <button type="button" class="book" disabled={!bookable} onclick={book}>
            {entryTarget?.apply === 'update' ? 'Save' : 'Book'}<kbd>Enter</kbd>
          </button>
        </div>
      {/if}
    {:else}
      {@render descriptionField()}
      {#if !listsFailed && !refusal}<p class="muted" role="status">Asking Clockodo…</p>{/if}
      {@render whenFields()}
      {#if overlap}<p class="warn" role="note">{overlap}</p>{/if}
      {@render coveredField()}
      <div class="actions">
        {@render deleteEntryButton()}
        {@render retryButton()}
        {#if tracker?.needsLogin && !listsFailed}
          <button type="button" onclick={() => onclose()}>Close</button>
        {/if}
      </div>
    {/if}
    {#if refusal}<p class="error" role="alert">{refusal}</p>{/if}
    {#if error}<p class="error" role="alert">{error}</p>{/if}
    {#if pickerError}<p class="error" role="alert">{pickerError}</p>{/if}
    {#if showHiddenError}<p class="error" role="alert">{showHiddenError}</p>{/if}
    {#if preferenceError}<p class="error" role="alert">{preferenceError}</p>{/if}
  </div>
</Popover>

<style>
  .track {
    display: flex;
    flex-direction: column;
    gap: 8px;
    outline: none;
  }
  p {
    margin: 0;
  }
  .path {
    font-size: 13.5px;
  }
  .muted {
    color: var(--muted);
    font-size: 12.5px;
  }
  .warn {
    color: var(--warn);
    font-size: 12.5px;
  }
  .error {
    color: var(--danger);
    font-size: 12.5px;
  }
  .chips {
    display: flex;
    flex-wrap: wrap;
    gap: 4px;
  }
  .chip {
    padding: 2px 8px;
    border-radius: 999px;
    border: 1px solid var(--muted);
    background: transparent;
    color: var(--muted);
    font: inherit;
    font-size: 12px;
    cursor: pointer;
  }
  .chip.on {
    color: var(--fg);
    border-color: var(--accent);
  }
  .chip:disabled {
    opacity: 0.5;
    cursor: default;
  }
  ul {
    list-style: none;
    margin: 0;
    padding: 0;
    max-height: 220px;
    overflow: auto;
  }
  ul button {
    width: 100%;
    text-align: left;
    padding: 4px 8px;
    border: 0;
    border-radius: 6px;
    background: transparent;
    color: var(--fg);
    font: inherit;
    cursor: pointer;
  }
  ul button.first,
  ul button:hover {
    background: var(--line);
  }
  .when {
    display: grid;
    grid-template-columns: 1fr 1fr;
    gap: 6px;
    align-items: center;
  }
  .when input[type='date'] {
    grid-column: 1;
    padding: 6px 8px;
  }
  .when > :global(.time-field) {
    grid-column: 2;
  }
  .length {
    grid-column: 2;
    justify-self: end;
  }
  .description {
    display: flex;
    flex-direction: column;
    gap: 4px;
    font-size: 13px;
    font-weight: 600;
  }
  .description textarea {
    font-size: 14px;
  }
  .billable,
  .show-hidden,
  .covered label {
    display: flex;
    align-items: center;
    gap: 6px;
    font-size: 12.5px;
  }
  .covered ul {
    list-style: none;
    margin: 4px 0 0;
    padding: 0 0 0 22px;
    max-height: none;
    overflow: visible;
    color: var(--fg);
    font-size: 12.5px;
  }
  .actions {
    display: flex;
    justify-content: flex-end;
    gap: 8px;
  }
  .actions button {
    padding: 5px 10px;
    border-radius: 8px;
    border: 1px solid var(--muted);
    background: transparent;
    color: var(--fg);
    font: inherit;
    font-size: 12.5px;
    cursor: pointer;
  }
  .actions .book {
    border-color: var(--accent);
  }
  kbd {
    margin-left: 6px;
    font: 500 10px var(--font);
    color: var(--muted);
  }
</style>
