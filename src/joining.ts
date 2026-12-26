import type { Question, ServiceAnswer, ServiceFile, Step } from './api'
import { busyButton, el, radioCard } from './dom'
import { beforeExtension, formatDateTime, formatSize } from './entry-text'
import { count } from './vault'

// Joining a database with a service (docs/spec.md, Syncing with every
// connected service), as both apps do it: the order of the questions a file
// met there raises, and what they say. How each is shown is the app's own.

/** What a question's step gave: the next step, or why there is none. */
export type Answered = Step | Error

export const attempt = (next: Promise<Step>): Promise<Answered> => next.catch((e) => new Error(String(e)))

/** The questions as an app shows them; null for not now. */
export interface Questions {
  /** The master password or key file of the file there; `unknown` when the person does not have it. */
  key: (question: Question) => Promise<Answered | 'unknown' | null>
  /** A file whose key nobody knows can only be replaced; `key` to enter one after all. */
  replace: (question: Question) => Promise<Answered | 'key' | null>
  /** What to do with the two databases. */
  decide: (question: Question) => Promise<Answered | null>
  /** Offers to delete the file chosen by hand, no longer needed there; what to tell of it. */
  leftover: (name: string, syncName: string, service: string) => Promise<string>
  /** Where the copy of a file that gave way is, for the person. */
  kept: (path: string) => string
}

/** The copy a file that gives way is kept as, as it will be named. */
export const copyName = (question: Question) =>
  `${question.ours.name.slice(0, beforeExtension(question.ours.name))}.replaced-<date>-<time>.kdbx`

/** When a file was changed. One that is not open has only its date in the service, which is when it was put there. */
export function dateText({ changed, entries }: ServiceFile): string {
  if (!changed) return entries === null ? 'Date not known: it may be newer' : 'Date not known'
  return `${entries === null ? 'File dated' : 'Changed'} ${formatDateTime(changed)}`
}

/** One of the two files, in a card. */
function fileCard(where: string, file: ServiceFile, newer: boolean): HTMLElement {
  return el('div', { className: 'file-card' },
    el('b', {}, where), el('span', {}, file.name),
    el('span', { className: 'hint' }, file.entries === null ? formatSize(file.size) : count(file.entries)),
    el('span', { className: 'hint' }, dateText(file)),
    ...(newer ? [el('span', { className: 'tag' }, 'Newer')] : []))
}

/** The two databases of a question, side by side; `here` is "this PC" or "this phone". */
export const bothFiles = ({ service, ours, theirs, oursIsOlder }: Question, here: string) =>
  el('div', { className: 'file-cards' },
    fileCard(`On ${here}`, ours, oursIsOlder === false), fileCard(`In ${service}`, theirs, oursIsOlder === true))

/** Why the two are asked about. */
export const whyAsked = ({ ours, theirs }: Question) =>
  ours.name.toLowerCase() === theirs.name.toLowerCase()
    ? 'It has the same file name, but it was made separately from yours.'
    : 'It was made separately from yours, or has another password.'

/** The answer suggested: replacing the older one, when that can be told. */
const suggested = ({ oursIsOlder }: Question): ServiceAnswer | null =>
  oursIsOlder === null ? null : oursIsOlder ? 'useTheirs' : 'keepOurs'

/** What the three answers to two databases say, by which one is older (null:
 *  not known); `copy` says where the copy of the one that gives way stays. */
export function answers({ service, oursIsOlder }: Question, here: string, copy: string): { answer: ServiceAnswer; title: string; hint: string }[] {
  const which = (older: boolean) => (oursIsOlder === null ? 'the one' : older ? 'the older one,' : 'the newer one,')
  const replaceTheirs = {
    answer: 'keepOurs' as const,
    title: `Replace ${which(oursIsOlder === false)} in ${service}`,
    hint: `A copy of it stays ${copy}`,
  }
  const replaceOurs = {
    answer: 'useTheirs' as const,
    title: `Replace ${which(oursIsOlder === true)} on ${here}`,
    hint: `The one in ${service} then goes to every service; a copy of this one stays ${copy}`,
  }
  return [
    { answer: 'merge', title: 'Merge both', hint: 'All entries of the two go into one database, in every service' },
    ...(oursIsOlder ? [replaceOurs, replaceTheirs] : [replaceTheirs, replaceOurs]),
  ]
}

/** The answers to two databases to pick from ([answers]), and the button that
 *  does the one picked with `act` and hands on where that got to. */
export function decision(question: Question, here: string, copy: string, act: (id: number, answer: ServiceAnswer) => Promise<Step>, done: (next: Answered) => void) {
  let picked = suggested(question)
  const go = busyButton('Replace', 'Do what is chosen above',
    async () => picked && done(await attempt(act(question.id, picked))), () => {}, 'primary')
  const show = () => {
    go.textContent = picked === 'merge' ? 'Merge' : 'Replace'
    go.disabled = !picked
  }
  const options = answers(question, here, copy).map(({ answer, title, hint }) => {
    const { card, radio } = radioCard('service-answer', answer, answer === picked, title, hint)
    radio.addEventListener('change', () => {
      picked = answer
      show()
    })
    return card
  })
  show()
  return { options: el('div', { className: 'answers', role: 'radiogroup', ariaLabel: 'What to do with the two' }, ...options), go }
}

/**
 * Takes the open database's joining with `service` from its `first` step to
 * its end, asking what each step asks. Resolves to what to tell the person,
 * or null when they put it off. `free` says whether the app may ask now.
 */
export async function settle(first: Promise<Step>, service: { title: string; syncName: string }, ask: Questions, free = () => true): Promise<string | null> {
  let step: Answered = await first
  for (;;) {
    if (step instanceof Error) throw step.message
    if (step.step === 'several') throw step.message
    if (step.step === 'joined') {
      const left = step.leftover && free() ? [await ask.leftover(step.leftover, service.syncName, service.title)] : []
      return [...left, ...step.kept.map(ask.kept)].join(' · ') || `Joined with ${service.title}`
    }
    if (!free()) return null
    const { question }: { question: Question } = step
    const given: Answered | 'unknown' | null = step.step === 'key' ? await ask.key(question) : await ask.decide(question)
    const next: Answered | 'key' | null = given === 'unknown' ? await ask.replace(question) : given
    if (!next) return null
    // `key`: the same question again.
    if (next !== 'key') step = next
  }
}
