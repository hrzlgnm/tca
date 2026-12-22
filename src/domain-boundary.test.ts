// Copyright 2026 hrzlgnm
// SPDX-License-Identifier: MIT

// Calendar and Time tracking never import each other (ADR 0024). The week
// view, the app shell and the test fakes compose them and are exempt; what both use must
// itself know neither.

import { expect, test } from 'vitest'

const sources = import.meta.glob<string>('./**/*.{ts,svelte}', {
  query: '?raw',
  import: 'default',
  eager: true,
})

type Domain = 'Calendar' | 'Time tracking' | 'shared' | 'composition'

const domainOf = (path: string): Domain => {
  if (/^(calendar|accounts)\//.test(path)) return 'Calendar'
  if (path.startsWith('time-tracking/')) return 'Time tracking'
  if (/^(week|testing)\//.test(path) || /^(main\.ts|App\.svelte|Accounts\.svelte)$/.test(path))
    return 'composition'
  return 'shared'
}

/** Core types that belong to one domain, though `contract.ts` serves both. */
const owned: [Domain, RegExp][] = [
  [
    'Calendar',
    /^(Occurrence|Calendar|Event|Attendee|Series|Reminder|Partstat|Scope|Person|Invitation|NewEvent|MutationResult|Category|Import|Ics|OpenedIcs|OpenOccurrence|OpenReminders|Recurrence|Reply|Conflict|Pending|Subscription|PlannedReminder|StartupReminders|Delivery|JoinMeeting|CopyMeeting)/,
  ],
  [
    'Time tracking',
    /^(TimeEntry|TimeEntries|Clockodo|TimeTrack|TimeCustomer|Absence|Book|Tracking|Customer|Pick|Choice|Suggestion|EntryEdit)/,
  ],
]

/** What a source imports: each specifier with the names taken from it. */
function imports(source: string): { from: string; names: string[] }[] {
  const found = [
    ...source.matchAll(/(?:import|export)\s+(?:type\s+)?([^'";]*?)\s*from\s*['"]([^'"]+)['"]/g),
    ...source.matchAll(/import\s*()['"]([^'"]+)['"]/g),
    // A dynamic import takes the whole module, as `import * as` does.
    ...[...source.matchAll(/import\s*\(\s*['"]([^'"]+)['"]/g)].map(([all, from]) => [
      all,
      '*',
      from,
    ]),
  ]
  return found.map(([, names, from]) => ({
    from,
    names: names
      .replace(/[{}]/g, '')
      .split(',')
      .map(
        (name) =>
          name
            .trim()
            .replace(/^type\s+/, '')
            .split(/\s+as\s+/)[0],
      ),
  }))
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
    for (const { from, names } of imports(source)) {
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
  expect(
    imports(
      `import A, { type B, c as d } from './a'\nimport type { E } from "x"\nimport './b'\nawait import('./c')`,
    ),
  ).toEqual([
    { from: './a', names: ['A', 'B', 'c'] },
    { from: 'x', names: ['E'] },
    { from: './b', names: [''] },
    { from: './c', names: ['*'] },
  ])
})
