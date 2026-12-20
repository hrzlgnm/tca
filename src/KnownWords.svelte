<!-- Copyright 2026 hrzlgnm -->
<!-- SPDX-License-Identifier: MIT -->

<script lang="ts">
  // Known words settings (ADR 0009 amendment): the one persistent set that
  // spell checking never flags. Words come from a HOCON `.conf` key of the
  // user's choosing or from Ignore; the set is local, never synced, and
  // Clear is its one bulk removal.
  import { tick } from 'svelte'
  import { failure, importKnownWords } from './api'
  import {
    clearKnownWords,
    knownWords,
    lastKnownImport,
    MAX_IMPORT_BYTES,
    mergeKnownWords,
    type KnownImport,
  } from './spell/known'

  let { working = $bindable(false) }: { working?: boolean } = $props()

  let key = $state('')
  let words = $state<string[]>(knownWords())
  let last = $state<KnownImport | null>(lastKnownImport())
  let error = $state('')
  let importing = $state(false)
  // The selected file, not its contents: it is read only when Import is
  // pressed, so a newer selection can never submit an older document.
  let file = $state<File | null>(null)
  let summary = $state<HTMLParagraphElement>()
  let importButton = $state<HTMLButtonElement>()

  // Whoever hosts this section keeps itself open while an import runs.
  $effect(() => {
    working = importing
  })

  function pick(event: Event): void {
    file = (event.currentTarget as HTMLInputElement).files?.[0] ?? null
    error = ''
  }

  async function runImport(): Promise<void> {
    if (!file || importing) return
    // Snapshot the selection and key: both stay editable while the read and
    // the import run, and the provenance names what was actually sent.
    const chosen = file
    const source = { file: chosen.name, key: key.trim() }
    const hadFocus = document.activeElement === importButton
    if (chosen.size > MAX_IMPORT_BYTES) {
      error = 'The file is too large to import.'
      return
    }
    importing = true
    error = ''
    try {
      let contents: string
      try {
        contents = await chosen.text()
      } catch {
        error = 'The file could not be read.'
        return
      }
      const imported = await importKnownWords(contents, source.key)
      // Merged only after core accepted the document: a failed import
      // leaves the set exactly as it was.
      last = mergeKnownWords(imported, source)
      words = knownWords()
    } catch (err) {
      error = failure(err).message
    } finally {
      importing = false
      // Importing disabled the pressed button: keep keyboard users on it
      // instead of dropping them on the page body.
      await tick()
      if (hadFocus && document.activeElement === document.body) importButton?.focus()
    }
  }

  async function clear(): Promise<void> {
    // Clear is the deliberate reset, never an undo of an import in flight.
    if (importing) return
    clearKnownWords()
    words = knownWords()
    last = null
    error = ''
    // The clicked button just became disabled: keep keyboard users on the
    // new state instead of dropping them on the page body.
    await tick()
    summary?.focus()
  }
</script>

<section class="known-words" aria-labelledby="known-words-title">
  <h2 id="known-words-title">Known words</h2>
  <p class="meta">
    Words spell checking never flags, in any Event or Time entry field. Import them from a HOCON
    <code>.conf</code> file, or Ignore a flagged word.
  </p>

  <form
    class="import"
    onsubmit={(event) => {
      event.preventDefault()
      void runImport()
    }}
  >
    <label>
      HOCON file
      <input type="file" accept=".conf,text/plain" required onchange={pick} />
    </label>
    <label>
      Key path
      <input
        bind:value={key}
        placeholder="spellcheck_ignore_words"
        autocomplete="off"
        spellcheck="false"
        required
      />
    </label>
    <button type="submit" bind:this={importButton} disabled={!file || importing}>
      {importing ? 'Importing…' : 'Import'}
    </button>
  </form>

  <p class="summary" aria-live="polite" bind:this={summary} tabindex="-1">
    {words.length}
    {words.length === 1 ? 'Known word' : 'Known words'}.
    {#if last}
      Last import: {last.key} from {last.file} added {last.added}.
    {/if}
  </p>

  {#if error}<p class="error" role="alert">{error}</p>{/if}

  <button type="button" onclick={clear} disabled={importing || (!words.length && !last)}>
    Clear Known words
  </button>
</section>

<style>
  .known-words {
    margin-top: 1.5rem;
  }
  .known-words h2 {
    margin: 0 0 0.5rem;
    font-size: 1rem;
  }
  .import {
    display: grid;
    gap: 0.5rem;
  }
  label {
    display: grid;
    gap: 0.25rem;
  }
  /* Native text and file fields, dressed (ADR 0013): an identifying border
     on --muted, which meets the non-text contrast ADR 0014 asks for. */
  input {
    font: inherit;
    color: var(--fg);
    background: var(--surface);
    border: 1px solid var(--muted);
    border-radius: 8px;
    padding: 6px 8px;
  }
  input:focus-visible,
  .known-words button:focus-visible {
    outline: 2px solid var(--accent);
    outline-offset: 2px;
  }
  input[type='file'] {
    padding: 4px;
  }
  input[type='file']::file-selector-button {
    font: inherit;
    color: var(--fg);
    background: var(--surface);
    border: 1px solid var(--muted);
    border-radius: 6px;
    padding: 4px 8px;
    margin-right: 8px;
    cursor: pointer;
  }
  input[type='file']::file-selector-button:hover {
    border-color: var(--accent);
  }
  /* Readable at a small size: --fg, not --muted, which misses AA on the
     dark surface (ADR 0014). */
  .summary,
  .meta {
    color: var(--fg);
  }
  .meta {
    font-size: 12.5px;
  }
  .summary {
    margin: 0.75rem 0 0.5rem;
    overflow-wrap: anywhere;
  }
  .summary:focus-visible {
    outline: 2px solid var(--accent);
    outline-offset: 2px;
    border-radius: 4px;
  }
  .error {
    color: var(--accent);
  }
</style>
