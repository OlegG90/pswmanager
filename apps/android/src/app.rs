//! The app's state and commands: the database on this phone (one at a time,
//! `docs/spec-android.md`), unlocking it, and reading and copying its entries.
//! The core does the work, on a working copy in the app's private storage.

use crate::biometric::{Biometric, Failure};
use crate::clipboard::Clipboard;
use crate::documents::{self, Documents};
use crate::cloud;
use pswm_core::activity::Activity;
use pswm_core::dbfile::OpenError;
use pswm_core::documents::DocumentStore;
use pswm_core::error::CommandError;
use pswm_core::opened;
use pswm_core::otp;
use pswm_core::remote::{Cloud, Location};
use pswm_core::services;
use pswm_core::session::Session;
use pswm_core::settings::{self, Settings};
use pswm_core::store::Store;
use pswm_core::sync;
use pswm_core::vault::{self, EntryDetail, Listing, Vault, Version, VersionDetail};
use base64::Engine;
use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use tauri::{AppHandle, Builder, Emitter, Manager, State, Wry};
use tauri_plugin_deep_link::DeepLinkExt;
use tauri_plugin_opener::OpenerExt;
use zeroize::Zeroizing;

/// The app's state file, in its data folder.
pub(crate) const STATE_FILE: &str = "pswm.json";

pub fn setup(builder: Builder<Wry>) -> Builder<Wry> {
    builder
        .plugin(crate::system::init())
        .plugin(documents::init())
        .plugin(crate::clipboard::init())
        .plugin(tauri_plugin_opener::init())
        .plugin(tauri_plugin_deep_link::init())
        .plugin(crate::secrets::init())
        .plugin(crate::biometric::init())
        .plugin(crate::transfer::init())
        .setup(|app| {
            let data = app.path().app_data_dir()?;
            let store = Store::load(data.join(STATE_FILE));
            // One database in the one service there is, say: every service gets it from now on.
            let _ = services::start_unasked(&store);
            app.manage(store);
            crate::background::remember(app.handle());
            // Shared with the credential provider (provider.rs).
            app.manage(crate::provider::session());
            app.manage(LockLater::default());
            app.manage(Activity::default());
            app.manage(InFront::default());
            watch_in_front(app.handle().clone());
            crate::syncing::manage(app.handle());
            app.manage(crate::icons::Icons::default());
            // Copies of attachments a crash left behind.
            if let Ok(folder) = open_folder(app.handle()) {
                opened::clean(&folder);
            }
            app.manage(cloud::SignIn::default());
            let handle = app.handle().clone();
            app.deep_link().on_open_url(move |event| {
                for url in event.urls() {
                    cloud::on_open_url(&handle, url.as_str());
                }
            });
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            status,
            autofill_status,
            choose_autofill,
            open_local_file,
            forget_database,
            unlock,
            unlock_with_biometric,
            biometric_ready,
            forget_biometric,
            lock,
            listing,
            entry,
            entry_history,
            entry_version,
            reveal,
            copy_field,
            totp,
            copy_totp,
            open_url,
            open_repository,
            open_attachment,
            save_attachment,
            settings,
            set_setting,
            modules,
            screen_off,
            clear_key_file,
            crate::icons::icon,
            lock_later,
            stay_unlocked,
            touch,
            crate::syncing::sync_now,
            crate::syncing::last_sync,
            crate::syncing::sync_status,
            crate::services::connect_service,
            crate::services::disconnect_preview,
            crate::services::disconnect_service,
            crate::services::set_database_sync,
            crate::services::every_service_plan,
            crate::services::start_every_service,
            crate::services::ask_about_service,
            crate::services::service_files,
            crate::services::choose_service_file,
            crate::services::give_service_key,
            crate::services::answer_service,
            crate::services::delete_leftover,
            pick_folder,
            crate::syncing::set_copy_folder,
            crate::syncing::choose_file_again,
            crate::syncing::sync_if_pending,
            cloud::sign_in,
            cloud::cloud_files,
            cloud::connect_webdav,
            cloud::webdav_connection,
            cloud::open_cloud_file,
            crate::create::create_database,
            crate::visible::copy_name_taken,
            crate::editing::edit_entry,
            crate::editing::save_entry,
            crate::editing::delete_entries,
            crate::editing::similar_entries,
            crate::editing::merge_preview,
            crate::editing::merge_entries,
            crate::database::database_settings,
            crate::database::set_database_setting,
            crate::database::history_limits_preview,
            crate::database::set_history_limits,
            crate::database::encryption_unlock_time,
            crate::database::set_encryption,
            crate::database::change_master_key,
            crate::database::enter_other_key,
            crate::phone_files::pick_key_folder,
            crate::phone_files::key_file_in,
            crate::phone_files::create_key_file_in,
            crate::phone_files::use_key_file,
            crate::phone_files::all_files_access,
            crate::phone_files::ask_all_files_access,
            crate::phone_files::browse,
            crate::phone_files::key_file_at,
            crate::phone_files::create_key_file_at,
            crate::phone_files::open_database_at,
            crate::phone_files::choose_file_again_at,
            crate::phone_files::attach_file_at,
            crate::phone_files::save_attachment_at,
            crate::phone_files::folder_at,
            crate::editing::restore_entry,
            crate::editing::delete_for_good,
            crate::editing::empty_trash,
            crate::editing::add_starter_templates,
            crate::editing::tidy_imported,
            crate::editing::set_tag,
            crate::editing::generate_password,
            crate::editing::password_strength,
            crate::editing::pick_file_to_attach,
            crate::editing::scan_totp_qr,
            crate::editing::release_files,
            crate::transfer::import_from_app,
            crate::transfer::import_from_file,
            crate::transfer::import_file_at,
            crate::transfer::import_file_with_password,
            crate::transfer::cancel_import,
            crate::transfer::gauth_start,
            crate::transfer::gauth_read,
            crate::transfer::gauth_import,
            crate::transfer::gauth_cancel,
            crate::transfer::delete_imported_file,
            confirm_export,
            crate::transfer::export_to,
            crate::transfer::export_at,
            crate::transfer::export_name,
            crate::transfer::register_export
        ])
}

