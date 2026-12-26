import { api, modulesOn, type Cloud, type Question, type Service, type ServiceAnswer, type Step } from './api'
import { busyButton, button, el, enterPresses, errorLine, radioCard } from './dom'
import { answers, attempt, bothFiles, copyName, fileCard, settle as settleWith, suggested, whyAsked, type Answered, type Questions } from './joining'
import { keyFileChoice } from './key-fields'
import { choose, dialog } from './modal'
import { signInTo, STORE_CLOUDS } from './sync-setup'

// Services as the person meets them (docs/spec.md, Syncing with every
// connected service): connecting one, and the questions a file met there
// raises. The backend keeps the question and says each next step.

/** The master password or key file of the file there; null for not now. */
async function askKey({ id, service, theirs }: Question): Promise<Answered | 'unknown' | null> {
  const password = el('input', { type: 'password', ariaLabel: 'Master password of that file' })
  const error = errorLine()
  error.hideOnInput(password)
  const keyFile = keyFileChoice(null, error.show)
  const given = await dialog<Answered | 'unknown' | null>(`${theirs.name} in ${service} has another password`, null, (answer) => {
    const next = busyButton('Continue', 'Open the file with this key', async () => {
      const step = await attempt(api.giveServiceKey(id, password.value, keyFile.value()))
      if (step instanceof Error || step.step !== 'key') return answer(step)
      id = step.question.id
      error.show('This master password or key file does not open it either')
    }, error.show, 'primary')
    enterPresses(next, password)
    return {
      body: [
        el('p', {}, 'If the master password was changed on another device, enter the new one. The database is then merged and the newer password stays.'),
        el('label', { className: 'field' }, el('span', {}, 'Master password of that file'), password), keyFile.row, error.line,
      ],
      buttons: [button("I don't know it…", 'What can be done without it', () => answer('unknown'), 'aside'), next],
      focus: password,
    }
  }, 'Not now', 'form titled')
  password.value = ''
  return given
}

/** A file whose key nobody knows can only be replaced. */
function askReplace(question: Question): Promise<Answered | 'key' | null> {
  const { service, ours, theirs } = question
  return dialog<Answered | 'key' | null>(`The file in ${service} cannot be opened`, null, (answer) => ({
    body: [
      el('p', {}, 'Without its password it cannot be merged or used here. You can only replace it.'),
      el('div', { className: 'file-cards' }, fileCard('On this PC', ours, false, true), fileCard(`In ${service}`, theirs, false, false)),
      el('p', { className: 'muted' }, `A copy of the file from ${service} stays on this PC: ${copyName(question)}`),
    ],
    buttons: [
      busyButton(`Replace the file in ${service}`, 'This database goes there instead',
        async () => answer(await attempt(api.answerService(question.id, 'keepOurs'))), () => {}, 'danger aside'),
      button('Enter key…', 'Enter its master password or key file', () => answer('key')),
    ],
  }), 'Not now', 'form titled')
}

/** What to do with the two databases; the older one's replacing is suggested, when that can be told. */
function askDecision(question: Question): Promise<Answered | null> {
  let picked: ServiceAnswer | null = suggested(question)
  return dialog<Answered | null>(`Another database is in ${question.service}`, null, (answer) => {
    const go = busyButton('Replace', 'Do what is chosen above',
      async () => picked && answer(await attempt(api.answerService(question.id, picked))), () => {}, 'primary')
    const show = () => {
      go.textContent = picked === 'merge' ? 'Merge' : 'Replace'
      go.disabled = !picked
    }
    const options = answers(question, 'this PC', `on this PC: ${copyName(question)}`).map(({ answer: value, title, hint }) => {
      const { card, radio } = radioCard('service-answer', value, value === picked, title, hint)
      radio.addEventListener('change', () => {
        picked = value
        show()
      })
      return card
    })
    show()
    return {
      body: [
        el('p', {}, whyAsked(question)),
        bothFiles(question, 'this PC'),
        el('div', { className: 'answers', role: 'radiogroup', ariaLabel: 'What to do with the two' }, ...options),
      ],
      buttons: [go],
    }
  }, 'Not now', 'form titled')
}

/** Offers to delete the file chosen by hand, no longer needed there. */
async function askLeftover(name: string, syncName: string, service: string): Promise<string> {
  const deleted = await dialog(`Delete ${name} from ${service}?`, false, (answer) => {
    const error = errorLine()
    return {
      body: [
        el('p', {}, `The database is now ${syncName} there, as in the other services. Another device or app may still use the old file; ` +
          'one that syncs with it would upload it again.'),
        error.line,
      ],
      buttons: [busyButton('Delete it', `Delete ${name} there`, async () => {
        await api.deleteLeftover()
        answer(true)
      }, error.show, 'danger')],
    }
  }, 'Leave it', 'form titled')
  return deleted ? `${name} is deleted from ${service}` : `${name} is left in ${service}`
}

