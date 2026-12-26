<script lang="ts">
  import { locale, t } from '../i18n/i18n.svelte'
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
  import { CALENDAR_COLORS, type CalendarView } from '../contract'
  import { refusedReminder, type Calendars } from './calendars.svelte'
  import { isPreset } from '../shared/colors'

  const m = $derived(t().accounts.calendar)

  let {
    calendar,
    calendars,
    children,
  }: { calendar: CalendarView; calendars: Calendars; children?: Snippet } = $props()

  const failure = $derived(calendars.pending.failure(calendar.id))
  const failureId = $derived(`calendar-failure-${calendar.id}`)
  const refused = $derived(refusedReminder(failure))

  const timedReminderChoices: Choice<string>[] = $derived([
    { value: 'off', label: m.off },
    ...TIMED_REMINDER_OFFSETS.map((minutes) => ({
      value: String(minutes),
      label: reminderOffsetLabel(minutes, false),
    })),
    { value: 'custom', label: m.custom },
  ])
  const allDayReminderChoices: Choice<string>[] = $derived([
    { value: 'off', label: m.off },
    ...ALL_DAY_REMINDER_OFFSETS.map((minutes) => ({
      value: String(minutes),
      label: reminderOffsetLabel(minutes, true),
    })),
    { value: 'custom', label: m.custom },
  ])

  /** What a Default Reminder offset reads as, in plain words. */
  function reminderSummary(value: string): string {
    const text = value.trim()
    if (text === '') return m.noDefault
    const minutes = Number(text)
    if (!Number.isInteger(minutes)) return m.wholeMinutes
    if (minutes === 0) return t().reminders.atStart
    let rest = Math.abs(minutes)
    const days = Math.floor(rest / 1440)
    rest %= 1440
    const hours = Math.floor(rest / 60)
    rest %= 60
    const parts: string[] = []
    if (days) parts.push(t().reminders.days(days))
    if (hours) parts.push(t().reminders.hours(hours))
    if (rest) parts.push(t().reminders.minutes(rest))
    const duration = parts.join(' ')
    return minutes > 0 ? t().reminders.beforeStart(duration) : t().reminders.afterStart(duration)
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
    if (!at) return m.neverRefreshed
    const when = new Date(at)
    if (Number.isNaN(when.getTime())) return m.neverRefreshed
    return m.refreshed(
      when.toLocaleString(locale(), { dateStyle: 'medium', timeStyle: 'short', hourCycle: 'h23' }),
    )
  }
</script>

