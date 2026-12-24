<script lang="ts">
  // One Calendar's row: its badges, source and every setting the
  // Calendars feature saves. `children` is the section's own part, drawn
  // last (a Subscription's Retry and Remove).
  import { tick, type Snippet } from 'svelte'
  import { mdiEye } from '@mdi/js'
  import Icon from '../Icon.svelte'
  import AllDayReminderFields from '../calendar/AllDayReminderFields.svelte'
  import ListPicker from '../shared/ListPicker.svelte'
  import type { Choice } from '../shared/choice'
  import {
    ALL_DAY_REMINDER_OFFSETS,
    TIMED_REMINDER_OFFSETS,
    reminderOffsetLabel,
  } from '../calendar/reminder-offsets'
  import { CALENDAR_COLORS, SUBSCRIPTION_KIND_LABELS, type CalendarView } from '../contract'
  import { refusedReminder, type Calendars } from './calendars.svelte'
  import { isPreset } from '../shared/colors'

  let {
    calendar,
    calendars,
    children,
  }: { calendar: CalendarView; calendars: Calendars; children?: Snippet } = $props()

  const failure = $derived(calendars.pending.failure(calendar.id))
  const failureId = $derived(`calendar-failure-${calendar.id}`)
  const refused = $derived(refusedReminder(failure))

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

  async function clearDefaultReminder() {
    if (!(await calendars.clearDefaultReminder(calendar))) return
    // The Clear button unmounted with the value: keep keyboard users in
    // the field it belonged to instead of dropping them on the page.
    await tick()
    if (document.activeElement === document.body) {
      document.getElementById(`default-reminder-${calendar.id}`)?.focus()
    }
  }

  /** A URL's host only: a feed URL can be a secret capability, so the
   * whole of it is never shown. */
  function hostOf(url: string): string {
    try {
      return new URL(url).host
    } catch {
      return ''
    }
  }

  /** When a Subscription last refreshed, in plain words. */
  function refreshedText(at: string | null | undefined): string {
    if (!at) return 'Not refreshed yet'
    const when = new Date(at)
    if (Number.isNaN(when.getTime())) return 'Not refreshed yet'
    return `Refreshed ${when.toLocaleString(undefined, { dateStyle: 'medium', timeStyle: 'short' })}`
  }
</script>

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
        <span aria-hidden="true"><Icon path={mdiEye} /></span> Read-only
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
          onchange={(event) => calendars.toggleEnabled(calendar, event.currentTarget)}
        />
        Enabled
      </label>
      <form class="row" onsubmit={(e) => (e.preventDefault(), calendars.saveDisplayName(calendar))}>
        <input
          aria-label={`Display name for ${calendar.name}`}
          placeholder={calendar.serverName}
          bind:value={calendars.displayNames[calendar.id]}
        />
        <button type="submit">Save</button>
      </form>
    </div>
    {#if calendar.readOnly && calendars.reminderDrafts[calendar.id]}
      {const reminder = $derived(calendars.reminderDrafts[calendar.id])}
      <!-- `novalidate`: a refused save explains itself in the row's alert. -->
      <form
        class="row reminder-calendar"
        novalidate
        onsubmit={(e) => (e.preventDefault(), calendars.saveCalendarReminder(calendar))}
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
              aria-invalid={refused === 'timed'}
              aria-describedby={refused === 'timed' ? failureId : undefined}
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
            <AllDayReminderFields
              daysLabel={`Custom reminder days before for All-day Events in ${calendar.name}`}
              timeLabel={`Custom reminder time for All-day Events in ${calendar.name}`}
              errorId={refused === 'allDay' ? failureId : undefined}
              bind:days={reminder.allDayDays}
              bind:time={reminder.allDayTime}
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
          onsubmit={(e) => (e.preventDefault(), calendars.saveDefaultReminder(calendar))}
        >
          <input
            id={`default-reminder-${calendar.id}`}
            type="number"
            aria-label={`Default Reminder for ${calendar.name}`}
            aria-describedby={`default-reminder-summary-${calendar.id}`}
            placeholder="No default"
            value={calendars.defaultReminders[calendar.id] ?? ''}
            oninput={(event) =>
              (calendars.defaultReminders[calendar.id] = event.currentTarget.value)}
          />
          <span id={`default-reminder-summary-${calendar.id}`}>
            {reminderSummary(calendars.defaultReminders[calendar.id] ?? '')}
          </span>
          <button type="submit" aria-label={`Save Default Reminder for ${calendar.name}`}>
            Save reminder
          </button>
          {#if calendar.defaultReminder !== null}
            <button
              type="button"
              aria-label={`Clear Default Reminder for ${calendar.name}`}
              onclick={clearDefaultReminder}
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
          aria-disabled={calendars.pending.working}
          aria-label={`Default for new Events: ${calendar.name}`}
          onclick={(event) => {
            // Stay focusable and keep arrow-key movement alive:
            // cancel the activation instead of disabling it.
            if (calendars.pending.working) event.preventDefault()
            else calendars.makeDefault(calendar)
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
          onchange={(event) => calendars.toggleHidden(calendar, event.currentTarget)}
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
          aria-pressed={calendar.color === swatch.hex}
          aria-disabled={calendars.pending.running(calendar.id)}
          onclick={() => calendars.pickColor(calendar, swatch.hex)}
        ></button>
      {/each}
      <input
        type="color"
        class={['custom', { active: !isPreset(calendar.color) }]}
        aria-label={`Custom colour for ${calendar.name}`}
        title="Custom colour"
        value={calendar.color}
        aria-current={!isPreset(calendar.color) ? 'true' : undefined}
        aria-disabled={calendars.pending.running(calendar.id)}
        onchange={(event) =>
          calendars.pickColor(calendar, event.currentTarget.value, event.currentTarget)}
      />
    </div>
  {/if}
  {#if failure}
    <p id={failureId} class="error" role="alert">{failure.message}</p>
  {/if}
  {@render children?.()}
</li>
