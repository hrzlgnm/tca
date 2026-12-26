// Copyright 2026 hrzlgnm
// SPDX-License-Identifier: MIT

import { afterEach } from 'vitest'
import { ENGLISH, showLanguage } from './i18n/i18n.svelte'

// Tests run in English under en-GB, whatever the host speaks; one that
// switches the language leaves the next none of it.
Object.defineProperty(navigator, 'language', { value: 'en-GB', configurable: true })
Object.defineProperty(navigator, 'languages', { value: ['en-GB'], configurable: true })
afterEach(() => showLanguage(ENGLISH))

// jsdom has no Web Animations API, which Svelte's transitions run on: an
// animation that finishes at once keeps them working in tests.
if (!Element.prototype.animate) {
  Element.prototype.animate = function () {
    const animation = {
      onfinish: null as (() => void) | null,
      cancel() {},
      play() {},
      pause() {},
      currentTime: 0,
      startTime: 0,
      finished: Promise.resolve(),
    }
    queueMicrotask(() => animation.onfinish?.())
    return animation as unknown as Animation
  }
}

// jsdom has no ResizeObserver, which `bind:clientHeight` uses; it lays
// nothing out either, so nothing would ever be observed.
globalThis.ResizeObserver ??= class {
  observe() {}
  unobserve() {}
  disconnect() {}
}
