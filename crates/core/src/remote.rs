//! Where a synced database lives besides this PC: a store the app reads and
//! writes whole files in, each version marked by a revision.

use crate::clouds;
use crate::modules;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use synckit::{Kind, Precondition, Revision, Store, StoreError};

/// Why talking to a store failed.
#[derive(Debug, PartialEq)]
pub enum RemoteError {
    /// The remote file is no longer at the revision the upload expected.
    Changed,
    /// The store cannot be reached now; trying again later may work.
    Offline(String),
    /// The account needs signing in again.
    SignIn(String),
    Failed(String),
}

impl RemoteError {
    pub fn message(&self) -> String {
        match self {
            RemoteError::Changed => "The remote file changed meanwhile".into(),
            RemoteError::Offline(message) | RemoteError::SignIn(message) | RemoteError::Failed(message) => message.clone(),
        }
    }
}

/// One remote file.
pub trait Remote: Send + Sync {
    /// The file's current revision, or `None` when there is no file.
    fn revision(&self) -> Result<Option<String>, RemoteError>;
    /// The file and its revision.
    fn download(&self) -> Result<(Vec<u8>, String), RemoteError>;
    /// Replaces the file if it is still at `expected` (`None`: there is no
    /// file yet), and returns the new revision; otherwise [RemoteError::Changed].
    fn upload(&self, bytes: &[u8], expected: Option<&str>) -> Result<String, RemoteError>;
    /// The file as SyncKit's store reaches it, for the sync ([crate::file_sync]).
    fn file_store(&self) -> Result<FileStore, RemoteError>;
}

/// A remote file in one of SyncKit's stores.
pub struct FileStore {
    pub store: Arc<dyn Store>,
    /// The file's path in the store.
    pub path: String,
    /// The store's failure as the app says it.
    pub error: fn(StoreError) -> RemoteError,
}

impl FileStore {
    /// Fails when several files go by the name, as Google Drive allows: the
    /// store reaches only one of them, and another may hold what it lacks.
    pub fn only_one(&self) -> Result<(), RemoteError> {
        if self.store.several(&self.path).map_err(self.error)? {
            return Err(RemoteError::Failed(format!("{} holds several files named {}: rename or delete all but one", self.store.label(), self.path)));
        }
        Ok(())
    }
}

/// Which store a database is synced with, as the state file keeps it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum Location {
    /// A file in a folder: a LAN share, a NAS, another drive.
    Folder { path: PathBuf },
    /// A file in the app's Dropbox folder, by its path there (`/base.kdbx`).
    Dropbox { path: String },
    /// A file in the Drive's PswManager folder, by its name there. A state
    /// kept before the clouds went through SyncKit has the file's id too,
    /// which is no longer read.
    GoogleDrive { name: String },
    /// A file in OneDrive's app folder, by its name there (an item id kept
    /// before is no longer read).
    OneDrive { name: String },
    /// A document the platform reaches by a reference ([crate::documents]); `name` is for people.
    Document { uri: String, name: String },
    /// A file in the folder on the WebDAV server the app is connected to, by
    /// its name there ([crate::webdav]).
    #[serde(rename = "webdav")]
    WebDav { name: String },
}

/// A place that holds databases for the app, several of them if need be, each
/// a file under its own name.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum Service {
    /// A folder: a LAN share, a NAS, another drive. Each is a service of its own.
    Folder { path: PathBuf },
    /// A cloud account, or the WebDAV folder the app is connected to.
    Cloud { cloud: Cloud },
}

impl PartialEq for Service {
    /// A folder is the same in any letter case, as Windows sees it.
    fn eq(&self, other: &Service) -> bool {
        match (self, other) {
            (Service::Folder { path }, Service::Folder { path: other }) => crate::dbfile::same_file(path, other),
            (Service::Cloud { cloud }, Service::Cloud { cloud: other }) => cloud == other,
            _ => false,
        }
    }
}

