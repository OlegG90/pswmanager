import { el, button } from '../../../../src/dom'
import type { Settings } from './api'
import { appState } from './app-state'
import { svgIcon, type IconName } from './icons'
import { screens as screensOf } from './screens'

// The page every screen draws on: the screen shown, the panels and overlays
// over it, the snackbar, and what the screens share (see app-state.ts).

export const screen = document.querySelector<HTMLElement>('#screen')!
const snackbar = document.querySelector<HTMLElement>('#snackbar')!

/** What the screens share. */
export const app = appState()

/** The screen shown, what it runs and what Back does there. */
export const screens = screensOf()

/** Called by Android's Back: true when the page did something with it. */
;(window as unknown as { pswmBack: () => boolean }).pswmBack = () => screens.back()

/** Shows a screen; `back` is where Back returns from it (none: Back leaves the app). */
export function show(children: Node[], back?: () => void, className = '') {
  screens.show(back)
  // What a message offers to undo belongs to the screen it came up on.
  if (snackbar.querySelector('button')) snackbar.hidden = true
  document.querySelectorAll('.shade, .sheet').forEach((n) => n.remove())
  screen.className = className
  screen.replaceChildren(...children)
  window.scrollTo(0, 0)
}

/** Puts an overlay (a panel, the drawer) on top: Back closes it. Returns its
 *  close; `closed` runs once it is closed, however. */
export function overlay(node: HTMLElement, closed: () => void = () => {}): () => void {
  const close = screens.overlay(() => node.remove(), closed)
  node.addEventListener('click', (e) => e.target === node && close())
  document.body.append(node)
  return close
}

let snackTimer = 0
/** A message at the bottom, for as long as it takes to read: 3 s, a long one (an
 *  error, often) up to 10 s. With `undo`, a button that takes back what it tells
 *  of, for 7 s at least and until another screen comes. */
export function snack(text: string, undo?: () => void) {
  const take = undo && button('Undo', 'Undo', () => {
    snackbar.hidden = true
    undo()
  })
  snackbar.replaceChildren(el('span', {}, text), ...(take ? [take] : []))
  snackbar.hidden = false
  clearTimeout(snackTimer)
  const reading = Math.min(10_000, text.length * 100)
  snackTimer = window.setTimeout(() => (snackbar.hidden = true), Math.max(undo ? 7000 : 3000, reading))
}

/** A panel from the bottom; `fill` gets what closes it. */
export function sheet(fill: (close: () => void) => Node[], closed?: () => void) {
  const shade = el('div', { className: 'sheet' })
  const close = overlay(shade, closed)
  shade.append(el('div', { className: 'panel' }, ...fill(close)))
}

/** A panel that asks something: what was answered, or `dismissed` when it was
 *  closed. A new screen (the database locked, say) leaves it unanswered. */
export function askSheet<T>(dismissed: T, fill: (answer: (given: T) => void) => Node[]): Promise<T> {
  return new Promise((resolve) => {
    let result = dismissed
    sheet((close) => fill((given) => ((result = given), close())), () => resolve(result))
  })
}

/** Asks before `action`, which runs on `yes`. */
export function confirmSheet(question: string, yes: string, action: () => void) {
  sheet((close) => [el('p', {}, question), button(yes, yes, () => (close(), action()), 'primary'), button('Cancel', 'Cancel', close, 'link')])
}

export async function copied(copy: Promise<number>) {
  try {
    snack(`Copied · clears in ${await copy} s`)
  } catch (e) {
    snack(String(e))
  }
}

/** Takes the settings: the theme now, the timings where they are used. */
export function applySettings(fresh: Settings) {
  app.settings = fresh
  if (fresh.theme === 'system') delete document.documentElement.dataset.theme
  else document.documentElement.dataset.theme = fresh.theme
}

/** A toolbar button showing an icon. */
export function iconButton(name: IconName, title: string, onClick: () => void, className = 'icon') {
  const b = button('', title, onClick, className)
  b.setAttribute('aria-label', title)
  b.append(svgIcon(name))
  return b
}

/** A screen's top bar: Back (`label` for a screen reader), then its title. */
export function backBar(title: string, back: () => void, label = 'Back') {
  return el('header', { className: 'bar' }, iconButton('back', label, back), el('h1', {}, title))
}
