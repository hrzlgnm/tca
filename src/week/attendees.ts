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

export const sameAddress = (one: string, other: string) => asciiLower(one) === asciiLower(other)
const asciiLower = (text: string) => text.replace(/[A-Z]/g, (letter) => letter.toLowerCase())

/** Reads a typed `ann@example.com` or `Ann Lee <ann@example.com>`; `null`
 * when it holds no address. The core has the final say on what is one. */
export function parseAttendee(text: string): AttendeeInput | null {
  const named = /^(.*)<([^<>]*)>$/.exec(text.trim())
  const address = (named ? named[2] : text).trim().replace(/^mailto:/i, '')
  if (!/^[^\s@<>",;]+@[^\s@<>",;]+$/.test(address)) return null
  // Inside quotes a backslash escapes the character after it.
  const name = named?.[1]
    .trim()
    .replace(/^"(.*)"$/, (_, quoted: string) => quoted.replace(/\\(.)/g, '$1'))
  return { address, name: name || null, role: 'required' }
}

/** The Event's attendees as an edit starts from them. */
export const inputsOf = (attendees: AttendeeView[]): AttendeeInput[] =>
  attendees.map(({ email, name, role }) => ({ address: email, name, role }))

export const sameAttendees = (after: AttendeeInput[], before: AttendeeInput[]) =>
  after.length === before.length &&
  after.every(({ address, name, role }) =>
    before.some(
      (was) =>
        sameAddress(was.address, address) && role === was.role && (name ?? was.name) === was.name,
    ),
  )
