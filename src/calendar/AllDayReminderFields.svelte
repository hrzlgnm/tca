<!-- Copyright 2026 hrzlgnm -->
<!-- SPDX-License-Identifier: MIT -->

<!-- The custom Reminder of an All-day Event, as days before and a clock
     time, shared by the Event editor and the Accounts Calendar Reminder row.
     It holds string drafts; `parseAllDayReminder` makes them an offset. -->
<script lang="ts">
  import { t } from '../i18n/i18n.svelte'

  const m = $derived(t().reminders)
  let {
    days = $bindable(),
    time = $bindable(),
    daysLabel,
    timeLabel,
    errorId,
    onkeydown,
  }: {
    days: string
    time: string
    daysLabel: string
    timeLabel: string
    /** The shown refusal these fields are about, when there is one. */
    errorId?: string
    onkeydown?: (event: KeyboardEvent) => void
  } = $props()
  const uid = $props.id()
  const hintId = `${uid}-time-hint`
</script>

<span class="all-day-reminder">
  <!-- Not `bind:value`, which would turn a number field's draft into a number. -->
  <input
    class="days"
    type="number"
    min="0"
    step="1"
    aria-label={daysLabel}
    value={days}
    oninput={(event) => (days = event.currentTarget.value)}
    aria-invalid={errorId !== undefined}
    aria-describedby={errorId}
    {onkeydown}
  />
  <span aria-hidden="true">{m.daysBeforeAt(Number(days))}</span>
  <!-- Text, not `type="time"`: WebKitGTK shows that one in the locale's
       clock, so with AM/PM under en_US, and `lang` does not change it.
       Nor `TimeField`, whose quarter-hour menu cannot take any minute.
       No `maxlength`: it would cut a pasted `06:00 PM` to a valid 06:00. -->
  <input
    class="time"
    type="text"
    placeholder={m.clockFormat}
    autocomplete="off"
    aria-label={timeLabel}
    aria-invalid={errorId !== undefined}
    aria-describedby={errorId ? `${errorId} ${hintId}` : hintId}
    bind:value={time}
    {onkeydown}
  />
  <span id={hintId} hidden>{m.clockHint}</span>
</span>

<style>
  .all-day-reminder {
    display: inline-flex;
    flex-wrap: wrap;
    align-items: center;
    gap: 6px;
  }
  /* Two classes: these fixed widths hold inside a form row that stretches
     its inputs. */
  .all-day-reminder .days,
  .all-day-reminder .time {
    flex: none;
    width: 5rem;
    box-sizing: border-box;
  }
</style>
