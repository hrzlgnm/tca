<script lang="ts" module>
  /** A section of Accounts the keyboard can land in when it opens. */
  export type AccountsFocus = 'subscribe'
</script>

<script lang="ts">
  import { t } from './i18n/i18n.svelte'
  import { onMount } from 'svelte'
  import AccountsLoading from './AccountsLoading.svelte'
  import AccountRow from './accounts/AccountRow.svelte'
  import AccountSetup from './accounts/AccountSetup.svelte'
  import Subscriptions from './accounts/Subscriptions.svelte'
  import { createAccountAccess } from './accounts/access.svelte'
  import { createCalendars } from './accounts/calendars.svelte'
  import './shared/settings-section.css'
  import './accounts/accounts.css'
  import { commands, events, apiError, onCoreEvent, type Account, type ApiError } from './contract'

  /** Whether a lookup, add, login or removal is still running: whoever
   * shows this screen keeps it open until they settle. `focus` puts the
   * keyboard in a section once the screen opens. */
  let {
    working = $bindable(false),
    compact = false,
    focus = null,
  }: { working?: boolean; compact?: boolean; focus?: AccountsFocus | null } = $props()

  let accounts = $state<Account[]>([])
  let loading = $state(true)
  // Kept apart from the features' errors, so a list that loads again clears only its own.
  let listError = $state<ApiError | null>(null)
  // Subscriptions run their own work, which counts like an account operation.
  let subscriptionsWorking = $state(false)
  $effect(() => {
    working = access.pending.working || calendars.pending.working || subscriptionsWorking
  })
  const calendars = createCalendars(() => refresh())
  const access = createAccountAccess(() => refresh())
  const accountCalendars = $derived(calendars.list.filter((calendar) => !calendar.subscription))
  const subscribedCalendars = $derived(calendars.list.filter((calendar) => calendar.subscription))

  // Refreshes can finish out of order; only the newest may set the list.
  // The generation stays here, not in a feature (#389): one refresh reads
  // what every section shows, and each feature asks for it after a save.
  let refreshes = 0
  async function refresh() {
    const current = ++refreshes
    // The pulls settle independently: a failed Calendar pull must not
    // discard Accounts that loaded fine (and vice versa).
    const [listedAccounts, listedCalendars] = await Promise.allSettled([
      commands.listAccounts(),
      commands.listCalendars(),
    ])
    if (current !== refreshes) return
    if (listedAccounts.status === 'fulfilled') accounts = listedAccounts.value
    if (listedCalendars.status === 'fulfilled') calendars.load(listedCalendars.value)
    let failed: unknown = null
    for (const result of [listedAccounts, listedCalendars]) {
      if (result.status === 'rejected') {
        failed = result.reason
        break
      }
    }
    listError = failed === null ? null : apiError(failed)
    loading = false
  }

  // A sync can mark an Account needs-login (or clear it after a re-login
  // elsewhere), rename or remove a Calendar: every run end announces
  // `calendarChanged`, so this one pull keeps the view on the store. The
  // `syncStatusChanged` snapshots carry per-Calendar progress and must not
  // trigger these settings reads.
  onMount(() => {
    const stopCalendars = onCoreEvent(events.calendarChanged, () => refresh())
    // Registration is async: pull the list only once it lands, so a
    // change announced in the gap is read from the store by that first
    // pull instead of missed by the listener.
    void stopCalendars.then(
      () => refresh(),
      () => refresh(),
    )
    return () => stopCalendars.then((unlisten) => unlisten())
  })

  onMount(() => {
    if (focus !== 'subscribe') return
    // After the dialog placed its own initial focus.
    requestAnimationFrame(() => {
      const field = document.getElementById('subscription-url')
      field?.scrollIntoView?.({ block: 'center' })
      field?.focus()
    })
  })

  // The lists load above the focused field and push it out of view: bring
  // it back once they are in, unless the keyboard moved on.
  $effect(() => {
    if (loading || focus !== 'subscribe') return
    const field = document.getElementById('subscription-url')
    if (document.activeElement === field) field?.scrollIntoView?.({ block: 'center' })
  })
</script>

<section class={['settings-section accounts', { compact }]} aria-labelledby="accounts-title">
  <h1 id="accounts-title">{t().accounts.title}</h1>

  {#if loading}
    <AccountsLoading />
  {/if}

  {#if listError}
    <p class="error" role="alert">{listError.message}</p>
  {/if}

  <AccountSetup {access} />

  {#if accounts.length}
    <ul>
      {#each accounts as account (account.id)}
        <AccountRow {account} {access} {calendars} calendarsOf={accountCalendars} />
      {/each}
    </ul>
  {/if}

  <Subscriptions
    subscribed={subscribedCalendars}
    {refresh}
    {calendars}
    bind:working={subscriptionsWorking}
  />
</section>

<style>
  .accounts {
    max-width: 48rem;
    margin: 2rem auto;
    padding: 0 1rem;
  }
  .accounts.compact {
    max-width: none;
    margin: 0;
    padding: 0;
  }
</style>
