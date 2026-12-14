<script lang="ts">
  import Accounts from './Accounts.svelte'
  import { displayZone, listAccounts } from './api'
  import WeekView from './week/WeekView.svelte'

  // Account setup is the first screen until an Account exists; then the
  // week view owns the window, and Accounts open over it from the palette.
  let screen = $state<'loading' | 'setup' | 'week'>('loading')
  let accountsOpen = $state(false)
  // Each request syncs every Account once: at start, and after Accounts
  // were open (one may have been added or logged in again).
  let syncRequests = $state(0)

  async function decide() {
    try {
      const accounts = await listAccounts()
      if (accounts.length && screen !== 'week') syncRequests++
      screen = accounts.length ? 'week' : 'setup'
    } catch {
      // Account setup says what is wrong with the store.
      screen = 'setup'
    }
  }
  decide()

  function closeAccounts() {
    accountsOpen = false
    syncRequests++
    decide()
  }
</script>

<main>
  {#if screen === 'setup'}
    <Accounts />
    <p class="next">
      <button onclick={decide}>Open the calendar</button>
    </p>
  {:else if screen === 'week'}
    <WeekView
      zone={displayZone()}
      paused={accountsOpen}
      {syncRequests}
      onaccounts={() => (accountsOpen = true)}
    />
    {#if accountsOpen}
      <div
        class="overlay"
        role="dialog"
        aria-label="Accounts"
        tabindex="-1"
        onkeydown={(event) => event.key === 'Escape' && closeAccounts()}
      >
        <button class="back" onclick={closeAccounts}>Back to the calendar</button>
        <Accounts />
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
