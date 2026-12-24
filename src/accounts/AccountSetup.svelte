<script lang="ts">
  // The Account setup form: look the server up, then log in with an app
  // password. Locked while a lookup or add runs.
  import { tick } from 'svelte'
  import type { AccountAccess } from './access.svelte'

  let { access }: { access: AccountAccess } = $props()
  const error = $derived(access.pending.error)
  let form = $state<HTMLFormElement | null>(null)
  let address = $state<HTMLInputElement | null>(null)
  let password = $state<HTMLInputElement | null>(null)
  let advanced = $state<HTMLInputElement | null>(null)

  async function submit() {
    await (access.resolvedUrl ? access.add() : access.resolve())
    // The locked fieldset dropped focus and the step may have changed:
    // give the keyboard the next field, unless it moved on.
    await tick()
    const active = document.activeElement
    if (active && active !== document.body && !form?.contains(active)) return
    // After a failure, the field to fix: the password a server refused,
    // the Advanced URL a discovery that tried URLs opened, or the address.
    // A failed add no field caused (the network, say) stays on its button.
    const submitButton = form?.querySelector<HTMLElement>('button[type="submit"]')
    const next = access.resolvedUrl
      ? !error || error.kind === 'needsLogin'
        ? password
        : submitButton
      : error?.tried?.length
        ? advanced
        : address
    next?.focus()
  }
</script>

<form class="setup" bind:this={form} onsubmit={(e) => (e.preventDefault(), submit())}>
  <!-- Locked while a request runs, so a late reply can't pair with edited fields. -->
  <fieldset disabled={access.pending.busy}>
    <label>
      Add calendar via email or server
      <input
        id="account-address"
        bind:this={address}
        bind:value={access.setup.address}
        oninput={() => access.onAddress()}
        autocomplete="email"
        placeholder="you@example.org"
        required
      />
    </label>
    <label>
      User name
      <input
        bind:value={access.setup.username}
        oninput={() => {
          access.setup.usernameEdited = true
          // The password was typed for the previous user.
          access.setup.password = ''
        }}
        autocomplete="username"
      />
    </label>
    <label class="row">
      <input
        type="checkbox"
        bind:checked={access.setup.showAdvanced}
        onchange={() => access.forgetServer()}
      />
      Advanced
    </label>
    {#if access.setup.showAdvanced}
      <label>
        Advanced: server URL
        <input
          bind:this={advanced}
          bind:value={access.setup.advancedUrl}
          oninput={() => access.forgetServer()}
          type="url"
          placeholder="https://dav.example.org/"
        />
      </label>
    {/if}

    {#if access.resolvedUrl}
      <p class="resolved" role="status">Server: <code>{access.resolvedUrl}</code></p>
      <label>
        App password
        <input
          bind:this={password}
          bind:value={access.setup.password}
          type="password"
          autocomplete="current-password"
          required
        />
      </label>
      <button type="submit" disabled={access.pending.busy}>Add Account</button>
    {:else}
      <button type="submit" disabled={access.pending.busy}>Continue</button>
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
  {#if access.pending.notice}<p role="status">{access.pending.notice}</p>{/if}
</form>

<style>
  /* First under the heading, which already spaces it. */
  .setup {
    margin-top: 0;
  }
</style>
