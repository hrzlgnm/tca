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
  build: { target: 'safari16' },
  test: { environment: 'jsdom', css: true, setupFiles: ['src/test-setup.ts'] },
})
