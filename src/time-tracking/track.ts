// Copyright 2026 hrzlgnm
// SPDX-License-Identifier: MIT

// Booking Time entries from Events (#44, decision #18): what the stepper
// offers at each step, and how the overlap warning and the booked toast
// read.

import type {
  Booked,
  Choice,
  CustomerBookingPreference,
  PickService,
  Pickers,
  TimeEntrySnapshot,
  TimeEntryView,
} from '../contract'

/** The fields of a Time entry the lane projects while Clockodo books it: a
 * snapshot but for the id, which the operation supplies. */
export type RequestedEntry = Omit<TimeEntrySnapshot, 'id'>

/** Which in-flight Time-entry write failed (#221), so only its own projection
 * settles: a booking by its operation key, a deletion by the entry's id.
 * `null` for a write that was never projected (an edit of an existing entry). */
export type PendingFailure =
  { kind: 'booking'; key: number } | { kind: 'deletion'; entryId: number } | null

/** What saving the tracking dialog does, by target kind: book a span
 * under a Category's Tracking mapping (`null` keeps none), book a manual
 * span from the last-used choice, or apply an existing Time entry
 * (`update` replaces it, `create` copies it; `reason` read-only). */
export type TrackTarget =
  | { kind: 'mapping'; span: { start: string; end: string }; category: string | null }
  | { kind: 'manual'; span: { start: string; end: string } }
  | {
      kind: 'entry'
      entry: TimeEntryView
      /** The entry snapshot used to detect concurrent edits (#126 review). */
      prior: TimeEntryView
      apply: 'update' | 'create'
      reason: string | null
    }
import { duration } from './lane'
import { wallAt } from '../shared/layout'

export type Step = 'customer' | 'project' | 'subproject' | 'service'

/** Which picker list a read wants: the full one an editor needs, or the one
 * new bookings get, with disabled Customers already filtered out by the
 * core. They are cached separately, never reconstructed from each other. */
export type PickerKind = 'full' | 'booking'

/** The tracking dialog's presentation read-cache (#243): the last
 * successful picker and preference answers for the current Time tracker
 * login, and the one in-flight read per list. It is never authoritative:
 * the core still decides what may be booked, and every answer is dropped
 * when the login, connection or Clockodo data behind it changes. */
export interface ChoiceCache {
  /** The cached answer, without reading; null until one succeeded. */
  cachedPickers(kind: PickerKind): Pickers | null
  cachedPreferences(): CustomerBookingPreference[] | null
  /** The cached answer or the one pending read; null once its login or
   * connection generation was replaced, so a stale answer is never shown. */
  readPickers(kind: PickerKind): Promise<Pickers | null>
  readPreferences(): Promise<CustomerBookingPreference[] | null>
  /** Drops every answer and in-flight read: their results are discarded. */
  invalidate(): void
}

export function createChoiceCache(loaders: {
  pickers(kind: PickerKind): Promise<Pickers>
  preferences(): Promise<CustomerBookingPreference[]>
}): ChoiceCache {
  let generation = 0
  let pickerAnswers: Partial<Record<PickerKind, Pickers>> = {}
  let preferenceAnswer: CustomerBookingPreference[] | null = null
  const pickerReads = new Map<PickerKind, Promise<Pickers | null>>()
  let preferenceRead: Promise<CustomerBookingPreference[] | null> | null = null

  const readPickers = (kind: PickerKind): Promise<Pickers | null> => {
    const answer = pickerAnswers[kind]
    if (answer) return Promise.resolve(answer)
    const pending = pickerReads.get(kind)
    if (pending) return pending
    const started = generation
    const read: Promise<Pickers | null> = (async () => {
      try {
        const fresh = await loaders.pickers(kind)
        if (started !== generation) return { retry: true as const }
        pickerAnswers = { ...pickerAnswers, [kind]: fresh }
        return { value: fresh }
      } catch (err) {
        if (started !== generation) return { retry: true as const }
        throw err
      }
    })()
      // A replaced generation's answer is discarded: ask again for what
      // the current one may show instead of leaving a dialog stuck. The
      // retry sits outside the catch, so its own failure reaches the dialog.
      .then((outcome) => ('retry' in outcome ? readPickers(kind) : outcome.value))
      .finally(() => {
        if (pickerReads.get(kind) === read) pickerReads.delete(kind)
      })
    pickerReads.set(kind, read)
    return read
  }
  const readPreferences = (): Promise<CustomerBookingPreference[] | null> => {
    if (preferenceAnswer) return Promise.resolve(preferenceAnswer)
    if (preferenceRead) return preferenceRead
    const started = generation
    const read: Promise<CustomerBookingPreference[] | null> = (async () => {
      try {
        const fresh = await loaders.preferences()
        if (started !== generation) return { retry: true as const }
        preferenceAnswer = fresh
        return { value: fresh }
      } catch (err) {
        if (started !== generation) return { retry: true as const }
        throw err
      }
    })()
      .then((outcome) => ('retry' in outcome ? readPreferences() : outcome.value))
      .finally(() => {
        if (preferenceRead === read) preferenceRead = null
      })
    preferenceRead = read
    return read
  }

  return {
    cachedPickers: (kind) => pickerAnswers[kind] ?? null,
    cachedPreferences: () => preferenceAnswer,
    readPickers,
    readPreferences,
    invalidate: () => {
      generation++
      pickerAnswers = {}
      preferenceAnswer = null
      pickerReads.clear()
      preferenceRead = null
    },
  }
}

