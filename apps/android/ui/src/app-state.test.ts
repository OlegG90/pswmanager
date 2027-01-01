import { describe, expect, it } from 'vitest'
import type { Entry, Settings, Synced, SyncOverview } from './api'
import { appState } from './app-state'
import { ALL, TEMPLATES, type Filter } from '../../../../src/search'

const synced = (otherKey: boolean) => ({ text: 'Synced', problem: false, changed: false, fileProblem: false, copyProblem: null, otherKey }) as Synced
const entry = (id: string, kind: Entry['kind'] = 'entry') => ({ id, title: id, username: '', url: '', tags: [], group: [], kind }) as unknown as Entry
const settings = (s: Partial<Settings>) => s as Settings

/** A state with its own clock, set with `at`. */
function clocked() {
  let now = 0
  const app = appState(() => now)
  return { app, at: (ms: number) => (now = ms) }
}

describe('appState', () => {
  it('opens the new-key screen once per key change, and only while unlocked', () => {
    const app = appState()
    app.synced(synced(true))
    expect(app.askForKey()).toBe(false)
    app.unlocked = true
    expect(app.askForKey()).toBe(true)
    expect(app.askForKey()).toBe(false)
    // A sync that finds the key as it is re-arms it.
    app.synced(synced(false))
    app.synced(synced(true))
    expect(app.askForKey()).toBe(true)
  })

  it('asks about each service that waits for the person once per unlock', () => {
    const app = appState()
    const service = (cloud: string, needs: string | null) => ({ service: { kind: 'cloud', cloud }, needs })
    const overview = { syncName: 'base.kdbx', syncOff: false, agreed: true, services: [service('dropbox', null), service('google', 'signIn'), service('onedrive', 'key'), service('webdav', 'decision')] } as unknown as SyncOverview
    app.synced({ ...synced(false), ...overview })
    expect(app.nextToAsk()).toBeNull()
    app.unlocked = true
    expect([app.nextToAsk(), app.nextToAsk(), app.nextToAsk()]).toEqual([overview.services[2], overview.services[3], null])
    // A report without the services leaves them as they were.
    app.synced(synced(false))
    expect(app.overview).toEqual(overview)
    app.locked(false)
    app.unlocked = true
    expect(app.nextToAsk()).toEqual(overview.services[2])
  })

  it('remembers that a sync changed entries until the list reads them', () => {
    const app = appState()
    app.synced({ ...synced(false), changed: true })
    app.synced(synced(false))
    expect(app.listingOld).toBe(true)
  })

  it('forgets the key change only when the page locked', () => {
    const app = appState()
    Object.assign(app, { unlocked: true, otherKey: true, keyAsked: true, query: 'mail' })
    app.leaveList(10, 'a')
    app.locked(false)
    expect([app.unlocked, app.query, app.listPlace, app.otherKey, app.keyAsked]).toEqual([false, '', null, true, true])
    app.locked(true)
    expect([app.otherKey, app.keyAsked]).toEqual([false, false])
  })

  it('gives the list place back once, for the same filter and search', () => {
    const app = appState()
    app.leaveList(120, 'a')
    expect(app.takeListPlace()).toEqual({ top: 120, id: 'a', filter: ALL, query: '' })
    expect(app.takeListPlace()).toBeNull()
    app.leaveList(120, 'a')
    app.query = 'other'
    expect(app.takeListPlace()).toBeNull()
    app.leaveList(120, 'a')
    app.filter = TEMPLATES
    expect(app.takeListPlace()).toBeNull()
  })

  it('shows a saved entry the filter or search leaves out among All, a template among the templates', () => {
    const app = appState()
    app.filter = { kind: 'tag', tag: 'work' }
    app.query = 'x'
    app.showSaved('a', [entry('a')], false)
    expect([app.filter, app.query]).toEqual([ALL, ''])
    app.filter = { kind: 'tag', tag: 'work' }
    app.showSaved('t', [entry('t', 'template')], true)
    expect(app.filter).toEqual(TEMPLATES)
  })

  it('keeps the filter and search when the saved entry shows', () => {
    const app = appState()
    app.query = 'a'
    app.showSaved('a', [entry('a')], false)
    expect([app.filter, app.query]).toEqual([ALL, 'a'])
    // Outside the group, but listed among the search's other matches.
    const work: Filter = { kind: 'tag', tag: 'work' }
    app.filter = work
    app.showSaved('a', [entry('a')], false)
    expect([app.filter, app.query]).toEqual([work, 'a'])
  })

  it('locks on coming back only after the background time, while unlocked', () => {
    const { app, at } = clocked()
    app.settings = settings({ lockInBackground: 30 })
    app.unlocked = true
    app.wentAway()
    at(30_000)
    expect(app.cameBack()).toBe(false)
    at(30_001)
    expect(app.cameBack()).toBe(true)
    app.settings = settings({ lockInBackground: null })
    expect(app.cameBack()).toBe(false)
    app.settings = settings({ lockInBackground: 30 })
    app.unlocked = false
    expect(app.cameBack()).toBe(false)
  })

  it('keeps when it went away only while unlocked', () => {
    const { app, at } = clocked()
    at(5_000)
    app.wentAway()
    expect(app.hiddenAt).toBe(0)
    app.unlocked = true
    app.wentAway()
    expect(app.hiddenAt).toBe(5_000)
  })

  it('counts as just returned for three seconds', () => {
    const { app, at } = clocked()
    at(10_000)
    app.cameBack()
    at(12_999)
    expect(app.justReturned()).toBe(true)
    at(13_000)
    expect(app.justReturned()).toBe(false)
  })

  it('reports use to the backend at most every 5 s, while unlocked', () => {
    const { app, at } = clocked()
    expect(app.touched()).toBe(false)
    app.unlocked = true
    at(10_000)
    expect(app.touched()).toBe(true)
    at(14_999)
    expect(app.touched()).toBe(false)
    at(15_000)
    expect(app.touched()).toBe(true)
  })

  it('syncs on coming back when the last sync is a minute old, while unlocked', () => {
    const { app, at } = clocked()
    app.unlocked = true
    app.synced(synced(false))
    at(59_999)
    expect(app.returnSyncDue()).toBe(false)
    at(60_000)
    expect(app.returnSyncDue()).toBe(true)
    app.unlocked = false
    expect(app.returnSyncDue()).toBe(false)
  })

  it('has a sync to start by hand only with a cloud store, and swipes unless turned off', () => {
    const app = appState()
    expect(app.linked()).toBe(false)
    app.database = { title: '', description: '', syncedWith: 'Dropbox', file: null, linked: true, copyFolder: null, keyFile: null }
    expect(app.linked()).toBe(true)
    expect(app.swipesOn()).toBe(true)
    app.settings = settings({ swipes: false })
    expect(app.swipesOn()).toBe(false)
  })
})
