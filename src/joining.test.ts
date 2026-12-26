import { describe, expect, it } from 'vitest'
import type { Question, Step } from './api'
import { answers, copyName, dateText, settle, type Questions } from './joining'

const question = (oursIsOlder: boolean | null): Question => ({
  id: 1,
  service: 'WebDAV',
  ours: { name: 'Personal.kdbx', size: 10, entries: 2, changed: null },
  theirs: { name: 'Personal.kdbx', size: 20, entries: 1, changed: null },
  oursIsOlder,
})
const titles = (oursIsOlder: boolean | null) => answers(question(oursIsOlder), 'this PC', 'in the app').map((a) => [a.answer, a.title])

describe('the date of a file', () => {
  const file = (entries: number | null, changed: string | null) => dateText({ name: 'Personal.kdbx', size: 10, entries, changed })

  it('is that of its newest change, or of the file while it is not open', () => {
    expect(file(2, '2026-12-26T10:00:00+00:00')).toMatch(/^Changed .*2026/)
    expect(file(null, '2026-12-26T10:00:00+00:00')).toMatch(/^File dated .*2026/)
  })

  it('says when it is not known', () => {
    expect([file(2, null), file(null, null)]).toEqual(['Date not known', 'Date not known: it may be newer'])
  })
})

describe('what the answers to two databases say', () => {
  it('names the older one, and puts its replacing first', () => {
    expect(titles(false)).toEqual([
      ['merge', 'Merge both'],
      ['keepOurs', 'Replace the older one, in WebDAV'],
      ['useTheirs', 'Replace the newer one, on this PC'],
    ])
    expect(titles(true)).toEqual([
      ['merge', 'Merge both'],
      ['useTheirs', 'Replace the older one, on this PC'],
      ['keepOurs', 'Replace the newer one, in WebDAV'],
    ])
  })

  it('calls neither older when that cannot be told', () => {
    expect(titles(null).map(([, title]) => title)).toEqual(['Merge both', 'Replace the one in WebDAV', 'Replace the one on this PC'])
  })

  it('says what the copy kept is called', () => {
    expect(copyName(question(false))).toBe('Personal.replaced-<date>-<time>.kdbx')
  })
})

describe('settle', () => {
  const about = { title: 'WebDAV', syncName: 'Personal.kdbx' }
  const joined = (kept: string[] = [], leftover: string | null = null): Step => ({ step: 'joined', kept, leftover })
  /** Questions answered from what is given, noting which were asked. */
  function asking(given: Partial<Record<'key' | 'replace' | 'decide', unknown[]>>) {
    const asked: string[] = []
    const answer = (which: 'key' | 'replace' | 'decide') => async () => {
      asked.push(which)
      return given[which]!.shift() as never
    }
    const ask: Questions = {
      key: answer('key'),
      replace: answer('replace'),
      decide: answer('decide'),
      leftover: async (name) => `${name} left`,
      kept: (path) => `kept ${path}`,
    }
    return { ask, asked }
  }
  const step = (kind: 'key' | 'database'): Step => ({ step: kind, question: question(false) })

  it('asks what each step asks, and tells what was kept', async () => {
    const { ask, asked } = asking({ key: [step('database')], decide: [joined(['a.kdbx'], 'old.kdbx')] })
    expect(await settle(Promise.resolve(step('key')), about, ask)).toBe('old.kdbx left · kept a.kdbx')
    expect(asked).toEqual(['key', 'decide'])
  })

  it('goes back to the key when the person has it after all', async () => {
    const { ask, asked } = asking({ key: ['unknown', joined()], replace: ['key'] })
    expect(await settle(Promise.resolve(step('key')), about, ask)).toBe('Joined with WebDAV')
    expect(asked).toEqual(['key', 'replace', 'key'])
  })

  it('stops when put off or when the app may not ask, and says what went wrong', async () => {
    const { ask, asked } = asking({ decide: [null, new Error('Offline')] })
    expect(await settle(Promise.resolve(step('database')), about, ask)).toBeNull()
    expect(await settle(Promise.resolve(step('database')), about, ask, () => false)).toBeNull()
    expect(asked).toEqual(['decide'])
    await expect(settle(Promise.resolve(step('database')), about, ask)).rejects.toBe('Offline')
  })
})
