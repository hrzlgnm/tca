// Copyright 2026 hrzlgnm
// SPDX-License-Identifier: MIT

// Typed wrappers over the core's Tauri commands (ADR 0007).

import { invoke } from '@tauri-apps/api/core'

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
  label: string
  url: string
  username: string
  calendars: number
  needsLogin: boolean
  unsyncedChanges: number
}

/** What a failed command rejects with. */
export interface Failure {
  kind: string
  message: string
  tried: string[]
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

/** A rejected command's Failure, or one made from whatever else was thrown. */
export function failure(err: unknown): Failure {
  if (err && typeof err === 'object' && 'kind' in err && 'message' in err) {
    const { kind, message, tried } = err as Failure
    return { kind, message, tried: tried ?? [] }
  }
  return { kind: 'internal', message: String(err), tried: [] }
}
