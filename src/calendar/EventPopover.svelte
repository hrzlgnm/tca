<!-- Copyright 2026 hrzlgnm -->
<!-- SPDX-License-Identifier: MIT -->

<!-- The only form for an Event (decision #12): title, day, start–end,
     location, description and Calendar, anchored beside its card. Enter
     saves; on a Series Occurrence the scope is asked here after.
     Invitations and other read-only Events show their details, without the
     form. -->
<script lang="ts" module>
  import type {
    CalendarView,
    EventClass,
    EventFields,
    EventTransparency,
    InvitationChange,
    OccurrenceDetail,
    OccurrenceView,
    Partstat,
    Recurrence,
    RecurrenceEnd,
    RecurrenceFrequency,
    RecurrenceView,
    Scope,
    ZonedTime,
  } from '../contract'
  import type { WallTime } from '../shared/layout'

  /** The fields as the popover starts from them. */
  export interface Draft {
    title: string
    start: WallTime
    end: WallTime
    location: string
    description: string
    categories: string[]
    /** The Event's class as it now is. */
    class: EventClass
    /** Whether it blocks the user's time, as it now is. */
    transparency: EventTransparency
    reminders?: number[]
    calendarId: number
    /** How long it really lasts, in minutes: across a fall-back the
     * shown end can read before the start. */
    length?: number
  }

  export interface Saved {
    /** Only what changed; everything, for a new Event. */
    fields: EventFields
    calendarId: number
    scope: Scope
    allDay: boolean
  }
</script>

<script lang="ts">
  import { formatDay, formatList, t } from '../i18n/i18n.svelte'
  import { untrack } from 'svelte'
  import AllDayReminderFields from './AllDayReminderFields.svelte'
  import ListPicker from '../shared/ListPicker.svelte'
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
    zonedInstants,
  } from '../shared/layout'
  import Popover from '../shared/Popover.svelte'
  import ScopePrompt from './ScopePrompt.svelte'
  import { startingReminders } from './default-reminder'
  import {
    ALL_DAY_REMINDER_OFFSETS,
    TIMED_REMINDER_OFFSETS,
    parseAllDayReminder,
    reminderOffsetLabel,
  } from './reminder-offsets'
  import TimeField from '../shared/TimeField.svelte'
  import Icon from '../Icon.svelte'
  import { CLASS_ICON, EVENT_CLASSES } from './event-class'
  import { EVENT_TRANSPARENCIES } from './event-transparency'
  import FreeBusyPanel from './FreeBusyPanel.svelte'
  import { spellcheck } from '../spell/spellcheck'
  import type { ApiError, AttendeeInput, ErrorField, PersonSuggestion } from '../contract'
  import {
    attendeeStateSummary,
    attendeeSummary,
    inputsOf,
    parseAttendee,
    personLabel,
    sameAddress,
    sameAttendees,
  } from './attendees'
  import { conflictText, readOnlyReason } from './explain'
  import { partText, placeText, spanText } from './invitation-changes'

  const m = $derived(t().calendar.event)

  let {
    anchor,
    occurrence,
    detail,
    draft,
    zone,
    calendars,
    calendarGone = false,
    categorySuggestions = [],
    categoryColors = new Map(),
    suggestAttendees,
    saveError = null,
    deletable,
    focusOn = 'title',
    onsave,
    ondelete,
    onclose,
    ontrack,
    onreply,
    onretry,
    onresend,
    onmeeting,
    onsettle,
    ondismisschanges,
    ondismissreply,
    settling = false,
  }: {
    anchor: Element | null
    /** `null` for an Event not created yet. */
    occurrence: OccurrenceView | null
    detail: OccurrenceDetail | null
    draft: Draft
    zone: string
    calendars: CalendarView[]
    /** The Event's Calendar is gone from the server; `calendars` leaves such out. */
    calendarGone?: boolean
    /** Categories to suggest in the form: configured and in use. */
    categorySuggestions?: string[]
    /** Configured Category colours, keyed by lowercase name. */
    categoryColors?: Map<string, string>
    /** The people to suggest as attendees of an Event in this Calendar. */
    suggestAttendees?: (calendarId: number) => Promise<PersonSuggestion[]>
    /** The core's refusal of the last save, shown in this popover. */
    saveError?: ApiError | null
    /** The field to start in: the title, the attendees, or the finder. */
    focusOn?: 'title' | 'attendees' | 'find-time'
    /** Whether the Occurrence may be deleted: its owner knows the Calendar. */
    deletable: boolean
    onsave: (saved: Saved) => void
    ondelete: () => void
    onclose: () => void
    /** Opens the booking dialog; left out when it can't be tracked. */
    ontrack?: () => void
    /** Answers the Invitation; left out when it can't be answered. */
    onreply?: (partstat: Partstat, scope: Scope) => void
    /** Re-sends a failed Reply. */
    onretry?: () => void
    /** Sends an attendee's failed Invitation again. */
    onresend?: (address: string) => void
    /** Opens the meeting in the browser, or copies its link. */
    onmeeting?: (action: 'join' | 'copy') => void
    /** Settles the Conflict on the Event: sends the change again, or drops it. */
    onsettle?: (changeId: number, how: 'retry' | 'discard') => void
    /** The user has seen what the organizer changed, as listed. */
    ondismisschanges?: (shown: InvitationChange[]) => void
    ondismissreply?: () => void
    /** The decision is on its way: the buttons wait. */
    settling?: boolean
  } = $props()

  const time = (wall: WallTime) => wall.slice(11, 16)
  let allDay = $state(false)
  // The day the End time sits on: seeded from the draft, moved along with
  // the Day, and written by a rolled-over End pick (#207). An All-day
  // draft has no end clock, so its End day is the day itself.
  const endDayOf = (value: Draft) =>
    occurrence?.allDay ? splitWall(value.start).day : splitWall(value.end).day

  // The form starts from the draft; a new draft (the location arriving)
  // refills only what wasn't typed over.
  let title = $state('')
  let location = $state('')
  let description = $state('')
  let categories = $state<string[]>([])
  let categoryInput = $state('')
  let categoryInputElement = $state<HTMLInputElement | null>(null)
  // The suggestion list under the Category input: open while it is
  // focused, with -1 meaning no row is highlighted yet (Enter then
  // commits the typed text, so a new Category is never lost).
  let categoryOpen = $state(false)
  let categoryActive = $state(-1)
  const categoryListId = 'category-suggestions'
  const categoryOptionId = (index: number) => `${categoryListId}-${index}`
  // The attendees the edit leaves, seeded from the detail until the user
  // changes them, and the list it started from: a sync may bring in others
  // meanwhile, whom the edit must leave alone.
  let attendeesBefore = $state<AttendeeInput[]>([])
  let attendees = $state<AttendeeInput[]>([])
  let attendeesTouched = $state(false)
  let attendeeInput = $state('')
  // The find-a-time panel, open inside the popover so a found time can fill
  // this very form.
  let finding = $state(untrack(() => focusOn === 'find-time'))
  // Opened from the palette, the finder takes the keyboard; opened from the
  // attendee editor, its button keeps it.
  let focusFinder = $state(untrack(() => focusOn === 'find-time'))
  let attendeeInputElement = $state<HTMLInputElement | null>(null)
  $effect.pre(() => {
    const invited = detail?.attendees
    untrack(() => {
      if (invited && !attendeesTouched) attendees = attendeesBefore = inputsOf(invited)
    })
  })
  /** The user may invite people: to their own Event, or to one nobody
   * organizes yet. */
  const canInvite = $derived(
    occurrence === null || (!!detail && (!detail.organizer || detail.organizer.isMe)),
  )
  const attendeeState = (address: string) =>
    detail?.attendees.find((attendee) => sameAddress(attendee.email, address)) ?? null
  /** Inviting needs a server that delivers it; said before anyone is added. */
  const schedules = $derived(
    calendars.find((calendar) => calendar.id === calendarId)?.schedules ?? false,
  )
  // The suggestion list under the attendee input. The highlight is the
  // address, not a row number: a late answer may reorder the rows, and Enter
  // must never take another person than the one shown. `null` commits the
  // typed text.
  let attendeeOpen = $state(false)
  let attendeeActive = $state<string | null>(null)
  const attendeeListId = 'attendee-suggestions'
  /** The people last read, and the Calendar they belong to. */
  let people = $state<{ calendarId: number; list: PersonSuggestion[] } | null>(null)
  // Every focus asks again, which keeps the list fresh; none before the first.
  let attendeeFocuses = $state(0)
  $effect(() => {
    const id = calendarId
    // A row highlighted in one Calendar's list is no choice in another's.
    attendeeActive = null
    if (!attendeeFocuses || !schedules || !suggestAttendees) return
    let current = true
    suggestAttendees(id).then(
      (list) => {
        if (current) people = { calendarId: id, list }
      },
      () => {
        // Suggestions only help: without them an address is typed.
      },
    )
    return () => {
      current = false
    }
  })
  const attendeeChoices = $derived.by(() => {
    if (!schedules || people?.calendarId !== calendarId) return []
    const typed = attendeeInput.trim().toLowerCase()
    return people.list.filter(
      ({ email, name }) =>
        !attendees.some(({ address }) => sameAddress(address, email)) &&
        personLabel(name, email).toLowerCase().includes(typed),
    )
  })
  const attendeeListed = $derived(attendeeOpen && attendeeChoices.length > 0)
  const attendeeIndex = $derived(
    attendeeListed ? attendeeChoices.findIndex(({ email }) => email === attendeeActive) : -1,
  )
  const attendeeOptionId = (index: number) => `${attendeeListId}-${index}`
  $effect(() => {
    if (attendeeIndex < 0) return
    document.getElementById(attendeeOptionId(attendeeIndex))?.scrollIntoView?.({ block: 'nearest' })
  })
  function pickAttendee({ email, name }: PersonSuggestion) {
    refuse(null)
    addAttendee({ address: email, name, role: 'required' })
  }
  function addAttendee(added: AttendeeInput) {
    if (!attendees.some(({ address }) => sameAddress(address, added.address))) {
      attendees = [...attendees, added]
      attendeesTouched = true
    }
    attendeeInput = ''
    attendeeActive = null
  }
  /** Adds what is typed; says so and keeps the text when it is no address. */
  function commitAttendee(): boolean {
    if (!attendeeInput.trim()) return true
    if (!schedules) {
      refuse(() => t().calendar.refusals.noScheduling, 'attendees')
      return false
    }
    const typed = parseAttendee(attendeeInput)
    if (!typed) {
      const refused = attendeeInput.trim()
      refuse(() => t().calendar.refusals.notAnAddress(refused), 'attendees')
      return false
    }
    addAttendee(typed)
    return true
  }
  /** Closes the finder and puts the keyboard back where it opened from. */
  function closeFinder() {
    finding = false
    attendeeInputElement?.focus()
  }

  /** Switches an attendee between required and optional, keeping their
   * name and the rest of the list as it is. */
  function toggleAttendeeRole(address: string) {
    attendees = attendees.map((one) =>
      sameAddress(one.address, address)
        ? { ...one, role: one.role === 'optional' ? 'required' : 'optional' }
        : one,
    )
    attendeesTouched = true
  }

  function removeAttendee(address: string) {
    attendees = attendees.filter((one) => !sameAddress(one.address, address))
    attendeesTouched = true
    attendeeActive = null
    // The removed chip's button is gone: keep the focus in the field.
    attendeeInputElement?.focus()
  }
  /** Enter and comma add the typed attendee, Backspace on an empty input
   * removes the last one, as in the Category field. Arrows walk the
   * suggestions and Enter takes the highlighted one; a comma never does. */
  function onAttendeeKey(event: KeyboardEvent) {
    if (event.isComposing || event.keyCode === 229) {
      if (event.key === 'Enter') event.preventDefault()
      event.stopPropagation()
    } else if (event.key === 'Backspace' && attendeeInput === '' && attendees.length) {
      event.preventDefault()
      removeAttendee(attendees[attendees.length - 1].address)
    } else if (!schedules) {
      // Focusable all the same, so its explanation is read out.
      return
    } else if ((event.key === 'ArrowDown' || event.key === 'ArrowUp') && attendeeChoices.length) {
      event.preventDefault()
      event.stopPropagation()
      const count = attendeeChoices.length
      const next =
        event.key === 'ArrowDown'
          ? attendeeIndex + 1
          : (attendeeIndex < 0 ? count : attendeeIndex) - 1 + count
      attendeeOpen = true
      attendeeActive = attendeeChoices[next % count].email
    } else if (event.key === 'Escape' && attendeeListed) {
      // Closes the suggestions only, not the popover.
      event.preventDefault()
      event.stopPropagation()
      attendeeOpen = false
      attendeeActive = null
    } else if (event.key === 'Enter' && attendeeIndex >= 0) {
      event.preventDefault()
      event.stopPropagation()
      pickAttendee(attendeeChoices[attendeeIndex])
    } else if (
      (event.key === 'Enter' && attendeeInput.trim()) ||
      // A comma ends an address; before one it may belong to a name.
      (event.key === ',' && (!attendeeInput.trim() || parseAttendee(attendeeInput)))
    ) {
      event.preventDefault()
      event.stopPropagation()
      commitAttendee()
    }
  }
  let eventClass = $state<EventClass>('public')
  let eventTransparency = $state<EventTransparency>('busy')
  let day = $state('')
  let endDay = $state('')
  let toDay = $state('')
  // The day the End date is aligned to: the Day field can be cleared
  // midway, so a shift is computed from the last valid day, not the
  // possibly emptied field (#207).
  let alignedDay = $state('')
  let from = $state('')
  let to = $state('')
  let startPass = $state(0)
  let endPass = $state(0)
  // The endpoints the finder last applied: they are the user's choice, so
  // the duration-preserving rule must not rewrite them.
  let applied = $state<{ start: string; end: string } | null>(null)
  let calendarId = $state(-1)
  let reminderOffsets = $state<number[]>([])
  // Once the user changes the Reminders, a Calendar switch leaves them be:
  // the Calendar's Default Reminder only seeds an untouched new Event.
  let remindersTouched = $state(false)
  let customReminder = $state('')
  let customReminderDays = $state('')
  let customReminderTime = $state('09:00')

  // The Repeat row: a simple rule, a custom rule shown as a summary only,
  // or none. The core writes the RRULE from this structure.
  // Every workday is a choice of this picker only: it is sent and read back
  // as the weekly rule on Monday to Friday.
  type RepeatFreq = RecurrenceFrequency | 'none' | 'workdays' | 'custom'
  const WORKDAYS = [1, 2, 3, 4, 5]
  const isEveryWorkday = (rule: Recurrence) =>
    rule.freq === 'weekly' &&
    (rule.interval ?? 1) === 1 &&
    [...(rule.weekdays ?? [])].sort((a, b) => a - b).join() === WORKDAYS.join()
  const FREQ_CHOICES: { value: RepeatFreq; label: string }[] = $derived(
    (['none', 'daily', 'workdays', 'weekly', 'monthly', 'yearly'] as const).map((value) => ({
      value,
      label: t().calendar.repeat.frequencies[value],
    })),
  )
  const END_CHOICES: { value: 'never' | 'count' | 'until'; label: string }[] = $derived(
    (['never', 'count', 'until'] as const).map((value) => ({
      value,
      label: t().calendar.repeat.endKinds[value],
    })),
  )
  /** Monday first; 2024-01-01 was one. */
  const WEEKDAYS = $derived(
    [1, 2, 3, 4, 5, 6, 7].map((iso) => ({
      iso,
      short: formatDay(`2024-01-0${iso}`, { weekday: 'short' }),
    })),
  )
  let repeatFreq = $state<RepeatFreq>('none')
  let repeatInterval = $state(1)
  let repeatWeekdays = $state<number[]>([])
  let repeatWeekdaysTouched = $state(false)
  // Why the last selected weekday was not removed: shown, not silent.
  /** The last weekday cannot be dropped: said until the days change. */
  let lastWeekdayKept = $state(false)
  let repeatEnd = $state<'never' | 'count' | 'until'>('never')
  let repeatCount = $state(10)
  let repeatUntil = $state('')
  let customSummary = $state('')
  // A user change wins over a detail that arrives late, as with reminders.
  let repeatTouched = $state(false)
  let seededRepeat: RecurrenceView | undefined
  let lastSeededFreq: RepeatFreq = 'none'
  let lastSeededEnd: 'never' | 'count' | 'until' = 'never'
  // The pickers bind their value directly, so a change is seen here: a
  // late detail must not overwrite what the user already chose.
  $effect(() => {
    if (repeatFreq !== lastSeededFreq) {
      repeatTouched = true
      lastSeededFreq = repeatFreq
    }
  })
  $effect(() => {
    if (repeatEnd !== lastSeededEnd) {
      repeatTouched = true
      lastSeededEnd = repeatEnd
    }
  })
  $effect.pre(() => {
    const view = detail?.recurrence
    untrack(() => {
      if (!view || view === seededRepeat) return
      seededRepeat = view
      if (repeatTouched) return
      if (view.kind === 'editable' && view.rule) {
        repeatFreq = isEveryWorkday(view.rule) ? 'workdays' : view.rule.freq
        repeatInterval = view.rule.interval ?? 1
        repeatWeekdays = view.rule.weekdays ?? []
        repeatWeekdaysTouched = view.rule.weekdays !== undefined
        repeatEnd = view.rule.end.kind
        if (view.rule.end.kind === 'count') repeatCount = view.rule.end.count
        if (view.rule.end.kind === 'until') repeatUntil = view.rule.end.date
        customSummary = ''
      } else if (view.kind === 'custom') {
        repeatFreq = 'custom'
        customSummary = view.summary
      } else {
        repeatFreq = 'none'
      }
      lastSeededFreq = repeatFreq
      lastSeededEnd = repeatEnd
    })
  })
  /** The weekday the Event starts on, 1 = Monday: the weekly default. */
  /** The day the Series generates this Occurrence on, read from its
   * identity: a moved Override still carries that day. For a new Event or
   * a one-off it is the draft's own day. */
  const seriesStartDate = $derived.by(() => {
    const identity = occurrence?.id.recurrenceId
    if (identity && /^\d{8}/.test(identity)) {
      return `${identity.slice(0, 4)}-${identity.slice(4, 6)}-${identity.slice(6, 8)}`
    }
    return day || draft.start.slice(0, 10)
  })
  const startWeekday = $derived(isoWeekday(seriesStartDate))
  const startDayOfMonth = $derived(Number(seriesStartDate.slice(8, 10)))
  /** Where an end date is known to be comparable: the start itself for a
   * new Event, a one-off or the first Occurrence; a later Occurrence's
   * "all" scope starts earlier than it, so the core has the last word.
   * A first Occurrence may be a moved Override: the All-scope rule lands on
   * the Primary, so its floor is the earlier of the moved day and the
   * Series start, and the core decides the rest. */
  const repeatFrom = $derived(
    occurrence === null || !occurrence.isSeries || occurrence.isFirst
      ? day && day < seriesStartDate
        ? day
        : seriesStartDate
      : null,
  )

  /** The days the user picked; undefined while the scope still decides. */
  const pickedWeekdays = $derived(repeatWeekdaysTouched ? repeatWeekdays : undefined)
  /** The untouched weekly hint: the default the save will use. */
  const weekdayHint = $derived(pickedWeekdays === undefined)
  const weekdayDefaultId = 'weekday-default'
  const weekdayNoteId = 'weekday-note'
  function isoWeekday(date: string): number {
    const at = new Date(`${date}T00:00:00Z`)
    const sundayBased = at.getUTCDay()
    return Number.isNaN(sundayBased) ? 1 : sundayBased === 0 ? 7 : sundayBased
  }
  const weekdayName = (iso: number) => WEEKDAYS.find((weekday) => weekday.iso === iso)?.short ?? ''
  const weekdayNames = (days: number[]) => formatList(days.map(weekdayName))
  const shiftWeekday = (iso: number, by: number) => ((((iso - 1 + by) % 7) + 7) % 7) + 1
  /** How far the Day field moved the Occurrence from where it opened: a
   * save shifts the Primary (All) or the tail (This and following) by the
   * same days, so the hinted weekdays move with it. */
  const pendingDayShift = $derived(
    (((isoWeekday(day || draft.start.slice(0, 10)) - isoWeekday(draft.start.slice(0, 10))) % 7) +
      7) %
      7,
  )
  /** The days each scope resolves an untouched list to, from the core,
   * moved along with a pending Day edit. */
  const effectiveWeekdays = $derived(
    detail?.recurrence?.effectiveWeekdays
      ? {
          all: detail.recurrence.effectiveWeekdays.all.map((iso) =>
            shiftWeekday(iso, pendingDayShift),
          ),
          thisAndFollowing: detail.recurrence.effectiveWeekdays.thisAndFollowing.map((iso) =>
            shiftWeekday(iso, pendingDayShift),
          ),
        }
      : null,
  )
  function repeatRule(): Recurrence | null {
    if (repeatFreq === 'none' || repeatFreq === 'custom') return null
    const end: RecurrenceEnd =
      repeatEnd === 'count'
        ? { kind: 'count', count: repeatCount }
        : repeatEnd === 'until'
          ? { kind: 'until', date: repeatUntil }
          : { kind: 'never' }
    if (repeatFreq === 'workdays') {
      return { freq: 'weekly', interval: 1, weekdays: [...WORKDAYS], end }
    }
    return {
      freq: repeatFreq,
      interval: repeatInterval,
      // An untouched weekday list is left out: the core then takes the
      // scope's day, the Primary's for All or the tail's for This and
      // following. Only days the user picked are sent.
      ...(repeatFreq === 'weekly' && pickedWeekdays
        ? { weekdays: [...pickedWeekdays].sort((a, b) => a - b) }
        : {}),
      end,
    }
  }
  /** The parts of a rule that matter for "did it change": weekdays as a
   * set, an absent weekly list kept distinct from a picked one. */
  function ruleKey(rule: Recurrence): string {
    return JSON.stringify({
      freq: rule.freq,
      interval: rule.interval,
      // Absent is not the start's day: the core resolves it by scope, so
      // explicitly picking that same day is still a change to send.
      weekdays:
        rule.freq === 'weekly'
          ? rule.weekdays
            ? [...rule.weekdays].sort((a, b) => a - b)
            : null
          : [],
      end: rule.end,
    })
  }
  /** Every workday fills the hidden interval and weekdays with what it
   * means, so switching on to Weekly starts from Monday to Friday. */
  function onRepeatPicked(picked: RepeatFreq) {
    if (picked !== 'workdays') return
    repeatInterval = 1
    repeatWeekdays = [...WORKDAYS]
    repeatWeekdaysTouched = true
    lastWeekdayKept = false
  }
  function toggleWeekday(iso: number) {
    // The untouched default is not a choice: the first click starts a
    // picked set of its own.
    const days = new Set(pickedWeekdays ?? [])
    if (days.has(iso)) {
      // Never leave a weekly rule with no day at all: RFC 5545 would then
      // fall back to the start's weekday, silently ignoring the choice.
      // Say so instead of leaving the button apparently unresponsive.
      if (days.size === 1) {
        lastWeekdayKept = true
        return
      }
      days.delete(iso)
    } else {
      days.add(iso)
    }
    lastWeekdayKept = false
    repeatWeekdays = [...days].sort((a, b) => a - b)
    repeatWeekdaysTouched = true
    repeatTouched = true
  }
  function replaceCustom() {
    repeatFreq = 'weekly'
    repeatInterval = 1
    repeatWeekdays = [startWeekday]
    repeatWeekdaysTouched = false
    lastWeekdayKept = false
    repeatEnd = 'never'
    customSummary = ''
    repeatTouched = true
  }
  function removeCustom() {
    repeatFreq = 'none'
    customSummary = ''
    repeatTouched = true
  }
  /** Whether the Event repeats now, as the details read it back. */
  const originalRepeat = $derived(
    detail?.recurrence !== undefined && detail.recurrence.kind !== 'none',
  )
  // An All-day Event starts at midnight, so its Reminders are offered by
  // day and clock time: on the day, 1 day before, and 1 week before, at
  // 09:00. They stay plain offsets from that midnight in the iCalendar.
  const reminderLabel = (minutes: number) => reminderOffsetLabel(minutes, allDay)
  const reminderChoices = $derived(
    [
      ...new Set([
        ...(allDay ? ALL_DAY_REMINDER_OFFSETS : TIMED_REMINDER_OFFSETS),
        ...reminderOffsets,
      ]),
    ].sort((a, b) => a - b),
  )
  const originalPass = (wall: WallTime, original: ZonedTime | string | undefined) =>
    typeof original === 'object'
      ? Math.max(0, zonedInstants(wall, zone).indexOf(original.instantUtc))
      : 0
  let filled: Draft | null = null
  $effect.pre(() => {
    const next = draft
    untrack(() => {
      const keep = <T,>(now: T, was: T | undefined, value: T) =>
        filled && now !== was ? now : value
      title = keep(title, filled?.title, next.title)
      location = keep(location, filled?.location, next.location)
      description = keep(description, filled?.description, next.description)
      if (!filled || categories.join('\u0000') === (filled.categories ?? []).join('\u0000')) {
        categories = next.categories
      }
      if (!filled || eventClass === filled.class) eventClass = next.class
      if (!filled || eventTransparency === filled.transparency) {
        eventTransparency = next.transparency
      }
      day = keep(day, filled ? splitWall(filled.start).day : undefined, splitWall(next.start).day)
      alignedDay = keep(
        alignedDay,
        filled ? splitWall(filled.start).day : undefined,
        splitWall(next.start).day,
      )
      const lastDay = (value: Draft) => {
        const start = value.start.slice(0, 10)
        const days = (Date.parse(value.end.slice(0, 10)) - Date.parse(start)) / 86_400_000
        return addDays(start, Math.max(days - 1, 0))
      }
      endDay = keep(endDay, filled ? lastDay(filled) : undefined, lastDay(next))
      toDay = keep(toDay, filled ? endDayOf(filled) : undefined, endDayOf(next))
      from = keep(from, filled ? time(filled.start) : undefined, time(next.start))
      to = keep(to, filled ? time(filled.end) : undefined, time(next.end))
      startPass = keep(
        startPass,
        filled ? originalPass(filled.start, occurrence?.start) : undefined,
        originalPass(next.start, occurrence?.start),
      )
      endPass = keep(
        endPass,
        filled ? originalPass(filled.end, occurrence?.end) : undefined,
        originalPass(next.end, occurrence?.end),
      )
      calendarId = keep(calendarId, filled?.calendarId, next.calendarId)
      if (!filled || reminderOffsets.join(',') === (filled.reminders ?? []).join(',')) {
        reminderOffsets = next.reminders ?? []
      }
      filled = next
    })
  })
  let error = $state<(() => string) | null>(null)
  /** Which repeat control the shown refusal is about, when it names one. */
  let errorField = $state<ErrorField | 'attendees' | 'reminder' | null>(null)
  const errorId = 'popover-error'
  /** Shows a refusal, and marks the control it is about: the field is set
   * where the refusal is made, never read back out of its prose. */
  function refuse(message: (() => string) | null, field: typeof errorField = null) {
    error = message
    errorField = field
  }
  /** Drops a custom Reminder's refusal once it no longer applies: only
   * "Add custom" needs those fields, never a save. */
  function clearReminderRefusal() {
    if (errorField === 'reminder') refuse(null)
  }
  // The field of whichever refusal is shown: a local error (even one that
  // marks no field) hides the earlier core refusal's, so it never marks an
  // unrelated control.
  const repeatError = $derived(error ? errorField : (saveError?.field ?? null))
  /** What the refusal says. The popover never sends a weekday list the core
   * can't write, so a core refusal of the weekdays is a weekend start. */
  const errorText = $derived(
    error?.() ??
      (saveError?.field === 'weekdays'
        ? t().calendar.refusals.workdaysFromWeekend
        : saveError?.message),
  )
  let asking = $state<Saved | null>(null)
  /** What the weekday group reads out: its error and the untouched hint.
   * The refusal note is a live region of its own. */
  const weekdaysDescribedBy = $derived(
    [repeatError === 'weekdays' ? errorId : null, weekdayHint ? weekdayDefaultId : null]
      .filter(Boolean)
      .join(' ') || undefined,
  )
  /** Which scopes the save may reach: a repeat change belongs to the
   * Series, so it never offers "this one"; at the first Occurrence only
   * "all" differs from "this and following". */
  const scopeChoices = $derived<Scope[] | undefined>(
    asking?.fields.recurrence !== undefined
      ? occurrence?.isFirst
        ? ['all']
        : ['thisAndFollowing', 'all']
      : occurrence?.isFirst
        ? ['thisOne', 'all']
        : undefined,
  )
  // A Reply waiting on its scope: a Series occurrence asks "this one" or all.
  let askingReply = $state<Partstat | null>(null)
  const myAttendee = $derived(detail?.attendees.find((attendee) => attendee.isMe) ?? null)
  function sendReply(partstat: Partstat) {
    if (!onreply) return
    if (occurrence?.isSeries) askingReply = partstat
    else onreply(partstat, 'all')
  }

  const isNew = $derived(occurrence === null)
  // A new Event follows its Calendar's Default Reminder until the user
  // touches the Reminders; an existing Event's own VALARMs are authoritative.
  let followedCalendarId: number | undefined
  $effect(() => {
    const id = calendarId
    untrack(() => {
      if (followedCalendarId === undefined) {
        followedCalendarId = id
        return
      }
      if (id === followedCalendarId) return
      followedCalendarId = id
      if (!isNew || remindersTouched) return
      reminderOffsets = startingReminders(calendars, id)
    })
  })
  const readOnly = $derived(occurrence?.readOnly ?? false)
  /** The class as it now is, for the read-only details. */
  const shownClass = $derived(detail?.occurrence.class ?? occurrence?.class ?? 'public')
  /** Whether it blocks time, as it now is, for the read-only details. */
  const shownTransparency = $derived(
    detail?.occurrence.transparency ?? occurrence?.transparency ?? 'busy',
  )
  const choices = $derived(
    calendars.filter((calendar) => !calendar.gone && !calendar.readOnly && !calendar.disabled),
  )
  const calendarWritable = $derived(
    !occurrence?.calendarReadOnly &&
      !occurrence?.calendarDisabled &&
      choices.some((calendar) => calendar.id === occurrence?.id.calendarId),
  )
  /** A Reply needs a scheduling server and a Calendar tca may write. */
  // The Occurrence follows a reload, the details don't: ask it too.
  const replyable = $derived(!!detail?.replySupported && calendarWritable && !occurrence?.cancelled)
  /** Why answering is disabled, when an Invitation's controls are. */
  const replyBlocked = $derived.by(() => {
    if (!detail || !occurrence?.isInvitation || !myAttendee || replyable) return null
    if (occurrence.cancelled) return m.replyBlocked.cancelled
    if (!detail.replySupported) {
      return m.replyBlocked.unsupported
    }
    if (occurrence.calendarDisabled) return m.replyBlocked.disabled
    if (occurrence.calendarReadOnly) return m.replyBlocked.readOnly
    return m.replyBlocked.gone
  })
  // Moving an Event reaches only its own Account's Calendars: the move
  // is one change, created and deleted under one Account's sync.
  const accountId = $derived(
    calendars.find((calendar) => calendar.id === occurrence?.id.calendarId)?.accountId,
  )
  /** Moving a Meeting would cancel it for its attendees, so it stays. */
  const staysPut = $derived(!isNew && (attendees.length > 0 || !!detail?.attendees.length))
  // A Calendar chosen before the Event had attendees is no choice any more.
  $effect.pre(() => {
    if (staysPut && occurrence) calendarId = occurrence.id.calendarId
  })
  const moveChoices = $derived(
    choices.filter((calendar) =>
      staysPut ? calendar.id === occurrence?.id.calendarId : calendar.accountId === accountId,
    ),
  )
  // A chosen Calendar that turns read-only (or goes) while the form is
  // open gives way to the first one still writable.
  $effect.pre(() => {
    if (isNew && !choices.some((calendar) => calendar.id === calendarId)) {
      calendarId = choices[0]?.id ?? -1
    }
  })
  const wasAllDay = $derived(occurrence?.allDay ?? false)
  $effect.pre(() => {
    // Follows the Event's own kind only when that changes, so a
    // reload of the same Event keeps a switch the user made.
    if (!isNew) allDay = wasAllDay
  })
  /** A single Event switches between timed and All-day; a Series'
   * Occurrence ids and exclusions would have to switch with it. */
  const canSwitchKind = $derived(isNew || !occurrence?.isSeries)
  const switchingKind = $derived(!isNew && allDay !== wasAllDay)
  const startInstants = $derived(day && from ? zonedInstants(`${day}T${from}`, zone) : [])
  /** Moving the Day moves the End day with it, so an Event keeps its
   * span across midnight (#207). A cleared End date is incomplete input:
   * no arithmetic on it until a valid date is back. */
  function setDay(next: string) {
    const shift = dayShift(alignedDay, next)
    if (shift && toDay) toDay = addDays(toDay, shift)
    if (/^\d{4}-\d{2}-\d{2}$/.test(next)) alignedDay = next
    day = next
  }
  const endWall = $derived.by(() => {
    if (!day || !from || !to || !toDay) return ''
    const start = `${day}T${from}`
    let end = `${toDay}T${to}`
    const clockKept = from === time(draft.start) && to === time(draft.end)
    // The finder's applied endpoints are the user's explicit choice: the
    // duration rule must not rewrite them.
    const appliedNow = applied !== null && start === applied.start && end === applied.end
    // The duration rule holds only while the End date still follows the
    // Day; an End date set by hand passes through the ordering below (#207).
    const endFollowsDay =
      toDay === addDays(endDayOf(draft), dayShift(splitWall(draft.start).day, day))
    if (
      !appliedNow &&
      clockKept &&
      endFollowsDay &&
      day !== splitWall(draft.start).day &&
      draft.length !== undefined
    ) {
      return shiftWall(start, draft.length)
    }
    // A pass-only edit must leave the original wall endpoints intact, even
    // if the selected instants need validation or their wall order reverses.
    if (!isNew && clockKept && day === splitWall(draft.start).day) return end
    if (end <= start) {
      const startOptions = zonedInstants(start, zone)
      const endOptions = zonedInstants(end, zone)
      const startInstant = startOptions[startPass] ?? startOptions[0]
      const endInstant = endOptions[endPass] ?? endOptions[0]
      const foldValid =
        startOptions.length === 2 &&
        endOptions.length === 2 &&
        startInstant &&
        endInstant &&
        Date.parse(endInstant) > Date.parse(startInstant)
      if (!foldValid) end = shiftWall(end, 24 * 60)
    }
    return end
  })
  const endInstants = $derived.by(() => {
    if (!endWall) return []
    const intended = `${toDay}T${to}`
    const options = zonedInstants(intended, zone)
    const start = startInstants[startPass] ?? startInstants[0]
    return intended < endWall &&
      startInstants.length === 2 &&
      options.length === 2 &&
      options.some((instant) => Date.parse(instant) > Date.parse(start))
      ? options
      : zonedInstants(endWall, zone)
  })

  /** Whether the finder is drawn: the disclosure button's state must match
   * these very conditions, never claim a missing region is expanded. */
  const finderShown = $derived(
    finding && !allDay && schedules && attendees.length > 0 && !!day && !!from && !!endWall,
  )

  /** A picked time must leave a span: a start at or past the end pushes
   * the end a quarter hour past it, and an end at the start does too; an
   * end strictly before the start rolls onto the next day, shown on its
   * End date — unless a repeated hour may still order it (#207). */
  function pickedTime(which: 'start' | 'end', next: string) {
    if (which === 'start') from = next
    else to = next
    if (!day || allDay) return
    const end = `${toDay}T${to}`
    const span = wallMinutes(`${day}T${from}`, end)
    if (span > 0) return
    if (zonedInstants(end, zone).length === 2) return
    if (which === 'start' || span === 0) {
      const next = quarterHourAfter(from)
      // A clamp past midnight carries the End date with it (#207).
      if (next <= from) toDay = addDays(day, 1)
      to = next
      return
    }
    toDay = addDays(day, 1)
  }

  function toggleReminder(minutes: number) {
    remindersTouched = true
    reminderOffsets = reminderOffsets.includes(minutes)
      ? reminderOffsets.filter((offset) => offset !== minutes)
      : [...reminderOffsets, minutes].sort((a, b) => b - a)
  }

  const categoryColor = (name: string) => categoryColors.get(name.toLowerCase())
  /** Adds a typed Category: trimmed, empty ignored, case-insensitive
   * duplicates collapsed to the first spelling. */
  function addCategory(text: string) {
    const name = text.trim()
    if (!name) return
    if (!categories.some((one) => one.toLowerCase() === name.toLowerCase())) {
      categories = [...categories, name]
    }
    categoryInput = ''
    categoryActive = -1
  }
  const removeCategory = (name: string) => {
    categories = categories.filter((one) => one !== name)
    // The removed Category re-enters the suggestions: an old index would
    // now highlight a different row (as in the Backspace path).
    categoryActive = -1
    // The remove button unmounts with its chip: keep focus in the field.
    categoryInputElement?.focus()
  }
  /** Commits the typed Category, if any: leaving the field or saving must
   * not drop it. */
  function commitCategory() {
    if (categoryInput.trim()) addCategory(categoryInput)
    categoryOpen = false
    categoryActive = -1
  }
  /** Enter and comma commit the typed Category (or the highlighted
   * suggestion); arrows walk the suggestions; Backspace on an empty input
   * removes the last chip. Never the form's Enter, which would save. */
  function onCategoryKey(event: KeyboardEvent) {
    // IME candidate navigation and confirmation are not Category commands:
    // leave their default alone, but keep Enter from reaching the form's
    // save handler.
    if (event.isComposing || event.keyCode === 229) {
      // Enter must not implicitly submit the form while a candidate is
      // confirmed; other composing keys keep their IME default.
      if (event.key === 'Enter') event.preventDefault()
      event.stopPropagation()
      return
    }
    const { key } = event
    if (key === 'ArrowDown' && categoryChoices.length) {
      event.preventDefault()
      event.stopPropagation()
      categoryOpen = true
      categoryActive = (categoryActive + 1) % categoryChoices.length
    } else if (key === 'ArrowUp' && categoryChoices.length) {
      event.preventDefault()
      event.stopPropagation()
      categoryOpen = true
      categoryActive =
        categoryActive < 0
          ? categoryChoices.length - 1
          : (categoryActive - 1 + categoryChoices.length) % categoryChoices.length
    } else if (key === 'Escape' && categoryOpen && categoryChoices.length) {
      // Closes the suggestions only, not the popover.
      event.preventDefault()
      event.stopPropagation()
      categoryOpen = false
      categoryActive = -1
    } else if (key === 'Enter' || key === ',') {
      event.preventDefault()
      event.stopPropagation()
      addCategory(categoryChoices[categoryActive] ?? categoryInput)
    } else if (key === 'Backspace' && categoryInput === '' && categories.length) {
      event.preventDefault()
      categories = categories.slice(0, -1)
      // The removed Category re-enters the suggestions: an old index would
      // now highlight a different row.
      categoryActive = -1
    }
  }
  const categoryChoices = $derived(
    categorySuggestions
      .filter((one) => !categories.some((mine) => mine.toLowerCase() === one.toLowerCase()))
      // Typing narrows the list, as the datalist did; an empty input keeps
      // every unchosen Category.
      .filter((one) => {
        const typed = categoryInput.trim().toLowerCase()
        return !typed || one.toLowerCase().includes(typed)
      }),
  )
  $effect(() => {
    if (categoryActive >= categoryChoices.length) {
      categoryActive = categoryChoices.length ? categoryChoices.length - 1 : -1
    }
  })
  // The highlighted suggestion stays in the list's view, whether the
  // arrows or the pointer moved it; runs after the row exists.
  $effect(() => {
    if (categoryActive < 0) return
    document
      .getElementById(categoryOptionId(categoryActive))
      ?.scrollIntoView?.({ block: 'nearest' })
  })

  /** What the custom minutes field holds, or `null` unless it is a whole
   * number of minutes, 0 or more. */
  function timedCustomReminder(): number | null {
    // A number field's binding is null once it is cleared.
    if (customReminder === '' || customReminder === null) return null
    const minutes = Number(customReminder)
    return Number.isInteger(minutes) && minutes >= 0 ? minutes : null
  }

  function addCustomReminder() {
    const minutes = allDay
      ? parseAllDayReminder(customReminderDays, customReminderTime)
      : timedCustomReminder()
    if (minutes === null) {
      refuse(
        allDay ? () => t().reminders.allDayRefused : () => t().calendar.refusals.wholeMinutes,
        'reminder',
      )
      return
    }
    clearReminderRefusal()
    // Only a Reminder that was actually added is the user's choice:
    // re-adding the seeded default changes nothing.
    if (!reminderOffsets.includes(minutes)) remindersTouched = true
    reminderOffsets = [...new Set([...reminderOffsets, minutes])].sort((a, b) => b - a)
    if (allDay) customReminderDays = ''
    else customReminder = ''
  }

  function onCustomReminderKey(event: KeyboardEvent) {
    if (event.key !== 'Enter') return
    event.preventDefault()
    event.stopPropagation()
    addCustomReminder()
  }

  function fields(): Saved | null {
    if (isNew && !choices.some((calendar) => calendar.id === calendarId)) {
      refuse(() => t().calendar.refusals.noCalendar)
      return null
    }
    if (!title.trim()) {
      refuse(() => t().calendar.refusals.noTitle)
      return null
    }
    if (allDay && (!day || !endDay || endDay < day)) {
      refuse(() => t().calendar.refusals.endDateBeforeStart)
      return null
    }
    // Enter saves without the form's own checks: an emptied field is
    // caught here, before it is read as a date.
    if (!allDay && (!day || !from || !to || !toDay)) {
      refuse(() => t().calendar.refusals.noTimes)
      return null
    }
    // Only a time the user changed must land on the quarter-hour grid: an
    // off-grid time carried through an edit is kept as it is (#207).
    if (
      !allDay &&
      !(
        keptOrOnQuarterHour(from, draft.start.slice(11, 16)) &&
        keptOrOnQuarterHour(to, draft.end.slice(11, 16))
      )
    ) {
      refuse(() => t().calendar.refusals.offGrid)
      return null
    }
    const start = `${day}T${from}`
    // Times go only when one was touched: across a fall-back the shown
    // end can read before the start, and must not be "fixed" a day on.
    const timesTouched =
      day !== splitWall(draft.start).day ||
      from !== draft.start.slice(11, 16) ||
      to !== draft.end.slice(11, 16) ||
      toDay !== endDayOf(draft) ||
      (typeof occurrence?.start === 'object' &&
        occurrence.start.zoneId !== null &&
        startInstants.length === 2 &&
        startPass !== originalPass(draft.start, occurrence.start)) ||
      (typeof occurrence?.end === 'object' &&
        occurrence.end.zoneId !== null &&
        endInstants.length === 2 &&
        endPass !== originalPass(draft.end, occurrence.end))
    const endpoint = (
      wall: string,
      draftWall: string,
      original: ZonedTime | undefined,
      pass: number,
    ): string | ZonedTime => {
      if (original?.zoneId === null) return wall
      const instants = zonedInstants(wall, zone)
      if (wall === draftWall && original) {
        if (instants.length !== 2 || instants[pass] === original.instantUtc) return original
      }
      if (instants.length !== 2) return wall
      return {
        local: `${wall}:00`,
        zoneId: zone,
        instantUtc: instants[pass] ?? instants[0],
      }
    }
    const changed: EventFields = {}
    if (isNew || title.trim() !== draft.title) changed.title = title.trim()
    if (isNew ? location.trim() : location.trim() !== draft.location) {
      changed.location = location.trim()
    }
    if (isNew ? description.trim() : description.trim() !== draft.description.trim()) {
      changed.description = description.trim()
    }
    if (
      isNew ? categories.length > 0 : categories.join('\u0000') !== draft.categories.join('\u0000')
    ) {
      changed.categories = categories
    }
    if (canInvite && !sameAttendees(attendees, attendeesBefore)) {
      changed.attendees = { before: attendeesBefore, after: attendees }
    }
    if (isNew ? eventClass !== 'public' : eventClass !== draft.class) changed.class = eventClass
    if (isNew ? eventTransparency !== 'busy' : eventTransparency !== draft.transparency) {
      changed.transparency = eventTransparency
    }
    if (!allDay && (isNew || timesTouched || switchingKind)) {
      changed.start = endpoint(
        start,
        draft.start,
        typeof occurrence?.start === 'object' ? occurrence.start : undefined,
        startPass,
      )
      changed.end = endpoint(
        endWall,
        draft.end,
        typeof occurrence?.end === 'object' ? occurrence.end : undefined,
        endPass,
      )
      // Passes chosen in a repeated hour can put the end before the
      // start even though the wall times read in order.
      const told = changed
      if (
        typeof told.start === 'object' &&
        told.start !== null &&
        typeof told.end === 'object' &&
        told.end !== null &&
        Date.parse(told.end.instantUtc) <= Date.parse(told.start.instantUtc)
      ) {
        refuse(() => t().calendar.refusals.endBeforeStart)
        return null
      }
    }
    if (allDay && (isNew || switchingKind || endDay !== addDays(draft.end.slice(0, 10), -1))) {
      changed.start = day
      changed.end = addDays(endDay, 1)
    }
    if (switchingKind) changed.allDay = allDay
    if (
      (isNew && reminderOffsets.length > 0) ||
      (!isNew && reminderOffsets.join(',') !== (draft.reminders ?? []).join(','))
    ) {
      changed.reminders = reminderOffsets
    }
    if (!isNew && occurrence && calendarId !== occurrence.id.calendarId) {
      changed.calendarId = calendarId
    }
    // The repeat: a bad end keeps the popover open with a message.
    if (repeatFreq !== 'none' && repeatFreq !== 'custom') {
      if (!Number.isInteger(repeatInterval) || repeatInterval < 1 || repeatInterval > 99) {
        refuse(() => t().calendar.refusals.interval, 'interval')
        return null
      }
      if (
        repeatEnd === 'count' &&
        (!Number.isInteger(repeatCount) || repeatCount < 1 || repeatCount > 999)
      ) {
        refuse(() => t().calendar.refusals.count, 'count')
        return null
      }
      if (repeatEnd === 'until') {
        const valid =
          /^\d{4}-\d{2}-\d{2}$/.test(repeatUntil) &&
          new Date(`${repeatUntil}T00:00:00Z`).toISOString().slice(0, 10) === repeatUntil
        if (!valid) {
          refuse(() => t().calendar.refusals.noUntil, 'until')
          return null
        }
        if (repeatFrom && repeatUntil < repeatFrom) {
          refuse(() => t().calendar.refusals.untilBeforeStart, 'until')
          return null
        }
      }
    }
    const rule = repeatRule()
    // For an existing Event the scope decides the start: the core judges it.
    if (isNew && rule && isEveryWorkday(rule) && startWeekday > 5) {
      refuse(() => t().calendar.refusals.workdaysFromWeekend, 'weekdays')
      return null
    }
    const wasRule = detail?.recurrence?.rule ?? null
    if (rule) {
      if (isNew || !wasRule || ruleKey(rule) !== ruleKey(wasRule)) {
        changed.recurrence = { action: 'set', rule }
      }
    } else if (repeatFreq === 'none' && originalRepeat) {
      changed.recurrence = { action: 'remove' }
    }
    return { fields: changed, calendarId, scope: 'all', allDay }
  }

  /** Whether a save starting at `next` moves the Series' weekdays: it does
   * by the days it moves on the Event's own clock, not in the Display zone. */
  function movesWeekdays(next: EventFields['start']): boolean {
    const was = occurrence?.start
    if (next && typeof was === 'object' && was.zoneId) {
      const instant = typeof next === 'string' ? zonedInstant(next, zone) : next.instantUtc
      try {
        const dayThere = (at: string) => splitWall(wallAt(at, was.zoneId!)).day
        return dayShift(dayThere(was.instantUtc), dayThere(instant)) % 7 !== 0
      } catch {
        // A zone this webview doesn't know: the Day shown is the best guess.
      }
    }
    return pendingDayShift !== 0
  }

  /** The save with its scope known. Moving a Series by days moves its
   * weekdays along, so one shown as every workday sends that rule again to
   * stay Monday to Friday. "This one" moves no rule, and whole weeks move
   * no weekday. */
  function keepingWorkdays(saved: Saved): Saved {
    const rule = repeatRule()
    if (
      !occurrence?.isSeries ||
      saved.scope === 'thisOne' ||
      saved.fields.recurrence ||
      repeatFreq !== 'workdays' ||
      !rule ||
      !movesWeekdays(saved.fields.start)
    )
      return saved
    return { ...saved, fields: { ...saved.fields, recurrence: { action: 'set', rule } } }
  }

  /** Saves at the picked scope; a repeat end the chosen scope cannot hold
   * (the tail starts at this Occurrence) keeps the popover open. */
  function pickScope(scope: Scope) {
    if (!asking) return
    const saved = keepingWorkdays({ ...asking, scope })
    const recurrence = saved.fields.recurrence
    const until =
      recurrence?.action === 'set' && recurrence.rule.end.kind === 'until'
        ? recurrence.rule.end.date
        : null
    if (until && scope === 'thisAndFollowing' && until < seriesStartDate) {
      refuse(() => t().calendar.refusals.untilBeforeStart, 'until')
      asking = null
      return
    }
    asking = null
    onsave(saved)
  }

  function save() {
    // A typed but uncommitted Category is part of the edit, not lost.
    clearReminderRefusal()
    commitCategory()
    if (!commitAttendee()) return
    // A stale Calendar choice (its Calendar went away or became
    // read-only while the popover was open) must not leave as a Move:
    // keep the draft open and say so.
    if (
      !isNew &&
      occurrence &&
      calendarId !== occurrence.id.calendarId &&
      !moveChoices.some((calendar) => calendar.id === calendarId)
    ) {
      refuse(
        staysPut
          ? () => t().calendar.refusals.attendeesStayPut
          : () => t().calendar.refusals.calendarUnavailable,
      )
      return
    }
    const saved = fields()
    if (!saved) return
    if (Object.keys(saved.fields).length === 0) onclose()
    // A Calendar move is whole-Event only: it never asks the scope.
    else if (saved.fields.calendarId !== undefined) onsave(keepingWorkdays(saved))
    else if (occurrence?.isSeries) asking = saved
    else onsave(saved)
  }

  function onkeydown(event: KeyboardEvent) {
    // Keys typed here are the form's, never the week view's.
    event.stopPropagation()
    if (event.key === 'Escape') {
      // The finder can be open with the keyboard still on its button: then
      // Escape leaves the finder, not the whole form with its unsaved edits.
      if (finderShown) closeFinder()
      else onclose()
    }
    // In the read-only details, nothing is typed: c tracks, as in the week,
    // and a/m/x answer an Invitation.
    else if (event.key === 'c' && readOnly && ontrack) ontrack()
    else if (
      readOnly &&
      replyable &&
      onreply &&
      !askingReply &&
      !event.ctrlKey &&
      !event.metaKey &&
      !event.altKey
    ) {
      // Caps Lock (or Shift) still answers: the key is matched by letter.
      const pressed = event.key.toLowerCase()
      const answer =
        pressed === 'a'
          ? 'accepted'
          : pressed === 'm'
            ? 'tentative'
            : pressed === 'x'
              ? 'declined'
              : null
      if (!answer) return
      sendReply(answer)
    }
    // Enter on a button (the Calendar picker included) or a pass select
    // keeps its own meaning.
    else if (event.key === 'Enter' && !readOnly && !ownsEnter(event.target)) save()
    else return
    event.preventDefault()
  }

  // Enter in the Description textarea starts a new line, never saves.
  const ownsEnter = (target: EventTarget | null) =>
    target instanceof HTMLButtonElement ||
    target instanceof HTMLSelectElement ||
    target instanceof HTMLTextAreaElement
  const focus = (element: HTMLElement) => element.focus()
  // Without an attendee field, known once the details are here, the title
  // takes the focus.
  const titleFirst = $derived(focusOn === 'title' || (!!detail && !canInvite))
  const focusTitle = (input: HTMLInputElement) => {
    if (!titleFirst) return
    input.focus()
    input.select()
  }
  const focusAttendee = (input: HTMLInputElement) => {
    if (focusOn === 'attendees' || focusOn === 'find-time') input.focus()
  }
  const calendarName = $derived(
    detail?.calendarName ?? calendars.find((calendar) => calendar.id === calendarId)?.name ?? '',
  )
  const dayText = (wall: string) =>
    formatDay(wall, { weekday: 'short', day: 'numeric', month: 'short' })
  const allDayDates = $derived(
    endDay && endDay > day ? `${dayText(day)} – ${dayText(endDay)}` : dayText(day || draft.start),
  )
