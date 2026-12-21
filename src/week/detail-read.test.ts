// Copyright 2026 hrzlgnm
// SPDX-License-Identifier: MIT

import { describe, expect, it } from 'vitest'
import type { OccurrenceDetail, OccurrenceId } from '../contract'
import { createDetailReader } from './detail-read'

const idOf = (uid: string): OccurrenceId => ({ calendarId: 1, uid, recurrenceId: null })

const detailOf = (uid: string, location = uid): OccurrenceDetail =>
  ({ occurrence: { id: idOf(uid) }, location }) as unknown as OccurrenceDetail

/** A core whose `get_occurrence` answers only when the test says so. */
function fakeCore() {
  const reads: {
    id: OccurrenceId
    zone: string
    answer: (detail: OccurrenceDetail) => Promise<void>
    refuse: (error: unknown) => Promise<void>
  }[] = []
  const getOccurrence = (id: OccurrenceId, zone: string) =>
    new Promise<OccurrenceDetail>((resolve, reject) => {
      // Answering settles the read and lets its continuation run.
      const settle = async () => {
        await Promise.resolve()
        await Promise.resolve()
      }
      reads.push({
        id,
        zone,
        answer: (detail) => (resolve(detail), settle()),
        refuse: (error) => (reject(error), settle()),
      })
    })
  return { reads, getOccurrence }
}

