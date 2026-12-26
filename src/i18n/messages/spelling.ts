// Copyright 2026 hrzlgnm
// SPDX-License-Identifier: MIT

/** What spell checking says around the words themselves. */
export const en = {
  suggestions: 'Spelling suggestions',
  ignore: 'Ignore',
  checkWithAi: (field: string) => `Check ${field ? `${field} ` : ''}spelling with AI`,
  checkingWithAi: (field: string) => `Checking ${field ? `${field} ` : ''}spelling with AI`,
}

// typos: German from here
export const de: typeof en = {
  suggestions: 'Rechtschreibvorschläge',
  ignore: 'Ignorieren',
  checkWithAi: (field) => `Rechtschreibung${field ? ` (${field})` : ''} mit KI prüfen`,
  checkingWithAi: (field) => `Rechtschreibung${field ? ` (${field})` : ''} wird mit KI geprüft`,
}
