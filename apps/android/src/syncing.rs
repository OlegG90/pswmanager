//! The database's syncs (`docs/spec-android.md`, *Synchronisation*): Sync now,
//! the sync after an unlock, the upload soon after a change, the upload on
//! going to the background or locking (and WorkManager's later, when Android
//! stops the app first), the visible copy written after each, and the file on
//! the phone chosen again. The services are `services.rs`'. The core's [Syncs]
//! runs them one at a time and keeps the last one's report; this is where the
//! app hands it the sync to do.

use crate::app::{off_main, status_of, Latest, Status};
use crate::documents;
use pswm_core::remote::Location;
use pswm_core::services::{Overview, Services};
use pswm_core::session::Session;
use pswm_core::store::Store;
use pswm_core::sync;
use pswm_core::syncs::{Report, Syncs};
use pswm_core::vault::Vault;
use serde::Serialize;
use std::time::Duration;
use tauri::{AppHandle, Emitter, Manager, State, Wry};

pub(crate) use pswm_core::syncs::OTHER_KEY;

/// The app's state for its syncs.
pub(crate) fn manage(app: &AppHandle) {
    app.manage(Syncs::default());
    app.manage(Services::default());
    app.manage(crate::services::Asking::default());
    app.manage(UploadSoon::default());
}

#[tauri::command]
pub fn sync_now(app: AppHandle) {
    // Asked for by the person: a file refused before is read again.
    app.state::<Services>().look_again(&app.state());
    start(app);
}

/// What the last sync did, kept for a page that missed the event.
#[tauri::command]
pub fn last_sync(syncs: State<Syncs>) -> Option<Report> {
    syncs.last()
}

/// The services, and how the database stands in each.
#[tauri::command(async)]
pub fn sync_status(app: AppHandle) -> Overview {
    app.state::<Services>().overview(&app.state())
}

/// How often a change that waits for a sync to end looks, and how many times.
const PAUSE: Duration = Duration::from_millis(100);
const TRIES: u32 = 600;

/// Runs `change` to the database or to where it syncs while no sync runs, once
/// the one that does ends; a sync asked for meanwhile runs after it, with the
/// change.
pub(crate) fn alone<T>(app: &AppHandle, change: impl FnOnce() -> Result<T, String>) -> Result<T, String> {
    app.state::<Syncs>().alone(TRIES, PAUSE, change, || start(app.clone()))
}

/// Syncs now, waiting for it, after the one that runs, if any.
pub(crate) fn sync_and_wait(app: &AppHandle) {
    app.state::<Syncs>().after_running(TRIES, PAUSE, || sync_once(app, &app.state::<Session>()));
}

/// Forgets what the last syncs did and what they asked: the database, or where
/// it syncs, is another one.
pub(crate) fn forget(app: &AppHandle) {
    app.state::<Syncs>().forget();
    app.state::<Services>().forget();
    app.state::<crate::services::Asking>().forget();
}

/// Syncs now, waiting for it: before a change the remote file must be in step
/// with (see [Syncs::first]). Nothing to do for a database that syncs with nothing.
pub(crate) fn sync_first(app: &AppHandle) -> Result<(), String> {
    if !app.state::<Store>().read(|s| s.syncs()) {
        return Ok(());
    }
    app.state::<Syncs>().first(|| sync_once(app, &app.state::<Session>()), || start(app.clone()))
}

/// Syncs in the background and tells the page (`synced`) what happened.
pub(crate) fn start(app: AppHandle) {
    run(app, true);
}

/// Runs the syncs in the background unless one runs (it goes again then):
/// with the session, or (`unlocked` false) as uploads only.
fn run(app: AppHandle, unlocked: bool) {
    if !app.state::<Syncs>().begin() {
        return;
    }
    tauri::async_runtime::spawn_blocking(move || {
        let locked = Session::default();
        app.state::<Syncs>().drain(|| sync_once(&app, if unlocked { app.state::<Session>().inner() } else { &locked }))
    });
}

/// What a sync did, for the page: the last report, and the services after it.
#[derive(Clone, Serialize)]
struct Synced {
    #[serde(flatten)]
    report: Report,
    #[serde(flatten)]
    services: Overview,
}

