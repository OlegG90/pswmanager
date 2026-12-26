import type { Question, Service, ServiceAnswer, ServiceStatus } from '../../../../src/api'
import { busyButton, button, el, enterPresses, errorLine, radioCard } from '../../../../src/dom'
import { answers, attempt, bothFiles, fileCard, settle, suggested, whyAsked, type Answered, type Questions } from '../../../../src/joining'
import { api } from './api'
import { app, askSheet, screens, sheet, snack } from './page'
import { keyFileChooser } from './phone-files'
import { chooseCopyFolder, chooseFileAgain, clouds, otherKeyScreen, signIn, STORES } from './sync'

// The services the database is kept in (docs/spec-android.md, Syncing with
// every connected service): their rows and sheets, connecting one, and the
// questions a file met there raises, in sheets. The backend keeps the question.

const notNow = (dismiss: () => void) => button('Not now', 'Ask again after the next unlock', dismiss, 'link')

/** The master password or key file of the file there. */
const askKey = ({ id, service, theirs }: Question) => askSheet<Answered | 'unknown' | null>(null, (answer) => {
  const password = el('input', { type: 'password', autocomplete: 'current-password', placeholder: 'Master password of that file', className: 'field' })
  const error = errorLine()
  error.hideOnInput(password)
  const keyFile = keyFileChooser(error.show)
  const next = busyButton('Continue', 'Open the file with this key', async () => {
    const step = await attempt(api.giveServiceKey(id, password.value, keyFile.value()))
    if (step instanceof Error || step.step !== 'key') return answer(step)
    id = step.question.id
    error.show('This master password or key file does not open it either')
  }, error.show, 'primary')
  enterPresses(next, password)
  return [
    el('b', {}, `${theirs.name} in ${service} has another password`),
    el('p', {}, 'If the master password was changed on another device, enter the new one. The database is then merged and the newer password stays.'),
    password, ...keyFile.nodes, error.line, next,
    button("I don't know it…", 'What can be done without it', () => answer('unknown'), 'link'),
    notNow(() => answer(null)),
  ]
})

/** A file whose key nobody knows can only be replaced. */
const askReplace = (question: Question) => askSheet<Answered | 'key' | null>(null, (answer) => {
  const { service, ours, theirs } = question
  return [
    el('b', {}, `The file in ${service} cannot be opened`),
    el('p', {}, 'Without its password it cannot be merged or used here. You can only replace it.'),
    el('div', { className: 'file-cards' }, fileCard('On this phone', ours, false, true), fileCard(`In ${service}`, theirs, false, false)),
    el('p', { className: 'muted' }, `A copy of the file from ${service} stays in the app.`),
    button('Enter key…', 'Enter its master password or key file', () => answer('key'), 'primary'),
    busyButton(`Replace the file in ${service}`, 'This database goes there instead',
      async () => answer(await attempt(api.answerService(question.id, 'keepOurs'))), () => {}, 'link danger'),
    notNow(() => answer(null)),
  ]
})

/** What to do with the two databases; the older one's replacing is suggested, when that can be told. */
const askDecision = (question: Question) => askSheet<Answered | null>(null, (answer) => {
  let picked: ServiceAnswer | null = suggested(question)
  const go = busyButton('Replace', 'Do what is chosen above',
    async () => picked && answer(await attempt(api.answerService(question.id, picked))), () => {}, 'primary')
  const show = () => {
    go.textContent = picked === 'merge' ? 'Merge' : 'Replace'
    go.disabled = !picked
  }
  const options = answers(question, 'this phone', 'in the app').map(({ answer: value, title, hint }) => {
    const { card, radio } = radioCard('service-answer', value, value === picked, title, hint)
    radio.addEventListener('change', () => {
      picked = value
      show()
    })
    return card
  })
  show()
  return [
    el('b', {}, `Another database is in ${question.service}`),
    el('p', {}, whyAsked(question)),
    bothFiles(question, 'this phone'),
    el('div', { role: 'radiogroup', ariaLabel: 'What to do with the two' }, ...options),
    go, notNow(() => answer(null)),
  ]
})

