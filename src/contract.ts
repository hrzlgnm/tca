// Copyright 2026 hrzlgnm
// SPDX-License-Identifier: MIT

// The hand-written part of the core ↔ UI contract (ADR 0007, ADR 0023):
// error parsing and the UI's own vocabulary. Commands, events and DTOs are
// generated from Rust in ./bindings and re-exported here, so the rest of the
// frontend keeps importing one module.

export * from './bindings'

import { commands } from './bindings'

import type {
  ApiError,
  ErrorField,
  Form,
  SyncActivity,
  TimeEntrySnapshot,
  TimeEntryView,
} from './bindings'
import { t } from './i18n/i18n.svelte'

/** The Account setup form the UI fills in. */
export type SetupForm = Form

/** A wall-clock time in the Display zone, `YYYY-MM-DDTHH:MM`: what the
 * core reads an edit's times as. */
export type WallTime = string

/** The closed structural payload the shell accepts from the webview: never
 * UI state, command arguments or result payloads. */
export type FrontendLog = {
  level: 'error' | 'warn' | 'info' | 'debug'
  category: 'frontend'
  operation: 'command' | 'unhandled' | 'update'
  errorKind?: string
  diagnosticId?: string
}

/** The failure objects already forwarded: a rejection displayed many times
 * (a derived error read on every render) leaves one record, not many. */
const forwardedFailures = new WeakSet<object>()

/** Forwards a rejection once per failure object; see `forwardLog`. */
function forwardOnce(err: unknown, entry: FrontendLog) {
  if (typeof err === 'object' && err !== null) {
    if (forwardedFailures.has(err)) return
    forwardedFailures.add(err)
  }
  forwardLog(entry)
}

/** The one frontend logging path: forwards structure to the Rust sink, never
 * a payload. Best-effort, so no Tauri (tests, a plain browser) is fine. */
export function forwardLog(entry: FrontendLog) {
  try {
    void commands
      .forwardFrontendLog(
        entry.level,
        entry.category,
        entry.operation,
        entry.errorKind ?? null,
        entry.diagnosticId ?? null,
      )
      .catch(() => {})
  } catch {
    // Logging never breaks what it describes.
  }
}

/** The form field a validation refusal is about, as the core marks it.
 * Complete by construction: a new Rust variant fails the type check. */
const ERROR_FIELDS: Record<ErrorField, true> = {
  interval: true,
  weekdays: true,
  count: true,
  until: true,
}

/** A diagnostic reference as the core writes it and the log accepts it. */
const DIAGNOSTIC_ID = /^[0-9a-f]{1,16}$/

/** A rejected command's ApiError, or one made from whatever else was
 * thrown. The kind is passed through as the core sent it (it owns the
 * vocabulary); a field outside the enum is dropped, and the optional
 * specifics only survive when present. */
export function apiError(err: unknown): ApiError {
  if (err && typeof err === 'object' && 'kind' in err && 'message' in err) {
    const { kind, field, tried, diagnosticId } = err as Record<string, unknown>
    // Only internal failures have a reference.
    const reference =
      kind === 'internal' && typeof diagnosticId === 'string' && DIAGNOSTIC_ID.test(diagnosticId)
        ? diagnosticId
        : undefined
    // The core's internal failures always carry a reference and are never
    // shown raw: the generic message plus the reference that finds the
    // record in the log, if the log can hold it. Without any, the frontend
    // wrote the message itself. Worded when read, so an error still shown
    // follows a language change.
    const generic = reference || (kind === 'internal' && diagnosticId != null)
    const error = {
      kind,
      get message() {
        return generic
          ? t().common.internalFailure(reference)
          : String((err as { message: unknown }).message)
      },
    } as ApiError
    if (typeof field === 'string' && Object.hasOwn(ERROR_FIELDS, field))
      error.field = field as ErrorField
    if (Array.isArray(tried)) error.tried = tried.map(String)
    if (reference) error.diagnosticId = reference
    // At the wrapper, every rejection leaves the same structural record:
    // the kind only, at debug unless the user cannot act on it.
    forwardOnce(err, {
      level: kind === 'internal' ? 'error' : 'debug',
      category: 'frontend',
      operation: 'command',
      errorKind: typeof kind === 'string' ? kind : undefined,
      diagnosticId: reference,
    })
    return error
  }
  forwardOnce(err, {
    level: 'error',
    category: 'frontend',
    operation: 'command',
    errorKind: 'internal',
  })
  return { kind: 'internal', message: String(err) } as ApiError
}

/** The system zone, passed with every query: travel needs no cache bust. */
export const displayZone = () => Intl.DateTimeFormat().resolvedOptions().timeZone

/**
 * The Calendar colour presets (#144), in assignment order, named for people
 * who can't tell the swatches apart by sight alone. Any opaque `#rrggbb` hex
 * is a valid stored colour (#279); the hex values mirror the core's
 * `CALENDAR_COLORS`; keep in sync.
 */
export const CALENDAR_COLORS = [
  { name: 'violet', hex: '#6e56cf' },
  { name: 'blue', hex: '#0b8fd6' },
  { name: 'green', hex: '#12a37f' },
  { name: 'amber', hex: '#d98a0b' },
  { name: 'red', hex: '#d9473f' },
  { name: 'pink', hex: '#d63f8c' },
  { name: 'slate', hex: '#5a7d8f' },
] as const

/** A Time entry version without the range-specific clipping flag. */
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

/** The idle Sync activity snapshot: the initial state and test mocks. */
export const idleSyncActivity: SyncActivity = {
  active: false,
  calendarIds: [],
  timeTracking: false,
  planned: null,
  completed: 0,
}

/** Every core event name, as the generated event accessors spell them. */
export type CoreEventName = keyof typeof import('./bindings').events

/** Listens for a generated core event; resolves to the function that stops it. */
export const onCoreEvent = <T>(
  event: {
    listen: (callback: (event: { payload: T }) => void) => Promise<() => void>
  },
  handle: (payload: T) => void,
) => event.listen((event) => handle(event.payload))

/** How to word a rejected command, for a component that keeps the error on
 * screen: called where it is shown, it follows a language change. */
export function messageOf(err: unknown): () => string {
  const error = apiError(err)
  return () => error.message
}