const questions: Questions = {
  key: askKey,
  replace: askReplace,
  decide: askDecision,
  leftover: askLeftover,
  kept: (path) => `A copy of the file that gave way is kept: ${path}`,
}

/** Takes the open database's joining with `service` to its end, in dialogs ([settleWith]). */
export const settle = (first: Promise<Step>, service: { title: string; syncName: string }, free = () => true) =>
  settleWith(first, service, questions, free)

/** Joins with a file of another name the person picks in `service`; null when they gave up. */
export async function chooseAnother(service: Service, about: { title: string; syncName: string }): Promise<string | null> {
  const files = await api.serviceFiles(service)
  if (!files.length) throw `There is no other .kdbx file for this database in ${about.title}`
  const picked = await choose(`Join this database with which file in ${about.title}? The result is kept there as ${about.syncName}.`, files.map((f) => f.name))
  if (picked === null) return null
  return settle(api.chooseServiceFile(service, files[picked]), about)
}

/**
 * The one-time question after the update: which database goes to which
 * service from now on. True once the person agreed, or when there is nothing
 * to agree to; false for later.
 */
export async function agreeToEveryService(): Promise<boolean> {
  const plan = await api.everyServicePlan()
  if (!plan.length) return true
  const list = (names: string[]) => names.join(', ') || '—'
  const rows = plan.map((d) => el('tr', {}, el('td', {}, d.database), el('td', {}, list(d.now)), el('td', {}, list(d.also))))
  const head = el('tr', {}, ...['Database', 'Syncs now with', 'Will also go to'].map((title) => el('th', {}, title)))
  return dialog('Databases now sync with every service', false, (answer) => {
    const error = errorLine()
    const start = busyButton('Start', 'Keep every database in every service', async () => {
      await api.startEveryService()
      answer(true)
    }, error.show, 'primary')
    return {
      body: [
        el('p', {}, 'Each database used to sync with one service. From now on it is kept in all that are connected:'),
        el('table', { className: 'plan' }, head, ...rows),
        el('p', { className: 'muted' }, 'Each one joins when it is next unlocked. To keep a database out, turn off Sync this database in Settings → Sync.'),
        error.line,
      ],
      buttons: [start],
    }
  }, 'Later', 'form titled')
}

/**
 * Connects a service the person picks: a folder, or a store they sign in to
 * (`waiting` shows while the browser is open). False when they gave up.
 */
export async function connectService(connected: Service[], waiting: HTMLElement): Promise<boolean> {
  if (!await agreeToEveryService()) return false
  // One account for each cloud; a folder is a service of its own each time.
  // A store turned off in Settings › Modules is not offered (#412).
  const taken = new Set(connected.map((s) => (s.kind === 'cloud' ? s.cloud : null)).filter(Boolean))
  const stores = (await modulesOn('stores'))
    .filter((m) => Object.hasOwn(STORE_CLOUDS, m.id) && !taken.has(m.id as Cloud))
    .map((m) => ({ label: m.label, cloud: STORE_CLOUDS[m.id] }))
  const where = await choose('Connect a service. Every database here will be kept there, each when it is next unlocked:', stores.map((s) => s.label))
  if (where === null) return false
  const { cloud } = stores[where]
  if (!cloud) {
    const path = await api.pickFolder()
    if (path === null) return false
    await api.connectService({ kind: 'folder', path })
    return true
  }
  try {
    if (!await signInTo(cloud, waiting)) {
      await api.cancelCloud(cloud)
      return false
    }
    await api.connectService({ kind: 'cloud', cloud })
    return true
  } catch (e) {
    await api.cancelCloud(cloud)
    throw e
  }
}

/** Disconnects a service, after asking; false when the person kept it. */
export async function disconnectService(service: Service, title: string): Promise<boolean> {
  const behind = await api.disconnectPreview(service)
  const lost = behind.length ? `Changes made here are not there yet: ${behind.join(', ')}. ` : ''
  const sure = await dialog(`Disconnect ${title}?`, false, (answer) => ({
    body: [el('p', {}, `${lost}No database syncs with it any more. The files there, and the databases on this PC, stay as they are.`)],
    buttons: [button('Disconnect', `Forget ${title} on this PC`, () => answer(true), 'danger')],
  }), 'Cancel', 'titled')
  if (sure) await api.disconnectService(service)
  return sure
}
