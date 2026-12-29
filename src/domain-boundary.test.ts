// Copyright 2026 hrzlgnm
// SPDX-License-Identifier: MIT

// Calendar and Time tracking never import each other (ADR 0024). The week
// view, the app shell and the test fakes compose them and are exempt; what both use must
// itself know neither.

import { parse } from 'svelte/compiler'
import { expect, test } from 'vitest'

const sources = import.meta.glob<string>('./**/*.{ts,svelte}', {
  query: '?raw',
  import: 'default',
  eager: true,
})

type Domain = 'Calendar' | 'Time tracking' | 'shared' | 'composition'

const domainOf = (path: string): Domain => {
  if (/^(calendar|accounts|preferences)\//.test(path)) return 'Calendar'
  if (path.startsWith('time-tracking/')) return 'Time tracking'
  if (
    /^(week|testing)\//.test(path) ||
    /^(main\.ts|App\.svelte|Accounts\.svelte|Settings\.svelte)$/.test(path)
  )
    return 'composition'
  return 'shared'
}

/** Core types that belong to one domain, though `contract.ts` serves both. */
const owned: [Domain, RegExp][] = [
  [
    'Calendar',
    /^(Occurrence|Calendar|Event|Attendee|Series|Reminder|Partstat|Scope|Person|LearnedContact|Invitation|NewEvent|MutationResult|Category|Import|Ics|OpenedIcs|OpenOccurrence|OpenReminders|Recurrence|Reply|Conflict|Pending|Subscription|PlannedReminder|StartupReminders|Delivery|Account|Added|Form$|Preview$|ChangedPart|PlaceChange|Repeat|InvalidDates|TimeChange|TimeEdit|EffectiveWeekdays|FreeBusy|Busy)/,
  ],
  [
    'Time tracking',
    /^(TimeEntry|TimeEntries|Clockodo|TimeTrack|TimeCustomer|Absence|NonbusinessDay|TargetHours|Book|Tracking|Customer|Pick|Choice|Covered|Suggestion|EntryEdit)/,
  ],
]

/** Core types both domains may use. */
const sharedTypes =
  /^(ActionKind|ApiError|ErrorField|ErrorKind|LanguageChangedEvent|LanguagePreference|LanguageState|Moment|Obstacle|Refusal|SpellingSuggestion|SyncActivity|SyncOutcome|SyncOutcomeEvent|SyncStatus|SyncStatusChangedEvent|TimeSpan|UndoAction|UndoOutcome|UndoResult|UndoState|UndoStateChangedEvent|ZonedTime)$/

type Node = { type: string; [key: string]: unknown }

/** Every syntax node below `value`, itself included. */
function* nodes(value: unknown): Generator<Node> {
  if (!value || typeof value !== 'object') return
  if ('type' in value && typeof value.type === 'string') yield value as Node
  for (const child of Object.values(value)) yield* nodes(child)
}

/** The module a node names: a string, or a template without expressions. */
function specifier(node: any): string {
  if (typeof node?.value === 'string') return node.value
  if (node?.type === 'TemplateLiteral' && !node.expressions.length)
    return node.quasis[0].value.cooked
  throw new Error('An import of a computed path cannot be checked')
}

/** The first name of `A` or `A.B`, as in `import('./a').A.B`. */
const firstName = (node: any): string => (node.left ? firstName(node.left) : node.name)

/** What a source imports: each specifier with the names taken from it, `*`
 * for the whole module. Svelte's parser reads scripts and markup alike. */
function imports(file: string, source: string): { from: string; names: string[] }[] {
  const component = file.endsWith('.svelte') ? source : `<script lang="ts">\n${source}\n</script>`
  const found: { from: string; names: string[] }[] = []
  for (const node of nodes(parse(component, { modern: true })) as Iterable<any>) {
    if (
      node.type === 'ImportDeclaration' ||
      (node.type === 'ExportNamedDeclaration' && node.source)
    )
      found.push({
        from: specifier(node.source),
        names: node.specifiers.map((one: any) => {
          if (one.type === 'ImportNamespaceSpecifier') return '*'
          if (one.type === 'ImportDefaultSpecifier') return 'default'
          const name = one.type === 'ImportSpecifier' ? one.imported : one.local
          return name.name ?? name.value
        }),
      })
    else if (node.type === 'ExportAllDeclaration' || node.type === 'ImportExpression')
      found.push({ from: specifier(node.source), names: ['*'] })
    else if (node.type === 'TSImportType')
      found.push({
        from: specifier(node.argument.literal ?? node.argument),
        names: [node.qualifier ? firstName(node.qualifier) : '*'],
      })
  }
  return found
}

/** `from`, imported by `file`, as a path below `src/`. */
const resolved = (file: string, from: string) => new URL(from, `file:///${file}`).pathname.slice(1)

const isolated = Object.entries(sources)
  .map(([path, source]) => ({ file: path.slice(2), source }))
  .filter(
    ({ file }) =>
      !/(\.test|\/testing|^test-setup)\.ts$/.test(file) && domainOf(file) !== 'composition',
  )

test('neither domain imports the other, nor the view that composes them', () => {
  const crossings: string[] = []
  for (const { file, source } of isolated) {
    const domain = domainOf(file)
    for (const { from, names } of imports(file, source)) {
      if (!from.startsWith('.')) continue
      const target = domainOf(resolved(file, from))
      if (target !== domain && target !== 'shared') crossings.push(`${file} imports ${from}`)
      // `contract.ts` re-exports all of `bindings.ts`, so both serve both.
      if (file === 'contract.ts' || !/^(contract|bindings)\b/.test(resolved(file, from))) continue
      for (const [owner, types] of owned) {
        // A namespace import takes both domains' types at once.
        const crossing = names.filter(
          (name) => owner !== domain && (name === '*' || types.test(name)),
        )
        if (crossing.length) crossings.push(`${file} imports ${crossing.join(', ')}`)
      }
    }
  }
  expect(crossings).toEqual([])
})

test('the check sees both domains and every form of import', () => {
  const domains = new Set(isolated.map(({ file }) => domainOf(file)))
  expect(domains).toEqual(new Set(['Calendar', 'Time tracking', 'shared']))
  const script = `
    export const n = 1
    import A, { type B, c as d } from './a'
    import /* x */ type { E } from "x"
    import * as all from './all'
    import './b'
    export { f as g } from './f'
    export * from './h'
    // import { no } from './comment'
    const text = "import { no } from './text'"
    await import(/* x */ './c')
    import(\`./d\`)
    type I = import('./i').I.J`
  const expected = [
    { from: './a', names: ['default', 'B', 'c'] },
    { from: 'x', names: ['E'] },
    { from: './all', names: ['*'] },
    { from: './b', names: [] },
    { from: './f', names: ['f'] },
    { from: './h', names: ['*'] },
    { from: './c', names: ['*'] },
    { from: './d', names: ['*'] },
    { from: './i', names: ['I'] },
  ]
  expect(imports('a.ts', script)).toEqual(expected)
  const markup = `<script lang="ts">${script}</script>{#await import('./m') then m}{m}{/await}`
  const read = imports('A.svelte', markup)
  expect(read).toHaveLength(expected.length + 1)
  expect(read).toEqual(expect.arrayContaining([...expected, { from: './m', names: ['*'] }]))
})

test('every core type has one owner, or is shared', () => {
  const types = [...sources['./bindings.ts'].matchAll(/^export type (\w+)/gm)].map(
    ([, name]) => name,
  )
  expect(types.length).toBeGreaterThan(0)
  const owners = (name: string) =>
    owned.filter(([, names]) => names.test(name)).length + (sharedTypes.test(name) ? 1 : 0)
  // A new type listed here belongs in `owned` or `sharedTypes` above.
  expect(types.filter((name) => owners(name) !== 1)).toEqual([])
})
