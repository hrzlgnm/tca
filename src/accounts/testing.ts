// Copyright 2026 hrzlgnm
// SPDX-License-Identifier: MIT

// What every Accounts feature test shares: one fake core per test, closed
// after it, and the Account and Calendar the cases are built around.

import { cleanup } from '@testing-library/svelte'
import { afterEach, vi } from 'vitest'
import type { CalendarView } from '../contract'
import { aCalendar, fakeCore, type FakeCore, type FakeOverrides } from '../testing/fake-core'

export type Args = Record<string, unknown>

/** Serves each test from its own fake core, closed after it; returns the
 * calls the fake saw, and `core()` reaches the fake to emit events. */
export function useFakeCore() {
  let core: FakeCore | undefined
  afterEach(async () => {
    // Unmount first, and let the view stop listening through the mocked
    // IPC, before the fake closes and deletes the event internals it needs.
    cleanup()
    await new Promise((resolve) => setTimeout(resolve))
    core?.close()
    core = undefined
    vi.restoreAllMocks()
  })
  return {
    serve(handlers: FakeOverrides) {
      core = fakeCore(handlers)
      return core.calls()
    },
    core: () => core!,
  }
}

export const oneAccount = {
  id: 7,
  emailAddress: 'Work',
  aliasAddresses: [],
  url: 'https://dav.example.org/',
  username: 'ada',
  calendars: 2,
  needsLogin: false,
  unsyncedChanges: 0,
}

/** A Calendar of `oneAccount`. */
export const calendarRow = (over: Partial<CalendarView> = {}): CalendarView =>
  aCalendar({ accountId: 7, ...over })
