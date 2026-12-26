// Copyright 2026 hrzlgnm
// SPDX-License-Identifier: MIT

// The Calendars feature (#389): the listed Calendars, the drafts their
// rows edit, and every setting a row saves. Rows live in more than one
// section (each Account's list, Subscriptions), so the feature is this one
// shared state that each `CalendarRow` reads; a run is keyed by its
// Calendar and its failure shows in that row.

import { commands, type ApiError, type CalendarView } from '../contract'
import {
  ALL_DAY_REMINDER_OFFSETS,
  TIMED_REMINDER_OFFSETS,
  allDayReminderParts,
  parseAllDayReminder,
} from '../calendar/reminder-offsets'
import { createPending } from '../shared/pending.svelte'
import { de, en } from '../i18n/catalogs'
import { t } from '../i18n/i18n.svelte'

/** A Read-only Calendar's own Reminders (#375), as the pickers hold them:
 * 'off', a preset as its number string, or 'custom' with the fields beside
 * it: minutes before a timed Event, days before and a clock time for an
 * All-day Event. */
export type ReminderDraft = {
  timed: string
  timedCustom: string
  allDay: string
  allDayDays: string
  allDayTime: string
  silenced: boolean
}

export type Calendars = ReturnType<typeof createCalendars>

/** Which custom Reminder a row's failure refuses, or `null` when it is about
 * something else: a row has one failure for every setting it saves. */
export function refusedReminder(failure: ApiError | null): 'timed' | 'allDay' | null {
  // The language may have changed since the failure was worded.
  for (const { accounts } of [en, de]) {
    const { timedBlank, timedFraction, allDayRefused } = accounts.calendar
    if (failure?.message === timedBlank || failure?.message === timedFraction) return 'timed'
    if (failure?.message === allDayRefused) return 'allDay'
  }
  return null
}

/** The picker value a stored offset seeds: off, a preset, or custom. */
function seedReminder(minutes: number | null | undefined, presets: number[]): string {
  if (minutes == null) return 'off'
  return presets.includes(minutes) ? String(minutes) : 'custom'
}

/** The custom timed field a stored offset seeds, empty unless it is no preset. */
function seedTimedCustom(minutes: number | null | undefined): string {
  return minutes != null && !TIMED_REMINDER_OFFSETS.includes(minutes) ? String(minutes) : ''
}

/** The custom All-day fields a stored offset seeds: its days before and
 * clock time, or no days at 09:00 when it is off or a preset. */
function seedAllDayCustom(
  minutes: number | null | undefined,
): Pick<ReminderDraft, 'allDayDays' | 'allDayTime'> {
  if (minutes == null || ALL_DAY_REMINDER_OFFSETS.includes(minutes)) {
    return { allDayDays: '', allDayTime: '09:00' }
  }
  const { daysBefore, time } = allDayReminderParts(minutes)
  return { allDayDays: String(daysBefore), allDayTime: time }
}

/** The timed picker's offset in minutes; `null` is off. */
function timedDraftOffset(draft: ReminderDraft): number | null {
  if (draft.timed === 'off') return null
  if (draft.timed !== 'custom') return Number(draft.timed)
  const text = draft.timedCustom.trim()
  if (text === '') {
    throw {
      kind: 'validation',
      message: t().accounts.calendar.timedBlank,
    }
  }
  const minutes = Number(text)
  // The core owns the range; a non-integer would otherwise cross the
  // bridge as null and silently clear instead of being refused.
  if (!Number.isInteger(minutes)) {
    throw {
      kind: 'validation',
      message: t().accounts.calendar.timedFraction,
    }
  }
  return minutes
}

/** The All-day picker's offset in minutes; `null` is off. */
function allDayDraftOffset(draft: ReminderDraft): number | null {
  if (draft.allDay === 'off') return null
  if (draft.allDay !== 'custom') return Number(draft.allDay)
  const minutes = parseAllDayReminder(draft.allDayDays, draft.allDayTime)
  if (minutes === null) {
    throw {
      kind: 'validation',
      message: t().accounts.calendar.allDayRefused,
    }
  }
  return minutes
}