impl Service {
    /// The store it is in.
    fn plugin(&self) -> &'static dyn modules::StorePlugin {
        plugin(self.id())
    }

    /// Its store's id, as [Cloud::id].
    pub fn id(&self) -> &'static str {
        match self {
            Service::Folder { .. } => FOLDER,
            Service::Cloud { cloud } => cloud.id(),
        }
    }

    /// For messages: "the folder", "Dropbox".
    pub fn name(&self) -> &'static str {
        self.plugin().name()
    }

    /// The databases there; a folder that cannot be reached is offline, never empty.
    pub fn list(&self) -> Result<Vec<CloudFile>, RemoteError> {
        match self {
            Service::Folder { path } => {
                let folder = synckit::Folder::new(path).map_err(RemoteError::Failed)?;
                named(database_names(folder.list("").map_err(remote_error)?))
            }
            Service::Cloud { cloud } => cloud.list(),
        }
    }

    /// For lists and status lines: "Dropbox", "Folder Passwords".
    pub fn title(&self) -> String {
        match self {
            Service::Folder { path } => format!("Folder {}", path.file_name().map_or_else(|| path.display().to_string(), |n| n.to_string_lossy().into_owned())),
            Service::Cloud { .. } => self.plugin().title().into(),
        }
    }

    /// [Service::title] with where it is: the folder's path, the server's address.
    pub fn describe(&self) -> String {
        match self {
            Service::Folder { path } => format!("Folder {}", path.display()),
            Service::Cloud { cloud: Cloud::WebDav } => crate::webdav::connection().map_or_else(|| self.title(), |c| format!("{} {}", self.title(), c.address)),
            Service::Cloud { .. } => self.title(),
        }
    }

    /// Where a database named `name` is there.
    pub(crate) fn file(&self, name: &str) -> Location {
        let id = if matches!(self, Service::Cloud { cloud: Cloud::Dropbox }) { dropbox_path(name) } else { name.into() };
        self.location(CloudFile { id, name: name.into() })
    }

    pub fn location(&self, file: CloudFile) -> Location {
        match self {
            Service::Folder { path } => Location::Folder { path: path.join(file.name) },
            Service::Cloud { cloud } => cloud.location(file),
        }
    }

    /// [Cloud::create], in a folder too.
    pub fn create(&self, name: &str, bytes: &[u8]) -> Result<(Location, String), RemoteError> {
        match self {
            Service::Folder { path } => {
                let folder = Folder { path: path.join(name) };
                let revision = folder.upload(bytes, None)?;
                Ok((Location::Folder { path: folder.path }, revision))
            }
            Service::Cloud { cloud } => cloud.create(name, bytes),
        }
    }
}

/// A store one signs in to: a cloud in the browser, a WebDAV server with its
/// address and a password.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Cloud {
    Dropbox,
    Google,
    #[serde(rename = "onedrive")]
    OneDrive,
    #[serde(rename = "webdav")]
    WebDav,
}

/// A database file in a cloud store: its id there (a path for Dropbox, else
/// its name) and name.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CloudFile {
    pub id: String,
    pub name: String,
}

impl Cloud {
    /// This store's id, as a [modules::StorePlugin] names it and the settings
    /// name a disabled store (`stores:dropbox`, …).
    pub fn id(self) -> &'static str {
        match self {
            Cloud::Dropbox => DROPBOX,
            Cloud::Google => GOOGLE,
            Cloud::OneDrive => ONEDRIVE,
            Cloud::WebDav => WEBDAV,
        }
    }

    /// How it signs in, in the browser; `None` for a WebDAV server, which is
    /// connected to with its address and a password ([crate::webdav::connect]).
    pub fn provider(self) -> Option<&'static crate::oauth::Provider> {
        plugin(self.id()).provider()
    }

    /// For messages: "Dropbox", "the WebDAV server".
    pub fn name(self) -> &'static str {
        plugin(self.id()).name()
    }

    /// Forgets the account: the refresh token, or the WebDAV login.
    pub fn sign_out(self) {
        match self.provider() {
            Some(provider) => provider.sign_out(),
            None => crate::webdav::disconnect(),
        }
    }

    /// The databases the app can reach there.
    pub fn list(self) -> Result<Vec<CloudFile>, RemoteError> {
        plugin(self.id()).list()
    }

    pub fn location(self, file: CloudFile) -> Location {
        match self {
            Cloud::Dropbox => Location::Dropbox { path: file.id },
            Cloud::Google => Location::GoogleDrive { name: file.name },
            Cloud::OneDrive => Location::OneDrive { name: file.name },
            Cloud::WebDav => Location::WebDav { name: file.name },
        }
    }

    /// Uploads a new file there and returns where it is and its revision;
    /// one of that name already there is never replaced ([RemoteError::Changed]).
    pub fn create(self, name: &str, bytes: &[u8]) -> Result<(Location, String), RemoteError> {
        plugin(self.id()).create(name, bytes)
    }
}

