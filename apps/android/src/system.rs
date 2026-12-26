//! What Android tells the page (`SystemPlugin.kt`): Back, and the screen
//! turning off; and what the app asks of Android: the background upload,
//! whether its screens may be captured, the phone's autofill service, and
//! reaching the home network.

use serde::{Deserialize, Serialize};
use tauri::plugin::{Builder, PluginHandle, TauriPlugin};
use tauri::{Manager, Runtime};

pub struct System<R: Runtime>(PluginHandle<R>);

pub fn init<R: Runtime>() -> TauriPlugin<R> {
    Builder::new("system")
        .setup(|app, api| {
            let handle = api.register_android_plugin("io.github.olegg90.pswmanager", "SystemPlugin")?;
            app.manage(System(handle));
            Ok(())
        })
        .build()
}

/// Whether the phone can autofill, and whether PswManager is its autofill service (#236).
#[derive(Serialize, Deserialize)]
pub struct AutofillStatus {
    pub supported: bool,
    pub enabled: bool,
}

#[derive(Deserialize)]
struct Granted {
    granted: bool,
}

#[derive(Serialize)]
struct UploadArgs<'a> {
    state: &'a str,
    network: bool,
}

impl<R: Runtime> System<R> {
    /// Asks the plugin to do `method`, which answers nothing.
    fn run(&self, method: &str, args: impl Serialize) -> Result<(), String> {
        self.0.run_mobile_plugin::<serde_json::Value>(method, args).map(|_| ()).map_err(|e| e.to_string())
    }

    /// The app's window follows the *Allow screenshots* setting at once
    /// (other screens read it as they open).
    pub fn apply_screenshots(&self) -> Result<(), String> {
        self.run("applyScreenshots", ())
    }

    pub fn autofill_status(&self) -> Result<AutofillStatus, String> {
        self.0.run_mobile_plugin("autofillStatus", ()).map_err(|e| e.to_string())
    }

    /// Opens Android's choice of autofill service, with PswManager offered.
    pub fn choose_autofill(&self) -> Result<(), String> {
        self.run("chooseAutofill", ())
    }

    /// Whether the app may reach the home network, asking the user the first
    /// time (Android 17 blocks it until then). Waits for the answer: not on
    /// the main thread.
    pub fn local_network(&self) -> Result<bool, String> {
        let answer: Granted = self.0.run_mobile_plugin("localNetwork", ()).map_err(|e| e.to_string())?;
        Ok(answer.granted)
    }

    /// Asks WorkManager to upload what the state file `state` says is waiting,
    /// once there is a network if it needs a `network` (`UploadWorker.kt`).
    pub fn schedule_upload(&self, state: &str, network: bool) -> Result<(), String> {
        self.run("scheduleUpload", UploadArgs { state, network })
    }
}
