import { api, type Cloud, type Status } from './api'
import { button, busyButton, el, enterPresses, errorLine } from './dom'
import { askText, beforeExtension, choose } from './modal'
import { createDatabase } from './new-database'
import { signInTo } from './sync-setup'

type Source = 'new' | 'local' | 'folder' | Cloud

const SOURCES: [Source, string, string][] = [
  ['new', 'Create a new database', 'An empty KeePass file where you choose, with a master password and / or a key file.'],
  ['local', 'Open a local file', 'A .kdbx on this PC, a USB drive, or a folder another program syncs.'],
  ['folder', 'Open from a folder', 'A file on a LAN share such as a NAS: copied to a file on this PC that PswManager keeps in step with it.'],
  ['dropbox', 'Open from Dropbox', 'Sign in; pick a file in Apps/PswManager Sync. It is copied to a file on this PC that stays in step with it.'],
  ['google', 'Open from Google Drive', 'Sign in; pick a file in the PswManager folder of your Drive. PswManager sees only the files it put there.'],
  ['onedrive', 'Open from OneDrive', 'Sign in; pick a file in Apps/PswManager of your OneDrive. It is copied to a file on this PC that stays in step with it.'],
  ['webdav', 'Open from WebDAV', 'Connect to a folder on a WebDAV server such as a NAS; pick a file there. It is copied to a file on this PC that stays in step with it.'],
]

const CLOUDS: Record<Cloud, { name: string; where: string }> = {
  dropbox: { name: 'Dropbox', where: 'the Dropbox app folder' },
  google: { name: 'Google Drive', where: 'the PswManager folder of your Google Drive' },
  onedrive: { name: 'OneDrive', where: 'Apps/PswManager in your OneDrive' },
  webdav: { name: 'WebDAV', where: 'the WebDAV folder' },
}

export interface ChooseOptions {
  /** A database was chosen: the new status. */
  chosen: (status: Status) => void
  /** Back to the unlock screen; only offered when a database is already chosen. */
  back: () => void
}

/** Signs in to a cloud store (or connects to a WebDAV server), then asks
 *  which file to sync with. Giving up on the way signs out again; null when
 *  the user did. */
async function syncWithCloud(cloud: Cloud, waiting: HTMLElement): Promise<Status | null> {
  const { where } = CLOUDS[cloud]
  try {
    const files = await signInTo(cloud, waiting)
    if (!files) {
      await api.cancelCloud(cloud)
      return null
    }
    if (!files.length) {
      throw new Error(`There is no .kdbx file in ${where}: to put a database there, open it and use Settings → Sync → Connect a service`)
    }
    const picked = await choose(`Which database in ${where} should this PC open?`, files.map((file) => file.name))
    if (picked === null) {
      await api.cancelCloud(cloud)
      return null
    }
    const file = files[picked]
    // Opened from the store: the user chooses where its file goes on this PC.
    const local = await api.pickNewFile(file.name)
    if (!local) {
      await api.cancelCloud(cloud)
      return null
    }
    return await api.syncWithCloud(cloud, file, local)
  } catch (e) {
    await api.cancelCloud(cloud)
    throw e
  }
}

/** True when `next` names another database than `before`: a file dialog
 *  closed with Cancel leaves the status as it was. */
const changed = (before: Status, next: Status) =>
  next.database !== before.database || next.syncedWith !== before.syncedWith

/** Fills `container` with the screen that picks where the database lives. */
export function renderChoose(container: HTMLElement, status: Status, options: ChooseOptions) {
  const first = !status.database
  let source: Source = status.syncKind ?? 'local'

  const error = errorLine()
  const waiting = el('p', { className: 'muted', hidden: true })

  const next = busyButton('Continue', 'Continue (Enter)', async () => {
    error.hide()
    const chosen = source === 'new' ? await createDatabase(container)
      : source in CLOUDS ? await syncWithCloud(source as Cloud, waiting)
      : changedOrNull(await (source === 'local' ? api.pickDatabase() : api.syncWithFolder()))
    // Back from the new-database form: this screen again.
    if (source === 'new' && !chosen) return renderChoose(container, status, options)
    if (chosen?.database) options.chosen(chosen)
  }, error.show, 'primary')

  const sources = SOURCES.map(([value, title, hint]) => {
    const radio = el('input', { type: 'radio', name: 'source', value, checked: value === source })
    radio.addEventListener('change', () => (source = value))
    // Enter continues; consumed, so the unlock screen that follows does not see it as a submit.
    enterPresses(next, radio)
    return el('label', { className: 'source' }, radio, el('span', { className: 'dot' }),
      el('span', { className: 'text' }, el('span', { className: 'title' }, title), el('span', { className: 'hint' }, hint)))
  })
  // A store turned off in Settings › Modules is not offered (#412); were it
  // the one chosen, opening a local file is chosen instead. The core refuses
  // one anyway, before any sign-in.
  void api.modules().then((modules) => {
    const off = new Set(modules.filter((m) => m.kind === 'stores' && !m.enabled).map((m) => m.id))
    sources.forEach((label, i) => {
      const value = SOURCES[i][0]
      if (!off.has(value)) return
      label.hidden = true
      if (source === value) {
        source = 'local'
        const local = sources[SOURCES.findIndex(([v]) => v === 'local')].querySelector('input')
        if (local) local.checked = true
      }
    })
  }, () => {})
  const changedOrNull = (next: Status) => (changed(status, next) ? next : null)

  const footer = el('div', { className: 'footer' },
    el('span', { className: 'muted' }, 'No database yet? Create one in KeePassXC, or convert a SafeInCloud export with sic2kdbx.'),
    el('div', { className: 'buttons' }, ...(first ? [] : [button('Back', 'Back (Esc)', options.back)]), next))

  const act = (action: () => Promise<Status>) => async () => {
    try {
      const next = await action()
      if (next.database) options.chosen(next)
      else renderChoose(container, next, options) // the list is empty now
    } catch (e) {
      error.show(String(e))
    }
  }
  const current = status.databases.find((d) => d.file === status.database)
  /** Asks for the file's new name, the part before the extension selected. */
  const rename = async () => {
    if (!current) return
    const { fileName } = current
    const name = await askText(`New name for ${fileName}, in the same folder:`, fileName, 'Rename', beforeExtension(fileName))
    if (name !== null && name.trim() !== current.fileName) await act(() => api.renameDatabaseFile(name))()
  }
  const remove = current
    ? [el('p', { className: 'stop muted' }, `${current.name} is in the list. `,
        button('Rename file…', 'Give its file another name in the same folder; its backups and sync follow', rename),
        button('Remove from the list', 'Forget this database here; its file stays where it is', act(() => api.removeDatabase(current.file))))]
    : []

  container.replaceChildren(
    el('div', { className: 'intro' },
      el('span', { className: 'kicker' }, first ? 'First run' : 'Database'),
      el('h1', {}, first ? 'Choose your database' : 'Add a database'),
      el('p', { className: 'muted' },
        'Each database is a KeePass (KDBX 4) file on this PC; the unlock screen switches between the ones added here. ' +
        'Each is kept in every service connected in Settings → Sync; opening one from a store connects that store.')),
    el('div', { className: 'sources', role: 'radiogroup', ariaLabel: 'Where the database lives' }, ...sources),
    ...remove,
    error.line,
    waiting,
    footer,
  )
  container.querySelector<HTMLInputElement>('input:checked')?.focus()
}
