// Copyright 2026 hrzlgnm
// SPDX-License-Identifier: MIT

// Attendees as the popover writes and reads them.

import type { AttendeeInput, AttendeeView, DeliveryState, Partstat } from '../contract'

export const PARTSTAT_LABEL: Record<Partstat, string> = {
  accepted: 'accepted',
  declined: 'declined',
  tentative: 'maybe',
  delegated: 'delegated',
  needsAction: 'no answer yet',
  unknown: '',
}

/** What the server says about an Invitation on its way. */
export const DELIVERY_LABEL: Record<DeliveryState, string> = {
  pending: 'sending',
  sent: 'sent',
  delivered: 'delivered',
  failed: 'not delivered',
}

export const sameAddress = (one: string, other: string) => one.toLowerCase() === other.toLowerCase()

/** Reads a typed `ann@example.com` or `Ann Lee <ann@example.com>`; `null`
 * when it holds no address. The core has the final say on what is one. */
export function parseAttendee(text: string): AttendeeInput | null {
  const named = /^(.*)<([^<>]*)>$/.exec(text.trim())
  const address = (named ? named[2] : text).trim().replace(/^mailto:/i, '')
  if (!/^[^\s@<>",;]+@[^\s@<>",;]+$/.test(address)) return null
  const name = named?.[1].trim().replace(/^"(.*)"$/, '$1')
  return { address, name: name || null, role: 'required' }
}

/** The Event's attendees as an edit starts from them. */
export const inputsOf = (attendees: AttendeeView[]): AttendeeInput[] =>
  attendees.map(({ email, name, role }) => ({ address: email, name, role }))

export const sameAttendees = (one: AttendeeInput[], other: AttendeeInput[]) =>
  one.length === other.length &&
  one.every((attendee) => other.some(({ address }) => sameAddress(address, attendee.address)))
