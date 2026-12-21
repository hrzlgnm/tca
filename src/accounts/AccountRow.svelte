<script lang="ts">
  // One Account: its Calendars, a re-login when it needs one, and Remove.
  import type { Account, CalendarView } from '../api'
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
    <form class="row" onsubmit={(e) => (e.preventDefault(), access.reLogIn(account))}>
      <span class="badge">Needs login</span>
      <fieldset class="row" disabled={access.pending.running(account.id)}>
        <input
          type="password"
          aria-label={`New password for ${account.emailAddress}`}
          autocomplete="current-password"
          bind:value={access.relogin[account.id]}
        />
        <button type="submit">Log in</button>
      </fieldset>
    </form>
  {/if}
  {#if failure}<p class="error" role="alert">{failure.message}</p>{/if}
  <button
    class="quiet"
    aria-label={`Remove ${account.emailAddress}`}
    aria-disabled={access.pending.running(account.id)}
    onclick={() => access.remove(account)}
  >
    Remove
  </button>
</li>
