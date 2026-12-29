// Copyright 2026 hrzlgnm
// SPDX-License-Identifier: MIT

// One typed IPC fake for the frontend suites (#390): a dispatcher with
// defaults for the common reads, per-test overrides, recorded calls, event
// emission and a loud failure for anything left unconfigured.

import { emit } from '@tauri-apps/api/event'
import { clearMocks, mockIPC } from '@tauri-apps/api/mocks'
import {
  idleSyncActivity,
  type AbsenceView,
  type CalendarView,
  type CoreEventName,
  type NonbusinessDayView,
  type OccurrenceDetail,
  type OccurrenceId,
  type OccurrenceView,
  type RepeatParts,
  type RepeatSummary,
  type TargetHoursView,
  type TimeEntryView,
  type ZonedTime,
} from '../contract'

type Args = Record<string, unknown>

/** A command's answer, given its args. */
export type FakeHandler = (args: Args) => unknown

/** What a command answers: a value as-is, or a {@link FakeHandler} for its args. */
export type FakeOverrides = Record<string, unknown>

export interface FakeOptions {
  /** Commands still answered but kept out of `calls`, for mount-time reads. */
  ignore?: string[]
}

export interface FakeCore {
  /** Emits a core event to the app, as the backend would. */
  emit<T = unknown>(event: CoreEventName, payload?: T): Promise<void>
  /** Every [command, args] invoked so far, in order; one command's when
   * named. Without a command the live list is returned, so a suite can
   * capture it once and assert after acting. */
  calls(command?: string): [string, Args][]
  /** Undoes the IPC and event mocks. */
  close(): void
}

/** A timed moment on a wall clock: UTC by default, as the week tests write them. */
export const zoned = (instantUtc: string, zoneId: string | null = 'UTC'): ZonedTime => ({
  local: '',
  zoneId,
  instantUtc,
})

/** An Occurrence with every required field, its uid following its title. */
export function anOccurrence(overrides: Partial<OccurrenceView> = {}): OccurrenceView {
  const title = overrides.title ?? overrides.id?.uid ?? 'Event'
  return {
    id: { calendarId: 1, uid: title, recurrenceId: null },
    title,
    description: null,
    categories: [],
    class: 'public',
    transparency: 'busy',
    allDay: false,
    start: zoned('2026-12-14T09:00:00Z'),
    end: zoned('2026-12-14T10:00:00Z'),
    isSeries: false,
    isFirst: false,
    isOverride: false,
    isInvitation: false,
    foreignZone: false,
    readOnly: false,
    calendarReadOnly: false,
    calendarDisabled: false,
    declined: false,
    pending: false,
    cancelled: false,
    unscheduled: false,
    deliveryFailed: false,
    changed: false,
    conflict: false,
    ...overrides,
  }
}

/** How an Event repeats, by one rule; without one it doesn't. */
export const aRepeat = (
  rule?: Partial<RepeatParts>,
  overrides: Partial<RepeatSummary> = {},
): RepeatSummary => ({
  repeats: rule !== undefined,
  rules: rule
    ? [
        {
          kind: 'parts',
          unit: 'week',
          interval: 1,
          weekdays: [],
          monthDays: [],
          months: [],
          hours: [],
          minutes: [],
          seconds: [],
          yearDays: [],
          weeks: [],
          positions: [],
          scale: null,
          weekStart: null,
          invalidDates: null,
          count: null,
          until: null,
          ...rule,
        },
      ]
    : [],
  extraDates: 0,
  excludedDates: 0,
  clock: null,
  ...overrides,
})

/** The detail the popover reads for an Occurrence. */
export function aDetail(
  occurrence: OccurrenceView,
  overrides: Partial<OccurrenceDetail> = {},
): OccurrenceDetail {
  return {
    occurrence,
    calendarName: 'Work',
    location: null,
    description: null,
    originalZone: 'UTC',
    organizer: null,
    attendees: [],
    replyState: null,
    replySupported: false,
    reminders: [],
    reminderPlan: [],
    invitationChanges: [],
    recurrence: {
      kind: 'none',
      rule: null,
      summary: aRepeat(),
      effectiveWeekdays: null,
    },
    ...overrides,
  }
}

/** A Calendar with every required field, its server name following its name. */
export function aCalendar(overrides: Partial<CalendarView> = {}): CalendarView {
  const name = overrides.name ?? 'Work'
  return {
    id: 1,
    accountId: 1,
    name,
    serverName: name,
    displayNameOverride: null,
    defaultReminder: null,
    calendarReminderTimed: null,
    calendarReminderAllDay: null,
    sourceRemindersSilenced: false,
    gone: false,
    disabled: false,
    readOnly: false,
    schedules: true,
    color: '#6e56cf',
    hidden: false,
    isDefault: false,
    ...overrides,
  }
}