/// What the unlock screen shows about the database, if there is one.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Status {
    database: Option<Database>,
    unlocked: bool,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Database {
    title: String,
    description: String,
    /// What it syncs with, for people: its own file, and the services it is in.
    synced_with: Option<String>,
    /// The file on this phone that is its own, by name; without one it may
    /// have a visible copy.
    file: Option<String>,
    /// Services are connected and it goes to them: there is a sync to start by hand.
    linked: bool,
    /// The folder its visible copy is in, if one was chosen.
    copy_folder: Option<String>,
    /// The key file it is unlocked with, by name, if it has one.
    key_file: Option<String>,
}

/// Work that waits: the plugins wait for Android's main thread (so they are
/// never called from it), and syncs and unlocks take a while.
pub async fn off_main<T: Send + 'static>(work: impl FnOnce() -> Result<T, String> + Send + 'static) -> Result<T, String> {
    tauri::async_runtime::spawn_blocking(work).await.map_err(|e| e.to_string())?
}

/// [off_main] for a command with a failure its caller acts on ([CommandError]).
async fn off_main_coded<T: Send + 'static>(work: impl FnOnce() -> Result<T, CommandError> + Send + 'static) -> Result<T, CommandError> {
    tauri::async_runtime::spawn_blocking(work).await.map_err(|e| e.to_string())?
}

pub fn status_of(store: &Store, session: &Session) -> Status {
    let database = store.read(|s| {
        s.current().map(|k| Database {
            title: k.title(),
            description: k.description.clone().unwrap_or_default(),
            synced_with: Some(k.syncing().iter().map(|r| r.location.service().map_or_else(|| r.location.describe(), |s| s.title())).collect::<Vec<_>>().join(", ")).filter(|s| !s.is_empty()),
            file: k.own_file().map(|r| r.location.file_name()),
            linked: !s.services.is_empty() && !k.sync_off,
            // Read from the same state: not inside this read, which holds it.
            copy_folder: None,
            key_file: None,
        })
    });
    let key_file = key_file(store).map(|k| k.name);
    let database = database.map(|d| Database { copy_folder: crate::visible::folder_name(store), key_file, ..d });
    Status { database, unlocked: session.is_unlocked() }
}