impl Location {
    /// The cloud store this is in; `None` for a folder or a document.
    pub fn cloud(&self) -> Option<Cloud> {
        match self {
            Location::Folder { .. } | Location::Document { .. } => None,
            Location::Dropbox { .. } => Some(Cloud::Dropbox),
            Location::GoogleDrive { .. } => Some(Cloud::Google),
            Location::OneDrive { .. } => Some(Cloud::OneDrive),
            Location::WebDav { .. } => Some(Cloud::WebDav),
        }
    }

    /// The service this file is in; `None` for a file that is one database's
    /// own, not a place for others: a document, and on Android, which has no
    /// LAN folders, a file reached by its path.
    pub fn service(&self) -> Option<Service> {
        match self {
            Location::Document { .. } => None,
            Location::Folder { .. } if cfg!(target_os = "android") => None,
            Location::Folder { path } => Some(Service::Folder { path: path.parent().unwrap_or(Path::new("")).to_path_buf() }),
            _ => self.cloud().map(|cloud| Service::Cloud { cloud }),
        }
    }

    pub fn open(&self) -> Box<dyn Remote> {
        plugin(self.kind()).open(self)
    }

    /// The remote file's name, which the working copy takes.
    pub fn file_name(&self) -> String {
        match self {
            Location::Folder { path } => file_name(path),
            Location::Dropbox { path } => file_name(Path::new(path.rsplit('/').next().unwrap_or_default())),
            Location::GoogleDrive { name } | Location::OneDrive { name } | Location::Document { name, .. } | Location::WebDav { name } => {
                file_name(Path::new(name))
            }
        }
    }

    /// For the window: what kind of store this is.
    pub fn kind(&self) -> &'static str {
        match self {
            Location::Folder { .. } => "folder",
            Location::Dropbox { .. } => "dropbox",
            Location::GoogleDrive { .. } => "google",
            Location::OneDrive { .. } => "onedrive",
            Location::Document { .. } => "document",
            Location::WebDav { .. } => "webdav",
        }
    }

    /// For the window: where the database is synced to.
    pub fn describe(&self) -> String {
        plugin(self.kind()).describe(self)
    }

    /// For status lines: "the folder", "Dropbox".
    pub fn name(&self) -> &'static str {
        plugin(self.kind()).name()
    }
}

/// The store ids, as [Location::kind] and a [modules::StorePlugin]'s id name them.
const FOLDER: &str = "folder";
const DROPBOX: &str = "dropbox";
const GOOGLE: &str = "google";
const ONEDRIVE: &str = "onedrive";
const DOCUMENT: &str = "document";
const WEBDAV: &str = "webdav";

/// The built-in store plugins, one per [Location] kind.
pub(crate) fn store_plugins() -> &'static [&'static dyn modules::StorePlugin] {
    static PLUGINS: &[&'static dyn modules::StorePlugin] = &[&FolderPlugin, &DropboxPlugin, &GooglePlugin, &OneDrivePlugin, &WebDavPlugin, &DocumentPlugin];
    PLUGINS
}

/// The plugin for `id`, which is a [Location] kind or a [Cloud] id; every id
/// has one, as [store_plugins] lists them.
fn plugin(id: &str) -> &'static dyn modules::StorePlugin {
    store_plugins().iter().find(|plugin| plugin.id() == id).copied().expect("a plugin for every store kind")
}

/// A database file in a cloud's app folder, by its name there.
fn in_cloud(cloud: Cloud, name: &str) -> clouds::InCloud {
    clouds::InCloud { cloud, name: name.to_string() }
}

/// A file's path in Dropbox's app folder, which is flat: `/` and its name.
fn dropbox_path(name: &str) -> String {
    format!("/{name}")
}

/// Files a store finds by their names: each one's id is its name.
fn named(names: Vec<String>) -> Result<Vec<CloudFile>, RemoteError> {
    Ok(names.into_iter().map(|name| CloudFile { id: name.clone(), name }).collect())
}

struct FolderPlugin;
struct DropboxPlugin;
struct GooglePlugin;
struct OneDrivePlugin;
struct DocumentPlugin;
struct WebDavPlugin;

