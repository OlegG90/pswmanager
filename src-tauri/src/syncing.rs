//! The services every database is kept in: connected and disconnected, the
//! questions a file met there raises, and a sync now. The syncs themselves run
//! in `sync`; what they do is `pswm_core::services`'.
use crate::databases::{can_switch, choose, key_taken_over, save_as, show_changes, sign_out_unused, Status};
use crate::{pick, sync};
use pswm_core::join::Answer;
use pswm_core::remote::{self, Cloud, CloudFile, Service};
use pswm_core::services::{self, Asking, Going, Services, Step};
use pswm_core::session::Session;
use pswm_core::store::Store;
use pswm_core::{join, modules, oauth, webdav};
use std::path::PathBuf;
use tauri::{AppHandle, Manager, State, Window};
use tauri_plugin_dialog::DialogExt;
use tauri_plugin_opener::OpenerExt;
use zeroize::Zeroizing;

/// Opens a database from a folder (a LAN share, a NAS): the file there is
/// copied to a place this PC keeps, which then syncs with it.
#[tauri::command(async)]
pub fn sync_with_folder(app: AppHandle, window: Window) -> Result<Status, String> {
    can_switch(&app)?;
    let Some(path) = pick(&window, "KeePass database", &["kdbx"])? else { return choose(app, |_| {}) };
    let location = remote::Location::Folder { path };
    let Some(local) = save_as(&app, &window, &location.file_name())? else { return choose(app, |_| {}) };
    sync::start(&app.state::<Store>(), location, local)?;
    sync::reset(&app);
    choose(app, |_| {})
}

/// Signs in to a cloud store in the browser, then lists the databases there. A
/// WebDAV server signs in with [connect_webdav]; here it is only listed.
#[tauri::command(async)]
pub fn sign_in_to_cloud(app: AppHandle, cloud: Cloud) -> Result<Vec<CloudFile>, String> {
    // Also from the settings of an unlocked database; opening one from the
    // store checks the switch itself. A store turned off in Settings › Modules
    // is refused before the browser opens (#412).
    may_sign_in(&app, cloud)?;
    if let Some(provider) = cloud.provider() {
        provider.sign_in(|url| app.opener().open_url(url, None::<&str>).map_err(|e| e.to_string()))?;
    }
    cloud.list().map_err(|e| e.message())
}

/// A store turned off in Settings › Modules (#412), or a sync running, keeps
/// the account as it is.
fn may_sign_in(app: &AppHandle, cloud: Cloud) -> Result<(), String> {
    modules::check_cloud(&app.state::<Store>(), cloud)?;
    if sync::is_running(app) {
        return Err("A sync is running; try again in a moment".into());
    }
    Ok(())
}

/// Connects to the folder on a WebDAV server with its address and a login
/// (kept once the server lists the folder with it), then lists the databases
/// there as [sign_in_to_cloud] does.
#[tauri::command(async)]
pub fn connect_webdav(app: AppHandle, address: String, user: String, password: String) -> Result<Vec<CloudFile>, String> {
    let password = Zeroizing::new(password);
    // Before the login is kept, not only before the files are listed.
    may_sign_in(&app, Cloud::WebDav)?;
    webdav::connect(&address, &user, &password).map_err(|e| e.message())?;
    sign_in_to_cloud(app, Cloud::WebDav)
}

/// The WebDAV server the app is connected to, for the connect form.
#[tauri::command]
pub fn webdav_connection() -> Option<webdav::Connection> {
    webdav::connection()
}

/// The user gave up on a cloud store: stops waiting for the browser, and
/// signs out unless the app is connected to that store.
#[tauri::command(async)]
pub fn cancel_cloud(app: AppHandle, cloud: Cloud) {
    oauth::cancel_sign_in();
    sign_out_unused(&app, vec![cloud]);
}

/// Opens `file` from the cloud store: downloaded to `local`, the file the
/// person chose on this PC, which then syncs with it.
#[tauri::command(async)]
pub fn sync_with_cloud(app: AppHandle, cloud: Cloud, file: CloudFile, local: String) -> Result<Status, String> {
    can_switch(&app)?;
    sync::start(&app.state::<Store>(), cloud.location(file), PathBuf::from(local))?;
    sync::reset(&app);
    choose(app, |_| {})
}

/// A folder to connect; `None` when cancelled.
#[tauri::command(async)]
pub fn pick_folder(window: Window) -> Result<Option<String>, String> {
    let picked = window.dialog().file().set_parent(&window).blocking_pick_folder();
    picked.map(|p| p.into_path().map(|p| p.display().to_string()).map_err(|e| e.to_string())).transpose()
}

