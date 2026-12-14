// Copyright 2026 hrzlgnm
// SPDX-License-Identifier: MIT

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
