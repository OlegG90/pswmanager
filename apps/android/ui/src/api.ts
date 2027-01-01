import { invoke } from '../../../../src/invoke'
import type { Cloud, CloudFile, DatabaseSetting, DatabaseSettings, Encryption, Entry, EntryData, EntryDetail, FileChange, GeneratorOptions, Going, MergePreview, Service, ServiceAnswer, Similar, SimilarCriteria, StagedFile, Step, Strength, SyncOverview, Version, VersionDetail, ExportFormat, Exported, GauthProgress, Module } from '../../../../src/api'

export type { Cloud, CloudFile, Entry, EntryData, EntryDetail, MergePreview, Service, Similar, SyncOverview, Version, VersionDetail, ExportFormat, Exported, GauthProgress }

export interface Database {
  title: string
  description: string
  /** What it syncs with, for people: its own file, and the services it is in. */
  syncedWith: string | null
  /** The file on this phone that is its own, by name; without one it may have a visible copy. */
  file: string | null
  /** Services are connected and it goes to them: there is a sync to start by hand. */
  linked: boolean
  /** The folder its visible copy is in, if one was chosen. */
  copyFolder: string | null
  /** The key file it is unlocked with, by name, if it has one. */
  keyFile: string | null
}

export interface Status {
  database: Database | null
  unlocked: boolean
}

export interface Listing {
  entries: Entry[]
  /** The database's own icons, as `data:` URLs. */
  customIcons: Record<string, string>
  database: { defaultUsername: string }
  /** How many entries are in the groups older imports made (#335). */
  inImportGroups: number
}

/** Something an import could not bring over. */
export interface Skipped {
  /** The item's title in the other app. */
  title: string
  why: string
}

/** An import from a file's next step: done, or the file's password is needed (an encrypted Aegis export). */
export type ImportStep = ({ step: 'done' } & Imported) | { step: 'password'; file: string }

/** What an import from another app brought. */
export interface Imported {
  exporter: string
  /** The tag the entries were given. */
  tag: string
  added: number
  /** What could not be brought over, and why. */
  skipped: Skipped[]
  listing: Listing
  /** It came from a file, which holds every password in clear text. */
  fromFile: boolean
  /** The app may delete that file (it was read by its path). */
  deletable: boolean
}

export interface Saved {
  id: string
  listing: Listing
  /** Fields another device also changed; this edit replaced them. */
  conflicts: string[]
}

export interface Code {
  code: string
  /** Seconds left. */
  remaining: number
  period: number
}

/** What the last sync did (event `synced`). */
export interface Synced {
  text: string
  problem: boolean
  /** The entries changed: read the list again. */
  changed: boolean
  /** The database's own file cannot be read or written: it can be chosen again. */
  fileProblem: boolean
  /** The visible copy could not be written, and why. */
  copyProblem: string | null
  /** The database's own file opens with a key this phone does not know (another device changed it). */
  otherKey: boolean
}

/** A folder or file the user picked. */
export interface Picked {
  uri: string
  name: string
}

/** How a sign-in ended (event `signed-in`). */
export interface SignedIn {
  error: string | null
}

/** The settings screen's values (names as in crates/core/src/settings.rs). */
export interface Settings {
  /** Seconds in the background before locking; null for never. */
  lockInBackground: number | null
  lockOnScreenOff: boolean
  /** Minutes in front without a touch; 0 for never. */
  lockAfterMinutes: number
  clearClipboard: number
  /** Minutes between checks of the remote file while in front; 0 for never. */
  syncEveryMinutes: number
  downloadIcons: boolean
  theme: 'system' | 'light' | 'dark'
  /** Unlock with a fingerprint or face (offered on the unlock screen). */
  biometricUnlock: boolean
  /** Sideways swipes on the list open the drawer and the settings. */
  swipes: boolean
  /** Screenshots and screen recording show the app (off by default). */
  allowScreenshots: boolean
  /** Days between asking for the master password when biometric unlock is on. */
  passwordEveryDays: number
  /** The modules turned off on this phone, as `kind:id` (Settings › Modules, #412). */
  disabledModules: string[]
  version: string
}

/** Whether PswManager is the phone's autofill service. */
export interface AutofillStatus {
  supported: boolean
  enabled: boolean
}

/** The key file a database is to have after a key change. */
export type NewKeyFile = { kind: 'keep' } | { kind: 'none' } | { kind: 'picked'; uri: string; name: string }

