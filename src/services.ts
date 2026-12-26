import { api, modulesOn, type Cloud, type Question, type Service, type ServiceAnswer, type ServiceFile, type Step } from './api'
import { busyButton, button, el, enterPresses, errorLine } from './dom'
import { beforeExtension, formatDateTime, formatSize } from './entry-text'
import { keyFileChoice } from './key-fields'
import { choose, dialog } from './modal'
import { signInTo, STORE_CLOUDS } from './sync-setup'

// Services as the person meets them (docs/spec.md, Syncing with every
// connected service): connecting one, and the questions a file met there
// raises. The backend keeps the question and says each next step.

/** What a dialog's step gave: the next step, or why there is none. */
type Answered = Step | Error

const attempt = (next: Promise<Step>): Promise<Answered> => next.catch((e) => new Error(String(e)))

/** The copy a file that gives way is kept as, as it will be named. */
const copyName = (question: Question) =>
  `${question.ours.name.slice(0, beforeExtension(question.ours.name))}.replaced-<date>-<time>.kdbx`

/** One of the two files, in a card. */
function fileCard(where: string, file: ServiceFile, newer: boolean, known: boolean): HTMLElement {
  return el('div', { className: 'file-card' },
    el('b', {}, where), el('span', {}, file.name),
    el('span', { className: 'hint' }, file.entries === null ? formatSize(file.size) : file.entries === 1 ? '1 entry' : `${file.entries} entries`),
    el('span', { className: 'hint' }, file.changed ? `Changed ${formatDateTime(file.changed)}` : known ? 'Date not known' : 'Date not known: it may be newer'),
    ...(newer ? [el('span', { className: 'tag' }, 'Newer')] : []))
}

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
function askReplace(question: Question): Promise<'replace' | 'key' | null> {
  const { service, ours, theirs } = question
  return dialog<'replace' | 'key' | null>(`The file in ${service} cannot be opened`, null, (answer) => ({
    body: [
      el('p', {}, 'Without its password it cannot be merged or used here. You can only replace it.'),
      el('div', { className: 'file-cards' }, fileCard('On this PC', ours, false, true), fileCard(`In ${service}`, theirs, false, false)),
      el('p', { className: 'muted' }, `A copy of the file from ${service} stays on this PC: ${copyName(question)}`),
    ],
    buttons: [
      button(`Replace the file in ${service}`, 'This database goes there instead', () => answer('replace'), 'danger aside'),
      button('Enter key…', 'Enter its master password or key file', () => answer('key')),
    ],
  }), 'Not now', 'form titled')
}

/** What the three answers to two databases say, by which one is older (null: not known). */
export function answers(question: Question): { answer: ServiceAnswer; title: string; hint: string }[] {
  const { service, oursIsOlder } = question
  const which = (older: boolean) => (oursIsOlder === null ? 'the one' : older ? 'the older one,' : 'the newer one,')
  const replaceTheirs = {
    answer: 'keepOurs' as const,
    title: `Replace ${which(oursIsOlder === false)} in ${service}`,
    hint: `A copy of it stays on this PC: ${copyName(question)}`,
  }
  const replaceOurs = {
    answer: 'useTheirs' as const,
    title: `Replace ${which(oursIsOlder === true)} on this PC`,
    hint: `The one in ${service} then goes to every service; a copy stays: ${copyName(question)}`,
  }
  return [
    { answer: 'merge', title: 'Merge both', hint: 'All entries of the two go into one database, in every service' },
    ...(oursIsOlder ? [replaceOurs, replaceTheirs] : [replaceTheirs, replaceOurs]),
  ]
}

/** What to do with the two databases; the older one's replacing is suggested, when that can be told. */
function askDecision(question: Question): Promise<Answered | null> {
  const { service, ours, theirs, oursIsOlder } = question
  let picked: ServiceAnswer | null = oursIsOlder === null ? null : oursIsOlder ? 'useTheirs' : 'keepOurs'
  return dialog<Answered | null>(`Another database is in ${service}`, null, (answer) => {
    const go = busyButton('Replace', 'Do what is chosen above',
      async () => picked && answer(await attempt(api.answerService(question.id, picked))), () => {}, 'primary')
    const show = () => {
      go.textContent = picked === 'merge' ? 'Merge' : 'Replace'
      go.disabled = !picked
    }
    const options = answers(question).map(({ answer: value, title, hint }) => {
      const radio = el('input', { type: 'radio', name: 'service-answer', value, checked: value === picked })
      radio.addEventListener('change', () => {
        picked = value
        show()
      })
      return el('label', { className: 'source' }, radio, el('span', { className: 'dot' }),
        el('span', { className: 'text' }, el('span', { className: 'title' }, title), el('span', { className: 'hint' }, hint)))
    })
    show()
    return {
      body: [
        el('p', {}, ours.name.toLowerCase() === theirs.name.toLowerCase()
          ? 'It has the same file name, but it was made separately from yours.'
          : 'It was made separately from yours, or has another password.'),
        el('div', { className: 'file-cards' },
          fileCard('On this PC', ours, oursIsOlder === false, true), fileCard(`In ${service}`, theirs, oursIsOlder === true, true)),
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

/**
 * Takes the open database's joining with `service` from its `first` step to
 * its end, asking what each step asks. Resolves to what to tell the person,
 * or null when they put it off. `free` says whether the window may ask now;
 * `chosen` joins the file chosen by hand, when the first steps were about the
 * one of the database's own name.
 */
export async function settle(first: Promise<Step>, service: { title: string; syncName: string }, free = () => true, chosen?: () => Promise<Step>): Promise<string | null> {
  let step: Answered = await first
  const kept: string[] = []
  for (;;) {
    if (step instanceof Error) throw step.message
    switch (step.step) {
      case 'several':
        throw step.message
      case 'joined': {
        if (step.kept) kept.push(`A copy of the file that gave way is kept: ${step.kept}`)
        if (!step.leftover && chosen) {
          step = await attempt(chosen())
          chosen = undefined
          break
        }
        const left = step.leftover ? [await askLeftover(step.leftover, service.syncName, service.title)] : []
        return [...left, ...kept].join(' · ') || `Joined with ${service.title}`
      }
      case 'key': {
        if (!free()) return null
        const given = await askKey(step.question)
        if (!given) return null
        if (given !== 'unknown') {
          step = given
          break
        }
        const rest = await askReplace(step.question)
        if (!rest) return null
        if (rest === 'replace') step = await attempt(api.answerService(step.question.id, 'keepOurs'))
        break
      }
      case 'database': {
        if (!free()) return null
        const answered = await askDecision(step.question)
        if (!answered) return null
        step = answered
        break
      }
    }
  }
}

/** Joins with a file of another name the person picks in `service`; null when they gave up. */
export async function chooseAnother(service: Service, about: { title: string; syncName: string }): Promise<string | null> {
  const files = await api.serviceFiles(service)
  if (!files.length) throw `There is no other .kdbx file for this database in ${about.title}`
  const picked = await choose(`Join this database with which file in ${about.title}? The result is kept there as ${about.syncName}.`, files.map((f) => f.name))
  if (picked === null) return null
  const join = () => api.chooseServiceFile(service, files[picked])
  return settle(join(), about, undefined, join)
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
