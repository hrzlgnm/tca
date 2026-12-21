// Copyright 2026 hrzlgnm
// SPDX-License-Identifier: MIT

// Typed wrappers over the core's Tauri commands (ADR 0007).

import { invoke } from '@tauri-apps/api/core'
import { listen } from '@tauri-apps/api/event'

export interface SetupForm {
  address: string
  username: string
  advancedUrl: string | null
}

export interface Preview {
  url: string
  via: 'wellKnown' | 'input' | 'knownProvider' | 'advanced'
}

export interface Added {
  id: number
  url: string
  calendars: string[]
}

export interface Account {
  id: number
  emailAddress: string
  url: string
  username: string
  calendars: number
  needsLogin: boolean
  unsyncedChanges: number
}

export const previewAccountSetup = (form: SetupForm) =>
  invoke<Preview>('preview_account_setup', { form })
/** `url` is the one the preview showed: add logs in there, never elsewhere. */
export const addAccount = (form: SetupForm, url: string, password: string) =>
  invoke<Added>('add_account', { form, url, password })
export const listAccounts = () => invoke<Account[]>('list_accounts')
export const logInAgain = (id: number, password: string) =>
  invoke<null>('log_in_again', { id, password })
export const removeAccount = (id: number) => invoke<null>('remove_account', { id })

/** What a Subscription follows: an iCalendar feed or a public CalDAV
 * collection. */
export type SubscriptionKind = 'feed' | 'caldav'

/** A Subscription kind in words, as the UI names it. */
export const SUBSCRIPTION_KIND_LABELS: Record<SubscriptionKind, string> = {
  feed: 'iCalendar feed',
  caldav: 'Public CalDAV calendar',
}

/** What a pasted URL turned out to be, before anything is saved. */
export interface SubscriptionPreview {
  /** The normalized URL that becomes the Subscription's identity. */
  url: string
  kind: SubscriptionKind
  /** The name the source publishes, or one made from the URL. */
  name: string
  /** A feed's Event count; `null` for a CalDAV collection. */
  events: number | null
}

export interface SubscriptionAdded {
  calendarId: number
  kind: SubscriptionKind
  name: string
}

/** Says what a URL is (feed or CalDAV, name, Event count); saves nothing. */
export const previewSubscription = (url: string) =>
  invoke<SubscriptionPreview>('preview_subscription', { url })
/** Re-checks the URL and saves the Subscription; a blank name keeps the source's. */
export const addSubscription = (url: string, name: string | null) =>
  invoke<SubscriptionAdded>('add_subscription', { url, name })
/** Removes a Subscription with its Calendar and Events. */
export const removeSubscription = (calendarId: number) =>
  invoke<null>('remove_subscription', { calendarId })
/** Retry: queues a refresh; the outcome arrives as `calendarChanged`. */
export const refreshSubscription = (calendarId: number) =>
  invoke<null>('refresh_subscription', { calendarId })

/** The connected Clockodo Time tracker; never its API key. */
export interface TimeTrackerStatus {
  email: string
  userName: string
  needsLogin: boolean
  /** The edit lock's first editable day (`YYYY-MM-DD`), when known. */
  editLock: string | null
}

export const getClockodoStatus = () => invoke<TimeTrackerStatus | null>('get_clockodo_status')
/** Connects, or logs a tracker that needs login in again. */
export const connectClockodo = (email: string, apiKey: string) =>
  invoke<TimeTrackerStatus>('connect_clockodo', { email, apiKey })
export const disconnectClockodo = () => invoke<null>('disconnect_clockodo')
/** Reads the range's Time entries from Clockodo into the cache;
 * `timeEntriesChanged` follows when they changed. */
export const refreshTimeEntries = (fromDate: string, toDate: string, displayZone: string) =>
  invoke<null>('refresh_time_entries', { fromDate, toDate, displayZone })
export const getTimeCustomerColors = () =>
  invoke<TimeCustomerColorView[]>('get_time_customer_colors')
export const setTimeCustomerColor = (customerId: number, colorCode: number | null) =>
  invoke<null>('set_time_customer_color', { customerId, colorCode })

/** A known Clockodo customer and its local/effective color settings. */
export interface TimeCustomerColorView {
  customerId: number
  customer: string
  clockodoColor: number | null
  overrideColor: number | null
  colorCode: number | null
}