impl modules::StorePlugin for FolderPlugin {
    fn id(&self) -> &'static str {
        FOLDER
    }
    fn title(&self) -> &'static str {
        "Folder"
    }
    fn hint(&self) -> &'static str {
        "A database file in a folder on this PC, a NAS or a LAN share."
    }
    fn needs_network(&self) -> bool {
        false
    }
    fn optional(&self) -> bool {
        false
    }
    fn list(&self) -> Result<Vec<CloudFile>, RemoteError> {
        Err(RemoteError::Failed("A folder has no list of databases".into()))
    }
    fn create(&self, _name: &str, _bytes: &[u8]) -> Result<(Location, String), RemoteError> {
        Err(RemoteError::Failed("A file in a folder is not created here".into()))
    }
    fn open(&self, location: &Location) -> Box<dyn Remote> {
        let Location::Folder { path } = location else { unreachable!("the folder plugin opens a folder") };
        Box::new(Folder { path: path.clone() })
    }
    fn provider(&self) -> Option<&'static crate::oauth::Provider> {
        None
    }
    fn describe(&self, location: &Location) -> String {
        let Location::Folder { path } = location else { unreachable!("the folder plugin describes a folder") };
        path.display().to_string()
    }
    fn name(&self) -> &'static str {
        "the folder"
    }
}

impl modules::StorePlugin for DropboxPlugin {
    fn id(&self) -> &'static str {
        DROPBOX
    }
    fn title(&self) -> &'static str {
        "Dropbox"
    }
    fn hint(&self) -> &'static str {
        "A database file in your Dropbox account."
    }
    fn needs_network(&self) -> bool {
        true
    }
    fn list(&self) -> Result<Vec<CloudFile>, RemoteError> {
        Ok(clouds::list_databases(Cloud::Dropbox)?.into_iter().map(|name| CloudFile { id: dropbox_path(&name), name }).collect())
    }
    fn create(&self, name: &str, bytes: &[u8]) -> Result<(Location, String), RemoteError> {
        let revision = in_cloud(Cloud::Dropbox, name).upload(bytes, None)?;
        Ok((Location::Dropbox { path: dropbox_path(name) }, revision))
    }
    fn open(&self, location: &Location) -> Box<dyn Remote> {
        let Location::Dropbox { path } = location else { unreachable!("the Dropbox plugin opens a Dropbox file") };
        Box::new(in_cloud(Cloud::Dropbox, path.trim_start_matches('/')))
    }
    fn provider(&self) -> Option<&'static crate::oauth::Provider> {
        Some(&crate::dropbox::DROPBOX)
    }
    fn describe(&self, location: &Location) -> String {
        let Location::Dropbox { path } = location else { unreachable!("the Dropbox plugin describes a Dropbox file") };
        format!("Dropbox: {path}")
    }
    fn name(&self) -> &'static str {
        "Dropbox"
    }
}

impl modules::StorePlugin for GooglePlugin {
    fn id(&self) -> &'static str {
        GOOGLE
    }
    fn title(&self) -> &'static str {
        "Google Drive"
    }
    fn hint(&self) -> &'static str {
        "A database file in your Google Drive."
    }
    fn needs_network(&self) -> bool {
        true
    }
    fn list(&self) -> Result<Vec<CloudFile>, RemoteError> {
        named(clouds::list_databases(Cloud::Google)?)
    }
    fn create(&self, name: &str, bytes: &[u8]) -> Result<(Location, String), RemoteError> {
        let revision = in_cloud(Cloud::Google, name).upload(bytes, None)?;
        Ok((Location::GoogleDrive { name: name.to_string() }, revision))
    }
    fn open(&self, location: &Location) -> Box<dyn Remote> {
        let Location::GoogleDrive { name } = location else { unreachable!("the Google Drive plugin opens a Drive file") };
        Box::new(in_cloud(Cloud::Google, name))
    }
    fn provider(&self) -> Option<&'static crate::oauth::Provider> {
        Some(&crate::google::GOOGLE)
    }
    fn describe(&self, location: &Location) -> String {
        let Location::GoogleDrive { name } = location else { unreachable!("the Google Drive plugin describes a Drive file") };
        format!("Google Drive: {}/{name}", crate::google::FOLDER)
    }
    fn name(&self) -> &'static str {
        "Google Drive"
    }
}

