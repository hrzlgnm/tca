<script lang="ts" module>
  /** A section of Accounts the keyboard can land in when it opens. */
  export type AccountsFocus = 'subscribe'
</script>

<script lang="ts">
  import { onMount, tick, type Snippet } from 'svelte'
  import AccountsLoading from './AccountsLoading.svelte'
  import KnownWords from './KnownWords.svelte'
  import Subscriptions from './accounts/Subscriptions.svelte'
  import './accounts/accounts.css'
  import ListPicker from './week/ListPicker.svelte'
  import type { Choice } from './week/choice'
  import {
    ALL_DAY_REMINDER_OFFSETS,
    TIMED_REMINDER_OFFSETS,
    reminderOffsetLabel,
  } from './week/reminder-offsets'
  import {
    addAccount,
    CALENDAR_COLORS,
    CoreEvent,
    apiError,
    getCategoryColors,
    listAccounts,
    listCalendars,
    listKnownCategories,
    logInAgain,
    onCoreEvent,
    previewAccountSetup,
    removeAccount,
    setCalendarColor,
    setCalendarDefault,
    setCalendarDefaultReminder,
    setCalendarDisabled,
    setCalendarDisplayName,
    setCalendarHidden,
    setCalendarReminder,
    setCategoryColor,
    type Account,
    type CalendarView,
    type CategoryColorView,
    type ApiError,
    type SetupForm,
    SUBSCRIPTION_KIND_LABELS,
  } from './api'

  /** Whether a lookup, add, login or removal is still running: whoever
   * shows this screen keeps it open until they settle. `focus` puts the
   * keyboard in a section once the screen opens. */
  let {
    working = $bindable(false),
    compact = false,
    focus = null,
  }: { working?: boolean; compact?: boolean; focus?: AccountsFocus | null } = $props()

  let accounts = $state<Account[]>([])
  let calendars = $state<CalendarView[]>([])
  let categoryColors = $state<CategoryColorView[]>([])
  let knownCategories = $state<string[]>([])
  let loading = $state(true)
  // Display name drafts per Calendar, seeded from its stored override the
  // first time the Calendar is listed; a refresh never clobbers typing.
  let displayNames = $state<Record<number, string>>({})
  // Default Reminder drafts per Calendar, seeded like the Display names: a
  // refresh never clobbers typing.
  let defaultReminders = $state<Record<number, string>>({})
  // A Read-only Calendar's own Reminders (#375), as the pickers hold them:
  // 'off', a preset as its number string, or 'custom' with its minutes in
  // the field beside it. Seeded once per Calendar, like the drafts above.
  type ReminderDraft = {
    timed: string
    timedCustom: string
    allDay: string
    allDayCustom: string
    silenced: boolean
  }
  let reminderDrafts = $state<Record<number, ReminderDraft>>({})
  let address = $state('')
  let username = $state('')
  let usernameEdited = $state(false)
  let advancedUrl = $state('')
  let showAdvanced = $state(false)
  let password = $state('')
  let resolvedUrl = $state<string | null>(null)
  let busy = $state(false)
  let error = $state<ApiError | null>(null)
  // Kept apart from setup errors, so a list that loads again clears only its own.
  let listError = $state<ApiError | null>(null)
  let notice = $state('')
  let relogin = $state<Record<number, string>>({})
  let accountErrors = $state<Record<number, string>>({})
  // Accounts with a re-login running: a second one could finish first and
  // be overwritten by the older password.
  let loggingIn = $state<Record<number, boolean>>({})
  let removing = $state(0)
  // A Known words import in the settings section below is work too: leaving
  // would hide its answer, so it counts like a running account operation.
  let knownWordsWorking = $state(false)
  // Subscriptions run their own work, which counts like an account operation.
  let subscriptionsWorking = $state(false)
  $effect(() => {
    working =
      busy ||
      removing > 0 ||
      subscriptionsWorking ||
      Object.values(loggingIn).some(Boolean) ||
      knownWordsWorking
  })
  const accountCalendars = $derived(calendars.filter((calendar) => !calendar.subscription))
  const subscribedCalendars = $derived(calendars.filter((calendar) => calendar.subscription))

  const form = (): SetupForm => ({
    address,
    username,
    advancedUrl: showAdvanced && advancedUrl.trim() ? advancedUrl.trim() : null,
  })

  // Refreshes can finish out of order; only the newest may set the list.
  let refreshes = 0
  async function refresh() {
    const current = ++refreshes
    // The pulls settle independently: a failed Calendar pull must not
    // discard Accounts that loaded fine (and vice versa).
    const [listedAccounts, listedCalendars, colors, known] = await Promise.allSettled([
      listAccounts(),
      listCalendars(),
      getCategoryColors(),
      listKnownCategories(),
    ])
    if (current !== refreshes) return
    if (listedAccounts.status === 'fulfilled') accounts = listedAccounts.value
    if (colors.status === 'fulfilled' && Array.isArray(colors.value)) categoryColors = colors.value
    if (known.status === 'fulfilled' && Array.isArray(known.value)) knownCategories = known.value
    if (listedCalendars.status === 'fulfilled') {
      calendars = listedCalendars.value
      for (const calendar of listedCalendars.value) {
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
            timedCustom: seedCustom(calendar.calendarReminderTimed, TIMED_REMINDER_OFFSETS),
            allDay: seedReminder(calendar.calendarReminderAllDay, ALL_DAY_REMINDER_OFFSETS),
            allDayCustom: seedCustom(calendar.calendarReminderAllDay, ALL_DAY_REMINDER_OFFSETS),
            silenced: calendar.sourceRemindersSilenced,
          }
        }
      }
    }
    let failed: unknown = null
    for (const result of [listedAccounts, listedCalendars, colors, known]) {
      if (result.status === 'rejected') {
        failed = result.reason
        break
      }
    }
    listError = failed === null ? null : apiError(failed)
    loading = false
  }

  // A sync can mark an Account needs-login (or clear it after a re-login
  // elsewhere), rename or remove a Calendar: every run end announces
  // `calendarChanged`, so this one pull keeps the view on the store. The
  // `syncStatusChanged` snapshots carry per-Calendar progress and must not
  // trigger these settings reads.
  onMount(() => {
    const stopCalendars = onCoreEvent(CoreEvent.calendarChanged, () => refresh())
    // Registration is async: pull the list only once it lands, so a
    // change announced in the gap is read from the store by that first
    // pull instead of missed by the listener.
    void stopCalendars.then(
      () => refresh(),
      () => refresh(),
    )
    return () => stopCalendars.then((unlisten) => unlisten())
  })

  onMount(() => {
    if (focus !== 'subscribe') return
    // After the dialog placed its own initial focus.
    requestAnimationFrame(() => {
      const field = document.getElementById('subscription-url')
      field?.scrollIntoView?.({ block: 'center' })
      field?.focus()
    })
  })

  /** A URL's host only: a feed URL can be a secret capability, so the
   * whole of it is never shown. */
  function hostOf(url: string): string {
    try {
      return new URL(url).host
    } catch {
      return ''
    }
  }

  const toggleHidden = (calendar: CalendarView, event: Event) =>
    run(async () => {
      const input = event.currentTarget as HTMLInputElement
      try {
        await setCalendarHidden(calendar.id, !input.checked)
      } catch (err) {
        input.checked = !calendar.hidden
        throw err
      } finally {
        await refresh()
      }
    })

  /** When a Subscription last refreshed, in plain words. */
  function refreshedText(at: string | null): string {
    if (!at) return 'Not refreshed yet'
    const when = new Date(at)
    if (Number.isNaN(when.getTime())) return 'Not refreshed yet'
    return `Refreshed ${when.toLocaleString(undefined, { dateStyle: 'medium', timeStyle: 'short' })}`
  }

  // A password belongs to the server it was typed for: forget it with that server.
  function forgetServer() {
    resolvedUrl = null
    password = ''
  }

  function onAddress() {
    forgetServer()
    if (!usernameEdited) {
      const at = address.indexOf('@')
      username = at > 0 && !address.includes('/') ? address.slice(0, at).trim() : ''
    }
  }

  // Controls can overlap (toggle while a save runs): `busy` stays set
  // until every accepted operation settles, not just the first to finish.
  let pendingRuns = 0
  async function run(step: () => Promise<void>) {
    pendingRuns++
    busy = true
    error = null
    notice = ''
    try {
      await step()
    } catch (err) {
      error = apiError(err)
      // Discovery can land on a server that isn't CalDAV (it can't tell
      // without a login); let the user name the right URL instead.
      if (error.tried?.length) showAdvanced = true
    } finally {
      if (--pendingRuns === 0) busy = false
    }
  }

  const resolve = () =>
    run(async () => {
      resolvedUrl = (await previewAccountSetup(form())).url
    })

  const add = () =>
    run(async () => {
      if (!resolvedUrl) return
      const added = await addAccount(form(), resolvedUrl, password)
      notice = `${address.trim()} added with ${added.calendars.join(', ') || 'no Calendars'}.`
      address = username = advancedUrl = password = ''
      usernameEdited = showAdvanced = false
      resolvedUrl = null
      await refresh()
    })

  async function reLogIn(account: Account) {
    if (loggingIn[account.id]) return
    loggingIn[account.id] = true
    try {
      await logInAgain(account.id, relogin[account.id] ?? '')
      relogin[account.id] = ''
      accountErrors[account.id] = ''
      await refresh()
    } catch (err) {
      accountErrors[account.id] = apiError(err).message
    } finally {
      loggingIn[account.id] = false
    }
  }

  async function remove(account: Account) {
    if (account.unsyncedChanges > 0) {
      const ok = window.confirm(
        `${account.unsyncedChanges} changes in ${account.emailAddress} are not synced yet and will be lost. Remove it anyway?`,
      )
      if (!ok) return
    }
    removing++
    try {
      await removeAccount(account.id)
      await refresh()
    } catch (err) {
      accountErrors[account.id] = apiError(err).message
    } finally {
      removing--
    }
  }

  const toggleEnabled = (calendar: CalendarView, event: Event) =>
    run(async () => {
      const input = event.currentTarget as HTMLInputElement
      try {
        await setCalendarDisabled(calendar.id, !input.checked)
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

  const saveDisplayName = (calendar: CalendarView) =>
    run(async () => {
      const draft = (displayNames[calendar.id] ?? '').trim()
      await setCalendarDisplayName(calendar.id, draft)
      // Reflect the trimmed name unless typing continued during the save.
      if ((displayNames[calendar.id] ?? '').trim() === draft) {
        displayNames[calendar.id] = draft
      }
      await refresh()
    })

  const timedReminderChoices: Choice<string>[] = [
    { value: 'off', label: 'Off' },
    ...TIMED_REMINDER_OFFSETS.map((minutes) => ({
      value: String(minutes),
      label: reminderOffsetLabel(minutes, false),
    })),
    { value: 'custom', label: 'Custom…' },
  ]
  const allDayReminderChoices: Choice<string>[] = [
    { value: 'off', label: 'Off' },
    ...ALL_DAY_REMINDER_OFFSETS.map((minutes) => ({
      value: String(minutes),
      label: reminderOffsetLabel(minutes, true),
    })),
    { value: 'custom', label: 'Custom…' },
  ]
  /** The picker value a stored offset seeds: off, a preset, or custom. */
  function seedReminder(minutes: number | null, presets: number[]): string {
    if (minutes === null) return 'off'
    return presets.includes(minutes) ? String(minutes) : 'custom'
  }
  /** The custom field a stored offset seeds, empty unless it is no preset. */
  function seedCustom(minutes: number | null, presets: number[]): string {
    return minutes !== null && !presets.includes(minutes) ? String(minutes) : ''
  }
  /** A picker's offset in minutes; `null` is off. */
  function reminderMinutes(choice: string, custom: string): number | null {
    if (choice === 'off') return null
    if (choice !== 'custom') return Number(choice)
    const text = custom.trim()
    if (text === '') {
      throw {
        kind: 'validation',
        message: 'Enter the custom minutes, or choose Off',
      }
    }
    const minutes = Number(text)
    // The core owns the range; a non-integer would otherwise cross the
    // bridge as null and silently clear instead of being refused.
    if (!Number.isInteger(minutes)) {
      throw {
        kind: 'validation',
        message: 'A Calendar Reminder must be whole minutes',
      }
    }
    return minutes
  }
  const saveCalendarReminder = (calendar: CalendarView) =>
    run(async () => {
      const draft = reminderDrafts[calendar.id]
      await setCalendarReminder(
        calendar.id,
        reminderMinutes(draft.timed, draft.timedCustom),
        reminderMinutes(draft.allDay, draft.allDayCustom),
        draft.silenced,
      )
      await refresh()
    })

  /** What a Default Reminder offset reads as, in plain words. */
  function reminderSummary(value: string): string {
    const text = value.trim()
    if (text === '') return 'No default'
    const minutes = Number(text)
    if (!Number.isInteger(minutes)) return 'Whole minutes only'
    if (minutes === 0) return 'At start'
    let rest = Math.abs(minutes)
    const days = Math.floor(rest / 1440)
    rest %= 1440
    const hours = Math.floor(rest / 60)
    rest %= 60
    const parts: string[] = []
    if (days) parts.push(`${days} day${days === 1 ? '' : 's'}`)
    if (hours) parts.push(`${hours} h`)
    if (rest) parts.push(`${rest} min`)
    return `${parts.join(' ')} ${minutes > 0 ? 'before' : 'after'} start`
  }

  const saveDefaultReminder = (calendar: CalendarView) =>
    run(async () => {
      const raw = (defaultReminders[calendar.id] ?? '').trim()
      const minutes = raw === '' ? null : Number(raw)
      // The core owns the range; a non-integer would otherwise cross the
      // bridge as null and silently clear instead of being refused.
      if (minutes !== null && !Number.isInteger(minutes)) {
        throw {
          kind: 'validation',
          message: 'A Default Reminder must be whole minutes',
        }
      }
      try {
        await setCalendarDefaultReminder(calendar.id, minutes)
      } catch (err) {
        // A refusal leaves the store as it was, but an overlapping save may
        // have stored a newer value than this row was captured with: read
        // the list again before putting its value back, unless typing
        // continued meanwhile.
        await refresh()
        if ((defaultReminders[calendar.id] ?? '').trim() === raw) {
          const stored = calendars.find((one) => one.id === calendar.id)?.defaultReminder
          defaultReminders[calendar.id] = stored == null ? '' : String(stored)
        }
        throw err
      }
      if ((defaultReminders[calendar.id] ?? '').trim() === raw) {
        defaultReminders[calendar.id] = minutes === null ? '' : String(minutes)
      }
      await refresh()
    })

  const clearDefaultReminder = (calendar: CalendarView) => {
    // What the field held when Clear was pressed: typing that starts while
    // the command runs is newer and stays.
    const submitted = defaultReminders[calendar.id] ?? ''
    return run(async () => {
      try {
        await setCalendarDefaultReminder(calendar.id, null)
      } catch (err) {
        // As with Save: a refusal leaves the store as it was, so show that.
        await refresh()
        if ((defaultReminders[calendar.id] ?? '') === submitted) {
          const stored = calendars.find((one) => one.id === calendar.id)?.defaultReminder
          defaultReminders[calendar.id] = stored == null ? '' : String(stored)
        }
        throw err
      }
      if ((defaultReminders[calendar.id] ?? '') === submitted) defaultReminders[calendar.id] = ''
      await refresh()
      // The Clear button unmounted with the value: keep keyboard users in
      // the field it belonged to instead of dropping them on the page.
      await tick()
      if (document.activeElement === document.body) {
        document.getElementById(`default-reminder-${calendar.id}`)?.focus()
      }
    })
  }

  // One default Calendar for new Events (#238), shared by every Account's
  // list: choosing another replaces it. Disabled, read-only or hidden
  // Calendars can still be marked; creation falls back safely when the
  // default can't take an Event.
  const makeDefault = (calendar: CalendarView) => {
    // Optimistic: the group shows the new choice at once, and a failed save
    // puts the persisted one back (the refresh below has the last word).
    const previousDefaultId = calendars.find((c) => c.isDefault)?.id
    calendars = calendars.map((c) => ({ ...c, isDefault: c.id === calendar.id }))
    return run(async () => {
      try {
        await setCalendarDefault(calendar.id)
      } catch (err) {
        // Revert only the choice: a field another save changed meanwhile
        // stays as it landed.
        calendars = calendars.map((c) => ({ ...c, isDefault: c.id === previousDefaultId }))
        throw err
      } finally {
        await refresh()
      }
    })
  }

  // Colour is a local display preference: a click saves it at once, and
  // the row always shows what the store kept, a failed save included.
  // Calendars with a save in flight keep their swatches disabled until the
  // refreshed list lands, so a second pick can't be compared against the
  // stale colour and silently discarded.
  let colorPending = $state<ReadonlySet<number>>(new Set())
  // A colour is one opaque hex value: the presets are only swatches for it.
  // Compared case-insensitively because the core stores lowercase, so an
  // older uppercase value still marks its preset.
  const sameColor = (a: string | undefined, b: string) => a?.toLowerCase() === b.toLowerCase()
  const isPreset = (color: string | undefined) =>
    CALENDAR_COLORS.some((swatch) => sameColor(color, swatch.hex))
  const pickColor = (calendar: CalendarView, color: string, input?: HTMLInputElement) => {
    if (sameColor(calendar.color, color) || colorPending.has(calendar.id)) {
      // A native picker keeps the value it was given: put the stored one back.
      if (input) input.value = calendar.color
      return
    }
    colorPending = new Set(colorPending).add(calendar.id)
    // Optimistic: the pick shows at once. The refresh below has the last
    // word, and a failed save puts the stored colour back.
    const previous = calendar.color
    calendars = calendars.map((c) => (c.id === calendar.id ? { ...c, color } : c))
    return run(async () => {
      try {
        await setCalendarColor(calendar.id, color)
      } catch (err) {
        calendars = calendars.map((c) => (c.id === calendar.id ? { ...c, color: previous } : c))
        if (input) input.value = previous
        throw err
      } finally {
        await refresh()
        const pending = new Set(colorPending)
        pending.delete(calendar.id)
        colorPending = pending
      }
    })
  }

  // Categories: the union of the ones on stored Events and the ones with a
  // colour, so a coloured Category survives its last Event. Case aside,
  // they are one Category; the first spelling shown wins.
  const categoryNames = $derived.by(() => {
    const names: string[] = []
    for (const name of [...knownCategories, ...categoryColors.map((one) => one.name)]) {
      if (!names.some((seen) => seen.toLowerCase() === name.toLowerCase())) names.push(name)
    }
    return names.sort((a, b) => a.localeCompare(b, undefined, { sensitivity: 'base' }))
  })
  const categoryColorOf = $derived(
    new Map(categoryColors.map((one) => [one.name.toLowerCase(), one.color])),
  )
  let categoryPending = $state<ReadonlySet<string>>(new Set())
  // A Category without a colour still needs a value for the native picker.
  const NEUTRAL_COLOR = '#808080'
  const pickCategoryColor = (category: string, color: string | null, input?: HTMLInputElement) => {
    const key = category.toLowerCase()
    const stored = categoryColorOf.get(key) ?? null
    // A native picker keeps the value it was given: put the stored one back.
    const reset = () => {
      if (input) input.value = stored ?? NEUTRAL_COLOR
    }
    if (categoryPending.has(key)) {
      reset()
      return
    }
    if (sameColor(stored ?? undefined, color ?? '') || (color === null && stored === null)) {
      reset()
      return
    }
    categoryPending = new Set(categoryPending).add(key)
    // Optimistic: the pick shows at once, and a failed save puts the
    // stored colour back (the refresh below has the last word either way).
    const show = (value: string | null) => {
      if (value === null) {
        categoryColors = categoryColors.filter((one) => one.name.toLowerCase() !== key)
        return
      }
      categoryColors = categoryColors.some((one) => one.name.toLowerCase() === key)
        ? categoryColors.map((one) =>
            one.name.toLowerCase() === key ? { ...one, color: value } : one,
          )
        : [...categoryColors, { name: category, color: value }]
    }
    show(color)
    return run(async () => {
      try {
        await setCategoryColor(category, color)
      } catch (err) {
        show(stored)
        reset()
        throw err
      } finally {
        await refresh()
        const pending = new Set(categoryPending)
        pending.delete(key)
        categoryPending = pending
      }
    })
  }
</script>

{#snippet calendarRow(calendar: CalendarView, extra?: Snippet<[CalendarView]>)}
  <li class="calendar">
    <div class="row">
      <span class="cname">{calendar.name}</span>
      {#if calendar.serverName !== calendar.name}
        <span class="meta">
          {calendar.subscription ? 'Published name' : 'Server name'}: {calendar.serverName}
        </span>
      {/if}
      {#if calendar.gone}<span class="badge">Gone</span>{/if}
      {#if calendar.disabled}<span class="badge">Disabled</span>{/if}
      {#if calendar.hidden}<span class="badge">Hidden</span>{/if}
      {#if calendar.readOnly}<span class="badge">
          <span aria-hidden="true">👁️</span> Read-only
        </span>{/if}
    </div>
    {#if calendar.subscription}
      <div class="meta">
        {SUBSCRIPTION_KIND_LABELS[calendar.subscription.kind]}
        · {hostOf(calendar.subscription.url)} · {refreshedText(calendar.subscription.lastRefresh)}
      </div>
    {/if}
    {#if !calendar.gone}
      <div class="row">
        <label class="row">
          <input
            type="checkbox"
            checked={!calendar.disabled}
            aria-label={`Enable ${calendar.name}`}
            onchange={(event) => toggleEnabled(calendar, event)}
          />
          Enabled
        </label>
        <form class="row" onsubmit={(e) => (e.preventDefault(), saveDisplayName(calendar))}>
          <input
            aria-label={`Display name for ${calendar.name}`}
            placeholder={calendar.serverName}
            bind:value={displayNames[calendar.id]}
          />
          <button type="submit">Save</button>
        </form>
      </div>
      {#if calendar.readOnly && reminderDrafts[calendar.id]}
        {@const reminder = reminderDrafts[calendar.id]}
        <form
          class="row reminder-calendar"
          onsubmit={(e) => (e.preventDefault(), saveCalendarReminder(calendar))}
        >
          <div class="reminder-kind">
            <span>Timed</span>
            <ListPicker
              label={`Reminder for timed Events in ${calendar.name}`}
              choices={timedReminderChoices}
              bind:value={reminder.timed}
            />
            {#if reminder.timed === 'custom'}
              <input
                type="number"
                aria-label={`Custom minutes for timed Events in ${calendar.name}`}
                value={reminder.timedCustom}
                oninput={(event) => (reminder.timedCustom = event.currentTarget.value)}
              />
            {/if}
          </div>
          <div class="reminder-kind">
            <span>All-day</span>
            <ListPicker
              label={`Reminder for All-day Events in ${calendar.name}`}
              choices={allDayReminderChoices}
              bind:value={reminder.allDay}
            />
            {#if reminder.allDay === 'custom'}
              <input
                type="number"
                aria-label={`Custom minutes from midnight for All-day Events in ${calendar.name}`}
                value={reminder.allDayCustom}
                oninput={(event) => (reminder.allDayCustom = event.currentTarget.value)}
              />
            {/if}
          </div>
          <label class="row">
            <input
              type="checkbox"
              aria-label={`Silence the source's Reminders for ${calendar.name}`}
              bind:checked={reminder.silenced}
            />
            Silence the source's Reminders
          </label>
          <button type="submit" aria-label={`Save Reminders for ${calendar.name}`}>
            Save reminders
          </button>
        </form>
      {/if}
      {#if !calendar.subscription}
        {#if !calendar.readOnly}
          <form
            class="row reminder-default"
            onsubmit={(e) => (e.preventDefault(), saveDefaultReminder(calendar))}
          >
            <input
              id={`default-reminder-${calendar.id}`}
              type="number"
              aria-label={`Default Reminder for ${calendar.name}`}
              aria-describedby={`default-reminder-summary-${calendar.id}`}
              placeholder="No default"
              value={defaultReminders[calendar.id] ?? ''}
              oninput={(event) => (defaultReminders[calendar.id] = event.currentTarget.value)}
            />
            <span id={`default-reminder-summary-${calendar.id}`}>
              {reminderSummary(defaultReminders[calendar.id] ?? '')}
            </span>
            <button type="submit" aria-label={`Save Default Reminder for ${calendar.name}`}>
              Save reminder
            </button>
            {#if calendar.defaultReminder !== null}
              <button
                type="button"
                aria-label={`Clear Default Reminder for ${calendar.name}`}
                onclick={() => clearDefaultReminder(calendar)}
              >
                Clear
              </button>
            {/if}
          </form>
        {/if}
        <label class="row">
          <input
            type="radio"
            name="default-calendar"
            checked={calendar.isDefault}
            aria-disabled={busy}
            aria-label={`Default for new Events: ${calendar.name}`}
            onclick={(event) => {
              // Stay focusable and keep arrow-key movement alive:
              // cancel the activation instead of disabling it.
              if (busy) event.preventDefault()
              else makeDefault(calendar)
            }}
          />
          Default for new Events
        </label>
      {:else}
        <label class="row">
          <input
            type="checkbox"
            checked={!calendar.hidden}
            aria-label={`Show ${calendar.name} in the week`}
            onchange={(event) => toggleHidden(calendar, event)}
          />
          Shown in the week
        </label>
      {/if}
      <div class="swatches" role="group" aria-label={`Colour of ${calendar.name}`}>
        {#each CALENDAR_COLORS as swatch (swatch.hex)}
          <button
            type="button"
            style="--swatch:{swatch.hex}"
            aria-label={`Use colour ${swatch.name} for ${calendar.name}`}
            title={swatch.name}
            aria-pressed={sameColor(calendar.color, swatch.hex)}
            aria-disabled={colorPending.has(calendar.id)}
            onclick={() => pickColor(calendar, swatch.hex)}
          ></button>
        {/each}
        <input
          type="color"
          class="custom"
          class:active={!isPreset(calendar.color)}
          aria-label={`Custom colour for ${calendar.name}`}
          title="Custom colour"
          value={calendar.color}
          aria-current={!isPreset(calendar.color) ? 'true' : undefined}
          aria-disabled={colorPending.has(calendar.id)}
          onchange={(event) => pickColor(calendar, event.currentTarget.value, event.currentTarget)}
        />
      </div>
    {/if}
    {@render extra?.(calendar)}
  </li>
{/snippet}

<section class="accounts" class:compact aria-labelledby="accounts-title">
  <h1 id="accounts-title">Accounts</h1>

  {#if loading}
    <AccountsLoading />
  {/if}

  {#if listError}
    <p class="error" role="alert">{listError.message}</p>
  {/if}

  {#if accounts.length}
    <ul>
      {#each accounts as account (account.id)}
        <li>
          <div class="name">{account.emailAddress}</div>
          <div class="meta">
            {account.username} · {account.url} · {account.calendars}
            {account.calendars === 1 ? 'Calendar' : 'Calendars'}
          </div>
          <ul class="calendars">
            {#each accountCalendars.filter((c) => c.accountId === account.id) as calendar (calendar.id)}
              {@render calendarRow(calendar)}
            {/each}
          </ul>
          {#if account.needsLogin}
            <form class="row" onsubmit={(e) => (e.preventDefault(), reLogIn(account))}>
              <span class="badge">Needs login</span>
              <fieldset class="row" disabled={loggingIn[account.id]}>
                <input
                  type="password"
                  aria-label={`New password for ${account.emailAddress}`}
                  autocomplete="current-password"
                  bind:value={relogin[account.id]}
                />
                <button type="submit">Log in</button>
              </fieldset>
            </form>
          {/if}
          {#if accountErrors[account.id]}<p class="error" role="alert">
              {accountErrors[account.id]}
            </p>{/if}
          <button
            class="quiet"
            aria-label={`Remove ${account.emailAddress}`}
            onclick={() => remove(account)}
          >
            Remove
          </button>
        </li>
      {/each}
    </ul>
  {/if}

  <Subscriptions
    calendars={subscribedCalendars}
    {refresh}
    row={calendarRow}
    bind:working={subscriptionsWorking}
  />

  <section class="categories" aria-labelledby="categories-title">
    <h2 id="categories-title">Categories</h2>
    {#if categoryNames.length}
      <ul>
        {#each categoryNames as category (category.toLowerCase())}
          {@const key = category.toLowerCase()}
          <li class="category">
            <span class="cname">{category}</span>
            <div class="swatches" role="group" aria-label={`Colour of ${category}`}>
              {#each CALENDAR_COLORS as swatch (swatch.hex)}
                <button
                  type="button"
                  style="--swatch:{swatch.hex}"
                  aria-label={`Use colour ${swatch.name} for ${category}`}
                  title={swatch.name}
                  aria-pressed={sameColor(categoryColorOf.get(key), swatch.hex)}
                  aria-disabled={categoryPending.has(key)}
                  onclick={() => pickCategoryColor(category, swatch.hex)}
                ></button>
              {/each}
              <input
                type="color"
                class="custom"
                class:active={categoryColorOf.has(key) && !isPreset(categoryColorOf.get(key))}
                aria-label={`Custom colour for ${category}`}
                title="Custom colour"
                value={categoryColorOf.get(key) ?? NEUTRAL_COLOR}
                aria-current={categoryColorOf.has(key) && !isPreset(categoryColorOf.get(key))
                  ? 'true'
                  : undefined}
                aria-disabled={categoryPending.has(key)}
                onchange={(event) =>
                  pickCategoryColor(category, event.currentTarget.value, event.currentTarget)}
              />
              <button
                type="button"
                class="none"
                aria-label={`No colour for ${category}`}
                aria-pressed={!categoryColorOf.has(key)}
                aria-disabled={categoryPending.has(key)}
                onclick={() => pickCategoryColor(category, null)}
              >
                None
              </button>
            </div>
          </li>
        {/each}
      </ul>
    {:else}
      <p class="meta">
        Categories on your Events, and any you give a colour here, are listed here.
      </p>
    {/if}
  </section>

  <KnownWords bind:working={knownWordsWorking} />

  <form
    class="setup"
    onsubmit={(e) => {
      e.preventDefault()
      if (resolvedUrl) add()
      else resolve()
    }}
  >
    <!-- Locked while a request runs, so a late reply can't pair with edited fields. -->
    <fieldset disabled={busy}>
      <label>
        Add calendar via email or server
        <input
          bind:value={address}
          oninput={onAddress}
          autocomplete="email"
          placeholder="you@example.org"
          required
        />
      </label>
      <label>
        User name
        <input
          bind:value={username}
          oninput={() => {
            usernameEdited = true
            // The password was typed for the previous user.
            password = ''
          }}
          autocomplete="username"
        />
      </label>
      <label class="row">
        <input type="checkbox" bind:checked={showAdvanced} onchange={forgetServer} />
        Advanced
      </label>
      {#if showAdvanced}
        <label>
          Advanced: server URL
          <input
            bind:value={advancedUrl}
            oninput={forgetServer}
            type="url"
            placeholder="https://dav.example.org/"
          />
        </label>
      {/if}

      {#if resolvedUrl}
        <p class="resolved" role="status">Server: <code>{resolvedUrl}</code></p>
        <label>
          App password
          <input bind:value={password} type="password" autocomplete="current-password" required />
        </label>
        <button type="submit" disabled={busy}>Add Account</button>
      {:else}
        <button type="submit" disabled={busy}>Continue</button>
      {/if}
    </fieldset>

    {#if error}
      <div class="error" role="alert">
        <p>{error.message}</p>
        {#if error.tried?.length}
          <ul>
            {#each error.tried as line}<li>{line}</li>{/each}
          </ul>
        {/if}
      </div>
    {/if}
    {#if notice}<p role="status">{notice}</p>{/if}
  </form>
</section>

<style>
  .accounts {
    max-width: 36rem;
    margin: 2rem auto;
    padding: 0 1rem;
  }
  .accounts.compact {
    max-width: none;
    margin: 0;
    padding: 0;
  }
  .accounts.compact h1 {
    margin: 0 0 12px;
    font-size: 24px;
  }
</style>
