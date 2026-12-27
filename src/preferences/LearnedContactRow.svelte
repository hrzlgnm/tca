<!-- Copyright 2026 hrzlgnm -->
<!-- SPDX-License-Identifier: MIT -->

<!-- One learned contact: its name and email address, edited in place
     and saved together, or deleted. -->
<script lang="ts">
  import { t } from '../i18n/i18n.svelte'
  import { tick } from 'svelte'
  import { commands, type LearnedContactView } from '../contract'
  import type { Pending } from '../shared/pending.svelte'

  const m = $derived(t().preferences.contacts)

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
  const label = $derived(m.contactIn(contact.email, contact.calendarName))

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
    const ok = window.confirm(m.confirmDelete(label))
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
        {m.name}
        <input
          type="text"
          aria-label={m.nameOf(label)}
          autocomplete="off"
          spellcheck="false"
          value={name}
          oninput={(event) => (nameDraft = event.currentTarget.value)}
        />
      </label>
      <label>
        {m.email}
        <input
          type="text"
          inputmode="email"
          aria-label={m.emailOf(label)}
          autocomplete="off"
          autocapitalize="off"
          spellcheck="false"
          value={email}
          oninput={(event) => (emailDraft = event.currentTarget.value)}
        />
      </label>
      <button type="submit" aria-label={m.save(label)}>{t().common.save}</button>
      <button type="button" class="quiet delete" aria-label={m.delete(label)} onclick={remove}>
        {t().common.delete}
      </button>
      {#if contact.edited}<span class="badge">{m.edited}</span>
      {:else}<span class="badge unused" data-word={m.edited} aria-hidden="true"></span>{/if}
    </fieldset>
  </form>
  {#if failure}<p class="error" role="alert">{failure.message}</p>{/if}
</li>

<style>
  /* The last column holds the badge, as wide as its word in the language
     shown. A row without one reserves that width, so that every row's
     fields line up. */
  fieldset {
    grid-template-columns: minmax(0, 1fr) minmax(0, 1fr) auto auto auto;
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
  .unused::before {
    content: attr(data-word);
    visibility: hidden;
  }
</style>
