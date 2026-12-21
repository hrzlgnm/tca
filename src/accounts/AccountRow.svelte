<script lang="ts">
  // One Account: its Calendars, a re-login when it needs one, and Remove.
  import { tick } from 'svelte'
  import type { Account, CalendarView } from '../contract'
  import type { AccountAccess } from './access.svelte'
  import CalendarRow from './CalendarRow.svelte'
  import type { Calendars } from './calendars.svelte'

  let {
    account,
    access,
    calendars,
    calendarsOf,
  }: {
    account: Account
    access: AccountAccess
    calendars: Calendars
    /** The Accounts' own Calendars, Subscriptions left out. */
    calendarsOf: CalendarView[]
  } = $props()
  const failure = $derived(access.pending.failure(account.id))
  let loginForm = $state<HTMLFormElement | null>(null)
  let password = $state<HTMLInputElement | null>(null)
  let removeButton = $state<HTMLButtonElement | null>(null)

  async function reLogIn() {
    const run = access.reLogIn(account)
    if (!run) return
    await run
    // The locked fieldset dropped focus, and a login that worked takes
    // the form away: keep the keyboard in the row, unless it moved on
    // (to Remove or a Calendar, say) while the login ran.
    await tick()
    const active = document.activeElement
    if (active && active !== document.body && !loginForm?.contains(active)) return
    ;(password ?? removeButton)?.focus()
  }

  async function remove() {
    const run = access.remove(account)
    if (!run) return
    await run
    // The focused Remove button left with its row: start over at the
    // setup address instead of on the page.
    await tick()
    if (document.activeElement === document.body) {
      document.getElementById('account-address')?.focus()
    }
  }
</script>

<li>
  <div class="name">{account.emailAddress}</div>
  <div class="meta">
    {account.username} · {account.url} · {account.calendars}
    {account.calendars === 1 ? 'Calendar' : 'Calendars'}
  </div>
  <ul class="calendars">
    {#each calendarsOf.filter((c) => c.accountId === account.id) as calendar (calendar.id)}
      <CalendarRow {calendar} {calendars} />
    {/each}
  </ul>
  {#if account.needsLogin}
    <form class="row" bind:this={loginForm} onsubmit={(e) => (e.preventDefault(), reLogIn())}>
      <span class="badge">Needs login</span>
      <fieldset class="row" disabled={access.pending.running(account.id)}>
        <input
          type="password"
          aria-label={`New password for ${account.emailAddress}`}
          autocomplete="current-password"
          bind:this={password}
          bind:value={access.relogin[account.id]}
        />
        <button type="submit">Log in</button>
      </fieldset>
    </form>
  {/if}
  {#if failure}<p class="error" role="alert">{failure.message}</p>{/if}
  <button
    class="quiet"
    bind:this={removeButton}
    aria-label={`Remove ${account.emailAddress}`}
    aria-disabled={access.pending.running(account.id)}
    onclick={remove}
  >
    Remove
  </button>
</li>
