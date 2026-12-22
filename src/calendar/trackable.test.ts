// Copyright 2026 hrzlgnm
// SPDX-License-Identifier: MIT

import { describe, expect, it } from 'vitest'
import type { EventClass } from '../contract'
import { calendarEntry, leadingCategory } from './trackable'

const event = (eventClass: EventClass, categories: string[]) => ({
  class: eventClass,
  categories,
})

describe('leadingCategory', () => {
  it('is none without a Category', () => {
    expect(leadingCategory(event('public', []))).toBeNull()
  })
  it('is the only Category', () => {
    expect(leadingCategory(event('public', ['Work']))).toBe('Work')
  })
  it('is the first written of several', () => {
    expect(leadingCategory(event('public', ['Support', 'Work']))).toBe('Support')
  })
})

describe('calendarEntry', () => {
  it('is Trackable only when public, with or without a Category', () => {
    expect(calendarEntry(event('public', ['Work'])).trackable()).toBe(true)
    expect(calendarEntry(event('public', [])).trackable()).toBe(true)
    expect(calendarEntry(event('private', ['Work'])).trackable()).toBe(false)
    expect(calendarEntry(event('confidential', ['Work'])).trackable()).toBe(false)
  })
})
