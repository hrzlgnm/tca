<!-- Copyright 2026 hrzlgnm -->
<!-- SPDX-License-Identifier: MIT -->

<!-- The custom Reminder of an All-day Event, as days before and a clock
     time, shared by the Event editor and the Accounts Calendar Reminder row.
     It holds string drafts; `parseAllDayReminder` makes them an offset. -->
<script lang="ts">
  let {
    days = $bindable(),
    time = $bindable(),
    daysLabel,
    timeLabel,
    onDaysKeydown,
  }: {
    days: string
    time: string
    daysLabel: string
    timeLabel: string
    onDaysKeydown?: (event: KeyboardEvent) => void
  } = $props()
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
    onkeydown={onDaysKeydown}
  />
  <span aria-hidden="true">days before, at</span>
  <!-- Text, not `type="time"`: WebKitGTK shows that one in the locale's
       clock, so with AM/PM under en_US, and `lang` does not change it.
       Nor `TimeField`, whose quarter-hour menu cannot take any minute. -->
  <input
    class="time"
    type="text"
    placeholder="HH:MM"
    maxlength="5"
    autocomplete="off"
    aria-label={timeLabel}
    bind:value={time}
  />
</span>

<style>
  .all-day-reminder {
    display: inline-flex;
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
