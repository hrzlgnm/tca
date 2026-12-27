// Copyright 2026 hrzlgnm
// SPDX-License-Identifier: MIT

/** What several parts of the interface say. */
export const en = {
  save: 'Save',
  remove: 'Remove',
  delete: 'Delete',
  cancel: 'Cancel',
  close: 'Close',
  retry: 'Retry',
  dismiss: 'Dismiss',
  logIn: 'Log in',
  needsLogin: 'Needs login',
  loading: 'Loading…',
  calendar: 'Calendar',
  calendars: 'Calendars',
  internalFailure: (reference?: string) =>
    reference
      ? `Something went wrong inside tca (ref ${reference}).`
      : 'Something went wrong inside tca.',
  subscriptionKinds: { feed: 'iCalendar feed', caldav: 'Public CalDAV calendar' },
  colors: {
    violet: 'Violet',
    blue: 'Blue',
    green: 'Green',
    amber: 'Amber',
    red: 'Red',
    pink: 'Pink',
    slate: 'Slate',
  },
  colorOf: (name: string) => `Colour of ${name}`,
  useColor: (color: string, name: string) => `Use colour ${color} for ${name}`,
  customColor: 'Custom colour',
  customColorFor: (name: string) => `Custom colour for ${name}`,
  /** An ISO date in digits; English keeps the ISO order. */
  numericDate: (day: string) => day,
  numericMonthDay: (day: string) => day.slice(5),
  timeOf: (label: string) => `${label} time`,
  hours: 'Hours',
  minutes: 'Minutes',
}

// typos: German from here
export const de: typeof en = {
  save: 'Speichern',
  remove: 'Entfernen',
  delete: 'Löschen',
  cancel: 'Abbrechen',
  close: 'Schließen',
  retry: 'Erneut versuchen',
  dismiss: 'Schließen',
  logIn: 'Anmelden',
  needsLogin: 'Anmeldung erforderlich',
  loading: 'Wird geladen…',
  calendar: 'Kalender',
  calendars: 'Kalender',
  internalFailure: (reference) =>
    reference
      ? `In tca ist etwas schiefgelaufen (Ref. ${reference}).`
      : 'In tca ist etwas schiefgelaufen.',
  subscriptionKinds: { feed: 'iCalendar-Feed', caldav: 'Öffentlicher CalDAV-Kalender' },
  colors: {
    violet: 'Violett',
    blue: 'Blau',
    green: 'Grün',
    amber: 'Bernstein',
    red: 'Rot',
    pink: 'Rosa',
    slate: 'Schiefergrau',
  },
  colorOf: (name) => `Farbe von „${name}“`,
  useColor: (color, name) => `Farbe ${color} für „${name}“ verwenden`,
  customColor: 'Eigene Farbe',
  customColorFor: (name) => `Eigene Farbe für „${name}“`,
  numericDate: (day) => day.split('-').reverse().join('.'),
  numericMonthDay: (day) => `${day.slice(8)}.${day.slice(5, 7)}.`,
  timeOf: (label) => `${label}: Uhrzeit`,
  hours: 'Stunden',
  minutes: 'Minuten',
}
