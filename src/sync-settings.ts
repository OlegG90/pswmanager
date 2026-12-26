import { api, type ServiceStatus, type SyncStatus } from './api'
import { button, busyButton, el } from './dom'
import { agreeToEveryService, chooseAnother, connectService, disconnectService, settle } from './services'
import { signInTo } from './sync-setup'

/** What the services' part of the settings needs of the screen. */
export interface SyncScreen {
  /** The switch of the settings screen. */
  toggle: (label: string, on: boolean, change: (on: boolean) => void) => HTMLElement
  row: (label: string, hint: string, control: HTMLElement) => HTMLElement
  group: (title: string, ...rows: HTMLElement[]) => HTMLElement
  /** Says something in passing, or that something failed. */
  tell: (message: string) => void
}

/**
 * Settings › Sync, but for how often to check: whether the current database
 * syncs, and the connected services with how it stands in each. `show` draws
 * it again with a newer status.
 */
export function syncServices(screen: SyncScreen, unlocked: boolean) {
  const place = el('div', { className: 'services' })
  /** Shows while a sign-in waits for the browser; kept through redraws. */
  const waiting = el('p', { className: 'muted', hidden: true })
  const fail = (e: unknown) => screen.tell(String(e))
  /** What an action resolves to is told, when it is words; then all is drawn as it is now. */
  const run = (action: () => Promise<unknown>) => async () => {
    try {
      const said = await action()
      if (typeof said === 'string') screen.tell(said)
    } finally {
      await api.syncStatus().then(show, fail)
    }
  }
  const act = (label: string, title: string, of: string, action: () => Promise<unknown>, className = '') => {
    const pressed = busyButton(label, title, run(action), fail, className)
    pressed.setAttribute('aria-label', `${label} ${of}`.trim())
    return pressed
  }

  function serviceRow(s: ServiceStatus, status: SyncStatus): HTMLElement {
    const { service, title, needs } = s
    const about = { title, syncName: status.syncName ?? '' }
    const decide = needs === 'key' || needs === 'decision'
    return el('div', { className: 'setting service' },
      el('span', { className: `standing ${s.standing}` }),
      el('div', {}, el('span', {}, s.name), el('span', { className: `hint ${s.standing}` }, s.text)),
      el('span', { className: 'sync-control' },
        ...(needs === 'signIn' && service.kind === 'cloud'
          ? [act('Sign in', `Sign in to ${title} again`, title, async () => (await signInTo(service.cloud, waiting)) && api.syncNow(), 'primary')] : []),
        ...(decide && unlocked
          ? [act(needs === 'key' ? 'Enter key…' : 'Decide…', 'Say what to do with the file there', title, () => settle(api.askAboutService(service), about), 'primary')] : []),
        ...(unlocked && !status.syncOff && !decide && needs === null
          ? [act('Choose another file…', `Join this database with a file of another name in ${title}`, title, () => chooseAnother(service, about))] : []),
        act('Disconnect…', `Sync no database with ${title} any more`, title, () => disconnectService(service, title))))
  }

  function show(status: SyncStatus) {
    const focused = place.contains(document.activeElement) ? document.activeElement?.getAttribute('aria-label') : null
    const { services, syncName, syncOff } = status
    const database = syncName === null ? [] : [screen.group('This database',
      screen.row('Sync this database', syncOff ? `${syncName}: its files in the services stay as they are` : `${syncName}, under this name in every service`,
        screen.toggle('Sync this database', !syncOff, (on) => void run(() => api.setDatabaseSync(on))().catch(fail))))]
    place.replaceChildren(
      el('p', { className: 'muted' }, 'Every database is kept in every service connected here.'),
      ...(status.agreed ? [] : [screen.row('Databases sync with one service each until you start', 'See first which one goes where',
        act('Start…', 'See which database goes to which service', '', agreeToEveryService, 'primary'))]),
      ...database,
      screen.group('Services',
        ...(services.length ? services.map((s) => serviceRow(s, status)) : [el('p', { className: 'muted' }, 'None yet: the databases are only on this PC.')]),
        waiting,
        el('div', { className: 'service-actions' },
          act('Connect a service…', 'A cloud, a WebDAV server or a folder', '', () => connectService(services.map((s) => s.service), waiting)),
          button('Sync now', 'Sync with every service', () => void api.syncNow().catch(fail)))))
    if (focused) [...place.querySelectorAll<HTMLElement>('[aria-label]')].find((e) => e.getAttribute('aria-label') === focused)?.focus()
  }

  return { place, show }
}
