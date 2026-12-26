import { describe, expect, it } from 'vitest'
import type { Question } from './api'
import { answers } from './services'

const question = (oursIsOlder: boolean | null): Question => ({
  id: 1,
  service: 'WebDAV',
  ours: { name: 'Personal.kdbx', size: 10, entries: 2, changed: null },
  theirs: { name: 'Personal.kdbx', size: 20, entries: 1, changed: null },
  oursIsOlder,
})
const titles = (oursIsOlder: boolean | null) => answers(question(oursIsOlder)).map((a) => [a.answer, a.title])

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
    expect(answers(question(false))[1].hint).toContain('Personal.replaced-<date>-<time>.kdbx')
  })
})
