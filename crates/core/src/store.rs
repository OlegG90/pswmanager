use crate::dbfile::{replace_file, same_file, sibling};
use crate::identity::Identity;
use crate::remote::{file_name, Location, Service};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

/// Everything the app remembers between runs, kept in one JSON file.
/// Never a password or a secret; of the database, only its name and
/// description, for the unlock screen, and its ids, for a locked sync.
#[derive(Debug, Default, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct State {
    /// Owned by the frontend; the backend stores it as-is.
    pub settings: Map<String, Value>,
    /// The databases the app knows.
    pub databases: Vec<Known>,
    /// The services the app is connected to, in the order they were; without
    /// `every_service`, those the databases sync with ([State::keep_services]).
    pub services: Vec<Service>,
    /// Every database is kept in every service ([crate::services]): the person
    /// agreed to it, or there was nothing to ask. A service then stays
    /// connected when no database uses it.
    pub every_service: bool,
    /// The file of the one the unlock screen opens.
    pub current: Option<PathBuf>,
    pub window: Option<WindowGeometry>,
    /// The one database of an older state file, read into `databases` once.
    #[serde(skip_serializing, rename = "database")]
    old_database: Option<PathBuf>,
    #[serde(skip_serializing, rename = "remote")]
    old_remote: Option<Remote>,
    #[serde(skip_serializing, rename = "keyFile")]
    old_key_file: Option<PathBuf>,
}

/// A database in the list: its file, the key file used with it, the remote
/// files it is synced with, and its name and description as last unlocked
/// (the file is encrypted: the unlock screen cannot read them).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(from = "KnownInFile", into = "KnownInFile")]
pub struct Known {
    pub file: PathBuf,
    pub key_file: Option<PathBuf>,
    /// Its file in each service, one at most in each, and on the phone the
    /// document that is its own.
    remotes: Vec<Remote>,
    /// The name of its file in every service, kept from its first sync on
    /// ([Known::sync_name]).
    sync_name: Option<String>,
    /// *Sync this database* turned off: its remote files stay as they are.
    pub sync_off: bool,
    /// The ids it went by when it was last unlocked ([crate::identity]): while
    /// it is locked, a remote file on a new key is told from another database.
    pub(crate) ids: Vec<String>,
    pub name: Option<String>,
    pub description: Option<String>,
    /// Where and how often its file is copied ([crate::backup]).
    pub backup: Option<Backup>,
}

/// [Known] as the state file has it. Versions of the app before `remotes` read
/// and write `remote` alone, and drop what they do not know: it is written for
/// them too, so that a database goes on syncing there, and read when there is
/// no `remotes`, as they leave the file.
#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct KnownInFile {
    file: PathBuf,
    key_file: Option<PathBuf>,
    remote: Option<Remote>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    remotes: Option<Vec<Remote>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    sync_name: Option<String>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    sync_off: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    ids: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    description: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    backup: Option<Backup>,
}

impl From<KnownInFile> for Known {
    fn from(read: KnownInFile) -> Self {
        let remotes = read.remotes.unwrap_or_else(|| read.remote.into_iter().collect());
        let sync_name = read.sync_name.or_else(|| remotes.first().map(|r| r.location.file_name()));
        Known {
            file: read.file,
            key_file: read.key_file,
            remotes,
            sync_name,
            sync_off: read.sync_off,
            ids: read.ids,
            name: read.name,
            description: read.description,
            backup: read.backup,
        }
    }
}

impl From<Known> for KnownInFile {
    fn from(known: Known) -> Self {
        KnownInFile {
            // None when its sync is off: an older version would go on with it.
            remote: known.remote().cloned(),
            remotes: Some(known.remotes).filter(|r| !r.is_empty()),
            file: known.file,
            key_file: known.key_file,
            sync_name: known.sync_name,
            sync_off: known.sync_off,
            ids: known.ids,
            name: known.name,
            description: known.description,
            backup: known.backup,
        }
    }
}

/// A database's backup: the folder its copy goes to, how often (0: never),
/// when it last went (seconds since 1970) and why the last try failed.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Backup {
    pub folder: Option<PathBuf>,
    pub every_days: u32,
    pub last: Option<u64>,
    pub error: Option<String>,
}

