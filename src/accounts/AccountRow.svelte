<script lang="ts">
  // One Account: its Calendars, a re-login when it needs one, the
  // alias addresses the user adds by hand, and Remove.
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

  // What the user typed and has not saved; without it the field shows the
  // stored list.
  let aliasDraft = $state<string | null>(null)
  let aliasInput = $state<HTMLInputElement | null>(null)
  const aliasText = $derived(aliasDraft ?? account.aliasAddresses.join(', '))

  async function saveAliases() {
    const run = access.saveAliases(account, aliasText)
    if (!run) return
    await run
    // A refused list stays as typed, to be fixed.
    if (!access.pending.failure(account.id)) aliasDraft = null
    await tick()
    // Disabling the form while it saved dropped the focus on the page.
    if (document.activeElement === document.body) aliasInput?.focus()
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
  <form class="alias-form" onsubmit={(e) => (e.preventDefault(), saveAliases())}>
    <fieldset disabled={access.pending.running(account.id)}>
      <label for={`aliases-${account.id}`}>Alias email addresses</label>
      <div class="row">
        <input
          id={`aliases-${account.id}`}
          type="text"
          aria-label={`Alias email addresses for ${account.emailAddress}`}
          aria-describedby={`aliases-help-${account.id}`}
          autocomplete="off"
          autocapitalize="off"
          spellcheck="false"
          bind:this={aliasInput}
          value={aliasText}
          oninput={(event) => (aliasDraft = event.currentTarget.value)}
        />
        <button type="submit" aria-label={`Save alias email addresses for ${account.emailAddress}`}>
          Save aliases
        </button>
      </div>
      <p class="meta" id={`aliases-help-${account.id}`}>
        Other addresses you receive Invitations at, separated by commas or spaces. Addresses the
        server provides are always recognized.
      </p>
    </fieldset>
  </form>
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

<style>
  .alias-form {
    margin: 0.5rem 0;
  }
  /* Room for a whole address beside Save, before the row wraps. */
  .alias-form input {
    flex: 1 1 16rem;
    min-width: 0;
  }
  .alias-form p {
    margin: 0;
  }
</style>
