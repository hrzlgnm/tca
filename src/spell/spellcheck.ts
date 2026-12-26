// Copyright 2026 hrzlgnm
// SPDX-License-Identifier: MIT

// Inline spelling suggestions for a text input or textarea (ADR 0009):
// dictionary suggestions immediately, an optional local model's only when
// the field's AI button asks for them, painted as underlines in a mirrored-text
// overlay beneath the (transparent-text) input. It is an attachment so callers
// keep their own input markup, styling and bindings; accepting a suggestion
// only edits the input's value and fires its normal input event.

import { mdiCreation } from '@mdi/js'
import { tick, untrack } from 'svelte'
import type { Attachment } from 'svelte/attachments'
import { commands, type SpellingSuggestion } from '../contract'
import {
  checkText,
  codePointLength,
  dedupeSuggestions,
  matchCase,
  replaceCodePoints,
  sliceCodePoints,
  spanIsSkipped,
  suggestFor,
} from './check'
import { isKnownWord, onKnownWordsChange, rememberKnownWord } from './known'
import { onLanguageChange, t } from '../i18n/i18n.svelte'

interface Flag {
  /** Character (code point) indices, like the core's. */
  start: number
  end: number
  word: string
  /** Filled lazily for dictionary flags, eagerly for model ones. */
  suggestions?: string[]
}

let optionIds = 0

/** The model settings are read once at startup, so one answer serves every
 * field: the ask is shared, never repeated per attachment. */
let availability: Promise<boolean> | undefined

function spellModelAvailable(): Promise<boolean> {
  availability ??= Promise.resolve()
    .then(() => commands.spellModelEnabled())
    .catch(() => {
      // A failed ask is not an answer: forget it so a later field retries,
      // instead of hiding every AI button for the rest of the app's run.
      availability = undefined
      return false
    })
  return availability
}

/** Drops the remembered answer. Only tests change the mocked configuration. */
export function forgetSpellModelAvailability(): void {
  availability = undefined
}

/** The field's own name, so its AI button is told apart from its siblings'. */
function fieldName(input: HTMLInputElement | HTMLTextAreaElement): string {
  const labelled = input.getAttribute('aria-label')?.trim()
  if (labelled) return labelled
  for (const label of input.labels ?? []) {
    const name = label.textContent?.trim()
    if (name) return name
  }
  return ''
}

/** Styles the overlay, menu and AI button once per document. */
function ensureStyles(): void {
  if (document.querySelector('style[data-spellcheck]')) return
  const style = document.createElement('style')
  style.dataset.spellcheck = ''
  style.textContent = `
.spell-field { position: relative; display: flex; align-items: flex-start; gap: 4px; width: 100%; }
.spell-text { position: relative; display: block; flex: 1; min-width: 0; }
.spell-text > :is(input, textarea) { position: relative; z-index: 1; display: block; width: 100%; }
.spell-mirror {
  position: absolute; inset: 0; z-index: 0; overflow: hidden;
  pointer-events: none; white-space: pre; color: transparent;
}
.spell-mirror .spell-flag { text-decoration: underline wavy var(--danger); text-underline-offset: 2px; }
.spell-ai {
  flex: none; align-self: flex-start; padding: 6px 8px; border-radius: 8px;
  border: 1px solid var(--muted); background: var(--surface); color: var(--fg);
  font: inherit; line-height: 1; cursor: pointer;
}
.spell-ai:hover:not([aria-disabled='true']) { border-color: var(--accent); }
.spell-ai:focus-visible { outline: 2px solid var(--accent); outline-offset: 1px; }
.spell-ai[aria-disabled='true']:not([aria-busy='true']) { opacity: 0.5; cursor: default; }
.spell-ai::after {
  content: ''; display: inline-block; box-sizing: border-box; width: 12px; height: 12px;
  margin-left: 6px; border: 2px solid transparent; border-radius: 50%; vertical-align: -1px;
}
.spell-ai[aria-busy='true'] { opacity: 0.6; cursor: progress; }
.spell-ai[aria-busy='true']::after {
  border-color: currentColor; border-right-color: transparent;
  animation: spell-ai-spin 0.8s linear infinite;
}
@keyframes spell-ai-spin { to { transform: rotate(360deg); } }
@media (prefers-reduced-motion: reduce) {
  .spell-ai[aria-busy='true']::after { animation: none; border-right-color: currentColor; opacity: 0.5; }
}
.spell-menu {
  position: absolute; z-index: 2; margin: 0; padding: 4px; list-style: none;
  min-width: 120px; max-width: 280px; overflow: auto; max-height: 180px;
  background: var(--surface); color: var(--fg);
  border: 1px solid var(--muted); border-radius: 8px;
  box-shadow: 0 8px 24px rgb(0 0 0 / 0.18);
}
.spell-menu [role='option'] {
  padding: 4px 8px; border-radius: 6px; font-size: 13px; cursor: pointer;
}
.spell-menu [role='option'][aria-selected='true'] { background: color-mix(in srgb, var(--accent) 14%, transparent); }
.spell-menu .spell-ignore { color: var(--muted); }
`
  document.head.append(style)
}

