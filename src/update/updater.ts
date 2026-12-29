// Copyright 2026 hrzlgnm
// SPDX-License-Identifier: MIT

// The one place that talks to the updater and process plugins (#653).

import { relaunch } from '@tauri-apps/plugin-process'
import { check, type Update } from '@tauri-apps/plugin-updater'
import { commands, forwardLog } from '../contract'

export type { Update }

/** Without the error: its text may quote the server's answer. */
const logFailure = () => forwardLog({ level: 'warn', category: 'frontend', operation: 'update' })

/** Whether this install may update itself. One that leaves updates to pacman
 * may not, and neither may one that can't tell. */
export async function mayAutoUpdate(): Promise<boolean> {
  try {
    return await commands.canAutoUpdate()
  } catch {
    logFailure()
    return false
  }
}

/** Whether pacman replaced the running tca. No, when that can't be told. */
export async function isRestartPending(): Promise<boolean> {
  try {
    return await commands.restartPending()
  } catch {
    logFailure()
    return false
  }
}

/** Looks for a newer tca on GitHub Releases. Only for an install that
 * `mayAutoUpdate`: the others have no updater to ask. */
export async function lookForUpdate(): Promise<Update | 'upToDate' | 'failed'> {
  try {
    return (await check()) ?? 'upToDate'
  } catch {
    logFailure()
    return 'failed'
  }
}

/** Lets go of an update that won't be installed, which the plugin keeps open
 * until then. Best effort: there is nothing to do about a failure. */
export function releaseUpdate(update: Update) {
  update.close().catch(() => {})
}

/** How long the download may take, in ms: long enough for a slow line, but a
 * stalled one fails in the end and can be tried again. */
const DOWNLOAD_TIMEOUT = 10 * 60_000

/** Installs the update and restarts into it. The update stays open when that
 * fails, so it can be tried again. */
export async function installUpdate(update: Update): Promise<void> {
  await update.downloadAndInstall(undefined, { timeout: DOWNLOAD_TIMEOUT })
  await relaunch()
}
