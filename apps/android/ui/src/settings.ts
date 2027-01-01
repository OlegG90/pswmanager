import type { DatabaseSetting, DatabaseSettings, Encryption, Module } from '../../../../src/api'
import { moduleGroups, moduleHint, switchable, turned } from '../../../../src/modules-settings'
import { type Choice, describeEncryption, encryptionForm, HEAVY_QUESTION, HISTORY_ITEMS, HISTORY_SIZE, versions, versionsGoing, withValue } from '../../../../src/database-settings'
import { busyButton, button, el, errorLine } from '../../../../src/dom'
import { input, showHide, strengthMeter } from '../../../../src/editor-parts'
import { formatSize } from '../../../../src/entry-text'
import { masterPasswordProblem, masterRulesTip } from '../../../../src/master-password'
import { api, type AutofillStatus, type Settings } from './api'
import { svgIcon } from './icons'
import { app, applySettings, confirmSheet, backBar, overlay, screen, screens, sheet, show, snack } from './page'
import { keyFileChooser } from './phone-files'
import { servicesSection } from './services'
import { type Section, SECTIONS, sectionState } from './settings-sections'
import { slide, type Sliding, swipes } from './slides'

// The settings: the list of their sections, a screen for each, and the screens
// those open (the key, the encryption).

/** The settings, coming in from the right with a swipe; once in, the settings
 *  screen takes their place. */
export function settingsPeek(back: () => void): Sliding {
  // The screen itself, drawn now; once in, the same parts become the screen.
  // Before the settings were ever read, only its toolbar's look.
  const parts = app.settings ? listParts(app.settings, back) : null
  const panel = el('main', { className: 'peek settings-screen' }, ...(parts?.nodes ?? [el('header', { className: 'bar' }, el('span', { className: 'icon' }, svgIcon('back')), el('h1', {}, 'Settings'))]))
  const shade = el('div', { className: 'shade' }, panel)
  const close = overlay(shade)
  const sliding = slide(shade, panel, 1, close)
  return { ...sliding, release: (open) => sliding.release(open, () => (close(), void settingsScreen(back, parts ?? undefined))) }
}

/** A settings screen taken away to the right by a swipe, as `settingsPeek`
 *  brought the list in: the screen it came from is drawn under it at once and
 *  it goes over that as a panel, so the two move together. Let go short, it is
 *  the screen again, scrolled where it was. */
function settingsLeaving(parts: SettingsParts): Sliding {
  const scrolled = window.scrollY
  // Back there first (a field being typed in left, so it is saved); the
  // parts are then off the screen, free for the panel.
  parts.goBack()
  const panel = el('main', { className: 'peek settings-screen' }, ...parts.nodes)
  const shade = el('div', { className: 'shade' }, panel)
  const close = overlay(shade)
  panel.scrollTop = scrolled
  const sliding = slide(shade, panel, 1, close)
  // Not when Back took the panel away meanwhile.
  const stay = () => {
    if (!shade.isConnected) return
    close()
    showParts(parts)
    window.scrollTo(0, scrolled)
  }
  return { follow: sliding.back, release: (away) => sliding.release(!away, stay) }
}

/** A choice among values, saved as soon as it changes. */
function choice<T>(label: string, hint: string, name: string, value: T, options: [T, string][]) {
  const select = el('select', { className: 'field' }, ...options.map(([v, text], i) => el('option', { value: String(i), selected: v === value }, text)))
  select.addEventListener('change', () => void save(name, options[Number(select.value)][0]))
  return el('label', { className: 'setting' }, el('span', {}, label, el('small', {}, hint)), select)
}

/** A switch, saved as soon as it changes. */
function toggle(label: string, hint: string, name: string, on: boolean) {
  const box = el('input', { type: 'checkbox', checked: on })
  box.addEventListener('change', () => void save(name, box.checked))
  return el('label', { className: 'setting' }, el('span', {}, label, el('small', {}, hint)), box)
}

async function save(name: string, value: unknown) {
  try {
    applySettings(await api.setSetting(name, value))
    // Turned off: the sealed key goes.
    if (name === 'biometricUnlock' && value === false) await api.forgetBiometric()
  } catch (e) {
    snack(String(e))
  }
}

/** The minutes offered for a setting in minutes (1–60), with 0 called `never`. */
const minutes = (never: string): [number, string][] => [1, 2, 5, 10, 15, 30, 60, 0].map((m) => [m, m === 0 ? never : `${m} min`])

