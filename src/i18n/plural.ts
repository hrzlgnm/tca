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