/** A customer, project or subproject to book on. `serviceAssignments`
 * lists the services allowed there; empty allows every service. */
export interface PickCustomer {
  id: number
  name: string
  billableDefault: boolean
  serviceAssignments: number[]
}
export interface PickProject extends PickCustomer {
  customerId: number
}
export interface PickSubproject extends PickCustomer {
  projectId: number
}
export interface PickService {
  id: number
  name: string
}
/** What the user may book on now, fresh from Clockodo. */
export interface Pickers {
  customers: PickCustomer[]
  projects: PickProject[]
  subprojects: PickSubproject[]
  services: PickService[]
}

/** A saved customer default, with its last-known name if no longer offered. */
export interface CustomerBookingPreference {
  customerId: number
  customer: string
  projectDefaultSet: boolean
  projectId: number | null
  project: string | null
  serviceId: number | null
  service: string | null
  hiddenFromPicker: boolean
}

export const getCustomerBookingPreferences = () =>
  invoke<CustomerBookingPreference[]>('get_customer_booking_preferences')
export const setCustomerBookingProjectDefault = (customerId: number, projectId: number | null) =>
  invoke<null>('set_customer_booking_project_default', { customerId, projectId })
export const clearCustomerBookingProjectDefault = (customerId: number) =>
  invoke<null>('clear_customer_booking_project_default', { customerId })
export const setCustomerBookingServiceDefault = (customerId: number, serviceId: number) =>
  invoke<null>('set_customer_booking_service_default', { customerId, serviceId })
export const clearCustomerBookingServiceDefault = (customerId: number) =>
  invoke<null>('clear_customer_booking_service_default', { customerId })
export const setCustomerHiddenFromPicker = (customerId: number, hiddenFromPicker: boolean) =>
  invoke<null>('set_customer_hidden_from_picker', { customerId, hiddenFromPicker })

/** What to book on: the ids a Tracking mapping stores. `billable` is asked
 * for; Clockodo may decide otherwise. */
export interface Choice {
  customerId: number
  projectId: number | null
  subprojectId: number | null
  serviceId: number
  billable: boolean
}

/** The Tracking mapping of an Event's Leading Category, for the connected
 * Clockodo login, with its names as last booked. */
export interface Suggestion {
  choice: Choice
  customer: string
  project: string | null
  subproject: string | null
  service: string
}

export interface Booking {
  /** The Leading Category of the Trackable Event booked from (ADR 0020);
   * null for an Event without one, and for a manual Time entry booked
   * without an Event (#126). */
  category: string | null
  choice: Choice
  /** RFC 3339 instants. */
  start: string
  end: string
  text: string
  /** The Display zone: lock and single-day days are the user's (#126 review). */
  zone: string
}

/** The Time entry Clockodo stored, billable as it decided. */
export interface Booked {
  entry: TimeEntryView
}

/** These reject with an ApiError. */
export const getClockodoPickers = () => invoke<Pickers>('get_clockodo_pickers')
/** The customer list for a new booking, excluding Customers hidden from it locally. */
export const getClockodoBookingPickers = () => invoke<Pickers>('get_clockodo_booking_pickers')
export const getTrackingSuggestion = (category: string) =>
  invoke<Suggestion | null>('get_tracking_suggestion', { category })
/** The most recent successful booking's choice (#126); null before the first. */
export const getLastUsedChoice = () => invoke<Choice | null>('get_last_used_choice')
/** Books once; `timeEntriesChanged` follows. */
export const bookTracking = (booking: Booking) => invoke<Booked>('book_tracking', { booking })
/** Replaces a Time entry's fields (#126); `timeEntriesChanged` follows every attempt. */
export const updateTimeEntry = (edit: EntryEdit) => invoke<Booked>('update_time_entry', { edit })
/** Deletes a Time entry being edited (#126); `timeEntriesChanged` follows. */
export const deleteTimeEntry = (entryId: number, zone: string) =>
  invoke<null>('delete_time_entry', { entryId, zone })

/** An Absence's approval status, as the Time tracker assigned it (#128). */
export type AbsenceStatus = 'enquired' | 'approved' | 'declined' | 'approvalCancelled' | 'cancelled'

/** An Absence in the lane (#128): plain calendar dates for the signed-in
 * login. `endDate` is the resolved end — the start date for a single day. */
