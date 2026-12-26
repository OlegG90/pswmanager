//! Running syncs in the app: the driver's rules (`sync_driver`) on the app's
//! state, the clock that ticks it, and what the window and the tray show.
//! The sync itself is `pswm_core::sync`.

use crate::settings::Settings;
use crate::sync_driver::{Driver, Host};
use crate::Session;
use pswm_core::dbfile::OpenError;
use pswm_core::store::Store;
use pswm_core::services::{self, Asking, ServiceStatus, Services};
use pswm_core::sync_all::{sync_all, Pass};
// The sync itself, for the rest of the app beside the driver here.
pub use pswm_core::sync::{ensure_working_copy, is_pending, start};
pub use crate::sync_driver::Status;
use serde::Serialize;
use std::sync::Arc;
use std::time::{Duration, Instant};
use tauri::{AppHandle, Emitter, Manager};

/// A change that waits for a sync to end gives up after this long.
const ALONE_WAIT: Duration = Duration::from_secs(60);

/// Quitting waits this long at most for the last upload.
const QUIT_WAIT: Duration = Duration::from_secs(10);

/// What the window shows about syncing: the driver's status line, and the
/// services with how the current database stands in each.
#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Shown {
    #[serde(flatten)]
    status: Status,
    /// The current database's name in every service, and whether it syncs at all.
    sync_name: Option<String>,
    sync_off: bool,
    /// The person agreed that databases go to every service.
    agreed: bool,
    services: Arc<Vec<ServiceStatus>>,
}

/// The app, as the driver sees it.
struct App<'a>(&'a AppHandle);

impl Host for App<'_> {
    fn synced(&self) -> bool {
        self.0.state::<Store>().read(|s| s.syncs())
    }

    fn unlocked(&self) -> bool {
        self.0.state::<Session>().is_unlocked()
    }

    fn check_every(&self) -> Option<Duration> {
        Settings::of(&self.0.state()).sync_every()
    }

    fn now(&self) -> Instant {
        Instant::now()
    }

    fn sync(&self) -> Pass {
        let pass = self.0.state::<Services>().sync(&self.0.state::<Store>(), &self.0.state::<Session>());
        if let Some(changed) = pass.taken() {
            crate::databases::show_changes(self.0, changed.to_vec());
        }
        if let Some(key_file) = self.0.state::<Asking>().key_taken(&self.0.state::<Session>()) {
            // Saved with the next change to the list when it cannot be now.
            let _ = crate::databases::key_taken_over(self.0.clone(), key_file);
        }
        pass
    }

    fn describe(&self, pass: &Pass) -> (String, bool) {
        services::summary(&self.0.state::<Store>(), pass)
    }

    fn show(&self, status: &Status) {
        if let Some(tray) = self.0.tray_by_id("main") {
            let tooltip = if status.remote && !status.text.is_empty() { format!("PswManager — {}", status.text) } else { "PswManager".into() };
            let _ = tray.set_tooltip(Some(tooltip));
        }
        let _ = self.0.emit("sync-status", shown(self.0, status.clone()));
    }

    fn run_in_background(&self) {
        let app = self.0.clone();
        std::thread::spawn(move || driver(&app).run(&App(&app)));
    }
}

fn shown(app: &AppHandle, status: Status) -> Shown {
    let store = app.state::<Store>();
    let (sync_name, sync_off, agreed) = store.read(|s| (s.current().map(|d| d.sync_name()), s.current().is_some_and(|d| d.sync_off), s.every_service));
    Shown { status, sync_name, sync_off, agreed, services: Arc::new(app.state::<Services>().list(&store)) }
}

fn driver(app: &AppHandle) -> tauri::State<'_, Driver> {
    app.state::<Driver>()
}

/// Starts a sync in the background, or one more after the one running.
pub fn request(app: &AppHandle) {
    driver(app).request(&App(app));
}

/// Syncs now, in the calling thread, for a change that needs the remote file
/// in step first; see [Driver::sync_first].
pub fn sync_first(app: &AppHandle) -> Result<(), OpenError> {
    driver(app).sync_first(&App(app))
}

/// Syncs now, in the calling thread, after the one that runs, if any.
pub fn sync_and_wait(app: &AppHandle) {
    let _ = waiting(|| driver(app).run_here(&App(app)));
}

/// Runs `change` to the database or to where it syncs while no sync runs, once
/// the one that does ends; the sync asked for meanwhile starts after it.
pub fn alone<T>(app: &AppHandle, change: impl FnOnce() -> Result<T, String>) -> Result<T, String> {
    let mut change = Some(change);
    // Taken only when no sync runs, which is tried until then.
    waiting(|| driver(app).alone(&App(app), || change.take().map(|change| change())))
        .flatten()
        .unwrap_or_else(|| Err("A sync is running; try again in a moment".into()))
}

/// Tries `once` until it gives something, for [ALONE_WAIT] at most.
fn waiting<T>(mut once: impl FnMut() -> Option<T>) -> Option<T> {
    let until = Instant::now() + ALONE_WAIT;
    loop {
        let done = once();
        if done.is_some() || Instant::now() >= until {
            return done;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
}

pub fn status(app: &AppHandle) -> Shown {
    shown(app, driver(app).status(&App(app)))
}

/// Forgets what the last syncs did (another database was chosen, or where this
/// one syncs changed).
pub fn reset(app: &AppHandle) {
    app.state::<Services>().forget();
    driver(app).reset(&App(app));
}

/// An entry was created, changed or deleted: it goes up shortly.
pub fn upload_soon(app: &AppHandle) {
    driver(app).upload_soon(&App(app));
}

/// Runs the delayed uploads and the regular check while unlocked.
pub fn start_clock(app: AppHandle) {
    std::thread::spawn(move || loop {
        std::thread::sleep(Duration::from_secs(1));
        driver(&app).tick(&App(&app));
    });
}

/// Quits once the last changes went up, waiting a little at most. The wait
/// is off the main thread: the sync reports to the tray, which runs there.
/// The upload does not wait for a sync that runs, which one service that does
/// not answer could hold up.
pub fn quit_after_upload(app: &AppHandle) {
    let uploading = app.clone();
    let upload = std::thread::spawn(move || sync_all(&uploading.state::<Store>(), &Session::default()));
    let app = app.clone();
    std::thread::spawn(move || {
        let until = Instant::now() + QUIT_WAIT;
        while Instant::now() < until && (is_running(&app) || !upload.is_finished()) {
            std::thread::sleep(Duration::from_millis(100));
        }
        app.exit(0);
    });
}

pub fn is_running(app: &AppHandle) -> bool {
    driver(app).is_running()
}