<li class="calendar">
  <div class="row">
    <span class="cname">{calendar.name}</span>
    {#if calendar.serverName !== calendar.name}
      <span class="meta">
        {calendar.subscription
          ? m.publishedName(calendar.serverName)
          : m.serverName(calendar.serverName)}
      </span>
    {/if}
    {#if calendar.gone}<span class="badge">{m.gone}</span>{/if}
    {#if calendar.disabled}<span class="badge">{m.disabled}</span>{/if}
    {#if calendar.hidden}<span class="badge">{m.hidden}</span>{/if}
    {#if calendar.readOnly}<span class="badge">
        <span aria-hidden="true"><Icon path={mdiEye} /></span>
        {m.readOnly}
      </span>{/if}
  </div>
  {#if calendar.subscription}
    <div class="meta">
      {t().common.subscriptionKinds[calendar.subscription.kind]}
      · {hostOf(calendar.subscription.url)} · {refreshedText(calendar.subscription.lastRefresh)}
    </div>
  {/if}
  {#if !calendar.gone}
    <div class="row">
      <label class="row">
        <input
          type="checkbox"
          checked={!calendar.disabled}
          aria-label={m.enable(calendar.name)}
          onchange={(event) => calendars.toggleEnabled(calendar, event.currentTarget)}
        />
        {m.enabled}
      </label>
      <form class="row" onsubmit={(e) => (e.preventDefault(), calendars.saveDisplayName(calendar))}>
        <input
          aria-label={m.displayName(calendar.name)}
          placeholder={calendar.serverName}
          bind:value={calendars.displayNames[calendar.id]}
        />
        <button type="submit">{t().common.save}</button>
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
          <span>{m.timed}</span>
          <ListPicker
            label={m.timedReminder(calendar.name)}
            choices={timedReminderChoices}
            bind:value={reminder.timed}
          />
          {#if reminder.timed === 'custom'}
            <input
              type="number"
              aria-label={m.timedCustom(calendar.name)}
              aria-invalid={refused === 'timed'}
              aria-describedby={refused === 'timed' ? failureId : undefined}
              value={reminder.timedCustom}
              oninput={(event) => (reminder.timedCustom = event.currentTarget.value)}
            />
          {/if}
        </div>
        <div class="reminder-kind">
          <span>{m.allDay}</span>
          <ListPicker
            label={m.allDayReminder(calendar.name)}
            choices={allDayReminderChoices}
            bind:value={reminder.allDay}
          />
          {#if reminder.allDay === 'custom'}
            <AllDayReminderFields
              daysLabel={m.allDayCustomDays(calendar.name)}
              timeLabel={m.allDayCustomTime(calendar.name)}
              errorId={refused === 'allDay' ? failureId : undefined}
              bind:days={reminder.allDayDays}
              bind:time={reminder.allDayTime}
            />
          {/if}
        </div>
        <label class="row">
          <input
            type="checkbox"
            aria-label={m.silenceFor(calendar.name)}
            bind:checked={reminder.silenced}
          />
          {m.silence}
        </label>
        <button type="submit" aria-label={m.saveRemindersFor(calendar.name)}>
          {m.saveReminders}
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
            aria-label={m.defaultReminder(calendar.name)}
            aria-describedby={`default-reminder-summary-${calendar.id}`}
            placeholder={m.noDefault}
            value={calendars.defaultReminders[calendar.id] ?? ''}
            oninput={(event) =>
              (calendars.defaultReminders[calendar.id] = event.currentTarget.value)}
          />
          <span id={`default-reminder-summary-${calendar.id}`}>
            {reminderSummary(calendars.defaultReminders[calendar.id] ?? '')}
          </span>
          <button type="submit" aria-label={m.saveDefaultReminder(calendar.name)}>
            {m.saveReminder}
          </button>
          {#if calendar.defaultReminder !== null}
            <button
              type="button"
              aria-label={m.clearDefaultReminder(calendar.name)}
              onclick={clearDefaultReminder}
            >
              {m.clear}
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
          aria-label={m.isDefaultFor(calendar.name)}
          onclick={(event) => {
            // Stay focusable and keep arrow-key movement alive:
            // cancel the activation instead of disabling it.
            if (calendars.pending.working) event.preventDefault()
            else calendars.makeDefault(calendar)
          }}
        />
        {m.isDefault}
      </label>
    {:else}
      <label class="row">
        <input
          type="checkbox"
          checked={!calendar.hidden}
          aria-label={m.show(calendar.name)}
          onchange={(event) => calendars.toggleHidden(calendar, event.currentTarget)}
        />
        {m.shown}
      </label>
    {/if}
    <div class="swatches" role="group" aria-label={t().common.colorOf(calendar.name)}>
      {#each CALENDAR_COLORS as swatch (swatch.hex)}
        <button
          type="button"
          style="--swatch:{swatch.hex}"
          aria-label={t().common.useColor(t().common.colors[swatch.name], calendar.name)}
          title={t().common.colors[swatch.name]}
          aria-pressed={calendar.color === swatch.hex}
          aria-disabled={calendars.pending.running(calendar.id)}
          onclick={() => calendars.pickColor(calendar, swatch.hex)}
        ></button>
      {/each}
      <input
        type="color"
        class={['custom', { active: !isPreset(calendar.color) }]}
        aria-label={t().common.customColorFor(calendar.name)}
        title={t().common.customColor}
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