export const api = {
  status: () => invoke<Status>('status'),
  openLocalFile: () => invoke<Status | null>('open_local_file'),
  forgetDatabase: () => invoke<Status>('forget_database'),
  /** The services, and how the database stands in each. */
  syncStatus: () => invoke<SyncOverview>('sync_status'),
  /** Connects a service, signed in to already: the database is kept there from now on. */
  connectService: (service: Service) => invoke<Status>('connect_service', { service }),
  /** Whether the database has changes the service lacks, by its title. */
  disconnectPreview: (service: Service) => invoke<string[]>('disconnect_preview', { service }),
  /** Forgets a service and signs out of it; after the last one the visible copy becomes the file. */
  disconnectService: (service: Service) => invoke<Status>('disconnect_service', { service }),
  setDatabaseSync: (on: boolean) => invoke<Status>('set_database_sync', { on }),
  /** What to agree to before the database goes to every service; empty for nothing. */
  everyServicePlan: () => invoke<Going[]>('every_service_plan'),
  startEveryService: () => invoke<void>('start_every_service'),
  /** Looks at the database's file in a service and says what it asks. */
  askAboutService: (service: Service) => invoke<Step>('ask_about_service', { service }),
  /** The files of other names there it may be joined with. */
  serviceFiles: (service: Service) => invoke<CloudFile[]>('service_files', { service }),
  chooseServiceFile: (service: Service, file: CloudFile) => invoke<Step>('choose_service_file', { service, file }),
  giveServiceKey: (id: number, password: string, keyFile: NewKeyFile) => invoke<Step>('give_service_key', { id, password, keyFile }),
  answerService: (id: number, answer: ServiceAnswer) => invoke<Step>('answer_service', { id, answer }),
  /** Deletes the file chosen by hand from its service, once the database went there. */
  deleteLeftover: () => invoke<void>('delete_leftover'),
  /** With biometric unlock on and no sealed key (or the password due), the key is then sealed for it. */
  unlock: (password: string) => invoke<Listing>('unlock', { password }),
  /** Rejects with `cancelled` when the user chose the master password. */
  unlockWithBiometric: () => invoke<Listing>('unlock_with_biometric'),
  /** The unlock screen shows the fingerprint button. */
  biometricReady: () => invoke<boolean>('biometric_ready'),
  forgetBiometric: () => invoke<void>('forget_biometric'),
  lock: () => invoke<void>('lock'),
  listing: () => invoke<Listing>('listing'),
  entry: (id: string) => invoke<EntryDetail>('entry', { id }),
  /** A field's value; with `version`, an older version's (so too for copyField and openAttachment). */
  reveal: (id: string, field: string, version: number | null = null) => invoke<string>('reveal', { id, field, version }),
  copyField: (id: string, field: string, version: number | null = null) => invoke<number>('copy_field', { id, field, version }),
  /** The entry's older versions, newest first. */
  entryHistory: (id: string) => invoke<Version[]>('entry_history', { id }),
  entryVersion: (id: string, index: number) => invoke<VersionDetail>('entry_version', { id, index }),
  totp: (id: string) => invoke<Code | null>('totp', { id }),
  copyTotp: (id: string) => invoke<number>('copy_totp', { id }),
  openUrl: (id: string, field?: string) => invoke<void>('open_url', { id, field }),
  /** The project's GitHub page, in the browser (Settings → About). */
  openRepository: () => invoke<void>('open_repository'),
  openAttachment: (id: string, name: string, version: number | null = null) => invoke<void>('open_attachment', { id, name, version }),
  /** False when the user cancelled Android's save picker. */
  saveAttachment: (id: string, name: string, version: number | null = null) => invoke<boolean>('save_attachment', { id, name, version }),
  /** The app went to the background; `unlocked` is whether the page was (app.rs). */
  lockLater: (unlocked: boolean) => invoke<void>('lock_later', { unlocked }),
  screenOff: () => invoke<boolean>('screen_off'),
  settings: () => invoke<Settings>('settings'),
  setSetting: (name: string, value: unknown) => invoke<Settings>('set_setting', { name, value }),
  /** Whether the phone can autofill, and whether PswManager is its autofill service (#236). */
  autofillStatus: () => invoke<AutofillStatus>('autofill_status'),
  /** Opens Android's choice of autofill service, with PswManager offered. */
  chooseAutofill: () => invoke<void>('choose_autofill'),
  stayUnlocked: () => invoke<void>('stay_unlocked'),
  /** The page was used: the backend's idle lock waits again (#378). */
  touch: () => invoke<void>('touch'),
  syncNow: () => invoke<void>('sync_now'),
  lastSync: () => invoke<Synced | null>('last_sync'),
  signIn: (cloud: Cloud) => invoke<void>('sign_in', { cloud }),
  /** Connects to the folder on a WebDAV server; kept once the server lists it. */
  connectWebdav: (address: string, user: string, password: string) => invoke<void>('connect_webdav', { address, user, password }),
  /** The WebDAV server connected to (its address and user name), if any. */
  webdavConnection: () => invoke<{ address: string; user: string } | null>('webdav_connection'),
  /** Makes a new database and puts it in a store (with its visible copy in `folder`) or a folder. */
  createDatabase: (name: string, password: string, place: { kind: 'cloud'; cloud: Cloud; folder: Picked } | { kind: 'folder'; folder: Picked }) =>
    invoke<{ status: Status; copyProblem: string | null }>('create_database', { name, password, place }),
  /** Imports from another password manager on this phone; null when the user went back. */
  importFromApp: () => invoke<Imported | null>('import_from_app'),
  /** The in-tree modules (import and export formats, stores, autofill
   *  categories), with whether each is turned off on this phone (#412). */
  modules: () => invoke<Module[]>('modules'),
  /** Picks a file another password manager exported and imports it (#238). */
  importFromFile: () => invoke<ImportStep | null>('import_from_file'),
  /** Imports the file waiting for its password; a wrong one leaves it waiting. */
  importFileWithPassword: (password: string) => invoke<ImportStep>('import_file_with_password', { password }),
  /** Lets go of the file waiting for its password. */
  cancelImport: () => invoke<void>('cancel_import'),
  /** Google Authenticator's import sheet opens: no codes read yet. */
  gauthStart: () => invoke<void>('gauth_start'),
  /** Reads one of Google Authenticator's export codes with the camera or in a picked picture; null when cancelled. */
  gauthRead: (camera: boolean) => invoke<GauthProgress | null>('gauth_read', { camera }),
  /** Imports the accounts of the export codes read so far. */
  gauthImport: () => invoke<Imported>('gauth_import'),
  /** Lets go of the export codes read so far. */
  gauthCancel: () => invoke<void>('gauth_cancel'),
  /** Imports the file `name` in a browsed folder (All files access). */
  importFileAt: (folder: string, name: string) => invoke<ImportStep>('import_file_at', { folder, name }),
  /** Deletes the file the last import read by its path. */
  deleteImportedFile: () => invoke<void>('delete_imported_file'),
  /** Checks the user again before an export: the master password, or with null the fingerprint (`cancelled` when closed). */
  confirmExport: (password: string | null) => invoke<void>('confirm_export', { password }),
  /** The name an export's file is offered under. */
  exportName: (format: ExportFormat) => invoke<string>('export_name', { format }),
  /** Writes the export where Android's save picker puts it; null when none was chosen. */
  exportTo: (format: ExportFormat) => invoke<Exported | null>('export_to', { format }),
  /** Writes the export as a new file `name` in a browsed folder (All files access). */
  exportAt: (format: ExportFormat, folder: string, name: string) => invoke<Exported>('export_at', { format, folder, name }),
  /** Offers the database for export to other password managers (#153), named `name` there. */
  registerExport: (name: string) => invoke<void>('register_export', { name }),
  cloudFiles: (cloud: Cloud) => invoke<CloudFile[]>('cloud_files', { cloud }),
  openCloudFile: (cloud: Cloud, file: CloudFile, folder: Picked) =>
    invoke<{ status: Status; copyProblem: string | null }>('open_cloud_file', { cloud, file, folder }),
  copyNameTaken: (folder: string, name: string) => invoke<boolean>('copy_name_taken', { folder, name }),
  pickFolder: () => invoke<Picked | null>('pick_folder'),
  setCopyFolder: (folder: Picked) => invoke<Status>('set_copy_folder', { folder }),
  syncIfPending: () => invoke<void>('sync_if_pending'),
  /** The database is unlocked with this key file from now on. */
  useKeyFile: (keyFile: Picked) => invoke<Status>('use_key_file', { keyFile }),
  /** A folder for a key file (Android's folder picker) and its files; null when cancelled (#207). */
  pickKeyFolder: () => invoke<{ folder: Picked; files: string[] } | null>('pick_key_folder'),
  keyFileIn: (folder: string, name: string) => invoke<Picked>('key_file_in', { folder, name }),
  /** All files access: on, the app browses the phone's files for a key file;
   *  null when this build cannot have it (the Play build). */
  allFilesAccess: () => invoke<boolean | null>('all_files_access'),
  /** Android's page that turns All files access on. */
  askAllFilesAccess: () => invoke<void>('ask_all_files_access'),
  /** A folder of the phone's storage (null: its top), with All files access on. */
  browse: (path: string | null) => invoke<{ path: string; up: string | null; folders: string[]; files: string[] }>('browse', { path }),
  keyFileAt: (folder: string, name: string) => invoke<Picked>('key_file_at', { folder, name }),
  /** A browsed file, staged to attach. */
  attachFileAt: (folder: string, name: string) => invoke<StagedFile>('attach_file_at', { folder, name }),
  /** Saves an attachment as `fileName` in a browsed folder, never over a file there. */
  saveAttachmentAt: (id: string, name: string, version: number | null, folder: string, fileName: string) =>
    invoke<void>('save_attachment_at', { id, name, version, folder, fileName }),
  /** A browsed folder, kept as a picked one is. */
  folderAt: (path: string) => invoke<Picked>('folder_at', { path }),
  /** The database `name` in a browsed folder, synced with it there by its path. */
  openDatabaseAt: (folder: string, name: string) => invoke<Status>('open_database_at', { folder, name }),
  /** The database's local file, picked again (its access was withdrawn, or it
   *  was moved): changes waiting here go up to it. Null when cancelled. */
  chooseFileAgain: () => invoke<Status | null>('choose_file_again'),
  /** The same, the file `name` in a browsed folder. */
  chooseFileAgainAt: (folder: string, name: string) => invoke<Status>('choose_file_again_at', { folder, name }),
  createKeyFileAt: (folder: string, name: string) => invoke<Picked>('create_key_file_at', { folder, name }),
  /** Makes a new key file in a picked folder, never over a file already there. */
  createKeyFileIn: (folder: string, name: string) => invoke<Picked>('create_key_file_in', { folder, name }),
  clearKeyFile: () => invoke<Status>('clear_key_file'),
  icon: (host: string) => invoke<string | null>('icon', { host }),
  editEntry: (id: string) => invoke<EntryData>('edit_entry', { id }),
  saveEntry: (id: string | null, base: EntryData | null, data: EntryData, template: boolean, files: FileChange[]) =>
    invoke<Saved>('save_entry', { id, base, data, template, files }),
  pickFileToAttach: () => invoke<StagedFile | null>('pick_file_to_attach'),
  /** A TOTP URI from a QR code, read with the camera or in a picked picture; null when cancelled. */
  scanTotpQr: (camera: boolean) => invoke<string | null>('scan_totp_qr', { camera }),
  releaseFiles: (files: number[]) => invoke<void>('release_files', { files }),
  /** The settings kept in the open database's file (#193). */
  databaseSettings: () => invoke<DatabaseSettings>('database_settings'),
  setDatabaseSetting: (setting: DatabaseSetting, value: string) => invoke<DatabaseSettings>('set_database_setting', { setting, value }),
  /** How many old versions these history limits would remove. */
  historyLimitsPreview: (maxItems: number, maxSize: number) => invoke<number>('history_limits_preview', { maxItems, maxSize }),
  setHistoryLimits: (maxItems: number, maxSize: number) => invoke<DatabaseSettings>('set_history_limits', { maxItems, maxSize }),
  /** Milliseconds an unlock takes on this phone with this encryption. */
  encryptionUnlockTime: (encryption: Encryption) => invoke<number>('encryption_unlock_time', { encryption }),
  setEncryption: (encryption: Encryption) => invoke<DatabaseSettings>('set_encryption', { encryption }),
  /** After `current` proves right: an empty `password` means none. */
  changeMasterKey: (current: string, password: string, keyFile: NewKeyFile) => invoke<Status>('change_master_key', { current, password, keyFile }),
  /** The key another device changed the database's own file to; it is synced with it. */
  enterOtherKey: (password: string, keyFile: NewKeyFile) => invoke<Status>('enter_other_key', { password, keyFile }),
  /** Moves entries to the recycle bin. */
  deleteEntries: (ids: string[]) => invoke<Listing>('delete_entries', { ids }),
  /** The entries that are for the same site and account. */
  similarEntries: (criteria: SimilarCriteria) => invoke<Similar[]>('similar_entries', { criteria }),
  /** What `mergeEntries` would change in `keep`; nothing changes. */
  mergePreview: (keep: string, others: string[]) => invoke<MergePreview>('merge_preview', { keep, others }),
  /** Adds what `others` have to `keep` and moves them to the recycle bin. */
  mergeEntries: (keep: string, others: string[]) => invoke<Listing>('merge_entries', { keep, others }),
  /** Puts an entry from the recycle bin back where it was. */
  restoreEntry: (id: string) => invoke<Listing>('restore_entry', { id }),
  /** Removes an entry in the recycle bin for good. */
  deleteForGood: (id: string) => invoke<Listing>('delete_for_good', { id }),
  /** Removes everything in the recycle bin for good. */
  emptyTrash: () => invoke<Listing>('empty_trash'),
  /** Adds the starter templates to a database with no templates. */
  addStarterTemplates: () => invoke<Listing>('add_starter_templates'),
  /** Moves the entries of the groups older imports made to the top group, with tags. */
  tidyImported: () => invoke<Listing>('tidy_imported'),
  /** Gives entries a tag or takes it off (the star is the tag Favorite). */
  setTag: (ids: string[], tag: string, on: boolean) => invoke<Listing>('set_tag', { ids, tag, on }),
  generatePassword: (options: GeneratorOptions) => invoke<string>('generate_password', { options }),
  passwordStrength: (password: string) => invoke<Strength>('password_strength', { password }),
}