export interface AbsenceView {
  id: number
  startDate: string
  endDate: string
  /** Clockodo's fixed AbsenceType enum (1–15). */
  absenceType: number
  status: AbsenceStatus
  halfDay: boolean
  /** The overtime-reduction hours, for the hour-based type only. */
  countHours?: number | null
  sickNote?: boolean | null
  /** The private note: only the user and absence admins see it. */
  note?: string | null
  /** The note co-workers see. */
  publicNote?: string | null
  /** Working days the Absence covers, as the tracker counts them. */
  countDays?: number | null
}

/** One Absence booking (#128): for the signed-in login only. `endDate`
 * omitted means a single day; no approval status is ever sent. */
export interface AbsenceBooking {
  absenceType: number
  startDate: string
  endDate?: string | null
  halfDay: boolean
  countHours?: number | null
  sickNote: boolean
  /** The private note: only the user and absence admins see it. */
  note: string
  /** The note co-workers see. */
  publicNote: string
  /** The Clockodo login the form opened under: a reconnect refuses, not
   * redirects, the booking. */
  expectedLogin: string | null
}

/** Books one Absence; `timeEntriesChanged` follows. */
export const bookAbsence = (booking: AbsenceBooking) =>
  invoke<AbsenceView>('book_absence', { booking })

// ── Calendar contract (ADR 0007) ─────────────────────────────────────────
// Mirrors `tca_core::contract`. The core applies every mutation; events
// carry scope only, and the UI re-pulls what it shows after each.

/** Addresses one Occurrence. `recurrenceId` is `null` for a one-off Event,
 * and in `MutationResult.removed` for every Occurrence of the Event. */
export interface OccurrenceId {
  calendarId: number
  uid: string
  recurrenceId: string | null
}

export type Scope = 'thisOne' | 'thisAndFollowing' | 'all'

/** A timed value on the wall clock it was written on. `zoneId` names that
 * clock as the Event writes it (`null` for Floating time): a label, not
 * always an IANA name, so place times with `instantUtc` (RFC 3339 in UTC),
 * never by handing `zoneId` to `Intl`. */
export interface ZonedTime {
  local: string
  zoneId: string | null
  instantUtc: string
}

/** Timed, or a `YYYY-MM-DD` date for an All-day Event (end exclusive). */
export type Moment = ZonedTime | string

/** An Event's class: `public` unless the Event says otherwise.
 * An unknown server value reads as `confidential`. */
export type EventClass = 'public' | 'private' | 'confidential'

export interface OccurrenceView {
  id: OccurrenceId
  title: string
  /** Its description, when it has one: the week card shows it directly. */
  description: string | null
  /** Its Categories, in written order: the week card shows them as dots. */
  categories: string[]
  /** Its effective class: its own, else the Series', else public. */
  class: EventClass
  allDay: boolean
  start: Moment
  end: Moment
  isSeries: boolean
  isFirst: boolean
  isOverride: boolean
  isInvitation: boolean
  foreignZone: boolean
  /** Its Calendar is read-only or gone, or only a Reply may change it. */
  readOnly: boolean
  /** The read-only cause is a Read-only Calendar. */
  calendarReadOnly: boolean
  /** The read-only cause is a Disabled (dormant) Calendar. */
  calendarDisabled: boolean
  /** An Invitation the user declined: not planned time. */
  declined: boolean
  pending: boolean
  conflict: boolean
}

/** Dates are in the Display zone, both ends included, at most 366 days. */
export interface RangeQuery {
  fromDate: string
  toDate: string
  /** Empty means none. */
  calendarIds: number[]
  displayZone: string
  includeTimeEntries: boolean
}

/** A Time entry in the lane, read-only, clipped to the range asked for.
 * `start` and `end` are RFC 3339 in UTC. */
export interface TimeEntryView {
  id: number
  start: string
  end: string
  customer: string
  project: string | null
  service: string
  text: string | null
  billable: boolean
  /** The shown range cut this entry's span: its start/end are clipped
   * and it must never be edited from them (#126 review). */
  clipped: boolean
  /** The ids it was booked with (#126), when Clockodo listed them. */
  customerId: number | null
  projectId: number | null
  subprojectId: number | null
  serviceId: number | null
  /** The customer's local override or Clockodo color; absent when unknown. */
  colorCode?: number | null
}

/** A Time entry version without the range-specific clipping flag. */
export type TimeEntrySnapshot = Omit<TimeEntryView, 'clipped' | 'colorCode'>

