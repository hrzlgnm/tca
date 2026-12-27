<!-- Copyright 2026 hrzlgnm -->
<!-- SPDX-License-Identifier: MIT -->

<!-- About tca (#765): the app's name and the version that is running, as the
     shell answers it. Close, Escape or the scrim dismiss it. -->
<script lang="ts">
  import { commands } from './contract'
  import { t } from './i18n/i18n.svelte'
  import { wrapTab } from './shared/focus'
  import Popover from './shared/Popover.svelte'

  let { anchor, onclose }: { anchor: Element | null; onclose: () => void } = $props()

  const m = $derived(t().app.about)
  const version = commands.getAppVersion()

  function onkeydown(event: KeyboardEvent) {
    if (event.key === 'Escape') {
      // Closing gives the week its keys back at once: this one is not its.
      event.stopPropagation()
      onclose()
    } else wrapTab(event)
  }
</script>

<div class="layer">
  <!-- A press on it leaves the focus on Close until it closes. -->
  <div
    class="scrim"
    role="presentation"
    onmousedown={(event) => event.preventDefault()}
    onclick={onclose}
  ></div>
  <Popover
    {anchor}
    label={m.title}
    {onclose}
    closeOnOutsidePointer={false}
    modal={true}
    initialFocus={true}
    {onkeydown}
    className="config"
  >
    <h2>tca</h2>
    <!-- One element throughout, so the version is announced as it arrives. -->
    <p role="status">
      {#await version}{t().common.loading}{:then version}{m.version(version)}{:catch}{/await}
    </p>
    {#await version catch}
      <p class="error" role="alert">{m.unreadable}</p>
    {/await}
    <div class="actions">
      <button class="action" onclick={onclose}>{t().common.close}</button>
    </div>
  </Popover>
</div>

<style>
  /* Over all of the week, the toast and its Undo button (95) included. */
  .layer {
    position: relative;
    z-index: 96;
  }
  .scrim {
    position: fixed;
    inset: 0;
    background: rgb(0 0 0 / 0.25);
    backdrop-filter: blur(2px);
  }
  h2 {
    margin: 0 0 6px;
    font-size: 16px;
  }
  p {
    margin: 0;
    font-size: 13px;
  }
  .error {
    color: var(--danger);
  }
  .actions {
    display: flex;
    justify-content: flex-end;
    margin-top: 16px;
  }
</style>