/** `refresh` reads the store again and hands the Calendars to `load`. */
export function createCalendars(refresh: () => Promise<void>) {
  let list = $state<CalendarView[]>([])
  // Drafts per Calendar, seeded from the stored value the first time the
  // Calendar is listed: a refresh never clobbers typing.
  const displayNames = $state<Record<number, string>>({})
  const defaultReminders = $state<Record<number, string>>({})
  const reminderDrafts = $state<Record<number, ReminderDraft>>({})
  const pending = createPending<number>()

  const storedDefaultReminder = (id: number) => {
    const stored = list.find((one) => one.id === id)?.defaultReminder
    return stored == null ? '' : String(stored)
  }

  return {
    get list() {
      return list
    },
    displayNames,
    defaultReminders,
    reminderDrafts,
    pending,

    /** The Calendars the store listed; seeds the drafts of new ones. */
    load(listed: CalendarView[]) {
      list = listed
      for (const calendar of listed) {
        if (!(calendar.id in displayNames)) {
          displayNames[calendar.id] = calendar.displayNameOverride ?? ''
        }
        if (!(calendar.id in defaultReminders)) {
          defaultReminders[calendar.id] =
            calendar.defaultReminder === null ? '' : String(calendar.defaultReminder)
        }
        if (!(calendar.id in reminderDrafts)) {
          reminderDrafts[calendar.id] = {
            timed: seedReminder(calendar.calendarReminderTimed, TIMED_REMINDER_OFFSETS),
            timedCustom: seedTimedCustom(calendar.calendarReminderTimed),
            allDay: seedReminder(calendar.calendarReminderAllDay, ALL_DAY_REMINDER_OFFSETS),
            ...seedAllDayCustom(calendar.calendarReminderAllDay),
            silenced: calendar.sourceRemindersSilenced,
          }
        }
      }
    },

    toggleEnabled(calendar: CalendarView, input: HTMLInputElement) {
      return pending.runFor(calendar.id, async () => {
        try {
          await commands.setCalendarDisabled(calendar.id, !input.checked)
        } catch (err) {
          // Restore the persisted state directly: re-reading the store (in
          // the finally) may not re-render the checkbox when its cached
          // value already matches the stale list.
          input.checked = !calendar.disabled
          throw err
        } finally {
          await refresh()
        }
      })
    },

    toggleHidden(calendar: CalendarView, input: HTMLInputElement) {
      return pending.runFor(calendar.id, async () => {
        try {
          await commands.setCalendarHidden(calendar.id, !input.checked)
        } catch (err) {
          input.checked = !calendar.hidden
          throw err
        } finally {
          await refresh()
        }
      })
    },

    saveDisplayName(calendar: CalendarView) {
      return pending.runFor(calendar.id, async () => {
        const draft = (displayNames[calendar.id] ?? '').trim()
        await commands.setCalendarDisplayName(calendar.id, draft)
        // Reflect the trimmed name unless typing continued during the save.
        if ((displayNames[calendar.id] ?? '').trim() === draft) {
          displayNames[calendar.id] = draft
        }
        await refresh()
      })
    },

    saveCalendarReminder(calendar: CalendarView) {
      return pending.runFor(calendar.id, async () => {
        const draft = reminderDrafts[calendar.id]
        await commands.setCalendarReminder(
          calendar.id,
          timedDraftOffset(draft),
          allDayDraftOffset(draft),
          draft.silenced,
        )
        await refresh()
      })
    },

    saveDefaultReminder(calendar: CalendarView) {
      return pending.runFor(calendar.id, async () => {
        const raw = (defaultReminders[calendar.id] ?? '').trim()
        const minutes = raw === '' ? null : Number(raw)
        // The core owns the range; a non-integer would otherwise cross the
        // bridge as null and silently clear instead of being refused.
        if (minutes !== null && !Number.isInteger(minutes)) {
          throw {
            kind: 'validation',
            message: t().accounts.calendar.defaultFraction,
          }
        }
        try {
          await commands.setCalendarDefaultReminder(calendar.id, minutes)
        } catch (err) {
          // A refusal leaves the store as it was, but an overlapping save may
          // have stored a newer value than this row was captured with: read
          // the list again before putting its value back, unless typing
          // continued meanwhile.
          await refresh()
          if ((defaultReminders[calendar.id] ?? '').trim() === raw) {
            defaultReminders[calendar.id] = storedDefaultReminder(calendar.id)
          }
          throw err
        }
        if ((defaultReminders[calendar.id] ?? '').trim() === raw) {
          defaultReminders[calendar.id] = minutes === null ? '' : String(minutes)
        }
        await refresh()
      })
    },

    /** Clears the Default Reminder; resolves `true` once it is gone. */
    async clearDefaultReminder(calendar: CalendarView): Promise<boolean> {
      // What the field held when Clear was pressed: typing that starts while
      // the command runs is newer and stays.
      const submitted = defaultReminders[calendar.id] ?? ''
      let cleared = false
      await pending.runFor(calendar.id, async () => {
        try {
          await commands.setCalendarDefaultReminder(calendar.id, null)
        } catch (err) {
          // As with Save: a refusal leaves the store as it was, so show that.
          await refresh()
          if ((defaultReminders[calendar.id] ?? '') === submitted) {
            defaultReminders[calendar.id] = storedDefaultReminder(calendar.id)
          }
          throw err
        }
        if ((defaultReminders[calendar.id] ?? '') === submitted) defaultReminders[calendar.id] = ''
        await refresh()
        cleared = true
      })
      return cleared
    },

    // One default Calendar for new Events (#238), shared by every Account's
    // list: choosing another replaces it. Disabled, read-only or hidden
    // Calendars can still be marked; creation falls back safely when the
    // default can't take an Event.
    makeDefault(calendar: CalendarView) {
      // Optimistic: the group shows the new choice at once, and a failed save
      // puts the persisted one back (the refresh below has the last word).
      const previousDefaultId = list.find((c) => c.isDefault)?.id
      list = list.map((c) => ({ ...c, isDefault: c.id === calendar.id }))
      return pending.runFor(calendar.id, async () => {
        try {
          await commands.setCalendarDefault(calendar.id)
        } catch (err) {
          // Revert only the choice: a field another save changed meanwhile
          // stays as it landed.
          list = list.map((c) => ({ ...c, isDefault: c.id === previousDefaultId }))
          throw err
        } finally {
          await refresh()
        }
      })
    },

    // Colour is a local display preference: a click saves it at once, and
    // the row always shows what the store kept, a failed save included.
    // A Calendar with a save in flight keeps its swatches disabled until
    // the refreshed list lands, so a second pick can't be compared against
    // the stale colour and silently discarded.
    pickColor(calendar: CalendarView, color: string, input?: HTMLInputElement) {
      if (calendar.color === color || pending.running(calendar.id)) {
        // A native picker keeps the value it was given: put the stored one back.
        if (input) input.value = calendar.color
        return
      }
      // Optimistic: the pick shows at once. The refresh below has the last
      // word, and a failed save puts the stored colour back.
      const previous = calendar.color
      list = list.map((c) => (c.id === calendar.id ? { ...c, color } : c))
      return pending.runFor(calendar.id, async () => {
        try {
          await commands.setCalendarColor(calendar.id, color)
        } catch (err) {
          list = list.map((c) => (c.id === calendar.id ? { ...c, color: previous } : c))
          if (input) input.value = previous
          throw err
        } finally {
          await refresh()
        }
      })
    },
  }
}