</script>

{#snippet conflictNote()}
  <!-- Always mounted, so that a reason that loads later is read out. -->
  <div class="conflict-note" role="status">
    {#if detail?.conflict}<p id="conflict-text">{conflictText(detail.conflict.reason)}</p>{/if}
  </div>
  {#if detail?.conflict}
    {const { changeId } = $derived(detail.conflict)}
    <div class="actions" role="group" aria-label={m.conflict} aria-describedby="conflict-text">
      <button
        type="button"
        aria-disabled={settling}
        onclick={() => onsettle?.(changeId, 'discard')}
      >
        {m.discardChange}
      </button>
      <button type="button" aria-disabled={settling} onclick={() => onsettle?.(changeId, 'retry')}>
        {m.tryAgain}
      </button>
    </div>
  {/if}
{/snippet}

{#snippet changesNote()}
  {const changes = $derived(detail?.invitationChanges ?? [])}
  <div class="changes-note" role="status">
    {#if changes.length > 0}
      <div id="changes-text">
        <p>{t().calendar.changes.title}</p>
        {#each changes as change (change.recurrenceId)}
          {const { time, location, repeat } = $derived(change)}
          {const of = $derived(partText(change, zone))}
          {#if time}<p>
              {of}{t().calendar.changes.time} <s>{spanText(time.from, zone)}</s> → {spanText(
                time.to,
                zone,
              )}
            </p>{/if}
          {#if location}<p>
              {of}{t().calendar.changes.place} <s>{placeText(location.from)}</s> → {placeText(
                location.to,
              )}
            </p>{/if}
          {#if repeat}<p>
              {of}{t().calendar.changes.repeat} <s>{repeat.from}</s> → {repeat.to}
            </p>{/if}
        {/each}
      </div>
    {/if}
  </div>
  {#if changes.length > 0}
    <div class="actions">
      <button
        type="button"
        aria-describedby="changes-text"
        onclick={(event) => {
          // The button goes away: keep the keyboard in the popover.
          event.currentTarget.closest<HTMLElement>('.details')?.focus()
          ondismisschanges?.(changes)
        }}
      >
        {t().calendar.changes.gotIt}
      </button>
    </div>
  {/if}
{/snippet}

{#snippet trackButton(run: () => void)}
  <button type="button" class="track" onclick={run}>
    {m.track}
    {#if readOnly}<kbd>c</kbd>{/if}
  </button>
{/snippet}

<Popover {anchor} label={isNew ? m.new : (occurrence?.title ?? '')} width={480} {onclose}>
  {#if askingReply}
    <ScopePrompt
      title={m.replyTo}
      available={['thisOne', 'all']}
      onpick={(scope) => {
        const answer = askingReply
        askingReply = null
        if (answer) onreply?.(answer, scope)
      }}
      oncancel={() => (askingReply = null)}
    />
  {:else if asking}
    <ScopePrompt
      title={m.saveChangesTo}
      available={scopeChoices}
      onpick={pickScope}
      oncancel={() => (asking = null)}
    />
  {:else if readOnly}
    <!-- svelte-ignore a11y_no_noninteractive_element_interactions -->
    <div class="details" role="document" tabindex="-1" {onkeydown} {@attach focus}>
      <h2>{occurrence?.title}</h2>
      {#if occurrence?.cancelled}<p class="repeat-note">{m.cancelled}</p>{/if}
      {@render conflictNote()}
      {@render changesNote()}
      <p>
        {#if allDay}
          {allDayDates}
        {:else}
          {dayText(draft.start)}, {time(draft.start)}–{time(draft.end)}
        {/if}
      </p>
      {#if detail?.location}<p>{detail.location}</p>{/if}
      {#if (detail?.occurrence.categories ?? occurrence?.categories ?? []).length}
        <ul class="catlist" aria-label={m.categories}>
          {#each detail?.occurrence.categories ?? occurrence?.categories ?? [] as category (category)}
            <li class="chip">
              <span
                class="dot"
                style="--cat:{categoryColor(category) ?? 'var(--muted)'}"
                aria-hidden="true"
              ></span>
              {category}
            </li>
          {/each}
        </ul>
      {/if}
      {#if detail?.description}<p class="description">{detail.description}</p>{/if}
      {#if CLASS_ICON[shownClass]}
        <p class="muted">
          <span class="class-mark" aria-hidden="true">
            <Icon path={CLASS_ICON[shownClass]} size={14} />
          </span>
          {t().calendar.classes[shownClass]}
        </p>
      {/if}
      {#if shownTransparency === 'free'}
        <p class="repeat-note">{m.freeNote}</p>
      {/if}
      <p class="muted">{calendarName}</p>
      {#if detail && !calendarWritable}
        {#if detail.reminderPlan.length}
          <ul class="reminders-readonly" aria-label={m.reminders}>
            {#each detail.reminderPlan as reminder}
              <li class="pill chosen">
                {reminderLabel(reminder.minutes)}
                {#if reminder.fromCalendar}<span>{m.fromCalendar}</span>{/if}
              </li>
            {/each}
          </ul>
        {:else}
          <p class="muted">{m.noReminders}</p>
        {/if}
      {/if}
      {#if detail?.recurrence && detail.recurrence.kind !== 'none'}
        <p class="repeat-note">{m.repeats(detail.recurrence.summary)}</p>
      {/if}
      {#if detail?.organizer}
        <p class="muted">
          {m.organizedBy(personLabel(detail.organizer.name, detail.organizer.email))}
        </p>
      {/if}
      {#if detail?.attendees.length}
        <ul aria-label={m.attendees}>
          {#each detail.attendees as attendee (attendee.email)}
            <li>
              {attendee.name ?? attendee.email}{attendee.isMe ? ` (${m.you})` : ''}
              <span class="answer">{attendeeSummary(attendee)}</span>
            </li>
          {/each}
        </ul>
      {/if}
      {#if detail && occurrence?.isInvitation && myAttendee}
        <div class="reply" role="group" aria-label={m.reply}>
          {#each [{ partstat: 'accepted', key: 'a' }, { partstat: 'tentative', key: 'm' }, { partstat: 'declined', key: 'x' }] as const as answer (answer.partstat)}
            <button
              type="button"
              class={['pill', { chosen: myAttendee.partstat === answer.partstat }]}
              aria-pressed={myAttendee.partstat === answer.partstat}
              disabled={!replyable}
              onclick={() => sendReply(answer.partstat)}
            >
              {m.answers[answer.partstat]}<kbd>{answer.key}</kbd>
            </button>
          {/each}
          <!-- Always mounted, text only: a live region announces changes
               reliably, and a button inside it would not be its content. -->
          <span class="muted reply-state" role="status">
            {#if detail.replyState}
              {m.replyStates[detail.replyState]}
            {/if}
          </span>
          {#if detail.replyState === 'failed'}
            <button type="button" class="pill" disabled={!replyable} onclick={() => onretry?.()}>
              {t().common.retry}
            </button>
          {/if}
          {#if detail.failedReply}
            {const changeId = $derived(detail.failedReply)}
            <!-- Sends nothing, so it works where answering doesn't. -->
            <button
              type="button"
              class="pill"
              aria-disabled={settling}
              onclick={() => onsettle?.(changeId, 'discard')}
            >
              {m.discardChange}
            </button>
          {:else if detail.replyState === 'failed' && detail.occurrence.deliveryFailed}
            <button
              type="button"
              class="pill"
              onclick={(event) => {
                // The button goes away: keep the keyboard in the popover.
                event.currentTarget.closest<HTMLElement>('.details')?.focus()
                ondismissreply?.()
              }}
            >
              {t().calendar.changes.gotIt}
            </button>
          {/if}
          {#if replyBlocked}
            <p class="muted">{replyBlocked}</p>
          {/if}
        </div>
      {/if}
      <p>
        {occurrence ? readOnlyReason(occurrence, calendarGone) : ''}{!deletable
          ? '.'
          : occurrence?.unscheduled
            ? m.deleteUntold
            : occurrence?.isInvitation
              ? m.deleteInvitation
              : m.deleteMeeting}
      </p>
      {#if detail?.meetingUrl}
        <div class="actions" role="group" aria-label={m.meeting}>
          <button type="button" onclick={() => onmeeting?.('join')}>{m.join}</button>
          <button type="button" onclick={() => onmeeting?.('copy')}>{m.copy}</button>
        </div>
      {/if}
      {#if calendarWritable}
        <div class="reminders" role="group" aria-label={m.reminders}>
          {#each reminderChoices as minutes}
            <button
              type="button"
              class={['pill', { chosen: reminderOffsets.includes(minutes) }]}
              aria-pressed={reminderOffsets.includes(minutes)}
              onclick={() => toggleReminder(minutes)}
            >
              {reminderLabel(minutes)}
            </button>
          {/each}
        </div>
        <div class="actions">
          <button
            type="button"
            onclick={() =>
              onsave({
                fields: { reminders: reminderOffsets },
                calendarId,
                scope: 'all',
                allDay,
              })}
          >
            {m.saveReminders}
          </button>
        </div>
      {/if}
      {#if ontrack || deletable}
        <div class="actions">
          {#if deletable}
            <button type="button" class="delete" onclick={ondelete}>{t().common.delete}</button>
          {/if}
          {#if ontrack}{@render trackButton(ontrack)}{/if}
        </div>
      {/if}
    </div>
  {:else}
    <!-- svelte-ignore a11y_no_noninteractive_element_interactions -->
    <form
      onsubmit={(event) => {
        event.preventDefault()
        save()
      }}
      {onkeydown}
    >
      <input
        class="title"
        aria-label={m.title}
        placeholder={m.title}
        bind:value={title}
        oninput={() => refuse(null)}
        {@attach focusTitle}
        {@attach spellcheck}
      />
      {#if occurrence?.cancelled}<p class="repeat-note">{m.cancelled}</p>{/if}
      {@render conflictNote()}
      {#if canSwitchKind}
        <label class="all-day">
          <input
            type="checkbox"
            bind:checked={allDay}
            onchange={(event) => {
              clearReminderRefusal()
              if (!event.currentTarget.checked && wasAllDay && from === time(draft.start)) {
                // An All-day Event has no times of its own to restore.
                from = '09:00'
                to = '10:00'
                toDay = day
                alignedDay = day
              }
              // Offsets just chosen for one kind would fire at unintended
              // times on the other, so a new Event starts them over: back
              // to the Calendar's Default Reminder while untouched, none
              // once the user has chosen. An existing Event keeps its own,
              // labelled by when they fire.
              if (isNew) {
                reminderOffsets = remindersTouched ? [] : startingReminders(calendars, calendarId)
              }
              if (event.currentTarget.checked) {
                const end = endWall ? splitWall(endWall) : null
                endDay =
                  end && end.minutes === 0 && end.day > day
                    ? addDays(end.day, -1)
                    : (end?.day ?? day)
              }
            }}
          />
          {m.allDay}
        </label>
      {/if}
      {#if allDay}
        <p class="muted">{m.allDayOn(allDayDates)}</p>
        <label class="end-date">
          {m.endDate}
          <input type="date" bind:value={endDay} min={day} required />
        </label>
      {:else}
        <div class="when">
          <input
            type="date"
            aria-label={m.day}
            value={day}
            required
            oninput={(event) => setDay(event.currentTarget.value)}
          />
          <TimeField label={m.start} bind:value={from} onpick={(v) => pickedTime('start', v)} />
          <input type="date" aria-label={m.endDate} bind:value={toDay} min={day} required />
          <TimeField label={m.end} bind:value={to} onpick={(v) => pickedTime('end', v)} />
        </div>
        {#if startInstants.length === 2 && !(typeof occurrence?.start === 'object' && occurrence.start.zoneId === null)}
          <label class="pass">
            {m.startPass}
            <select aria-label={m.startPass} bind:value={startPass}>
              <option value={0}>{m.first}</option>
              <option value={1}>{m.second}</option>
            </select>
          </label>
        {/if}
        {#if endInstants.length === 2 && !(typeof occurrence?.end === 'object' && occurrence.end.zoneId === null)}
          <label class="pass">
            {m.endPass}
            <select aria-label={m.endPass} bind:value={endPass}>
              <option value={0}>{m.first}</option>
              <option value={1}>{m.second}</option>
            </select>
          </label>
        {/if}
        {#if occurrence?.foreignZone && detail?.originalZone}
          <p class="muted">{m.writtenIn(detail.originalZone)}</p>
        {/if}
      {/if}
      <div class="repeat">
        <div class="repeat-row">
          <span>{t().calendar.repeat.label}</span>
          {#if repeatFreq === 'custom'}
            <span>{t().calendar.repeat.custom}</span>
          {:else}
            <ListPicker
              label={t().calendar.repeat.label}
              choices={FREQ_CHOICES}
              bind:value={repeatFreq}
              onchange={onRepeatPicked}
            />
          {/if}
        </div>
        {#if repeatFreq === 'custom'}
          <p class="repeat-note">{customSummary}</p>
          <div class="actions">
            <button type="button" onclick={replaceCustom}>{t().calendar.repeat.replace}</button>
            <button type="button" onclick={removeCustom}>{t().common.remove}</button>
          </div>
        {:else if repeatFreq !== 'none'}
          {#if repeatFreq !== 'workdays'}
            <div class="repeat-row">
              <span>{t().calendar.repeat.every}</span>
              <input
                type="number"
                min="1"
                max="99"
                aria-label={t().calendar.repeat.interval}
                aria-invalid={repeatError === 'interval'}
                aria-describedby={repeatError === 'interval' ? errorId : undefined}
                bind:value={repeatInterval}
                oninput={() => (repeatTouched = true)}
              />
              <span>{t().calendar.repeat.unit(repeatFreq, repeatInterval)}</span>
            </div>
          {/if}
          {#if repeatFreq === 'weekly'}
            <div
              class="weekdays"
              role="group"
              aria-label={t().calendar.repeat.on}
              aria-describedby={weekdaysDescribedBy}
            >
              {#each WEEKDAYS as weekday (weekday.iso)}
                <button
                  type="button"
                  class={['pill', { chosen: pickedWeekdays?.includes(weekday.iso) ?? false }]}
                  aria-pressed={pickedWeekdays?.includes(weekday.iso) ?? false}
                  onclick={() => toggleWeekday(weekday.iso)}
                >
                  {weekday.short}
                </button>
              {/each}
            </div>
            {#if weekdayHint}
              <p id={weekdayDefaultId} class="repeat-note">
                {#if !occurrence?.isSeries}
                  {t().calendar.repeat.followsStart(weekdayName(startWeekday))}
                {:else if occurrence.isFirst}
                  {t().calendar.repeat.staysSeries(
                    weekdayNames(
                      effectiveWeekdays?.all ?? [shiftWeekday(startWeekday, pendingDayShift)],
                    ),
                  )}
                {:else if effectiveWeekdays}
                  {t().calendar.repeat.keepsSeries(
                    weekdayNames(effectiveWeekdays.all),
                    weekdayNames(effectiveWeekdays.thisAndFollowing),
                  )}
                {:else}
                  {t().calendar.repeat.usesOccurrence(
                    weekdayName(shiftWeekday(startWeekday, pendingDayShift)),
                  )}
                {/if}
              </p>
            {/if}
            {#if lastWeekdayKept}<p id={weekdayNoteId} class="repeat-note" role="status">
                {t().calendar.repeat.pickAnother}
              </p>{/if}
          {:else if repeatFreq === 'monthly' && startDayOfMonth > 28}
            <p class="repeat-note">{t().calendar.repeat.monthsSkipped}</p>
          {/if}
          <div class="repeat-row">
            <span>{t().calendar.repeat.ends}</span>
            <ListPicker
              label={t().calendar.repeat.ends}
              choices={END_CHOICES}
              bind:value={repeatEnd}
            />
            {#if repeatEnd === 'count'}
              <input
                type="number"
                min="1"
                max="999"
                aria-label={t().calendar.repeat.times}
                aria-invalid={repeatError === 'count'}
                aria-describedby={repeatError === 'count' ? errorId : undefined}
                bind:value={repeatCount}
                oninput={() => (repeatTouched = true)}
              />
            {:else if repeatEnd === 'until'}
              <input
                type="date"
                aria-label={t().calendar.repeat.until}
                min={repeatFrom ?? undefined}
                aria-invalid={repeatError === 'until'}
                aria-describedby={repeatError === 'until' ? errorId : undefined}
                bind:value={repeatUntil}
                oninput={() => (repeatTouched = true)}
              />
            {/if}
          </div>
        {/if}
      </div>
      <input
        aria-label={m.location}
        placeholder={m.location}
        bind:value={location}
        {@attach spellcheck}
      />
      <textarea
        aria-label={m.description}
        placeholder={m.description}
        rows="3"
        bind:value={description}
        {@attach spellcheck}></textarea>
      <div class="category-field">
        {#if categories.length}
          <ul class="catlist" aria-label={m.categories}>
            {#each categories as category (category)}
              <li class="chip">
                <span
                  class="dot"
                  style="--cat:{categoryColor(category) ?? 'var(--muted)'}"
                  aria-hidden="true"
                ></span>
                {category}
                <button
                  type="button"
                  class="remove"
                  aria-label={m.removeCategory(category)}
                  onclick={() => removeCategory(category)}
                >
                  ×
                </button>
              </li>
            {/each}
          </ul>
        {/if}
        <input
          aria-label={m.category}
          placeholder={m.category}
          role="combobox"
          autocomplete="off"
          aria-autocomplete="list"
          aria-expanded={categoryOpen && categoryChoices.length > 0}
          aria-controls={categoryOpen && categoryChoices.length ? categoryListId : undefined}
          aria-activedescendant={categoryActive >= 0 ? categoryOptionId(categoryActive) : undefined}
          bind:value={categoryInput}
          bind:this={categoryInputElement}
          oninput={() => {
            categoryOpen = true
            categoryActive = -1
          }}
          onfocus={() => (categoryOpen = true)}
          onkeydown={onCategoryKey}
          onblur={commitCategory}
        />
        {#if categoryOpen && categoryChoices.length}
          <ul
            id={categoryListId}
            class="suggestions"
            role="listbox"
            aria-label={m.categorySuggestions}
          >
            {#each categoryChoices as category, index (category)}
              <li
                id={categoryOptionId(index)}
                role="option"
                aria-selected={index === categoryActive}
                class={['chip', { active: index === categoryActive }]}
                onmouseenter={() => (categoryActive = index)}
                onmousedown={(event) => event.preventDefault()}
                onclick={() => addCategory(category)}
                onkeydown={() => {}}
              >
                <span
                  class="dot"
                  style="--cat:{categoryColor(category) ?? 'var(--muted)'}"
                  aria-hidden="true"
                ></span>
                {category}
              </li>
            {/each}
          </ul>
        {/if}
      </div>
      {#if canInvite}
        <div class="category-field">
          {#if attendees.length}
            <ul class="catlist" aria-label={m.attendees}>
              {#each attendees as attendee (attendee.address)}
                {const state = $derived(attendeeState(attendee.address))}
                <li class="chip">
                  {personLabel(attendee.name, attendee.address)}
                  {#if attendee.role === 'required' || attendee.role === 'optional'}
                    {#if schedules}
                      <button
                        type="button"
                        class={['pill', { chosen: attendee.role === 'optional' }]}
                        aria-pressed={attendee.role === 'optional'}
                        aria-label="{attendee.address}: {t().calendar.roleSwitch[attendee.role]}"
                        onclick={() => toggleAttendeeRole(attendee.address)}
                      >
                        {t().calendar.roleSwitch[attendee.role]}
                      </button>
                    {:else if attendee.role === 'optional'}
                      <span class="answer">{t().calendar.roles[attendee.role]}</span>
                    {/if}
                  {:else}
                    <span class="answer">{t().calendar.roles[attendee.role]}</span>
                  {/if}
                  {#if state}
                    <span class="answer">{attendeeStateSummary(state)}</span>
                  {/if}
                  {#if state?.delivery === 'failed' && onresend && !occurrence?.cancelled}
                    <button
                      type="button"
                      class="pill"
                      aria-label={m.retryInvitation(attendee.address)}
                      onclick={() => {
                        onresend(state.email)
                        // The button goes with the failure: keep the focus.
                        attendeeInputElement?.focus()
                      }}
                    >
                      {t().common.retry}
                    </button>
                  {/if}
                  <button
                    type="button"
                    class="remove"
                    aria-label={m.removeAttendee(attendee.address)}
                    onclick={() => removeAttendee(attendee.address)}
                  >
                    ×
                  </button>
                </li>
              {/each}
            </ul>
          {/if}
          <input
            aria-label={m.addAttendee}
            aria-invalid={repeatError === 'attendees'}
            aria-describedby={[
              repeatError === 'attendees' ? errorId : null,
              schedules ? null : 'no-scheduling',
            ]
              .filter(Boolean)
              .join(' ') || undefined}
            placeholder={m.addAttendeeExample}
            role="combobox"
            autocomplete="off"
            aria-autocomplete="list"
            aria-expanded={attendeeListed}
            aria-controls={attendeeListed ? attendeeListId : undefined}
            aria-activedescendant={attendeeIndex >= 0 ? attendeeOptionId(attendeeIndex) : undefined}
            aria-disabled={!schedules && !attendeeInput}
            readonly={!schedules && !attendeeInput}
            bind:value={attendeeInput}
            bind:this={attendeeInputElement}
            oninput={() => {
              refuse(null)
              attendeeOpen = true
              attendeeActive = null
            }}
            onfocus={() => {
              attendeeOpen = true
              attendeeFocuses += 1
            }}
            onblur={() => {
              attendeeOpen = false
              attendeeActive = null
            }}
            onkeydown={onAttendeeKey}
            {@attach focusAttendee}
          />
          {#if attendeeListed}
            <ul
              id={attendeeListId}
              class="suggestions people"
              role="listbox"
              aria-label={m.attendeeSuggestions}
            >
              {#each attendeeChoices as person, index (person.email)}
                <!-- Hovering highlights nothing: a resting pointer must not turn
                     Enter on a typed address into an Invitation to this row. -->
                <li
                  id={attendeeOptionId(index)}
                  role="option"
                  aria-selected={index === attendeeIndex}
                  class={['chip', { active: index === attendeeIndex }]}
                  onmousedown={(event) => event.preventDefault()}
                  onclick={() => pickAttendee(person)}
                  onkeydown={() => {}}
                >
                  {personLabel(person.name, person.email)}
                </li>
              {/each}
            </ul>
          {/if}
          {#if !schedules}
            <p id="no-scheduling" class="repeat-note">
              {m.cannotInvite}
            </p>
          {:else if !attendees.length && finding}
            <p class="repeat-note" role="status">{m.addToFind}</p>
          {:else if attendees.length && !allDay}
            <button
              type="button"
              class="pill"
              aria-expanded={finderShown}
              aria-controls={finderShown ? 'find-a-time' : undefined}
              onclick={() => {
                if (finderShown) {
                  closeFinder()
                  return
                }
                // An address still in the field is one of the attendees.
                if (commitAttendee()) {
                  finding = true
                  focusFinder = false
                }
              }}
            >
              {m.findTime}
            </button>
          {/if}
          {#if finderShown}
            <FreeBusyPanel
              {attendees}
              {calendarId}
              exclude={occurrence?.id ?? null}
              start="{day}T{from}"
              end={endWall}
              {zone}
              focusOnOpen={focusFinder}
              onclose={closeFinder}
              ontake={(nextStart, nextEnd) => {
                day = nextStart.slice(0, 10)
                // The Day field shifts the End date from this anchor: an
                // applied start is the new anchor.
                alignedDay = day
                from = nextStart.slice(11)
                toDay = nextEnd.slice(0, 10)
                to = nextEnd.slice(11)
                applied = { start: nextStart, end: nextEnd }
                closeFinder()
              }}
            />
          {/if}
        </div>
      {/if}
      <div class="class-field">
        <span>{m.class}</span>
        <ListPicker
          label={m.class}
          choices={EVENT_CLASSES.map((value) => ({ value, label: t().calendar.classes[value] }))}
          bind:value={eventClass}
        />
      </div>
      <div class="class-field">
        <span>{m.showAs}</span>
        <ListPicker
          label={m.showAs}
          choices={EVENT_TRANSPARENCIES.map((value) => ({
            value,
            label: t().calendar.transparency[value],
          }))}
          bind:value={eventTransparency}
        />
      </div>
      {#if detail?.meetingUrl}
        <div class="actions" role="group" aria-label={m.meeting}>
          <button type="button" onclick={() => onmeeting?.('join')}>{m.join}</button>
          <button type="button" onclick={() => onmeeting?.('copy')}>{m.copy}</button>
        </div>
      {/if}
      <div class="reminders" role="group" aria-label={m.reminders}>
        {#each reminderChoices as minutes}
          <button
            type="button"
            class={['pill', { chosen: reminderOffsets.includes(minutes) }]}
            aria-pressed={reminderOffsets.includes(minutes)}
            onclick={() => toggleReminder(minutes)}
          >
            {reminderLabel(minutes)}
          </button>
        {/each}
        {#if allDay}
          <AllDayReminderFields
            daysLabel={m.customReminderDays}
            timeLabel={m.customReminderTime}
            bind:days={customReminderDays}
            bind:time={customReminderTime}
            errorId={repeatError === 'reminder' ? errorId : undefined}
            onkeydown={onCustomReminderKey}
          />
        {:else}
          <input
            class="custom-reminder"
            type="number"
            min="0"
            aria-label={m.customReminderMinutes}
            aria-invalid={repeatError === 'reminder'}
            aria-describedby={repeatError === 'reminder' ? errorId : undefined}
            bind:value={customReminder}
            onkeydown={onCustomReminderKey}
          />
        {/if}
        <button type="button" class="pill" onclick={addCustomReminder}>{m.addCustom}</button>
      </div>
      <ListPicker
        label={t().common.calendar}
        choices={(isNew ? choices : moveChoices).map((calendar) => ({
          value: calendar.id,
          label: calendar.name,
          color: calendar.color,
        }))}
        bind:value={calendarId}
      />
      {#if staysPut && choices.some((calendar) => calendar.accountId === accountId && calendar.id !== occurrence?.id.calendarId)}
        <p class="repeat-note">
          {m.staysPut}
        </p>
      {/if}
      {#if error || saveError}<p id={errorId} class="error" role="alert">
          {errorText}
        </p>{/if}
      <div class="actions">
        {#if !isNew}
          <button type="button" class="delete" onclick={ondelete}>{t().common.delete}</button>
        {/if}
        {#if ontrack}{@render trackButton(ontrack)}{/if}
        <button type="submit" class="save">
          {isNew ? m.create : t().common.save}<kbd>Enter</kbd>
        </button>
      </div>
    </form>
  {/if}
</Popover>

<style>
  form,
  .details {
    display: flex;
    flex-direction: column;
    gap: 8px;
    outline: none;
  }
  /* Native text fields wear the shared field style (ADR 0013); this form
     adds its full width. The pass selects are out of that change's scope
     and keep their own dressing. */
  input,
  textarea {
    width: 100%;
    font-size: 13px;
  }
  select {
    box-sizing: border-box;
    width: 100%;
    padding: 6px 8px;
    border: 1px solid var(--muted);
    border-radius: 8px;
    background: transparent;
    color: var(--fg);
    font: inherit;
    font-size: 13px;
  }
  input.title {
    font-size: 15px;
    font-weight: 600;
  }
  .all-day {
    display: flex;
    align-items: center;
    gap: 8px;
  }
  .all-day input {
    width: auto;
    margin: 0;
    padding: 0;
  }
  .end-date {
    display: flex;
    align-items: center;
    gap: 8px;
    font-size: 13px;
    white-space: nowrap;
  }
  .when {
    display: grid;
    grid-template-columns: 1fr 1fr;
    gap: 6px;
    align-items: center;
  }
  .when input[type='date'] {
    grid-column: 1;
  }
  .when > :global(.time-field) {
    grid-column: 2;
  }
  h2 {
    margin: 0;
    font-size: 15px;
  }
  p,
  ul {
    margin: 0;
    font-size: 13px;
  }
  ul {
    padding-left: 16px;
  }
  .muted {
    color: var(--muted);
  }
  .description {
    white-space: pre-wrap;
    overflow-wrap: anywhere;
  }
  .category-field {
    display: flex;
    flex-direction: column;
    gap: 6px;
  }
  .class-field {
    display: flex;
    align-items: center;
    gap: 8px;
    font-size: 13px;
  }
  .class-field :global(.picker) {
    flex: 1;
  }
  /* Readable text, not secondary decoration: --muted misses AA on the
   * dark surface (ADR 0014). */
  .repeat-note {
    color: var(--fg);
    font-size: 12.5px;
  }
  .repeat {
    display: flex;
    flex-direction: column;
    gap: 6px;
  }
  .repeat-row {
    display: flex;
    align-items: center;
    gap: 8px;
    font-size: 13px;
  }
  .repeat-row :global(.picker) {
    flex: 1;
  }
  .repeat-row input[type='number'] {
    width: 5rem;
  }
  .repeat-row input[type='date'] {
    flex: 1;
    min-width: 0;
  }
  .weekdays {
    display: flex;
    flex-wrap: wrap;
    gap: 4px;
  }
  .catlist {
    display: flex;
    flex-wrap: wrap;
    gap: 4px;
    margin: 0;
    padding: 0;
    list-style: none;
  }
  .chip {
    display: inline-flex;
    align-items: center;
    gap: 4px;
    max-width: 100%;
    min-width: 0;
    overflow-wrap: anywhere;
    border: 1px solid var(--line2);
    border-radius: 999px;
    padding: 2px 7px;
    font-size: 12px;
  }
  .answer {
    color: var(--fg);
  }
  /* Out of the column while empty, so it adds no gap. */
  .conflict-note:not(:has(p)),
  .changes-note:not(:has(p)) {
    position: absolute;
  }
  .changes-note > div {
    border-left: 3px solid var(--accent);
    padding-left: 8px;
    font-size: 12.5px;
  }
  .conflict-note p {
    border-left: 3px solid var(--danger);
    padding-left: 8px;
    font-size: 12.5px;
  }
  .reply button[aria-disabled='true'],
  .actions button[aria-disabled='true'] {
    /* 0.75 keeps it AA (ADR 0014). */
    opacity: 0.75;
    cursor: default;
  }
  /* Known Categories or people offered under the input, in the chips' own language;
   * the arrow-highlighted one takes the accent. */
  .suggestions {
    display: flex;
    flex-wrap: wrap;
    gap: 4px;
    max-height: 120px;
    overflow-y: auto;
    margin: 0;
    padding: 0;
    list-style: none;
  }
  .suggestions .chip {
    min-height: 24px;
    cursor: pointer;
    /* Only these chips are clickable: the border identifies the control, so
     * ADR 0014 wants 3:1. Static category tags keep the decorative --line2. */
    border-color: var(--muted);
  }
  /* Border only: the tint marks the row Enter takes, and hovering picks none. */
  .people .chip:hover {
    border-color: var(--accent);
  }
  .suggestions .chip.active {
    border-color: var(--accent);
    background: color-mix(in srgb, var(--accent) 14%, transparent);
  }
  .dot {
    flex: 0 0 7px;
    width: 7px;
    height: 7px;
    border-radius: 50%;
    background: var(--cat);
  }
  .chip .remove {
    display: inline-flex;
    align-items: center;
    justify-content: center;
    min-width: 24px;
    min-height: 24px;
    padding: 0;
    border: 0;
    border-radius: 999px;
    background: transparent;
    color: var(--muted);
    font: inherit;
    line-height: 1;
    cursor: pointer;
  }
  .chip .remove:focus-visible {
    outline: 2px solid var(--accent);
    outline-offset: 1px;
    border-radius: 4px;
  }
  .reply {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: 6px;
  }
  .reply-state {
    display: inline-flex;
    align-items: center;
    gap: 6px;
  }
  .reminders,
  .reminders-readonly {
    display: flex;
    flex-wrap: wrap;
    gap: 4px;
  }
  .reminders-readonly {
    margin: 0;
    padding: 0;
    list-style: none;
  }
  /* Listed, not offered: the shared pill cursor would promise a click. */
  .reminders-readonly .pill {
    cursor: default;
  }
  .custom-reminder {
    width: 5rem;
  }
  .error {
    color: var(--danger);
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
  .delete {
    margin-right: auto;
  }
  .save {
    background: color-mix(in srgb, var(--accent) 18%, transparent) !important;
  }
  kbd {
    margin-left: 6px;
    font: 500 10px var(--font);
    color: var(--muted);
  }
</style>
