// Copyright 2026 hrzlgnm
// SPDX-License-Identifier: MIT

import { cleanup, fireEvent, render, screen, within } from '@testing-library/svelte'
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

test('a disabled picker stays closed and ignores every key', async () => {
  const onchange = vi.fn()
  render(ListPicker, {
    props: { choices, value: 'off', label: 'Disabled', disabled: true, onchange },
  })
  const trigger = screen.getByRole('combobox', { name: 'Disabled' })
  await fireEvent.click(trigger)
  expect(screen.queryByRole('listbox')).toBeNull()
  for (const key of ['ArrowDown', 'ArrowUp', 'Enter', ' ', 'o', 'Escape']) {
    await fireEvent.keyDown(trigger, { key })
  }
  expect(screen.queryByRole('listbox')).toBeNull()
  expect(onchange).not.toHaveBeenCalled()
})

test('an empty list opens, ignores movement and picks nothing', async () => {
  const onchange = vi.fn()
  render(ListPicker, { props: { choices: [], value: 'off', label: 'Empty', onchange } })
  const trigger = screen.getByRole('combobox', { name: 'Empty' })
  await fireEvent.keyDown(trigger, { key: 'Enter' })
  expect(screen.getByRole('listbox', { name: 'Empty' })).toBeTruthy()
  for (const key of ['ArrowDown', 'ArrowUp', 'Home', 'End', 'Enter', ' ']) {
    await fireEvent.keyDown(trigger, { key })
  }
  expect(screen.getByRole('combobox', { name: 'Empty' }).textContent).not.toContain('undefined')
  expect(onchange).not.toHaveBeenCalled()
})

test('closed keyboard keys step, wrap, open and run typeahead', async () => {
  const onchange = vi.fn()
  render(ListPicker, { props: { choices, value: 'off', label: 'Keys', onchange } })
  const trigger = screen.getByRole('combobox', { name: 'Keys' })

  await fireEvent.keyDown(trigger, { key: 'ArrowUp' })
  expect(trigger.textContent).toContain('1 week before')
  expect(onchange).toHaveBeenLastCalledWith('week')

  await fireEvent.keyDown(trigger, { key: 'ArrowDown' })
  expect(trigger.textContent).toContain('Off')
  expect(onchange).toHaveBeenLastCalledWith('off')

  await fireEvent.keyDown(trigger, { key: 'o' })
  await vi.waitFor(() => expect(trigger.textContent).toContain('On the day'))
  expect(onchange).toHaveBeenLastCalledWith('day')

  await fireEvent.keyDown(trigger, { key: '1' })
  await vi.waitFor(() => expect(trigger.textContent).toContain('1 week before'))

  await fireEvent.keyDown(trigger, { key: 'ArrowDown', altKey: true })
  expect(screen.getByRole('listbox', { name: 'Keys' })).toBeTruthy()
  await fireEvent.keyDown(trigger, { key: 'Escape' })
  expect(screen.queryByRole('listbox')).toBeNull()
})

test('the open list handles arrows, Home, End, Space, Tab and typeahead', async () => {
  const { trigger } = await openPicker({ left: 200, width: 90 }, 180)
  const listbox = screen.getByRole('listbox', { name: 'Reminder' })
  const active = () =>
    document.getElementById(trigger.getAttribute('aria-activedescendant')!)?.textContent?.trim()

  await fireEvent.keyDown(trigger, { key: 'End' })
  expect(active()).toBe('1 week before, 09:00')
  await fireEvent.keyDown(trigger, { key: 'ArrowDown' })
  expect(active()).toBe('Off')
  await fireEvent.keyDown(trigger, { key: 'ArrowUp' })
  expect(active()).toBe('1 week before, 09:00')
  await fireEvent.keyDown(trigger, { key: 'Home' })
  expect(active()).toBe('Off')

  const options = within(listbox).getAllByRole('option')
  await fireEvent.mouseEnter(options[1])
  expect(active()).toBe('On the day, 09:00')

  // Multi-character typeahead falls back to the last typed key.
  await fireEvent.keyDown(trigger, { key: 'Home' })
  await fireEvent.keyDown(trigger, { key: 'o' })
  expect(active()).toBe('On the day, 09:00')
  // No label starts with "x1", so the second key alone matches the next one.
  await fireEvent.keyDown(trigger, { key: 'x' })
  await fireEvent.keyDown(trigger, { key: '1' })
  expect(active()).toBe('1 week before, 09:00')

  await fireEvent.keyDown(trigger, { key: ' ' })
  expect(trigger.textContent).toContain('1 week before, 09:00')
  expect(screen.queryByRole('listbox')).toBeNull()

  await fireEvent.keyDown(trigger, { key: 'Enter' })
  expect(screen.getByRole('listbox')).toBeTruthy()
  await fireEvent.keyDown(trigger, { key: 'Tab' })
  expect(screen.queryByRole('listbox')).toBeNull()
})

test('choosing an option by mouse updates the value and closes; the chosen one does not call onchange', async () => {
  const onchange = vi.fn()
  render(ListPicker, { props: { choices, value: 'off', label: 'Mouse', onchange } })
  const trigger = screen.getByRole('combobox', { name: 'Mouse' })
  await fireEvent.click(trigger)
  const options = screen.getAllByRole('option')
  expect(options[1].querySelector('.dot')).toBeNull()
  await fireEvent.mouseDown(screen.getByRole('listbox'))
  await fireEvent.click(options[1])
  expect(trigger.textContent).toContain('On the day')
  expect(onchange).toHaveBeenLastCalledWith('day')
  expect(screen.queryByRole('listbox')).toBeNull()

  await fireEvent.click(trigger)
  await fireEvent.click(screen.getAllByRole('option')[1])
  expect(onchange).toHaveBeenCalledTimes(1)
})

