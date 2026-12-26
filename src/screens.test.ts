import { describe, expect, it } from 'vitest'
import { panes, screenState, type Panes, type ScreenKey } from './screens'

const ESCAPE = { key: 'Escape', code: 'Escape', ctrlKey: false }
const CTRL_L = { key: 'l', code: 'KeyL', ctrlKey: true }
const CTRL_COMMA = { key: ',', code: 'Comma', ctrlKey: true }
const LETTER = { key: 'a', code: 'KeyA', ctrlKey: false }

/** A window with its database unlocked. */
function unlocked() {
  const screens = screenState()
  screens.unlock()
  return screens
}

/** What the key does, without whether it ends there. */
const does = (key: ScreenKey | null) => key?.does ?? null

describe('screenState', () => {
  it('starts locked, on the unlock screen', () => {
    const screens = screenState()
    expect(screens.screen).toEqual({ kind: 'unlock' })
    expect([screens.unlocked, screens.settingsOpen, screens.reportTool, screens.pageOpen]).toEqual([false, false, null, false])
  })

  it('shows a report in the records\' place, one at a time', () => {
    const screens = unlocked()
    expect(screens.screen).toEqual({ kind: 'records' })
    screens.openReport('home')
    screens.openReport('health')
    expect([screens.reportTool, screens.pageOpen, screens.unlocked]).toEqual(['health', true, true])
    screens.closeReport()
    expect(screens.screen).toEqual({ kind: 'records' })
    // Closing with none open changes nothing.
    screens.closeReport()
    expect(screens.screen).toEqual({ kind: 'records' })
  })

  it('opens no report while locked', () => {
    const screens = screenState()
    screens.openReport('home')
    expect(screens.screen).toEqual({ kind: 'unlock' })
  })

  it('puts the settings over the records, a report closed first', () => {
    const screens = unlocked()
    screens.openReport('similar')
    screens.openSettings()
    expect([screens.settingsOpen, screens.reportTool, screens.unlocked, screens.pageOpen]).toEqual([true, null, true, true])
    // A report is not opened under the settings: they close first.
    screens.openReport('home')
    expect(screens.reportTool).toBeNull()
    screens.closeSettings()
    expect(screens.screen).toEqual({ kind: 'records' })
  })

  it('puts the settings over the locked window, and goes back to what they were over', () => {
    const screens = screenState()
    screens.openSettings()
    expect([screens.settingsOpen, screens.unlocked]).toEqual([true, false])
    screens.closeSettings()
    expect(screens.screen).toEqual({ kind: 'unlock' })

    screens.showChoose(true)
    screens.openSettings()
    // Opened again while open, they stay over the same screen.
    screens.openSettings()
    screens.closeSettings()
    expect(screens.screen).toEqual({ kind: 'choose', back: true })
  })

  it('changes the locked screen under the open settings', () => {
    const screens = screenState()
    screens.openSettings()
    // A database named by a second launch was chosen meanwhile.
    screens.showChoose(false)
    expect(screens.settingsOpen).toBe(true)
    screens.showUnlock()
    expect(screens.settingsOpen).toBe(true)
    screens.closeSettings()
    expect(screens.screen).toEqual({ kind: 'unlock' })
  })

  it('keeps the settings open through an unlock, over the records from then on', () => {
    for (const choosing of [false, true]) {
      const screens = screenState()
      if (choosing) screens.showChoose(true)
      screens.openSettings()
      screens.unlock()
      expect([screens.settingsOpen, screens.unlocked]).toEqual([true, true])
      screens.closeSettings()
      expect(screens.screen).toEqual({ kind: 'records' })
    }
  })

  it('leaves an unlocked window as it is when told again that it unlocked', () => {
    const screens = unlocked()
    screens.openReport('health')
    screens.unlock()
    expect(screens.reportTool).toBe('health')
  })

  it('locks from any screen to the unlock screen', () => {
    const records = unlocked()
    const report = unlocked()
    report.openReport('gauth')
    const settings = unlocked()
    settings.openSettings()
    const choose = screenState()
    choose.showChoose(true)
    for (const screens of [records, report, settings, choose]) {
      screens.lock()
      expect(screens.screen).toEqual({ kind: 'unlock' })
      expect([screens.unlocked, screens.settingsOpen, screens.reportTool]).toEqual([false, false, null])
    }
  })

  it('follows an unlock made in Auto-Type\'s chooser, not its own', () => {
    const screens = screenState()
    expect(screens.followsUnlock()).toBe(true)
    // This window unlocks: the event it causes is not followed.
    screens.unlocking = true
    expect(screens.followsUnlock()).toBe(false)
    screens.unlock()
    screens.unlocking = false
    expect(screens.followsUnlock()).toBe(false)
    screens.lock()
    expect(screens.followsUnlock()).toBe(true)
    // With the settings over the unlock screen too.
    screens.openSettings()
    expect(screens.followsUnlock()).toBe(true)
  })
})

