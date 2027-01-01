import { listen } from '@tauri-apps/api/event'
import { busyButton, button, el, enterPresses, errorLine } from '../../../../src/dom'
import { webdavFields } from '../../../../src/webdav-form'
import { api, type Cloud, type CloudFile, type SignedIn, type Synced, type SyncOverview } from './api'
import { listScreen } from './list'
import { app, backBar, iconButton, screens, sheet, show, snack } from './page'
import { keyFileChooser, phoneDatabase, phoneFolder } from './phone-files'

// The page's side of sync: signing in to a store, Sync now, pull to sync, the
// database's file or copy on the phone, and the key another device changed
// that file to. The services are services.ts's.

/** What to do when a sign-in ends (event `signed-in`). */
let onSignedIn = (_signedIn: SignedIn) => {}
void listen<SignedIn>('signed-in', (e) => onSignedIn(e.payload))

/** The stores the phone syncs with, and where the app's files are in each. */
export const STORES: Record<Cloud, { name: string; folder: string }> = {
  dropbox: { name: 'Dropbox', folder: 'Apps / PswManager Sync' },
  onedrive: { name: 'OneDrive', folder: 'Apps / PswManager' },
  google: { name: 'Google Drive', folder: 'PswManager, at the top of the Drive' },
  webdav: { name: 'WebDAV', folder: 'the folder you connected to' },
}
/** The stores in the order they are offered. */
const CLOUDS = Object.keys(STORES) as Cloud[]

/** The stores offered: those not turned off in Settings › Modules (#412).
 *  Before the settings were read, all of them; the backend refuses one that
 *  is off before any sign-in starts. */
export const clouds = (): Cloud[] => CLOUDS.filter((cloud) => !app.settings?.disabledModules.includes(`stores:${cloud}`))

/** Asks for the WebDAV folder's address and login, starting from the ones
 *  kept, and connects: the server must list the folder with them before they
 *  are kept. Fails when the user gives up. */
async function connectWebDav(): Promise<void> {
  const kept = await api.webdavConnection()
  return new Promise((done, fail) => {
    let connected = false
    sheet((close) => {
      const { address, user, password, body } = webdavFields(kept)
      const error = errorLine()
      const connect = busyButton('Connect', 'Connect to the folder', async () => {
        await api.connectWebdav(address.value, user.value, password.value)
        connected = true
        close()
        done()
      }, error.show, 'primary')
      enterPresses(connect, address, user, password)
      return [el('b', {}, 'WebDAV'), el('p', { className: 'muted' }, 'The folder on your WebDAV server (a NAS, say) that holds the databases.'),
        ...body, error.line, connect,
        button('Cancel', 'Cancel', close, 'link')]
    }, () => connected || fail('Not connected to the WebDAV server'))
  })
}

/** Signs in to `cloud` in the browser, then waits for it to come back; a
 *  WebDAV server asks for its address and login instead. A sign-in started
 *  again gives up on the one before. */
export function signIn(cloud: Cloud): Promise<void> {
  if (cloud === 'webdav') return connectWebDav()
  onSignedIn({ error: 'A new sign-in was started' })
  return new Promise((done, fail) => {
    onSignedIn = (signedIn) => {
      onSignedIn = () => {}
      if (signedIn.error) fail(signedIn.error)
      else done()
    }
    api.signIn(cloud).catch(fail)
  })
}

/** The databases in `cloud`'s app folder, signing in first when the store asks. */
export async function filesIn(cloud: Cloud): Promise<CloudFile[]> {
  try {
    return await api.cloudFiles(cloud)
  } catch {
    await signIn(cloud)
    return api.cloudFiles(cloud)
  }
}

/** Picks the folder for the visible copy and writes it there. */
export async function chooseCopyFolder() {
  try {
    const folder = await phoneFolder('The folder for the copy on this phone')
    if (!folder) return
    app.database = (await api.setCopyFolder(folder)).database
    snack(app.database?.file ? `The database is kept in ${folder.name}` : `The copy is kept in ${folder.name}`)
  } catch (e) {
    snack(String(e))
  }
}