/** Offers to delete the file chosen by hand, no longer needed there. */
async function askLeftover(name: string, syncName: string, service: string): Promise<string> {
  const deleted = await askSheet(false, (answer) => {
    const error = errorLine()
    return [
      el('b', {}, `Delete ${name} from ${service}?`),
      el('p', {}, `The database is now ${syncName} there, as in the other services. Another device or app may still use the old file; one that syncs with it would upload it again.`),
      error.line,
      busyButton('Delete it', `Delete ${name} there`, async () => {
        await api.deleteLeftover()
        answer(true)
      }, error.show, 'primary'),
      button('Leave it', `Leave ${name} there`, () => answer(false), 'link'),
    ]
  })
  return deleted ? `${name} is deleted from ${service}` : `${name} is left in ${service}`
}

const questions: Questions = {
  key: askKey,
  replace: askReplace,
  decide: askDecision,
  leftover: askLeftover,
  kept: () => 'A copy of the file that gave way stays in the app',
}

/** Takes the database's joining with a service to its end, unless another
 *  screen comes meanwhile (it locked, say). */
function join(s: ServiceStatus, first: ReturnType<typeof api.askAboutService>): Promise<string | null> {
  const here = screens.current
  return settle(first, { title: s.title, syncName: app.overview?.syncName ?? '' }, questions, () => app.unlocked && screens.current === here)
}

/** The screen a question is on: a new one took its sheet away. */
let askingOn = -1

/** Asks by itself about the files met in services that wait for the person,
 *  each once per unlock, while nothing else is open over the list. */
export async function askAboutServices() {
  const here = screens.current
  if (askingOn === here) return
  askingOn = here
  while (screens.current === here && screens.idle) {
    const next = app.nextToAsk()
    if (!next) break
    try {
      const said = await join(next, api.askAboutService(next.service))
      if (said) snack(said)
    } catch (e) {
      if (app.unlocked) snack(String(e))
    }
  }
  if (askingOn === here) askingOn = -1
}

/**
 * The one-time question after the update: which services the database goes to
 * from now on. True once the person agreed, or when there is nothing to agree
 * to; false for later.
 */
export async function agreeToEveryService(): Promise<boolean> {
  const plan = await api.everyServicePlan()
  if (!plan.length) return true
  return askSheet(false, (answer) => {
    const error = errorLine()
    return [
      el('b', {}, 'Your database now syncs with every service'),
      ...plan.flatMap((d) => [
        el('p', {}, `${d.database} syncs with ${d.now.join(', ') || 'no service'}. It will also be kept in:`),
        ...d.also.map((title) => el('div', { className: 'setting' }, title)),
      ]),
      error.line,
      busyButton('Start', 'Keep the database in every service', async () => {
        await api.startEveryService()
        answer(true)
      }, error.show, 'primary'),
      button('Later', 'Ask again after the next unlock', () => answer(false), 'link'),
    ]
  })
}

/** Connects a service the person picks and signs in to; `done` once it is. */
export async function connectService(done: () => void) {
  if (!await agreeToEveryService()) return
  const taken = app.overview?.services.map((s) => (s.service.kind === 'cloud' ? s.service.cloud : null)) ?? []
  // One account in each; a store turned off in Settings › Modules is not offered (#412).
  const offered = clouds().filter((cloud) => !taken.includes(cloud))
  sheet((close) => [
    el('b', {}, 'Connect a service'),
    el('p', { className: 'muted' }, offered.length ? 'The database is kept there too from then on.' : 'Every service turned on in Settings → Modules is connected.'),
    ...offered.map((cloud) => button(STORES[cloud].name, `Connect ${STORES[cloud].name}`, () => {
      close()
      void signIn(cloud).then(() => api.connectService({ kind: 'cloud', cloud })).then((status) => {
        app.database = status.database
        snack(`${STORES[cloud].name} is connected. Syncing…`)
        done()
      }).catch((e) => snack(String(e)))
    }, 'item')),
    button('Cancel', 'Cancel', close, 'link'),
  ])
}

