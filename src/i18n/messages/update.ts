// Copyright 2026 hrzlgnm
// SPDX-License-Identifier: MIT

/** The in-app update of tca itself, and the restart after pacman's. */
export const en = {
  title: 'Update',
  available: (version: string) => `tca ${version} is available.`,
  install: 'Install update',
  installing: 'Installing update…',
  later: 'Later',
  failed: (reason: string) => `The update failed: ${reason}`,
  /** Offered once pacman replaced the running tca. */
  replaced: 'tca was updated. Restart to use the new version.',
  restart: 'Restart',
  restarting: 'Restarting…',
  restartFailed: (reason: string) => `The restart failed: ${reason}`,
  noNewVersion: "tca can't find its new version",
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
  replaced: 'tca wurde aktualisiert. Starte neu, um die neue Version zu nutzen.',
  restart: 'Neu starten',
  restarting: 'Wird neu gestartet…',
  restartFailed: (reason) => `Der Neustart ist fehlgeschlagen: ${reason}`,
  noNewVersion: 'tca kann seine neue Version nicht finden',
  check: {
    checking: 'Suche nach Updates…',
    upToDate: 'tca ist auf dem neuesten Stand.',
    failed: 'Die Suche nach Updates ist fehlgeschlagen.',
  },
}
