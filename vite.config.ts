// Copyright 2026 hrzlgnm
// SPDX-License-Identifier: MIT

import { defineConfig } from 'vitest/config'
import { svelte } from '@sveltejs/vite-plugin-svelte'
import { svelteTesting } from '@testing-library/svelte/vite'

// Tauri serves the dev build on a fixed port and reads the bundle from dist/.
export default defineConfig({
  plugins: [svelte(), svelteTesting()],
  clearScreen: false,
  server: { port: 1420, strictPort: true },
  build: {
    target: 'safari16',
    // In kB. The bundled spelling dictionaries (ADR 0009) alone are 1700, and
    // the webview loads them from the app itself, not over a network.
    chunkSizeWarningLimit: 2500,
  },
  test: {
    environment: 'jsdom',
    css: true,
    setupFiles: ['src/test-setup.ts'],
    // Only with --coverage. Generated bindings and test helpers don't count.
    coverage: {
      include: ['src/**/*.{ts,svelte}'],
      exclude: [
        'src/**/*.test.ts',
        'src/**/testing.ts',
        'src/testing/**',
        'src/test-setup.ts',
        'src/bindings.ts',
      ],
      reporter: ['text-summary', 'lcovonly', 'html'],
    },
  },
})
