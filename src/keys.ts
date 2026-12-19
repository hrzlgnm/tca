// Copyright 2026 hrzlgnm
// SPDX-License-Identifier: MIT

/** A keyboard shortcut: one declaration for the palette's badge and the
 *  handler that runs it, so the two cannot drift. */
export interface Shortcut {
  /** The key or chord exactly as printed in the palette, e.g. "n" or "Ctrl ,". */
  label: string
  /** Whether a keyboard event is this shortcut. */
  match: (event: KeyboardEvent) => boolean
}

/** A shortcut on a single key, printed and matched exactly as pressed:
 *  case matters, as `w` and `W` do different things. */
export const keyPress = (pressed: string): Shortcut => ({
  label: pressed,
  match: (event) => event.key === pressed,
})

/** The platform's settings chord (Ctrl+, / Cmd+,): the App opens Accounts on
 *  it, and the palette's Accounts row prints it. */
export const settingsChord: Shortcut = {
  label: 'Ctrl ,',
  match: (event) => event.key === ',' && !event.altKey && (event.ctrlKey || event.metaKey),
}
