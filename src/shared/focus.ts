// Copyright 2026 hrzlgnm
// SPDX-License-Identifier: MIT

const STOPS =
  ':is(button, input, select, textarea, a[href], [tabindex]):not(:disabled, [tabindex="-1"])'

/** Keeps Tab and Shift+Tab inside the modal dialog handling the event,
 * wrapping around where no stop is left ahead. Other keys are left alone. */
export function wrapTab(event: KeyboardEvent) {
  if (event.key !== 'Tab') return
  const root = event.currentTarget as HTMLElement
  const stops = [...root.querySelectorAll<HTMLElement>(STOPS)]
  if (!stops.length) return
  const at = document.activeElement ?? root
  const ahead = event.shiftKey ? Node.DOCUMENT_POSITION_PRECEDING : Node.DOCUMENT_POSITION_FOLLOWING
  // From the dialog itself (a press on its background focuses it) the browser
  // may start past the last stop, and leave.
  if (at !== root && stops.some((stop) => at.compareDocumentPosition(stop) & ahead)) return
  event.preventDefault()
  stops.at(event.shiftKey ? -1 : 0)!.focus()
}
