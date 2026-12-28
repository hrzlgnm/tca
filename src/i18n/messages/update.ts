// Copyright 2026 hrzlgnm
// SPDX-License-Identifier: MIT

/** The in-app update of tca itself. */
export const en = {
  title: 'Update',
  available: (version: string) => `tca ${version} is available.`,
  install: 'Install update',
  installing: 'Installing update…',
  later: 'Later',
  failed: (reason: string) => `The update failed: ${reason}`,
  /** How a check the user asked for is going. */
  check: {
    checking: 'Checking for updates…',
    upToDate: 'tca is up to date.',
    failed: "Couldn't check for updates.",
  },
}

// typos: German from here
export const de: typeof en = {
  title: 'Update',
  available: (version) => `tca ${version} ist verfügbar.`,
  install: 'Update installieren',
  installing: 'Update wird installiert…',
  later: 'Später',
  failed: (reason) => `Das Update ist fehlgeschlagen: ${reason}`,
  check: {
    checking: 'Suche nach Updates…',
    upToDate: 'tca ist auf dem neuesten Stand.',
    failed: 'Die Suche nach Updates ist fehlgeschlagen.',
  },
}