/** Joins with a file of another name the person picks in the service. */
async function chooseAnother(s: ServiceStatus): Promise<string | null> {
  const files = await api.serviceFiles(s.service)
  if (!files.length) throw `There is no other .kdbx file for this database in ${s.title}`
  const picked = await askSheet<number | null>(null, (answer) => [
    el('b', {}, `Join with which file in ${s.title}?`),
    el('p', { className: 'muted' }, `The result is kept there as ${app.overview?.syncName}.`),
    ...files.map((f, i) => button(f.name, `Join with ${f.name}`, () => answer(i), 'item')),
    button('Cancel', 'Cancel', () => answer(null), 'link'),
  ])
  return picked === null ? null : join(s, api.chooseServiceFile(s.service, files[picked]))
}

/** Disconnects a service, after asking; null when the person kept it. */
async function disconnect({ service, title }: ServiceStatus): Promise<string | null> {
  const behind = await api.disconnectPreview(service)
  const last = app.overview?.services.length === 1 && !app.database?.file
  const after = !last ? ''
    : app.database?.copyFolder
      ? ` From then on it syncs with its copy in ${app.database.copyFolder}, like a local file.`
      : ' There is no copy on this phone: the database stays inside the app only.'
  const sure = await askSheet(false, (answer) => [
    el('b', {}, `Disconnect ${title}?`),
    el('p', {}, `${behind.length ? 'Changes made here are not there yet. ' : ''}The database no longer syncs with it. The file there stays as it is.${after}`),
    button('Disconnect', `Forget ${title} on this phone`, () => answer(true), 'primary'),
    button('Cancel', 'Cancel', () => answer(false), 'link'),
  ])
  if (!sure) return null
  app.database = (await api.disconnectService(service)).database
  app.syncLine = ''
  return `${title} is disconnected`
}

/** A service's sheet: how the database stands there, and what can be done;
 *  `done` once something was. */
function serviceSheet(s: ServiceStatus, done: () => void) {
  const { service, title, needs } = s
  sheet((close) => {
    /** Says what the action resolves to, when it is words. */
    const act = (label: string, hint: string, action: () => Promise<unknown>, className = 'item') => button(label, hint, () => {
      close()
      void action().then((said) => typeof said === 'string' && snack(said), (e) => snack(String(e))).finally(done)
    }, className)
    const signInAnd = (label: string, hint: string, className?: string) =>
      service.kind === 'cloud' ? [act(label, hint, () => signIn(service.cloud).then(api.syncNow), className)] : []
    return [
      el('b', {}, s.name),
      el('p', { className: `hint ${s.standing}` }, s.text),
      ...(needs === 'signIn' ? signInAnd('Sign in', `Sign in to ${title} again`, 'primary') : []),
      ...(needs === 'key' || needs === 'decision'
        ? [act(needs === 'key' ? 'Enter key…' : 'Decide…', 'Say what to do with the file there', () => join(s, api.askAboutService(service)), 'primary')] : []),
      ...(s.joinable && needs === null
        ? [act('Choose another file…', `Join this database with a file of another name in ${title}`, () => chooseAnother(s))] : []),
      ...(service.kind === 'cloud' && service.cloud === 'webdav' && needs !== 'signIn'
        ? signInAnd('Another folder or login…', 'Change the WebDAV server, its folder or the login') : []),
      act('Disconnect…', `Sync no longer with ${title}`, () => disconnect(s)),
      button('Close', 'Close', close, 'link'),
    ]
  })
}