export const timeEntrySnapshot = (entry: TimeEntryView): TimeEntrySnapshot => ({
  id: entry.id,
  start: entry.start,
  end: entry.end,
  customer: entry.customer,
  project: entry.project,
  service: entry.service,
  text: entry.text,
  billable: entry.billable,
  customerId: entry.customerId,
  projectId: entry.projectId,
  subprojectId: entry.subprojectId,
  serviceId: entry.serviceId,
})

/** One edit to a Time entry (#126): its expected version and new fields, no Occurrence. */
export interface EntryEdit {
  entryId: number
  expected: TimeEntrySnapshot
  choice: Choice
  start: string
  end: string
  text: string
  zone: string
}

export interface RangeView {
  occurrences: OccurrenceView[]
  /** Left out when `includeTimeEntries` was false. */
  timeEntries?: TimeEntryView[]
  /** The signed-in login's Absences (#128); left out like the Time entries. */
  absences?: AbsenceView[]
}

export type Partstat =
  'needsAction' | 'accepted' | 'declined' | 'tentative' | 'delegated' | 'unknown'

export type ReplyState = 'pending' | 'sent' | 'failed'

export interface PersonView {
  email: string
  name: string | null
}

export interface AttendeeView extends PersonView {
  partstat: Partstat
  isMe: boolean
}

/** The simple repeat rule the popover edits. The core writes the RRULE. */
export interface Recurrence {
  freq: RecurrenceFrequency
  /** Every how many periods, 1 to 99. */
  interval: number
  /** Weekly only: ISO weekdays, 1 = Monday to 7 = Sunday. Absent repeats
   * on the start's weekday. */
  weekdays?: number[]
  end: RecurrenceEnd
}

export type RecurrenceFrequency = 'daily' | 'weekly' | 'monthly' | 'yearly'

export type RecurrenceEnd =
  | { kind: 'never' }
  | { kind: 'count'; count: number }
  /** The last day, inclusive, `YYYY-MM-DD`. */
  | { kind: 'until'; date: string }

/** A repeat change an edit sends: set a rule, or remove them all. */
export type RecurrenceChange = { action: 'set'; rule: Recurrence } | { action: 'remove' }

/** How an Event repeats, as the popover reads it back. */
export interface RecurrenceView {
  /** Which of the three shapes the repeat takes. */
  kind: RecurrenceKind
  /** The structured rule when the editor can represent it, else null. */
  rule: Recurrence | null
  /** A human sentence for whatever the Event writes. */
  summary: string
  /** The days a weekly save resolves an untouched weekday list to, per
   * Edit scope; null only without a start. */
  effectiveWeekdays: EffectiveWeekdays | null
}

/** The three shapes a repeat reads as. */
export type RecurrenceKind = 'none' | 'editable' | 'custom'

/** The days a weekly save with no weekday list resolves to, per Edit scope. */
export interface EffectiveWeekdays {
  /** Scope "all": the rule's named weekdays, else the Primary start's day. */
  all: number[]
  /** Scope "this and following": the rule's named weekdays, else this
   * Occurrence's day. */
  thisAndFollowing: number[]
}

export interface OccurrenceDetail {
  occurrence: OccurrenceView
  calendarName: string
  location: string | null
  description: string | null
  originalZone: string | null
  organizer: PersonView | null
  attendees: AttendeeView[]
  replyState: ReplyState | null
  /** Whether a Reply can be delivered: the server schedules, and the
   * Invitation doesn't ask the client to send it. */
  replySupported: boolean
  reminders?: number[]
  /** The Reminders that will fire for this Occurrence, already resolved by
   * the core: the Event's own, or its Read-only Calendar's. */
  reminderPlan: PlannedReminder[]
  recurrence: RecurrenceView
  meetingUrl?: string | null
}

/** One Reminder in an Occurrence's plan. */
export interface PlannedReminder {
  /** Minutes before the start, or relative to an All-day Occurrence's midnight. */
  minutes: number
  /** It comes from the Calendar, not the Event's own VALARM. */
  fromCalendar: boolean
}

export interface MutationResult {
  upserted: OccurrenceView[]
  removed: OccurrenceId[]
}

