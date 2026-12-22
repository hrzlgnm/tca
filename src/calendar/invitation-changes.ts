// Copyright 2026 hrzlgnm
// SPDX-License-Identifier: MIT

// An organizer's change to an Invitation, in words (issue #567).

import type { InvitationChange, Moment, TimeSpan } from '../contract'
import { addDays, wallAt } from '../shared/layout'

const dayText = (day: string) =>
  new Date(`${day}T00:00:00Z`).toLocaleDateString('en-GB', {
    timeZone: 'UTC',
    weekday: 'short',
    day: 'numeric',
    month: 'short',
    year: 'numeric',
  })

const dayOf = (moment: Moment, zone: string) =>
  typeof moment === 'string' ? moment : wallAt(moment.instantUtc, zone).slice(0, 10)

/** A span as read in `zone`; the end's day only when it is another one. */
export function spanText({ start, end }: TimeSpan, zone: string): string {
  const from = dayOf(start, zone)
  if (typeof start === 'string' || typeof end === 'string') {
    // An All-day end is exclusive.
    const last = addDays(dayOf(end, zone), -1)
    return last > from ? `${dayText(from)} – ${dayText(last)}` : dayText(from)
  }
  const to = dayOf(end, zone)
  const time = (moment: typeof start) => wallAt(moment.instantUtc, zone).slice(11, 16)
  return `${dayText(from)}, ${time(start)}${to === from ? '–' : ` – ${dayText(to)}, `}${time(end)}`
}

/** What changed, to go before the values; nothing for a one-off Event. */
export function partText({ part, before }: InvitationChange, zone: string): string {
  if (part === 'event') return ''
  return part === 'series' ? 'Series: ' : `Occurrence of ${dayText(dayOf(before.start, zone))}: `
}

export const placeText = (place: string | null | undefined) => place ?? 'no place'
