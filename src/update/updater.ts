// Copyright 2026 hrzlgnm
// SPDX-License-Identifier: MIT

// The one place that talks to the updater and process plugins (#653).

import { relaunch } from '@tauri-apps/plugin-process'
import { check, type Update } from '@tauri-apps/plugin-updater'
import { commands, forwardLog } from '../contract'

export type { Update }

/** The newer tca on GitHub Releases, or null: up to date, an install that
 * leaves updates to pacman (which is never even looked up), or a failed look
 * the user can't act on, which is only logged. */
export async function findUpdate(): Promise<Update | null> {
  try {
    if (!(await commands.canAutoUpdate())) return null
    return await check()
  } catch {
    // Without the error: its text may quote the server's answer.
    forwardLog({ level: 'warn', category: 'frontend', operation: 'update' })
    return null
  }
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
