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

/** Whether a key is the one Undo is on: what types z, or on a layout with
 *  other letters (я, ζ) the key in its place. Not that key on every layout: on
 *  QWERTZ it types y, on Dvorak a semicolon. */
const isZ = ({ key, code }: KeyboardEvent) =>
  key.toLowerCase() === 'z' || (code === 'KeyZ' && !/^[\x20-\x7e]$/.test(key))

/** Undo: Shift is Redo's, so it must be up. */
export const undoChord: Shortcut = {
  label: 'Ctrl Z',
  match: (event) =>
    isZ(event) && !event.altKey && !event.shiftKey && (event.ctrlKey || event.metaKey),
}

/** Redo, the same chord with Shift. */
export const redoChord: Shortcut = {
  label: 'Ctrl Shift Z',
  match: (event) =>
    isZ(event) && !event.altKey && event.shiftKey && (event.ctrlKey || event.metaKey),
}

/** The platform's settings chord (Ctrl+, / Cmd+,): the App opens Settings on
 *  it, and the palette's Settings row prints it. */
export const settingsChord: Shortcut = {
  label: 'Ctrl ,',
  match: (event) => event.key === ',' && !event.altKey && (event.ctrlKey || event.metaKey),
}