impl Known {
    pub(crate) fn new(file: PathBuf, key_file: Option<PathBuf>, remote: Option<Remote>) -> Self {
        let mut known =
            Known { file, key_file, remotes: Vec::new(), sync_name: None, sync_off: false, ids: Vec::new(), name: None, description: None, backup: None };
        known.set_remote(remote);
        known
    }

    /// The remote files it is synced with: while its sync is off, only the
    /// document that is its own.
    pub fn syncing(&self) -> &[Remote] {
        if self.sync_off { &self.remotes[..self.own_file().into_iter().count()] } else { &self.remotes }
    }

    /// The document that is its own, in no service, which comes first: on the
    /// phone, the file it was opened from, or its copy once no service is left.
    pub fn own_file(&self) -> Option<&Remote> {
        self.remotes.first().filter(|r| r.location.service().is_none())
    }

    /// Makes `remote`, in no service, the document that is its own, beside its
    /// files in the services. Its sync name stays.
    pub fn set_own_file(&mut self, remote: Remote) {
        self.sync_name = Some(self.sync_name());
        let had = self.own_file().is_some();
        self.remotes.splice(..usize::from(had), [remote]);
    }

    /// The first remote file it is synced with, if any.
    pub fn remote(&self) -> Option<&Remote> {
        self.syncing().first()
    }

    /// Every remote file it has, also while its sync is off.
    pub fn remotes(&self) -> &[Remote] {
        &self.remotes
    }

    /// Its file in `service`, when it has joined it.
    pub fn file_in(&self, service: &Service) -> Option<&Location> {
        self.remotes.iter().map(|r| &r.location).find(|l| l.service().as_ref() == Some(service))
    }

    /// Whether `service` is the folder its own file is in, which it cannot sync with.
    pub(crate) fn lives_in(&self, service: &Service) -> bool {
        matches!(service, Service::Folder { path } if self.file.parent().is_some_and(|own| same_file(own, path)))
    }

    pub(crate) fn remotes_mut(&mut self) -> &mut [Remote] {
        &mut self.remotes
    }

    /// Syncs it with `remote` as well, in place of the file it had in the same
    /// service. The first one settles its sync name: its local file's.
    pub(crate) fn join(&mut self, remote: Remote) {
        self.sync_name = Some(self.sync_name());
        let service = remote.location.service();
        let same_place = |r: &Remote| r.location == remote.location || service.is_some() && r.location.service() == service;
        match self.remotes.iter_mut().find(|r| same_place(r)) {
            Some(there) => *there = remote,
            None => self.remotes.push(remote),
        }
    }

    /// Whether `other` is this database, as far as is known while it is
    /// locked; true when it was not unlocked since the app keeps its ids.
    pub(crate) fn is_same(&self, other: &Identity) -> bool {
        Identity::from_ids(&self.ids).is_none_or(|ours| ours.is_same(other))
    }

    /// Keeps the ids of the database, unlocked now; true when they changed.
    pub(crate) fn remember_ids(&mut self, now: &Identity) -> bool {
        let ids = now.to_ids();
        let changed = ids != self.ids;
        self.ids = ids;
        changed
    }

    /// Syncs it with `remote` alone from now on, or with nothing. Its sync
    /// name is the remote file's; the same file reached again, or a document
    /// of its own in place of a service, leaves the name it has.
    pub fn set_remote(&mut self, remote: Option<Remote>) {
        match &remote {
            None => self.sync_name = None,
            Some(remote) => {
                let keeps_name = self.remotes.iter().any(|r| r.location == remote.location) || remote.location.service().is_none();
                if self.sync_name.is_none() || !keeps_name {
                    self.sync_name = Some(remote.location.file_name());
                }
                self.sync_off = false;
            }
        }
        self.remotes = remote.into_iter().collect();
    }

    /// The name of its file in every service: its local file's until it first
    /// syncs, and the same from then on, as other devices look for that name.
    pub fn sync_name(&self) -> String {
        self.sync_name.clone().unwrap_or_else(|| file_name(&self.file))
    }

    /// The database's name, or its file's when it has none.
    pub fn title(&self) -> String {
        self.name.clone().unwrap_or_else(|| file_name(&self.file))
    }

    /// Remembers the database's name and description (empty: none); true
    /// when they changed.
    pub fn remember(&mut self, name: &str, description: &str) -> bool {
        let non_empty = |text: &str| Some(text.to_string()).filter(|t| !t.is_empty());
        let (name, description) = (non_empty(name), non_empty(description));
        let changed = (&name, &description) != (&self.name, &self.description);
        (self.name, self.description) = (name, description);
        changed
    }
}