#[tauri::command(async)]
fn status(store: State<Store>, session: State<Session>) -> Status {
    status_of(&store, &session)
}

/// Picks a `.kdbx` on the phone and makes it the database: its working copy is
/// downloaded into the app's storage, and it syncs with the file from then on.
#[tauri::command]
async fn open_local_file(app: AppHandle) -> Result<Option<Status>, String> {
    off_main(move || {
        let Some(picked) = app.state::<Documents<Wry>>().pick_file()? else { return Ok(None) };
        adopt(&app, Location::Document { uri: picked.uri, name: picked.name }).map(Some)
    })
    .await
}

/// Makes the remote file at `location` the database on this phone: its working
/// copy is downloaded into the app's storage, under the file's name.
pub fn adopt(app: &AppHandle, location: Location) -> Result<Status, String> {
    let store = app.state::<Store>();
    let taken: Vec<PathBuf> = store.read(|s| s.databases.iter().map(|k| k.file.clone()).collect());
    let local = sync::free_path(&store.dir().join("databases"), &location.file_name(), &taken);
    sync::start(&store, location, local)?;
    Ok(status_of(&store, &app.state::<Session>()))
}

/// Forgets the database (locking it first); its working copy goes too, the
/// files it synced with stay where they are, and every service is signed out
/// of (the phone has one database). Refused while the working copy has
/// changes the file lacks: they would be lost.
#[tauri::command]
async fn forget_database(app: AppHandle) -> Result<Status, String> {
    off_main(move || {
        let (store, session) = (app.state::<Store>(), app.state::<Session>());
        if store.read(|s| s.current().is_some_and(sync::is_only_here)) && !crate::visible::has_everything(&app) {
            return Err("This phone has changes that a file of this database lacks. Unlock it first, then sync it, disconnect the service that lacks them, or keep a copy on this phone (Settings → Sync)".into());
        }
        session.set(None);
        if let Some(current) = store.read(|s| s.current().cloned()) {
            store.update(|s| s.remove(&current.file)).map_err(|e| format!("Cannot save the change: {e}"))?;
            for suffix in pswm_core::dbfile::with_kept(&current.file) {
                let _ = std::fs::remove_file(pswm_core::dbfile::sibling(&current.file, &suffix));
            }
            for copy in pswm_core::join::kept_beside(&current.file) {
                let _ = std::fs::remove_file(copy);
            }
            for service in store.read(|s| s.services.clone()) {
                services::disconnect(&store, &service)?;
            }
            // Every store: a sign-in given up on the way may be kept still.
            for cloud in [Cloud::Dropbox, Cloud::OneDrive, Cloud::Google, Cloud::WebDav] {
                cloud.sign_out();
            }
            crate::visible::forget(&store)?;
            crate::syncing::forget(&app);
            forget_key_file(&store)?;
            // It is this database's key.
            let _ = app.state::<Biometric<Wry>>().forget();
            // Nothing to export any more (where the transfer works at all).
            let _ = app.state::<crate::transfer::Transfer<Wry>>().clear_export();
        }
        Ok(status_of(&store, &session))
    })
    .await
}

/// Unlocks with the master password and/or the key file. With biometric
/// unlock on and no sealed key, or the master password due, the key is then
/// sealed for it (the user confirms with a fingerprint or face; declining
/// changes nothing else).
#[tauri::command]
async fn unlock(app: AppHandle, password: String) -> Result<Listing, String> {
    let password = Zeroizing::new(password);
    off_main(move || {
        let store = app.state::<Store>();
        let password = Some(password.as_str()).filter(|p| !p.is_empty());
        let key_file = key_file_content(&app, &store)?;
        let listing = open(&app, password, key_file.as_deref().map(Vec::as_slice))?;
        let biometric = app.state::<Biometric<Wry>>();
        if seal_wanted(&store, &biometric) {
            let secret = Secret { password: password.map(str::to_string), key_file: key_file.as_deref().map(|k| B64.encode(k)) };
            let sealed = Zeroizing::new(serde_json::to_string(&secret).map_err(|e| e.to_string())?);
            if biometric.store(&sealed).is_ok() {
                password_asked(&store);
            }
        }
        Ok(listing)
    })
    .await
}

