<script lang="ts">
  import Accounts from './Accounts.svelte'
  import { displayZone, listAccounts } from './api'
  import WeekView from './week/WeekView.svelte'

  // Account setup is the first screen until an Account exists; then the
  // week view owns the window, and Accounts open over it from the palette.
  let screen = $state<'loading' | 'setup' | 'week'>('loading')
  let accountsOpen = $state(false)
  // Something in Accounts is still running: leaving would hide its answer.
  let accountsWorking = $state(false)

  // The Display zone is the system's, which can change while tca is open
  // (travel, a manual change): looked at again on focus and every minute.
  let zone = $state(displayZone())
  const checkZone = () => {
    const current = displayZone()
    if (current !== zone) zone = current
  }
  $effect(() => {
    const tick = setInterval(checkZone, 60_000)
    return () => clearInterval(tick)
  })

  async function decide() {
    try {
      const accounts = await listAccounts()
      screen = accounts.length ? 'week' : 'setup'
    } catch {
      // Account setup says what is wrong with the store.
      screen = 'setup'
    }
  }
  decide()

  function closeAccounts() {
    if (accountsWorking) return
    accountsOpen = false
    decide()
  }

  const focusIn = (dialog: HTMLElement) => {
    const previous = document.activeElement
    dialog.querySelector<HTMLElement>('input, button:not(:disabled)')?.focus()
    return () => {
      if (previous instanceof HTMLElement && previous.isConnected) previous.focus()
    }
  }
</script>

<svelte:window onfocus={checkZone} />

<main>
  {#if screen === 'setup'}
    <Accounts bind:working={accountsWorking} />
    <p class="next">
      <button onclick={decide} disabled={accountsWorking}>Open the calendar</button>
    </p>
  {:else if screen === 'week'}
    <div class="calendar" inert={accountsOpen}>
      <WeekView {zone} paused={accountsOpen} onaccounts={() => (accountsOpen = true)} />
    </div>
    {#if accountsOpen}
      <div
        class="overlay"
        role="dialog"
        aria-label="Accounts"
        aria-modal="true"
        tabindex="-1"
        {@attach focusIn}
        onkeydown={(event) => event.key === 'Escape' && closeAccounts()}
      >
        <button class="back" onclick={closeAccounts} disabled={accountsWorking}>
          Back to the calendar
        </button>
        <Accounts bind:working={accountsWorking} />
      </div>
    {/if}
  {/if}
</main>

<style>
  main {
    height: 100vh;
  }
  .next {
    max-width: 36rem;
    margin: 0 auto;
    padding: 0 1rem;
  }
  .overlay {
    position: fixed;
    inset: 0;
    z-index: 200;
    overflow-y: auto;
    background: var(--glow), var(--bg);
  }
  .back {
    position: absolute;
    top: 18px;
    left: 24px;
  }
</style>
