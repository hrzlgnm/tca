// Copyright 2026 hrzlgnm
// SPDX-License-Identifier: MIT

// The listeners of a plain-TS state module that WeekView mirrors through
// `onChange` (#381): the detail reader, the Time entry writes and the range
// loader share it.

export function createSubscribers<S>() {
  const listeners = new Set<(snapshot: S) => void>()
  return {
    /** Calls every listener with the new snapshot. */
    notify(snapshot: S) {
      for (const listener of listeners) listener(snapshot)
    },
    /** Adds `listener`; returns the unsubscribe. */
    onChange(listener: (snapshot: S) => void): () => void {
      listeners.add(listener)
      return () => listeners.delete(listener)
    },
  }
}
