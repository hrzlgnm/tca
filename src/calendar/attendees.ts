// Copyright 2026 hrzlgnm
// SPDX-License-Identifier: MIT

// Attendees as the popover writes and reads them.

import type {
  AttendeeInput,
  AttendeeRole,
  AttendeeView,
  DeliveryState,
  Partstat,
} from '../contract'

const PARTSTAT_LABEL: Record<Partstat, string> = {
  accepted: 'accepted',
  declined: 'declined',
  tentative: 'maybe',
  delegated: 'delegated',
  needsAction: 'no answer yet',
  unknown: '',
}

/** What the server says about an Invitation on its way. */
const DELIVERY_LABEL: Record<DeliveryState, string> = {
  pending: 'sending',
  sent: 'sent',
  delivered: 'delivered',
  failed: 'not delivered',
}

/** How someone takes part, where it is not the plain "required". */
export const ROLE_LABEL: Record<AttendeeRole, string> = {
  chair: 'chair',
  required: '',
  optional: 'optional',
  informed: 'for information',
}

/** An attendee's answer and delivery in one line, no role: the editor
 * shows the role it edits beside it. */
export const attendeeStateSummary = ({ partstat, delivery }: AttendeeView) =>
  [PARTSTAT_LABEL[partstat], delivery ? DELIVERY_LABEL[delivery] : ''].filter(Boolean).join(', ')

/** An attendee's role, answer and delivery in one line. */
export const attendeeSummary = (attendee: AttendeeView) =>
  [ROLE_LABEL[attendee.role], attendeeStateSummary(attendee)].filter(Boolean).join(', ')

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

/** Someone by name and address, or by the address alone. */
export const personLabel = (name: string | null | undefined, address: string) =>
  name ? `${name} <${address}>` : address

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
