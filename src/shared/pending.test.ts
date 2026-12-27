// Copyright 2026 hrzlgnm
// SPDX-License-Identifier: MIT

import { expect, test } from 'vitest'
import { createPending } from './pending.svelte'

/** A step that waits until the test lets it finish or fail. */
function gate() {
  let release!: () => void
  let fail!: (reason: unknown) => void
  const done = new Promise<void>((resolve, reject) => {
    release = resolve
    fail = reject
  })
  return { step: () => done, release, fail }
}

test('busy stays set until every overlapping run settles', async () => {
  const pending = createPending()
  const first = gate()
  const second = gate()
  const a = pending.run(first.step)
  const b = pending.run(second.step)
  expect(pending.busy).toBe(true)
  second.release()
  await b
  expect(pending.busy).toBe(true)
  first.release()
  await a
  expect(pending.busy).toBe(false)
})

test('a failed run keeps its error until the next run starts, and clears the notice', async () => {
  const pending = createPending()
  await pending.run(async () => {
    pending.notice = () => 'Saved.'
  })
  expect(pending.notice).toBe('Saved.')
  await pending.run(async () => {
    throw { kind: 'internal', message: 'boom' }
  })
  expect(pending.error?.message).toBe('boom')
  expect(pending.notice).toBe('')
  const next = gate()
  const run = pending.run(next.step)
  expect(pending.error).toBeNull()
  next.release()
  await run
})

test('a keyed run marks its key and records its failure apart from the global error', async () => {
  const pending = createPending<number>()
  const one = gate()
  const run = pending.runFor(1, one.step)
  expect(pending.running(1)).toBe(true)
  expect(pending.running(2)).toBe(false)
  expect(pending.working).toBe(true)
  // A keyed run is not the global work a form locks for.
  expect(pending.busy).toBe(false)
  one.fail({ kind: 'internal', message: 'row boom' })
  await run
  expect(pending.running(1)).toBe(false)
  expect(pending.working).toBe(false)
  expect(pending.failure(1)?.message).toBe('row boom')
  expect(pending.failure(2)).toBeNull()
  expect(pending.error).toBeNull()

  // The next run for that key starts clean.
  const again = gate()
  const retry = pending.runFor(1, again.step)
  expect(pending.failure(1)).toBeNull()
  again.release()
  await retry
})

test('overlapping runs for one key keep it running until both settle', async () => {
  const pending = createPending<string>()
  const first = gate()
  const second = gate()
  const a = pending.runFor('work', first.step)
  const b = pending.runFor('work', second.step)
  first.release()
  await a
  expect(pending.running('work')).toBe(true)
  second.release()
  await b
  expect(pending.running('work')).toBe(false)
})

test('hooks hear a run start, and then its success or failure', async () => {
  const heard: string[] = []
  const pending = createPending<string>({
    onStart: () => heard.push('start'),
    onSuccess: () => heard.push('success'),
    onFailure: (error) => heard.push(`failure ${error.message}`),
  })
  await pending.run(async () => {})
  await pending.runFor('work', async () => {
    throw { kind: 'validation', message: 'nope' }
  })
  expect(heard).toEqual(['start', 'success', 'start', 'failure nope'])
})

test('a throwing start hook still settles the run', async () => {
  const pending = createPending<string>({
    onStart: () => {
      throw { kind: 'internal', message: 'hook' }
    },
  })
  await pending.run(async () => {})
  await pending.runFor('work', async () => {})
  expect(pending.working).toBe(false)
  expect(pending.error?.message).toBe('hook')
})

test('a throwing failure hook settles the run with its error', async () => {
  const pending = createPending<string>({
    onFailure: () => {
      throw { kind: 'internal', message: 'hook' }
    },
  })
  const fail = async () => {
    throw { kind: 'validation', message: 'nope' }
  }
  await pending.run(fail)
  await pending.runFor('work', fail)
  expect(pending.working).toBe(false)
  expect(pending.error?.message).toBe('hook')
  expect(pending.failure('work')?.message).toBe('hook')
})

test('working covers a global run too', async () => {
  const pending = createPending()
  const one = gate()
  const run = pending.run(one.step)
  expect(pending.working).toBe(true)
  one.release()
  await run
  expect(pending.working).toBe(false)
})

test('dismiss clears what the last global run said', async () => {
  const pending = createPending()
  await pending.run(async () => {
    throw { kind: 'validation', message: 'nope' }
  })
  pending.notice = () => 'done'
  pending.dismiss()
  expect(pending.error).toBeNull()
  expect(pending.notice).toBe('')
})

test('a single keyed run clears its key when it settles', async () => {
  const pending = createPending<string>()
  await pending.runFor('work', async () => {})
  expect(pending.running('work')).toBe(false)
  expect(pending.failure('work')).toBeNull()
})
