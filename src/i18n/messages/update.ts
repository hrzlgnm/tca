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
}

// typos: German from here
export const de: typeof en = {
  title: 'Update',
  available: (version) => `tca ${version} ist verfügbar.`,
  install: 'Update installieren',
  installing: 'Update wird installiert…',
  later: 'Später',
  failed: (reason) => `Das Update ist fehlgeschlagen: ${reason}`,
}
