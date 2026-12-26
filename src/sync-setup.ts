import { api, type Cloud, type CloudFile } from './api'
import { button } from './dom'
import { connectWebDav } from './webdav'

// Which stores a service can be connected in on this PC, and what each is for
// the commands: labels and hints come from the core (`Module`), so the
// frontend keeps no copy of them (#412). `document` is Android's, not offered here.
export const STORE_CLOUDS: Record<string, Cloud | null> = {
  folder: null,
  dropbox: 'dropbox',
  google: 'google',
  onedrive: 'onedrive',
  webdav: 'webdav',
}
const CLOUD_NAMES: Record<Cloud, string> = { dropbox: 'Dropbox', google: 'Google Drive', onedrive: 'OneDrive', webdav: 'WebDAV' }

/**
 * Signs in to `cloud`, in the browser (`waiting` shows meanwhile) or, for a
 * WebDAV server, with its address and password; resolves to what is there,
 * or null when the user gave up on the form.
 */
export async function signInTo(cloud: Cloud, waiting: HTMLElement): Promise<CloudFile[] | null> {
  if (cloud === 'webdav') return connectWebDav()
  waiting.replaceChildren(`Finish signing in to ${CLOUD_NAMES[cloud]} in the browser… `,
    button('Cancel', 'Stop waiting for the browser', () => api.cancelCloud(cloud)))
  waiting.hidden = false
  return api.signInToCloud(cloud).finally(() => (waiting.hidden = true))
}
