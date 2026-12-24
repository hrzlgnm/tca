<!-- Copyright 2026 hrzlgnm -->
<!-- SPDX-License-Identifier: MIT -->

<!-- The people each Calendar learned and suggests as attendees, to correct by
     hand. Read once on opening: the attendee picker reads them on demand. -->
<script lang="ts">
  import { onMount, tick } from 'svelte'
  import LearnedContactRow from './LearnedContactRow.svelte'
  import '../shared/settings-section.css'
  import { apiError, commands, type ApiError, type LearnedContactView } from '../contract'
  import { createPending } from '../shared/pending.svelte'

  /** Whether a save is still running: whoever shows this keeps it open until
   * it settles. */
  let { working = $bindable(false) }: { working?: boolean } = $props()

  /** `id` names a contact while the tab is open: an edit may change its
   * address, and a deletion its place. */
  type Row = { id: string; contact: LearnedContactView }
  type Group = { id: number; name: string; rows: Row[] }
  /** By Calendar, as the core sorts them; null until read. A saved contact
   * keeps its place, whatever its new name, until the tab is opened again. */
  let groups = $state<Group[] | null>(null)
  let readError = $state<ApiError | null>(null)

  const pending = createPending<string>()
  $effect(() => {
    working = pending.working
  })

  onMount(async () => {
    try {
      const read: Group[] = []
      for (const contact of await commands.listLearnedContacts()) {
        const { calendarId: id, calendarName: name } = contact
        if (read.at(-1)?.id !== id) read.push({ id, name, rows: [] })
        const { rows } = read.at(-1)!
        rows.push({ id: `${id}-${rows.length}`, contact })
      }
      groups = read
    } catch (err) {
      readError = apiError(err)
    }
  })

  let section = $state<HTMLElement | null>(null)
  let heading = $state<HTMLElement | null>(null)

  /** Drops a deleted contact, and its Calendar's group with the last one. */
  async function drop(id: string) {
    const at = groups!.flatMap((group) => group.rows).findIndex((row) => row.id === id)
    groups = groups!
      .map((group) => ({ ...group, rows: group.rows.filter((row) => row.id !== id) }))
      .filter((group) => group.rows.length)
    await tick()
    // The focused Delete button left with its row: go on at the next one.
    if (document.activeElement !== document.body) return
    const buttons = section?.querySelectorAll<HTMLElement>('button.delete') ?? []
    ;(buttons[Math.min(at, buttons.length - 1)] ?? heading)?.focus()
  }
</script>

<section class="settings-section compact" aria-labelledby="contacts-title" bind:this={section}>
  <h1 id="contacts-title" tabindex="-1" bind:this={heading}>Learned contacts</h1>
  <p class="meta">
    The people tca met in each Calendar’s Events and suggests as attendees. A contact you save here
    is no longer updated automatically, and one you delete comes back only if you invite them again.
    Your changes stay on this computer.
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
          {#each group.rows as row (row.id)}
            <LearnedContactRow
              contact={row.contact}
              id={row.id}
              {pending}
              onsaved={(saved) => (row.contact = saved)}
              ondeleted={() => drop(row.id)}
            />
          {/each}
        </ul>
      </section>
    {:else}
      <p class="meta">No learned contacts. People on your Events will be listed here.</p>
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
