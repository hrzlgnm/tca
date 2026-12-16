// Copyright 2026 hrzlgnm
// SPDX-License-Identifier: MIT

// Keeps what is dragged in from other applications from doing anything to
// the window (ADR 0012). Never the only layer: the Rust shell denies the
// navigation itself, also before this has loaded. The week view drags
// Events with pointer events, which are none of this guard's business.

const DRAG_EVENTS = ['dragenter', 'dragover', 'drop'] as const

/** Fields that take dropped text: text inputs and textareas the user can
 * type in. A select takes none. */
const TEXT_FIELD = ['textarea', 'input:not([type])']
  .concat(
    ['text', 'search', 'url', 'email', 'tel', 'password', 'number'].map(
      (type) => `input[type="${type}"]`,
    ),
  )
  .map((field) => `${field}:not(:disabled, [readonly])`)
  .join(', ')

function takesText(target: EventTarget | null) {
  const element = target instanceof Element ? target : (target as Node | null)?.parentElement
  if (!element) return false
  if (element.matches(TEXT_FIELD)) return true
  const host = element.closest('[contenteditable]')
  return host !== null && host.getAttribute('contenteditable') !== 'false'
}

/** Whether a drag carries a file. WebKitGTK lists a file as a URI rather
 * than under `Files` and withholds that URI from the page. While dragging,
 * every URI is withheld, so there only the drop tells a file from a link. */
function holdsFile(type: string, transfer: DataTransfer) {
  if (transfer.types.includes('Files')) return true
  if (type !== 'drop' || !transfer.types.includes('text/uri-list')) return false
  const uris = transfer.getData('text/uri-list')
  return !uris || /^file:/im.test(uris)
}

function guard(event: Event) {
  const transfer = (event as DragEvent).dataTransfer
  // A file is never text to insert, wherever it lands.
  if (takesText(event.target) && !(transfer && holdsFile(event.type, transfer))) return
  event.preventDefault()
  if (transfer) transfer.dropEffect = 'none'
}

/** Cancels external drags over everything but editable text. Listens in the
 * capture phase, so nothing in the page can stop an event before it. */
export function installDragGuard() {
  for (const type of DRAG_EVENTS) window.addEventListener(type, guard, { capture: true })
  return () => {
    for (const type of DRAG_EVENTS) window.removeEventListener(type, guard, { capture: true })
  }
}
