// Copyright 2026 hrzlgnm
// SPDX-License-Identifier: MIT

// The update state of one App: the startup check, the palette's "Check for
// updates…" (#811) and the install all go through here.

import { onMount } from 'svelte'
import { TOAST_MS } from '../shared/toast'
import { installUpdate, lookForUpdate, mayAutoUpdate, releaseUpdate, type Update } from './updater'

export type Updates = ReturnType<typeof createUpdates>

/** What a manual check has to say for itself; an update it finds is offered
 * instead. */
export type CheckStatus = 'checking' | 'upToDate' | 'failed'

/** Created while the App initializes: checks once, silently, as it mounts. */
export function createUpdates() {
  // Until the shell has said yes, nothing contacts the updater.
  let supported = $state(false)
  // Raw: a proxy would hide the plugin's private fields from its methods.
  let update = $state.raw<Update | null>(null)
  let checking = $state(false)
  let installing = $state(false)
  /** Why installing failed, as it was reported. */
  let error = $state<string | null>(null)
  let status = $state<CheckStatus | null>(null)
  let statusTimer: ReturnType<typeof setTimeout> | undefined
  /** An install started while a check was out: its answer no longer counts. */
  let superseded = false

  /** Shows a manual check's status. How it ended goes away on its own. */
  function show(next: CheckStatus | null) {
    clearTimeout(statusTimer)
    status = next
    if (next && next !== 'checking') statusTimer = setTimeout(() => (status = null), TOAST_MS)
  }

  /** One check at a time, whose answer serves whoever asked meanwhile. */
  async function runCheck() {
    if (checking) return
    checking = true
    const found = await lookForUpdate()
    checking = false
    // An install started meanwhile: its update, and how it ended, stand.
    if (superseded) {
      if (typeof found === 'object') releaseUpdate(found)
      return
    }
    if (typeof found === 'object') {
      if (update) releaseUpdate(update)
      update = found
      error = null
      show(null)
    } else if (status === 'checking') {
      // An update already on offer stays, and contradicts "up to date".
      show(update && found === 'upToDate' ? null : found)
    }
  }

  onMount(() => {
    void mayAutoUpdate().then((may) => {
      supported = may
      if (may) return runCheck()
    })
    return () => clearTimeout(statusTimer)
  })

  return {
    /** Whether this install may update itself; false until known. */
    get supported() {
      return supported
    },
    /** The update on offer. */
    get update() {
      return update
    },
    get installing() {
      return installing
    },
    /** Checking or installing: no new check can start. */
    get busy() {
      return checking || installing
    },
    get error() {
      return error
    },
    get status() {
      return status
    },
    /** The check the user asked for, which unlike the startup one says how
     * it went. */
    async check() {
      if (!supported || installing) return
      superseded = false
      show('checking')
      await runCheck()
    },
    /** Hides the offer, until a check finds it again. */
    later() {
      if (update) releaseUpdate(update)
      update = null
    },
    /** Installs the update on offer; `error` says why when that fails. */
    async install() {
      if (!update || installing) return
      superseded = true
      installing = true
      error = null
      show(null)
      try {
        // Still installing once this resolves: tca is about to restart.
        await installUpdate(update)
      } catch (err) {
        error = err instanceof Error ? err.message : String(err)
        installing = false
      }
    },
  }
}
