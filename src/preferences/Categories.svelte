<script lang="ts">
  import { locale, t } from '../i18n/i18n.svelte'
  // Categories: a colour per Category, saved at once. A Category's run is
  // keyed by its lowercase name, and its failure shows in its row.
  import { commands, CALENDAR_COLORS, type CategoryColorView } from '../contract'
  import { isPreset } from '../shared/colors'
  import { createPending } from '../shared/pending.svelte'

  const m = $derived(t().preferences.categories)

  /** `known` are the Categories on stored Events, `colors` the configured
   * ones, which a pick updates at once. `working` is set while a save runs. */
  let {
    known,
    colors = $bindable(),
    refresh,
    working = $bindable(false),
  }: {
    known: string[]
    colors: CategoryColorView[]
    refresh: () => Promise<void>
    working?: boolean
  } = $props()

  const pending = createPending<string>()
  $effect(() => {
    working = pending.working
  })

  // The union of the ones on stored Events and the ones with a colour, so
  // a coloured Category survives its last Event. Case aside, they are one
  // Category; the first spelling shown wins.
  const names = $derived.by(() => {
    const names: string[] = []
    for (const name of [...known, ...colors.map((one) => one.name)]) {
      if (!names.some((seen) => seen.toLowerCase() === name.toLowerCase())) names.push(name)
    }
    return names.sort((a, b) => a.localeCompare(b, locale(), { sensitivity: 'base' }))
  })
  const colorOf = $derived(new Map(colors.map((one) => [one.name.toLowerCase(), one.color])))
  // A Category without a colour still needs a value for the native picker.
  const NEUTRAL_COLOR = '#808080'

  function pick(category: string, color: string | null, input?: HTMLInputElement) {
    const key = category.toLowerCase()
    const stored = colorOf.get(key) ?? null
    // A native picker keeps the value it was given: put the stored one back.
    const reset = () => {
      if (input) input.value = stored ?? NEUTRAL_COLOR
    }
    if (pending.running(key) || stored === color) {
      reset()
      return
    }
    // Optimistic: the pick shows at once, and a failed save puts the
    // stored colour back (the refresh below has the last word either way).
    const show = (value: string | null) => {
      if (value === null) {
        colors = colors.filter((one) => one.name.toLowerCase() !== key)
        return
      }
      colors = colors.some((one) => one.name.toLowerCase() === key)
        ? colors.map((one) => (one.name.toLowerCase() === key ? { ...one, color: value } : one))
        : [...colors, { name: category, color: value }]
    }
    show(color)
    return pending.runFor(key, async () => {
      try {
        await commands.setCategoryColor(category, color)
      } catch (err) {
        show(stored)
        reset()
        throw err
      } finally {
        await refresh()
      }
    })
  }
</script>

<section class="categories" aria-labelledby="categories-title">
  <h2 id="categories-title">{m.title}</h2>
  {#if names.length}
    <ul>
      {#each names as category (category.toLowerCase())}
        {const key = $derived(category.toLowerCase())}
        {const failure = $derived(pending.failure(key))}
        <li class="category">
          <span class="cname">{category}</span>
          <div class="swatches" role="group" aria-label={t().common.colorOf(category)}>
            {#each CALENDAR_COLORS as swatch (swatch.hex)}
              <button
                type="button"
                style="--swatch:{swatch.hex}"
                aria-label={t().common.useColor(t().common.colors[swatch.name], category)}
                title={t().common.colors[swatch.name]}
                aria-pressed={colorOf.get(key) === swatch.hex}
                aria-disabled={pending.running(key)}
                onclick={() => pick(category, swatch.hex)}
              ></button>
            {/each}
            <input
              type="color"
              class={['custom', { active: colorOf.has(key) && !isPreset(colorOf.get(key)) }]}
              aria-label={t().common.customColorFor(category)}
              title={t().common.customColor}
              value={colorOf.get(key) ?? NEUTRAL_COLOR}
              aria-current={colorOf.has(key) && !isPreset(colorOf.get(key)) ? 'true' : undefined}
              aria-disabled={pending.running(key)}
              onchange={(event) => pick(category, event.currentTarget.value, event.currentTarget)}
            />
            <button
              type="button"
              class="none"
              aria-label={m.noColor(category)}
              aria-pressed={!colorOf.has(key)}
              aria-disabled={pending.running(key)}
              onclick={() => pick(category, null)}
            >
              {m.none}
            </button>
          </div>
          {#if failure}
            <p class="error" role="alert">{failure.message}</p>
          {/if}
        </li>
      {/each}
    </ul>
  {:else}
    <p class="meta">{m.empty}</p>
  {/if}
</section>