/// The database's key file, read, if it has one.
fn key_file_content(app: &AppHandle, store: &Store) -> Result<Option<Zeroizing<Vec<u8>>>, String> {
    let Some(picked) = key_file(store) else { return Ok(None) };
    let content = app.state::<Documents<Wry>>().read(&picked.uri)?;
    Ok(Some(Zeroizing::new(content.ok_or(format!("Cannot read the key file {}: it is gone", picked.name))?)))
}

/// Checks the user again before an export: the master password (with the
/// database's key file), or with none, the fingerprint. Every secret goes into
/// the file in clear, so being unlocked is not enough. Choosing the master
/// password at the prompt is [CommandError::cancelled]: the app shows nothing.
#[tauri::command]
async fn confirm_export(app: AppHandle, password: Option<String>) -> Result<(), CommandError> {
    off_main_coded(move || {
        let store = app.state::<Store>();
        let (password, key_file) = match password {
            Some(password) => (Some(Zeroizing::new(password)), key_file_content(&app, &store)?),
            None => {
                if !biometric_allowed(&store) {
                    return Err("Enter the master password".into());
                }
                let sealed = app.state::<Biometric<Wry>>().retrieve().map_err(|failure| match failure {
                    Failure::Cancelled => CommandError::cancelled(),
                    Failure::Other(message) => message.into(),
                    _ => "Enter the master password".into(),
                })?;
                let secret: Secret = serde_json::from_str(&sealed).map_err(|_| "Enter the master password")?;
                (secret.password.clone().map(Zeroizing::new), secret.key_file().map_err(|e| e.to_string())?)
            }
        };
        let mut key_file = key_file.as_deref().map(Vec::as_slice);
        let password = password.as_deref().map(String::as_str).filter(|p| !p.is_empty());
        let key = vault::key_reading(password, key_file.as_mut().map(|k| k as &mut dyn std::io::Read))?;
        if !app.state::<Session>().read(|v| v.uses_key(&key))?? {
            return Err("The master password is not right".into());
        }
        Ok(app.state::<Session>().allow_export()?)
    })
    .await
}

const B64: base64::engine::GeneralPurpose = base64::engine::general_purpose::STANDARD;

/// The database's key as biometric unlock keeps it (sealed in the Keystore):
/// what the user typed and the key file's content, base64.
#[derive(Serialize, Deserialize, zeroize::Zeroize, zeroize::ZeroizeOnDrop)]
pub(crate) struct Secret {
    pub(crate) password: Option<String>,
    key_file: Option<String>,
}

impl Secret {
    /// The key file's content, if the database has one.
    pub(crate) fn key_file(&self) -> Result<Option<Zeroizing<Vec<u8>>>, base64::DecodeError> {
        self.key_file.as_deref().map(|k| B64.decode(k).map(Zeroizing::new)).transpose()
    }
}

/// Where the time the master password was last asked for is kept (seconds
/// since 1970): biometric unlock asks for it again after the set days.
const PASSWORD_ASKED: &str = "passwordAsked";

fn now() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

pub(crate) fn password_asked(store: &Store) {
    let _ = store.update(|s| drop(s.settings.insert(PASSWORD_ASKED.into(), now().into())));
}

/// The master password is due again (biometric unlock is not offered).
fn password_due(store: &Store) -> bool {
    let asked = store.read(|s| s.settings.get(PASSWORD_ASKED).and_then(serde_json::Value::as_u64)).unwrap_or(0);
    now().saturating_sub(asked) >= Settings::of(store).password_every().as_secs()
}

/// The setting allows the fingerprint and the master password is not due
/// (the app's unlock screen and the credential provider's).
pub(crate) fn biometric_allowed(store: &Store) -> bool {
    Settings::of(store).biometric_unlock() && !password_due(store)
}

/// After an unlock with the master password: the key is sealed for biometric
/// unlock when the setting is on, the phone can, and none is sealed or the
/// password was due.
fn seal_wanted(store: &Store, biometric: &Biometric<Wry>) -> bool {
    Settings::of(store).biometric_unlock() && biometric.status().is_ok_and(|s| s.available && (!s.stored || password_due(store)))
}

