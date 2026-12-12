//! Folders and files the user picks, through Android's Storage Access
//! Framework (`DocumentsPlugin.kt`). The core reaches documents through
//! [pswm_core::documents], which this installs at start.

use base64::Engine;
use pswm_core::documents::{self, DocumentError, DocumentStore};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use std::path::Path;
use tauri::plugin::mobile::PluginInvokeError;
use tauri::plugin::{Builder, PluginHandle, TauriPlugin};
use tauri::{Manager, Runtime};
use zeroize::Zeroizing;

const B64: base64::engine::GeneralPurpose = base64::engine::general_purpose::STANDARD;

/// A file or folder the app reaches by its path (browsed with All files access,
/// #207): `file://` and the path as it is, not encoded. Everything else is a
/// document of the Storage Access Framework.
pub fn local(uri: &str) -> Option<&Path> {
    uri.strip_prefix("file://").map(Path::new)
}

/// Whether `name` is a name, not a path: the one rule for a file in any
/// folder, picked or browsed (#379). A name a file already has is taken as it
/// is (Android allows spaces around it, and `\`).
fn is_name(name: &str) -> bool {
    !name.is_empty() && name != "." && name != ".." && !name.contains(['/', '\0'])
}

/// A file's name the user gives (a key file, an export…): trimmed, a name
/// ([is_name]), and without `\`, which other systems take for a folder.
pub(crate) fn file_name(name: &str) -> Result<String, String> {
    let name = name.trim();
    if !is_name(name) || name.contains('\\') {
        return Err("Give the file a name (without / or \\)".into());
    }
    Ok(name.to_string())
}

/// `name` in a folder reached by its path: a name, not a path.
fn in_folder(dir: &Path, name: &str) -> Result<std::path::PathBuf, String> {
    if !is_name(name) {
        return Err(format!("{name} is not a file's name"));
    }
    Ok(dir.join(name))
}

/// [local]'s URI for `path`.
pub fn path_uri(path: &Path) -> String {
    format!("file://{}", path.display())
}

/// A file read by its path failed: said so when All files access is off.
fn path_error(path: &Path, e: std::io::Error) -> String {
    if e.kind() == std::io::ErrorKind::PermissionDenied {
        format!("All files access is off: turn it on again for PswManager to reach {}", path.display())
    } else {
        format!("Cannot reach {}: {e}", path.display())
    }
}

/// The plugin, kept in the app's state and installed as the core's document store.
pub struct Documents<R: Runtime>(PluginHandle<R>);

pub fn init<R: Runtime>() -> TauriPlugin<R> {
    Builder::new("documents")
        .setup(|app, api| {
            let handle = api.register_android_plugin("io.github.olegg90.pswmanager", "DocumentsPlugin")?;
            documents::install(Box::new(Documents(handle.clone())));
            app.manage(Documents(handle));
            Ok(())
        })
        .build()
}

/// A folder or file the user picked; its access is kept across runs.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Picked {
    pub uri: String,
    pub name: String,
}

#[derive(Serialize)]
struct UriArgs<'a> {
    uri: &'a str,
}

#[derive(Serialize)]
struct WriteArgs<'a> {
    uri: &'a str,
    data: String,
}

#[derive(Serialize)]
struct ChildArgs<'a> {
    folder: &'a str,
    name: &'a str,
    create: bool,
}

#[derive(Deserialize)]
struct ChildAnswer {
    uri: Option<String>,
}

#[derive(Deserialize)]
struct PickAnswer {
    uri: Option<String>,
    #[serde(default)]
    name: String,
    /// Bytes, for a file picked to read; -1 when the provider does not say.
    #[serde(default)]
    size: i64,
}

#[derive(Deserialize)]
struct Content {
    data: Option<String>,
}

/// The plugin's failure; access withdrawn comes with the code `withdrawn`.
fn failure(error: PluginInvokeError) -> DocumentError {
    match error {
        PluginInvokeError::InvokeRejected(e) if e.code.as_deref() == Some("withdrawn") => DocumentError::Withdrawn,
        error => DocumentError::Failed(error.to_string()),
    }
}

impl<R: Runtime> Documents<R> {
    fn call<T: DeserializeOwned>(&self, method: &str, args: impl Serialize) -> Result<T, DocumentError> {
        self.0.run_mobile_plugin(method, args).map_err(failure)
    }

    fn pick(&self, method: &str) -> Result<Option<Picked>, String> {
        let answer: PickAnswer = self.call(method, ())?;
        Ok(answer.uri.map(|uri| Picked { uri, name: answer.name }))
    }

