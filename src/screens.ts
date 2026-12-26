/** The tools, each shown beside the sidebar. */
export type Tool = 'home' | 'health' | 'similar' | 'import' | 'gauth' | 'export'

/** What a locked window shows: the unlock screen, or the choose-database
 *  screen (`back`: there is a database to go back to; none on the first run). */
type Locked = { kind: 'unlock' } | { kind: 'choose'; back: boolean }

/** The list and the entry, beside the sidebar of an unlocked database. */
type Records = { kind: 'records' }

/**
 * The screen the window shows. A tool's report takes the records' place
 * beside the sidebar; the settings are over the records while unlocked, and
 * over the whole window while locked, and go back to what they are over.
 */
export type Screen = Locked | Records | { kind: 'report'; tool: Tool } | { kind: 'settings'; over: Locked | Records }

/** What of the page a screen shows. */
export interface Panes {
  /** The unlock form. */
  unlock: boolean
  /** The choose-database screen. */
  choose: boolean
  /** The unlocked database's window: the toolbar and the sidebar. */
  vault: boolean
  /** The list and the entry, beside the sidebar. */
  records: boolean
  /** A tool's report, in their place. */
  report: boolean
  /** The settings: beside the sidebar while unlocked, over the whole window
   *  while locked; null while closed. */
  settings: 'beside' | 'whole' | null
}

/** What is shown once the settings close: `screen` itself without them. */
const underOf = (screen: Screen) => (screen.kind === 'settings' ? screen.over : screen)

/** Whether `screen` is an unlocked database's. */
const isUnlocked = (screen: Screen) => underOf(screen).kind === 'records' || underOf(screen).kind === 'report'

/** What `screen` shows: every pane is said, so the page is drawn from this alone. */
export function panes(screen: Screen): Panes {
  const under = underOf(screen)
  return {
    unlock: screen.kind === 'unlock',
    choose: screen.kind === 'choose',
    vault: isUnlocked(screen),
    records: screen.kind === 'records',
    report: screen.kind === 'report',
    settings: screen.kind !== 'settings' ? null : under.kind === 'records' ? 'beside' : 'whole',
  }
}

/** What a key does on the screen shown, and whether the key ends there. */
export interface ScreenKey {
  does:
    | 'hide-window'
    | 'home'
    | 'lock'
    | 'close-settings'
    | 'choose-back'
    | 'settings'
    /** On Home: the records' shortcuts that need no entry. */
    | 'home-shortcuts'
    /** Over the list and the entry: their shortcuts, or the editor's. */
    | 'records-shortcuts'
  prevent: boolean
}

/**
 * Which screen the window shows, and what goes with showing it: an unlock
 * under way, Windows Hello's prompt, what was asked since.
 * It holds the rules on that state and nothing of the page: the window draws
 * what it says, and asks it what a key does.
 */
export function screenState() {
  let screen: Screen = { kind: 'unlock' }
  /** The file on this PC needs a key, as the app last said (`key-needed`). */
  let keyNeeded = false
  /** What was asked in a dialog since the unlock, the key or a service's file:
   *  each once, then its button stays. */
  const asked = new Set<string>()

  const under = () => underOf(screen)
  /** `shown` in place of what the settings are over, the settings staying over it. */
  const show = (shown: Locked | Records) => {
    screen = screen.kind === 'settings' ? { kind: 'settings', over: shown } : shown
  }
  const unlocked = () => isUnlocked(screen)

  const state = {
    /** This window is unlocking: the `unlocked` it causes is not the chooser's. */
    unlocking: false,
    /** Windows Hello is offered for the current database (#235). */
    helloReady: false,
    /** Windows Hello's prompt is open: another one waits for it. */
    helloOpen: false,

    get screen() {
      return screen
    },
    get unlocked() {
      return unlocked()
    },
    /** The settings are over the records or the locked window, whichever is current. */
    get settingsOpen() {
      return screen.kind === 'settings'
    },
    /** The tool whose report is beside the sidebar, marked there; null without one. */
    get reportTool(): Tool | null {
      return screen.kind === 'report' ? screen.tool : null
    },
    /** A page is shown in the records' place or over the window: a tool's
     *  report, or the settings. */
    get pageOpen() {
      return screen.kind === 'settings' || screen.kind === 'report'
    },
    get keyNeeded() {
      return keyNeeded
    },

    /** The unlock screen of the current database. */
    showUnlock() {
      show({ kind: 'unlock' })
    },
    /** The choose-database screen; `back` when there is a database to go back to. */
    showChoose(back: boolean) {
      show({ kind: 'choose', back })
    },
    /** The database was unlocked: its records, under the settings when they
     *  were open; what an unlocked window shows stays. A key is asked for anew. */
    unlock() {
      if (!unlocked()) show({ kind: 'records' })
      asked.clear()
    },
    /** The database locked, from any screen: the unlock screen, the settings
     *  and a report closed. */
    lock() {
      screen = { kind: 'unlock' }
    },
    /** A tool's report in the records' place (another report's, too). */
    openReport(tool: Tool) {
      if (unlocked() && screen.kind !== 'settings') screen = { kind: 'report', tool }
    },
    closeReport() {
      if (screen.kind === 'report') screen = { kind: 'records' }
    },
    /** The settings over what is shown; a report closes first. */
    openSettings() {
      if (screen.kind === 'settings') return
      screen = { kind: 'settings', over: screen.kind === 'report' ? { kind: 'records' } : screen }
    },
    closeSettings() {
      screen = under()
    },

    /** The `unlocked` event is another window's (Auto-Type's chooser, #307):
     *  this one follows it. */
    followsUnlock: () => !unlocked() && !state.unlocking,

    /** What the key `e` does on the screen shown; null leaves it alone. */
    keyFor(e: Pick<KeyboardEvent, 'key' | 'code' | 'ctrlKey'>): ScreenKey | null {
      const escape = e.key === 'Escape'
      const lock = e.ctrlKey && e.code === 'KeyL'
      switch (screen.kind) {
        case 'report':
          if (escape) return { does: screen.tool === 'home' ? 'hide-window' : 'home', prevent: true }
          if (lock) return { does: 'lock', prevent: true }
          // On Home the keys that need no entry work as over the list.
          return screen.tool === 'home' ? { does: 'home-shortcuts', prevent: false } : null
        case 'settings':
          if (escape) return { does: 'close-settings', prevent: true }
          return lock && unlocked() ? { does: 'lock', prevent: true } : null
        case 'unlock':
        case 'choose':
          if (escape) return { does: screen.kind === 'choose' && screen.back ? 'choose-back' : 'hide-window', prevent: false }
          return e.ctrlKey && e.code === 'Comma' ? { does: 'settings', prevent: true } : null
        case 'records':
          return { does: 'records-shortcuts', prevent: false }
      }
    },

    /** The app said whether the file on this PC needs a key (`key-needed`). */
    setKeyNeeded(needed: boolean) {
      keyNeeded = needed
    },
    /** Whether to ask for that key in a dialog now ([askAbout]), `again` for
     *  the button. */
    askForKey(again: boolean, busy: boolean): boolean {
      if (again) asked.delete('key')
      return keyNeeded && state.askAbout('key', busy)
    },
    /** Whether the window may ask about `what` by itself now: once per unlock,
     *  and not while it is `busy` with a question or the editor, locked, or
     *  showing the settings. */
    askAbout(what: string, busy: boolean): boolean {
      if (!state.mayAsk(busy) || asked.has(what)) return false
      asked.add(what)
      return true
    },
    mayAsk: (busy: boolean) => unlocked() && !busy && screen.kind !== 'settings',
  }
  return state
}