/// Opens the database with this key and makes it the session's; the sync starts.
fn open(app: &AppHandle, password: Option<&str>, key_file: Option<&[u8]>) -> Result<Listing, OpenError> {
    let (vault, listing) = open_vault(&app.state::<Store>(), password, key_file)?;
    crate::icons::fetch(app, &listing);
    app.state::<Session>().set(Some(vault));
    crate::provider::unlocked_in_app(&app.state::<Store>());
    app.state::<Activity>().touch();
    // A file refused before is read again, with the key given now.
    app.state::<services::Services>().look_again(&app.state());
    crate::syncing::start(app.clone());
    Ok(listing)
}

/// Opens the database on this phone with this key (the app's unlock and the
/// credential provider's), its name and description kept for the unlock screen.
pub(crate) fn open_vault(store: &Store, password: Option<&str>, key_file: Option<&[u8]>) -> Result<(Vault, Listing), OpenError> {
    sync::ensure_working_copy(store)?;
    let file = store.read(|s| s.current.clone()).ok_or("Choose a database first")?;
    let mut key_file = key_file;
    let key = vault::key_reading(password, key_file.as_mut().map(|k| k as &mut dyn std::io::Read))?;
    // Another device may have moved a synced database to a new key meanwhile (#203).
    let vault = Vault::open_current(store, &file, key)?;
    let listing = vault.listing();
    // Only for the unlock screen next time: not worth failing the unlock over.
    let _ = store.update_if(|s| s.current_mut().is_some_and(|k| k.remember(&listing.database.name, &listing.database.description)));
    Ok((vault, listing))
}

/// Whether the unlock screen shows the fingerprint button: the setting is
/// on, the phone has a strong biometric, a key is sealed, and the master
/// password is not due.
#[tauri::command]
async fn biometric_ready(app: AppHandle) -> Result<bool, String> {
    off_main(move || {
        let store = app.state::<Store>();
        let status = app.state::<Biometric<Wry>>().status()?;
        Ok(biometric_allowed(&store) && status.available && status.stored)
    })
    .await
}

/// Unlocks with the key sealed for biometric unlock. A key that no longer
/// opens the database (changed on another device) is deleted: the master
/// password is asked for, and the new key sealed. Choosing the master
/// password at the prompt is [CommandError::cancelled]: the app shows nothing.
#[tauri::command]
async fn unlock_with_biometric(app: AppHandle) -> Result<Listing, CommandError> {
    off_main_coded(move || {
        let store = app.state::<Store>();
        if !Settings::of(&store).biometric_unlock() || password_due(&store) {
            return Err("Unlock with the master password".into());
        }
        let biometric = app.state::<Biometric<Wry>>();
        let sealed = biometric.retrieve().map_err(|failure| match failure {
            Failure::Cancelled => CommandError::cancelled(),
            Failure::Invalidated => "A new fingerprint or face was added: unlock with the master password once to use it again".into(),
            Failure::NotStored => "Unlock with the master password".into(),
            Failure::Other(message) => message.into(),
        })?;
        let secret: Secret = serde_json::from_str(&sealed).map_err(|_| "The stored key cannot be read: unlock with the master password")?;
        let key_file = secret.key_file().map_err(|e| e.to_string())?;
        match open(&app, secret.password.as_deref(), key_file.as_deref().map(Vec::as_slice)) {
            Ok(listing) => Ok(listing),
            Err(OpenError::WrongKey) => {
                let _ = biometric.forget();
                Err("The database's key has changed: unlock with the new master password".into())
            }
            Err(other) => Err(other.into()),
        }
    })
    .await
}

/// Biometric unlock was turned off: the sealed key goes.
#[tauri::command]
async fn forget_biometric(app: AppHandle) -> Result<(), String> {
    off_main(move || app.state::<Biometric<Wry>>().forget()).await
}

/// Locks: the key and every decrypted value go, and so do the copies of
/// opened attachments.
#[tauri::command]
fn lock(app: AppHandle) {
    lock_now(&app);
}

/// Locks and tells the page (`locked`), which shows the unlock screen.
/// `in_front`: the app was in front (left alone there), not in the
/// background, so the page counts it as its own lock.
pub(crate) fn lock_and_tell(app: &AppHandle, in_front: bool) {
    lock_now(app);
    let _ = app.emit("locked", in_front);
}