/** The Subscription a Calendar belongs to. */
export interface SubscriptionView {
  /** The normalized URL, its identity. */
  url: string
  kind: SubscriptionKind
  /** When a refresh last succeeded (RFC 3339), if ever. */
  lastRefresh: string | null
  /** Why the last refresh failed, naming the host; `null` after a success. */
  lastError: string | null
}

export interface CalendarView {
  id: number
  /** The owning Account; `null` for a Subscription's Calendar. */
  accountId: number | null
  /** The owning Subscription; `null` (or absent) for an Account's Calendar. */
  subscription?: SubscriptionView | null
  /** The name to show everywhere: the Display name when set, else the server name. */
  name: string
  /** The server-given name, for when the two differ. */
  serverName: string
  /** The locally set Display name, or `null` to show the server name. */
  displayNameOverride: string | null
  /** The Reminder offset new Events start with, in minutes before the
   * start; `null` means no default. A local preference, never on the server. */
  defaultReminder: number | null
  /** A Read-only Calendar's own Reminder for timed Events, minutes before
   * the start; `null` is off. Kept locally, never written to the source. */
  calendarReminderTimed: number | null
  /** Its own Reminder for All-day Events, minutes from the midnight start. */
  calendarReminderAllDay: number | null
  /** Its Events ignore the source's own Reminders. */
  sourceRemindersSilenced: boolean
  gone: boolean
  /** Switched off: dormant, with Events and unsynced changes held. */
  disabled: boolean
  /** The server grants no write to it. */
  readOnly: boolean
  /** The Calendar's stored colour, one of the picker's swatches. */
  color: string
  /** Hidden from the week view; a display preference only. */
  hidden: boolean
  /** The one default Calendar for new Events, across Accounts. */
  isDefault: boolean
}

export interface PendingChangeView {
  changeId: number
  occurrenceId: OccurrenceId | null
  kind: 'create' | 'retitle' | 'edit' | 'reply' | 'delete' | 'split' | 'unknown'
  state: 'pending' | 'conflict' | 'reverted'
  conflictReason: string | null
  title: string | null
  attempts: number
}

export interface AccountStatus {
  accountId: number
  emailAddress: string
  needsLogin: boolean
  pending: number
  conflicts: number
  reverted: number
}

export interface SyncStatus {
  pending: number
  conflicts: number
  accounts: AccountStatus[]
}

export type ErrorKind =
  | 'validation'
  | 'notFound'
  | 'readOnly'
  | 'needsLogin'
  | 'network'
  | 'doubleBooking'
  | 'staleMapping'
  | 'alreadySynced'
  | 'bookingUncertain'
  | 'internal'

/** The form field a validation refusal is about, as the core marks it. */
export type ErrorField = 'interval' | 'weekdays' | 'count' | 'until'

const ERROR_FIELDS: readonly ErrorField[] = ['interval', 'weekdays', 'count', 'until']

/** What a failed command rejects with: one closed union for every command. */
export interface ApiError {
  kind: ErrorKind
  message: string
  /** The form field a validation refusal is about, when it names one. */
  field?: ErrorField
  /** What discovery tried before giving up: its presence opens Advanced. */
  tried?: string[]
}

/** A rejected command's ApiError, or one made from whatever else was
 * thrown. The kind is passed through as the core sent it (it owns the
 * vocabulary); a field outside the enum is dropped, and the optional
 * specifics only survive when present. */
export function apiError(err: unknown): ApiError {
  if (err && typeof err === 'object' && 'kind' in err && 'message' in err) {
    const { kind, message, field, tried } = err as Record<string, unknown>
    const error: ApiError = { kind: kind as ErrorKind, message: String(message) }
    if (ERROR_FIELDS.includes(field as ErrorField)) error.field = field as ErrorField
    if (Array.isArray(tried)) error.tried = tried.map(String)
    return error
  }
  return { kind: 'internal', message: String(err) }
}

/** The system zone, passed with every query: travel needs no cache bust. */
export const displayZone = () => Intl.DateTimeFormat().resolvedOptions().timeZone

/**
 * The Calendar colour presets (#144), in assignment order, named for people
 * who can't tell the swatches apart by sight alone. Any opaque `#rrggbb` hex
 * is a valid stored colour (#279); the hex values mirror the core's
 * `CALENDAR_COLORS` and its backfill migration; keep in sync.
 */
