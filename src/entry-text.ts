/** How tags, dates and sizes are written in one line of text. */

import { isPasskeyField, OTP, PASSKEY_SITE, PASSKEY_USERNAME, PASSWORD, URL_FIELD, USERNAME, type Difference, type Field } from './api'

export const formatTags = (tags: string[]) => tags.join(', ')

/** Line breaks an <input> cannot hold. */
export const singleLine = (text: string) => text.replace(/[\r\n]/g, '')

/** A one-line value without the spaces around it (a URL, a TOTP secret, a field's name). */
export const trimmedLine = (text: string) => singleLine(text).trim()

/** Line ends a <textarea> hands back. */
export const textareaLines = (text: string) => text.replace(/\r\n?/g, '\n')

/**
 * What to save for a value the editor showed as `original` and now holds as
 * `edited`: the original when the only difference is what showing it did
 * (dropped line breaks, trimmed spaces, tidied tags), so an untouched entry
 * saves unchanged. The backend's three-way merge relies on this: a value that
 * only looked edited would overwrite another device's change to it.
 */
export function keep<T>(original: T, edited: T, shown: (value: T) => T): T {
  return JSON.stringify(shown(original)) === JSON.stringify(edited) ? original : edited
}

/** KeePass separates tags with commas or semicolons. */
export const parseTags = (text: string) => [
  ...new Set(
    text
      .split(/[,;]/)
      .map((tag) => tag.trim())
      .filter(Boolean),
  ),
]

/** An expiry time as a date input shows it: the day on this PC, `2030-01-02`. */
export function dateOf(iso: string): string {
  const at = new Date(iso)
  const pad = (n: number) => String(n).padStart(2, '0')
  return `${at.getFullYear()}-${pad(at.getMonth() + 1)}-${pad(at.getDate())}`
}

/** A date input's day as an expiry time: its start on this PC. */
export function startOfDay(date: string): string {
  const [year, month, day] = date.split('-').map(Number)
  return new Date(year, month - 1, day).toISOString()
}

/** The day an expiry time falls on, as people read it. */
export const formatDate = (iso: string) => new Date(iso).toLocaleDateString(undefined, { dateStyle: 'medium' })

/** A moment as people read it, on this PC: `12 Sep 2026, 14:05`. */
export const formatDateTime = (iso: string) => new Date(iso).toLocaleString(undefined, { dateStyle: 'medium', timeStyle: 'short' })

/** A file size as people read it: `820 B`, `14 KB`, `2.4 MB`. */
export function formatSize(bytes: number): string {
  if (bytes < 1024) return `${bytes} B`
  const [value, unit] = bytes < 1024 * 1024 ? [bytes / 1024, 'KB'] : [bytes / 1024 / 1024, 'MB']
  return `${value < 10 ? value.toFixed(1).replace(/\.0$/, '') : Math.round(value)} ${unit}`
}

/** An entry's title, or what stands for it when it has none. */
/** How much of a file name to select for renaming: the name without its
 *  extension, as Explorer does. */
export function beforeExtension(name: string): number {
  const dot = name.lastIndexOf('.')
  return dot > 0 ? dot : name.length
}

/** Fields by the names people know them by: a standard field listed among
 *  the others (a protected one, or a version's difference) gets its label. */
const LABELS: Record<string, string> = { Title: 'Title', [USERNAME]: 'User name', [PASSWORD]: 'Password', [URL_FIELD]: 'URL', Notes: 'Notes', [OTP]: 'TOTP' }
export const labelOf = (field: string) => LABELS[field] ?? field

/** What the entry's passkey is shown by, and the field that says it (to copy):
 *  its user name, else its site, else that there is one. Its other attributes
 *  are never shown. Null without a passkey. */
export function passkeyShown(fields: Pick<Field, 'name' | 'value' | 'protected'>[]): { text: string; field: string | null } | null {
  if (!fields.some((f) => isPasskeyField(f.name))) return null
  for (const name of [PASSKEY_USERNAME, PASSKEY_SITE]) {
    const text = fields.find((f) => f.name === name && !f.protected)?.value
    if (text) return { text, field: name }
  }
  return { text: 'Kept in this entry', field: null }
}

/** Changed fields in one line, a passkey's attributes named once: `Password, Passkey`. */
export const formatChanged = (names: string[]) => [...new Set(names.map((n) => (isPasskeyField(n) ? 'Passkey' : n)))].join(', ')

/** A version's differences, a passkey's attributes as one: it differs (which
 *  of them does is not said), or the entry, whose fields are `now`, has no
 *  passkey any more. */
export function passkeyAsOne(differs: Difference[], now: Pick<Field, 'name'>[]): Difference[] {
  const others = differs.filter((d) => !isPasskeyField(d.name))
  if (others.length === differs.length) return differs
  return [...others, { name: 'Passkey', current: null, protected: now.some((f) => isPasskeyField(f.name)) }]
}

export const titleOf = (entry: { title: string }) => entry.title || '(no title)'

/** `"Mail"` (in `quote`), or `3 entries`. */
export const describeEntries = (entries: { title: string }[], quote = (title: string) => `"${title}"`) =>
  entries.length === 1 ? quote(titleOf(entries[0])) : `${entries.length} entries`

/** A TOTP code split in two halves for reading: `123 456`. */
export const splitCode = (code: string) => `${code.slice(0, code.length / 2)} ${code.slice(code.length / 2)}`