/** Whether a span is already Known: the whole span, or every hyphen-separated
 * part of it (checking compares hyphenated text part by part). */
function spanIsKnown(word: string): boolean {
  if (isKnownWord(word)) return true
  const parts = word.split('-').filter((part) => part.trim())
  return parts.length > 1 && parts.every((part) => isKnownWord(part))
}

/** The core's suggestion spans, as flags over the current text. Known spans
 * are kept here and filtered when consumed (`flags()`), so Clear can bring
 * the model's answer back without another check. */
function toFlags(text: string, suggestions: SpellingSuggestion[]): Flag[] {
  return suggestions
    .filter((suggestion) => !spanIsSkipped(text, suggestion.start, suggestion.end))
    .map((suggestion) => {
      const word = sliceCodePoints(text, suggestion.start, suggestion.end)
      return {
        start: suggestion.start,
        end: suggestion.end,
        word,
        suggestions: [matchCase(suggestion.replacement, word)],
      }
    })
}

/** Character index -> UTF-16 index, for selection APIs. */
function unitIndex(text: string, codePointIndex: number): number {
  return [...text].slice(0, codePointIndex).join('').length
}

export const spellcheck: Attachment<HTMLInputElement | HTMLTextAreaElement> = (input) => {
  ensureStyles()

  const field = document.createElement('span')
  field.className = 'spell-field'
  const text = document.createElement('span')
  text.className = 'spell-text'
  const mirror = document.createElement('span')
  mirror.className = 'spell-mirror'
  mirror.setAttribute('aria-hidden', 'true')
  const menu = document.createElement('ul')
  menu.className = 'spell-menu'
  menu.setAttribute('role', 'listbox')
  menu.id = `spell-menu-${++optionIds}`
  menu.hidden = true
  input.setAttribute('aria-haspopup', 'listbox')
  input.setAttribute('aria-autocomplete', 'list')
  input.setAttribute('aria-expanded', 'false')

  // Re-parenting drops focus: remember it first, then restore it (and the
  // selection) for the attachments and bindings that focused the field
  // before this one.
  const hadFocus = document.activeElement === input
  const selection: [number | null, number | null] = [input.selectionStart, input.selectionEnd]
  input.before(field)
  text.append(mirror, input)
  field.append(text, menu)
  if (hadFocus) {
    input.focus()
    if (selection[0] !== null) input.setSelectionRange(selection[0], selection[1] ?? selection[0])
  }

  // Session state: dismissals last as long as this field's attachment.
  let name = ''
  const dismissed = new Set<string>()
  /** The model's flags for the current text, or null while it has none. */
  let fromModel: Flag[] | null = null
  let opened: Flag | null = null
  let active = 0
  let inFlight = false
  let destroyed = false
  let ai: HTMLButtonElement | undefined

  const flags = (): Flag[] => {
    const dictionary = checkText(input.value)
    // The model's answer is cached per text, but a Known word may have been
    // added since it arrived: re-check membership now, not only on arrival.
    const model = fromModel?.filter((flag) => !spanIsKnown(flag.word)) ?? null
    const shown = model === null ? dictionary : mergeFlags(model, dictionary)
    return shown.filter((flag) => !dismissed.has(flag.word.toLocaleLowerCase()))
  }

  /** The model's flags with the dictionary's suggestions for the words they
   * cover (model first, then dictionary, de-duplicated and capped), plus the
   * dictionary flags the model did not touch. */
  function mergeFlags(model: Flag[], dictionary: Flag[]): Flag[] {
    const covered = (flag: Flag, word: Flag) => flag.start < word.end && word.start < flag.end
    const merged = model.map((flag) => ({
      ...flag,
      suggestions: dedupeSuggestions([
        ...(flag.suggestions ?? []),
        ...dictionary
          .filter((word) => covered(flag, word))
          .flatMap((word) => suggestFor(word.word)),
      ]),
    }))
    const untouched = dictionary.filter((word) => !model.some((flag) => covered(flag, word)))
    return [...merged, ...untouched].sort((a, b) => a.start - b.start)
  }

  /** Lays the mirror's text out exactly as the field lays out its own. Runs
   * after every change of text too: a new line can bring up a scrollbar or
   * scroll the field. */
  function alignMirror(): void {
    const style = getComputedStyle(input)
    mirror.style.font = style.font
    mirror.style.letterSpacing = style.letterSpacing
    mirror.style.lineHeight = style.lineHeight
    mirror.style.padding = style.padding
    mirror.style.borderWidth = style.borderWidth
    mirror.style.borderStyle = style.borderStyle
    mirror.style.boxSizing = style.boxSizing
    mirror.style.textAlign = style.textAlign
    mirror.style.textIndent = style.textIndent
    mirror.style.direction = style.direction
    mirror.style.whiteSpace =
      input instanceof HTMLTextAreaElement ? style.whiteSpace || 'pre-wrap' : 'pre'
    mirror.style.overflowWrap = style.overflowWrap
    mirror.style.wordBreak = style.wordBreak
    // A scrollbar takes width from the field's text but none from the
    // mirror, which would then wrap lines at a different place: reserve it.
    const borders =
      (parseFloat(style.borderLeftWidth) || 0) + (parseFloat(style.borderRightWidth) || 0)
    const scrollbar = Math.max(0, input.offsetWidth - input.clientWidth - borders)
    mirror.style.paddingRight = `${(parseFloat(style.paddingRight) || 0) + scrollbar}px`
    onScroll()
  }

  // A bound value can be written without an input event (a late detail
  // filling the draft): mirror those writes too. The browser's own editing
  // does not go through this setter, so `input` still drives typing.
  const valuePrototype =
    input instanceof HTMLTextAreaElement
      ? HTMLTextAreaElement.prototype
      : HTMLInputElement.prototype
  const valueDescriptor = Object.getOwnPropertyDescriptor(valuePrototype, 'value')
  if (valueDescriptor?.get && valueDescriptor?.set) {
    Object.defineProperty(input, 'value', {
      configurable: true,
      get() {
        return valueDescriptor.get!.call(this)
      },
      set(value: string) {
        const previous = valueDescriptor.get!.call(this)
        valueDescriptor.set!.call(this, value)
        if (previous === value) return
        // A write that is not typing (a binding, a late detail): the menu
        // and the model's answer were for the text that was there.
        close()
        fromModel = null
        render()
      },
    })
  }

  function render(): void {
    const characters = [...input.value]
    const shown = flags()
    mirror.replaceChildren()
    let cursor = 0
    for (const flag of shown) {
      if (flag.start < cursor || flag.end > characters.length) continue
      if (flag.start > cursor) mirror.append(characters.slice(cursor, flag.start).join(''))
      const span = document.createElement('span')
      span.className = 'spell-flag'
      span.dataset.start = String(flag.start)
      span.textContent = characters.slice(flag.start, flag.end).join('')
      mirror.append(span)
      cursor = flag.end
    }
    if (cursor < characters.length) mirror.append(characters.slice(cursor).join(''))
    // A trailing line break opens an empty line in the field, but takes no
    // height in the mirror, which then could not scroll as far. One more
    // break gives that line its height, and takes none itself.
    mirror.append('\n')
    alignMirror()
    updateAi()
  }

  function close(): void {
    opened = null
    active = 0
    menu.hidden = true
    menu.replaceChildren()
    input.setAttribute('aria-expanded', 'false')
    input.removeAttribute('aria-activedescendant')
    input.removeAttribute('aria-controls')
  }

  /** Moves the highlight without rebuilding the menu under the pointer. */
  function setActive(index: number): void {
    active = index
    menu.querySelectorAll<HTMLElement>('[role="option"]').forEach((item, at) => {
      item.setAttribute('aria-selected', String(at === index))
    })
    if (opened) {
      input.setAttribute('aria-activedescendant', `${menu.id}-${index}`)
      // Focus stays in the field, so the menu must scroll itself.
      document.getElementById(`${menu.id}-${index}`)?.scrollIntoView?.({ block: 'nearest' })
    }
  }

  function renderMenu(): void {
    if (!opened) {
      close()
      return
    }
    const suggestions = opened.suggestions ?? []
    const options = [
      ...suggestions.map((suggestion) => ({ label: suggestion, ignore: false })),
      { label: t().spelling.ignore, ignore: true },
    ]
    menu.replaceChildren(
      ...options.map((option, index) => {
        const item = document.createElement('li')
        item.id = `${menu.id}-${index}`
        item.setAttribute('role', 'option')
        item.setAttribute('aria-selected', String(index === active))
        if (option.ignore) item.className = 'spell-ignore'
        // A stable identity: a suggestion may literally read "Ignore".
        item.dataset.choice = option.ignore ? '\u0000ignore' : option.label.toLocaleLowerCase()
        item.textContent = option.label
        // Keep focus in the input while clicking the menu.
        item.addEventListener('mousedown', (event) => event.preventDefault())
        item.addEventListener('mouseenter', () => setActive(index))
        item.addEventListener('click', () => choose(index))
        return item
      }),
    )
    menu.hidden = false
    input.setAttribute('aria-expanded', 'true')
    input.setAttribute('aria-controls', menu.id)
    input.setAttribute('aria-activedescendant', `${menu.id}-${active}`)

    const span = mirror.querySelector<HTMLElement>(`[data-start="${opened.start}"]`)
    const width = field.clientWidth
    const left = Math.max(
      0,
      Math.min((span?.offsetLeft ?? 0) - input.scrollLeft, width - menu.offsetWidth),
    )
    // A textarea's flag sits on its own wrapped line; an input has one line.
    const line = input instanceof HTMLTextAreaElement ? (span?.offsetHeight ?? 0) : 0
    const top = span && line ? span.offsetTop - input.scrollTop + line : input.offsetHeight

    // Room decides the side, like the List picker: never taller than what
    // the window has, and above the field when below is cramped.
    const gap = 4
    const margin = 12
    const box = input.getBoundingClientRect()
    const roomBelow = innerHeight - box.bottom - gap - margin
    const roomAbove = box.top - gap - margin
    const below = !(roomBelow < 120 && roomAbove > roomBelow)
    menu.style.maxHeight = `${Math.max(0, Math.min(180, below ? roomBelow : roomAbove))}px`
    menu.style.left = `${left}px`
    if (below) {
      menu.style.top = `${input.offsetTop + top + gap}px`
      menu.style.bottom = ''
    } else {
      menu.style.top = ''
      menu.style.bottom = `${field.offsetHeight - input.offsetTop + gap}px`
    }
  }

  function open(flag: Flag): void {
    // Dictionary suggestions are computed here, when the word is opened,
    // never on every keystroke.
    flag.suggestions ??= suggestFor(flag.word)
    // Known words are suppressions only, never offered as replacements,
    // whichever source proposed them.
    flag.suggestions = flag.suggestions.filter((suggestion) => !isKnownWord(suggestion))
    opened = flag
    active = 0
    renderMenu()
  }

  function choose(index: number): void {
    if (!opened) return
    if (index >= (opened.suggestions ?? []).length) {
      ignore(opened)
      return
    }
    const replacement = (opened.suggestions ?? [])[index]
    const { start, end } = opened
    close()
    input.value = replaceCodePoints(input.value, start, end, replacement)
    input.dispatchEvent(new Event('input', { bubbles: true }))
    const caret = unitIndex(input.value, start + codePointLength(replacement))
    input.setSelectionRange(caret, caret)
    input.focus()
  }

  /** Closes the menu for this field only: Escape is a dismissal, not a
   * decision about the word, so it lasts as long as the attachment. */
  function dismiss(flag: Flag): void {
    dismissed.add(flag.word.toLocaleLowerCase())
    close()
    render()
  }

  /** The menu's Ignore: a decision about the word, so it joins the one Known
   * words set and stays ignored in every field and after a restart. The whole
   * span is stored; checking matches a whole hyphenated token first, so its
   * parts are covered too, and the cached model answer stays intact. */
  function ignore(flag: Flag): void {
    rememberKnownWord(flag.word)
    close()
    render()
  }

  /** The next flagged word after the caret, wrapping around. */
  function nextFlag(): Flag | null {
    const shown = flags()
    if (!shown.length) return null
    const caret = codePointLength(input.value.slice(0, input.selectionStart ?? 0))
    return shown.find((flag) => flag.start > caret) ?? shown[0]
  }

  function onInput(): void {
    if (destroyed) return
    // The suggestions were for the old text: an open menu must not accept
    // its stored span into the new one, and the model's answer is stale too.
    close()
    fromModel = null
    render()
  }

  function onScroll(): void {
    mirror.scrollLeft = input.scrollLeft
    mirror.scrollTop = input.scrollTop
  }

  function onClick(): void {
    const caret = codePointLength(input.value.slice(0, input.selectionStart ?? 0))
    const flag = flags().find((candidate) => candidate.start <= caret && caret <= candidate.end)
    if (flag) open(flag)
    else close()
  }

  function onKeydown(event: Event): void {
    if (!(event instanceof KeyboardEvent)) return
    // An IME's Enter confirms the composition, never a suggestion.
    if (event.isComposing || event.keyCode === 229) return
    if (event.ctrlKey && event.key === '.') {
      event.preventDefault()
      const flag = nextFlag()
      if (!flag) return
      input.setSelectionRange(unitIndex(input.value, flag.start), unitIndex(input.value, flag.end))
      open(flag)
      return
    }
    if (!opened) return
    if (event.key === 'ArrowDown' || event.key === 'ArrowUp') {
      event.preventDefault()
      const count = (opened.suggestions ?? []).length + 1
      setActive((active + (event.key === 'ArrowDown' ? 1 : count - 1)) % count)
    } else if (event.key === 'Enter') {
      event.preventDefault()
      event.stopPropagation()
      choose(active)
    } else if (event.key === 'Escape') {
      event.preventDefault()
      event.stopPropagation()
      dismiss(opened)
    }
  }

  function onBlur(): void {
    close()
  }

  /** The button's name in words: which field it checks, and what it is doing. */
  function aiLabel(busy: boolean): string {
    const m = t().spelling
    return busy ? m.checkingWithAi(name) : m.checkWithAi(name)
  }

  /** Shows the button's state in words, not just in looks: which field it
   * checks, what it is doing, and that it is refused while empty or busy. */
  function updateAi(): void {
    if (!ai) return
    const empty = input.value.trim() === ''
    // Never the `disabled` attribute: disabling a focused button drops focus
    // back to the page, losing a keyboard user's place. The guards keep one
    // request per field and none for empty text, and `aria-disabled` says so.
    ai.setAttribute('aria-label', aiLabel(inFlight))
    ai.title = aiLabel(inFlight)
    if (inFlight || empty) ai.setAttribute('aria-disabled', 'true')
    else ai.removeAttribute('aria-disabled')
    if (inFlight) ai.setAttribute('aria-busy', 'true')
    else ai.removeAttribute('aria-busy')
  }

  /** Asks the model once for the whole field, only when the user pressed. */
  async function runModel(): Promise<void> {
    if (destroyed || inFlight) return
    const text = input.value
    if (!text.trim()) return
    inFlight = true
    updateAi()
    let answer: SpellingSuggestion[] | null = null
    try {
      answer = await commands.checkSpelling(text)
    } catch {
      // An unreachable core is the no-model case: the dictionary's stay.
    }
    inFlight = false
    if (destroyed) return
    updateAi()
    // Discard answers for text that is no longer current.
    if (input.value !== text) return
    const modelFlags = answer === null ? null : toFlags(text, answer)
    // A non-empty answer whose spans are all skipped is no usable answer:
    // the dictionary's stay. An explicit empty answer adds nothing.
    const unusable = answer !== null && answer.length > 0 && modelFlags?.length === 0
    fromModel = unusable ? null : modelFlags
    render()
    const stillOpen = opened && flags().find((flag) => flag.start === opened?.start)
    if (opened) {
      if (stillOpen) {
        // The answer may change the options under the open menu, but not
        // the suggestion the user already picked: keep it by its identity,
        // or its old index clamped when it is gone.
        const chosen = menu.querySelector<HTMLElement>('[aria-selected="true"]')?.dataset.choice
        const chosenIndex = active
        open(stillOpen)
        const rows = [...menu.querySelectorAll<HTMLElement>('[role="option"]')]
        const kept = rows.findIndex((row) => row.dataset.choice === chosen)
        setActive(kept >= 0 ? kept : Math.min(chosenIndex, rows.length - 1))
      } else {
        close()
      }
    }
  }

  /** The AI affordance: one per field, only when a model is configured. */
  function aiButton(): HTMLButtonElement {
    const button = document.createElement('button')
    button.type = 'button'
    button.className = 'spell-ai'
    ai = button
    updateAi()
    const sparkle = document.createElementNS('http://www.w3.org/2000/svg', 'svg')
    sparkle.setAttribute('viewBox', '0 0 24 24')
    sparkle.setAttribute('width', '14')
    sparkle.setAttribute('height', '14')
    sparkle.setAttribute('aria-hidden', 'true')
    sparkle.setAttribute('focusable', 'false')
    sparkle.style.verticalAlign = '-0.15em'
    const path = document.createElementNS('http://www.w3.org/2000/svg', 'path')
    path.setAttribute('d', mdiCreation)
    path.setAttribute('fill', 'currentColor')
    sparkle.append(path)
    button.append(sparkle)
    // Like the menu options: keep focus in the field, so an open menu is
    // still there (and its selection kept) when the answer arrives.
    button.addEventListener('mousedown', (event) => event.preventDefault())
    button.addEventListener('click', () => void runModel())
    return button
  }

  void spellModelAvailable().then((enabled) => {
    if (!enabled || destroyed) return
    field.insertBefore(aiButton(), menu)
  })

  render()
  // A Known word added or cleared anywhere (Ignore, settings) re-checks this
  // field at once, instead of waiting for its next keystroke.
  const stopKnownWords = onKnownWordsChange(() => {
    if (destroyed) return
    // The open menu's options were filtered when it opened: a change can
    // make the opened word or one of its suggestions Known, so close it
    // rather than let a stale option be chosen.
    close()
    render()
  })
  /** Rewords what is drawn here: not by effect, which would rebuild the field. */
  function relabel(): void {
    name = fieldName(input)
    menu.setAttribute('aria-label', t().spelling.suggestions)
    updateAi()
    if (opened) renderMenu()
  }
  untrack(relabel)
  const stopLanguage = onLanguageChange(
    // Once the field's own label has changed too.
    () => void tick().then(() => destroyed || relabel()),
  )
  input.addEventListener('input', onInput)
  input.addEventListener('scroll', onScroll)
  input.addEventListener('click', onClick)
  input.addEventListener('keydown', onKeydown)
  input.addEventListener('blur', onBlur)
  window.addEventListener('resize', alignMirror)

  return () => {
    destroyed = true
    stopKnownWords()
    stopLanguage()
    input.removeEventListener('input', onInput)
    input.removeEventListener('scroll', onScroll)
    input.removeEventListener('click', onClick)
    input.removeEventListener('keydown', onKeydown)
    input.removeEventListener('blur', onBlur)
    window.removeEventListener('resize', alignMirror)
    close()
    Reflect.deleteProperty(input, 'value')
    for (const name of ['aria-haspopup', 'aria-autocomplete', 'aria-expanded']) {
      input.removeAttribute(name)
    }
    field.replaceWith(input)
  }
}
