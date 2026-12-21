<script lang="ts">
  // The Account setup form: look the server up, then log in with an app
  // password. Locked while a lookup or add runs.
  import type { AccountAccess } from './access.svelte'

  let { access }: { access: AccountAccess } = $props()
  const error = $derived(access.pending.error)
</script>

<form
  class="setup"
  onsubmit={(e) => {
    e.preventDefault()
    if (access.resolvedUrl) access.add()
    else access.resolve()
  }}
>
  <!-- Locked while a request runs, so a late reply can't pair with edited fields. -->
  <fieldset disabled={access.pending.busy}>
    <label>
      Add calendar via email or server
      <input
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
