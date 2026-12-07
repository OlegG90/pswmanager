import { api, type CloudFiles } from './api'
import { busyButton, el, enterPresses, errorLine } from './dom'
import { dialog } from './modal'

/** Plain http goes only to a server at home; the password then travels in the clear. */
const PLAIN_HTTP = 'Over http:// the password is sent in the clear: use it only on your home network or Tailscale.'

/**
 * Asks for the WebDAV folder's address and login, starting from the ones kept,
 * and connects: the server must list the folder with them before they are
 * kept. Resolves to what the folder holds, or `null` when the user gave up.
 */
export async function connectWebDav(): Promise<CloudFiles | null> {
  const kept = await api.webdavConnection()
  return dialog<CloudFiles | null>('The folder on your WebDAV server (a NAS, say) that holds the databases:', null, (answer) => {
    const field = (label: string, input: HTMLInputElement) => el('label', { className: 'field' }, el('span', {}, label), input)
    const address = el('input', { value: kept?.address ?? '', placeholder: 'https://nas.local:5006/PswManager', spellcheck: false })
    const user = el('input', { value: kept?.user ?? '', autocomplete: 'username', spellcheck: false })
    const password = el('input', { type: 'password', autocomplete: 'current-password' })
    const plain = el('p', { className: 'muted' }, PLAIN_HTTP)
    const showPlain = () => (plain.hidden = !address.value.trim().toLowerCase().startsWith('http://'))
    address.addEventListener('input', showPlain)
    showPlain()
    const error = errorLine()
    for (const input of [address, user, password]) error.hideOnInput(input)
    const connect = busyButton('Connect', 'Connect to the folder (Enter)',
      async () => answer(await api.connectWebdav(address.value, user.value, password.value)), error.show, 'primary')
    enterPresses(connect, address, user, password)
    return {
      body: [field('Address', address), field('User name', user), field('Password', password), plain, error.line],
      buttons: [connect],
      focus: kept ? password : address,
    }
  }, 'Cancel', 'form')
}