/** Where the list of sections goes back to. */
let settingsBack = () => {}

/** The settings kept in the database file (#193), as on Windows: each change
 *  is saved and synced like an edit. `saved` keeps what was saved; `redraw`
 *  shows the section again (after a failure, what is in effect). */
function databaseSection(now: DatabaseSettings, saved: (d: DatabaseSettings) => void, redraw: () => void): Node[] {
  const failed = (e: unknown) => (snack(String(e)), redraw())
  // A text is saved as the field is left; the section stays as it is, so the
  // field tapped next keeps the keyboard.
  const text = (label: string, hint: string, setting: DatabaseSetting, value: string, lines = 1) => {
    const field = lines > 1 ? el('textarea', { className: 'field', rows: lines, value }) : input(value, { className: 'field' })
    field.addEventListener('change', () => void api.setDatabaseSetting(setting, field.value).then(saved, failed))
    return el('label', { className: 'edit-row' }, el('small', {}, `${label} · ${hint}`), field)
  }
  /** New history limits, the other one as the file has it now (another device
   *  may have changed it); when they remove versions, only after saying how many. */
  const limits = async (wanted: (d: DatabaseSettings) => [number, number]) => {
    try {
      const [maxItems, maxSize] = wanted(await api.databaseSettings())
      const going = await api.historyLimitsPreview(maxItems, maxSize)
      const set = () => void api.setHistoryLimits(maxItems, maxSize).then((d) => (saved(d), redraw()), failed)
      if (!going) return set()
      // Shown as saved until the removal is confirmed, however the sheet closes.
      redraw()
      confirmSheet(versionsGoing(going), 'Remove', set)
    } catch (e) {
      failed(e)
    }
  }
  const limit = (label: string, hint: string, value: number, choices: Choice[], shown: (v: number) => string, pick: (v: number) => void) => {
    const options = withValue(choices, value, shown)
    const select = el('select', { className: 'field' }, ...options.map(([v, t], i) => el('option', { value: String(i), selected: v === value }, t)))
    select.addEventListener('change', () => pick(options[Number(select.value)][0]))
    return el('label', { className: 'setting' }, el('span', {}, label, el('small', {}, hint)), select)
  }
  return [
    // First: at the screen's foot its buttons were under Android's navigation bar.
    el('h2', {}, 'Master password and key file'),
    el('p', {}, app.database?.keyFile ? `Key file: ${app.database.keyFile}` : 'No key file'),
    button('Change…', 'Change the master password and / or key file', () => void changeKeyScreen(), 'wide'),
    el('h2', {}, 'Database'),
    text('Name', 'on the unlock screen; the file keeps its name', 'name', now.name),
    text('Description', 'under the name on the unlock screen', 'description', now.description, 2),
    text('Default user name', 'on a new blank entry', 'defaultUsername', now.defaultUsername),
    el('h2', {}, 'History'),
    limit('Versions per entry', 'Older versions each entry keeps', now.historyMaxItems, HISTORY_ITEMS, versions,
      (n) => void limits((d) => [n, d.historyMaxSize])),
    limit('Size per entry', 'The oldest versions go first when larger', now.historyMaxSize, HISTORY_SIZE, formatSize,
      (n) => void limits((d) => [d.historyMaxItems, n])),
    el('h2', {}, 'Encryption'),
    el('p', {}, describeEncryption(now.encryption)),
    button('Change…', 'Change the cipher and key derivation', () => encryptionScreen(now.encryption), 'wide'),
  ]
}

/** A new master password and / or key file, once the current master password
 *  proves right (#193); as on Windows (`spec.md` *Database settings*). */
