// Copyright 2026 hrzlgnm
// SPDX-License-Identifier: MIT

import { vi } from 'vitest'

/** jsdom lays nothing out: this gives an open listbox the width a browser
 * would, from what its widest choice needs and the limits it wears inline.
 * `vi.restoreAllMocks()` takes it back. */
export function layOutListboxes(contentWidth: () => number) {
  vi.spyOn(HTMLElement.prototype, 'offsetWidth', 'get').mockImplementation(function (
    this: HTMLElement,
  ) {
    if (this.getAttribute('role') !== 'listbox') return 0
    const { width, minWidth, maxWidth } = this.style
    const natural = width.endsWith('px') ? parseFloat(width) : contentWidth()
    return Math.max(
      parseFloat(minWidth) || 0,
      Math.min(natural, maxWidth ? parseFloat(maxWidth) : Infinity),
    )
  })
}
