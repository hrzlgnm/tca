// Copyright 2026 hrzlgnm
// SPDX-License-Identifier: MIT

// Every message tca's window shows, English and German side by side per
// section. English defines the shape and German is typed by it, so a message
// or parameter missing on either side fails the type check. A new message
// goes in both. The German words for the domain's terms are in ./terms.md.

import * as accounts from './messages/accounts'
import * as app from './messages/app'
import * as calendar from './messages/calendar'
import * as common from './messages/common'
import * as preferences from './messages/preferences'
import * as reminders from './messages/reminders'
import * as spelling from './messages/spelling'
import * as tracking from './messages/tracking'
import * as update from './messages/update'
import * as week from './messages/week'

export const en = {
  accounts: accounts.en,
  app: app.en,
  calendar: calendar.en,
  common: common.en,
  preferences: preferences.en,
  reminders: reminders.en,
  spelling: spelling.en,
  tracking: tracking.en,
  update: update.en,
  week: week.en,
}

export type Messages = typeof en

export const de: Messages = {
  accounts: accounts.de,
  app: app.de,
  calendar: calendar.de,
  common: common.de,
  preferences: preferences.de,
  reminders: reminders.de,
  spelling: spelling.de,
  tracking: tracking.de,
  update: update.de,
  week: week.de,
}