async function changeKeyScreen() {
  // Which key file the phone uses, as it is now: the chooser's No key file
  // shows only when there is one to give up.
  app.database = (await api.status()).database
  const error = errorLine()
  const back = () => void sectionScreen('database')
  const current = el('input', { type: 'password', autocomplete: 'current-password', placeholder: 'Current master password', className: 'field' })
  const password = el('input', { type: 'password', autocomplete: 'new-password', placeholder: 'New master password', className: 'field' })
  const again = el('input', { type: 'password', autocomplete: 'new-password', placeholder: 'The new master password again', className: 'field' })
  const strength = strengthMeter(password, api.passwordStrength)
  for (const field of [current, password, again]) error.hideOnInput(field)
  const keyFile = keyFileChooser((e) => error.show(e), true)
  const clear = () => (current.value = password.value = again.value = '')
  const change = busyButton('Change', 'Save the database with the new key', async () => {
    if (!password.value && !keyFile.name()) throw new Error('Give a master password, a key file, or both')
    const weak = masterPasswordProblem(password.value)
    if (weak) throw new Error(weak)
    if (password.value !== again.value) throw new Error('The two passwords differ')
    const keyFileOnly = password.value ? '' : ' The database will then have no master password: only the key file opens it.'
    confirmSheet('Other devices, Keepass2Android too, will need the new key. The old one still opens the store\'s version history. ' +
      `Unlock with fingerprint is set up again at the next unlock with the password.${keyFileOnly}`, 'Change key', () =>
      void api.changeMasterKey(current.value, password.value, keyFile.value()).then((status) => {
        clear()
        app.database = status.database
        back()
        snack('The key is changed')
      }, (e) => error.show(String(e))))
  }, (e) => error.show(e.replace(/^Error: /, '')), 'primary')
  show([
    backBar('Master password', () => (clear(), back())),
    current,
    el('div', { className: 'together' }, password, showHide(password)),
    again,
    strength.element,
    masterRulesTip(password),
    el('p', { className: 'muted' }, 'Leave the new password empty for a key file alone.'),
    el('h2', {}, 'Key file'),
    ...keyFile.nodes,
    error.line,
    change,
  ], () => (clear(), back()))
  current.focus()
}

/** Another cipher and / or key derivation, with a Test that times an unlock on this phone. */
function encryptionScreen(now: Encryption) {
  const error = errorLine()
  const form = encryptionForm(now, api.encryptionUnlockTime, error.show, 'this phone', error.hide)
  // The database's settings again, read afresh.
  const back = () => void sectionScreen('database')
  const save = async () => {
    const ms = form.unchanged() ? 0 : await form.measure()
    if (ms === null) return
    const change = () => void api.setEncryption(form.wanted()).then(() => (back(), snack('Encryption changed')), (e) => error.show(String(e)))
    if (form.heavy(ms)) confirmSheet(HEAVY_QUESTION, 'Change', change)
    else change()
  }
  show([
    backBar('Encryption', back),
    el('div', { className: 'encryption' }, ...form.fields),
    error.line,
    busyButton('Change', 'Save the database with this encryption', save, error.show, 'primary'),
  ], back)
}

/** A settings screen's parts (the list of sections, or one of them), drawn from
 *  the settings as last read: the screen shows them, and so does a swipe
 *  bringing it in (whole, not empty). */
interface SettingsParts {
  nodes: Node[]
  fill: () => void
  /** Back where the screen came from, a field being typed in left first (so it is saved). */
  goBack: () => void
  /** A sync ended; `changed` when it brought another device's changes. */
  synced: (changed: boolean) => void
  /** Back from another app: Android's choice of autofill service may have changed. */
  returned: () => void
}

/** The parts of a settings screen showing `body` under `title`. */
function partsOf(title: string, body: HTMLElement, back: () => void, rest: Pick<SettingsParts, 'fill' | 'synced' | 'returned'>): SettingsParts {
  const goBack = () => {
    if (document.activeElement instanceof HTMLElement) document.activeElement.blur()
    back()
  }
  const parts = { nodes: [backBar(title, goBack), body], goBack, ...rest }
  // A swipe to the right takes the screen away, back where it came from;
  // only once it is the screen, not while a swipe has it on a panel.
  swipes(body, () => app.swipesOn() && screen.contains(body), { right: () => settingsLeaving(parts) })
  return parts
}

/** Whether PswManager is the phone's autofill service, as last read. */
let autofill: AutofillStatus | null = null

