// Copyright 2026 hrzlgnm
// SPDX-License-Identifier: MIT

/** How long a transition runs: none when the system asks for reduced motion. */
export const motion = (ms: number) =>
  globalThis.matchMedia?.('(prefers-reduced-motion: reduce)').matches ? 0 : ms