describe('createDetailReader', () => {
  it('fills the open Occurrence with its detail, read in the given zone', async () => {
    const core = fakeCore()
    const reader = createDetailReader(core)
    reader.open(idOf('a'), 'Europe/Berlin')
    expect(reader.snapshot()).toMatchObject({ id: idOf('a'), detail: null, failure: null })
    expect(core.reads.map(({ id, zone }) => [id.uid, zone])).toEqual([['a', 'Europe/Berlin']])
    await core.reads[0].answer(detailOf('a'))
    expect(reader.snapshot()).toMatchObject({ detail: detailOf('a'), zone: 'Europe/Berlin' })
  })

  it('drops an older answer that lands after a newer one', async () => {
    const core = fakeCore()
    const reader = createDetailReader(core)
    reader.open(idOf('a'), 'UTC')
    reader.refresh('UTC')
    await core.reads[1].answer(detailOf('a', 'new'))
    await core.reads[0].answer(detailOf('a', 'old'))
    expect(reader.snapshot().detail?.location).toBe('new')
  })

  it('drops the answer for an Occurrence a newer open replaced', async () => {
    const core = fakeCore()
    const reader = createDetailReader(core)
    reader.open(idOf('a'), 'UTC')
    reader.open(idOf('b'), 'UTC')
    await core.reads[0].answer(detailOf('a'))
    expect(reader.snapshot()).toMatchObject({ id: idOf('b'), detail: null })
    await core.reads[1].answer(detailOf('b'))
    expect(reader.snapshot().detail).toEqual(detailOf('b'))
  })

  it('keeps an older success when a newer read fails', async () => {
    const core = fakeCore()
    const reader = createDetailReader(core)
    reader.open(idOf('a'), 'UTC')
    reader.refresh('UTC')
    await core.reads[0].answer(detailOf('a'))
    await core.reads[1].refuse(new Error('offline'))
    // The newest read failed: it says so, but the detail shown stays.
    expect(reader.snapshot()).toMatchObject({
      detail: detailOf('a'),
      failure: { during: 'refresh' },
    })
  })

  it('lets an older read still fill the detail after a newer read failed', async () => {
    const core = fakeCore()
    const reader = createDetailReader(core)
    reader.open(idOf('a'), 'UTC')
    reader.refresh('UTC')
    await core.reads[1].refuse(new Error('offline'))
    expect(reader.snapshot().failure).toMatchObject({ during: 'refresh' })
    await core.reads[0].answer(detailOf('a'))
    expect(reader.snapshot()).toMatchObject({ detail: detailOf('a'), failure: null })
  })

  it('reports only the newest read failing', async () => {
    const core = fakeCore()
    const reader = createDetailReader(core)
    reader.open(idOf('a'), 'UTC')
    reader.refresh('UTC')
    await core.reads[0].refuse(new Error('older'))
    expect(reader.snapshot().failure).toBeNull()
    await core.reads[1].refuse(new Error('newer'))
    expect(reader.snapshot().failure).toEqual({ error: new Error('newer'), during: 'refresh' })
  })

  it('reports the read an open started failing as the open’s', async () => {
    const core = fakeCore()
    const reader = createDetailReader(core)
    reader.open(idOf('a'), 'UTC')
    await core.reads[0].refuse(new Error('gone'))
    expect(reader.snapshot().failure).toEqual({ error: new Error('gone'), during: 'open' })
  })

  it('drops every pending read on close', async () => {
    const core = fakeCore()
    const reader = createDetailReader(core)
    const changes: unknown[] = []
    reader.onChange((snapshot) => changes.push(snapshot))
    reader.open(idOf('a'), 'UTC')
    reader.refresh('UTC')
    reader.close()
    const closed = reader.snapshot()
    expect(closed).toMatchObject({ id: null, detail: null, failure: null })
    await core.reads[0].answer(detailOf('a'))
    await core.reads[1].refuse(new Error('offline'))
    expect(reader.snapshot()).toBe(closed)
    // Open and close changed it; the dropped answers did not.
    expect(changes).toHaveLength(2)
  })

  it('takes a new session on every open and close, so a waiting caller can tell', () => {
    const reader = createDetailReader(fakeCore())
    const sessions = [reader.snapshot().session]
    reader.open(idOf('a'), 'UTC')
    sessions.push(reader.snapshot().session)
    reader.refresh('UTC')
    // A refresh stays in the session.
    expect(reader.snapshot().session).toBe(sessions[1])
    reader.close()
    sessions.push(reader.snapshot().session)
    reader.open(idOf('a'), 'UTC')
    sessions.push(reader.snapshot().session)
    expect(new Set(sessions).size).toBe(4)
  })

  it('reads nothing on a refresh with nothing open', async () => {
    const core = fakeCore()
    const reader = createDetailReader(core)
    await reader.refresh('UTC')
    expect(core.reads).toHaveLength(0)
  })

  it('refreshes in a new zone without relabelling the detail read in the old one', async () => {
    const core = fakeCore()
    const reader = createDetailReader(core)
    reader.open(idOf('a'), 'Europe/Berlin')
    await core.reads[0].answer(detailOf('a', 'berlin'))
    reader.refresh('America/New_York')
    expect(core.reads[1].zone).toBe('America/New_York')
    // Until the new read lands, the detail shown is still the Berlin one.
    expect(reader.snapshot()).toMatchObject({
      zone: 'Europe/Berlin',
      detail: { location: 'berlin' },
    })
    await core.reads[1].answer(detailOf('a', 'new york'))
    expect(reader.snapshot()).toMatchObject({
      zone: 'America/New_York',
      detail: { location: 'new york' },
    })
  })

  it('stops calling a listener once unsubscribed', () => {
    const reader = createDetailReader(fakeCore())
    let calls = 0
    const stop = reader.onChange(() => calls++)
    reader.open(idOf('a'), 'UTC')
    stop()
    reader.close()
    expect(calls).toBe(1)
  })

  it('keeps a reservation until a newer reservation or open, not a close', () => {
    const reader = createDetailReader(fakeCore())
    const first = reader.reserve()
    reader.close()
    expect(first()).toBe(true)
    const second = reader.reserve()
    expect(first()).toBe(false)
    expect(second()).toBe(true)
    reader.open(idOf('a'), 'UTC')
    expect(second()).toBe(false)
  })

  it('lets a listener’s error out instead of reporting a failed read', async () => {
    const core = fakeCore()
    const reader = createDetailReader(core)
    const opened = reader.open(idOf('a'), 'UTC')
    reader.onChange((snapshot) => {
      if (snapshot.detail) throw new Error('listener')
    })
    const refused = expect(opened).rejects.toThrow('listener')
    await core.reads[0].answer(detailOf('a'))
    await refused
    expect(reader.snapshot()).toMatchObject({ detail: detailOf('a'), failure: null })
  })
})
