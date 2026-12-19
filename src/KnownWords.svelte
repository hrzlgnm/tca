<!-- Copyright 2026 hrzlgnm -->
<!-- SPDX-License-Identifier: MIT -->

<script lang="ts">
  // Known words settings (ADR 0009 amendment): the one persistent set that
  // spell checking never flags. Words come from a HOCON `.conf` key of the
  // user's choosing or from Ignore; the set is local, never synced, and
  // Clear is its one bulk removal.
  import { failure, importKnownWords } from './api'
  import {
    clearKnownWords,
    knownWords,
    lastKnownImport,
    mergeKnownWords,
    type KnownImport,
  } from './spell/known'

  let key = $state('')
  let words = $state<string[]>(knownWords())
  let last = $state<KnownImport | null>(lastKnownImport())
  let error = $state('')
  let importing = $state(false)
  // The picked file's contents, kept in the webview only until Import hands
  // them to core: the file is never re-read afterwards.
  let contents = $state('')
  let fileName = $state('')

  async function pick(event: Event): Promise<void> {
    const file = (event.currentTarget as HTMLInputElement).files?.[0]
    if (!file) return
    error = ''
    try {
      contents = await file.text()
      fileName = file.name
    } catch {
      contents = ''
      fileName = ''
      error = 'The file could not be read.'
    }
  }

  async function runImport(): Promise<void> {
    if (!contents || importing) return
    importing = true
    error = ''
    try {
      const imported = await importKnownWords(contents, key)
      // Merged only after core accepted the document: a failed import
      // leaves the set exactly as it was.
      last = mergeKnownWords(imported, { file: fileName, key: key.trim() })
      words = knownWords()
    } catch (err) {
      error = failure(err).message
    } finally {
      importing = false
    }
  }

  function clear(): void {
    clearKnownWords()
    words = knownWords()
    last = null
    error = ''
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
      <input type="file" accept=".conf,.json,text/plain" onchange={pick} />
    </label>
    <label>
      Key path
      <input
        bind:value={key}
        placeholder="spell.knownWords"
        autocomplete="off"
        spellcheck="false"
      />
    </label>
    <button type="submit" disabled={!contents || importing}>
      {importing ? 'Importing…' : 'Import'}
    </button>
  </form>

  <p class="summary" aria-live="polite">
    {words.length}
    {words.length === 1 ? 'Known word' : 'Known words'}.
    {#if last}
      Last import: {last.key} from {last.file} added {last.added}.
    {/if}
  </p>

  {#if error}<p class="error" role="alert">{error}</p>{/if}

  <button type="button" class="quiet" onclick={clear} disabled={!words.length && !last}>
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
  input {
    font: inherit;
    color: var(--fg);
    background: var(--surface);
    border: 1px solid var(--line2);
    border-radius: 8px;
    padding: 6px 8px;
  }
  input:focus-visible,
  button:focus-visible {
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
    border: 1px solid var(--line2);
    border-radius: 6px;
    padding: 4px 8px;
    margin-right: 8px;
    cursor: pointer;
  }
  input[type='file']::file-selector-button:hover {
    border-color: var(--accent);
  }
  button {
    font: inherit;
    color: var(--fg);
    background: var(--surface);
    border: 1px solid var(--line2);
    border-radius: 8px;
    padding: 6px 10px;
    cursor: pointer;
    justify-self: start;
  }
  button:hover:not(:disabled) {
    border-color: var(--accent);
  }
  button:disabled {
    opacity: 0.5;
    cursor: default;
  }
  .summary,
  .meta {
    color: var(--muted);
  }
  .summary {
    margin: 0.75rem 0 0.5rem;
  }
  .error {
    color: var(--accent);
  }
  .quiet {
    color: var(--muted);
  }
</style>