/** A row that opens something: its name, what it says under it, and its state's dot. */
function row(name: string, hint: string, open: (() => void) | null, standing = '') {
  const parts = [
    ...(standing ? [el('span', { className: `standing ${standing}` })] : []),
    el('span', { className: 'text' }, name, el('small', { className: standing }, hint)),
    ...(open ? [el('span', {}, '›')] : []),
  ]
  return open ? el('button', { type: 'button', className: 'setting row', onclick: open }, ...parts) : el('div', { className: 'setting row' }, ...parts)
}

/** The services with how the database stands in each; a row opens the
 *  service's sheet (`all` of them, or those that wait for the person). */
const serviceRows = (all: boolean, done: () => void) =>
  (app.overview?.services ?? []).map((s) => row(s.title, s.text, all || s.needs ? () => serviceSheet(s, done) : null, s.standing))

/** The database's own file on this phone, to choose again when it was moved,
 *  or its copy, to put into another folder. */
function phoneRow(done: () => void): Node[] {
  if (!app.database) return []
  const { file, copyFolder } = app.database
  if (file) return [row('File on this phone', file, () => void chooseFileAgain().then(done))]
  return [row('Copy on this phone', copyFolder ?? 'None: choose a folder for it', () => void chooseCopyFolder().then(done))]
}

/** Settings › Sync, but for how often to check; `redraw` shows it again. */
export function servicesTab(redraw: () => void, check: Node): Node[] {
  const again = () => void api.syncStatus().then((overview) => ((app.overview = overview), redraw()), (e) => snack(String(e)))
  const { overview } = app
  const box = el('input', { type: 'checkbox', checked: !overview?.syncOff })
  box.addEventListener('change', () => void api.setDatabaseSync(box.checked).then((status) => {
    app.database = status.database
    app.syncLine = ''
  }, (e) => snack(String(e))).finally(again))
  return [
    el('h2', {}, 'Services'),
    ...(overview?.services.length ? serviceRows(true, again) : [el('p', { className: 'muted' }, 'None yet: the database is only on this phone.')]),
    button('Connect a service…', 'A cloud or a WebDAV server', () => void connectService(again).catch((e) => snack(String(e))), 'wide'),
    ...(app.linked() ? [button('Sync now', 'Sync with every service', () => void api.syncNow().then(() => snack('Syncing…')), 'primary')] : []),
    el('h2', {}, 'This database'),
    el('label', { className: 'setting' }, el('span', {}, 'Sync this database',
      el('small', {}, overview?.syncOff ? 'Its files in the services stay as they are' : `${overview?.syncName ?? 'It'} in every service`)), box),
    ...phoneRow(again),
    check,
  ]
}

/** The status line's sheet: what the last sync did in each service, and Sync now. */
export function syncSheet() {
  const refresh = () => void api.syncStatus().then((overview) => (app.overview = overview), () => {})
  sheet((close) => {
    // What a row opens takes the sheet's place.
    const closing = (nodes: Node[]) => nodes.map((node) => (node.addEventListener('click', () => node instanceof HTMLButtonElement && close(), { capture: true }), node))
    return [
      el('b', {}, app.syncLine || 'Not synced yet'),
      ...closing(serviceRows(false, refresh)),
      ...closing(phoneRow(refresh)),
      ...(app.copyProblem && app.copyProblem !== app.syncLine ? [el('p', { className: 'error' }, app.copyProblem)] : []),
      ...(app.fileProblem ? [button('Choose the file again…', 'When it was moved, or PswManager lost access to it', () => (close(), void chooseFileAgain()))] : []),
      ...(app.otherKey ? [button('Enter the new key…', 'The master password and / or key file another device changed it to', () => (close(), void otherKeyScreen()), 'primary')] : []),
      ...(app.linked()
        ? [button('Sync now', 'Sync with every service', () => {
            close()
            void api.syncNow()
          }, 'primary')]
        : []),
    ]
  })
}