impl State {
    /// The database the unlock screen opens.
    pub fn current(&self) -> Option<&Known> {
        let file = self.current.as_ref()?;
        self.databases.iter().find(|d| &d.file == file)
    }

    /// Where the current database is synced to, if anywhere.
    pub fn remote(&self) -> Option<&Remote> {
        self.current()?.remote()
    }

    /// Whether an upload of the current database can do nothing without a
    /// network: every file it syncs with is in a cloud store.
    pub fn needs_network(&self) -> bool {
        self.current().is_some_and(|d| !d.syncing().is_empty() && d.syncing().iter().all(|r| r.location.cloud().is_some()))
    }

    pub fn current_mut(&mut self) -> Option<&mut Known> {
        let file = self.current.clone()?;
        self.databases.iter_mut().find(|d| d.file == file)
    }

    /// Makes `file` the current database, adding it (without sync) if the
    /// list does not have it yet.
    pub fn select(&mut self, file: PathBuf) -> &mut Known {
        if !self.databases.iter().any(|d| d.file == file) {
            self.databases.push(Known::new(file.clone(), None, None));
        }
        self.current = Some(file.clone());
        self.databases.iter_mut().find(|d| d.file == file).expect("just added")
    }

    /// True when a database in the list (other than `except`'s) has the file
    /// at `path`, in any letter case.
    pub fn lists(&self, path: &Path, except: Option<&Path>) -> bool {
        self.databases.iter().any(|d| Some(d.file.as_path()) != except && same_file(&d.file, path))
    }

    /// What the copy kept of the file at `location` is named by
    /// ([crate::dbfile::remote_bak]): the store's kind, and a number for a LAN
    /// folder after the first.
    pub fn copy_tag(&self, location: &Location) -> String {
        let kind = location.kind();
        let folders: Vec<_> = self.services.iter().filter(|s| matches!(s, Service::Folder { .. })).collect();
        let before = match location.service() {
            Some(service @ Service::Folder { .. }) => folders.iter().position(|s| **s == service).unwrap_or(folders.len()),
            _ => 0,
        };
        if before == 0 { kind.into() } else { format!("{kind}-{}", before + 1) }
    }

    /// The other database that keeps `file`'s from joining a service, if any:
    /// two cannot have one file there. The one that syncs has the name before
    /// one that does not yet, and of two that do not, the first in the list;
    /// of two that sync already, in different services, neither joins another.
    pub fn name_taken_by(&self, file: &Path) -> Option<&Known> {
        let at = self.databases.iter().position(|d| d.file == file)?;
        let known = &self.databases[at];
        let name = known.sync_name().to_lowercase();
        self.databases.iter().enumerate().find_map(|(i, other)| {
            let first = !other.remotes.is_empty() || (known.remotes.is_empty() && i < at);
            (i != at && first && other.sync_name().to_lowercase() == name).then_some(other)
        })
    }

    /// The database whose file was `from` is now at `to`; it stays current
    /// if it was. Its sync name stays, unless another database has it too:
    /// then renaming is how it gets one of its own.
    pub fn rename(&mut self, from: &Path, to: PathBuf) {
        let shared = self.name_taken_by(from).is_some();
        if let Some(known) = self.databases.iter_mut().find(|d| d.file == from) {
            known.file = to.clone();
            if shared && known.sync_name.is_some() {
                known.sync_name = Some(file_name(&to));
            }
        }
        if self.current.as_deref() == Some(from) {
            self.current = Some(to);
        }
    }

    /// Forgets `service` for every database; the files they had there.
    pub(crate) fn disconnect(&mut self, service: &Service) -> Vec<(PathBuf, Location)> {
        self.services.retain(|s| s != service);
        let mut left = Vec::new();
        for known in &mut self.databases {
            let (there, others) = std::mem::take(&mut known.remotes).into_iter().partition::<Vec<_>, _>(|r| r.location.service().as_ref() == Some(service));
            known.remotes = others;
            left.extend(there.into_iter().map(|r| (known.file.clone(), r.location)));
        }
        left
    }