fn lock_now(app: &AppHandle) {
    app.state::<Session>().set(None);
    app.state::<pswm_core::gauth::Session>().cancel();
    app.state::<crate::services::Asking>().forget();
    // As on Windows: what has not gone up yet goes now; a merge waits for the next unlock.
    crate::syncing::upload_pending(app.clone());
    if let Ok(folder) = open_folder(app) {
        opened::clean(&folder);
    }
}

/// Waits where only the latest counts: each new one makes the ones before void.
#[derive(Default)]
pub struct Latest(std::sync::atomic::AtomicU64);

impl Latest {
    /// Voids the waits before; the new one's number.
    pub fn next(&self) -> u64 {
        self.0.fetch_add(1, std::sync::atomic::Ordering::SeqCst) + 1
    }

    pub fn is_latest(&self, wait: u64) -> bool {
        self.0.load(std::sync::atomic::Ordering::SeqCst) == wait
    }
}

/// A lock waiting to happen (the app went to the background); `stay_unlocked`
/// voids it too.
#[derive(Default)]
struct LockLater(Latest);

/// Locks after the setting's time in the background unless the app comes
/// back first (`stay_unlocked`); tells the page (`locked`). The page also
/// checks the time itself when it comes back, in case Android kept this from
/// running on time. `unlocked` is whether the page was: it reports going to
/// the background while locked too, so that the credential provider knows the
/// app is no longer in front.
#[tauri::command]
fn lock_later(app: AppHandle, unlocked: bool) {
    crate::provider::app_in_front(false);
    app.state::<InFront>().0.store(false, std::sync::atomic::Ordering::SeqCst);
    let wait = app.state::<LockLater>().0.next();
    // Hidden while locked, there is nothing to lock: an unlock by the credential
    // provider meanwhile keeps to its own timer (never under a minute, the core's autofill.rs),
    // which this one would cut short.
    if !unlocked && !app.state::<Session>().is_unlocked() {
        return;
    }
    let Some(after) = Settings::of(&app.state()).lock_in_background() else { return };
    std::thread::spawn(move || {
        std::thread::sleep(after);
        if app.state::<LockLater>().0.is_latest(wait) && app.state::<Session>().is_unlocked() {
            lock_and_tell(&app, false);
        }
    });
}

#[tauri::command]
fn stay_unlocked(later: State<LockLater>, activity: State<Activity>, in_front: State<InFront>, store: State<Store>) {
    crate::provider::app_in_front(true);
    crate::provider::unlocked_in_app(&store);
    later.0.next();
    // Coming back counts as use: the idle time starts again.
    activity.touch();
    in_front.0.store(true, std::sync::atomic::Ordering::SeqCst);
}

/// Whether the app is in front: only then does the idle lock count (in the
/// background, `lock_later` does).
#[derive(Default)]
struct InFront(std::sync::atomic::AtomicBool);

/// The page reports use (a touch, a key, a scroll), which keeps the database
/// unlocked, as on Windows.
#[tauri::command]
fn touch(activity: State<Activity>) {
    activity.touch();
}

/// How often the idle lock and the regular sync are checked.
const CHECK_EVERY: std::time::Duration = std::time::Duration::from_secs(10);

/// While the app is in front and unlocked: locks once it has been left alone
/// for `lockAfterMinutes` (#378), else syncs every `syncEveryMinutes` (#388).
/// Timed here, not by the page, whose timers Android may throttle.
fn watch_in_front(app: AppHandle) {
    std::thread::spawn(move || loop {
        std::thread::sleep(CHECK_EVERY);
        if !app.state::<InFront>().0.load(std::sync::atomic::Ordering::SeqCst) || !app.state::<Session>().is_unlocked() {
            continue;
        }
        let store = app.state::<Store>();
        let settings = Settings::of(&store);
        let idle = app.state::<Activity>().idle_for();
        if settings.lock_after().is_some_and(|limit| idle >= limit) {
            lock_and_tell(&app, true);
        } else if settings.sync_every().is_some_and(|every| app.state::<pswm_core::syncs::Syncs>().due(every)) {
            crate::syncing::start(app.clone());
        }
    });
}

