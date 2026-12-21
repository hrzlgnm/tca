// Copyright 2026 hrzlgnm
// SPDX-License-Identifier: MIT

import { describe, expect, it } from 'vitest'
import type { EventClass } from '../contract'
import { ENTRY_TEXT_LIMIT, calendarEntry, leadingCategory, seedText } from './trackable'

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

describe('seedText', () => {
  it('joins Summary and Description with a period', () => {
    expect(seedText('Standup', 'Sprint goals')).toBe('Standup. Sprint goals')
  })
  it('takes either part alone', () => {
    expect(seedText('Standup', null)).toBe('Standup')
    expect(seedText('  ', 'Sprint goals')).toBe('Sprint goals')
    expect(seedText('', '  ')).toBe('')
  })
  it('adds no second mark after closing punctuation', () => {
    expect(seedText('Done.', 'Notes')).toBe('Done. Notes')
    expect(seedText('Ready?', 'Notes')).toBe('Ready? Notes')
    expect(seedText('Go!', 'Notes')).toBe('Go! Notes')
  })
  it('collapses whitespace and newlines to single spaces', () => {
    expect(seedText(' Plan\n  review ', 'line one\r\n\r\nline\ttwo ')).toBe(
      'Plan review. line one line two',
    )
  })
  it('truncates to the entry-text limit with an ellipsis', () => {
    const seeded = seedText('Standup', 'x'.repeat(2000))
    expect([...seeded]).toHaveLength(ENTRY_TEXT_LIMIT)
    expect(seeded.endsWith('…')).toBe(true)
    expect(seedText('a'.repeat(ENTRY_TEXT_LIMIT), null)).toBe('a'.repeat(ENTRY_TEXT_LIMIT))
  })
})