/** Chooses the database's own file on this phone again: Android took the
 *  access back, or the file was moved. The sync it starts says how it went. */
export async function chooseFileAgain() {
  try {
    const status = await phoneDatabase('Where the database’s file is', api.chooseFileAgainAt, api.chooseFileAgain)
    if (!status) return
    app.database = status.database
    app.syncLine = 'Syncing…'
    app.syncProblem = false
    snack(`Syncing with ${status.database?.file}…`)
  } catch (e) {
    snack(String(e))
  }
}

/** The toolbar's Sync now; without a service it opens where one is connected (`setUp`). */
export function syncButton(started: () => void, setUp: () => void) {
  if (!app.linked()) return iconButton('sync', 'Set up sync', setUp)
  return iconButton('sync', 'Sync now', () => {
    started()
    void api.syncNow()
  })
}

/** How far the list is pulled down to sync (px). */
const PULL = 80

/** Pulling the list down from its top syncs, with a service connected; a line
 *  coming in over the list says so meanwhile. */
export function pullToSync(scroll: HTMLElement, started: () => void) {
  const hint = el('div', { className: 'pull-hint', hidden: true, ariaHidden: 'true' })
  scroll.prepend(hint)
  let from: { x: number; y: number } | null = null
  /** How far down the finger is; 0 for a sideways swipe, or once the list has scrolled. */
  const pulled = ({ clientX, clientY }: Touch) => {
    if (!from || scroll.scrollTop > 0) return 0
    const down = clientY - from.y
    return down > Math.abs(clientX - from.x) ? down : 0
  }
  const end = () => {
    from = null
    hint.hidden = true
  }
  scroll.addEventListener('touchstart', (e) => {
    end()
    const { clientX: x, clientY: y } = e.touches[0]
    if (e.touches.length === 1 && app.linked() && scroll.scrollTop === 0) from = { x, y }
  }, { passive: true })
  scroll.addEventListener('touchmove', (e) => {
    const down = pulled(e.touches[0])
    hint.hidden = !down
    hint.style.height = `${Math.min(down, PULL) / 2}px`
    hint.textContent = down > PULL ? 'Release to sync' : 'Pull down to sync'
    hint.classList.toggle('ready', down > PULL)
  }, { passive: true })
  scroll.addEventListener('touchend', (e) => {
    const sync = pulled(e.changedTouches[0]) > PULL
    end()
    if (!sync) return
    started()
    void api.syncNow()
  })
  scroll.addEventListener('touchcancel', end)
}

/** What a sync did: kept, then the screen shown answers it. */
export function applySync(synced: Synced & Partial<SyncOverview>) {
  app.synced(synced)
  screens.runSynced(synced)
}

/** The key another device changed the database's own file to (#193): the file is
 *  synced with it; once it opens, the phone unlocks with it. As on Windows. */
export async function otherKeyScreen() {
  // Which key file the phone uses, as it is now.
  app.database = (await api.status()).database
  const error = errorLine()
  const password = el('input', { type: 'password', autocomplete: 'current-password', placeholder: 'The new master password', className: 'field' })
  error.hideOnInput(password)
  const keyFile = keyFileChooser((e) => error.show(e))
  const notNow = () => {
    password.value = ''
    void api.listing().then(listScreen)
  }
  const use = busyButton('Use this key', 'Sync with the file using this key', async () => {
    const status = await api.enterOtherKey(password.value, keyFile.value())
    password.value = ''
    app.database = status.database
    app.otherKey = false
    snack('The new key is in use')
    listScreen(await api.listing())
  }, (e) => error.show(e.replace(/^Error: /, '')), 'primary')
  enterPresses(use, password)
  show([
    backBar('New key', notNow),
    el('p', {}, 'Another device changed the master password or key file. Enter the new one to sync again. Until then this phone works with its own copy, and its changes do not go up.'),
    password,
    el('h2', {}, 'Key file'),
    ...keyFile.nodes,
    error.line,
    use,
    button('Not now', 'Keep working with this phone’s copy; the key can be entered later', notNow, 'link'),
  ], notNow)
  password.focus()
}