/** A Time entry in the lane. */
export function aTimeEntry(overrides: Partial<TimeEntryView> = {}): TimeEntryView {
  return {
    id: 1,
    start: '2026-12-14T08:00:00Z',
    end: '2026-12-14T09:00:00Z',
    customer: 'Acme',
    project: 'Website',
    service: 'Design',
    text: 'Mockups',
    billable: true,
    clipped: false,
    customerId: 1,
    projectId: 10,
    subprojectId: null,
    serviceId: 5,
    ...overrides,
  }
}

/** An Absence in the lane. */
export function anAbsence(overrides: Partial<AbsenceView> = {}): AbsenceView {
  return {
    id: 1,
    startDate: '2026-12-16',
    endDate: '2026-12-16',
    absenceType: 1,
    status: 'approved',
    halfDay: false,
    ...overrides,
  }
}

/** A Nonbusiness day in the lane. */
export function aNonbusinessDay(overrides: Partial<NonbusinessDayView> = {}): NonbusinessDayView {
  return { date: '2026-12-16', name: 'Founders Day', halfDay: false, ...overrides }
}

const pickers = () => ({ customers: [], projects: [], subprojects: [], services: [] })

/** The common read commands, answered as an empty store would. Fresh
 * answers per fake, so no two tests share a mutable default. */
const defaults = (): FakeOverrides => ({
  list_accounts: [],
  list_calendars: [],
  get_calendar_range: { occurrences: [] },
  get_free_busy: { attendees: [], own: [], from: '', to: '', unavailable: null },
  get_time_tracking_range: {
    timeEntries: [],
    absences: [],
    nonbusinessDays: [],
    targets: [],
  },
  sync_activity: { ...idleSyncActivity, calendarIds: [] },
  // As on an AUR install: no suite looks for updates unless it asks to.
  can_auto_update: false,
  restart_pending: false,
  restart: null,
  quit: null,
  get_autostart: false,
  get_reminder_sound: true,
  get_language: { preference: 'system', locale: 'en-GB' },
  get_category_colors: [],
  list_known_categories: [],
  list_attendee_suggestions: [],
  list_learned_contacts: [],
  sync_outcomes: [],
  take_opened_ics: [],
  acknowledge_sync_outcome: null,
  get_clockodo_status: null,
  refresh_time_entries: null,
  spell_model_enabled: false,
  check_spelling: null,
  startup_reminders_ready: true,
  get_app_version: '0.0.0',
  get_time_customer_colors: [],
  get_due_reminders: [],
  recent_reminders: [],
  summary_reminders: [],
  get_sync_status: { pending: 0, conflicts: 0, accounts: [] },
  list_pending_changes: [],
  get_undo_state: { undo: null, redo: null },
  get_last_used_choice: null,
  get_tracking_suggestion: null,
  get_customer_booking_preferences: [],
  get_clockodo_pickers: pickers,
  get_clockodo_booking_pickers: pickers,
  get_occurrence: (args: Args) => aDetail(anOccurrence({ id: args.id as OccurrenceId })),
  // Logging is cross-cutting: answered, but never part of what a test asserts.
  forward_frontend_log: null,
})

/** One week's data served to both domains' range reads. */
export function rangeReads(
  answer: (args: Args) => ServedRange | Promise<ServedRange>,
): FakeOverrides {
  return {
    get_calendar_range: async (args: Args) => {
      const { occurrences = [] } = await answer(args)
      return { occurrences }
    },
    get_time_tracking_range: async (args: Args) => {
      const {
        timeEntries = [],
        absences = [],
        nonbusinessDays = [],
        targets = [],
      } = await answer(args)
      return { timeEntries, absences, nonbusinessDays, targets }
    },
  }
}

interface ServedRange {
  occurrences?: OccurrenceView[]
  timeEntries?: TimeEntryView[]
  absences?: AbsenceView[]
  nonbusinessDays?: NonbusinessDayView[]
  targets?: TargetHoursView[]
}

/**
 * Fakes the core over IPC for one test: `overrides` win over the defaults,
 * and a command in neither fails loudly instead of answering undefined.
 */
export function fakeCore(overrides: FakeOverrides = {}, options: FakeOptions = {}): FakeCore {
  const calls: [string, Args][] = []
  // The log forwarder is answered but kept out of `calls` in every test: it
  // says nothing about the behaviour under test.
  const ignored = new Set(['forward_frontend_log', ...(options.ignore ?? [])])
  const handlers: FakeOverrides = { ...defaults(), ...overrides }
  mockIPC(
    (cmd, args) => {
      const input = (args ?? {}) as Args
      if (!ignored.has(cmd)) calls.push([cmd, input])
      if (!Object.hasOwn(handlers, cmd)) throw new Error(`unexpected command ${cmd}`)
      const handler = handlers[cmd]
      return typeof handler === 'function' ? (handler as FakeHandler)(input) : handler
    },
    { shouldMockEvents: true },
  )
  return {
    emit: (event, payload) => emit(event, payload),
    calls: (command) => (command === undefined ? calls : calls.filter(([cmd]) => cmd === command)),
    close: () => clearMocks(),
  }
}