    /// Forgets `file`; the next database in the list becomes current.
    pub fn remove(&mut self, file: &Path) {
        self.databases.retain(|d| d.file != file);
        if self.current.as_deref() == Some(file) {
            self.current = self.databases.first().map(|d| d.file.clone());
        }
    }

    /// Keeps the services the databases sync with among the connected ones, and
    /// those alone until services are connected apart from databases.
    fn keep_services(&mut self) {
        let used: Vec<Service> = self.databases.iter().flat_map(|d| &d.remotes).filter_map(|r| r.location.service()).collect();
        self.services.retain(|s| self.every_service || used.contains(s));
        for service in used {
            if !self.services.contains(&service) {
                self.services.push(service);
            }
        }
    }

    /// An older state file kept one database: it becomes a list of one. One
    /// that an older version wrote has no services: they are the databases'.
    fn upgrade(&mut self) {
        if let Some(file) = self.old_database.take() {
            if self.databases.is_empty() {
                let (key_file, remote) = (self.old_key_file.take(), self.old_remote.take());
                self.databases.push(Known::new(file.clone(), key_file, remote));
                self.current = Some(file);
            }
        }
        self.old_remote = None;
        self.old_key_file = None;
        self.keep_services();
    }
}

/// A remote file the working copy is synced with, and where the last sync
/// left them.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Remote {
    pub location: Location,
    /// The remote file's revision at the last sync; `None` before the first
    /// upload, or when the file was gone.
    pub revision: Option<String>,
    /// The working copy's hash (hex SHA-256) at the last sync: when the
    /// file's hash differs, it changed since.
    pub synced: Option<String>,
}

/// Window placement in logical pixels.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct WindowGeometry {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
    pub maximized: bool,
}

pub struct Store {
    path: PathBuf,
    state: Mutex<State>,
}

impl Store {
    /// Loads the state file. A missing file gives an empty state; a corrupt
    /// one is moved aside to `<name>.bak` rather than silently overwritten.
    pub fn load(path: PathBuf) -> Self {
        let state = match fs::read_to_string(&path) {
            Ok(text) => serde_json::from_str(&text)
                .map(|mut state: State| {
                    state.upgrade();
                    state
                })
                .unwrap_or_else(|_| {
                    let _ = fs::rename(&path, path.with_extension("json.bak"));
                    State::default()
                }),
            Err(_) => State::default(),
        };
        Store { path, state: Mutex::new(state) }
    }

    /// The folder the state file lives in; the icon cache sits beside it.
    pub fn dir(&self) -> &Path {
        self.path.parent().unwrap_or(Path::new("."))
    }

    pub fn read<R>(&self, f: impl FnOnce(&State) -> R) -> R {
        f(&self.state.lock().unwrap())
    }

    /// Applies a change and writes the whole state to disk.
    pub fn update(&self, f: impl FnOnce(&mut State)) -> io::Result<()> {
        self.update_if(|state| {
            f(state);
            true
        })
    }

    /// Applies a change, and writes the state to disk only when `f` says
    /// it changed something.
    pub fn update_if(&self, f: impl FnOnce(&mut State) -> bool) -> io::Result<()> {
        let mut state = self.state.lock().unwrap();
        if !f(&mut state) {
            return Ok(());
        }
        state.keep_services();
        write_atomically(&self.path, &serde_json::to_vec_pretty(&*state)?)
    }
}

