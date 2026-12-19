<!-- Copyright 2026 hrzlgnm -->
<!-- SPDX-License-Identifier: MIT -->

<script lang="ts">
  import Spinner from './Spinner.svelte'

  /** What is being read: the Accounts popover reads Accounts alone, while
   * startup also waits on the Time tracker and the initial Reminder
   * catch-up. */
  let { label = 'Loading accounts…' }: { label?: string } = $props()
</script>

<p class="loading" role="status">
  <Spinner size="1.25rem" />{label}
</p>

<style>
  .loading {
    display: flex;
    align-items: center;
    gap: 0.75rem;
    padding: 1rem;
    border: 1px solid var(--line2);
    border-radius: 10px;
    background: color-mix(in srgb, var(--accent) 8%, var(--surface));
    color: var(--fg);
    font-weight: 600;
  }
</style>