/// The screen turned off: locks when the setting says so; whether it did.
#[tauri::command]
fn screen_off(app: AppHandle) -> bool {
    let lock = Settings::of(&app.state()).lock_on_screen_off() && app.state::<Session>().is_unlocked();
    if lock {
        lock_now(&app);
    }
    lock
}

/// The settings screen's values, and what it says about the app.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct SettingsView {
    #[serde(flatten)]
    settings: settings::View,
    version: &'static str,
}

#[tauri::command]
fn settings(store: State<Store>) -> SettingsView {
    SettingsView { settings: Settings::of(&store).view(), version: env!("CARGO_PKG_VERSION") }
}

#[tauri::command]
fn set_setting(app: AppHandle, store: State<Store>, name: String, value: serde_json::Value) -> Result<SettingsView, String> {
    Settings::of(&store).set(&name, value)?;
    if name == "allowScreenshots" {
        app.state::<crate::system::System<Wry>>().apply_screenshots()?;
    }
    if name == "disabledModules" {
        crate::provider::read_modules(&store);
    }
    Ok(settings(store))
}

/// The in-tree modules (import and export formats, stores, autofill
/// categories) the tools, sheets and Settings › Modules are rendered from,
/// with whether each is turned off on this phone (#412).
#[tauri::command]
fn modules(store: State<Store>) -> Vec<pswm_core::modules::Module> {
    pswm_core::modules::list(&store)
}

/// Whether the phone can autofill, and whether PswManager is its autofill service (#236).
#[tauri::command]
fn autofill_status(app: AppHandle) -> Result<crate::system::AutofillStatus, String> {
    app.state::<crate::system::System<Wry>>().autofill_status()
}

/// Opens Android's choice of autofill service, with PswManager offered.
#[tauri::command]
fn choose_autofill(app: AppHandle) -> Result<(), String> {
    app.state::<crate::system::System<Wry>>().choose_autofill()
}

/// Where the key file is kept in the state file (the phone has one database):
/// the document the user picked, read at each unlock.
const KEY_FILE: &str = "keyFile";

pub(crate) fn key_file(store: &Store) -> Option<documents::Picked> {
    store.read(|s| s.settings.get(KEY_FILE).cloned()).and_then(|v| serde_json::from_value(v).ok())
}

/// The database is unlocked with `picked` from now on.
pub(crate) fn remember_key_file(store: &Store, picked: &documents::Picked) -> Result<(), String> {
    let value = serde_json::to_value(picked).map_err(|e| e.to_string())?;
    store.update(|s| drop(s.settings.insert(KEY_FILE.into(), value))).map_err(|e| format!("Cannot save the key file: {e}"))
}

/// The database is unlocked without a key file from now on.
#[tauri::command(async)]
fn clear_key_file(store: State<Store>, session: State<Session>) -> Result<Status, String> {
    forget_key_file(&store)?;
    Ok(status_of(&store, &session))
}

pub(crate) fn forget_key_file(store: &Store) -> Result<(), String> {
    store.update(|s| drop(s.settings.remove(KEY_FILE))).map_err(|e| format!("Cannot save the change: {e}"))
}

/// Where copies of opened attachments go: the app's cache, which the
/// FileProvider shares (`res/xml/file_paths.xml`).
fn open_folder(app: &AppHandle) -> Result<PathBuf, String> {
    let cache = app.path().app_cache_dir().map_err(|e| format!("Cannot find the app's cache: {e}"))?;
    Ok(cache.join("open"))
}

/// Opens an attachment (of an older version with `version`) in another app,
/// through a read-only copy that locking deletes. Packages and scripts are
/// not opened: Android would offer to install or run them.
#[tauri::command]
async fn open_attachment(app: AppHandle, id: String, name: String, version: Option<usize>) -> Result<(), String> {
    if opened::is_runnable_on_android(&name) {
        return Err("Apps and scripts are not opened from the database".into());
    }
    let data = app.state::<Session>().with(|v| v.attachment(&id, version, &name))?;
    let path = opened::write(&open_folder(&app)?, &name, &data).map_err(|e| format!("Cannot open the file: {e}"))?;
    off_main(move || app.state::<Documents<Wry>>().open_file(&path)).await
}

