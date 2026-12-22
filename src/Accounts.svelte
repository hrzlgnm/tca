<script lang="ts" module>
  /** A section of Accounts the keyboard can land in when it opens. */
  export type AccountsFocus = 'subscribe'
</script>

<script lang="ts">
  import { onMount } from 'svelte'
  import AccountsLoading from './AccountsLoading.svelte'
  import KnownWords from './accounts/KnownWords.svelte'
  import AccountRow from './accounts/AccountRow.svelte'
  import AccountSetup from './accounts/AccountSetup.svelte'
  import Categories from './accounts/Categories.svelte'
  import ReminderSound from './accounts/ReminderSound.svelte'
  import Subscriptions from './accounts/Subscriptions.svelte'
  import { createAccountAccess } from './accounts/access.svelte'
  import { createCalendars } from './accounts/calendars.svelte'
  import './accounts/accounts.css'
  import {
    commands,
    events,
    apiError,
    onCoreEvent,
    type Account,
    type CategoryColorView,
    type ApiError,
  } from './contract'

  /** Whether a lookup, add, login or removal is still running: whoever
   * shows this screen keeps it open until they settle. `focus` puts the
   * keyboard in a section once the screen opens. */
  let {
    working = $bindable(false),
    compact = false,
    focus = null,
  }: { working?: boolean; compact?: boolean; focus?: AccountsFocus | null } = $props()

  let accounts = $state<Account[]>([])
  let categoryColors = $state<CategoryColorView[]>([])
  let knownCategories = $state<string[]>([])
  let loading = $state(true)
  // Kept apart from the features' errors, so a list that loads again clears only its own.
  let listError = $state<ApiError | null>(null)
  // A Known words import in the settings section below is work too: leaving
  // would hide its answer, so it counts like a running account operation.
  let knownWordsWorking = $state(false)
  let categoriesWorking = $state(false)
  // Subscriptions run their own work, which counts like an account operation.
  let subscriptionsWorking = $state(false)
  let reminderSoundWorking = $state(false)
  $effect(() => {
    working =
      access.pending.working ||
      calendars.pending.working ||
      subscriptionsWorking ||
      categoriesWorking ||
      knownWordsWorking ||
      reminderSoundWorking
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
    const [listedAccounts, listedCalendars, colors, known] = await Promise.allSettled([
      commands.listAccounts(),
      commands.listCalendars(),
      commands.getCategoryColors(),
      commands.listKnownCategories(),
    ])
    if (current !== refreshes) return
    if (listedAccounts.status === 'fulfilled') accounts = listedAccounts.value
    if (colors.status === 'fulfilled' && Array.isArray(colors.value)) categoryColors = colors.value
    if (known.status === 'fulfilled' && Array.isArray(known.value)) knownCategories = known.value
    if (listedCalendars.status === 'fulfilled') calendars.load(listedCalendars.value)
    let failed: unknown = null
    for (const result of [listedAccounts, listedCalendars, colors, known]) {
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
</script>

<section class={['accounts', { compact }]} aria-labelledby="accounts-title">
  <h1 id="accounts-title">Accounts</h1>

  {#if loading}
    <AccountsLoading />
  {/if}

  {#if listError}
    <p class="error" role="alert">{listError.message}</p>
  {/if}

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

  <Categories
    known={knownCategories}
    bind:colors={categoryColors}
    {refresh}
    bind:working={categoriesWorking}
  />

  <KnownWords bind:working={knownWordsWorking} />

  <ReminderSound bind:working={reminderSoundWorking} />

  <AccountSetup {access} />
</section>

<style>
  .accounts {
    max-width: 36rem;
    margin: 2rem auto;
    padding: 0 1rem;
  }
  .accounts.compact {
    max-width: none;
    margin: 0;
    padding: 0;
  }
  .accounts.compact h1 {
    margin: 0 0 12px;
    font-size: 24px;
  }
</style>
