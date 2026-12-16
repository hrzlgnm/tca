// Copyright 2026 hrzlgnm
// SPDX-License-Identifier: MIT

// The week view follows the locale's first day; tests run under a
// Monday-first locale unless they store a week-start choice of their own.
Object.defineProperty(navigator, 'language', { value: 'en-GB', configurable: true })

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