export const CALENDAR_COLORS = [
  { name: 'Violet', hex: '#6e56cf' },
  { name: 'Blue', hex: '#0b8fd6' },
  { name: 'Green', hex: '#12a37f' },
  { name: 'Amber', hex: '#d98a0b' },
  { name: 'Red', hex: '#d9473f' },
  { name: 'Pink', hex: '#d63f8c' },
  { name: 'Slate', hex: '#5a7d8f' },
]

/** A Category's local display colour, from the store (never the server). */
export interface CategoryColorView {
  name: string
  color: string
}

export const getCategoryColors = () => invoke<CategoryColorView[]>('get_category_colors')
/** Distinct Categories on stored Events, sorted case-insensitively. */
export const listKnownCategories = () => invoke<string[]>('list_known_categories')
/** Sets a Category's colour, or clears it with `null`. */
export const setCategoryColor = (name: string, color: string | null) =>
  invoke<null>('set_category_color', { name, color })

export const listCalendars = () => invoke<CalendarView[]>('list_calendars')
export const setCalendarColor = (calendarId: number, color: string) =>
  invoke<null>('set_calendar_color', { calendarId, color })
export const setCalendarHidden = (calendarId: number, hidden: boolean) =>
  invoke<null>('set_calendar_hidden', { calendarId, hidden })
/** Marks one Calendar as the default for new Events, replacing any previous one. */
export const setCalendarDefault = (calendarId: number) =>
  invoke<null>('set_calendar_default', { calendarId })
export const setCalendarDisabled = (calendarId: number, disabled: boolean) =>
  invoke<null>('set_calendar_disabled', { calendarId, disabled })
export const setCalendarDisplayName = (calendarId: number, displayName: string) =>
  invoke<null>('set_calendar_display_name', { calendarId, displayName })
/** Sets the Reminder offset new Events in a Calendar start with, or clears it with `null`. */
export const setCalendarDefaultReminder = (calendarId: number, defaultReminder: number | null) =>
  invoke<null>('set_calendar_default_reminder', { calendarId, defaultReminder })
/** Sets a Read-only Calendar's own Reminders (or turns each off with
 * `null`), and whether the source's own Reminders are silenced. */
export const setCalendarReminder = (
  calendarId: number,
  timed: number | null,
  allDay: number | null,
  silenced: boolean,
) => invoke<null>('set_calendar_reminder', { calendarId, timed, allDay, silenced })
export const removeCalendar = (calendarId: number) =>
  invoke<null>('remove_calendar', { calendarId })
export const getRange = (query: RangeQuery) => invoke<RangeView>('get_range', { query })
export const getOccurrence = (id: OccurrenceId, zone = displayZone()) =>
  invoke<OccurrenceDetail>('get_occurrence', { id, displayZone: zone })
/** A wall-clock time in the Display zone, `YYYY-MM-DDTHH:MM`: what the
 * core reads an edit's times as. */
export type WallTime = string

/** What an edit sets; a field left out stays as it is. An empty
 * location or description removes it. */
export interface EventFields {
  /** Another Calendar of the same Account: move the whole Event there. */
  calendarId?: number
  title?: string
  location?: string
  description?: string
  /** The Event's Categories; an empty list removes the property. */
  categories?: string[]
  /** The Event's class; left out keeps it as it is. */
  class?: EventClass
  /** A wall-clock edit, or an exact zoned endpoint for repeated-hour times. */
  start?: WallTime | ZonedTime
  end?: WallTime | ZonedTime
  /** Relative Reminder offsets in minutes; negative or zero are before start. */
  reminders?: number[]
  /** Switches a single Event between timed and All-day, with both endpoints. */
  allDay?: boolean
  /** Sets or removes the repeat rule; left out keeps it as it is. */
  recurrence?: RecurrenceChange
}

export interface NewEvent {
  calendarId: number
  title: string
  location?: string
  description?: string
  categories?: string[]
  /** Its class; left out writes none (it reads as public). */
  class?: EventClass
  allDay?: boolean
  start: WallTime | ZonedTime
  end: WallTime | ZonedTime
  reminders?: number[]
  /** Makes the new Event repeat; left out creates a one-off. */
  recurrence?: Recurrence
}

export const createEvent = (event: NewEvent, zone = displayZone()) =>
  invoke<MutationResult>('create_event', { event, displayZone: zone })
