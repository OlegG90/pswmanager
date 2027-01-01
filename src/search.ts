import type { Entry } from './api'

/** The sidebar's fixed groups: an entry is in one because of what it is. */
export type Group = 'all' | 'favorites' | 'expired' | '2fa' | 'passkey' | 'templates' | 'trash'

export type Filter = { kind: 'group'; group: Group } | { kind: 'tag'; tag: string } | { kind: 'untagged' }

export const ALL: Filter = { kind: 'group', group: 'all' }
export const TRASH: Filter = { kind: 'group', group: 'trash' }
export const TEMPLATES: Filter = { kind: 'group', group: 'templates' }
export const UNTAGGED: Filter = { kind: 'untagged' }

export const GROUPS: { group: Group; label: string }[] = [
  { group: 'all', label: 'All' },
  { group: 'favorites', label: 'Favorites' },
  { group: 'expired', label: 'Expired' },
  { group: '2fa', label: '2FA' },
  { group: 'passkey', label: 'Passkey' },
  { group: 'templates', label: 'Templates' },
  { group: 'trash', label: 'Trash' },
]

/** The star is this tag, as `sic2kdbx` writes SafeInCloud's; it is not listed among the tags. */
export const FAVORITE = 'Favorite'

/** Entries expiring within this many days are listed under Expired too, as soon. */
const SOON_DAYS = 14

/** Whether the entry has expired, expires soon, or neither. */
export function expiry(entry: Entry, now: number): 'expired' | 'soon' | null {
  if (!entry.expires) return null
  const at = Date.parse(entry.expires)
  if (at <= now) return 'expired'
  return at <= now + SOON_DAYS * 24 * 3600 * 1000 ? 'soon' : null
}

function inFilter(entry: Entry, filter: Filter, now: number): boolean {
  if (filter.kind === 'tag') return entry.kind === 'entry' && entry.tags.includes(filter.tag)
  if (filter.kind === 'untagged') return entry.kind === 'entry' && entry.tags.every((tag) => tag === FAVORITE)
  switch (filter.group) {
    case 'templates':
      return entry.kind === 'template'
    case 'trash':
      return entry.kind === 'trash'
  }
  if (entry.kind !== 'entry') return false
  switch (filter.group) {
    case 'all':
      return true
    case 'favorites':
      return entry.tags.includes(FAVORITE)
    case 'expired':
      return expiry(entry, now) !== null
    case '2fa':
      return entry.otp
    case 'passkey':
      return entry.passkey
  }
}

/** What a search looks in, lowercase, by entry: made once for each entry a
 *  listing brings (a search runs on every key typed) and gone with it. Entries
 *  are not changed in place: a changed one comes as a new object. */
const haystacks = new WeakMap<Entry, string>()

function haystack(e: Entry): string {
  let text = haystacks.get(e)
  if (text === undefined) {
    text = [e.title, e.username, e.url, ...e.tags, e.notes].join('\n').toLocaleLowerCase()
    haystacks.set(e, text)
  }
  return text
}

/** Entries matching every word of the query (title, user name, URL, tags and
 *  notes; never passwords), within the group or tag. */
export function search(entries: Entry[], query: string, filter: Filter = ALL, now = Date.now()): Entry[] {
  const words = query.toLocaleLowerCase().split(/\s+/).filter(Boolean)
  return entries.filter((e) => {
    if (!inFilter(e, filter, now)) return false
    if (words.length === 0) return true
    const text = haystack(e)
    return words.every((w) => text.includes(w))
  })
}

/** The entries in use that `filter` leaves out. None for the templates and
 *  the trash, which are no part of All. */
export function outside(entries: Entry[], filter: Filter, now = Date.now()): Entry[] {
  if (sameFilter(filter, TEMPLATES) || sameFilter(filter, TRASH)) return []
  return entries.filter((e) => inFilter(e, ALL, now) && !inFilter(e, filter, now))
}

/** What else matches `query` while a search stays within `filter`, so that an
 *  entry outside the group or tag is not taken for missing. None without a query. */
export function searchElsewhere(entries: Entry[], query: string, filter: Filter, now = Date.now()): Entry[] {
  return query.trim() ? search(outside(entries, filter, now), query, ALL, now) : []
}

/** Every tag of the entries in use with how many have it, sorted; not the star. */
export function tagCounts(entries: Entry[]): [string, number][] {
  const counts = new Map<string, number>()
  for (const e of entries) {
    if (e.kind !== 'entry') continue
    for (const tag of e.tags) if (tag !== FAVORITE) counts.set(tag, (counts.get(tag) ?? 0) + 1)
  }
  return [...counts].sort(([a], [b]) => a.localeCompare(b))
}

export function sameFilter(a: Filter, b: Filter): boolean {
  if (a.kind === 'group') return b.kind === 'group' && a.group === b.group
  if (a.kind === 'tag') return b.kind === 'tag' && a.tag === b.tag
  return b.kind === 'untagged'
}

/** An entry in use: starred, tagged, given files. Templates are edited and
 *  deleted too (see [isTemplate]); the trash's are only restored or deleted. */
export function editable<T extends Entry>(entry: T | null | undefined): entry is T & { kind: 'entry' } {
  return entry?.kind === 'entry'
}

export function isTemplate<T extends Entry>(entry: T | null | undefined): entry is T & { kind: 'template' } {
  return entry?.kind === 'template'
}

export function inTrash<T extends Entry>(entry: T | null | undefined): entry is T & { kind: 'trash' } {
  return entry?.kind === 'trash'
}

/** The tags of `entries`, without the star, in order. */
export function tagsOf(entries: Entry[]): string[] {
  return [...new Set(entries.flatMap((e) => e.tags.filter((t) => t !== FAVORITE)))].sort((a, b) => a.localeCompare(b))
}
