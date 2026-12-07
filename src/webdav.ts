import { api, type CloudFiles } from './api'
import { busyButton, enterPresses, errorLine } from './dom'
import { dialog } from './modal'
import { webdavFields } from './webdav-form'

/**
 * Asks for the WebDAV folder's address and login, starting from the ones kept,
 * and connects: the server must list the folder with them before they are
 * kept. Resolves to what the folder holds, or `null` when the user gave up.
 */
export async function connectWebDav(): Promise<CloudFiles | null> {
  const kept = await api.webdavConnection()
  return dialog<CloudFiles | null>('The folder on your WebDAV server (a NAS, say) that holds the databases:', null, (answer) => {
    const { address, user, password, body } = webdavFields(kept)
    const error = errorLine()
    for (const input of [address, user, password]) error.hideOnInput(input)
    const connect = busyButton('Connect', 'Connect to the folder (Enter)',
      async () => answer(await api.connectWebdav(address.value, user.value, password.value)), error.show, 'primary')
    enterPresses(connect, address, user, password)
    const disconnect = busyButton('Disconnect', 'Forget the server and its login',
      async () => (await api.disconnectWebdav(), answer(null)), error.show)
    return {
      body: [...body, error.line],
      buttons: kept ? [connect, disconnect] : [connect],
      focus: kept ? password : address,
    }
  }, 'Cancel', 'form')
}
