// Copyright 2026 hrzlgnm
// SPDX-License-Identifier: MIT

// Quick create (decision #12): a description typed in the palette, such
// as `Lunch with Ana fri 13-14 @Café Lotte #personal`, read as a draft
// Event. Pure, so it is tested without a DOM.

import type { CalendarView } from '../contract'
import {
  addDays,
  shiftWall,
  wallTime,
  weekday,
  type IsoDate,
  type WallTime,
} from '../shared/layout'

export interface QuickDraft {
  title: string
  start: WallTime
  end: WallTime
  location?: string
  /** `null` when no `#name` matched a Calendar. */
  calendarId: number | null
}

const WEEKDAYS = ['mon', 'tue', 'wed', 'thu', 'fri', 'sat', 'sun']
/** A weekday's name or its usual short forms: `Sunset` is no Sunday. */
const WEEKDAY =
  'mon(?:day)?|tue(?:s(?:day)?)?|wed(?:nesday)?|thu(?:rs(?:day)?)?|fri(?:day)?|sat(?:urday)?|sun(?:day)?'
/** The longest Event quick create makes, in minutes. */
const MAX_MINUTES = 366 * 24 * 60
const TIME = String.raw`(\d{1,2})(?::(\d{2}))?\s*(am|pm)?`

/** Hours and minutes as minutes since midnight, or `null` when they
 * name no time of day. */
function minutesOf(hours: string, minutes: string | undefined, half: string | undefined) {
  let hour = +hours
  const minute = minutes ? +minutes : 0
  if (half) {
    if (hour < 1 || hour > 12) return null
    hour = (hour % 12) + (half.toLowerCase() === 'pm' ? 12 : 0)
  }
  return hour > 23 || minute > 59 ? null : hour * 60 + minute
}

/** Reads `text` as a new Event, relative to `today`. Without a title, or
 * with neither a day nor a time, it is no Event: the palette's commands
 * are typed there too. */
export function parseQuick(
  text: string,
  today: IsoDate,
  calendars: CalendarView[],
): QuickDraft | null {
  let rest = ` ${text} `
  /** Applies `read` to the first match of `pattern` and cuts it out. */
  const take = (pattern: RegExp, read: (match: RegExpMatchArray) => boolean | void) => {
    const match = rest.match(pattern)
    if (!match || read(match) === false) return false
    rest = rest.replace(match[0], ' ')
    return true
  }

  let location: string | undefined
  take(/\s@(.+?)(?=\s#|\s*$)/, (match) => void (location = match[1].trim()))
  let calendarId: number | null = null
  take(/\s#(\S+)/, (match) => {
    const name = match[1].toLowerCase()
    const found = calendars.find((calendar) => calendar.name.toLowerCase().startsWith(name))
    if (!found) return false
    calendarId = found.id
  })

  let day = today
  const dated = take(new RegExp(String.raw`\s(today|tomorrow|${WEEKDAY})(?=\s)`, 'i'), (match) => {
    const word = match[1].toLowerCase()
    if (word === 'tomorrow') day = addDays(today, 1)
    else if (word !== 'today') {
      day = addDays(today, (WEEKDAYS.indexOf(word.slice(0, 3)) - weekday(today) + 7) % 7)
    }
  })

  // The duration first: its number (`for 2 hours`) is no start time.
  let lasting: number | null = null
  take(/\sfor\s+(\d+(?:\.\d+)?)\s*(h|hours?|m|min|minutes?)(?=\s)/i, (match) => {
    lasting = +match[1] * (match[2].toLowerCase().startsWith('h') ? 60 : 1)
  })
  if (lasting !== null && !(lasting > 0 && lasting <= MAX_MINUTES)) return null

  let start = 9 * 60
  let end: number | null = null
  const range = new RegExp(String.raw`\s(?:at\s+)?${TIME}\s*(?:-|–|to)\s*${TIME}(?=\s)`, 'i')
  // Shaped like a range but not one (`13 - 99`): no Event, rather than
  // reading its first number as a start time.
  const ranged = range.test(rest)
  let timed = take(range, (match) => {
    const from = minutesOf(match[1], match[2], match[3] ?? match[6])
    let to = minutesOf(match[4], match[5], match[6] ?? match[3])
    // `11am-1` means 13:00: an end without its own am/pm that would fall
    // before the start takes the other half of the day.
    if (to !== null && from !== null && !match[6] && to <= from && to + 12 * 60 > from) {
      to += 12 * 60
    }
    if (from === null || to === null) return false
    start = from
    end = to > from ? to : to + 24 * 60
  })
  if (ranged && !timed) return null
  if (!timed) {
    timed = take(new RegExp(String.raw`\s(?:at\s+)?${TIME}(?=\s)`, 'i'), (match) => {
      const from = minutesOf(match[1], match[2], match[3])
      if (from === null) return false
      start = from
    })
  }
  // An explicit `at` must name a time: `at 25` (even mid-title) is a
  // mistake, not a title — unless a street suffix follows, an address:
  // `at 25 Main St` parses, `at 25 Please` does not.
  if (
    !timed &&
    /\sat\s+\d/i.test(rest) &&
    !/\b(?:st|street|ave|avenue|rd|road|ln|lane|dr|drive|blvd|boulevard|way|ct|court|pl|place|park|trail|hwy|highway|sq|square|ter|terrace)\b/i.test(
      rest,
    )
  )
    return null
  if (lasting !== null && end === null) end = start + lasting

  const title = rest.replace(/\s+/g, ' ').trim()
  if (!title || !(dated || timed)) return null
  const from = wallTime(day, start)
  return {
    title,
    start: from,
    end: shiftWall(from, (end ?? start + 60) - start),
    ...(location ? { location } : {}),
    calendarId,
  }
}
