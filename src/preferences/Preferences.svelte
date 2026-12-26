<!-- Copyright 2026 hrzlgnm -->
<!-- SPDX-License-Identifier: MIT -->

<!-- What belongs to this installation rather than to an Account: the
     language, Category colours, Known words and the Reminder sound. -->
<script lang="ts">
  import { t } from '../i18n/i18n.svelte'
  import { onMount } from 'svelte'
  import Categories from './Categories.svelte'
  import KnownWords from './KnownWords.svelte'
  import LanguageChoice from './LanguageChoice.svelte'
  import ReminderSound from './ReminderSound.svelte'
  import '../shared/settings-section.css'
  import {
    commands,
    events,
    apiError,
    onCoreEvent,
    type ApiError,
    type CategoryColorView,
  } from '../contract'

  /** Whether a save or import is still running: whoever shows this keeps it
   * open until it settles. */
  let { working = $bindable(false) }: { working?: boolean } = $props()

  let colors = $state<CategoryColorView[]>([])
  let known = $state<string[]>([])
  let readError = $state<ApiError | null>(null)
  let categoriesWorking = $state(false)
  let knownWordsWorking = $state(false)
  let reminderSoundWorking = $state(false)
  let languageWorking = $state(false)
  $effect(() => {
    working = languageWorking || categoriesWorking || knownWordsWorking || reminderSoundWorking
  })

  // Reads can finish out of order; only the newest may set the list.
  let refreshes = 0
  async function refresh() {
    const current = ++refreshes
    // They settle independently: a failed read of the Categories on Events
    // must not discard the colours that loaded (and vice versa).
    const [readColors, readKnown] = await Promise.allSettled([
      commands.getCategoryColors(),
      commands.listKnownCategories(),
    ])
    if (current !== refreshes) return
    if (readColors.status === 'fulfilled') colors = readColors.value
    if (readKnown.status === 'fulfilled') known = readKnown.value
    const failed = [readColors, readKnown].find((read) => read.status === 'rejected')
    readError = failed ? apiError(failed.reason) : null
  }

  // Events bring new Categories, announced as `calendarChanged`.
  onMount(() => {
    const stopCalendars = onCoreEvent(events.calendarChanged, () => refresh())
    // Registration is async: read only once it lands, so a change announced
    // in the gap is read from the store instead of missed by the listener.
    void stopCalendars.then(
      () => refresh(),
      () => refresh(),
    )
    return () => stopCalendars.then((unlisten) => unlisten())
  })
</script>

<section class="settings-section compact" aria-labelledby="preferences-title">
  <h1 id="preferences-title">{t().preferences.title}</h1>

  {#if readError}
    <p class="error" role="alert">{readError.message}</p>
  {/if}

  <LanguageChoice bind:working={languageWorking} />

  <ReminderSound bind:working={reminderSoundWorking} />

  <Categories {known} bind:colors {refresh} bind:working={categoriesWorking} />

  <KnownWords bind:working={knownWordsWorking} />
</section>
