// Copyright 2026 hrzlgnm
// SPDX-License-Identifier: MIT

/** Picks between singular and plural by a language's own rules. English and
 * German both have just these two forms for cardinals. */
const pluralOf = (language: string) => {
  const rules = new Intl.PluralRules(language)
  return (count: number, one: string, other: string) =>
    rules.select(count) === 'one' ? one : other
}

export const enPlural = pluralOf('en')
export const dePlural = pluralOf('de')

/** Joins a list as a language does: “a, b, c”, in German “a, b und c”. */
export const listOf = (locale: string) => {
  const list = new Intl.ListFormat(locale, { type: 'unit' })
  return (items: readonly string[]) => list.format(items)
}

export const enList = listOf('en-GB')
export const deList = listOf('de')

/** “1st”, “2nd”, “3rd”, “4th”. */
export const enOrdinal = (value: number) => {
  const rule = new Intl.PluralRules('en', { type: 'ordinal' }).select(Math.abs(value))
  return `${value}${{ zero: 'th', one: 'st', two: 'nd', few: 'rd', many: 'th', other: 'th' }[rule]}`
}

/** “3.”; counted from the end, as after “am”: “letzten”, “2.-letzten”. */
export const deOrdinal = (value: number) =>
  value === -1 ? 'letzten' : value < 0 ? `${-value}.-letzten` : `${value}.`