impl modules::StorePlugin for OneDrivePlugin {
    fn id(&self) -> &'static str {
        ONEDRIVE
    }
    fn title(&self) -> &'static str {
        "OneDrive"
    }
    fn hint(&self) -> &'static str {
        "A database file in your OneDrive."
    }
    fn needs_network(&self) -> bool {
        true
    }
    fn list(&self) -> Result<Vec<CloudFile>, RemoteError> {
        named(clouds::list_databases(Cloud::OneDrive)?)
    }
    fn create(&self, name: &str, bytes: &[u8]) -> Result<(Location, String), RemoteError> {
        let revision = in_cloud(Cloud::OneDrive, name).upload(bytes, None)?;
        Ok((Location::OneDrive { name: name.to_string() }, revision))
    }
    fn open(&self, location: &Location) -> Box<dyn Remote> {
        let Location::OneDrive { name } = location else { unreachable!("the OneDrive plugin opens a OneDrive file") };
        Box::new(in_cloud(Cloud::OneDrive, name))
    }
    fn provider(&self) -> Option<&'static crate::oauth::Provider> {
        Some(&crate::onedrive::ONEDRIVE)
    }
    fn describe(&self, location: &Location) -> String {
        let Location::OneDrive { name } = location else { unreachable!("the OneDrive plugin describes a OneDrive file") };
        format!("OneDrive: {}/{name}", crate::onedrive::FOLDER)
    }
    fn name(&self) -> &'static str {
        "OneDrive"
    }
}

impl modules::StorePlugin for WebDavPlugin {
    fn id(&self) -> &'static str {
        WEBDAV
    }
    fn title(&self) -> &'static str {
        "WebDAV"
    }
    fn hint(&self) -> &'static str {
        "A database file in a folder on a WebDAV server, such as a NAS."
    }
    fn needs_network(&self) -> bool {
        true
    }
    fn list(&self) -> Result<Vec<CloudFile>, RemoteError> {
        named(crate::webdav::list_databases()?)
    }
    fn create(&self, name: &str, bytes: &[u8]) -> Result<(Location, String), RemoteError> {
        let revision = crate::webdav::WebDavFile { name: name.to_string() }.upload(bytes, None)?;
        Ok((Location::WebDav { name: name.to_string() }, revision))
    }
    fn open(&self, location: &Location) -> Box<dyn Remote> {
        let Location::WebDav { name } = location else { unreachable!("the WebDAV plugin opens a WebDAV file") };
        Box::new(crate::webdav::WebDavFile { name: name.clone() })
    }
    fn provider(&self) -> Option<&'static crate::oauth::Provider> {
        None
    }
    fn describe(&self, location: &Location) -> String {
        let Location::WebDav { name } = location else { unreachable!("the WebDAV plugin describes a WebDAV file") };
        match crate::webdav::connection() {
            Some(connection) => format!("WebDAV: {}/{name}", connection.address.trim_end_matches('/')),
            None => format!("WebDAV: {name}"),
        }
    }
    fn name(&self) -> &'static str {
        "the WebDAV server"
    }
}

impl modules::StorePlugin for DocumentPlugin {
    fn id(&self) -> &'static str {
        DOCUMENT
    }
    fn title(&self) -> &'static str {
        "Document"
    }
    fn hint(&self) -> &'static str {
        "A database file the platform reaches by a document reference (Android)."
    }
    fn needs_network(&self) -> bool {
        false
    }
    fn optional(&self) -> bool {
        false
    }
    fn list(&self) -> Result<Vec<CloudFile>, RemoteError> {
        Err(RemoteError::Failed("A document has no list of databases".into()))
    }
    fn create(&self, _name: &str, _bytes: &[u8]) -> Result<(Location, String), RemoteError> {
        Err(RemoteError::Failed("A document is not created here".into()))
    }
    fn open(&self, location: &Location) -> Box<dyn Remote> {
        let Location::Document { uri, name } = location else { unreachable!("the document plugin opens a document") };
        Box::new(crate::documents::DocumentFile { uri: uri.clone(), name: name.clone() })
    }
    fn provider(&self) -> Option<&'static crate::oauth::Provider> {
        None
    }
    fn describe(&self, location: &Location) -> String {
        let Location::Document { name, .. } = location else { unreachable!("the document plugin describes a document") };
        name.clone()
    }
    fn name(&self) -> &'static str {
        "the file"
    }
}

