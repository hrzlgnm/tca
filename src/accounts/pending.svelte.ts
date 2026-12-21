// Copyright 2026 hrzlgnm
// SPDX-License-Identifier: MIT

// The one way an Accounts feature tracks its work (#389): a global run for
// a form (busy, error, notice) and keyed runs for rows (one failure per
// key). Rollback of an optimistic update stays in the feature's step.

import { SvelteMap } from 'svelte/reactivity'
import { apiError, type ApiError } from '../api'

export type Pending<K> = ReturnType<typeof createPending<K>>

export function createPending<K = never>() {
  // Controls can overlap (toggle while a save runs): counts, not flags,
  // so the work stays shown until every accepted run settles.
  let runs = $state(0)
  const keyed = new SvelteMap<K, number>()
  const failures = new SvelteMap<K, ApiError>()
  let error = $state<ApiError | null>(null)
  let notice = $state('')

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
    /** What the last global run achieved, cleared when the next one starts. */
    get notice() {
      return notice
    },
    set notice(text: string) {
      notice = text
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
      notice = ''
      try {
        await step()
      } catch (err) {
        error = apiError(err)
      } finally {
        runs--
      }
    },
    async runFor(id: K, step: () => Promise<void>): Promise<void> {
      keyed.set(id, (keyed.get(id) ?? 0) + 1)
      failures.delete(id)
      try {
        await step()
      } catch (err) {
        failures.set(id, apiError(err))
      } finally {
        const left = (keyed.get(id) ?? 1) - 1
        if (left > 0) keyed.set(id, left)
        else keyed.delete(id)
      }
    },
  }
}