describe('the keys of each screen', () => {
  it('Esc hides the locked window, or goes back from choosing a database', () => {
    const screens = screenState()
    expect(screens.keyFor(ESCAPE)).toEqual({ does: 'hide-window', prevent: false })
    screens.showChoose(false) // the first run: no database to go back to
    expect(does(screens.keyFor(ESCAPE))).toBe('hide-window')
    screens.showChoose(true)
    expect(screens.keyFor(ESCAPE)).toEqual({ does: 'choose-back', prevent: false })
  })

  it('a locked window opens the settings, and has nothing to lock', () => {
    const screens = screenState()
    expect(screens.keyFor(CTRL_COMMA)).toEqual({ does: 'settings', prevent: true })
    expect(screens.keyFor(CTRL_L)).toBeNull()
    expect(screens.keyFor(LETTER)).toBeNull()
  })

  it('the records have their own shortcuts', () => {
    const screens = unlocked()
    for (const key of [ESCAPE, CTRL_L, CTRL_COMMA, LETTER]) {
      expect(screens.keyFor(key)).toEqual({ does: 'records-shortcuts', prevent: false })
    }
  })

  it('Esc goes from a report to Home, and from Home to the tray', () => {
    const screens = unlocked()
    screens.openReport('health')
    expect(screens.keyFor(ESCAPE)).toEqual({ does: 'home', prevent: true })
    expect(screens.keyFor(CTRL_L)).toEqual({ does: 'lock', prevent: true })
    // A report keeps its other keys to itself.
    expect(screens.keyFor(LETTER)).toBeNull()
    expect(screens.keyFor(CTRL_COMMA)).toBeNull()

    screens.openReport('home')
    expect(screens.keyFor(ESCAPE)).toEqual({ does: 'hide-window', prevent: true })
    expect(does(screens.keyFor(CTRL_L))).toBe('lock')
    expect(screens.keyFor(LETTER)).toEqual({ does: 'home-shortcuts', prevent: false })
  })

  it('Esc closes the settings; they lock only an unlocked database', () => {
    const screens = screenState()
    screens.openSettings()
    expect(screens.keyFor(ESCAPE)).toEqual({ does: 'close-settings', prevent: true })
    expect(screens.keyFor(CTRL_L)).toBeNull()
    expect(screens.keyFor(CTRL_COMMA)).toBeNull()
    screens.unlock()
    expect(does(screens.keyFor(ESCAPE))).toBe('close-settings')
    expect(screens.keyFor(CTRL_L)).toEqual({ does: 'lock', prevent: true })
    expect(screens.keyFor(LETTER)).toBeNull()
  })
})

describe('a copy that needs a key', () => {
  it('is asked for in a dialog once per unlock, and again from the button', () => {
    const screens = unlocked()
    expect(screens.askForKey(false, false)).toBe(false)
    screens.setKeyNeeded(true)
    expect(screens.askForKey(false, false)).toBe(true)
    expect(screens.askForKey(false, false)).toBe(false)
    expect(screens.askForKey(true, false)).toBe(true)
    // The next unlock asks anew.
    screens.lock()
    screens.unlock()
    expect(screens.askForKey(false, false)).toBe(true)
    screens.setKeyNeeded(false)
    expect(screens.askForKey(true, false)).toBe(false)
  })

  it('each service is asked about once per unlock, one apart from another', () => {
    const screens = unlocked()
    expect(screens.askAbout('Dropbox', true)).toBe(false)
    expect(screens.askAbout('Dropbox', false)).toBe(true)
    expect(screens.askAbout('Dropbox', false)).toBe(false)
    expect(screens.askAbout('WebDAV', false)).toBe(true)
    screens.lock()
    expect(screens.askAbout('OneDrive', false)).toBe(false)
    screens.unlock()
    expect(screens.askAbout('Dropbox', false)).toBe(true)
  })

  it('waits while locked, busy or under the settings, and is asked for after', () => {
    const screens = screenState()
    screens.setKeyNeeded(true)
    expect(screens.askForKey(false, false)).toBe(false)
    screens.unlock()
    expect(screens.askForKey(false, true)).toBe(false)
    screens.openSettings()
    expect(screens.askForKey(true, false)).toBe(false)
    screens.closeSettings()
    // None of those counted as asked.
    expect(screens.askForKey(false, false)).toBe(true)
    screens.openReport('home')
    expect(screens.askForKey(true, false)).toBe(true)
  })
})

describe('what each screen shows', () => {
  const NOTHING: Panes = { unlock: false, choose: false, vault: false, records: false, report: false, settings: null }

  it('a locked window shows the unlock form or the choice of a database, never the vault', () => {
    const screens = screenState()
    expect(panes(screens.screen)).toEqual({ ...NOTHING, unlock: true })
    screens.showChoose(true)
    expect(panes(screens.screen)).toEqual({ ...NOTHING, choose: true })
  })

  it('the settings cover the whole locked window', () => {
    const screens = screenState()
    screens.openSettings()
    expect(panes(screens.screen)).toEqual({ ...NOTHING, settings: 'whole' })
    screens.showChoose(false)
    expect(panes(screens.screen)).toEqual({ ...NOTHING, settings: 'whole' })
  })

  it('an unlocked window shows one thing beside the sidebar', () => {
    const screens = unlocked()
    expect(panes(screens.screen)).toEqual({ ...NOTHING, vault: true, records: true })
    screens.openReport('health')
    expect(panes(screens.screen)).toEqual({ ...NOTHING, vault: true, report: true })
    screens.openSettings()
    expect(panes(screens.screen)).toEqual({ ...NOTHING, vault: true, settings: 'beside' })
  })

  it('unlocking leaves nothing of the locked window, whichever screen it was on', () => {
    const screens = screenState()
    screens.showChoose(true)
    // Unlocked in Auto-Type's chooser while this window chose a database.
    screens.unlock()
    expect(panes(screens.screen)).toEqual({ ...NOTHING, vault: true, records: true })
    screens.lock()
    expect(panes(screens.screen)).toEqual({ ...NOTHING, unlock: true })
  })
})