/** The list of sections, each with its state; `back` is where the settings go back to. */
function listParts(s: Settings, back: () => void): SettingsParts {
  const rows = SECTIONS.map(({ section, label, icon }) => {
    const state = el('small', {})
    const open = () => {
      // Back from the section, the list is where it was.
      const top = window.scrollY
      void sectionScreen(section, () => {
        void settingsScreen(back)
        window.scrollTo(0, top)
      })
    }
    const row = el('button', { type: 'button', className: 'setting row section', onclick: open }, svgIcon(icon), el('span', { className: 'text' }, el('b', {}, label), state), svgIcon('forward'))
    return { section, state, row }
  })
  // Only the states change: a row being tapped stays.
  const states = () => {
    const { overview, syncLine, syncProblem } = app
    for (const { section, state } of rows) {
      const { text, bad } = sectionState(section, { settings: app.settings ?? s, autofill, overview, syncLine, syncProblem })
      state.textContent = text
      state.className = bad ? 'bad' : ''
    }
  }
  const fill = () => {
    states()
    void api.autofillStatus().then((status) => ((autofill = status), states()), () => {})
  }
  fill()
  return partsOf('Settings', el('div', { className: 'settings' }, ...rows.map(({ row }) => row)), back, { fill, synced: states, returned: fill })
}

/** One section's parts. */
function sectionParts(which: Section, s: Settings, back: () => void): SettingsParts {
  /** The database's settings, read when its section is shown (null: not yet, or not readable). */
  let kept: DatabaseSettings | null = null
  /** The modules, read when their section is shown and again after a switch (null: not yet). */
  let modules: Module[] | null = null
  const body = el('div', { className: 'settings' })
  const databaseNodes = () => {
    if (kept) return databaseSection(kept, (d) => (kept = d), fill)
    void api.databaseSettings().then((d) => ((kept = d), fill()), (e) => snack(String(e)))
    return [el('p', { className: 'muted' }, 'Reading the database settings…')]
  }
  const readModules = () => void api.modules().then((m) => ((modules = m), fill()), (e) => snack(String(e)))
  const modulesNodes = () => {
    if (modules) return modulesSection(modules, readModules)
    readModules()
    return [el('p', { className: 'muted' }, 'Reading the modules…')]
  }
  const fill = () => body.replaceChildren(...(which === 'database' ? databaseNodes() : which === 'modules' ? modulesNodes() : sectionNodes(which, app.settings ?? s, fill)))
  fill()
  return partsOf(SECTIONS.find(({ section }) => section === which)!.label, body, back, {
    fill,
    synced: (changed) => {
      // The services stand anew: shown again unless a choice is being made there.
      if (which === 'sync' && !(document.activeElement instanceof HTMLSelectElement && body.contains(document.activeElement))) fill()
      if (which !== 'database' || !changed) return
      kept = null
      // Shown again unless a field is being typed in.
      if (!body.contains(document.activeElement)) fill()
    },
    returned: () => which === 'autofill' && fill(),
  })
}

/** Makes a settings screen's parts the screen. */
function showParts(parts: SettingsParts) {
  show(parts.nodes, parts.goBack, 'settings-screen')
  screens.onSynced((synced) => parts.synced(synced.changed))
  screens.onReturn(parts.returned)
  // As they are now (another device or the tray may have changed one).
  // Redrawn only when one did, so a choice being made is not disturbed.
  const shown = JSON.stringify(app.settings)
  void api.settings().then((fresh) => {
    applySettings(fresh)
    if (JSON.stringify(fresh) !== shown) parts.fill()
  }, () => {})
}

/** The settings screen, the list of sections; `drawn` when a swipe brought its parts in already. */
export async function settingsScreen(back: () => void, drawn?: SettingsParts) {
  settingsBack = back
  if (!app.settings) applySettings(await api.settings())
  showParts(drawn ?? listParts(app.settings!, back))
}

/** One section's screen; Back goes to the list of sections, or to `back`. */
async function sectionScreen(which: Section, back: () => void = () => void settingsScreen(settingsBack)) {
  if (!app.settings) applySettings(await api.settings())
  showParts(sectionParts(which, app.settings!, back))
}

/** The Sync section, where a service is connected, opened from outside the
 *  settings: Back returns there. */
export const syncSettings = (back: () => void) => void sectionScreen('sync', back)

/**
 * Whether PswManager fills in passwords in other apps and in browsers (#236),
 * and the button to Android's choice of autofill service: the phone keeps
 * one, chosen there, and PswManager can only offer itself.
 */
