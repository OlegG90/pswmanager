import { describe, expect, it } from 'vitest'
import { dateOf, formatChanged, formatSize, formatTags, keep, parseTags, passkeyAsOne, passkeyShown, singleLine, startOfDay, textareaLines } from './entry-text'

describe('entry text', () => {
  it('keeps originals the editor only reformatted', () => {
    expect(keep('a\r\nb', 'ab', singleLine)).toBe('a\r\nb')
    expect(keep('a\r\nb', 'ax', singleLine)).toBe('ax')
    expect(keep('a\r\nb', 'a\nb', textareaLines)).toBe('a\r\nb')
    expect(keep(['a ', 'b'], ['a', 'b'], (t) => parseTags(formatTags(t)))).toEqual(['a ', 'b'])
  })

  it('reads and writes tags', () => {
    expect(parseTags('a, b;c ,, a')).toEqual(['a', 'b', 'c'])
    expect(formatTags(['a', 'b'])).toBe('a, b')
  })

  it('reads and writes expiry days on this PC', () => {
    expect(dateOf(startOfDay('2030-01-02'))).toBe('2030-01-02')
    expect(new Date(startOfDay('2030-01-02')).getHours()).toBe(0)
    expect(dateOf(new Date(2030, 11, 31, 23, 59).toISOString())).toBe('2030-12-31')
  })

  it('shows a passkey by its user name, else its site, never a protected value', () => {
    const user = { name: 'KPEX_PASSKEY_USERNAME', value: 'alice', protected: false }
    const site = { name: 'KPEX_PASSKEY_RELYING_PARTY', value: 'shop.example', protected: false }
    const key = { name: 'KPEX_PASSKEY_PRIVATE_KEY_PEM', value: 'secret', protected: true }
    expect(passkeyShown([key, site, user])).toEqual({ text: 'alice', field: user.name })
    expect(passkeyShown([key, site, { ...user, value: '' }])).toEqual({ text: 'shop.example', field: site.name })
    expect(passkeyShown([key, site, { ...user, protected: true }])).toEqual({ text: 'shop.example', field: site.name })
    expect(passkeyShown([key])).toEqual({ text: 'Kept in this entry', field: null })
    expect(passkeyShown([{ name: 'PIN', value: '1234', protected: false }])).toBeNull()
  })

  it('names a changed passkey once', () => {
    expect(formatChanged(['Password', 'KPEX_PASSKEY_CREDENTIAL_ID', 'KPEX_PASSKEY_USERNAME', 'Tags'])).toBe('Password, Passkey, Tags')
  })

  it('makes a passkey one difference: changed, or none now', () => {
    const pin = { name: 'PIN', current: null, protected: true }
    const user = { name: 'KPEX_PASSKEY_USERNAME', current: null, protected: false }
    const key = { name: 'KPEX_PASSKEY_PRIVATE_KEY_PEM', current: null, protected: true }
    expect(passkeyAsOne([pin], [key])).toEqual([pin])
    expect(passkeyAsOne([user, pin, key], [user, key])).toEqual([pin, { name: 'Passkey', current: null, protected: true }])
    // Only its user name was removed: the entry still has the passkey.
    expect(passkeyAsOne([user], [key])).toEqual([{ name: 'Passkey', current: null, protected: true }])
    expect(passkeyAsOne([user, key], [pin])).toEqual([{ name: 'Passkey', current: null, protected: false }])
  })

  it('writes file sizes', () => {
    expect(formatSize(0)).toBe('0 B')
    expect(formatSize(1023)).toBe('1023 B')
    expect(formatSize(1024)).toBe('1 KB')
    expect(formatSize(2560)).toBe('2.5 KB')
    expect(formatSize(14_500)).toBe('14 KB')
    expect(formatSize(2.4 * 1024 * 1024)).toBe('2.4 MB')
    expect(formatSize(20 * 1024 * 1024)).toBe('20 MB')
  })
})
