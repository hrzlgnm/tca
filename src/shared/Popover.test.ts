// Copyright 2026 hrzlgnm
// SPDX-License-Identifier: MIT

import { cleanup, render } from '@testing-library/svelte'
import { createRawSnippet, tick } from 'svelte'
import { afterEach, expect, test, vi } from 'vitest'
import Popover from './Popover.svelte'

afterEach(() => cleanup())

const children = createRawSnippet(() => ({ render: () => '<input aria-label="Field" />' }))

function mockAnchor() {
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
  return { anchor, box }
}

test('a share of the window wears that share and follows a resize', async () => {
  const { anchor } = mockAnchor()
  const { container } = render(Popover, {
    props: { anchor, label: 'Test', width: '60%', onclose: () => {}, children },
  })
  const popover = container.querySelector('[role="dialog"]') as HTMLElement
  expect(popover.style.width).toBe('614.4px')

  const innerWidth = vi.spyOn(window, 'innerWidth', 'get').mockReturnValue(800)
  window.dispatchEvent(new Event('resize'))
  await tick()
  expect(popover.style.width).toBe('480px')
  innerWidth.mockRestore()
})

test('a pixel width wears exactly that, and an over-wide share is capped by the window', () => {
  const { anchor } = mockAnchor()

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

test('a minimum width holds until the share outgrows it, but never past the window', async () => {
  const { anchor } = mockAnchor()
  const innerWidth = vi.spyOn(window, 'innerWidth', 'get').mockReturnValue(1280)
  const { container } = render(Popover, {
    props: { anchor, label: 'Test', width: '60%', minWidth: 960, onclose: () => {}, children },
  })
  const popover = container.querySelector('[role="dialog"]') as HTMLElement
  expect(popover.style.width).toBe('960px')

  for (const [windowWidth, worn] of [
    [1920, '1152px'],
    [700, '676px'],
  ] as const) {
    innerWidth.mockReturnValue(windowWidth)
    window.dispatchEvent(new Event('resize'))
    await tick()
    expect(popover.style.width).toBe(worn)
  }
  innerWidth.mockRestore()
})

test('a scroll inside the popover does not move it, a scroll of the grid does', async () => {
  const { anchor, box } = mockAnchor()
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
