// Copyright 2026 hrzlgnm
// SPDX-License-Identifier: MIT

import { cleanup, render } from '@testing-library/svelte'
import { createRawSnippet, tick } from 'svelte'
import { afterEach, expect, test, vi } from 'vitest'
import Popover from './Popover.svelte'

afterEach(() => cleanup())

test('a half-window width wears half the window and follows a resize', async () => {
  const anchor = document.createElement('button')
  document.body.append(anchor)
  vi.spyOn(anchor, 'getBoundingClientRect').mockReturnValue({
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
    props: { anchor, label: 'Test', width: '50%', onclose: () => {}, children },
  })
  const popover = container.querySelector('[role="dialog"]') as HTMLElement
  expect(popover.style.width).toBe('512px')

  const innerWidth = vi.spyOn(window, 'innerWidth', 'get').mockReturnValue(800)
  window.dispatchEvent(new Event('resize'))
  await tick()
  expect(popover.style.width).toBe('400px')
  innerWidth.mockRestore()
})

test('a pixel width wears exactly that, and an over-wide share is capped by the window', () => {
  const anchor = document.createElement('button')
  document.body.append(anchor)
  vi.spyOn(anchor, 'getBoundingClientRect').mockReturnValue({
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

  const pixel = render(Popover, {
    props: { anchor, label: 'Test', width: 320, onclose: () => {}, children },
  })
  expect((pixel.container.querySelector('[role="dialog"]') as HTMLElement).style.width).toBe(
    '320px',
  )
  cleanup()

  const share = render(Popover, {
    props: { anchor, label: 'Test', width: '150%', onclose: () => {}, children },
  })
  expect((share.container.querySelector('[role="dialog"]') as HTMLElement).style.width).toBe(
    '1000px',
  )
})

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
