// Copyright 2026 hrzlgnm
// SPDX-License-Identifier: MIT

const STOPS =
  ':is(button, input, select, textarea, a[href], [tabindex]):not(:disabled, [tabindex="-1"])'

/** Keeps Tab and Shift+Tab inside the modal dialog handling the event,
 * wrapping around at its ends. Other keys are left alone. */
export function wrapTab(event: KeyboardEvent) {
  if (event.key !== 'Tab') return
  const stops = [...(event.currentTarget as HTMLElement).querySelectorAll<HTMLElement>(STOPS)]
  if (!stops.length) return
  const [first, last] = [stops[0], stops[stops.length - 1]]
  const at = document.activeElement
  if (event.shiftKey && (at === first || !stops.includes(at as HTMLElement))) {
    event.preventDefault()
    last.focus()
  } else if (!event.shiftKey && (at === last || !stops.includes(at as HTMLElement))) {
    event.preventDefault()
    first.focus()
  }
}
