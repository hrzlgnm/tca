<!-- Copyright 2026 hrzlgnm -->
<!-- SPDX-License-Identifier: MIT -->

<!-- The people each Calendar learned and suggests as attendees, to correct by
     hand. Read once on opening: the attendee picker reads them on demand. -->
<script lang="ts">
  import { onMount } from 'svelte'
  import LearnedContactRow from './LearnedContactRow.svelte'
  import '../shared/settings-section.css'
  import { apiError, commands, type ApiError, type LearnedContactView } from '../contract'
  import { createPending } from '../shared/pending.svelte'

  /** Whether a save is still running: whoever shows this keeps it open until
   * it settles. */
  let { working = $bindable(false) }: { working?: boolean } = $props()

  type Group = { id: number; name: string; contacts: LearnedContactView[] }
  /** By Calendar, as the core sorts them; null until read. A saved contact
   * keeps its place, whatever its new name, until the tab is opened again. */
  let groups = $state<Group[] | null>(null)
  let readError = $state<ApiError | null>(null)

  // Keyed by the contact's place, since an edit may change its address.
  const pending = createPending<string>()
  $effect(() => {
    working = pending.working
  })

  onMount(async () => {
    try {
      const read: Group[] = []
      for (const contact of await commands.listLearnedContacts()) {
        const { calendarId: id, calendarName: name } = contact
        if (read.at(-1)?.id !== id) read.push({ id, name, contacts: [] })
        read.at(-1)!.contacts.push(contact)
      }
      groups = read
    } catch (err) {
      readError = apiError(err)
    }
  })
</script>

<section class="settings-section compact" aria-labelledby="contacts-title">
  <h1 id="contacts-title">Learned contacts</h1>
  <p class="meta">
    The people tca met in each Calendar’s Events and suggests as attendees. A contact you save here
    is no longer updated automatically. Your changes stay on this computer.
  </p>

  {#if readError}
    <p class="error" role="alert">{readError.message}</p>
  {:else if !groups}
    <p class="meta" role="status">Loading…</p>
  {:else}
    {#each groups as group (group.id)}
      <section class="group" aria-labelledby={`contacts-${group.id}`}>
        <h2 id={`contacts-${group.id}`}>{group.name}</h2>
        <ul>
          {#each group.contacts as contact, at (at)}
            <LearnedContactRow
              {contact}
              id={`${group.id}-${at}`}
              {pending}
              onsaved={(saved) => (group.contacts[at] = saved)}
            />
          {/each}
        </ul>
      </section>
    {:else}
      <p class="meta">No learned contacts yet. People on your Events will be listed here.</p>
    {/each}
  {/if}
</section>

<style>
  .group {
    margin-top: 1.5rem;
  }
  .group h2 {
    margin: 0 0 0.5rem;
    font-size: 1rem;
    overflow-wrap: anywhere;
  }
</style>
