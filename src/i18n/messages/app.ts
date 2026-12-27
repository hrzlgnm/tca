// Copyright 2026 hrzlgnm
// SPDX-License-Identifier: MIT

/** The app shell: startup, first-run setup and the Settings frame. */
export const en = {
  loadingAccounts: 'Loading accounts…',
  loadingStartup: 'Loading accounts and reminders…',
  clockodoAlone: 'Clockodo alone is enough: the calendar is optional.',
  openWeek: 'Open the week view',
  settings: 'Settings',
  back: 'Back to the calendar',
  about: {
    title: 'About tca',
    version: (version: string) => `Version ${version}`,
    unreadable: 'The version could not be read.',
  },
  tabs: {
    preferences: 'Preferences',
    accounts: 'Accounts',
    contacts: 'Learned contacts',
  },
}

// typos: German from here
export const de: typeof en = {
  loadingAccounts: 'Konten werden geladen…',
  loadingStartup: 'Konten und Erinnerungen werden geladen…',
  clockodoAlone: 'Clockodo allein genügt: Der Kalender ist optional.',
  openWeek: 'Wochenansicht öffnen',
  settings: 'Einstellungen',
  back: 'Zurück zum Kalender',
  about: {
    title: 'Über tca',
    version: (version) => `Version ${version}`,
    unreadable: 'Die Version konnte nicht gelesen werden.',
  },
  tabs: {
    preferences: 'Allgemein',
    accounts: 'Konten',
    contacts: 'Gelernte Kontakte',
  },
}