/** The stepper's steps; a subproject only for a project that has some. */
export function stepsFor(pickers: Pickers, projectId: number | null): Step[] {
  const sub = projectId !== null && pickers.subprojects.some((one) => one.projectId === projectId)
  return sub ? ['customer', 'project', 'subproject', 'service'] : ['customer', 'project', 'service']
}

/** The services bookable on a choice: the most specific level that names
 * any decides; when none does, every service. Clockodo still has the last
 * word. */
export function allowedServices(
  pickers: Pickers,
  customerId: number,
  projectId: number | null,
  subprojectId: number | null,
): PickService[] {
  const levels = [
    pickers.subprojects.find((one) => one.id === subprojectId),
    pickers.projects.find((one) => one.id === projectId),
    pickers.customers.find((one) => one.id === customerId),
  ]
  const allowed = levels.find((level) => level?.serviceAssignments?.length)?.serviceAssignments
  return allowed ? pickers.services.filter((one) => allowed.includes(one.id)) : pickers.services
}

/** The one service to preselect for a choice, when exactly one is available
 * (#127): the picker lists are already active- and access-filtered, so an
 * assignment naming an inactive service never counts towards the one. */
export function singletonService(
  pickers: Pickers,
  customerId: number,
  projectId: number | null,
  subprojectId: number | null,
): PickService | null {
  const allowed = allowedServices(pickers, customerId, projectId, subprojectId)
  return allowed.length === 1 ? allowed[0] : null
}

/** The parts of a remembered choice the pickers still offer, level by level:
 * a customer, project, subproject or service Clockodo no longer lists (or no
 * longer assigns) drops out with everything below it, so booking re-asks
 * instead of booking a stale service. Absent keys are not (re)chosen yet. */
export function usableChoice(pickers: Pickers, choice: Choice): Partial<Choice> {
  if (!pickers.customers.some((one) => one.id === choice.customerId)) return {}
  const usable: Partial<Choice> = { customerId: choice.customerId }
  if (
    choice.projectId !== null &&
    !pickers.projects.some(
      (one) => one.id === choice.projectId && one.customerId === choice.customerId,
    )
  ) {
    return usable
  }
  usable.projectId = choice.projectId
  if (
    choice.subprojectId !== null &&
    !pickers.subprojects.some(
      (one) => one.id === choice.subprojectId && one.projectId === choice.projectId,
    )
  ) {
    return usable
  }
  usable.subprojectId = choice.subprojectId
  if (
    allowedServices(
      pickers,
      choice.customerId,
      choice.projectId ?? null,
      choice.subprojectId ?? null,
    ).some((one) => one.id === choice.serviceId)
  ) {
    usable.serviceId = choice.serviceId
  }
  return usable
}

/** The choice a Time entry was booked with, when Clockodo listed its
 * ids; otherwise null, and the editor starts at the customer step. */
export function choiceOfEntry(entry: TimeEntryView): Choice | null {
  return entry.customerId != null && entry.serviceId != null
    ? {
        customerId: entry.customerId,
        projectId: entry.projectId ?? null,
        subprojectId: entry.subprojectId ?? null,
        serviceId: entry.serviceId,
        billable: entry.billable,
      }
    : null
}

/** The Customer/Project/Service label the overlap warning names an entry by. */
export const entryLabel = (entry: TimeEntryView) =>
  [entry.project ?? entry.customer, entry.service].filter(Boolean).join(' · ')

/** "entry" for one covered entry, "entries" for several (#616). */
export const coveredEntryWord = (count: number) => (count === 1 ? 'entry' : 'entries')

/** The edit lock, when `day` falls before it; null when there is none or
 * the day is editable. Callers gate a login still owed themselves: its
 * stored lock may be stale. */
export function editLockFor(day: string, editLock: string | null | undefined): string | null {
  return editLock && day < editLock ? editLock : null
}

/** The Time entries a span being saved fully covers (#616): strictly shorter
 * entries lying inside it, in lane order (start, then id). Touching edges,
 * an equal span (a duplicate, not eaten) and a larger entry are never
 * covered, nor the excluded entry (the one being edited or copied), nor a
 * pending projection (a negative id: only entries Clockodo really holds can
 * be deleted). */
