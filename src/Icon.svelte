<!-- Copyright 2026 hrzlgnm -->
<!-- SPDX-License-Identifier: MIT -->

<!-- One Material Design Icon, drawn from its path data (@mdi/js): monochrome,
     sized by the caller, and always decoration next to a label. -->
<script lang="ts">
  let { path, size = 16 }: { path: string; size?: number } = $props()
</script>

<svg
  class="icon"
  width={size}
  height={size}
  viewBox="0 0 24 24"
  aria-hidden="true"
  focusable="false"
>
  <path d={path} fill="currentColor" />
</svg>

<style>
  .icon {
    flex: none;
    display: inline-block;
    vertical-align: -0.15em;
  }
</style>
