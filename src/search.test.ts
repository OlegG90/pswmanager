import { describe, expect, it } from 'vitest'
import type { Entry } from './api'
import { ALL, expiry, search, searchElsewhere, tagCounts, UNTAGGED, type Filter } from './search'

const entry = (title: string, more: Partial<Entry> = {}): Entry => ({
  id: title,
  title,
  username: '',
  url: '',
  host: null,
  link: false,
  group: [],
  tags: [],
  notes: '',
  customIcon: null,
  icon: null,
  hasPassword: true,
  kind: 'entry',
  otp: false,
  passkey: false,
  expires: null,
  modified: null,
  ...more,
})

const NOW = Date.parse('2030-01-01T00:00:00Z')

const entries = [
  entry('Mail', { username: 'me@example.com', tags: ['Favorite', 'work'], otp: true }),
  entry('Bank', { url: 'bank.example.org', notes: 'card PIN is elsewhere', tags: ['work'], expires: '2029-12-31T00:00:00Z' }),
  entry('Router', { passkey: true, expires: '2030-01-10T00:00:00Z' }),
  entry('Shop', { expires: '2030-03-01T00:00:00Z', tags: ['home'] }),
  entry('Card', { kind: 'template', tags: ['work'] }),
  entry('Old', { kind: 'trash', tags: ['Favorite', 'gone'], otp: true }),
]
const titles = (list: Entry[]) => list.map((e) => e.title)
const group = (g: Extract<Filter, { kind: 'group' }>['group']): Filter => ({ kind: 'group', group: g })

describe('search', () => {
  it('matches every word anywhere except secrets, ignoring case', () => {
    expect(titles(search(entries, '', undefined, NOW))).toEqual(['Mail', 'Bank', 'Router', 'Shop'])
    expect(titles(search(entries, 'EXAMPLE'))).toEqual(['Mail', 'Bank'])
    expect(titles(search(entries, 'bank pin'))).toEqual(['Bank'])
    expect(titles(search(entries, 'favorite'))).toEqual(['Mail'])
    expect(titles(search(entries, 'nothing'))).toEqual([])
  })

  it('searches a changed entry, a new object, by what it says now', () => {
    const before = entry('Mail', { notes: 'old note' })
    expect(titles(search([before], 'old'))).toEqual(['Mail'])
    const after = { ...before, notes: 'new note' }
    expect(titles(search([after], 'old'))).toEqual([])
    expect(titles(search([after], 'new'))).toEqual(['Mail'])
  })

  it('shows each group, templates and the trash only in their own', () => {
    const shown = (g: Parameters<typeof group>[0]) => titles(search(entries, '', group(g), NOW))
    expect(shown('favorites')).toEqual(['Mail'])
    expect(shown('expired')).toEqual(['Bank', 'Router'])
    expect(shown('2fa')).toEqual(['Mail'])
    expect(shown('passkey')).toEqual(['Router'])
    expect(shown('templates')).toEqual(['Card'])
    expect(shown('trash')).toEqual(['Old'])
    expect(titles(search(entries, 'old', group('trash')))).toEqual(['Old'])
  })

  it('narrows to a tag among the entries in use', () => {
    expect(titles(search(entries, '', { kind: 'tag', tag: 'work' }))).toEqual(['Mail', 'Bank'])
    expect(titles(search(entries, 'bank', { kind: 'tag', tag: 'work' }))).toEqual(['Bank'])
  })

  it('finds the other matches in use outside the group or tag', () => {
    const elsewhere = (query: string, filter: Filter) => titles(searchElsewhere(entries, query, filter, NOW))
    expect(elsewhere('bank', group('favorites'))).toEqual(['Bank'])
    // Those the group shows itself are not told twice; templates and the trash never are.
    expect(elsewhere('example', group('favorites'))).toEqual(['Bank'])
    expect(elsewhere('o', { kind: 'tag', tag: 'home' })).toEqual(['Mail', 'Bank', 'Router'])
    expect(elsewhere('r', UNTAGGED)).toEqual(['Mail', 'Bank'])
    expect(elsewhere('bank', ALL)).toEqual([])
    expect(elsewhere('bank', group('templates'))).toEqual([])
    expect(elsewhere('bank', group('trash'))).toEqual([])
    expect(elsewhere('  ', group('favorites'))).toEqual([])
  })

  it('shows entries without user tags, excluding templates and trash', () => {
    const more = [
      entry('Starred only', { tags: ['Favorite'] }),
      entry('Named tag', { tags: ['Untagged'] }),
      entry('Untagged template', { kind: 'template' }),
      entry('Untagged trash', { kind: 'trash' }),
    ]
    const listed = [...entries, ...more]
    expect(titles(search(listed, '', UNTAGGED, NOW))).toEqual(['Router', 'Starred only'])
    expect(titles(search(listed, '', { kind: 'tag', tag: 'Untagged' }, NOW))).toEqual(['Named tag'])

  })

  it('counts the tags in use, without the star', () => {
    expect(tagCounts(entries)).toEqual([['home', 1], ['work', 2]])
  })

  it('tells expired from expiring within 14 days', () => {
    expect(entries.map((e) => expiry(e, NOW))).toEqual([null, 'expired', 'soon', null, null, null])
  })
})
