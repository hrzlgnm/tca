<script lang="ts" module>
  /** A section of Accounts the keyboard can land in when it opens. */
  export type AccountsFocus = 'subscribe'
</script>

<script lang="ts">
  import { onMount } from 'svelte'
  import AccountsLoading from './AccountsLoading.svelte'
  import KnownWords from './accounts/KnownWords.svelte'
  import CalendarRow from './accounts/CalendarRow.svelte'
  import Categories from './accounts/Categories.svelte'
  import Subscriptions from './accounts/Subscriptions.svelte'
  import { createCalendars } from './accounts/calendars.svelte'
  import './accounts/accounts.css'
  import {
    addAccount,
    CoreEvent,
    apiError,
    getCategoryColors,
    listAccounts,
    listCalendars,
    listKnownCategories,
    logInAgain,
    onCoreEvent,
    previewAccountSetup,
    removeAccount,
    type Account,
    type CategoryColorView,
    type ApiError,
    type SetupForm,
  } from './api'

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
  let address = $state('')
  let username = $state('')
  let usernameEdited = $state(false)
  let advancedUrl = $state('')
  let showAdvanced = $state(false)
  let password = $state('')
  let resolvedUrl = $state<string | null>(null)
  let busy = $state(false)
  let error = $state<ApiError | null>(null)
  // Kept apart from setup errors, so a list that loads again clears only its own.
  let listError = $state<ApiError | null>(null)
  let notice = $state('')
  let relogin = $state<Record<number, string>>({})
  let accountErrors = $state<Record<number, string>>({})
  // Accounts with a re-login running: a second one could finish first and
  // be overwritten by the older password.
  let loggingIn = $state<Record<number, boolean>>({})
  let removing = $state(0)
  // A Known words import in the settings section below is work too: leaving
  // would hide its answer, so it counts like a running account operation.
  let knownWordsWorking = $state(false)
  let categoriesWorking = $state(false)
  // Subscriptions run their own work, which counts like an account operation.
  let subscriptionsWorking = $state(false)
  $effect(() => {
    working =
      busy ||
      calendars.pending.working ||
      removing > 0 ||
      subscriptionsWorking ||
      categoriesWorking ||
      Object.values(loggingIn).some(Boolean) ||
      knownWordsWorking
  })
  const calendars = createCalendars(() => refresh())
  const accountCalendars = $derived(calendars.list.filter((calendar) => !calendar.subscription))
  const subscribedCalendars = $derived(calendars.list.filter((calendar) => calendar.subscription))

  const form = (): SetupForm => ({
    address,
    username,
    advancedUrl: showAdvanced && advancedUrl.trim() ? advancedUrl.trim() : null,
  })

  // Refreshes can finish out of order; only the newest may set the list.
  let refreshes = 0
  async function refresh() {
    const current = ++refreshes
    // The pulls settle independently: a failed Calendar pull must not
    // discard Accounts that loaded fine (and vice versa).
    const [listedAccounts, listedCalendars, colors, known] = await Promise.allSettled([
      listAccounts(),
      listCalendars(),
      getCategoryColors(),
      listKnownCategories(),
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
    const stopCalendars = onCoreEvent(CoreEvent.calendarChanged, () => refresh())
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

  // A password belongs to the server it was typed for: forget it with that server.
  function forgetServer() {
    resolvedUrl = null
    password = ''
  }

  function onAddress() {
    forgetServer()
    if (!usernameEdited) {
      const at = address.indexOf('@')
      username = at > 0 && !address.includes('/') ? address.slice(0, at).trim() : ''
    }
  }

  // Controls can overlap (toggle while a save runs): `busy` stays set
  // until every accepted operation settles, not just the first to finish.
  let pendingRuns = 0
  async function run(step: () => Promise<void>) {
    pendingRuns++
    busy = true
    error = null
    notice = ''
    try {
      await step()
    } catch (err) {
      error = apiError(err)
      // Discovery can land on a server that isn't CalDAV (it can't tell
      // without a login); let the user name the right URL instead.
      if (error.tried?.length) showAdvanced = true
    } finally {
      if (--pendingRuns === 0) busy = false
    }
  }

  const resolve = () =>
    run(async () => {
      resolvedUrl = (await previewAccountSetup(form())).url
    })

  const add = () =>
    run(async () => {
      if (!resolvedUrl) return
      const added = await addAccount(form(), resolvedUrl, password)
      notice = `${address.trim()} added with ${added.calendars.join(', ') || 'no Calendars'}.`
      address = username = advancedUrl = password = ''
      usernameEdited = showAdvanced = false
      resolvedUrl = null
      await refresh()
    })

  async function reLogIn(account: Account) {
    if (loggingIn[account.id]) return
    loggingIn[account.id] = true
    try {
      await logInAgain(account.id, relogin[account.id] ?? '')
      relogin[account.id] = ''
      accountErrors[account.id] = ''
      await refresh()
    } catch (err) {
      accountErrors[account.id] = apiError(err).message
    } finally {
      loggingIn[account.id] = false
    }
  }

  async function remove(account: Account) {
    if (account.unsyncedChanges > 0) {
      const ok = window.confirm(
        `${account.unsyncedChanges} changes in ${account.emailAddress} are not synced yet and will be lost. Remove it anyway?`,
      )
      if (!ok) return
    }
    removing++
    try {
      await removeAccount(account.id)
      await refresh()
    } catch (err) {
      accountErrors[account.id] = apiError(err).message
    } finally {
      removing--
    }
  }
</script>

<section class="accounts" class:compact aria-labelledby="accounts-title">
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
        <li>
          <div class="name">{account.emailAddress}</div>
          <div class="meta">
            {account.username} · {account.url} · {account.calendars}
            {account.calendars === 1 ? 'Calendar' : 'Calendars'}
          </div>
          <ul class="calendars">
            {#each accountCalendars.filter((c) => c.accountId === account.id) as calendar (calendar.id)}
              <CalendarRow {calendar} {calendars} />
            {/each}
          </ul>
          {#if account.needsLogin}
            <form class="row" onsubmit={(e) => (e.preventDefault(), reLogIn(account))}>
              <span class="badge">Needs login</span>
              <fieldset class="row" disabled={loggingIn[account.id]}>
                <input
                  type="password"
                  aria-label={`New password for ${account.emailAddress}`}
                  autocomplete="current-password"
                  bind:value={relogin[account.id]}
                />
                <button type="submit">Log in</button>
              </fieldset>
            </form>
          {/if}
          {#if accountErrors[account.id]}<p class="error" role="alert">
              {accountErrors[account.id]}
            </p>{/if}
          <button
            class="quiet"
            aria-label={`Remove ${account.emailAddress}`}
            onclick={() => remove(account)}
          >
            Remove
          </button>
        </li>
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

  <form
    class="setup"
    onsubmit={(e) => {
      e.preventDefault()
      if (resolvedUrl) add()
      else resolve()
    }}
  >
    <!-- Locked while a request runs, so a late reply can't pair with edited fields. -->
    <fieldset disabled={busy}>
      <label>
        Add calendar via email or server
        <input
          bind:value={address}
          oninput={onAddress}
          autocomplete="email"
          placeholder="you@example.org"
          required
        />
      </label>
      <label>
        User name
        <input
          bind:value={username}
          oninput={() => {
            usernameEdited = true
            // The password was typed for the previous user.
            password = ''
          }}
          autocomplete="username"
        />
      </label>
      <label class="row">
        <input type="checkbox" bind:checked={showAdvanced} onchange={forgetServer} />
        Advanced
      </label>
      {#if showAdvanced}
        <label>
          Advanced: server URL
          <input
            bind:value={advancedUrl}
            oninput={forgetServer}
            type="url"
            placeholder="https://dav.example.org/"
          />
        </label>
      {/if}

      {#if resolvedUrl}
        <p class="resolved" role="status">Server: <code>{resolvedUrl}</code></p>
        <label>
          App password
          <input bind:value={password} type="password" autocomplete="current-password" required />
        </label>
        <button type="submit" disabled={busy}>Add Account</button>
      {:else}
        <button type="submit" disabled={busy}>Continue</button>
      {/if}
    </fieldset>

    {#if error}
      <div class="error" role="alert">
        <p>{error.message}</p>
        {#if error.tried?.length}
          <ul>
            {#each error.tried as line}<li>{line}</li>{/each}
          </ul>
        {/if}
      </div>
    {/if}
    {#if notice}<p role="status">{notice}</p>{/if}
  </form>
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