/// Creates the folder if needed, and replaces the file whole.
pub fn write_atomically(path: &Path, bytes: &[u8]) -> io::Result<()> {
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir)?;
    }
    replace_file(path, &sibling(path, ".tmp"), bytes)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn missing_file_gives_empty_state() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::load(dir.path().join("pswm.json"));
        assert_eq!(store.read(State::clone), State::default());
    }

    #[test]
    fn updates_survive_reload() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("nested").join("pswm.json");
        let store = Store::load(path.clone());
        store.update(|s| s.select(PathBuf::from(r"C:\Vault\base.kdbx")).key_file = Some("k.key".into())).unwrap();
        let reloaded = Store::load(path);
        let current = reloaded.read(|s| s.current().cloned()).unwrap();
        assert_eq!(current.file, PathBuf::from(r"C:\Vault\base.kdbx"));
        assert_eq!(current.key_file, Some("k.key".into()));
        assert_eq!(reloaded.dir(), dir.path().join("nested"));
    }

    #[test]
    fn an_older_state_file_becomes_a_list_of_one() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("pswm.json");
        fs::write(&path, r#"{"database":"C:\\a.kdbx","keyFile":"C:\\a.key","remote":{"location":{"kind":"folder","path":"D:\\a.kdbx"},"revision":"r","synced":"h"}}"#).unwrap();
        let store = Store::load(path.clone());
        let state = store.read(State::clone);
        assert_eq!(state.databases.len(), 1);
        let current = state.current().unwrap();
        assert_eq!((current.file.to_str(), current.key_file.as_deref().and_then(Path::to_str)), (Some(r"C:\a.kdbx"), Some(r"C:\a.key")));
        assert_eq!(current.remote().unwrap().revision.as_deref(), Some("r"));
        // Written back in the new shape only.
        store.update(|_| {}).unwrap();
        let text = fs::read_to_string(&path).unwrap();
        assert!(text.contains("databases") && !text.contains("\"database\""), "{text}");
    }

    #[test]
    fn selecting_adds_and_removing_moves_on() {
        let mut state = State::default();
        state.select("a.kdbx".into());
        state.select("b.kdbx".into());
        state.select("a.kdbx".into());
        assert_eq!(state.databases.len(), 2);
        assert_eq!(state.current.as_deref(), Some(Path::new("a.kdbx")));
        state.remove(Path::new("a.kdbx"));
        assert_eq!(state.current.as_deref(), Some(Path::new("b.kdbx")));
        state.remove(Path::new("b.kdbx"));
        assert_eq!(state.current, None);
    }

    #[test]
    fn a_database_is_titled_by_its_name_or_its_file() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("pswm.json");
        let store = Store::load(path.clone());
        store.update(|s| {
            s.select(PathBuf::from(r"C:\Vault\base.kdbx"));
        })
        .unwrap();
        assert_eq!(store.read(|s| s.current().unwrap().title()), "base.kdbx");
        // No name kept: none written.
        assert!(!fs::read_to_string(&path).unwrap().contains("\"name\""));
        store.update(|s| s.current_mut().unwrap().name = Some("Home".into())).unwrap();
        assert_eq!(Store::load(path).read(|s| s.current().unwrap().title()), "Home");
    }

    #[test]
    fn a_renamed_file_keeps_its_place_and_sync() {
        let mut state = State::default();
        state.select("a.kdbx".into()).key_file = Some("a.key".into());
        state.select("b.kdbx".into());
        state.select("a.kdbx".into());
        state.rename(Path::new("a.kdbx"), "home.kdbx".into());
        assert_eq!(state.current.as_deref(), Some(Path::new("home.kdbx")));
        let files: Vec<_> = state.databases.iter().map(|d| d.file.clone()).collect();
        assert_eq!(files, [PathBuf::from("home.kdbx"), PathBuf::from("b.kdbx")]);
        assert_eq!(state.current().unwrap().key_file.as_deref(), Some(Path::new("a.key")));
    }

    fn synced_with(location: Location) -> Option<Remote> {
        Some(Remote { location, revision: Some("r".into()), synced: Some("h".into()) })
    }

    fn dropbox(name: &str) -> Option<Remote> {
        synced_with(Location::Dropbox { path: format!("/{name}") })
    }

    fn folder(path: &str) -> Option<Remote> {
        synced_with(Location::Folder { path: path.into() })
    }

    /// A state with a database per file, each synced with what is beside it.
    fn listing(databases: &[(&str, Option<Remote>)]) -> State {
        let databases = databases.iter().map(|(file, remote)| Known::new(file.into(), None, remote.clone())).collect();
        State { databases, ..State::default() }
    }

    fn taken_by(state: &State, file: &str) -> Option<String> {
        state.name_taken_by(Path::new(file)).map(|d| d.file.display().to_string())
    }

    #[test]
    fn a_state_with_one_remote_per_database_becomes_a_list_of_services() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("pswm.json");
        fs::write(&path, r#"{"databases":[
            {"file":"local.kdbx","keyFile":"a.key","remote":{"location":{"kind":"dropbox","path":"/base.kdbx"},"revision":"r","synced":"h"},"name":"Home"},
            {"file":"work.kdbx","keyFile":null,"remote":{"location":{"kind":"dropbox","path":"/work.kdbx"},"revision":null,"synced":null}},
            {"file":"alone.kdbx","keyFile":null,"remote":null}
        ],"current":"local.kdbx"}"#).unwrap();
        let read = Store::load(path.clone()).read(State::clone);
        assert_eq!(read.services, [Service::Cloud { cloud: crate::remote::Cloud::Dropbox }]);
        let first = read.current().unwrap();
        assert_eq!((first.remotes(), first.remote()), (dropbox("base.kdbx").as_slice(), dropbox("base.kdbx").as_ref()));
        assert_eq!((first.name.as_deref(), first.key_file.as_deref()), (Some("Home"), Some(Path::new("a.key"))));
        let names: Vec<_> = read.databases.iter().map(Known::sync_name).collect();
        assert_eq!(names, ["base.kdbx", "work.kdbx", "alone.kdbx"]);
        assert!(read.databases.iter().all(|d| !d.sync_off));
        // Written in the new shape, it reads the same.
        Store::load(path.clone()).update(|_| {}).unwrap();
        assert_eq!(Store::load(path).read(State::clone), read);
    }

    #[test]
    fn an_older_version_goes_on_with_the_state_and_what_it_leaves_is_read_again() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("pswm.json");
        let store = Store::load(path.clone());
        store
            .update(|s| {
                *s = listing(&[("here.kdbx", dropbox("base.kdbx")), ("kept.kdbx", dropbox("kept.kdbx"))]);
                s.databases[1].sync_off = true;
            })
            .unwrap();
        // What an older version knows, which it requires; the rest it drops.
        let mut state: Value = serde_json::from_str(&fs::read_to_string(&path).unwrap()).unwrap();
        state.as_object_mut().unwrap().remove("services").unwrap();
        for known in state["databases"].as_array_mut().unwrap() {
            let known = known.as_object_mut().unwrap();
            known.retain(|key, _| ["file", "keyFile", "remote"].contains(&key.as_str()));
            assert_eq!(known.len(), 3);
        }
        assert_eq!(state["databases"][0]["remote"]["location"]["path"], "/base.kdbx");
        assert!(state["databases"][1]["remote"].is_null(), "a database kept out of sync stays out of it there");
        state["databases"][0]["remote"]["revision"] = "r2".into();
        fs::write(&path, state.to_string()).unwrap();
        let read = Store::load(path).read(State::clone);
        assert_eq!(read.databases[0].remote().unwrap().revision.as_deref(), Some("r2"), "where the older version got to");
        assert_eq!(read.databases[0].sync_name(), "base.kdbx");
        assert_eq!(read.services.len(), 1);
    }

    #[test]
    fn services_are_those_the_databases_sync_with() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::load(dir.path().join("pswm.json"));
        let service = |path: &str| Service::Folder { path: path.into() };
        store.update(|s| *s = listing(&[("a.kdbx", folder("nas/a.kdbx")), ("b.kdbx", folder("NAS/b.kdbx")), ("c.kdbx", folder("usb/c.kdbx"))])).unwrap();
        assert_eq!(store.read(|s| s.services.clone()), [service("nas"), service("usb")]);
        store.update(|s| s.remove(Path::new("a.kdbx"))).unwrap();
        assert_eq!(store.read(|s| s.services.clone()), [service("nas"), service("usb")]);
        store.update(|s| s.databases[0].set_remote(None)).unwrap();
        assert_eq!(store.read(|s| s.services.clone()), [service("usb")]);
        // A document is its database's own.
        let document = Location::Document { uri: "content://1".into(), name: "d.kdbx".into() };
        store.update(|s| s.select("d.kdbx".into()).set_remote(synced_with(document))).unwrap();
        assert_eq!(store.read(|s| s.services.clone()), [service("usb")]);
    }

    #[test]
    fn the_sync_name_is_kept_from_the_first_sync_on() {
        let mut state = listing(&[("a.kdbx", None)]);
        state.rename(Path::new("a.kdbx"), "home.kdbx".into());
        assert_eq!(state.databases[0].sync_name(), "home.kdbx", "the file's, while it does not sync");
        state.databases[0].set_remote(dropbox("base.kdbx"));
        state.rename(Path::new("home.kdbx"), "mine.kdbx".into());
        assert_eq!(state.databases[0].sync_name(), "base.kdbx");
        // A document of its own in the service's place, chosen again under another name.
        state.databases[0].set_remote(synced_with(Location::Document { uri: "content://1".into(), name: "copy.kdbx".into() }));
        assert_eq!(state.databases[0].sync_name(), "base.kdbx");
        state.databases[0].set_remote(folder("nas/other.kdbx"));
        assert_eq!(state.databases[0].sync_name(), "other.kdbx");
        state.databases[0].set_remote(None);
        assert_eq!(state.databases[0].sync_name(), "mine.kdbx");
    }

    #[test]
    fn a_sync_name_in_use_is_free_again_after_a_rename() {
        // One that syncs has the name before one that does not, wherever they are listed.
        let mut state = listing(&[("x/base.kdbx", None), ("y/BASE.kdbx", None), ("z/z.kdbx", dropbox("Base.kdbx"))]);
        assert_eq!(taken_by(&state, "z/z.kdbx"), None);
        assert!(taken_by(&state, "x/base.kdbx").is_some());
        state.remove(Path::new("z/z.kdbx"));
        assert_eq!(taken_by(&state, "x/base.kdbx"), None);
        assert_eq!(taken_by(&state, "y/BASE.kdbx").as_deref(), Some("x/base.kdbx"));
        state.rename(Path::new("y/BASE.kdbx"), "y/work.kdbx".into());
        assert_eq!(taken_by(&state, "y/work.kdbx"), None);
    }

    #[test]
    fn two_that_sync_under_one_name_go_on_until_one_is_renamed() {
        let mut state = listing(&[("a.kdbx", dropbox("base.kdbx")), ("b.kdbx", folder("nas/base.kdbx"))]);
        assert_eq!(taken_by(&state, "a.kdbx").as_deref(), Some("b.kdbx"));
        assert_eq!(taken_by(&state, "b.kdbx").as_deref(), Some("a.kdbx"));
        state.rename(Path::new("b.kdbx"), "work.kdbx".into());
        assert_eq!(state.databases[1].sync_name(), "work.kdbx");
        assert_eq!(state.databases[1].remote(), folder("nas/base.kdbx").as_ref(), "its store is the same");
        assert_eq!((taken_by(&state, "a.kdbx"), taken_by(&state, "work.kdbx")), (None, None));
        state.rename(Path::new("work.kdbx"), "again.kdbx".into());
        assert_eq!(state.databases[1].sync_name(), "work.kdbx");
    }

    #[test]
    fn a_database_kept_out_of_sync_keeps_its_files() {
        let mut state = listing(&[("a.kdbx", dropbox("base.kdbx"))]);
        state.databases[0].sync_off = true;
        assert_eq!((state.databases[0].remote(), state.databases[0].remotes().len()), (None, 1));
        assert_eq!(state.databases[0].sync_name(), "base.kdbx");
    }

    #[test]
    fn a_database_keeps_its_own_document_beside_the_services() {
        let document = |uri: &str| synced_with(Location::Document { uri: uri.into(), name: "phone.kdbx".into() }).unwrap();
        let mut state = listing(&[("a.kdbx", dropbox("base.kdbx"))]);
        state.current = Some("a.kdbx".into());
        assert!(state.needs_network());
        let known = &mut state.databases[0];
        assert_eq!(known.own_file(), None);
        known.set_own_file(document("content://1"));
        known.join(synced_with(Location::OneDrive { name: "base.kdbx".into() }).unwrap());
        // Chosen again: in place of the one before, the services as they were.
        known.set_own_file(document("content://2"));
        assert_eq!(known.own_file(), Some(&document("content://2")));
        assert_eq!((known.remotes().len(), known.sync_name().as_str()), (3, "base.kdbx"));
        known.sync_off = true;
        assert_eq!(known.syncing(), [document("content://2")], "its own file goes on while its sync is off");
        assert!(!state.needs_network(), "the document can be written without one");
    }

    #[test]
    fn corrupt_file_is_backed_up() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("pswm.json");
        fs::write(&path, "{ not json").unwrap();
        let store = Store::load(path.clone());
        assert_eq!(store.read(State::clone), State::default());
        assert_eq!(fs::read_to_string(path.with_extension("json.bak")).unwrap(), "{ not json");
    }

    #[test]
    fn unknown_and_missing_fields_are_tolerated() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("pswm.json");
        fs::write(&path, r#"{"settings":{"clearClipboard":30},"future":1}"#).unwrap();
        let store = Store::load(path);
        assert_eq!(store.read(|s| s.settings["clearClipboard"].clone()), 30);
    }
}
