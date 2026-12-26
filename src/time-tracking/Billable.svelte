<!-- Copyright 2026 hrzlgnm -->
<!-- SPDX-License-Identifier: MIT -->

<!-- The billable marker beside a Time entry's duration: named for assistive
     technology, the icon itself decorative. -->
<script lang="ts">
  import { t } from '../i18n/i18n.svelte'
  import { mdiCashMultiple } from '@mdi/js'
  import Icon from '../Icon.svelte'
</script>

<span class="billable" role="img" aria-label={t().tracking.billable}>
  <span class="sep" aria-hidden="true">·</span>
  <Icon path={mdiCashMultiple} size={16} />
</span>

<style>
  /* A little air after the separator, and a mark that reads at a glance. */
  .billable {
    display: inline-flex;
    align-items: center;
    gap: 3px;
    margin-inline-start: 3px;
  }
</style>
