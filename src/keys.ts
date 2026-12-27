// Copyright 2026 hrzlgnm
// SPDX-License-Identifier: MIT

/** A keyboard shortcut: one declaration for the palette's badge, the
 *  shortcuts help and the handler that runs it, so they cannot drift. */
export interface Shortcut {
  /** The key or chord exactly as printed in the palette, e.g. "n" or "Ctrl ,". */
  label: string
  /** Whether a keyboard event is this shortcut. */
  match: (event: KeyboardEvent) => boolean
}

/** A shortcut on a single key, printed and matched exactly as pressed:
 *  case matters, as `w` and `W` do different things. */
const keyPress = (pressed: string): Shortcut => ({
  label: pressed,
  match: (event) => event.key === pressed,
})

/** Whether a key is a letter's: what types it, or on a layout with other
 *  letters (я, ζ) the key in its place. Not that key on every layout: on
 *  QWERTZ the one for z types y, on Dvorak a semicolon. */
const isLetter = ({ key, code }: KeyboardEvent, letter: string) =>
  key.toLowerCase() === letter ||
  (code === `Key${letter.toUpperCase()}` && !/^[\x20-\x7e]$/.test(key))

/** A letter with Ctrl or Cmd, and Shift only where the chord asks for it. */
const letterChord = (letter: string, shift = false): Shortcut => ({
  label: `Ctrl ${shift ? 'Shift ' : ''}${letter.toUpperCase()}`,
  match: (event) =>
    isLetter(event, letter) &&
    !event.altKey &&
    event.shiftKey === shift &&
    (event.ctrlKey || event.metaKey),
})

/** The week view's single keys. */
export const helpKey = keyPress('?')
export const paletteKey = keyPress('/')
export const themeKey = keyPress('d')
export const todayKey = keyPress('t')
export const previousWeekKey = keyPress('h')
export const nextWeekKey = keyPress('l')
export const pickWeekKey = keyPress('m')
export const weekendKey = keyPress('W')
export const nextViewKey = keyPress('w')
export const newEventKey = keyPress('n')
export const newEntryKey = keyPress('b')
export const absenceKey = keyPress('a')
export const trackKey = keyPress('c')

/** Opens the palette, as `paletteKey` does. */
export const paletteChord: Shortcut = {
  label: 'Ctrl K',
  match: (event) => (event.ctrlKey || event.metaKey) && event.key.toLowerCase() === 'k',
}

/** Undo: Shift is Redo's, so it must be up. */
export const undoChord = letterChord('z')

/** Redo, the same chord with Shift. */
export const redoChord = letterChord('z', true)

/** Copies the selected Event or the focused Time entry. */
export const copyChord = letterChord('c')

/** Pastes what was copied. */
export const pasteChord = letterChord('v')

/** The platform's settings chord (Ctrl+, / Cmd+,): the App opens Settings on
 *  it, and the palette's Settings row prints it. */
export const settingsChord: Shortcut = {
  label: 'Ctrl ,',
  match: (event) => event.key === ',' && !event.altKey && (event.ctrlKey || event.metaKey),
}
