import { describe, expect, it } from 'vitest'
import type { Settings, SyncOverview } from './api'
import { SECTIONS, sectionState, type Section, type Standing } from './settings-sections'

const settings: Settings = {
  lockInBackground: 30, lockOnScreenOff: true, lockAfterMinutes: 5, clearClipboard: 20, syncEveryMinutes: 5, downloadIcons: true, theme: 'system',
  biometricUnlock: true, swipes: true, allowScreenshots: false, passwordEveryDays: 14, disabledModules: [], version: '1.2.3',
}
const overview = (titles: string[], syncOff = false) => ({ syncName: 'base.kdbx', syncOff, agreed: true, services: titles.map((title) => ({ title })) }) as unknown as SyncOverview
const standing = (s: Partial<Standing> = {}): Standing => ({ settings, autofill: null, overview: null, syncLine: '', syncProblem: false, ...s })
const text = (section: Section, s?: Partial<Standing>) => sectionState(section, standing(s)).text

describe('the settings list', () => {
  it('says something of every section', () => {
    for (const { section } of SECTIONS) expect(text(section)).not.toBe('')
  })

  it('says when the app locks', () => {
    const locks = (lockInBackground: number | null) => text('locking', { settings: { ...settings, lockInBackground, biometricUnlock: false } })
    expect([0, 30, 60, 300, null].map(locks)).toEqual([
      'At once when away · fingerprint off',
      'After 30 s away · fingerprint off',
      'After 1 min away · fingerprint off',
      'After 5 min away · fingerprint off',
      'Stays open when away · fingerprint off',
    ])
  })

  it('marks autofill only when there is something to choose', () => {
    const autofill = (supported: boolean, enabled: boolean) => sectionState('autofill', standing({ autofill: { supported, enabled } }))
    expect(autofill(true, false).bad).toBe(true)
    expect(autofill(true, true)).toEqual({ text: 'On' })
    expect(autofill(false, false).bad).toBeUndefined()
  })

  it('says how sync stands', () => {
    expect(text('sync')).toBe('No service connected')
    expect(text('sync', { overview: overview([]) })).toBe('No service connected')
    expect(text('sync', { overview: overview(['Dropbox']) })).toBe('Dropbox')
    expect(text('sync', { overview: overview(['Dropbox', 'WebDAV']), syncLine: 'Synced 09:41' })).toBe('Dropbox, WebDAV · Synced 09:41')
    expect(text('sync', { overview: overview(['Dropbox'], true), syncLine: 'Synced 09:41' })).toBe('Off for this database')
    expect(sectionState('sync', standing({ overview: overview(['Dropbox']), syncLine: 'Dropbox: sign in again', syncProblem: true }))).toEqual({ text: 'Dropbox: sign in again', bad: true })
  })

  it('tells of a problem with the database’s own file, and of none once it is gone', () => {
    expect(sectionState('sync', standing({ overview: overview([]), syncLine: 'base.kdbx: not found', syncProblem: true }))).toEqual({ text: 'base.kdbx: not found', bad: true })
    expect(sectionState('sync', standing({ overview: overview(['WebDAV']), syncLine: '', syncProblem: true }))).toEqual({ text: 'WebDAV' })
  })

  it('counts the modules turned off', () => {
    expect(text('modules', { settings: { ...settings, disabledModules: ['stores:dropbox', 'fillers:card'] } })).toBe('Services and autofill categories · 2 off')
  })
})
