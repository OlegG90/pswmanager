import { el } from './dom'

/** A WebDAV folder's address and login, as both apps ask for them. */
export interface WebDavFields {
  address: HTMLInputElement
  user: HTMLInputElement
  password: HTMLInputElement
  /** The labelled fields and the plain-http warning, in order. */
  body: HTMLElement[]
}

/** The fields of the connect form, starting from the address and user name
 *  kept. Plain http goes only to a server at home, so the form says the
 *  password then travels in the clear. */
export function webdavFields(kept?: { address: string; user: string } | null): WebDavFields {
  const field = (label: string, input: HTMLInputElement) => el('label', { className: 'field' }, el('span', {}, label), input)
  const address = el('input', { type: 'url', value: kept?.address ?? '', placeholder: 'https://nas.local:5006/PswManager', spellcheck: false, autocapitalize: 'off' })
  const user = el('input', { value: kept?.user ?? '', autocomplete: 'username', spellcheck: false, autocapitalize: 'off' })
  const password = el('input', { type: 'password', autocomplete: 'current-password' })
  const plain = el('p', { className: 'muted' }, 'Over http:// the password is sent in the clear: use it only on your home network or Tailscale.')
  const showPlain = () => (plain.hidden = !address.value.trim().toLowerCase().startsWith('http://'))
  address.addEventListener('input', showPlain)
  showPlain()
  return { address, user, password, body: [field('Address', address), field('User name', user), field('Password', password), plain] }
}
