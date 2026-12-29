// Copyright 2026 hrzlgnm
// SPDX-License-Identifier: MIT

import type { RepeatClock, RepeatParts, RepeatRule, RepeatSummary } from '../bindings'
import { formatDay, t } from '../i18n/i18n.svelte'

const words = () => t().calendar.repeat.summary

// Always commas: a rule's lists are bare enumerations, not prose.
const listed = <T>(items: readonly T[], word: (item: T) => string | number = String) =>
  items.map(word).join(', ')

// 1 January 2024 was a Monday.
const weekdayName = (iso: number, weekday: 'short' | 'long') =>
  formatDay(`2024-01-0${iso}`, { weekday })

// Some calendar scales have a 13th month: it wraps to the first, as in the core.
const monthName = (month: number) =>
  formatDay(`2024-${String(((month - 1) % 12) + 1).padStart(2, '0')}-01`, { month: 'long' })

function partsText(rule: RepeatParts): string {
  const m = words()
  let text = (rule.interval === 1 ? m.once : m.every(rule.interval))[rule.unit]
  if (rule.weekdays.length)
    text += m.on(
      listed(rule.weekdays, ({ weekday, ordinal }) =>
        ordinal == null
          ? weekdayName(weekday, 'short')
          : m.nthWeekday(ordinal, weekdayName(weekday, 'long')),
      ),
    )
  if (rule.monthDays.length) text += m.on(listed(rule.monthDays, m.monthDay))
  if (rule.months.length)
    text += m.inMonths(
      listed(rule.months, ({ number, leap }) =>
        leap ? m.leapMonth(monthName(number)) : monthName(number),
      ),
    )
  const { until } = rule
  return [
    text,
    rule.hours.length && m.hours(listed(rule.hours)),
    rule.minutes.length && m.minutes(listed(rule.minutes)),
    rule.seconds.length && m.seconds(listed(rule.seconds)),
    rule.yearDays.length && m.yearDays(listed(rule.yearDays)),
    rule.weeks.length && m.weeks(listed(rule.weeks)),
    rule.positions.length && m.positions(listed(rule.positions)),
    rule.scale && m.scale(rule.scale),
    rule.weekStart && m.weekStart(weekdayName(rule.weekStart, 'long')),
    rule.invalidDates && m.invalidDates[rule.invalidDates],
    rule.count != null && m.times(rule.count),
    until &&
      m.until(
        formatDay(until.date, { day: 'numeric', month: 'short', year: 'numeric' }),
        until.time ?? null,
      ),
  ]
    .filter(Boolean)
    .join(', ')
}

const ruleText = (rule: RepeatRule) =>
  rule.kind === 'parts' ? partsText(rule) : words().unreadable(rule.raw)

const clockText = (clock: RepeatClock) =>
  clock.kind === 'utc'
    ? 'UTC'
    : clock.kind === 'local'
      ? words().localClock
      : words().zoneClock(clock.name)

/** How an Event repeats, in one sentence of the active language. */
export function repeatText(summary: RepeatSummary): string {
  const m = words()
  const rules = summary.repeats
    ? summary.rules.map(ruleText).join('; ') || m.noRule
    : t().calendar.repeat.frequencies.none
  return [
    rules,
    summary.extraDates > 0 && m.extraDates(summary.extraDates),
    summary.excludedDates > 0 && m.excludedDates(summary.excludedDates),
    summary.clock && clockText(summary.clock),
  ]
    .filter(Boolean)
    .join(', ')
}
