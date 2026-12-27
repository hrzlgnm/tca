// Copyright 2026 hrzlgnm
// SPDX-License-Identifier: MIT

// The one way a settings feature (Accounts, Preferences) tracks its work
// (#389): a global run for a form (busy, error, notice) and keyed runs for
// rows (one failure per key). Rollback of an optimistic update stays in the
// feature's step.

import { SvelteMap } from 'svelte/reactivity'
import { apiError, type ApiError } from '../contract'

export type Pending<K> = ReturnType<typeof createPending<K>>

/** What a feature hears about each run, global or keyed. */
export type PendingHooks<K> = {
  onStart?: (id?: K) => void
  onSuccess?: (id?: K) => void
  onFailure?: (error: ApiError, id?: K) => void
}

export function createPending<K = never>(hooks: PendingHooks<K> = {}) {
  // Controls can overlap (toggle while a save runs): counts, not flags,
  // so the work stays shown until every accepted run settles.
  let runs = $state(0)
  const keyed = new SvelteMap<K, number>()
  const failures = new SvelteMap<K, ApiError>()
  let error = $state<ApiError | null>(null)
  let notice = $state<(() => string) | null>(null)

  return {
    /** A global run is in flight: the form it belongs to locks. */
    get busy() {
      return runs > 0
    },
    /** Any run is in flight, global or keyed: leaving would hide its answer. */
    get working() {
      return runs > 0 || keyed.size > 0
    },
    /** The last global run's failure, until the next one starts. */
    get error() {
      return error
    },
    /** What the last global run achieved, cleared when the next one starts.
     * Set as a function, so it is worded in the language it is read in. */
    get notice(): string {
      return notice?.() ?? ''
    },
    set notice(text: () => string) {
      notice = text
    },
    /** Forgets what the last global run said, when the form it answered changed. */
    dismiss() {
      error = null
      notice = null
    },
    /** Whether a run for `id` is in flight. */
    running(id: K): boolean {
      return keyed.has(id)
    },
    /** The last failure of a run for `id`, until its next run starts. */
    failure(id: K): ApiError | null {
      return failures.get(id) ?? null
    },
    async run(step: () => Promise<void>): Promise<void> {
      runs++
      error = null
      notice = null
      try {
        hooks.onStart?.()
        await step()
        hooks.onSuccess?.()
      } catch (err) {
        error = apiError(err)
        try {
          hooks.onFailure?.(error)
        } catch (hookErr) {
          // A hook that throws fails the run with its own error, as it
          // does from onStart and onSuccess.
          error = apiError(hookErr)
        }
      } finally {
        runs--
      }
    },
    async runFor(id: K, step: () => Promise<void>): Promise<void> {
      keyed.set(id, (keyed.get(id) ?? 0) + 1)
      failures.delete(id)
      try {
        hooks.onStart?.(id)
        await step()
        hooks.onSuccess?.(id)
      } catch (err) {
        const failure = apiError(err)
        failures.set(id, failure)
        try {
          hooks.onFailure?.(failure, id)
        } catch (hookErr) {
          failures.set(id, apiError(hookErr))
        }
      } finally {
        const left = (keyed.get(id) ?? 1) - 1
        if (left > 0) keyed.set(id, left)
        else keyed.delete(id)
      }
    },
  }
}