export const updateEvent = (
  id: OccurrenceId,
  fields: EventFields,
  scope: Scope,
  zone = displayZone(),
) => invoke<MutationResult>('update_event', { id, fields, scope, displayZone: zone })
export const deleteEvent = (id: OccurrenceId, scope: Scope, zone = displayZone()) =>
  invoke<MutationResult>('delete_event', { id, scope, displayZone: zone })
export const replyEvent = (
  id: OccurrenceId,
  partstat: Partstat,
  scope: Scope,
  zone = displayZone(),
) => invoke<MutationResult>('reply_event', { id, partstat, scope, displayZone: zone })
/** Re-sends the failed Reply exactly as it was (or the stored answer). */
export const retryReply = (id: OccurrenceId, zone = displayZone()) =>
  invoke<MutationResult>('retry_reply', { id, displayZone: zone })
/** An `.ics` file the desktop opened, waiting for the import dialog. */
export interface OpenedIcs {
  name: string
  /** Its bytes, or null with `problem` saying why they could not be read. */
  bytes: number[] | null
  problem: string | null
}

/** One importable Event in a preview. */
export interface ImportPreviewEvent {
  uid: string
  /** Empty when the file has no summary. */
  summary: string
  allDay: boolean
  /** Whether its Primary repeats: a Series with its Overrides. */
  series: boolean
  /** `YYYY-MM-DD` all-day, else `YYYY-MM-DDTHH:MM` in the Display zone. */
  start: string
  end: string
}

/** Something a file held that an import leaves out, and why. */
export interface ImportSkipped {
  summary: string | null
  reason: string
}

/** What an `.ics` file holds, before anything is written. */
export interface ImportPreview {
  events: ImportPreviewEvent[]
  skipped: ImportSkipped[]
}

/** One Event an import queued. */
export interface ImportedEvent {
  uid: string
  summary: string
  href: string
}

/** What an import queued and what it left out. */
export interface ImportReport {
  imported: ImportedEvent[]
  skipped: ImportSkipped[]
}

/** Reads `.ics` bytes and answers what they would import, writing nothing. */
export const previewIcsImport = (content: number[], zone = displayZone()) =>
  invoke<ImportPreview>('preview_ics_import', { content, displayZone: zone })
/** Imports `.ics` bytes into one Calendar as Pending Creates. */
export const importIcs = (calendarId: number, content: number[], zone = displayZone()) =>
  invoke<ImportReport>('import_ics', { calendarId, content, displayZone: zone })
/** Drains the files the desktop opened since the last call. */
export const takeOpenedIcs = () => invoke<OpenedIcs[]>('take_opened_ics')
export const listPendingChanges = () => invoke<PendingChangeView[]>('list_pending_changes')
export const discardPendingChange = (changeId: number) =>
  invoke<null>('discard_pending_change', { changeId })
export const retryPendingChange = (changeId: number) =>
  invoke<null>('retry_pending_change', { changeId })
export const getSyncStatus = () => invoke<SyncStatus>('get_sync_status')
/** Queues a background sync of every Account; outcomes arrive as events. */
export const syncNow = () => invoke<null>('sync_now')
/** The live Sync activity snapshot (for a view mounting mid-sync). */
export const getSyncActivity = () => invoke<SyncActivity>('sync_activity')
/** Outcomes missed while the week view was not listening. */
export const getSyncOutcomes = () => invoke<SyncOutcome[]>('sync_outcomes')
/** Removes a live outcome from the replay queue. */
export const acknowledgeSyncOutcome = (id: number) =>
  invoke<null>('acknowledge_sync_outcome', { id })

/** Whether tca starts at login (into the tray). */
export const getAutostart = () => invoke<boolean>('get_autostart')
/** Turns starting at login on or off; resolves to the state now set. */
export const setAutostart = (enabled: boolean) => invoke<boolean>('set_autostart', { enabled })

export interface ReminderView {
  calendarId: number
  uid: string
  recurrenceId: string | null
  triggerAt: string
  title: string
  location: string | null
  meetingUrl: string | null
  startAt: string | null
  endAt: string | null
}

/** Whether the initial Reminder catch-up has been planned. Reads only the
 * runtime flag, never the store, so it can't block behind planning. */
export const startupRemindersReady = () => invoke<boolean>('startup_reminders_ready')
export const getDueReminders = (fromInstant: string, toInstant: string, zoneName: string) =>
  invoke<ReminderView[]>('get_due_reminders', {
    fromInstant,
    toInstant,
    zoneName,
  })
