import type { AutofillStatus, Settings, SyncOverview } from './api'
import type { IconName } from './icons'

// The settings' sections, and what the list of them says of each.

export type Section = 'locking' | 'autofill' | 'sync' | 'database' | 'appearance' | 'privacy' | 'modules' | 'about'

/** The sections, in the list's order. */
export const SECTIONS: { section: Section; label: string; icon: IconName }[] = [
  { section: 'locking', label: 'Locking and unlock', icon: 'lock' },
  { section: 'autofill', label: 'Autofill', icon: 'pencil' },
  { section: 'sync', label: 'Sync', icon: 'sync' },
  { section: 'database', label: 'Database', icon: 'layers' },
  { section: 'appearance', label: 'Appearance', icon: 'eye' },
  { section: 'privacy', label: 'Clipboard and screenshots', icon: 'copy' },
  { section: 'modules', label: 'Modules', icon: 'tools' },
  { section: 'about', label: 'About', icon: 'shieldCheck' },
]

/** What the sections' states are told from; `autofill` null until it is read. */
export interface Standing {
  settings: Settings
  autofill: AutofillStatus | null
  overview: SyncOverview | null
  syncLine: string
  syncProblem: boolean
}

/** A section's state in a few words; `bad` when the person has something to do there. */
export interface SectionState {
  text: string
  bad?: boolean
}

const away = (seconds: number | null) =>
  seconds === null ? 'Stays open when away' : seconds === 0 ? 'At once when away' : `After ${seconds < 60 ? `${seconds} s` : `${seconds / 60} min`} away`

const onOff = (on: boolean) => (on ? 'on' : 'off')

const THEMES = { system: 'Theme as the phone', light: 'Light theme', dark: 'Dark theme' }

function autofillState(status: AutofillStatus | null): SectionState {
  if (!status) return { text: 'Checking…' }
  if (!status.supported) return { text: 'This phone does not autofill' }
  return status.enabled ? { text: 'On' } : { text: 'Off: choose PswManager in Android', bad: true }
}

function syncState({ overview, syncLine, syncProblem }: Standing): SectionState {
  const services = overview?.services ?? []
  if (services.length && overview?.syncOff) return { text: 'Off for this database' }
  // A problem names its service, or the database's own file, itself; the line
  // is empty once what it told of is gone (a service disconnected, say).
  if (syncProblem && syncLine) return { text: syncLine, bad: true }
  if (!services.length) return { text: 'No service connected' }
  return { text: [services.map((s) => s.title).join(', '), syncLine].filter(Boolean).join(' · ') }
}

/** What the list says under a section's name. */
export function sectionState(section: Section, standing: Standing): SectionState {
  const { settings: s } = standing
  switch (section) {
    case 'locking':
      return { text: `${away(s.lockInBackground)} · fingerprint ${onOff(s.biometricUnlock)}` }
    case 'autofill':
      return autofillState(standing.autofill)
    case 'sync':
      return syncState(standing)
    case 'database':
      return { text: 'Key, name, history, encryption' }
    case 'appearance':
      return { text: `${THEMES[s.theme]} · site icons ${onOff(s.downloadIcons)}` }
    case 'privacy':
      return { text: `Clears after ${s.clearClipboard} s · screenshots ${onOff(s.allowScreenshots)}` }
    case 'modules':
      return { text: `Services and autofill categories${s.disabledModules.length ? ` · ${s.disabledModules.length} off` : ''}` }
    case 'about':
      return { text: `Version ${s.version} · source code` }
  }
}
