// Copyright 2026 hrzlgnm
// SPDX-License-Identifier: MIT

import { cleanup, fireEvent, render, screen } from '@testing-library/svelte'
import { afterEach, expect, test, vi } from 'vitest'
import { layOutListboxes } from '../testing/listbox-layout'
import ListPicker from './ListPicker.svelte'

afterEach(() => {
  cleanup()
  vi.restoreAllMocks()
})

const choices = [
  { value: 'off', label: 'Off' },
  { value: 'day', label: 'On the day, 09:00' },
  { value: 'week', label: '1 week before, 09:00' },
]

/** An open picker in jsdom's 1024px window, its field and its widest choice
 * as wide as given; `field` can move while it is open. */
async function openPicker(field: { left: number; width: number }, content: number) {
  const wide = { content }
  layOutListboxes(() => wide.content)
  const view = render(ListPicker, { props: { choices, value: 'off', label: 'Reminder' } })
  const trigger = screen.getByRole('combobox', { name: 'Reminder' })
  vi.spyOn(trigger, 'getBoundingClientRect').mockImplementation(
    () => new DOMRect(field.left, 100, field.width, 30),
  )
  await fireEvent.click(trigger)
  const listbox = screen.getByRole('listbox', { name: 'Reminder' })
  const box = () => {
    const left = parseFloat(listbox.style.left)
    return { left, width: listbox.offsetWidth, right: left + listbox.offsetWidth }
  }
  return { ...view, trigger, box, wide }
}

test.each([
  { choice: 'longer than the field', content: 180, width: 180 },
  { choice: 'shorter than the field', content: 40, width: 90 },
])('with a choice $choice, the list is $width px wide at the field', async ({ content, width }) => {
  const { box } = await openPicker({ left: 200, width: 90 }, content)
  expect(box()).toEqual({ left: 200, width, right: 200 + width })
})

test('a choice wider than the window leaves the list 8px inside both edges', async () => {
  const { box } = await openPicker({ left: 200, width: 90 }, 5000)
  expect(box()).toEqual({ left: 8, width: 1008, right: 1016 })
})

test('near a window edge the list shifts to stay 8px inside it', async () => {
  const right = await openPicker({ left: 920, width: 90 }, 180)
  expect(right.box()).toEqual({ left: 836, width: 180, right: 1016 })
  cleanup()

  const left = await openPicker({ left: 2, width: 90 }, 180)
  expect(left.box()).toEqual({ left: 8, width: 180, right: 188 })
})

test('the open list follows a scroll, a resize and new choices, staying in the window', async () => {
  const field = { left: 200, width: 90 }
  const { box, wide, rerender } = await openPicker(field, 180)

  field.left = 900
  document.dispatchEvent(new Event('scroll'))
  await vi.waitFor(() => expect(box()).toEqual({ left: 836, width: 180, right: 1016 }))

  field.left = 60
  vi.spyOn(window, 'innerWidth', 'get').mockReturnValue(200)
  window.dispatchEvent(new Event('resize'))
  await vi.waitFor(() => expect(box()).toEqual({ left: 12, width: 180, right: 192 }))

  wide.content = 150
  await rerender({ choices: choices.slice(0, 2) })
  expect(box()).toEqual({ left: 42, width: 150, right: 192 })
})

test('the keyboard drives the widened list as before', async () => {
  const { trigger } = await openPicker({ left: 200, width: 90 }, 180)
  const active = () =>
    document.getElementById(trigger.getAttribute('aria-activedescendant')!)?.textContent?.trim()
  expect(screen.getByRole('option', { selected: true }).textContent?.trim()).toBe('Off')

  await fireEvent.keyDown(trigger, { key: 'ArrowDown' })
  expect(active()).toBe('On the day, 09:00')
  await fireEvent.keyDown(trigger, { key: '1' })
  expect(active()).toBe('1 week before, 09:00')
  await fireEvent.keyDown(trigger, { key: 'Enter' })
  expect(trigger.getAttribute('aria-expanded')).toBe('false')
  expect(trigger.textContent).toContain('1 week before, 09:00')

  await fireEvent.keyDown(trigger, { key: 'Enter' })
  expect(trigger.getAttribute('aria-expanded')).toBe('true')
  await fireEvent.keyDown(trigger, { key: 'Escape' })
  expect(trigger.getAttribute('aria-expanded')).toBe('false')
  expect(trigger.textContent).toContain('1 week before, 09:00')
})
