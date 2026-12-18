// Copyright 2026 hrzlgnm
// SPDX-License-Identifier: MIT

import { cleanup, render } from '@testing-library/svelte'
import { createRawSnippet, tick } from 'svelte'
import { afterEach, expect, test, vi } from 'vitest'
import Popover from './Popover.svelte'

afterEach(() => cleanup())

test('a scroll inside the popover does not move it, a scroll of the grid does', async () => {
  const anchor = document.createElement('button')
  document.body.append(anchor)
  const box = vi.spyOn(anchor, 'getBoundingClientRect').mockReturnValue({
    top: 100,
    left: 100,
    right: 140,
    bottom: 120,
    width: 40,
    height: 20,
    x: 100,
    y: 100,
    toJSON: () => ({}),
  })
  const children = createRawSnippet(() => ({ render: () => '<input aria-label="Field" />' }))
  const { container } = render(Popover, {
    props: { anchor, label: 'Test', onclose: () => {}, children },
  })
  const placed = box.mock.calls.length
  expect(placed).toBeGreaterThan(0)

  // A long input scrolling itself: the popover stays where it is.
  container.querySelector('input')!.dispatchEvent(new Event('scroll'))
  await tick()
  expect(box).toHaveBeenCalledTimes(placed)

  // The week grid scrolling behind it: it follows the anchor again.
  document.dispatchEvent(new Event('scroll'))
  await tick()
  expect(box.mock.calls.length).toBeGreaterThan(placed)
})