/** Snoozes a Reminder, in every Calendar holding its Event, by the
 * notification's rule: five minutes, never past the start of an Event
 * that has not started. */
export const snoozeReminder = (reminder: ReminderView) =>
  invoke<null>('snooze_reminder', {
    calendarId: reminder.calendarId,
    uid: reminder.uid,
    recurrenceId: reminder.recurrenceId,
    triggerAt: reminder.triggerAt,
    startAt: reminder.startAt,
  })
/** The Reminders a tapped summary notification covered (`openReminders`
 * names it); none once the app no longer keeps it. */
export const summaryReminders = (id: number) => invoke<ReminderView[]>('summary_reminders', { id })
/** The Reminders shown in the last day and not snoozed or dismissed since,
 * newest first: kept in the store, so still listed after a restart. */
export const recentReminders = (zoneName: string) =>
  invoke<ReminderView[]>('recent_reminders', { zoneName })
export const dismissReminder = (
  calendarId: number,
  uid: string,
  recurrenceId: string | null,
  triggerAt: string,
) =>
  invoke<null>('dismiss_reminder', {
    calendarId,
    uid,
    recurrenceId,
    triggerAt,
  })

/** A proposed replacement for a flagged span, as character indices. */
export interface SpellingSuggestion {
  start: number
  end: number
  replacement: string
}

/** The optional local model's suggestions for the text, or null when no
 * model is configured or it could not answer: the dictionary's stay then. */
export const checkSpelling = (text: string) =>
  invoke<SpellingSuggestion[] | null>('check_spelling', { text })

/** Whether a local spell-check model is configured (its endpoint and model
 * both set). Only the boolean: the settings themselves never reach the UI. */
export const spellModelEnabled = () => invoke<boolean>('spell_model_enabled')

/** The words of the string array at a dotted HOCON key in a picked file's
 * contents (ADR 0009 amendment). A refusal is a Failure to show in settings;
 * the file is parsed locally and never leaves the machine. */
export const importKnownWords = (contents: string, key: string) =>
  invoke<string[]>('import_known_words', { contents, key })

/** The core's events. Each says only what changed; re-pull after it. */
export const CoreEvent = {
  calendarChanged: 'calendarChanged',
  syncStatusChanged: 'syncStatusChanged',
  syncOutcome: 'syncOutcome',
  pendingChanged: 'pendingChanged',
  timeEntriesChanged: 'timeEntriesChanged',
  clockodoChanged: 'clockodoChanged',
  reminderFired: 'reminderFired',
  startupRemindersReady: 'startupRemindersReady',
  openOccurrence: 'openOccurrence',
  openReminders: 'openReminders',
  joinMeeting: 'joinMeeting',
  copyMeeting: 'copyMeeting',
  displayZoneChanged: 'displayZoneChanged',
  icsOpened: 'icsOpened',
} as const

export type CoreEventName = (typeof CoreEvent)[keyof typeof CoreEvent]

export interface CalendarSyncChange {
  calendarId: number
  name: string
  change: 'added' | 'renamed' | 'removed' | 'gone' | 'failed'
  message: string | null
}

export interface AccountSyncReport {
  account: number
  calendars: CalendarSyncChange[]
}

/** `syncStatusChanged`'s payload and `sync_activity`'s answer. */
export interface SyncActivity {
  /** Whether any Account worker is running, Account-level phases included. */
  active: boolean
  /** The Calendars with work in flight right now. */
  calendarIds: number[]
  /** Whether Time entries are being refreshed, for any range. */
  timeTracking: boolean
  /** Calendar work units known for the active sync; null while unknown. */
  planned: number | null
  /** How many planned units have finished. */
  completed: number
}

/** The idle Sync activity snapshot: the initial state and test mocks. */
export const idleSyncActivity: SyncActivity = {
  active: false,
  calendarIds: [],
  timeTracking: false,
  planned: null,
  completed: 0,
}

export interface SyncOutcome {
  /** Opaque, unique per emission; a live event and its queued copy share it. */
  id: number
  accounts: AccountSyncReport[]
}

export interface CalendarChanged {
  calendarIds: number[]
}

/** Listens for a core event; resolves to the function that stops it. */
export const onCoreEvent = <T = unknown>(name: CoreEventName, handle: (payload: T) => void) =>
  listen<T>(name, (event) => handle(event.payload))