    /// Hands a file in the app's cache to another app.
    pub fn open_file(&self, path: &std::path::Path) -> Result<(), String> {
        #[derive(Serialize)]
        struct Args<'a> {
            path: &'a str,
        }
        self.call::<serde_json::Value>("openFile", Args { path: &path.to_string_lossy() })?;
        Ok(())
    }

    /// A `.kdbx` the user picks; `None` when they cancelled.
    pub fn pick_file(&self) -> Result<Option<Picked>, String> {
        self.pick("pickFile")
    }

    /// A file the user picks to attach, read once: its name and content;
    /// `None` when they cancelled. A file too big to attach is refused before
    /// it is read, when the provider tells its size.
    pub fn pick_to_read(&self) -> Result<Option<(String, Vec<u8>)>, String> {
        self.read_picked("pickToRead", pswm_core::edit::check_size)
    }

    /// What the QR code the camera reads holds (`ScanActivity.kt`, #280);
    /// `None` when the user went back. A refused permission is an error.
    pub fn scan_qr(&self) -> Result<Option<Zeroizing<String>>, String> {
        #[derive(Deserialize)]
        struct Scanned {
            text: Option<String>,
        }
        Ok(self.call::<Scanned>("scanQr", ())?.text.map(Zeroizing::new))
    }

    /// A picture the user picks (a TOTP QR code), read once as
    /// [Documents::pick_to_read] reads a file.
    pub fn pick_image(&self) -> Result<Option<(String, Vec<u8>)>, String> {
        self.read_picked("pickImage", pswm_core::qr::check_size)
    }

    /// The picker `method` opens, and the file picked; `check_size` refuses
    /// one too big before it is read.
    fn read_picked(&self, method: &str, check_size: fn(u64) -> Result<(), String>) -> Result<Option<(String, Vec<u8>)>, String> {
        let answer: PickAnswer = self.call(method, ())?;
        let Some(uri) = answer.uri else { return Ok(None) };
        if let Ok(size) = u64::try_from(answer.size) {
            check_size(size)?;
        }
        let content = self.read(&uri)?.ok_or(format!("Cannot read {}", answer.name))?;
        Ok(Some((answer.name, content)))
    }

    /// Where to save a new file, picked with Android's save picker (`name`
    /// suggested); `None` when they cancelled. No lasting access is kept.
    pub fn pick_to_save(&self, name: &str) -> Result<Option<String>, String> {
        #[derive(Serialize)]
        struct Args<'a> {
            name: &'a str,
        }
        Ok(self.call::<PickAnswer>("pickToSave", Args { name })?.uri)
    }

    /// Whether the app may read any file on the phone's storage (All files
    /// access); `None` when this build cannot have it (the Play build).
    pub fn all_files_access(&self) -> Result<Option<bool>, String> {
        #[derive(Deserialize)]
        struct Access {
            granted: bool,
            offered: bool,
        }
        let access = self.call::<Access>("allFilesAccess", ())?;
        Ok(access.offered.then_some(access.granted))
    }

    /// Opens Android's page that turns All files access on for this app.
    pub fn ask_all_files_access(&self) -> Result<(), String> {
        self.call::<serde_json::Value>("askAllFilesAccess", ())?;
        Ok(())
    }

    /// The names of the files in a picked folder.
    pub fn files(&self, folder: &str) -> Result<Vec<String>, String> {
        if let Some(dir) = local(folder) {
            let entries = std::fs::read_dir(dir).map_err(|e| path_error(dir, e))?;
            return Ok(entries.flatten().filter(|e| e.file_type().is_ok_and(|t| t.is_file())).map(|e| e.file_name().to_string_lossy().into_owned()).collect());
        }
        #[derive(Serialize)]
        struct Args<'a> {
            folder: &'a str,
        }
        #[derive(Deserialize)]
        struct Names {
            names: Vec<String>,
        }
        Ok(self.call::<Names>("files", Args { folder })?.names)
    }

    /// A folder the user picks; `None` when they cancelled.
    pub fn pick_folder(&self) -> Result<Option<Picked>, String> {
        self.pick("pickFolder")
    }

    /// The document named `name` in a picked folder, made when it is not there.
    pub fn child(&self, folder: &str, name: &str) -> Result<String, String> {
        if let Some(dir) = local(folder) {
            let path = in_folder(dir, name)?;
            if !path.exists() {
                std::fs::File::create(&path).map_err(|e| path_error(&path, e))?;
            }
            return Ok(path_uri(&path));
        }
        let answer: ChildAnswer = self.call("child", ChildArgs { folder, name, create: true })?;
        answer.uri.ok_or_else(|| format!("Cannot make {name} in the folder"))
    }

    /// The document named `name` in a picked folder, if it is there.
    pub fn find(&self, folder: &str, name: &str) -> Result<Option<String>, String> {
        if let Some(dir) = local(folder) {
            let path = in_folder(dir, name)?;
            return Ok(path.exists().then(|| path_uri(&path)));
        }
        Ok(self.call::<ChildAnswer>("child", ChildArgs { folder, name, create: false })?.uri)
    }
}

impl<R: Runtime> DocumentStore for Documents<R> {
    fn read(&self, uri: &str) -> Result<Option<Vec<u8>>, DocumentError> {
        if let Some(path) = local(uri) {
            return match std::fs::read(path) {
                Ok(bytes) => Ok(Some(bytes)),
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
                Err(e) => Err(DocumentError::Failed(path_error(path, e))),
            };
        }
        let content: Content = self.call("read", UriArgs { uri })?;
        content.data.map(|data| B64.decode(data).map_err(|e| DocumentError::Failed(e.to_string()))).transpose()
    }

    fn write(&self, uri: &str, bytes: &[u8]) -> Result<(), DocumentError> {
        if let Some(path) = local(uri) {
            return std::fs::write(path, bytes).map_err(|e| DocumentError::Failed(path_error(path, e)));
        }
        self.call::<serde_json::Value>("write", WriteArgs { uri, data: B64.encode(bytes) }).map(|_| ())
    }
}
