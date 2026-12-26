// Copyright 2026 hrzlgnm
// SPDX-License-Identifier: MIT

// The interface's language (#750): the one place that knows which language
// and locale are active. `t()` reads the active catalog and the helpers below
// format in the active locale. Both read reactive state, so whatever shows
// their answer re-renders when the language changes. The shell resolves the
// locale, for the window and the tray alike.

import { commands, events, type LanguagePreference, type LanguageState } from '../bindings'
import { createSubscribers } from '../shared/subscribers'
import { de, en, type Messages } from './catalogs'
import { listOf } from './grammar'

export type Language = 'en' | 'de'

const CATALOGS: Record<Language, Messages> = { en, de }

/** English as tca always wrote it, until the shell answers. */
export const ENGLISH: LanguageState = { preference: 'system', locale: 'en-GB' }

let active = $state.raw(ENGLISH)

const languageOf = (locale: string): Language | null => {
  const language = locale.toLowerCase().split('-')[0]
  return language === 'en' || language === 'de' ? language : null
}

/** What the user chose, for the picker. */
export const languagePreference = (): LanguagePreference => active.preference

/** The effective BCP-47 locale, for `Intl`. */
export const locale = (): string => active.locale

export const language = (): Language => languageOf(active.locale) ?? 'en'

/** The active language's messages. */
export const t = (): Messages => CATALOGS[language()]

const changes = createSubscribers<void>()

/** For what is drawn by hand: components re-render on their own. */
export const onLanguageChange = changes.onChange

/** Takes up a language the shell resolved. */
export function showLanguage(state: LanguageState) {
  active = languageOf(state.locale) ? state : { ...state, locale: ENGLISH.locale }
  document.documentElement.lang = language()
  changes.notify()
}

/** The first of the webview's preferred locales tca speaks, for a session
 * whose shell could not say. */
export const systemLocale = (preferred: readonly string[]): string =>
  preferred.find((candidate) => languageOf(candidate)) ?? ENGLISH.locale

/** Follows the shell's language, and resolves once the current one is
 * active: nothing should be shown before. Returns what stops following. */
export async function followLanguage(): Promise<() => void> {
  // A change announced while the first read is under way is the newer one.
  let announced = false
  const stop = await events.languageChanged
    .listen(({ payload }) => {
      announced = true
      showLanguage(payload)
    })
    .catch(() => () => {})
  try {
    const state = await commands.getLanguage()
    if (!announced) showLanguage(state)
  } catch {
    if (!announced)
      showLanguage({ preference: 'system', locale: systemLocale(navigator.languages) })
  }
  return stop
}

/** Saves the user's choice and takes it up. A failed save rejects and
 * changes nothing. */
export async function chooseLanguage(preference: LanguagePreference) {
  showLanguage(await commands.setLanguage(preference))
}

/** A calendar day (`YYYY-MM-DD`) in the active locale. */
export const formatDay = (day: string, options: Intl.DateTimeFormatOptions): string =>
  new Date(`${day.slice(0, 10)}T00:00:00Z`).toLocaleDateString(locale(), {
    timeZone: 'UTC',
    ...options,
  })

export const formatNumber = (value: number, options?: Intl.NumberFormatOptions): string =>
  new Intl.NumberFormat(locale(), options).format(value)

/** Several things in one sentence: “a, b, c”, in German “a, b und c”. */
export const formatList = (items: readonly string[]): string => listOf(locale())(items)
