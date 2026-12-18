<!-- Copyright 2026 hrzlgnm -->
<!-- SPDX-License-Identifier: MIT -->

<script lang="ts">
  let { size = '1em' }: { size?: string } = $props()
</script>

<span class="spinner" aria-hidden="true" style:--size={size}></span>

<style>
  .spinner {
    width: var(--size);
    height: var(--size);
    flex: none;
    box-sizing: border-box;
    border: 2px solid color-mix(in srgb, var(--accent) 30%, transparent);
    border-top-color: var(--accent);
    border-radius: 50%;
    animation: spin 0.9s linear infinite;
  }
  @keyframes spin {
    to {
      transform: rotate(360deg);
    }
  }
  @media (prefers-reduced-motion: reduce) {
    .spinner {
      animation: none;
    }
  }
</style>