/// Connects a service, signed in to already: every database is kept there
/// from now on, the open one at once.
#[tauri::command(async)]
pub fn connect_service(app: AppHandle, service: Service) -> Result<(), String> {
    services::connect(&app.state::<Store>(), service)?;
    sync::request(&app);
    Ok(())
}

/// The databases with changes `service` lacks, to say before disconnecting it.
#[tauri::command(async)]
pub fn disconnect_preview(store: State<Store>, service: Service) -> Vec<String> {
    services::behind_there(&store, &service)
}

/// Forgets a service for every database and signs out of it; the files there stay.
#[tauri::command(async)]
pub fn disconnect_service(app: AppHandle, service: Service) -> Result<(), String> {
    sync::alone(&app, || services::disconnect(&app.state::<Store>(), &service))?;
    sync::reset(&app);
    sync::request(&app);
    Ok(())
}

/// Turns *Sync this database* on or off for the current one; its files in the
/// services stay as they are.
#[tauri::command(async)]
pub fn set_database_sync(app: AppHandle, on: bool) -> Result<(), String> {
    sync::alone(&app, || {
        app.state::<Store>()
            .update(|s| {
                if let Some(d) = s.current_mut() {
                    d.sync_off = !on;
                }
            })
            .map_err(|e| e.to_string())
    })?;
    sync::reset(&app);
    sync::request(&app);
    Ok(())
}

/// What the person has to agree to before databases go to every service;
/// empty when there is nothing to ask.
#[tauri::command(async)]
pub fn every_service_plan(store: State<Store>) -> Result<Vec<Going>, String> {
    services::plan(&store)
}

/// The person agreed: every database is kept in every service.
#[tauri::command(async)]
pub fn start_every_service(app: AppHandle) -> Result<(), String> {
    services::start(&app.state::<Store>())?;
    sync::request(&app);
    Ok(())
}

/// Looks at the open database's file in `service` and says what it asks.
#[tauri::command(async)]
pub fn ask_about_service(app: AppHandle, service: Service) -> Result<Step, String> {
    step(&app, |asking, store, session| asking.ask(store, session, &service))
}

/// The files of other names in `service` the open database may be joined with.
#[tauri::command(async)]
pub fn service_files(store: State<Store>, session: State<Session>, service: Service) -> Result<Vec<CloudFile>, String> {
    join::choices(&store, &session, &service).map_err(services::message)
}

/// Joins the open database with `file`, one of [service_files].
#[tauri::command(async)]
pub fn choose_service_file(app: AppHandle, service: Service, file: CloudFile) -> Result<Step, String> {
    step(&app, |asking, store, session| asking.choose(store, session, &service, file))
}

/// The master password and / or key file of the file asked about.
#[tauri::command(async)]
pub fn give_service_key(app: AppHandle, password: String, key_file: Option<String>) -> Result<Step, String> {
    let password = Zeroizing::new(password);
    let password = Some(password.as_str()).filter(|p| !p.is_empty());
    step(&app, |asking, store, session| asking.give_key(store, session, password, key_file.map(PathBuf::from)))
}

/// What to do with the file asked about.
#[tauri::command(async)]
pub fn answer_service(app: AppHandle, answer: Answer) -> Result<Step, String> {
    step(&app, |asking, store, session| asking.answer(store, session, answer))
}

/// Deletes the file chosen by hand from its service, once the database went there.
#[tauri::command(async)]
pub fn delete_leftover(app: AppHandle) -> Result<(), String> {
    sync::sync_and_wait(&app);
    sync::alone(&app, || app.state::<Asking>().delete(&app.state()))
}

/// One step of a joining, while no sync runs. Once the database joined, the
/// sync that sends it runs, and the database may take the key given.
fn step(app: &AppHandle, take: impl FnOnce(&Asking, &Store, &Session) -> Result<Step, String>) -> Result<Step, String> {
    let (asking, store, session) = (app.state::<Asking>(), app.state::<Store>(), app.state::<Session>());
    let step = sync::alone(app, || take(&asking, &store, &session))?;
    if !matches!(step, Step::Joined { .. }) {
        return Ok(step);
    }
    app.state::<Services>().look_again(&store);
    // The other database may be the open one now, or merged into it.
    show_changes(app, Vec::new());
    let Some((key, key_file)) = asking.take_key() else {
        sync::request(app);
        return Ok(step);
    };
    // The key follows the newer change with the sync's merge.
    sync::sync_and_wait(app);
    if session.read(|v| v.uses_key(&key))?? {
        key_taken_over(app.clone(), key_file)?;
    }
    Ok(step)
}

#[tauri::command(async)]
pub fn sync_now(app: AppHandle) {
    // Asked for by the person: a file refused before is read again.
    app.state::<Services>().look_again(&app.state());
    sync::request(&app);
}

#[tauri::command(async)]
pub fn sync_status(app: AppHandle) -> sync::Shown {
    sync::status(&app)
}