/// A file's name, or `database.kdbx` for a path without one.
pub fn file_name(path: &Path) -> String {
    path.file_name().map(|n| n.to_string_lossy().into_owned()).filter(|n| !n.is_empty()).unwrap_or_else(|| "database.kdbx".into())
}

/// A file in a folder, reached through SyncKit's folder store; its revision
/// is the SHA-256 of its content, as the sync state has always kept it.
pub struct Folder {
    pub path: PathBuf,
}

impl Folder {
    /// SyncKit's store on the file's folder, and the file's name in it.
    fn store(&self) -> Result<(synckit::Folder, String), RemoteError> {
        let not_a_file = || RemoteError::Failed(format!("{} is not a file in a folder", self.path.display()));
        let name = self.path.file_name().ok_or_else(not_a_file)?.to_string_lossy().into_owned();
        let parent = self.path.parent().ok_or_else(not_a_file)?;
        Ok((synckit::Folder::new(parent).map_err(RemoteError::Failed)?, name))
    }
}

impl Remote for Folder {
    fn revision(&self) -> Result<Option<String>, RemoteError> {
        let (store, name) = self.store()?;
        match store.get(&name) {
            Ok((_, revision)) => Ok(Some(revision_text(revision))),
            // A missing file in a folder that is there: nothing uploaded yet.
            // A folder that is not there is offline, never empty.
            Err(e) if e.kind == Kind::NotFound => Ok(None),
            Err(e) => Err(remote_error(e)),
        }
    }

    fn download(&self) -> Result<(Vec<u8>, String), RemoteError> {
        let (store, name) = self.store()?;
        let (bytes, revision) = store.get(&name).map_err(remote_error)?;
        Ok((bytes, revision_text(revision)))
    }

    /// SyncKit writes a temporary file and renames it over the file, so a
    /// reader never sees half of it. It compares the content just before:
    /// another device writing in between is not caught, which one person's
    /// devices rarely do.
    fn upload(&self, bytes: &[u8], expected: Option<&str>) -> Result<String, RemoteError> {
        let (store, name) = self.store()?;
        let when = expected.map_or(Precondition::IfAbsent, |text| Precondition::IfMatch(revision_of(text)));
        store.put(&name, bytes, when).map(revision_text).map_err(remote_error)
    }

    fn file_store(&self) -> Result<FileStore, RemoteError> {
        let (store, path) = self.store()?;
        Ok(FileStore { store: Arc::new(store), path, error: remote_error })
    }
}

/// A SyncKit revision as the sync state keeps it: an ETag as the server
/// gives it (`W/` marking a weak one), a content hash as hex, as a folder's
/// revisions have always been kept.
pub(crate) fn revision_text(revision: Revision) -> String {
    match revision {
        Revision::Strong(tag) | Revision::Hash(tag) => tag,
        Revision::Weak(tag) => format!("W/{tag}"),
    }
}

/// The revision [revision_text] kept: a content hash is 64 hex digits, an
/// ETag is quoted.
pub(crate) fn revision_of(text: &str) -> Revision {
    if text.len() == 64 && text.bytes().all(|b| b.is_ascii_hexdigit()) {
        Revision::Hash(text.to_string())
    } else {
        Revision::from_etag(text)
    }
}

/// A SyncKit store failure as the app's. Whatever the disk or the share
/// answers (a share dropped mid-read, a full drive) is offline, as it always
/// was for a folder: it may pass, and the sync tries again.
/// The database files among a store folder's entries, by name, sorted as
/// people read them.
pub(crate) fn database_names(entries: Vec<synckit::Entry>) -> Vec<String> {
    let mut names: Vec<String> = entries.into_iter().map(|e| e.name).filter(|n| n.to_lowercase().ends_with(".kdbx")).collect();
    names.sort_by_key(|n| n.to_lowercase());
    names
}