function autofillRow(): HTMLElement {
  const said = el('p', { className: 'muted' }, 'Checking…')
  const choose = button('Choose the autofill service', 'Android’s list of autofill services', () =>
    void api.chooseAutofill().catch((e) => snack(String(e))), 'wide')
  void api.autofillStatus().then((status) => {
    autofill = status
    const { supported, enabled } = status
    choose.hidden = !supported
    said.textContent = !supported
      ? 'This phone does not autofill.'
      : enabled
        ? 'PswManager fills in passwords in apps and browsers. Chrome does so only with “Autofill using another service” on in its settings.'
        : 'PswManager does not fill in passwords yet: choose it as the phone’s autofill service.'
  }, (e) => (said.textContent = String(e)))
  return el('div', {}, said, choose)
}

/** Settings › Modules (#412), as both apps behave (`modules-settings.ts`):
 *  the phone adds the autofill categories. `changed` reads the modules again. */
function modulesSection(modules: Module[], changed: () => void): Node[] {
  const turn = (m: Module) => (on: boolean) => void save('disabledModules', turned(app.settings?.disabledModules ?? [], m, on)).then(changed)
  return moduleGroups(modules, true).flatMap((group) => [
    el('h2', {}, group.title), el('p', { className: 'muted' }, group.about), ...group.modules.map((m) => moduleSwitch(m, turn(m))),
  ])
}

/** One module's switch, `changed` with its new state. */
function moduleSwitch(m: Module, changed: (on: boolean) => void) {
  const box = el('input', { type: 'checkbox', checked: m.enabled, disabled: !switchable(m) })
  box.addEventListener('change', () => changed(box.checked))
  return el('label', { className: 'setting' }, el('span', {}, m.label, el('small', {}, moduleHint(m))), box)
}

/** A section of the phone's own settings (Database and Modules are [databaseSection] and [modulesSection]). */
function sectionNodes(which: Exclude<Section, 'database' | 'modules'>, s: Settings, redraw: () => void): Node[] {
  switch (which) {
    case 'locking':
      return [
        el('h2', {}, 'Locking'),
        choice('In the background', 'Locks this long after the app goes away', 'lockInBackground', s.lockInBackground, [[0, 'At once'], [30, '30 s'], [60, '1 min'], [300, '5 min'], [null, 'Never']]),
        toggle('When the screen turns off', 'Locks at once', 'lockOnScreenOff', s.lockOnScreenOff),
        choice('Without a touch', 'While the app is in front', 'lockAfterMinutes', s.lockAfterMinutes, minutes('Never')),
        el('h2', {}, 'Unlock'),
        toggle('Unlock with fingerprint', 'The fingerprint button on the unlock screen; set up at the next unlock with the password. Off deletes the stored key', 'biometricUnlock', s.biometricUnlock),
        choice('Master password', 'Asked for again after', 'passwordEveryDays', s.passwordEveryDays, [1, 3, 7, 14, 30, 60, 90].map((d) => [d, d === 1 ? '1 day' : `${d} days`] as [number, string])),
      ]
    case 'autofill':
      return [autofillRow()]
    case 'privacy':
      return [
        toggle('Allow screenshots', 'Screenshots and screen recording show PswManager, and so does the recent-apps preview', 'allowScreenshots', s.allowScreenshots),
        choice('Clear after copying', 'The clipboard, only if it still holds the copied value', 'clearClipboard', s.clearClipboard, [5, 10, 20, 30, 60, 120].map((n) => [n, `${n} s`] as [number, string])),
      ]
    case 'appearance':
      return [
        choice('Theme', 'Light or dark, or as the phone is set', 'theme', s.theme, [['system', 'As the phone'], ['light', 'Light'], ['dark', 'Dark']]),
        toggle('Download site icons', 'From each site itself, never through a third party', 'downloadIcons', s.downloadIcons),
        toggle('Swipes on the list', 'To the right: groups and tags; to the left: settings', 'swipes', s.swipes),
      ]
    case 'sync':
      return [
        ...servicesSection(redraw, choice('Check for changes', 'While the app is in front and unlocked', 'syncEveryMinutes', s.syncEveryMinutes, minutes('Off'))),
        el('p', { className: 'muted' }, 'To use another database, lock this one and choose “Use another database…”: its files stay where they are.'),
      ]
    case 'about':
      return [
        el('p', {}, `PswManager for Android, version ${s.version}`),
        el('p', { className: 'muted' }, 'The database is a KeePass file (KDBX 4.1).'),
        button('GitHub repository', 'Open the GitHub repository in the browser', () => void api.openRepository().catch((e) => snack(String(e))), 'link'),
      ]
  }
}
