<!-- Copyright 2026 hrzlgnm -->
<!-- SPDX-License-Identifier: MIT -->

<!-- A time field on the quarter-hour grid (#207): hour and minute are
     picked from selects. The platform's own time input steps whichever
     segment is focused by one, AM/PM included, so it cannot be made to
     step quarter hours. A time carried in off the grid keeps its minute
     until the hour changes. -->
<script lang="ts">
  let { label, value = $bindable('') }: { label: string; value: string } = $props()

  const pad = (n: number) => String(n).padStart(2, '0')
  const hours = Array.from({ length: 24 }, (_, hour) => pad(hour))
  const quarters = ['00', '15', '30', '45']
  const hour = $derived(value.slice(0, 2))
  const minute = $derived(value.slice(3, 5))
  /** An off-grid minute already carried in stays offered, so opening the
   * form does not rewrite it. */
  const minutes = $derived(quarters.includes(minute) ? quarters : [...quarters, minute].sort())

  /** A new hour snaps an off-grid minute to the nearest quarter, into the
   * next hour when it rounds up from :53 or later. */
  function pickHour(next: string) {
    const at = Number(minute) || 0
    const snapped = Math.round(at / 15) * 15
    value = snapped === 60 ? `${pad((Number(next) + 1) % 24)}:00` : `${next}:${pad(snapped)}`
  }
</script>

<span class="time-field">
  <select
    aria-label={`${label} hour`}
    value={hour}
    onchange={(event) => pickHour(event.currentTarget.value)}
  >
    {#each hours as each (each)}<option value={each}>{each}</option>{/each}
  </select>
  <span aria-hidden="true">:</span>
  <select
    aria-label={`${label} minute`}
    value={minute}
    onchange={(event) => (value = `${hour}:${event.currentTarget.value}`)}
  >
    {#each minutes as each (each)}<option value={each}>{each}</option>{/each}
  </select>
</span>

<style>
  .time-field {
    display: inline-flex;
    align-items: center;
    gap: 2px;
  }
  .time-field select {
    box-sizing: border-box;
    padding: 5px 8px;
    border: 1px solid var(--line2);
    border-radius: 8px;
    background: transparent;
    color: var(--fg);
    font: inherit;
    font-size: 13px;
  }
</style>