test('the active row is clamped when choices shrink, and disabling closes the list', async () => {
  const { trigger, rerender } = await openPicker({ left: 200, width: 90 }, 180)
  await fireEvent.keyDown(trigger, { key: 'End' })
  expect(trigger.getAttribute('aria-activedescendant')).toMatch(/-option-2$/)

  await rerender({ choices: choices.slice(0, 1) })
  expect(trigger.getAttribute('aria-activedescendant')).toMatch(/-option-0$/)

  await rerender({ disabled: true })
  expect(screen.queryByRole('listbox')).toBeNull()
})

test('pointerdown outside closes the open list, inside keeps it, and Escape stops propagation', async () => {
  const { trigger } = await openPicker({ left: 200, width: 90 }, 180)
  const sawEscape = vi.fn()
  window.addEventListener('keydown', sawEscape)
  await fireEvent.keyDown(trigger, { key: 'Escape' })
  expect(sawEscape).not.toHaveBeenCalled()
  expect(screen.queryByRole('listbox')).toBeNull()
  window.removeEventListener('keydown', sawEscape)

  await fireEvent.click(trigger)
  expect(screen.getByRole('listbox')).toBeTruthy()
  await fireEvent.pointerDown(trigger)
  expect(screen.getByRole('listbox')).toBeTruthy()
  await fireEvent.pointerDown(document.body)
  expect(screen.queryByRole('listbox')).toBeNull()

  // Scroll/resize listeners are no-ops while closed.
  document.dispatchEvent(new Event('scroll'))
  window.dispatchEvent(new Event('resize'))
})

test('a choice that leaves the list while open keeps the active row valid', async () => {
  const { trigger, rerender } = await openPicker({ left: 200, width: 90 }, 180)
  await fireEvent.keyDown(trigger, { key: 'End' })
  await rerender({ choices: [] })
  expect(screen.getByRole('listbox')).toBeTruthy()
  await fireEvent.keyDown(trigger, { key: 'ArrowDown' })
  expect(screen.getByRole('listbox')).toBeTruthy()
})

test('the menu opens above a low trigger and observes its scrolling parent', async () => {
  let callback: ResizeObserverCallback | undefined
  let observed: Element | undefined
  const Original = globalThis.ResizeObserver
  globalThis.ResizeObserver = class {
    constructor(cb: ResizeObserverCallback) {
      callback = cb
    }
    observe(element: Element) {
      observed = element
    }
    disconnect() {}
    unobserve() {}
  } as unknown as typeof ResizeObserver
  try {
    render(ListPicker, {
      props: { choices, value: 'off', label: 'Low', onchange: () => {} },
    })
    const trigger = screen.getByRole('combobox', { name: 'Low' })
    trigger.getBoundingClientRect = () => new DOMRect(100, 650, 80, 30)
    trigger.parentElement!.style.overflowY = 'auto'
    await fireEvent.click(trigger)
    const menu = screen.getByRole('listbox', { name: 'Low' })
    expect(menu.style.bottom).toBe('122px')
    expect(menu.style.top).toBe('')
    expect(observed).toBe(trigger.parentElement)
    callback?.([], {} as ResizeObserver)
    await Promise.resolve()
    await fireEvent.pointerDown(document.body)
    expect(screen.queryByRole('listbox')).toBeNull()
  } finally {
    globalThis.ResizeObserver = Original
  }
})

test('a chosen or offered colour is drawn as a dot', async () => {
  const colored = [
    { value: 'red', label: 'Red', color: '#ff0000' },
    { value: 'plain', label: 'Plain' },
  ]
  render(ListPicker, {
    props: { choices: colored, value: 'red', label: 'Color', onchange: () => {} },
  })
  const trigger = screen.getByRole('combobox', { name: 'Color' })
  expect(trigger.querySelector('.dot')).toBeTruthy()
  await fireEvent.click(trigger)
  const options = screen.getAllByRole('option')
  expect(options[0].querySelector('.dot')).toBeTruthy()
  expect(options[1].querySelector('.dot')).toBeNull()
})

test('picking after the list empties does nothing, and hiding before tick skips scroll', async () => {
  const { trigger, rerender } = await openPicker({ left: 200, width: 90 }, 180)
  await rerender({ choices: [] })
  await fireEvent.keyDown(trigger, { key: 'End' })
  await fireEvent.keyDown(trigger, { key: 'Enter' })
  expect(screen.getByRole('listbox')).toBeTruthy()
  await fireEvent.keyDown(trigger, { key: 'Escape' })
  expect(screen.queryByRole('listbox')).toBeNull()

  await rerender({ choices })
  trigger.dispatchEvent(new MouseEvent('click', { bubbles: true }))
  trigger.dispatchEvent(new KeyboardEvent('keydown', { key: 'Escape', bubbles: true }))
  await Promise.resolve()
  expect(screen.queryByRole('listbox')).toBeNull()
  // Pointerdown while closed has nothing to close.
  await fireEvent.pointerDown(document.body)
})

test('arrow navigation on an empty picker is a no-op when already open', async () => {
  render(ListPicker, { props: { choices: [], value: '', label: 'Empty open', onchange: () => {} } })
  const trigger = screen.getByRole('combobox', { name: 'Empty open' })
  await fireEvent.keyDown(trigger, { key: ' ' })
  await fireEvent.keyDown(trigger, { key: 'Home' })
  await fireEvent.keyDown(trigger, { key: 'ArrowDown' })
  await fireEvent.keyDown(trigger, { key: 'ArrowUp' })
  expect(screen.getByRole('listbox')).toBeTruthy()
})
