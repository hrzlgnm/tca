<!-- Copyright 2026 hrzlgnm -->
<!-- SPDX-License-Identifier: MIT -->

<!-- One learned contact: its name and email address, edited in place
     and saved together, or deleted. -->
<script lang="ts">
  import { tick } from 'svelte'
  import { commands, type LearnedContactView } from '../contract'
  import type { Pending } from '../shared/pending.svelte'

  let {
    contact,
    id,
    pending,
    onsaved,
    ondeleted,
  }: {
    contact: LearnedContactView
    /** Names this row among all of them, whatever its address becomes. */
    id: string
    pending: Pending<string>
    onsaved: (contact: LearnedContactView) => void
    ondeleted: () => void
  } = $props()

  // What the user typed and has not saved; without it a field shows the
  // stored value.
  let nameDraft = $state<string | null>(null)
  let emailDraft = $state<string | null>(null)
  const name = $derived(nameDraft ?? contact.name ?? '')
  const email = $derived(emailDraft ?? contact.email)
  const failure = $derived(pending.failure(id))

  // The same address may be a contact of several Calendars.
  const label = $derived(`${contact.email} in ${contact.calendarName}`)

  async function run(step: () => Promise<void>) {
    if (pending.running(id)) return
    const focused = document.activeElement as HTMLElement | null
    await pending.runFor(id, step)
    await tick()
    // Disabling the form while it ran dropped the focus on the page.
    if (document.activeElement === document.body) focused?.focus()
  }

  const save = () =>
    run(async () => {
      const saved = await commands.editLearnedContact(
        contact.calendarId,
        contact.email,
        email,
        name.trim() ? name : null,
      )
      onsaved(saved)
      // Only a saved edit is dropped: a refused one stays, to be fixed.
      nameDraft = emailDraft = null
    })

  async function remove() {
    const ok = window.confirm(
      `Delete ${label}? It comes back only if you invite this address again.`,
    )
    if (!ok) return
    await run(async () => {
      await commands.deleteLearnedContact(contact.calendarId, contact.email)
      ondeleted()
    })
  }
</script>

<li>
  <form onsubmit={(event) => (event.preventDefault(), save())}>
    <fieldset disabled={pending.running(id)}>
      <label>
        Name
        <input
          type="text"
          aria-label={`Name of ${label}`}
          autocomplete="off"
          spellcheck="false"
          value={name}
          oninput={(event) => (nameDraft = event.currentTarget.value)}
        />
      </label>
      <label>
        Email address
        <input
          type="text"
          inputmode="email"
          aria-label={`Email address of ${label}`}
          autocomplete="off"
          autocapitalize="off"
          spellcheck="false"
          value={email}
          oninput={(event) => (emailDraft = event.currentTarget.value)}
        />
      </label>
      <button type="submit" aria-label={`Save ${label}`}>Save</button>
      <button type="button" class="quiet delete" aria-label={`Delete ${label}`} onclick={remove}>
        Delete
      </button>
      {#if contact.edited}<span class="badge">Edited</span>{/if}
    </fieldset>
  </form>
  {#if failure}<p class="error" role="alert">{failure.message}</p>{/if}
</li>

<style>
  /* The last column holds the badge, kept free without one so that every
     row's fields line up. */
  fieldset {
    grid-template-columns: minmax(0, 1fr) minmax(0, 1fr) auto auto 3.5rem;
    align-items: end;
  }
  label {
    gap: 0.25rem;
  }
  input {
    width: 100%;
  }
  .badge {
    line-height: 32px;
  }
</style>