export function coveredEntries(
  entries: TimeEntryView[],
  start: string,
  end: string,
  excludeId?: number | null,
): TimeEntryView[] {
  const [from, to] = [Date.parse(start), Date.parse(end)]
  if (!(to > from)) return []
  const span = to - from
  return entries
    .filter((entry) => {
      if (entry.id === excludeId || entry.id < 0) return false
      const [entryStart, entryEnd] = [Date.parse(entry.start), Date.parse(entry.end)]
      return entryStart >= from && entryEnd <= to && entryEnd - entryStart < span
    })
    .sort((a, b) => Date.parse(a.start) - Date.parse(b.start) || a.id - b.id)
}

/** The facts the lane's read-only rule reads (#126, #616), built once by
 * the Week view and shared with the booking dialog: the Display zone, the
 * connected tracker's login and stored edit lock, and the projections
 * Clockodo is still booking. */
export interface EntryReadOnlyContext {
  zone: string
  needsLogin?: boolean
  editLock?: string | null
  projectedIds?: ReadonlySet<number>
}

/** How a covering save's covered deletions ended (#616): which landed, and
 * the words for the one error toast when one stopped the rest. */
export interface CoveredOutcome {
  deleted: number[]
  failure?: string
}

/** Words what the core said about the `covered` entries of a save. */
export function coveredOutcome(result: Booked, covered: number, edited: boolean): CoveredOutcome {
  const { deleted = [], failure } = result.covered ?? {}
  if (!failure) return { deleted }
  const entries = (count: number) =>
    `${count} covered ${coveredEntryWord(count)} ${count === 1 ? 'was' : 'were'}`
  const gone = deleted.length ? ` ${entries(deleted.length)} already deleted.` : ''
  return {
    deleted,
    failure: `${edited ? 'Time entry' : 'Booking'} saved, but a covered Time entry could not be deleted: ${failure.message.replace(/\.$/, '')}.${gone} ${entries(covered - deleted.length)} not deleted.`,
  }
}

/** What keeps a lane Time entry read-only (#126, #616): the one rule the
 * lane and the booking dialog share, so an entry the dialog offers to delete
 * can never be one the lane would refuse to change. */
export function entryReadOnlyReason(
  entry: TimeEntryView,
  context: EntryReadOnlyContext,
): string | null {
  if (context.projectedIds?.has(entry.id))
    return 'This Time entry is still being booked in Clockodo.'
  // A clipped entry's shown times are not its own (#126 review): editing
  // from them would silently shrink it.
  if (entry.clipped) {
    return 'This entry extends beyond the shown range, so its full span is not visible here — edit it in Clockodo.'
  }
  const day = (iso: string) => wallAt(iso, context.zone).slice(0, 10)
  if (day(entry.start) !== day(entry.end)) {
    return 'Multi-day Time tracking is read-only in tca — edit it in Clockodo.'
  }
  if (context.needsLogin) {
    return 'Clockodo needs login: reconnect before changing this entry.'
  }
  const lock = editLockFor(day(entry.start), context.editLock)
  if (lock) {
    return `This entry is before the edit lock (${lock}) and cannot be changed in tca.`
  }
  return null
}

/** The amber warning for a booking over already tracked time, phrased as
 * time, not entry count (decision #18); `null` when nothing overlaps. */
export function overlapText(entries: TimeEntryView[], start: string, end: string): string | null {
  const [from, to] = [Date.parse(start), Date.parse(end)]
  const spans: [number, number][] = []
  const labels: string[] = []
  for (const entry of entries) {
    const span: [number, number] = [
      Math.max(from, Date.parse(entry.start)),
      Math.min(to, Date.parse(entry.end)),
    ]
    if (span[0] >= span[1]) continue
    spans.push(span)
    if (!labels.includes(entryLabel(entry))) labels.push(entryLabel(entry))
  }
  if (!spans.length) return null
  // Overlapping entries count once.
  spans.sort((a, b) => a[0] - b[0])
  let ms = 0
  let reach = -Infinity
  for (const [start, end] of spans) {
    ms += Math.max(0, end - Math.max(start, reach))
    reach = Math.max(reach, end)
  }
  return `Overlaps ${duration(ms)} of tracked time (${labels.join(', ')})`
}

/** The toast after saving a Time entry: what Clockodo actually stored. An
 * update says "Updated", so it never reads as a new booking. Covered entries
 * deleted after the write (#616) are counted in the same toast. */
export function bookedText(
  entry: TimeEntryView,
  verb: 'Booked' | 'Updated' = 'Booked',
  deletedCovered = 0,
): string {
  const ms = Date.parse(entry.end) - Date.parse(entry.start)
  const text = [
    `${verb} ${duration(ms)}`,
    entryLabel(entry),
    entry.billable ? 'billable' : 'not billable',
  ].join(' · ')
  if (!deletedCovered) return text
  return `${text} · Deleted ${deletedCovered} covered ${coveredEntryWord(deletedCovered)}`
}
