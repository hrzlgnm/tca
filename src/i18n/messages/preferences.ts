// Copyright 2026 hrzlgnm
// SPDX-License-Identifier: MIT

import { dePlural, enPlural } from '../grammar'

/** Preferences and Learned contacts. */
export const en = {
  title: 'Preferences',
  language: {
    title: 'Language',
    /** The same in every language, so that yours is found in any. */
    names: { system: 'System', en: 'English', de: 'Deutsch' },
    help: 'For the window, the tray and notification buttons. System follows the language of your operating system.',
  },
  sound: {
    title: 'Reminders',
    play: 'Play a sound for Reminders',
    help: "Reminders ask the desktop for its alarm sound; the desktop's notification settings decide whether and how it plays.",
    on: 'Reminder sounds are on.',
    off: 'Reminder sounds are off.',
  },
  categories: {
    title: 'Categories',
    none: 'None',
    noColor: (name: string) => `No colour for ${name}`,
    empty: 'Categories on your Events, and any you give a colour here, are listed here.',
  },
  knownWords: {
    title: 'Known words',
    /** Around the file extension, which is shown as code. */
    helpBefore:
      'Words spell checking never flags, in any Event or Time entry field. Import them from a HOCON',
    helpAfter: 'file, or Ignore a flagged word.',
    file: 'HOCON file',
    key: 'Key path',
    import: 'Import',
    importing: 'Importing…',
    count: (count: number) => `${count} ${enPlural(count, 'Known word', 'Known words')}.`,
    last: (key: string, file: string, added: number) =>
      `Last import: ${key} from ${file} added ${added}.`,
    clear: 'Clear Known words',
    tooLarge: 'The file is too large to import.',
    unreadable: 'The file could not be read.',
  },
  contacts: {
    title: 'Learned contacts',
    help: 'The people tca met in each Calendar’s Events and suggests as attendees. A contact you save here is no longer updated automatically, and one you delete comes back only if you invite them again. Your changes stay on this computer.',
    empty: 'No learned contacts. People on your Events will be listed here.',
    contactIn: (email: string, calendar: string) => `${email} in ${calendar}`,
    confirmDelete: (contact: string) =>
      `Delete ${contact}? It comes back only if you invite this address again.`,
    name: 'Name',
    nameOf: (contact: string) => `Name of ${contact}`,
    email: 'Email address',
    emailOf: (contact: string) => `Email address of ${contact}`,
    save: (contact: string) => `Save ${contact}`,
    delete: (contact: string) => `Delete ${contact}`,
    edited: 'Edited',
  },
}

// typos: German from here
export const de: typeof en = {
  title: 'Allgemein',
  language: {
    title: 'Sprache',
    names: { system: 'System', en: 'English', de: 'Deutsch' },
    help: 'Für das Fenster, das Tray-Symbol und die Schaltflächen in Benachrichtigungen. „System“ folgt der Sprache deines Betriebssystems.',
  },
  sound: {
    title: 'Erinnerungen',
    play: 'Bei Erinnerungen einen Ton abspielen',
    help: 'Erinnerungen fordern den Weckton des Desktops an; dessen Benachrichtigungseinstellungen entscheiden, ob und wie er abgespielt wird.',
    on: 'Erinnerungstöne sind eingeschaltet.',
    off: 'Erinnerungstöne sind ausgeschaltet.',
  },
  categories: {
    title: 'Kategorien',
    none: 'Keine',
    noColor: (name) => `Keine Farbe für „${name}“`,
    empty: 'Hier stehen die Kategorien deiner Termine und alle, denen du hier eine Farbe gibst.',
  },
  knownWords: {
    title: 'Bekannte Wörter',
    helpBefore:
      'Wörter, die die Rechtschreibprüfung in Terminen und Zeiteinträgen nie markiert. Importiere sie aus einer HOCON-Datei',
    helpAfter: 'oder ignoriere ein markiertes Wort.',
    file: 'HOCON-Datei',
    key: 'Schlüsselpfad',
    import: 'Importieren',
    importing: 'Wird importiert…',
    count: (count) => `${count} ${dePlural(count, 'bekanntes Wort', 'bekannte Wörter')}.`,
    last: (key, file, added) => `Letzter Import: ${added} neu durch ${key} aus „${file}“.`,
    clear: 'Bekannte Wörter löschen',
    tooLarge: 'Die Datei ist zu groß für den Import.',
    unreadable: 'Die Datei konnte nicht gelesen werden.',
  },
  contacts: {
    title: 'Gelernte Kontakte',
    help: 'Die Personen, die tca in den Terminen der einzelnen Kalender gefunden hat und als Teilnehmende vorschlägt. Ein hier gespeicherter Kontakt wird nicht mehr automatisch aktualisiert, ein gelöschter kommt nur zurück, wenn du die Person wieder einlädst. Deine Änderungen bleiben auf diesem Computer.',
    empty: 'Keine gelernten Kontakte. Personen aus deinen Terminen werden hier aufgeführt.',
    contactIn: (email, calendar) => `${email} in „${calendar}“`,
    confirmDelete: (contact) =>
      `${contact} löschen? Der Kontakt kommt nur zurück, wenn du diese Adresse wieder einlädst.`,
    name: 'Name',
    nameOf: (contact) => `Name von ${contact}`,
    email: 'E-Mail-Adresse',
    emailOf: (contact) => `E-Mail-Adresse von ${contact}`,
    save: (contact) => `${contact} speichern`,
    delete: (contact) => `${contact} löschen`,
    edited: 'Bearbeitet',
  },
}
