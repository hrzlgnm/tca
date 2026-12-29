// Copyright 2026 hrzlgnm
// SPDX-License-Identifier: MIT

import { beforeEach, describe, expect, test } from 'vitest'
import type { RepeatParts, RepeatSummary } from '../bindings'
import { ENGLISH, showLanguage } from '../i18n/i18n.svelte'
import { aRepeat } from '../testing/fake-core'
import { repeatText } from './repeat-summary'

beforeEach(() => showLanguage(ENGLISH))

const on = (...weekdays: number[]) => weekdays.map((weekday) => ({ weekday, ordinal: null }))

const cases: [RepeatSummary, string, string][] = [
  [
    aRepeat(
      { interval: 2, weekdays: on(3), until: { date: '2026-12-31', time: '12:15' } },
      { excludedDates: 5 },
    ),
    'Every 2 weeks on Wed, until 31 Dec 2026 at 12:15, 5 excluded',
    'Alle 2 Wochen am Mi, bis 31. Dez. 2026 um 12:15, 5 ausgenommen',
  ],
  [aRepeat(), 'Does not repeat', 'Keine Wiederholung'],
  [
    aRepeat(undefined, { repeats: true, extraDates: 1 }),
    'No repeat rule, plus 1 extra date',
    'Keine Wiederholungsregel, plus 1 Zusatztermin',
  ],
  [
    aRepeat(undefined, { repeats: true, rules: [{ kind: 'unreadable', raw: 'FREQ=NEVER' }] }),
    'Custom repeat (FREQ=NEVER)',
    'Benutzerdefinierte Wiederholung (FREQ=NEVER)',
  ],
  [
    aRepeat({}, { clock: { kind: 'zone', name: 'New York' } }),
    'Weekly, New York time',
    'Wöchentlich, Zeitzone New York',
  ],
  [aRepeat({}, { clock: { kind: 'local' } }), 'Weekly, local time', 'Wöchentlich, Ortszeit'],
  [aRepeat({}, { clock: { kind: 'utc' } }), 'Weekly, UTC', 'Wöchentlich, UTC'],
  ...(
    [
      [
        { unit: 'second', interval: 90, count: 2 },
        'Every 90 seconds, 2 times',
        'Alle 90 Sekunden, 2-mal',
      ],
      [
        { unit: 'day', until: { date: '2026-12-20', time: null } },
        'Daily, until 20 Dec 2026',
        'Täglich, bis 20. Dez. 2026',
      ],
      [
        {
          unit: 'month',
          weekdays: [
            { weekday: 2, ordinal: 3 },
            { weekday: 3, ordinal: -1 },
          ],
        },
        'Monthly on the 3rd Tuesday, the last Wednesday',
        'Monatlich am 3. Dienstag, letzten Mittwoch',
      ],
      [
        { unit: 'month', weekdays: [{ weekday: 2, ordinal: -2 }] },
        'Monthly on the 2nd-to-last Tuesday',
        'Monatlich am 2.-letzten Dienstag',
      ],
      [
        { unit: 'month', monthDays: [15, -1, -3] },
        'Monthly on day 15, the last day, 3 days from the end',
        'Monatlich am 15., letzten Tag, 3.-letzten Tag',
      ],
      [
        {
          unit: 'year',
          months: [
            { number: 3, leap: false },
            { number: 5, leap: true },
          ],
          scale: 'HEBREW',
        },
        'Yearly in March, May (leap), on the HEBREW calendar',
        'Jährlich im März, Mai (Schaltmonat), im Kalendersystem HEBREW',
      ],
      [
        { unit: 'year', months: [{ number: 13, leap: false }], scale: 'HEBREW' },
        'Yearly in January, on the HEBREW calendar',
        'Jährlich im Januar, im Kalendersystem HEBREW',
      ],
      [
        { unit: 'day', hours: [10, 11], minutes: [0, 30], seconds: [0, 15] },
        'Daily, hours 10, 11, minutes 0, 30, seconds 0, 15',
        'Täglich, Stunden 10, 11, Minuten 0, 30, Sekunden 0, 15',
      ],
      [
        { unit: 'year', yearDays: [1, 349], weeks: [20], positions: [-1] },
        'Yearly, days of the year 1, 349, weeks 20, position -1',
        'Jährlich, Tage des Jahres 1, 349, Wochen 20, Position -1',
      ],
      [
        { weekStart: 7, invalidDates: 'backward' },
        'Weekly, weeks start Sunday, moving an invalid date back',
        'Wöchentlich, Wochenbeginn Sonntag, ungültiges Datum wird vorgezogen',
      ],
    ] satisfies [Partial<RepeatParts>, string, string][]
  ).map(([rule, en, de]): [RepeatSummary, string, string] => [aRepeat(rule), en, de]),
]

describe('a repeat is told in the active language', () => {
  test.each(cases)('%#: %o', (summary, english, german) => {
    expect(repeatText(summary)).toBe(english)
    showLanguage({ preference: 'de', locale: 'de-DE' })
    expect(repeatText(summary)).toBe(german)
  })
})
