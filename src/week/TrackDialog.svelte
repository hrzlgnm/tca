<!-- Copyright 2026 hrzlgnm -->
<!-- SPDX-License-Identifier: MIT -->

<!-- Booking a Time entry from an Event (#44, variant T3 of decision #18),
     anchored at its card, or without one (#126): a manual Time entry,
     pre-filled from the most recent successful booking's choice (the
     last-used choice), never a Tracking mapping. Either way, with a
     stored choice it opens as a one-line confirm: Enter books, e
     changes. Without one, or on change, a
     stepper walks customer → project → (subproject) → service with one
     search field; Backspace steps back and a chip jumps to its step. The
     last step edits start, end, text and billable (Alt B). When exactly one
     service is available (#127) the service step collapses on forward
     arrival and that service is preselected, shown in the confirm. -->
<script lang="ts">
  import { untrack } from 'svelte'
  import {
    apiError,
    bookTracking,
    deleteTimeEntry,
    getClockodoBookingPickers,
    getClockodoPickers,
    getCustomerBookingPreferences,
    getLastUsedChoice,
    getTrackingSuggestion,
    timeEntrySnapshot,
    updateTimeEntry,
    type Booked,
    type Booking,
    type Choice,
    type CustomerBookingPreference,
    type EntryEdit,
    type OccurrenceId,
    type OccurrenceView,
    type Pickers,
    type Suggestion,
    type TimeEntryView,
    type ZonedTime,
  } from '../api'
  import { duration } from './lane'
  import {
    addDays,
    shiftWall,
    splitWall,
    timeCustomerColorHex,
    timeCustomerColorName,
    wallAt,
    wallMinutes,
    zonedInstant,
    type WallTime,
  } from './layout'
  import Popover from './Popover.svelte'
  import {
    allowedServices,
    choiceOfEntry,
    overlapText,
    singletonService,
    stepsFor,
    usableChoice,
    type Step,
    type TrackTarget,
  } from './track'

  let {
    anchor,
    target,
    entries,
    zone,
    onbooked,
    onedited,
    ondeleted,
    onfailed,
    onclose,
  }: {
    anchor: Element | null
    /** The Event being tracked, a manual span with no Event, or an
     * existing Time entry being edited or copied (#126). */
    target: TrackTarget
    /** The lane's Time entries, for the overlap warning. */
    entries: TimeEntryView[]
    zone: string
    onbooked: (booked: Booked) => void
    /** An edit landed; `prior` restores the entry's old fields (#126). */
    onedited?: (booked: Booked, prior: EntryEdit | null) => void
    /** The entry was deleted; `prior` recreates it on Undo and
     * `entryId` is the deleted entry's id for history remapping. */
    ondeleted?: (prior: Booking | null, entryId: number) => void
    /** A save failed in a way the lane must resync for (#126): an
     * uncertain update, or an entry deleted elsewhere meanwhile. */
    onfailed?: () => void
    onclose: () => void
  } = $props()

  // Read once: the dialog is remounted for each booking ({#key}).
  const occurrence = untrack(() => (target.kind === 'event' ? target.occurrence : null))
  const manualSpan = untrack(() => (target.kind === 'manual' ? target.span : null))
  const entryTarget = untrack(() => (target.kind === 'entry' ? target : null))
  /** The entry's own booked choice: the editor pre-fills from the
   * entry itself, never the last-used. */
  const entryChoice = untrack(() => (entryTarget ? choiceOfEntry(entryTarget.entry) : null))

  let pickers = $state<Pickers | null>(null)
  let preferences = $state<CustomerBookingPreference[]>([])
  let suggestion = $state<Suggestion | null>(null)
  /** Manual booking's pre-fill: the most recent successful booking's
   * choice (#126), never a Tracking mapping. */
  let lastUsed = $state<Choice | null>(null)
  /** An entry being edited pre-fills from its own choice instead. */
  let entrySeed = $state<Choice | null>(null)
  let loading = $state(true)
  let changing = $state(false)
  let busy = $state(false)
  let error = $state<string | null>(null)
  let disabledRememberedCustomer = $state(false)
  let disabledRememberedName = $state('')
  let preferenceNotices = $state<string[]>([])
  let customerPickedExplicitly = $state(false)

  // The choice so far; `undefined` is not chosen yet.
  let customerId = $state<number | undefined>()
  let projectId = $state<number | null | undefined>()
  let subprojectId = $state<number | null | undefined>()
  let serviceId = $state<number | undefined>()
  let billable = $state(entryTarget?.entry.billable ?? true)
  let query = $state('')
  let stepAt = $state(0)

  // The span to book in the Display zone, and its text: both editable.
  // Read once: the dialog is remounted for each booking ({#key}). From an
  // Event it is the Event's own span and title; manually (#126) the
  // clicked or dragged span and no text.
  const seed = untrack(() => ({
    startWall: wallAt(
      target.kind === 'event'
        ? (target.occurrence.start as ZonedTime).instantUtc
        : target.kind === 'entry'
          ? target.entry.start
          : target.span.start,
      zone,
    ),
    endWall: wallAt(
      target.kind === 'event'
        ? (target.occurrence.end as ZonedTime).instantUtc
        : target.kind === 'entry'
          ? target.entry.end
          : target.span.end,
      zone,
    ),
    title: occurrence?.title ?? entryTarget?.entry.text ?? '',
  }))
  const { startWall, endWall } = seed
  // An entry's seed end-to-start is its elapsed length, not its wall
  // labels: across a DST fold the labels shrink while the work does
  // not. The entered times, not this span, place the end (#126 review).
  /** The Day the times sit on (the stepper's Day field): moving it
   * shifts start and end together, which is how an entry is edited
   * onto another day (#126); seeded from the span or entry. */
  let day = $state(startWall.slice(0, 10))
  let from = $state(startWall.slice(11, 16))
  let to = $state(endWall.slice(11, 16))
  let text = $state(seed.title)

  /** The wall times the two fields name; the end keeps the Event's
   * midnights, and an end before the start runs into the next day. */
  const times = $derived.by(() => {
    // A field being typed in (or cleared) names no time yet.
    const hhmm = /^\d\d:\d\d$/
    if (!hhmm.test(from) || !hhmm.test(to) || !/^\d{4}-\d{2}-\d{2}$/.test(day)) return null
    const start: WallTime = `${day}T${from}`
    // The end's day follows the entered End, not the seed span: moving
    // Start must not drag End into tomorrow, which would book a
    // manual entry of a day or more (#126 review). An End of 00:00
    // before the Start still means the coming midnight.
    // Manual booking: the end stays on the start day (00:00 alone
    // means the coming midnight), so an entered End before Start is
    // refused below, never a near-24h span (#126 review). Event and
    // entry targets keep their seeded end day, shifted with Day.
    const seededEndDay = endWall.slice(0, 10)
    const dayShift = Math.round(
      (Date.parse(`${day}T00:00:00Z`) - Date.parse(`${startWall.slice(0, 10)}T00:00:00Z`)) /
        86_400_000,
    )
    const endDay =
      target.kind === 'manual'
        ? to < from
          ? splitWall(shiftWall(`${day}T00:00`, 1440)).day
          : day
        : addDays(seededEndDay, dayShift)
    let end: WallTime = `${endDay}T${to}`
    // An Event's end at or before its start rolls to the next day, as
    // before; a manual Time entry is single-day and simply does not
    // book (`length` stays ≤ 0, so `bookable` refuses it) (#126).
    if (occurrence && wallMinutes(start, end) <= 0) end = shiftWall(end, 1440)
    // A manual span whose entered End precedes Start does not book —
    // including an unchanged overnight seed like 23:30–00:30 — rather
    // than rolling into a near-24h span (#126 review).
    if (target.kind === 'manual' && to < from && to !== '00:00') return null
    // Unchanged manual times keep the span's own instants: rebuilding
    // them from wall labels would move a repeated-hour span (#126 review).
    if (
      !occurrence &&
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
    // End untouched means Day and its clock field still show the seeded
    // values: across a DST fold the end label can precede the start
    // label, which the endDay derivation above would misread as
    // tomorrow — the original instant is the only sane value then.
    const keepEnd = entryTarget && to === endWall.slice(11, 16) && day === startWall.slice(0, 10)
    return {
      start: keepStart ? entryTarget!.entry.start : zonedInstant(start, zone),
      end: keepEnd ? entryTarget!.entry.end : zonedInstant(end, zone),
    }
  })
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
  /** Clockodo may have booked it already (`bookingUncertain`): booking
   * again here could book it twice, so only the lane can tell. */
  let uncertain = $state(false)
  const bookable = $derived(!busy && !uncertain && length > 0)

  void (async () => {
    try {
      const listsPromise =
        entryTarget?.apply === 'update' ? getClockodoPickers() : getClockodoBookingPickers()
      const preferencesPromise = getCustomerBookingPreferences().catch((err) => {
        error = `Customer booking preferences could not be loaded: ${apiError(err).message}`
        return []
      })
      const [suggested, lastChoice, lists, savedPreferences] = await Promise.all([
        occurrence ? getTrackingSuggestion(occurrence.id) : Promise.resolve(null),
        occurrence || entryTarget ? Promise.resolve(null) : getLastUsedChoice(),
        listsPromise,
        preferencesPromise,
      ])
      suggestion = suggested
      lastUsed = lastChoice
      entrySeed = entryChoice
      pickers = lists
      preferences = savedPreferences
      if (suggested) seedFrom(suggested.choice)
      else if (lastChoice) seedFrom(lastChoice)
      else if (entryChoice) seedFrom(entryChoice)
    } catch (err) {
      error = apiError(err).message
    } finally {
      loading = false
    }
  })()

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
      billable = defaultBillable()
    }
  }

  /** Fill from a remembered choice as far as Clockodo still offers it: a
   * deselected service drops out (and the one remaining service, if any, is
   * preselected instead), then the dialog opens at the first missing step —
   * or, when nothing is missing, as the one-line confirm. */
  function seedFrom(remembered: Choice) {
    customerPickedExplicitly = false
    const usable = pickers ? usableChoice(pickers, remembered) : {}
    const disabledPreference =
      entryTarget?.apply === 'update'
        ? undefined
        : preferences.find(
            (preference) => preference.customerId === remembered.customerId && preference.disabled,
          )
    disabledRememberedCustomer = !!disabledPreference
    disabledRememberedName = disabledPreference ? disabledPreference.customer : ''
    customerId = usable.customerId
    projectId = usable.projectId
    subprojectId = usable.subprojectId
    serviceId = usable.serviceId
    billable = remembered.billable
    const serviceBefore = serviceId
    preselectSingleton()
    // A singleton replacing a deselected remembered service keeps the
    // remembered billable; only a fresh pick re-defaults it.
    if (serviceBefore === undefined && serviceId !== undefined) billable = remembered.billable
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
  const confirmOnly = $derived(!!(suggestion ?? lastUsed ?? entrySeed) && !changing)
  /** The confirm line's note under the choice: why this service, if the
   * suggestion or last-used choice named a different one. */
  const confirmNote = $derived.by(() => {
    if (suggestion) {
      return serviceId !== suggestion.choice.serviceId
        ? 'Only available service'
        : `Mapping from ${suggestion.via === 'series' ? 'this series' : 'same title'}`
    }
    if (lastUsed && serviceId !== lastUsed.serviceId) return 'Only available service'
    return null
  })

  /** The options of the current step, by name, filtered by the query. */
  const options = $derived.by(() => {
    if (!pickers) return []
    const all: { id: number | null; name: string }[] =
      step === 'customer'
        ? pickers.customers.filter(
            (customer) =>
              !preferences.some(
                (preference) =>
                  preference.customerId === customer.id &&
                  preference.disabled &&
                  !(
                    entryTarget?.apply === 'update' && entryTarget.entry.customerId === customer.id
                  ),
              ),
          )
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
  const names = $derived({
    customer:
      nameOf(pickers?.customers, customerId) ??
      (suggestion && customerId === suggestion.choice.customerId ? suggestion.customer : undefined),
    project:
      projectId === null
        ? null
        : (nameOf(pickers?.projects, projectId) ??
          (suggestion && projectId === suggestion.choice.projectId
            ? suggestion.project
            : undefined)),
    subproject:
      subprojectId == null
        ? null
        : (nameOf(pickers?.subprojects, subprojectId) ??
          (suggestion && subprojectId === suggestion.choice.subprojectId
            ? suggestion.subproject
            : undefined)),
    service:
      nameOf(pickers?.services, serviceId) ??
      (suggestion && serviceId === suggestion.choice.serviceId ? suggestion.service : undefined),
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
    const from = step
    if (step === 'customer') {
      customerId = id!
      projectId = subprojectId = serviceId = undefined
      customerPickedExplicitly = true
      disabledRememberedCustomer = false
      disabledRememberedName = ''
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
      return
    }
    if (from !== 'service') advanceAfterChoice()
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
    stepAt = to
  }

  function change() {
    changing = true
    error = null
    stepAt = 0
  }

  /** The entry's fields as they were, in the shape Undo writes back:
   * an edit through `updateTimeEntry`, a delete through a fresh Time
   * entry with a new id (#126). Null when the entry's ids were never listed. */
  const priorEdit = (): EntryEdit | null =>
    entryTarget
      ? (() => {
          // Undo restores the entry as it stood (`prior`), even when
          // this dialog opened on a pending placement (#126 review).
          const prior = entryTarget.prior
          const choice = choiceOfEntry(prior)
          return choice
            ? {
                entryId: prior.id,
                expected: timeEntrySnapshot(prior),
                choice,
                start: prior.start,
                end: prior.end,
                text: prior.text ?? '',
                zone,
              }
            : null
        })()
      : null
  const priorBooking = (occurrenceId: OccurrenceId | null = null): Booking | null => {
    const edit = priorEdit()
    return edit
      ? {
          // The Occurrence the deleted entry was booked from, when
          // deleting returned one: Undo re-links the marker (#126 review).
          occurrenceId,
          choice: edit.choice,
          start: edit.start,
          end: edit.end,
          text: edit.text,
          zone: edit.zone,
        }
      : null
  }

  /** Deletes the entry being edited; Undo recreates it (#126). */
  async function remove() {
    if (!entryTarget || busy) return
    // Defense in depth (#126 review): a read-only entry never saves
    // or deletes, by keyboard paths the hidden buttons would miss.
    if (entryTarget.reason && entryTarget.apply === 'update') return
    busy = true
    error = null
    try {
      const undone = await deleteTimeEntry(entryTarget.entry.id, zone)
      ondeleted?.(priorBooking(undone.occurrenceId), entryTarget.entry.id)
    } catch (err) {
      error = apiError(err).message
      busy = false
      onfailed?.()
    }
  }

  async function book() {
    if (!choice || !times || !bookable) return
    if (entryTarget?.reason && entryTarget.apply === 'update') return
    busy = true
    error = null
    try {
      if (entryTarget?.apply === 'update') {
        onedited?.(
          await updateTimeEntry({
            entryId: entryTarget.entry.id,
            expected: timeEntrySnapshot(entryTarget.prior),
            choice,
            start: times.start,
            end: times.end,
            text: text.trim(),
            zone,
          }),
          priorEdit(),
        )
      } else {
        onbooked(
          await bookTracking({
            occurrenceId: occurrence?.id ?? null,
            choice,
            start: times.start,
            end: times.end,
            text: text.trim(),
            zone,
          }),
        )
      }
    } catch (err) {
      const failed = apiError(err)
      error = failed.message
      if (failed.kind === 'bookingUncertain') uncertain = true
      // An uncertain outcome, or an entry edited here that was deleted
      // elsewhere meanwhile: the lane behind must resync (#126).
      if (failed.kind === 'bookingUncertain' || entryTarget) onfailed?.()
      // A mapping Clockodo no longer offers: refetch the pickers and refill
      // from what remains (#127), opening at the first step still missing.
      if (failed.kind === 'staleMapping') {
        const remembered = choice
        try {
          pickers =
            entryTarget?.apply === 'update'
              ? await getClockodoPickers()
              : await getClockodoBookingPickers()
          preferences = await getCustomerBookingPreferences()
        } catch {
          // Keep the lists already shown; the stepper re-asks from the top.
        }
        if (remembered && pickers) {
          seedFrom(remembered)
        } else {
          changing = true
          stepAt = 0
        }
      }
    } finally {
      busy = false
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
      return
    }
    const typing = (event.target as HTMLElement).tagName === 'INPUT'
    // Enter on a focused button is that button's click (Delete, Close,
    // Change…), never a silent Book/Save underneath it (#126 review).
    if (event.key === 'Enter' && (event.target as HTMLElement).tagName === 'BUTTON') return
    if (confirmOnly) {
      if (event.key === 'Enter') {
        event.preventDefault()
        void book()
      } else if (event.key === 'e' && !typing) {
        event.preventDefault()
        change()
      }
      return
    }
    if (step === 'confirm') {
      if (event.key === 'Enter' && (event.target as HTMLElement).tagName !== 'BUTTON') {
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
  const clock = (instant: string) => wallAt(instant, zone).slice(11, 16)
  const colorName = (code: number | null | undefined) =>
    timeCustomerColorName(code) ?? 'No color known'
</script>

{#snippet deleteEntryButton()}
  {#if entryTarget?.apply === 'update'}
    <button type="button" class="delete" onclick={remove}>Delete</button>
  {/if}
{/snippet}

{#snippet descriptionField()}
  <label class="description">
    Description
    <input bind:value={text} placeholder="What did you work on?" {@attach focus} />
  </label>
{/snippet}

<Popover
  {anchor}
  label={occurrence
    ? `Track “${occurrence.title}” in Clockodo`
    : entryTarget
      ? entryTarget.apply === 'update'
        ? 'Edit a Time entry in Clockodo'
        : 'Copy a Time entry in Clockodo'
      : 'Book a Time entry in Clockodo'}
  width={380}
  {onclose}
>
  <!-- svelte-ignore a11y_no_static_element_interactions -->
  <div class="track" {onkeydown} tabindex="-1" {@attach focus}>
    {#if entryTarget}
      <p class="customer-color">
        <span
          class="swatch"
          aria-hidden="true"
          style:background={timeCustomerColorHex(entryTarget.entry.colorCode) ?? 'var(--muted)'}
        ></span>
        {entryTarget.entry.customer} · {colorName(entryTarget.entry.colorCode)}
      </p>
    {/if}
    {#if entryTarget?.reason && entryTarget.apply === 'update'}
      <p class="path">
        {entryTarget.entry.customer} › <b>{entryTarget.entry.project ?? 'No project'}</b> ›
        <b>{entryTarget.entry.service}</b>
      </p>
      <p class="muted">
        {wallAt(entryTarget.entry.start, zone).slice(0, 10)} · {clock(
          entryTarget.entry.start,
        )}–{clock(entryTarget.entry.end)} · {entryTarget.entry.billable
          ? 'billable'
          : 'not billable'} · {entryTarget.entry.text ?? ''}
      </p>
      <p class="warn" role="note">{entryTarget.reason}</p>
      <div class="actions">
        <button type="button" onclick={onclose}>Close</button>
      </div>
    {:else if loading}
      <p class="muted">Asking Clockodo…</p>
    {:else if confirmOnly && (suggestion || lastUsed || entrySeed)}
      <p class="path">
        {names.customer} › <b>{names.project ?? 'No project'}</b>{#if names.subproject}
          › {names.subproject}{/if} › <b>{names.service}</b>
      </p>
      <p class="muted">
        {times ? `${clock(times.start)}–${clock(times.end)}` : ''} · {duration(length)} · {billable
          ? 'billable'
          : 'not billable'}{entryTarget?.apply === 'update' ? ` · ${text}` : ''}
      </p>
      {#if entryTarget?.apply !== 'update'}
        {@render descriptionField()}
      {/if}
      {#if confirmNote}<p class="muted">{confirmNote}</p>{/if}
      {#if entryTarget?.reason && entryTarget.apply === 'create'}<p class="warn" role="note">
          {entryTarget.reason} Copying it here will be refused.
        </p>{/if}
      {#if overlap}<p class="warn" role="note">{overlap}</p>{/if}
      <div class="actions">
        {@render deleteEntryButton()}
        <button type="button" onclick={change}>Change…<kbd>e</kbd></button>
        <button type="button" class="book" disabled={!bookable} onclick={book}>
          {entryTarget?.apply === 'update' ? 'Save' : 'Book'}<kbd>Enter</kbd>
        </button>
      </div>
    {:else if pickers}
      <div class="chips">
        {#each steps as each, i (each)}
          {@const name = names[each]}
          <button
            type="button"
            class="chip"
            class:on={i === stepAt}
            disabled={i > stepAt}
            onclick={() => jump(i)}
          >
            {i < stepAt ? (name ?? (each === 'project' ? 'No project' : each)) : each}
          </button>
        {/each}
      </div>
      {#if disabledRememberedCustomer}
        <p class="warn" role="note">
          The remembered Customer {disabledRememberedName} is disabled in tca. Choose an enabled Customer
          or re-enable it in Time tracker settings.
        </p>
      {/if}
      {#each preferenceNotices as notice (notice)}
        <p class="warn" role="note">{notice}</p>
      {/each}
      {#if step !== 'confirm'}
        <input
          bind:value={query}
          placeholder="Search {step}…"
          aria-label="Search {step}"
          {@attach focus}
        />
        <ul>
          {#each options as option, i (option.id ?? 'none')}
            <li>
              <button type="button" class:first={i === 0} onclick={() => pick(option.id)}>
                {option.name}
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
        <div class="when">
          <input type="date" bind:value={day} aria-label="Day" />
          <input type="time" bind:value={from} aria-label="Start" />
          <span>–</span>
          <input type="time" bind:value={to} aria-label="End" />
          <span class="muted">{duration(length)}</span>
        </div>
        <label class="billable">
          <input type="checkbox" bind:checked={billable} /> Billable <kbd>Alt B</kbd>
        </label>
        {#if suggestion}
          <p class="muted">
            {changed
              ? 'Updates the stored mapping'
              : `Mapping from ${suggestion.via === 'series' ? 'this series' : 'same title'}`}
          </p>
        {/if}
        {#if entryTarget?.reason && entryTarget.apply === 'create'}<p class="warn" role="note">
            {entryTarget.reason} Copying it here will be refused.
          </p>{/if}
        {#if overlap}<p class="warn" role="note">{overlap}</p>{/if}
        <div class="actions">
          {@render deleteEntryButton()}
          <button type="button" class="book" disabled={!bookable} onclick={book}>
            {entryTarget?.apply === 'update' ? 'Save' : 'Book'}<kbd>Enter</kbd>
          </button>
        </div>
      {/if}
    {/if}
    {#if error}<p class="error" role="alert">{error}</p>{/if}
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
  .customer-color {
    display: flex;
    align-items: center;
    gap: 6px;
    font-size: 12.5px;
    color: var(--muted);
  }
  .swatch {
    flex: 0 0 0.75rem;
    width: 0.75rem;
    height: 0.75rem;
    border: 1px solid color-mix(in srgb, currentColor 25%, transparent);
    border-radius: 50%;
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
    border: 1px solid var(--line2);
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
  input:not([type='checkbox']) {
    padding: 5px 8px;
    border-radius: 8px;
    border: 1px solid var(--line2);
    background: transparent;
    color: var(--fg);
    font: inherit;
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
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: 6px;
  }
  .description {
    display: flex;
    flex-direction: column;
    gap: 4px;
    font-size: 13px;
    font-weight: 600;
  }
  .description input {
    font-size: 14px;
  }
  .billable {
    display: flex;
    align-items: center;
    gap: 6px;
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
    border: 1px solid var(--line2);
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
