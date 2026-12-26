//! Cloud stores on the phone (Dropbox, OneDrive, Google Drive), and a WebDAV
//! server, which is connected to with its address and a password
//! ([connect_webdav]). Signing in to a cloud is
//! the core's ([pswm_core::oauth]); the browser comes back to the app's own
//! scheme instead of a loopback address, as registered with each store: a host
//! per store (`io.github.olegg90.pswmanager://dropbox`, `…://onedrive`), and
//! Google's form for an Android client (`io.github.olegg90.pswmanager:/oauth2redirect`).

use crate::app::{adopt, off_main, Status};
use crate::documents::Picked;
use pswm_core::{modules, webdav};
use pswm_core::oauth::Pending;
use pswm_core::remote::{Cloud, CloudFile};
use pswm_core::session::Session;
use pswm_core::store::Store;
use serde::Serialize;
use std::sync::Mutex;
use tauri::{AppHandle, Emitter, Manager};
use tauri_plugin_opener::OpenerExt;

/// The scheme `tauri.conf.json` gives the deep-link plugin.
const SCHEME: &str = "io.github.olegg90.pswmanager";

/// Where the browser comes back to from `cloud`'s sign-in.
fn redirect(cloud: Cloud) -> String {
    match cloud {
        Cloud::Dropbox => format!("{SCHEME}://dropbox"),
        Cloud::OneDrive => format!("{SCHEME}://onedrive"),
        Cloud::Google => format!("{SCHEME}:/oauth2redirect"),
        Cloud::WebDav => unreachable!("a WebDAV server is connected to without the browser"),
    }
}

/// The sign-in waiting for the browser to come back, if one is.
#[derive(Default)]
pub struct SignIn(Mutex<Option<(Cloud, Pending)>>);

/// How a sign-in ended (event `signed-in`).
#[derive(Clone, Serialize)]
struct SignedIn {
    error: Option<String>,
}

/// Sends the browser (the default one) to `cloud`'s sign-in; the answer comes to [on_open_url].
#[tauri::command]
pub fn sign_in(app: AppHandle, cloud: Cloud) -> Result<(), String> {
    // A store turned off in Settings › Modules: no browser opens (#412).
    modules::check_cloud(&app.state::<Store>(), cloud)?;
    let provider = cloud.provider().ok_or("Connect to the WebDAV server with its address and password")?;
    let pending = provider.start(&redirect(cloud))?;
    app.opener().open_url(&pending.url, None::<&str>).map_err(|e| e.to_string())?;
    *app.state::<SignIn>().0.lock().unwrap() = Some((cloud, pending));
    Ok(())
}

/// An address the app was opened with: the end of a sign-in when it comes
/// back to the waiting sign-in's own address.
pub fn on_open_url(app: &AppHandle, url: &str) {
    if !url.starts_with(&format!("{SCHEME}:/")) {
        return;
    }
    let sign_in = app.state::<SignIn>();
    let taken = {
        let mut waiting = sign_in.0.lock().unwrap();
        match waiting.as_ref() {
            // Another store's address, or a stray link: the sign-in goes on waiting.
            Some((cloud, _)) if !url.starts_with(&redirect(*cloud)) => return,
            _ => waiting.take(),
        }
    };
    let Some((cloud, pending)) = taken else {
        // The app was closed while the browser was open: the sign-in starts again.
        let _ = app.emit("signed-in", SignedIn { error: Some("The sign-in was interrupted; sign in again".into()) });
        return;
    };
    let (app, url) = (app.clone(), url.to_string());
    tauri::async_runtime::spawn_blocking(move || {
        // The core checks it answers this sign-in (its state).
        let error = cloud.provider().and_then(|provider| provider.finish(&pending, &url).err());
        let _ = app.emit("signed-in", SignedIn { error });
    });
}

/// Connects to the folder on a WebDAV server with its address and a login,
/// kept once the server lists the folder with it.
#[tauri::command]
pub async fn connect_webdav(app: AppHandle, address: String, user: String, password: String) -> Result<(), String> {
    let password = zeroize::Zeroizing::new(password);
    off_main(move || {
        modules::check_cloud(&app.state::<Store>(), Cloud::WebDav)?;
        // Without the permission Android drops the connection, which reads as
        // a server that does not answer.
        if webdav::on_home_network(&address) && !app.state::<crate::system::System<tauri::Wry>>().local_network()? {
            return Err("PswManager may not reach your home network: allow Nearby devices for it in Android's settings".into());
        }
        webdav::connect(&address, &user, &password).map_err(|e| e.message())
    })
    .await
}

/// The WebDAV server the app is connected to, for the connect form.
#[tauri::command]
pub fn webdav_connection() -> Option<webdav::Connection> {
    webdav::connection()
}

/// The databases in the app's folder in `cloud`.
#[tauri::command]
pub async fn cloud_files(cloud: Cloud) -> Result<Vec<CloudFile>, String> {
    off_main(move || cloud.list().map_err(|e| e.message())).await
}

/// A database chosen, and why its visible copy could not be made, if it could not.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Opened {
    pub status: Status,
    pub copy_problem: Option<String>,
}

/// Makes a database in `cloud` the one on this phone: its working copy is
/// downloaded into the app's storage and syncs with the store from then on
/// (and with the services connected later), and its visible copy goes into
/// `folder`. A copy that cannot be made does not undo the rest: the sync sheet
/// offers the folder again.
#[tauri::command]
pub async fn open_cloud_file(app: AppHandle, cloud: Cloud, file: CloudFile, folder: Picked) -> Result<Opened, String> {
    off_main(move || {
        let name = file.name.clone();
        adopt(&app, cloud.location(file))?;
        let copy_problem = crate::visible::place(&app, &folder.uri, &folder.name, &name).err();
        let status = crate::app::status_of(&app.state::<Store>(), &app.state::<Session>());
        Ok(Opened { status, copy_problem })
    })
    .await
}