pub(crate) fn remote_error(e: StoreError) -> RemoteError {
    match e.kind {
        Kind::Changed => RemoteError::Changed,
        Kind::SignIn | Kind::NotConnected => RemoteError::SignIn(e.message),
        // A certificate turned down, or a login that may not do this, does
        // not pass by trying again.
        Kind::NotFound | Kind::Data | Kind::Unsupported | Kind::Certificate | Kind::Forbidden => RemoteError::Failed(e.message),
        _ => RemoteError::Offline(e.message),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_folder_uploads_only_over_the_expected_revision() {
        let dir = tempfile::tempdir().unwrap();
        let folder = Folder { path: dir.path().join("base.kdbx") };
        assert_eq!(folder.revision(), Ok(None));
        let first = folder.upload(b"one", None).unwrap();
        assert_eq!(folder.download().unwrap(), (b"one".to_vec(), first.clone()));
        assert_eq!(folder.upload(b"two", None), Err(RemoteError::Changed));
        let second = folder.upload(b"two", Some(&first)).unwrap();
        assert_eq!(folder.upload(b"three", Some(&first)), Err(RemoteError::Changed));
        assert_eq!(folder.revision(), Ok(Some(second)));
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1, "a temporary file or folder was left behind");
    }

    #[test]
    fn a_folder_keeps_the_revisions_it_always_had() {
        // The sync state of a database linked before SyncKit names its file
        // by the hash of its content; the store must name it the same way.
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("base.kdbx");
        std::fs::write(&path, b"linked before").unwrap();
        let linked = crate::dbfile::hash_hex(b"linked before");
        let folder = Folder { path };
        assert_eq!(folder.revision(), Ok(Some(linked.clone())));
        assert!(folder.upload(b"next", Some(&linked)).is_ok());
    }

    #[test]
    fn revisions_read_back_as_they_were() {
        let hash = crate::dbfile::hash_hex(b"base");
        for revision in [Revision::Hash(hash), Revision::Strong("\"abc\"".into()), Revision::Weak("\"abc\"".into())] {
            assert_eq!(revision_of(&revision_text(revision.clone())), revision);
        }
    }

    #[test]
    fn a_webdav_location_keeps_its_shape_in_the_state_file() {
        let location = Location::WebDav { name: "base.kdbx".into() };
        let text = serde_json::to_string(&location).unwrap();
        assert_eq!(text, r#"{"kind":"webdav","name":"base.kdbx"}"#);
        assert_eq!(serde_json::from_str::<Location>(&text).unwrap(), location);
        assert_eq!(location.cloud(), Some(Cloud::WebDav));
        assert_eq!(location.kind(), Cloud::WebDav.id());
    }

    #[test]
    fn a_path_without_a_folder_fails_instead_of_panicking() {
        let folder = Folder { path: PathBuf::from("base.kdbx") };
        assert!(matches!(folder.revision(), Err(RemoteError::Failed(_))));
    }

    #[test]
    fn a_folder_that_is_not_there_is_offline() {
        let dir = tempfile::tempdir().unwrap();
        let folder = Folder { path: dir.path().join("gone").join("base.kdbx") };
        assert!(matches!(folder.revision(), Err(RemoteError::Offline(_))));
        assert!(matches!(folder.upload(b"one", None), Err(RemoteError::Offline(_))));
        assert!(!dir.path().join("gone").exists(), "the folder was made");
    }

    #[test]
    fn a_cloud_file_kept_by_its_id_before_is_read_by_its_name() {
        let kept = r#"{"kind":"oneDrive","id":"01ABC","name":"base.kdbx"}"#;
        assert_eq!(serde_json::from_str::<Location>(kept).unwrap(), Location::OneDrive { name: "base.kdbx".into() });
        let kept = r#"{"kind":"googleDrive","id":"1xyz","name":"base.kdbx"}"#;
        assert_eq!(serde_json::from_str::<Location>(kept).unwrap(), Location::GoogleDrive { name: "base.kdbx".into() });
    }

    #[test]
    fn every_location_kind_has_its_plugin() {
        let locations = [
            Location::Folder { path: PathBuf::from("a.kdbx") },
            Location::Dropbox { path: "/a.kdbx".into() },
            Location::GoogleDrive { name: "a.kdbx".into() },
            Location::OneDrive { name: "a.kdbx".into() },
            Location::Document { uri: "content://a".into(), name: "a.kdbx".into() },
            Location::WebDav { name: "a.kdbx".into() },
        ];
        for location in locations {
            assert!(store_plugins().iter().any(|plugin| plugin.id() == location.kind()), "{} has a plugin", location.kind());
            assert!(!location.name().is_empty());
            assert!(!location.describe().is_empty());
            let _ = location.open();
        }
    }
}