/// Saves an attachment (of an older version with `version`) to a file the user
/// picks with Android's save picker; false when they cancelled.
#[tauri::command]
async fn save_attachment(app: AppHandle, id: String, name: String, version: Option<usize>) -> Result<bool, String> {
    let data = app.state::<Session>().with(|v| v.attachment(&id, version, &name))?;
    off_main(move || {
        let documents = app.state::<Documents<Wry>>();
        let Some(uri) = documents.pick_to_save(&name)? else { return Ok(false) };
        documents.write(&uri, &data).map_err(|e| format!("Cannot save {name}: {e}"))?;
        Ok(true)
    })
    .await
}

/// A folder the user picks (for the visible copy); `None` when they cancelled.
#[tauri::command]
async fn pick_folder(app: AppHandle) -> Result<Option<documents::Picked>, String> {
    off_main(move || app.state::<Documents<Wry>>().pick_folder()).await
}

#[tauri::command(async)]
fn listing(app: AppHandle, session: State<Session>) -> Result<Listing, String> {
    let listing = session.read(Vault::listing)?;
    crate::icons::fetch(&app, &listing);
    Ok(listing)
}

#[tauri::command(async)]
fn entry(session: State<Session>, id: String) -> Result<EntryDetail, String> {
    session.with(|v| v.detail(&id))
}

/// The entry's older versions, newest first: when, and what changed; never values.
#[tauri::command(async)]
fn entry_history(session: State<Session>, id: String) -> Result<Vec<Version>, String> {
    session.with(|v| v.history(&id))
}

/// One older version, read only, secrets masked, with how it differs from the entry now.
#[tauri::command(async)]
fn entry_version(session: State<Session>, id: String, index: usize) -> Result<VersionDetail, String> {
    session.with(|v| v.version(&id, index))
}

/// One field's value (of an older version with `version`), for showing it.
#[tauri::command(async)]
fn reveal(session: State<Session>, id: String, field: String, version: Option<usize>) -> Result<String, String> {
    session.with(|v| v.field_in(&id, version, &field)).map(|value| value.to_string())
}

/// Copies a field's value (of an older version with `version`); how many
/// seconds it stays on the clipboard.
#[tauri::command]
async fn copy_field(app: AppHandle, id: String, field: String, version: Option<usize>) -> Result<u64, String> {
    let value = app.state::<Session>().with(|v| v.field_in(&id, version, &field))?;
    if value.is_empty() {
        return Err(format!("{field} is empty"));
    }
    copy_to_clipboard(app, value).await
}

#[tauri::command(async)]
fn totp(session: State<Session>, id: String) -> Result<Option<otp::Code>, String> {
    session.read(|v| v.totp(&id))?
}

#[tauri::command]
async fn copy_totp(app: AppHandle, id: String) -> Result<u64, String> {
    let code = app.state::<Session>().read(|v| v.totp(&id))??.ok_or("The entry has no TOTP")?;
    copy_to_clipboard(app, Zeroizing::new(code.code)).await
}

/// Opens the entry's URL, or the further URL `field` (`KP2A_URL_n`), in the
/// default browser (web addresses only).
#[tauri::command(async)]
fn open_url(app: AppHandle, session: State<Session>, id: String, field: Option<String>) -> Result<(), String> {
    let url = session.with(|v| Some(v.link(&id, field.as_deref())))?.ok_or("Not a web address")?;
    app.opener().open_url(url.as_str(), None::<&str>).map_err(|e| e.to_string())
}

/// Opens the project's GitHub page in the default browser (Settings → About).
#[tauri::command]
fn open_repository(app: AppHandle) -> Result<(), String> {
    app.opener().open_url(env!("CARGO_PKG_REPOSITORY"), None::<&str>).map_err(|e| e.to_string())
}

async fn copy_to_clipboard(app: AppHandle, value: Zeroizing<String>) -> Result<u64, String> {
    let clear_after = Settings::of(&app.state()).clear_clipboard_after();
    off_main(move || app.state::<Clipboard<Wry>>().copy(&value, clear_after)).await?;
    Ok(clear_after.as_secs())
}