/// One sync with `session` ([Syncs::once]), told to the page (`synced`);
/// whether it is settled.
fn sync_once(app: &AppHandle, session: &Session) -> bool {
    let services = app.state::<Services>();
    let (report, settled) = app.state::<Syncs>().once(&services, &app.state::<Store>(), session, || crate::visible::refresh(app));
    if let Some(key_file) = app.state::<crate::services::Asking>().key_taken(session) {
        // The database took the key given for a service's file. Should its key
        // file not be kept now, the unlock screen can choose it.
        let _ = crate::database::take_key(app, key_file.as_ref());
    }
    if let Some(report) = report {
        // A page that is not listening reads it with `last_sync` and `sync_status`.
        let _ = app.emit("synced", Synced { report, services: services.overview(&app.state()) });
    }
    settled
}

/// Going to the background: what has not gone up yet goes now, as an upload
/// only (as when locking; a merge needs the key and waits for the front).
#[tauri::command]
pub fn sync_if_pending(app: AppHandle) {
    upload_pending(app);
}

pub(crate) fn upload_pending(app: AppHandle) {
    let store = app.state::<Store>();
    if !sync::has_pending(&store) {
        return;
    }
    // In case Android stops the app before this upload is through.
    schedule_background_upload(&app, &store);
    run(app, false);
}

/// Asks WorkManager to upload the waiting changes later (`background.rs`):
/// when a change is saved, as the app may go at any moment (Back ends it at
/// once), and again on going to the background or locking.
fn schedule_background_upload(app: &AppHandle, store: &Store) {
    let network = store.read(|s| s.needs_network());
    let Ok(data) = app.path().app_data_dir() else { return };
    // Only a fallback: the upload that follows may well send the changes.
    let _ = app.state::<crate::system::System<Wry>>().schedule_upload(&data.join(crate::app::STATE_FILE).to_string_lossy(), network);
}

/// The background upload with the app running in this process: what has not
/// gone up yet goes now, as an upload only, after a sync that runs (waiting
/// two minutes at most). Whether it is settled ([sync::settled]).
pub(crate) fn upload_pending_now(app: &AppHandle) -> bool {
    let store = app.state::<Store>();
    app.state::<Syncs>().after_running(120, Duration::from_secs(1), || !sync::has_pending(&store) || sync_once(app, &Session::default()))
}

/// How long after the last change it goes up.
const UPLOAD_DELAY: Duration = Duration::from_secs(10);

/// The upload waiting for the last change.
#[derive(Default)]
struct UploadSoon(Latest);

/// A change was saved: should the app go before it is sent, WorkManager
/// sends it later.
pub(crate) fn upload_later(app: &AppHandle) {
    schedule_background_upload(app, &app.state::<Store>());
}

/// Syncs `UPLOAD_DELAY` after the last change. Going to the background first
/// sends it at once (`sync_if_pending`).
pub(crate) fn upload_soon(app: &AppHandle) {
    upload_later(app);
    let wait = app.state::<UploadSoon>().0.next();
    let app = app.clone();
    std::thread::spawn(move || {
        std::thread::sleep(UPLOAD_DELAY);
        if app.state::<UploadSoon>().0.is_latest(wait) {
            start(app);
        }
    });
}

/// The local file the database syncs with, picked again (its access was
/// withdrawn, or it was moved): `None` when cancelled. See [sync::choose_again].
#[tauri::command]
pub async fn choose_file_again(app: AppHandle) -> Result<Option<Status>, String> {
    off_main(move || {
        let Some(picked) = app.state::<documents::Documents<Wry>>().pick_file()? else { return Ok(None) };
        reach_again(&app, Location::Document { uri: picked.uri, name: picked.name }).map(Some)
    })
    .await
}

/// The database syncs with its file at `location` from now on, changes
/// waiting here included; the sync starts at once.
pub(crate) fn reach_again(app: &AppHandle, location: Location) -> Result<Status, String> {
    let (store, session) = (app.state::<Store>(), app.state::<Session>());
    alone(app, || {
        let key = session.read(Vault::snapshot).ok().flatten();
        sync::choose_again(&store, location, key.as_ref()).map(|_| ())
    })?;
    start(app.clone());
    Ok(status_of(&store, &session))
}

/// Puts the database's visible copy into `folder` (in place of where it was).
/// Of a database in no service, it is the file from then on.
#[tauri::command]
pub async fn set_copy_folder(app: AppHandle, folder: documents::Picked) -> Result<Status, String> {
    off_main(move || {
        let store = app.state::<Store>();
        let name = store.read(|s| s.current().filter(|d| d.own_file().is_none()).map(|d| d.sync_name()));
        let name = name.ok_or("This database has a file of its own on this phone already")?;
        alone(&app, || {
            crate::visible::place(&app, &folder.uri, &folder.name, &name)?;
            crate::visible::becomes_the_file(&store)
        })?;
        Ok(status_of(&store, &app.state::<Session>()))
    })
    .await
}
