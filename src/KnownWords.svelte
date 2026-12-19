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
    MAX_IMPORT_BYTES,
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
    if (file.size > MAX_IMPORT_BYTES) {
      contents = ''
      fileName = ''
      error = 'The file is too large to import.'
      return
    }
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
    // Snapshot what this import is from: the fields stay editable while it
    // runs, and the provenance must name the file and key that were sent.
    const source = { file: fileName, key: key.trim() }
    importing = true
    error = ''
    try {
      const imported = await importKnownWords(contents, key)
      // Merged only after core accepted the document: a failed import
      // leaves the set exactly as it was.
      last = mergeKnownWords(imported, source)
      words = knownWords()
    } catch (err) {
      error = failure(err).message
    } finally {
      importing = false
    }
  }

  function clear(): void {
    // Clear is the deliberate reset, never an undo of an import in flight.
    if (importing) return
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
      <input type="file" accept=".conf,text/plain" onchange={pick} />
    </label>
    <label>
      Key path
      <input
        bind:value={key}
        placeholder="spellcheck_ignore_words"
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
  .error {
    color: var(--accent);
  }
</style>
