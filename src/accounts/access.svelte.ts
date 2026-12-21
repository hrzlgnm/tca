// Copyright 2026 hrzlgnm
// SPDX-License-Identifier: MIT

// Account access: adding an Account (look the server up, then log in),
// logging in again and removing one. The setup form is the global run;
// re-login and removal run per Account, and fail in its row.

import {
  addAccount,
  logInAgain,
  previewAccountSetup,
  removeAccount,
  type Account,
  type SetupForm,
} from '../api'
import { createPending } from './pending.svelte'

export type AccountAccess = ReturnType<typeof createAccountAccess>

export function createAccountAccess(refresh: () => Promise<void>) {
  // The setup form's fields, bound by the form.
  const setup = $state({
    address: '',
    username: '',
    usernameEdited: false,
    advancedUrl: '',
    showAdvanced: false,
    password: '',
  })
  // The server the lookup found: Add Account needs it and the password.
  let resolvedUrl = $state<string | null>(null)
  // New passwords per Account that needs login.
  const relogin = $state<Record<number, string>>({})

  const form = (): SetupForm => ({
    address: setup.address,
    username: setup.username,
    advancedUrl: setup.showAdvanced && setup.advancedUrl.trim() ? setup.advancedUrl.trim() : null,
  })

  const pending = createPending<number>({
    // Discovery can land on a server that isn't CalDAV (it can't tell
    // without a login); let the user name the right URL instead.
    onFailure: (error, id) => {
      if (id === undefined && error.tried?.length) setup.showAdvanced = true
    },
  })

  return {
    pending,
    setup,
    relogin,
    get resolvedUrl() {
      return resolvedUrl
    },
    /** A password belongs to the server it was typed for: forget it with that server. */
    forgetServer() {
      resolvedUrl = null
      setup.password = ''
      // The last lookup's answer was about the old server.
      pending.dismiss()
    },
    /** A typed address forgets the server, and fills an unedited user name. */
    onAddress() {
      this.forgetServer()
      if (!setup.usernameEdited) {
        const at = setup.address.indexOf('@')
        setup.username =
          at > 0 && !setup.address.includes('/') ? setup.address.slice(0, at).trim() : ''
      }
    },
    resolve: () =>
      pending.run(async () => {
        resolvedUrl = (await previewAccountSetup(form())).url
      }),
    add: () =>
      pending.run(async () => {
        if (!resolvedUrl) return
        const added = await addAccount(form(), resolvedUrl, setup.password)
        pending.notice = `${setup.address.trim()} added with ${added.calendars.join(', ') || 'no Calendars'}.`
        setup.address = setup.username = setup.advancedUrl = setup.password = ''
        setup.usernameEdited = setup.showAdvanced = false
        resolvedUrl = null
        await refresh()
      }),
    reLogIn(account: Account) {
      // A second re-login could finish first and be overwritten by the
      // older password.
      if (pending.running(account.id)) return
      return pending.runFor(account.id, async () => {
        await logInAgain(account.id, relogin[account.id] ?? '')
        relogin[account.id] = ''
        await refresh()
      })
    },
    remove(account: Account) {
      // One run per Account: a second removal, or one during a re-login,
      // would race it for the row.
      if (pending.running(account.id)) return
      if (account.unsyncedChanges > 0) {
        const ok = window.confirm(
          `${account.unsyncedChanges} changes in ${account.emailAddress} are not synced yet and will be lost. Remove it anyway?`,
        )
        if (!ok) return
      }
      return pending.runFor(account.id, async () => {
        await removeAccount(account.id)
        await refresh()
      })
    },
  }
}
