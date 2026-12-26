<!-- Copyright 2026 hrzlgnm -->
<!-- SPDX-License-Identifier: MIT -->

<!-- The language of the interface (#750): a local preference of this
     installation. A choice applies and is saved at once; the languages keep
     their own names, so that yours is found in any of them. -->
<script lang="ts">
  import type { LanguagePreference } from '../contract'
  import { chooseLanguage, languagePreference, t } from '../i18n/i18n.svelte'
  import type { Choice } from '../shared/choice'
  import ListPicker from '../shared/ListPicker.svelte'
  import { createPending } from '../shared/pending.svelte'

  let { working = $bindable(false) }: { working?: boolean } = $props()

  const m = $derived(t().preferences.language)

  const CHOICES: Choice<LanguagePreference>[] = [
    { value: 'system', label: 'System' },
    { value: 'en', label: 'English' },
    { value: 'de', label: 'Deutsch' },
  ]

  /** The language in use, or the one picked while it is being saved. */
  let picked = $derived(languagePreference())
  const pending = createPending()
  $effect(() => {
    working = pending.working
  })

  const save = (preference: LanguagePreference) =>
    pending.run(async () => {
      try {
        await chooseLanguage(preference)
      } finally {
        // A failed save leaves the language as it was.
        picked = languagePreference()
      }
    })
</script>

<section class="language" aria-labelledby="language-title">
  <h2 id="language-title">{m.title}</h2>
  <ListPicker label={m.title} choices={CHOICES} bind:value={picked} onchange={save} />
  <p class="meta">{m.help}</p>
  {#if pending.error}
    <p class="error" role="alert">{pending.error.message}</p>
  {/if}
</section>
