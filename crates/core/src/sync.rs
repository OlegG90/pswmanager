//! Keeping the working copy and the remote file in step. At each sync the app
//! compares both with where the last sync left them: an unchanged side takes
//! the other's file, and when both changed they are merged. SyncKit's class A
//! decides it ([crate::file_sync]); here are the sync state, linking, and what
//! a sync says. Syncing with every service in turn is [crate::sync_all]'s.

use crate::dbfile::{hash_hex, same_file, remote_bak, sibling, BAK};
use crate::encryption::check_header;
use crate::identity::Identity;
use crate::remote::{Location, Remote, RemoteError};
use crate::session::Session;
use crate::store::{self, Store};
use std::fs;
use std::path::{Path, PathBuf};

#[derive(Debug, PartialEq)]
pub enum Outcome {
    /// Both were already the same.
    UpToDate,
    Uploaded,
    /// The remote file replaced the working copy; the entries that differ.
    Downloaded(Vec<String>),
    /// Both had changed: merged and uploaded; the entries that differ.
    Merged(Vec<String>),
    /// The remote file changed, and merging needs the key: at the next unlock.
    WaitingForUnlock,
    /// The store is turned off in Settings › Modules (#412): nothing was
    /// checked or sent, and changes made here wait until it is back on.
    Paused,
}

#[derive(Debug, PartialEq)]
pub enum SyncError {
    Offline(String),
    /// The account needs signing in again.
    SignIn(String),
    /// The remote file opens with none of the keys known: another device
    /// changed the key. The user is asked for it once.
    OtherKey,
    /// The file there is another database: the user is asked what to do with
    /// the two ([crate::join]).
    OtherDatabase,
    Failed(String),
}

/// Whether a background upload is done with `result`: sent, nothing to send,
/// or left for the app (a merge needs the key, an account needs signing in);
/// not when it was offline or failed, which may pass.
pub fn settled(result: &Result<Outcome, SyncError>) -> bool {
    !matches!(result, Err(SyncError::Offline(_) | SyncError::Failed(_)))
}

impl From<RemoteError> for SyncError {
    fn from(e: RemoteError) -> Self {
        match e {
            RemoteError::Offline(message) => SyncError::Offline(message),
            RemoteError::SignIn(message) => SyncError::SignIn(message),
            other => SyncError::Failed(other.message()),
        }
    }
}

fn failed(message: impl ToString) -> SyncError {
    SyncError::Failed(message.to_string())
}

/// A remote file that did not open for `why`.
pub(crate) fn cannot_open(why: impl std::fmt::Display) -> SyncError {
    failed(format!("The remote copy cannot be opened: {why}"))
}

/// Why nothing new links to the store `location` lives in, and no sync runs
/// through it: the store is turned off in Settings › Modules, so it is
/// absent (#412). A database already synced there pauses, local-only, until
/// the store is turned back on or syncing stops.
fn store_off(store: &Store, location: &Location) -> Option<String> {
    turned_off(store, location.kind(), location.name())
}

/// Refuses a service whose store is turned off, as [store_off].
pub(crate) fn service_on(store: &Store, service: &crate::remote::Service) -> Result<(), SyncError> {
    turned_off(store, service.id(), service.name()).map_or(Ok(()), |off| Err(SyncError::Failed(off)))
}

fn turned_off(store: &Store, id: &str, name: &str) -> Option<String> {
    crate::modules::is_off(store, "stores", id).then(|| crate::modules::store_turned_off(&capitalized(name)))
}

/// `name` ("the folder", "Dropbox") as a sentence starts with it.
fn capitalized(name: &str) -> String {
    let mut chars = name.chars();
    chars.next().map_or_else(String::new, |first| first.to_uppercase().chain(chars).collect())
}

/// Syncs the working copy with its remote file at `location`. Uploads need
/// nothing unlocked; a changed remote file is read with the unlocked
/// database's key. A store turned off in Settings › Modules is absent: the
/// sync pauses, local-only, and says so ([Outcome::Paused]) rather than look
/// up to date.
pub(crate) fn sync_one(location: &Location, store: &Store, session: &Session, working: &Path) -> Result<Outcome, SyncError> {
    sync_with(location.open().as_ref(), location, store, session, working)
}

/// [sync_one] with the file at `location` reached as `remote`.
fn sync_with(remote: &dyn Remote, location: &Location, store: &Store, session: &Session, working: &Path) -> Result<Outcome, SyncError> {
    if store_off(store, location).is_some() {
        return Ok(Outcome::Paused);
    }
    crate::file_sync::sync(&remote.file_store()?, remote, store, session, working, location)
}

/// Syncs the current database's first remote file, reached as `remote`.
#[cfg(test)]
pub(crate) fn sync(remote: &dyn Remote, store: &Store, session: &Session) -> Result<Outcome, SyncError> {
    let (working, state) = synced(store).unwrap();
    sync_with(remote, &state.location, store, session, &working)
}

/// The working copy and the first remote file it is synced with, if it is.
pub(crate) fn synced(store: &Store) -> Option<(PathBuf, store::Remote)> {
    store.read(|s| {
        let current = s.current()?;
        Some((current.file.clone(), current.remote().cloned()?))
    })
}

/// Changes the sync state, with its file at `location`, of the database whose
/// file is `working` — the one this sync read, even if another became current
/// meanwhile.
pub(crate) fn update(store: &Store, working: &Path, location: &Location, change: impl FnOnce(&mut store::Remote)) -> Result<(), SyncError> {
    store
        .update(|s| {
            let known = s.databases.iter_mut().find(|d| d.file == working);
            if let Some(remote) = known.and_then(|d| d.remotes_mut().iter_mut().find(|r| r.location == *location)) {
                change(remote);
            }
        })
        .map_err(|e| failed(format!("Cannot save the sync state: {e}")))
}

fn read_working(path: &Path) -> Result<Vec<u8>, SyncError> {
    fs::read(path).map_err(|e| failed(format!("Cannot read the working copy: {e}")))
}

fn working_hash(path: &Path) -> Result<String, SyncError> {
    read_working(path).map(|bytes| hash_hex(&bytes))
}

/// Makes the next sync read again a remote file it refused (one no key here
/// opened, one that could not be opened): the person gave a key, or asked to
/// sync now.
pub fn check_again(store: &Store) {
    crate::file_sync::check_again(store);
}

/// True when the current database's file has changes a remote file lacks.
pub fn has_pending(store: &Store) -> bool {
    store.read(|s| s.current().is_some_and(is_pending))
}

/// True when a database's file has changes a remote file lacks.
pub fn is_pending(known: &store::Known) -> bool {
    !behind(known).is_empty()
}

/// The remote files that lack changes the database's file has (a missing
/// file has none).
pub fn behind(known: &store::Known) -> Vec<Location> {
    if known.syncing().is_empty() {
        return Vec::new();
    }
    let Ok(hash) = working_hash(&known.file) else { return Vec::new() };
    known.syncing().iter().filter(|r| r.synced.as_ref() != Some(&hash)).map(|r| r.location.clone()).collect()
}

/// Adds the remote file at `location` to the list as the current database:
/// it is downloaded to `local`, a file the user chose, which it then syncs
/// with. A file already at `local` is kept as `<name>.bak`.
pub fn start(store: &Store, location: crate::remote::Location, local: PathBuf) -> Result<(), String> {
    if let Some(off) = store_off(store, &location) {
        return Err(off);
    }
    if store.read(|s| s.lists(&local, None)) {
        return Err(format!("{} is already in the list: choose another place", local.display()));
    }
    if matches!(&location, crate::remote::Location::Folder { path } if same_file(path, &local)) {
        return Err("The copy on this PC must be another file than the one in the folder".into());
    }
    if local.exists() {
        fs::copy(&local, sibling(&local, BAK)).map_err(|e| format!("Cannot keep the file that was there: {e}"))?;
    }
    let remote = download_into(&local, location)?;
    crate::file_sync::forget(store, &local, &remote.location);
    store
        .update(|s| {
            s.select(local).set_remote(Some(remote));
        })
        .map_err(|e| format!("Cannot save the choice: {e}"))
}

/// Starts syncing the database whose file is `file` with `location`, a
/// remote file just made from `uploaded` (the file's bytes) at `revision`:
/// nothing is downloaded, and a change to the file since counts as pending.
pub fn attach(store: &Store, file: &Path, location: crate::remote::Location, revision: String, uploaded: &[u8]) -> Result<(), String> {
    if let Some(off) = store_off(store, &location) {
        return Err(off);
    }
    crate::file_sync::forget(store, file, &location);
    let remote = store::Remote { location, revision: Some(revision), synced: Some(hash_hex(uploaded)) };
    store
        .update(|s| {
            if let Some(known) = s.databases.iter_mut().find(|d| d.file == file) {
                known.set_remote(Some(remote));
            }
        })
        .map_err(|e| format!("Cannot save the sync state: {e}"))
}

/// What to do when a database is linked to a remote file that differs.
#[derive(Debug, Clone, Copy, PartialEq, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum LinkChoice {
    /// The usual merge, then upload (needs the database unlocked).
    Merge,
    /// The remote file replaces the local one (kept as `.bak`; needs the
    /// database unlocked).
    UseRemote,
    /// The local file replaces the remote one (kept as `.<service>.remote.bak`).
    KeepLocal,
}

/// Links the database whose file is `file` to the existing remote file at
/// `location`. The same content links at once; a different one needs a
/// `choice`, and without one nothing changes and `Ok(false)` says they
/// differ. The choice is carried out by the next sync, which it sets up:
/// each is one row of the decision table.
pub fn link(
    store: &Store,
    file: &Path,
    location: crate::remote::Location,
    choice: Option<LinkChoice>,
    key: Option<&crate::dbfile::Snapshot>,
) -> Result<bool, String> {
    link_file(store, file, location, choice, key, true)
}

/// [link]; without `others_too`, only with a copy of the same database.
fn link_file(
    store: &Store,
    file: &Path,
    location: crate::remote::Location,
    choice: Option<LinkChoice>,
    key: Option<&crate::dbfile::Snapshot>,
    others_too: bool,
) -> Result<bool, String> {
    if let Some(off) = store_off(store, &location) {
        return Err(off);
    }
    let local = working_hash(file).map_err(|_| format!("Cannot read {}", file.display()))?;
    let (bytes, revision) = location.open().download().map_err(|e| e.message())?;
    // With the database unlocked, the remote file must open with its key:
    // otherwise every sync would fail, or Keep this file would replace a
    // database with other credentials.
    let theirs = match key {
        Some(key) => Some(key.parse(&bytes).map_err(|e| format!("The remote file does not open with this database's key ({e})"))?.0),
        None => None,
    };
    let theirs = theirs.as_ref().map(Identity::of);
    let other = theirs.filter(|theirs| store.read(|s| s.databases.iter().any(|d| d.file == file && !d.is_same(theirs))));
    if other.is_some() && !others_too {
        return Err("That file is another database, not this one".into());
    }
    let (revision, synced) = if hash_hex(&bytes) == local {
        (Some(revision), Some(local))
    } else {
        match choice {
            None => return Ok(false),
            // Both count as changed: the sync merges them.
            Some(LinkChoice::Merge) => (None, None),
            // Only the remote file counts as changed: the sync takes it.
            Some(LinkChoice::UseRemote) => (None, Some(local)),
            // Only the local file counts as changed: the sync uploads it.
            Some(LinkChoice::KeepLocal) => {
                let kept = remote_bak(&store.read(|s| s.copy_tag(&location)));
                fs::write(sibling(file, &kept), &bytes).map_err(|e| format!("Cannot keep the remote copy: {e}"))?;
                (Some(revision), None)
            }
        }
    };
    crate::file_sync::forget(store, file, &location);
    store
        .update(|s| {
            if let Some(known) = s.databases.iter_mut().find(|d| d.file == file) {
                known.set_remote(Some(store::Remote { location, revision, synced }));
                // The person chose to put the two together: the sync does.
                known.ids.extend(other.iter().map(|other| other.own().to_string()));
            }
        })
        .map_err(|e| format!("Cannot save the sync state: {e}"))?;
    Ok(true)
}

/// The person chose the current database's file again, at `location`: its
/// access was withdrawn, or it was moved. The same file is only reached
/// again, and what the last sync left of it still holds, so a change waiting
/// here goes up as before. Another file is linked in its place and merged. With
/// the database unlocked (`key`) it must open with its key; one that locked
/// behind the file picker merges at the next unlock, which tries the key then.
/// Another database is refused, as the person was picking this one.
/// True when it is another file.
pub fn choose_again(store: &Store, location: crate::remote::Location, key: Option<&crate::dbfile::Snapshot>) -> Result<bool, String> {
    let (working, state) = synced(store).ok_or("The database is not synced")?;
    if state.location == location {
        return Ok(false);
    }
    link_file(store, &working, location, Some(LinkChoice::Merge), key, false)?;
    Ok(true)
}

/// Downloads the remote file into `working`; the sync state that goes with it.
fn download_into(working: &Path, location: crate::remote::Location) -> Result<store::Remote, String> {
    let (bytes, revision) = location.open().download().map_err(|e| e.message())?;
    store::write_atomically(working, &bytes).map_err(|e| format!("Cannot write the working copy: {e}"))?;
    Ok(store::Remote { location, revision: Some(revision), synced: Some(hash_hex(&bytes)) })
}

/// `<dir>/<name>`, or `<dir>/<stem> (2).kdbx` and so on: a path no file has
/// and no database in the list uses.
pub fn free_path(dir: &Path, file_name: &str, taken: &[PathBuf]) -> PathBuf {
    let stem = Path::new(file_name).file_stem().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| "database".into());
    (1..)
        .map(|n| if n == 1 { format!("{stem}.kdbx") } else { format!("{stem} ({n}).kdbx") })
        .map(|file| dir.join(file))
        .find(|path| !path.exists() && !taken.contains(path))
        .expect("some name is free")
}

/// Moves a working copy out of `sync/` into the data folder, under a name
/// no file there has yet, and returns where it went.
pub fn keep_as_local(store: &Store, working: &Path) -> Result<PathBuf, String> {
    let taken: Vec<PathBuf> = store.read(|s| s.databases.iter().map(|d| d.file.clone()).collect());
    let name = working.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let target = free_path(store.dir(), &name, &taken);
    fs::rename(working, &target).map_err(|e| format!("Cannot keep the working copy: {e}"))?;
    Ok(target)
}

/// What [take_remote_with_key] found.
#[derive(Debug, PartialEq)]
pub enum RemoteKey {
    /// The remote file opens with the key and is now the working copy (the
    /// one it replaced kept as `.bak`).
    Taken,
    /// The database is not synced, or its remote file does not open with the
    /// key either.
    NotThere,
}

/// After this device's copy did not open with `key` (#203): whether a
/// remote file does — another device changed the key while this one was
/// locked. When it does and nothing here waits to go up, the remote file
/// becomes the working copy, so unlocking can go on with `key`. A change
/// waiting here is read only with the old key, so then it says to unlock
/// with that first. A remote file that cannot be reached, or has not changed
/// since the last sync (so no new key either), is not there for it: the key
/// stays a wrong one, so a mistyped password costs no download. Every service
/// is asked at once, and the first that has such a file ends it.
pub fn take_remote_with_key(store: &Store, working: &Path, key: &keepass::DatabaseKey) -> Result<RemoteKey, String> {
    let Some(known) = store.read(|s| s.current().filter(|d| d.file == working).cloned()) else { return Ok(RemoteKey::NotThere) };
    let (found, changed) = std::sync::mpsc::channel();
    for state in known.syncing().to_vec() {
        let found = found.clone();
        std::thread::spawn(move || {
            let remote = state.location.open();
            if remote.revision().is_ok_and(|now| now != state.revision) {
                if let Ok(file) = remote.download() {
                    let _ = found.send((state.location, file));
                }
            }
        });
    }
    drop(found);
    let behind = behind(&known);
    let mut opened = None;
    for (location, file) in changed {
        if check_header(&file.0).is_err() {
            continue;
        }
        // Another database there is never taken for this one: it is asked about once this is unlocked.
        if !keepass::Database::parse(&file.0, key.clone()).is_ok_and(|db| known.is_same(&Identity::of(&db))) {
            continue;
        }
        // One that has every change made here is taken before one that lacks some.
        let lacks = behind.contains(&location);
        opened = Some((location, file));
        if !lacks {
            break;
        }
    }
    let Some((location, (bytes, revision))) = opened else { return Ok(RemoteKey::NotThere) };
    // What this copy has and that file lacks is lost only when no service has it.
    if behind.len() == known.syncing().len() {
        return Err("This key opens the remote file, but this device has changes not sent yet, which only the old master password or key file opens: unlock with that first, and the new key is asked for then".into());
    }
    fs::copy(working, sibling(working, BAK)).map_err(|e| format!("Cannot keep this device's copy: {e}"))?;
    link_anew(store, working)?;
    store::write_atomically(working, &bytes).map_err(|e| format!("Cannot write the working copy: {e}"))?;
    taken_from(store, working, store::Remote { location, revision: Some(revision), synced: Some(hash_hex(&bytes)) })?;
    Ok(RemoteKey::Taken)
}

/// Links the database at `working` anew with every remote file it has, before
/// one of them becomes the working copy: the others may hold what that one
/// lacks, or be on a newer key than the one it opened with, so the next sync
/// reads and merges them and never just writes over them.
fn link_anew(store: &Store, working: &Path) -> Result<(), String> {
    let mut locations = Vec::new();
    store
        .update(|s| {
            let known = s.databases.iter_mut().find(|d| d.file == working);
            for remote in known.into_iter().flat_map(|d| d.remotes_mut()) {
                (remote.revision, remote.synced) = (None, None);
                locations.push(remote.location.clone());
            }
        })
        .map_err(|e| format!("Cannot save the sync state: {e}"))?;
    locations.iter().for_each(|location| crate::file_sync::forget(store, working, location));
    Ok(())
}

/// The working copy is the remote file `from` now, just written there.
fn taken_from(store: &Store, working: &Path, from: store::Remote) -> Result<(), String> {
    let location = from.location.clone();
    update(store, working, &location, |remote| *remote = from).map_err(|e| match e {
        SyncError::Failed(message) => message,
        other => format!("{other:?}"),
    })
}

/// Keeps the ids of the database at `working`, unlocked now ([Known::is_same]).
/// Not saved, it is kept at the next unlock.
///
/// [Known::is_same]: crate::store::Known
pub(crate) fn remember_identity(store: &Store, working: &Path, identity: &Identity) {
    let _ = store.update_if(|s| s.databases.iter_mut().find(|d| d.file == working).is_some_and(|d| d.remember_ids(identity)));
}

/// Downloads the working copy again when it is missing (deleted, or a new PC
/// with a copied state file), so unlocking has a file to open: from the first
/// service that gives it.
pub fn ensure_working_copy(store: &Store) -> Result<(), String> {
    let Some(known) = store.read(|s| s.current().cloned()) else { return Ok(()) };
    let (working, remotes) = (&known.file, known.syncing());
    if remotes.is_empty() || working.exists() {
        return Ok(());
    }
    link_anew(store, working)?;
    let mut failure = String::new();
    for remote in remotes {
        match download_into(working, remote.location.clone()) {
            Ok(given) => return taken_from(store, working, given),
            Err(e) if failure.is_empty() => failure = e,
            Err(_) => {}
        }
    }
    Err(failure)
}

/// What a sync with the file at `location` did, for the window's status line,
/// and whether it is a problem (offline, an error).
pub(crate) fn describe(store: &Store, location: &Location, result: &Result<Outcome, SyncError>) -> (String, bool) {
    let name = location.name();
    let waiting = || store.read(|s| s.current().is_some_and(|d| behind(d).contains(location)));
    let time = chrono::Local::now().format("%H:%M");
    match result {
        Ok(Outcome::Merged(changed)) if !changed.is_empty() => {
            let entries = if changed.len() == 1 { "1 entry".to_string() } else { format!("{} entries", changed.len()) };
            (format!("Merged {entries} from {name} at {time}"), false)
        }
        Ok(Outcome::Merged(_)) => (format!("Merged with {name} at {time}"), false),
        Ok(Outcome::WaitingForUnlock) => (format!("Changes in {name} are merged at the next unlock"), false),
        // Never "Synced": nothing went to the store, and the user should see it.
        Ok(Outcome::Paused) => {
            let waiting = if waiting() { "changes wait here until it is turned back on" } else { "syncing is paused until it is turned back on" };
            (format!("{} is turned off in Settings › Modules: {waiting}", capitalized(name)), true)
        }
        Ok(_) => (format!("Synced at {time}"), false),
        Err(SyncError::Offline(message)) if waiting() => (format!("Offline — changes waiting ({message})"), true),
        Err(SyncError::Offline(message)) => (format!("Offline ({message})"), true),
        Err(SyncError::SignIn(message)) => (message.clone(), true),
        Err(SyncError::OtherDatabase) => (format!("Another database is in {name} under this name: stop syncing, and choose it again to merge the two or keep one"), true),
        Err(SyncError::OtherKey) => (format!("The file in {name} has another master password or key file"), true),
        Err(SyncError::Failed(message)) => (format!("Sync failed: {message}"), true),
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::settings::Settings;

    #[test]
    fn only_offline_or_a_failure_is_worth_trying_again() {
        assert!(settled(&Ok(Outcome::WaitingForUnlock)));
        assert!(settled(&Err(SyncError::SignIn("again".into()))));
        assert!(settled(&Err(SyncError::OtherKey)));
        assert!(!settled(&Err(SyncError::Offline("no network".into()))));
        assert!(!settled(&Err(SyncError::Failed("timeout".into()))));
    }
    use std::sync::Mutex;
    use crate::remote::{Folder, Location};
    use crate::store::State;
    use crate::vault::Vault;
    use keepass::db::fields;
    use keepass::{Database, DatabaseKey};
    use std::fs::File;

    pub(crate) struct Setup {
        _dir: tempfile::TempDir,
        pub(crate) store: Store,
        pub(crate) session: Session,
        pub(crate) remote: Folder,
    }

    pub(crate) fn key() -> DatabaseKey {
        DatabaseKey::new().with_password("test")
    }

    /// A remote folder holding the fixture, synced and unlocked.
    pub(crate) fn setup() -> Setup {
        let dir = tempfile::tempdir().unwrap();
        let share = dir.path().join("share");
        fs::create_dir(&share).unwrap();
        let path = share.join("base.kdbx");
        let fixture = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/sic2kdbx.kdbx");
        fs::copy(fixture, &path).unwrap();
        let store = Store::load(dir.path().join("data").join("pswm.json"));
        start(&store, Location::Folder { path: path.clone() }, dir.path().join("local").join("base.kdbx")).unwrap();
        let session = Session::default();
        let working = store.read(|s| s.current.clone()).unwrap();
        session.set(Some(Vault::open(&working, Some("test"), None).unwrap()));
        Setup { _dir: dir, store, session, remote: Folder { path } }
    }

    /// Another device opens the file at `path` with `open`, changes it and
    /// writes it with `save`.
    pub(crate) fn rewrite(path: &Path, open: DatabaseKey, save: DatabaseKey, change: impl FnOnce(&mut Database)) {
        let mut db = Database::open(&mut File::open(path).unwrap(), open).unwrap();
        change(&mut db);
        db.config.version = keepass::config::DatabaseVersion::KDB4(1);
        db.save(&mut File::create(path).unwrap(), save).unwrap();
    }

    impl Setup {
        fn sync(&self) -> Result<Outcome, SyncError> {
            sync(&self.remote, &self.store, &self.session)
        }

        /// A sync with the remote file reached through `file`.
        fn sync_through(&self, file: &crate::remote::FileStore) -> Result<Outcome, SyncError> {
            let (working, state) = synced(&self.store).unwrap();
            crate::file_sync::sync(file, &self.remote, &self.store, &self.session, &working, &state.location)
        }

        /// Another device changes the remote file.
        fn elsewhere(&self, change: impl FnOnce(&mut Database)) {
            self.elsewhere_keyed(key(), key(), change);
        }

        /// Another device opens the remote file with `open`, changes it and
        /// writes it with `save`.
        fn elsewhere_keyed(&self, open: DatabaseKey, save: DatabaseKey, change: impl FnOnce(&mut Database)) {
            rewrite(&self.remote.path, open, save, change);
        }

        pub(crate) fn edit_here(&self, title: &str, password: &str) {
            self.session
                .with_mut(|v| {
                    let id = v.listing().entries.into_iter().find(|e| e.title == title).unwrap().id;
                    let mut data = v.edit_data(&id).unwrap();
                    data.password = password.into();
                    v.save_entry(Some(&id), None, &data, false, &[]).map(|_| ())
                })
                .unwrap();
        }

        fn remote_titles(&self) -> Vec<String> {
            let vault = Vault::open(&self.remote.path, Some("test"), None).unwrap();
            vault.listing().entries.into_iter().map(|e| e.title).collect()
        }

        fn remote_password(&self, title: &str) -> String {
            let vault = Vault::open(&self.remote.path, Some("test"), None).unwrap();
            let id = vault.listing().entries.into_iter().find(|e| e.title == title).unwrap().id;
            vault.field(&id, fields::PASSWORD).unwrap().to_string()
        }

        pub(crate) fn password_here(&self, title: &str) -> String {
            self.session
                .read(|v| {
                    let id = v.listing().entries.into_iter().find(|e| e.title == title).unwrap().id;
                    v.field(&id, fields::PASSWORD).unwrap().to_string()
                })
                .unwrap()
        }

        /// Another device syncing with the same remote file, unlocked.
        fn other_device(&self) -> Setup {
            let dir = tempfile::tempdir().unwrap();
            let store = Store::load(dir.path().join("pswm.json"));
            start(&store, Location::Folder { path: self.remote.path.clone() }, dir.path().join("base.kdbx")).unwrap();
            let session = Session::default();
            let working = store.read(|s| s.current.clone()).unwrap();
            session.set(Some(Vault::open(&working, Some("test"), None).unwrap()));
            Setup { _dir: dir, store, session, remote: Folder { path: self.remote.path.clone() } }
        }

        pub(crate) fn uses_key(&self, password: &str) -> bool {
            self.session.read(|v| v.uses_key(&DatabaseKey::new().with_password(password))).unwrap().unwrap()
        }
    }

    #[test]
    fn nothing_changed_nothing_happens() {
        let s = setup();
        assert_eq!(s.sync(), Ok(Outcome::UpToDate));
    }

    #[test]
    fn a_change_here_goes_up() {
        let s = setup();
        s.edit_here("Mail", "from the PC");
        assert!(has_pending(&s.store));
        assert_eq!(s.sync(), Ok(Outcome::Uploaded));
        assert_eq!(s.remote_password("Mail"), "from the PC");
        assert!(!has_pending(&s.store));
        assert_eq!(s.sync(), Ok(Outcome::UpToDate));
    }

    #[test]
    fn a_change_there_comes_down_as_it_is() {
        let s = setup();
        s.elsewhere(|db| db.root_mut().add_entry().set_unprotected(fields::TITLE, "Added on the phone"));
        let Ok(Outcome::Downloaded(changed)) = s.sync() else { panic!() };
        assert_eq!(changed.len(), 1);
        let working = s.store.read(|st| st.current.clone()).unwrap();
        assert_eq!(fs::read(working).unwrap(), fs::read(&s.remote.path).unwrap());
        assert_eq!(s.sync(), Ok(Outcome::UpToDate));
    }

    #[test]
    fn changes_on_both_sides_are_merged_and_go_up() {
        let s = setup();
        s.edit_here("Mail", "from the PC");
        s.elsewhere(|db| db.root_mut().add_entry().set_unprotected(fields::TITLE, "Added on the phone"));
        assert!(matches!(s.sync(), Ok(Outcome::Merged(_))));
        assert!(s.remote_titles().contains(&"Added on the phone".to_string()));
        assert_eq!(s.remote_password("Mail"), "from the PC");
        assert_eq!(s.password_here("Mail"), "from the PC");
        let working = s.store.read(|st| st.current.clone()).unwrap();
        assert!(sibling(&working, ".folder.remote.bak").exists());
        assert_eq!(s.sync(), Ok(Outcome::UpToDate));
    }

    #[test]
    fn a_setting_changed_here_is_merged_with_a_change_there() {
        let s = setup();
        s.session.with_mut(|v| v.set_setting(crate::edit::Setting::Name, "Named here")).unwrap();
        s.elsewhere(|db| db.root_mut().add_entry().set_unprotected(fields::TITLE, "Added on the phone"));
        // No entry of this device's is newer: the setting alone makes it a merge.
        assert!(matches!(s.sync(), Ok(Outcome::Merged(_))));
        let remote = Vault::open(&s.remote.path, Some("test"), None).unwrap();
        assert_eq!(remote.settings().name, "Named here");
        assert!(s.remote_titles().contains(&"Added on the phone".to_string()));
    }

    #[test]
    fn encryption_changed_here_is_kept_in_a_merge() {
        use crate::encryption::{Cipher, Encryption, Kdf};
        let s = setup();
        let wanted = Encryption { cipher: Cipher::ChaCha20, kdf: Kdf::Argon2id, iterations: 2, memory: 8 << 20, parallelism: 1 };
        s.session.with_mut(|v| v.set_encryption(&wanted)).unwrap();
        s.elsewhere(|db| db.root_mut().add_entry().set_unprotected(fields::TITLE, "Added on the phone"));
        // Nothing else changed here: the encryption alone makes it a merge.
        assert!(matches!(s.sync(), Ok(Outcome::Merged(_))));
        let remote = Vault::open(&s.remote.path, Some("test"), None).unwrap();
        assert_eq!(remote.settings().encryption, wanted);
        assert!(s.remote_titles().contains(&"Added on the phone".to_string()));
    }

    #[test]
    fn a_remote_file_still_on_the_old_key_is_merged_and_goes_up_with_the_new_one() {
        let s = setup();
        s.session.with_mut(|v| v.change_key((Some("test"), None), Some("new"), None)).unwrap();
        // The phone, still on the old key, changes the remote file meanwhile.
        s.elsewhere(|db| db.root_mut().add_entry().set_unprotected(fields::TITLE, "Added on the phone"));
        assert!(matches!(s.sync(), Ok(Outcome::Merged(_) | Outcome::Downloaded(_))));
        assert_eq!(s.sync(), Ok(Outcome::UpToDate));
        let remote = Vault::open(&s.remote.path, Some("new"), None).unwrap();
        assert!(remote.listing().entries.iter().any(|e| e.title == "Added on the phone"));
        assert!(Vault::open(&s.remote.path, Some("test"), None).is_err());
    }

    #[test]
    fn an_old_key_copy_coming_back_after_the_upload_is_merged_not_taken() {
        let s = setup();
        let old_copy = fs::read(&s.remote.path).unwrap();
        s.edit_here("Mail", "from the PC");
        s.session.with_mut(|v| v.change_key((Some("test"), None), Some("new"), None)).unwrap();
        s.sync().unwrap(); // the new key goes up
        // The phone, on the old key and without this device's edit, writes its copy back.
        fs::write(&s.remote.path, &old_copy).unwrap();
        s.elsewhere(|db| db.root_mut().add_entry().set_unprotected(fields::TITLE, "Added on the phone"));

        assert!(matches!(s.sync(), Ok(Outcome::Merged(_))));
        let remote = Vault::open(&s.remote.path, Some("new"), None).unwrap();
        assert!(remote.listing().entries.iter().any(|e| e.title == "Added on the phone"));
        let mail = remote.listing().entries.into_iter().find(|e| e.title == "Mail").unwrap().id;
        assert_eq!(remote.field(&mail, fields::PASSWORD).unwrap().as_str(), "from the PC");
        let ours = s.session.read(|v| v.settings().encryption).unwrap();
        assert_eq!(remote.settings().encryption, ours);
        let working = s.store.read(|st| st.current.clone()).unwrap();
        assert!(sibling(&working, ".folder.remote.bak").exists(), "the remote file is kept before it is replaced");
    }

    #[test]
    fn a_key_changed_later_on_another_device_is_asked_for_and_taken() {
        let s = setup();
        s.elsewhere_keyed(key(), DatabaseKey::new().with_password("phone"), |db| {
            db.meta.master_key_changed = Some(keepass::db::Times::now());
            db.root_mut().add_entry().set_unprotected(fields::TITLE, "Added on the phone");
        });
        assert_eq!(s.sync(), Err(SyncError::OtherKey));

        s.session.with_mut(|v| v.remember_key(DatabaseKey::new().with_password("phone"))).unwrap();
        check_again(&s.store);
        assert!(s.sync().is_ok());
        // This device takes the newer key: its file opens with it from now on.
        assert!(s.session.read(|v| v.uses_key(&DatabaseKey::new().with_password("phone"))).unwrap().unwrap());
        let working = s.store.read(|st| st.current.clone()).unwrap();
        assert!(Vault::open(&working, Some("phone"), None).is_ok());
        assert!(Vault::open(&working, Some("test"), None).is_err());
        assert!(!s.password_here("Mail").is_empty(), "the database reads as before");
    }

    #[test]
    fn a_remote_file_moved_back_to_the_replaced_key_is_asked_for_not_followed() {
        let s = setup();
        let old_copy = fs::read(&s.remote.path).unwrap();
        s.session.with_mut(|v| v.change_key((Some("test"), None), Some("new"), None)).unwrap();
        assert_eq!(s.sync(), Ok(Outcome::Uploaded));
        // Someone with a copy on the old key writes it back, saying it changed to that key later.
        let mut db = Database::parse(&old_copy, key()).unwrap();
        db.meta.master_key_changed = Some(keepass::db::Times::now() + chrono::Duration::days(1));
        db.config.version = keepass::config::DatabaseVersion::KDB4(1);
        db.save(&mut File::create(&s.remote.path).unwrap(), key()).unwrap();
        let theirs = fs::read(&s.remote.path).unwrap();
        s.edit_here("Mail", "from the PC");

        assert_eq!(s.sync(), Err(SyncError::OtherKey));
        assert_eq!(s.sync(), Err(SyncError::OtherKey));
        assert_eq!(fs::read(&s.remote.path).unwrap(), theirs, "nothing goes up over it");
        assert!(s.uses_key("new"));
        assert_eq!(s.password_here("Mail"), "from the PC");
    }

    #[test]
    fn a_key_changed_back_on_another_device_waits_for_it_and_both_end_on_it() {
        let s = setup();
        let phone = s.other_device();
        // This PC changes the key, and the phone takes it when given.
        s.session.with_mut(|v| v.change_key((Some("test"), None), Some("new"), None)).unwrap();
        assert_eq!(s.sync(), Ok(Outcome::Uploaded));
        assert_eq!(phone.sync(), Err(SyncError::OtherKey));
        phone.session.with_mut(|v| v.remember_key(DatabaseKey::new().with_password("new"))).unwrap();
        check_again(&phone.store);
        assert!(phone.sync().is_ok());
        assert!(phone.uses_key("new"));
        // The phone's file holds the same as this PC's: whichever has the smaller hash, both take it.
        assert!(s.sync().is_ok());
        assert!(phone.sync().is_ok());
        assert_eq!(s.sync(), Ok(Outcome::UpToDate));
        // Later (`MasterKeyChanged` is kept to the second), the phone changes it back.
        std::thread::sleep(std::time::Duration::from_millis(1100));
        phone.session.with_mut(|v| v.change_key((Some("new"), None), Some("test"), None)).unwrap();
        assert_eq!(phone.sync(), Ok(Outcome::Uploaded));
        let reverted = fs::read(&s.remote.path).unwrap();

        // The PC neither follows the key it left nor writes over the file with its own.
        s.edit_here("Mail", "from the PC");
        assert_eq!(s.sync(), Err(SyncError::OtherKey));
        assert_eq!(s.sync(), Err(SyncError::OtherKey));
        assert_eq!(phone.sync(), Ok(Outcome::UpToDate));
        assert_eq!(fs::read(&s.remote.path).unwrap(), reverted, "nothing goes up on the key the phone left");
        assert!(s.uses_key("new"));

        // Given that key, the PC takes it with its change, and both stay in step.
        s.session.with_mut(|v| v.remember_key(key())).unwrap();
        check_again(&s.store);
        assert!(matches!(s.sync(), Ok(Outcome::Merged(_))));
        assert!(s.uses_key("test"));
        assert_eq!(s.remote_password("Mail"), "from the PC");
        assert!(matches!(phone.sync(), Ok(Outcome::Downloaded(_))));
        assert_eq!(phone.password_here("Mail"), "from the PC");
        assert_eq!(s.sync(), Ok(Outcome::UpToDate));
        assert_eq!(phone.sync(), Ok(Outcome::UpToDate));
    }

    /// The folder as a store that names each version by a strong tag, as a
    /// WebDAV server does, counting the reads of the file.
    use std::sync::atomic::{AtomicUsize, Ordering};

    struct Tagged {
        folder: synckit::Folder,
        reads: std::sync::Arc<AtomicUsize>,
        /// What another device writes to the file just before the next upload.
        raced: Mutex<Option<Vec<u8>>>,
    }

    impl Tagged {
        fn tag(bytes: &[u8]) -> synckit::Revision {
            synckit::Revision::Strong(format!("\"{}\"", hash_hex(bytes)))
        }

        fn file(setup: &Setup) -> (crate::remote::FileStore, std::sync::Arc<AtomicUsize>) {
            Tagged::raced(setup, None)
        }

        fn raced(setup: &Setup, raced: Option<Vec<u8>>) -> (crate::remote::FileStore, std::sync::Arc<AtomicUsize>) {
            let reads = std::sync::Arc::new(AtomicUsize::new(0));
            let folder = synckit::Folder::new(setup.remote.path.parent().unwrap()).unwrap();
            let store = std::sync::Arc::new(Tagged { folder, reads: reads.clone(), raced: Mutex::new(raced) });
            (crate::remote::FileStore { store, path: "base.kdbx".into(), error: crate::remote::remote_error }, reads)
        }
    }

    impl synckit::Store for Tagged {
        fn id(&self) -> &'static str {
            self.folder.id()
        }
        fn label(&self) -> &'static str {
            self.folder.label()
        }
        fn caps(&self) -> synckit::Caps {
            self.folder.caps()
        }
        fn list(&self, dir: &str) -> Result<Vec<synckit::Entry>, synckit::StoreError> {
            self.folder.list(dir)
        }
        fn get(&self, path: &str) -> Result<(Vec<u8>, synckit::Revision), synckit::StoreError> {
            self.reads.fetch_add(1, Ordering::SeqCst);
            let (bytes, _) = self.folder.get(path)?;
            let tag = Tagged::tag(&bytes);
            Ok((bytes, tag))
        }
        fn put(&self, path: &str, data: &[u8], when: synckit::Precondition) -> Result<synckit::Revision, synckit::StoreError> {
            let when = match when {
                synckit::Precondition::IfMatch(synckit::Revision::Strong(tag)) => synckit::Precondition::IfMatch(synckit::Revision::Hash(tag.trim_matches('"').into())),
                other => other,
            };
            if let Some(theirs) = self.raced.lock().unwrap().take() {
                self.folder.put(path, &theirs, synckit::Precondition::None)?;
            }
            self.folder.put(path, data, when)?;
            Ok(Tagged::tag(data))
        }
        fn delete(&self, path: &str, when: synckit::Precondition) -> Result<(), synckit::StoreError> {
            self.folder.delete(path, when)
        }
        fn quota(&self) -> Result<Option<synckit::Quota>, synckit::StoreError> {
            self.folder.quota()
        }
        fn revision(&self, path: &str) -> Result<Option<synckit::Revision>, synckit::StoreError> {
            Ok(self.folder.get(path).ok().map(|(bytes, _)| Tagged::tag(&bytes)))
        }
    }

    #[test]
    fn a_tagged_remote_file_waiting_for_a_key_or_the_unlock_is_not_read_again() {
        let s = setup();
        let (file, reads) = Tagged::file(&s);
        let sync = || s.sync_through(&file);
        let reads = || reads.load(Ordering::SeqCst);
        assert_eq!(sync(), Ok(Outcome::UpToDate));
        assert_eq!(sync(), Ok(Outcome::UpToDate));
        let linked = reads();
        assert_eq!(linked, 1, "an unchanged file is not read again");

        // Changed on the phone while locked here: read once, then waits.
        s.elsewhere(|db| db.root_mut().add_entry().set_unprotected(fields::TITLE, "Added on the phone"));
        let working = s.store.read(|st| st.current.clone()).unwrap();
        s.session.set(None);
        assert_eq!(sync(), Ok(Outcome::WaitingForUnlock));
        assert_eq!(sync(), Ok(Outcome::WaitingForUnlock));
        assert_eq!(reads(), linked + 1);
        s.session.set(Some(Vault::open(&working, Some("test"), None).unwrap()));
        assert!(matches!(sync(), Ok(Outcome::Downloaded(_))));

        // On a key no one here knows: read once until a key is given.
        let phone = DatabaseKey::new().with_password("phone");
        s.elsewhere_keyed(key(), phone.clone(), |db| db.meta.master_key_changed = Some(keepass::db::Times::now()));
        let before = reads();
        for _ in 0..3 {
            assert_eq!(sync(), Err(SyncError::OtherKey));
        }
        assert_eq!(reads(), before + 1, "not read again while its tag stays");
        // Locked, it waits for the unlock: the key can't be asked for then.
        s.session.set(None);
        assert_eq!(sync(), Ok(Outcome::WaitingForUnlock));
        s.session.set(Some(Vault::open(&working, Some("test"), None).unwrap()));
        s.session.with_mut(|v| v.remember_key(phone.clone())).unwrap();
        check_again(&s.store);
        assert!(sync().is_ok());
        assert!(s.uses_key("phone"));
    }

    #[test]
    fn a_remote_file_no_key_opens_is_read_again_when_it_changes() {
        let s = setup();
        let (file, reads) = Tagged::file(&s);
        let sync = || s.sync_through(&file);
        assert_eq!(sync(), Ok(Outcome::UpToDate));
        let phone = DatabaseKey::new().with_password("phone");
        s.elsewhere_keyed(key(), phone.clone(), |db| db.meta.master_key_changed = Some(keepass::db::Times::now()));
        assert_eq!(sync(), Err(SyncError::OtherKey));
        let refused = reads.load(Ordering::SeqCst);

        // Another upload on that key: a new revision, read once.
        s.elsewhere_keyed(phone.clone(), phone, |db| db.root_mut().add_entry().set_unprotected(fields::TITLE, "Added on the phone"));
        assert_eq!(sync(), Err(SyncError::OtherKey));
        assert_eq!(sync(), Err(SyncError::OtherKey));
        assert_eq!(reads.load(Ordering::SeqCst), refused + 1);
    }

    #[test]
    fn a_remote_file_asking_for_too_costly_a_key_derivation_is_refused_and_not_read_again() {
        let s = setup();
        let (file, reads) = Tagged::file(&s);
        let sync = || s.sync_through(&file);
        assert_eq!(sync(), Ok(Outcome::UpToDate));
        s.elsewhere(|db| db.config.kdf_config = keepass::config::DatabaseConfig::default().kdf_config);
        let planted = crate::encryption::tests::too_costly(&fs::read(&s.remote.path).unwrap());
        fs::write(&s.remote.path, &planted).unwrap();
        let before = reads.load(Ordering::SeqCst);
        let refused = || Err(cannot_open(crate::encryption::TOO_COSTLY));

        assert_eq!(sync(), refused());
        assert_eq!(sync(), refused());
        assert_eq!(reads.load(Ordering::SeqCst), before + 1, "not read again while its tag stays");
        assert_eq!(fs::read(&s.remote.path).unwrap(), planted, "nor overwritten");
        assert!(!s.password_here("Mail").is_empty(), "the working copy stays");
    }

    #[test]
    fn an_upload_over_a_file_changed_meanwhile_merges_first() {
        let s = setup();
        assert_eq!(s.sync(), Ok(Outcome::UpToDate));
        // Another device uploads between this device's check and its upload.
        let ours = fs::read(&s.remote.path).unwrap();
        s.elsewhere(|db| db.root_mut().add_entry().set_unprotected(fields::TITLE, "Raced in"));
        let theirs = fs::read(&s.remote.path).unwrap();
        fs::write(&s.remote.path, ours).unwrap();
        s.edit_here("Mail", "from the PC");
        let (file, _) = Tagged::raced(&s, Some(theirs));
        assert!(matches!(s.sync_through(&file), Ok(Outcome::Merged(_))));
        assert!(s.remote_titles().contains(&"Raced in".to_string()));
        assert_eq!(s.remote_password("Mail"), "from the PC");
    }

    #[test]
    fn while_locked_changes_go_up_but_a_merge_waits() {
        let s = setup();
        s.edit_here("Mail", "from the PC");
        s.session.set(None);
        assert_eq!(s.sync(), Ok(Outcome::Uploaded));

        s.elsewhere(|db| db.root_mut().add_entry().set_unprotected(fields::TITLE, "Added on the phone"));
        let before = fs::read(&s.remote.path).unwrap();
        assert_eq!(s.sync(), Ok(Outcome::WaitingForUnlock));
        assert_eq!(fs::read(&s.remote.path).unwrap(), before);
    }

    #[test]
    fn an_unreadable_remote_file_changes_nothing() {
        let s = setup();
        s.edit_here("Mail", "from the PC");
        fs::write(&s.remote.path, b"half-uploaded").unwrap();
        assert!(matches!(s.sync(), Err(SyncError::Failed(_))));
        assert_eq!(fs::read(&s.remote.path).unwrap(), b"half-uploaded");
        assert_eq!(s.password_here("Mail"), "from the PC");
    }

    #[test]
    fn an_unreachable_folder_is_offline_and_the_changes_wait() {
        let s = setup();
        s.edit_here("Mail", "from the PC");
        let gone = Folder { path: s.remote.path.parent().unwrap().join("gone").join("base.kdbx") };
        assert!(matches!(sync(&gone, &s.store, &s.session), Err(SyncError::Offline(_))));
        assert!(has_pending(&s.store));
        assert_eq!(s.sync(), Ok(Outcome::Uploaded));
    }

    #[test]
    fn a_working_copy_kept_as_local_leaves_sync_and_takes_a_free_name() {
        let s = setup();
        let working = s.store.read(|st| st.current.clone()).unwrap();
        fs::write(s.store.dir().join("base.kdbx"), b"another").unwrap();
        let kept = keep_as_local(&s.store, &working).unwrap();
        assert_eq!(kept, s.store.dir().join("base (2).kdbx"));
        assert!(!working.exists());
    }

    #[test]
    fn two_remote_files_of_one_name_get_their_own_working_copies() {
        let s = setup();
        let first = s.store.read(|st| st.current.clone()).unwrap();
        let other = s.remote.path.parent().unwrap().join("other");
        fs::create_dir(&other).unwrap();
        fs::copy(&s.remote.path, other.join("base.kdbx")).unwrap();
        start(&s.store, Location::Folder { path: other.join("base.kdbx") }, s.store.dir().join("other").join("base.kdbx")).unwrap();
        let second = s.store.read(|st| st.current.clone()).unwrap();
        assert_ne!(first, second);
        assert_eq!(s.store.read(|st| st.databases.len()), 2);
        assert!(first.exists() && second.exists());
    }

    #[test]
    fn a_sync_keeps_its_state_on_its_own_database() {
        let s = setup();
        s.edit_here("Mail", "from the PC");
        let synced_file = s.store.read(|st| st.current.clone()).unwrap();
        // Another database becomes current while this one syncs.
        let other = s.remote.path.parent().unwrap().join("other.kdbx");
        s.store.update(|st| st.current = Some(other.clone())).unwrap();
        s.store.update(|st| st.select(other.clone()).key_file = None).unwrap();
        s.store.update(|st| st.current = Some(synced_file.clone())).unwrap();
        let (_, before) = synced(&s.store).unwrap();
        s.store.update(|st| st.current = Some(other.clone())).unwrap();
        let bytes = fs::read(&synced_file).unwrap();
        update(&s.store, &synced_file, &before.location, |r| r.synced = Some(hash_hex(&bytes))).unwrap();
        let state = s.store.read(State::clone);
        assert!(state.databases.iter().find(|d| d.file == other).unwrap().remote().is_none());
        assert_ne!(state.databases.iter().find(|d| d.file == synced_file).unwrap().remote().unwrap().synced, before.synced);
    }

    /// A second local database with the fixture's content, not synced, current.
    fn second_database(s: &Setup) -> PathBuf {
        let path = s.store.dir().join("second.kdbx");
        fs::copy(&s.remote.path, &path).unwrap();
        s.store.update(|st| {
            st.select(path.clone());
        })
        .unwrap();
        s.session.set(Some(Vault::open(&path, Some("test"), None).unwrap()));
        path
    }

    #[test]
    fn linking_to_the_same_content_links_at_once() {
        let s = setup();
        let second = second_database(&s);
        assert_eq!(link(&s.store, &second, Location::Folder { path: s.remote.path.clone() }, None, None), Ok(true));
        assert_eq!(s.sync(), Ok(Outcome::UpToDate));
    }

    #[test]
    fn linking_to_a_different_file_asks_and_each_choice_syncs_its_way() {
        for (choice, expected) in [
            (LinkChoice::Merge, "both"),
            (LinkChoice::UseRemote, "remote"),
            (LinkChoice::KeepLocal, "local"),
        ] {
            let s = setup();
            let second = second_database(&s);
            s.edit_here("Mail", "here");
            s.elsewhere(|db| db.root_mut().add_entry().set_unprotected(fields::TITLE, "Added there"));
            let folder = Location::Folder { path: s.remote.path.clone() };
            assert_eq!(link(&s.store, &second, folder.clone(), None, None), Ok(false));
            assert!(s.store.read(|st| st.remote().is_none()), "nothing linked without a choice");
            assert_eq!(link(&s.store, &second, folder, Some(choice), None), Ok(true));
            s.sync().unwrap();
            let titles = s.remote_titles();
            let (added, mine) = (titles.contains(&"Added there".to_string()), s.remote_password("Mail") == "here");
            match expected {
                "both" => assert!(added && mine, "{choice:?}"),
                "remote" => assert!(added && !mine && s.password_here("Mail") != "here", "{choice:?}"),
                _ => assert!(!added && mine && sibling(&second, ".folder.remote.bak").exists(), "{choice:?}"),
            }
        }
    }

    #[test]
    fn a_remote_file_gone_is_put_back() {
        let s = setup();
        assert_eq!(s.sync(), Ok(Outcome::UpToDate));
        fs::remove_file(&s.remote.path).unwrap();
        assert_eq!(s.sync(), Ok(Outcome::Uploaded));
        let working = s.store.read(|st| st.current.clone()).unwrap();
        assert_eq!(fs::read(&s.remote.path).unwrap(), fs::read(working).unwrap());
    }

    #[test]
    fn keeping_this_file_merges_a_change_made_there_after_the_choice() {
        let s = setup();
        let second = second_database(&s);
        s.edit_here("Mail", "here");
        s.elsewhere(|db| db.root_mut().add_entry().set_unprotected(fields::TITLE, "Added there"));
        let folder = Location::Folder { path: s.remote.path.clone() };
        assert_eq!(link(&s.store, &second, folder, Some(LinkChoice::KeepLocal), None), Ok(true));
        // Another device writes before the first sync carries the choice out.
        s.elsewhere(|db| db.root_mut().add_entry().set_unprotected(fields::TITLE, "Added after the choice"));
        assert!(matches!(s.sync(), Ok(Outcome::Merged(_))));
        assert!(s.remote_titles().contains(&"Added after the choice".to_string()));
        assert_eq!(s.remote_password("Mail"), "here");
    }

    #[test]
    fn a_remote_file_with_another_key_is_not_linked() {
        let s = setup();
        let second = second_database(&s);
        let other = s.remote.path.with_file_name("other-key.kdbx");
        let mut db = Database::open(&mut File::open(&s.remote.path).unwrap(), key()).unwrap();
        db.config.version = keepass::config::DatabaseVersion::KDB4(1);
        db.save(&mut File::create(&other).unwrap(), DatabaseKey::new().with_password("another")).unwrap();
        let snapshot = s.session.read(Vault::snapshot).unwrap().unwrap();
        let refused = link(&s.store, &second, Location::Folder { path: other }, Some(LinkChoice::KeepLocal), Some(&snapshot));
        assert!(refused.unwrap_err().contains("does not open"));
        assert!(s.store.read(|st| st.remote().is_none()));
    }

    #[test]
    fn a_missing_working_copy_is_downloaded_again() {
        let s = setup();
        let working = s.store.read(|st| st.current.clone()).unwrap();
        fs::remove_file(&working).unwrap();
        ensure_working_copy(&s.store).unwrap();
        assert_eq!(fs::read(working).unwrap(), fs::read(&s.remote.path).unwrap());
    }

    #[test]
    fn a_new_key_from_another_device_unlocks_a_locked_one() {
        let s = setup();
        s.session.set(None); // locked here
        let new = || DatabaseKey::new().with_password("new");
        s.elsewhere_keyed(key(), new(), |_| {});
        let working = s.store.read(|st| st.current.clone()).unwrap();
        // This copy is still on the old key; the remote file opens with the new one.
        assert!(Vault::open_with_key(&working, new()).is_err());
        let vault = Vault::open_current(&s.store, &working, new()).unwrap();
        assert!(vault.uses_key(&new()).unwrap());
        assert!(crate::dbfile::sibling(&working, crate::dbfile::BAK).exists(), "the copy it replaced is kept");
        assert!(!has_pending(&s.store), "in step with the remote file");
        // A wrong one stays wrong.
        assert_eq!(Vault::open_current(&s.store, &working, DatabaseKey::new().with_password("other")).err().unwrap(), crate::dbfile::OpenError::WrongKey);
    }

    #[test]
    fn a_store_turned_off_pauses_the_sync_and_refuses_new_links() {
        let s = setup();
        s.edit_here("Mail", "changed here");
        // As a setting kept from before a store in use could not be turned
        // off: the database here syncs with Dropbox (the test's remote file is
        // still the folder's), and Dropbox is off.
        let dropbox = Location::Dropbox { path: "/base.kdbx".into() };
        let keep = |off: serde_json::Value| s.store.update(|state| { state.settings.insert("disabledModules".into(), off); }).unwrap();
        s.store.update(|state| state.databases.iter_mut().for_each(|d| d.remotes_mut()[0].location = dropbox.clone())).unwrap();
        keep(serde_json::json!(["stores:dropbox"]));
        // The change waits here: the sync pauses, local-only, without failing,
        // and the status says so rather than "Synced".
        assert_eq!(s.sync(), Ok(Outcome::Paused));
        assert!(settled(&Ok(Outcome::Paused)), "a background upload does not retry it");
        assert!(has_pending(&s.store));
        let (text, problem) = describe(&s.store, &dropbox, &Ok(Outcome::Paused));
        assert!(problem && text.starts_with("Dropbox is turned off") && text.contains("changes wait here"), "{text}");
        assert_ne!(s.remote_password("Mail"), "changed here");
        // Nothing new links to it either: the picker already hides it, and
        // the core refuses a direct call with where to turn it back on.
        for refused in [
            start(&s.store, dropbox.clone(), s.store.dir().join("other.kdbx")),
            attach(&s.store, &PathBuf::from("base.kdbx"), dropbox.clone(), "r".into(), b"bytes"),
            link(&s.store, &PathBuf::from("base.kdbx"), dropbox.clone(), None, None).map(|_| ()),
        ] {
            let why = refused.err().unwrap();
            assert!(why.contains("turned off in Settings"), "{why}");
        }
        // Turned back on, the waiting change goes up.
        Settings::of(&s.store).set("disabledModules", serde_json::json!([])).unwrap();
        assert_eq!(s.sync(), Ok(Outcome::Uploaded));
        assert_eq!(s.remote_password("Mail"), "changed here");
    }

    #[test]
    fn a_new_key_waits_while_changes_here_are_not_sent() {
        let s = setup();
        s.edit_here("Mail", "changed here"); // saved here, not sent yet
        s.session.set(None);
        let new = || DatabaseKey::new().with_password("new");
        s.elsewhere_keyed(key(), new(), |_| {});
        let working = s.store.read(|st| st.current.clone()).unwrap();
        let refused = Vault::open_current(&s.store, &working, new()).err().unwrap().to_string();
        assert!(refused.contains("unlock with that first"), "{refused}");
        // The old key still opens this copy, with its change.
        assert!(Vault::open_current(&s.store, &working, key()).is_ok());
    }

    /// A device whose database syncs with two files, one at a time: the state
    /// keeps one remote file, so each one's part of it is swapped in for its pass.
    struct TwoStores {
        device: Setup,
        remotes: [store::Remote; 2],
    }

    impl TwoStores {
        /// This PC and another device, both in step with the same two files.
        fn pair() -> (TwoStores, TwoStores) {
            let pc = setup();
            let second = pc.remote.path.with_file_name("second.kdbx");
            fs::copy(&pc.remote.path, &second).unwrap();
            let phone = pc.other_device();
            let both = |device: Setup| {
                let first = device.store.read(|st| st.remote().cloned()).unwrap();
                let other = store::Remote { location: Location::Folder { path: second.clone() }, ..first.clone() };
                let mut device = TwoStores { device, remotes: [first, other] };
                assert!(device.quiet([0, 1]));
                device
            };
            (both(pc), both(phone))
        }

        fn path(&self, at: usize) -> PathBuf {
            let Location::Folder { path } = &self.remotes[at].location else { unreachable!() };
            path.clone()
        }

        /// Runs `with` with the state on the file `at`.
        fn on<T>(&mut self, at: usize, with: impl FnOnce(&Setup) -> T) -> T {
            let store = &self.device.store;
            store.update(|st| st.current_mut().unwrap().set_remote(Some(self.remotes[at].clone()))).unwrap();
            let done = with(&self.device);
            self.remotes[at] = store.read(|st| st.remote().cloned()).unwrap();
            done
        }

        fn sync(&mut self, at: usize) -> Result<Outcome, SyncError> {
            let folder = Folder { path: self.path(at) };
            self.on(at, |d| sync(&folder, &d.store, &d.session))
        }

        /// Syncs with both files in `order`; true when neither had anything to do.
        fn quiet(&mut self, order: [usize; 2]) -> bool {
            order.map(|at| self.sync(at).unwrap() == Outcome::UpToDate) == [true, true]
        }
    }

    /// Syncs both devices until nothing is left to do, a whole device at a
    /// time or, `in_turn`, a file each, and checks they ended on one file.
    fn settle(pc: &mut TwoStores, phone: &mut TwoStores, phones_order: [usize; 2], in_turn: bool) {
        let settled = (0..6).any(|_| {
            if in_turn {
                [0, 1].map(|i| [pc.sync(i), phone.sync(phones_order[i])]) == [[Ok(Outcome::UpToDate), Ok(Outcome::UpToDate)], [Ok(Outcome::UpToDate), Ok(Outcome::UpToDate)]]
            } else {
                [pc.quiet([0, 1]), phone.quiet(phones_order)] == [true, true]
            }
        });
        assert!(settled, "the devices go on writing over each other");
        assert_eq!(fs::read(pc.path(0)).unwrap(), fs::read(pc.path(1)).unwrap());
    }

    /// Both devices edit, each with only one of the files in reach.
    fn edited_apart() -> (TwoStores, TwoStores) {
        let (mut pc, mut phone) = TwoStores::pair();
        pc.device.edit_here("Mail", "from the PC");
        assert_eq!(pc.sync(0), Ok(Outcome::Uploaded));
        // Times are kept to the second.
        std::thread::sleep(std::time::Duration::from_millis(1100));
        phone.device.edit_here("Mail", "from the phone");
        assert_eq!(phone.sync(1), Ok(Outcome::Uploaded));
        (pc, phone)
    }

    #[test]
    fn devices_that_reached_different_stores_end_on_one_file() {
        for (order, in_turn) in [([0, 1], false), ([1, 0], false), ([0, 1], true), ([1, 0], true)] {
            let (mut pc, mut phone) = edited_apart();
            settle(&mut pc, &mut phone, order, in_turn);
            for device in [&pc.device, &phone.device] {
                assert_eq!(device.password_here("Mail"), "from the phone");
                let versions = device.session.read(|v| {
                    let id = v.listing().entries.into_iter().find(|e| e.title == "Mail").unwrap().id;
                    v.history(&id).unwrap().len()
                });
                assert_eq!(versions, Ok(2), "the edit that lost is in the history");
            }
        }
    }

    #[test]
    fn a_key_changed_with_one_store_in_reach_ends_in_both() {
        for in_turn in [false, true] {
            a_key_changed_apart(in_turn);
        }
    }

    fn a_key_changed_apart(in_turn: bool) {
        let (mut pc, mut phone) = TwoStores::pair();
        let new = || DatabaseKey::new().with_password("new");
        pc.device.session.with_mut(|v| v.change_key((Some("test"), None), Some("new"), None)).unwrap();
        assert_eq!(pc.sync(0), Ok(Outcome::Uploaded));
        std::thread::sleep(std::time::Duration::from_millis(1100));
        phone.device.edit_here("Mail", "from the phone");
        assert_eq!(phone.sync(1), Ok(Outcome::Uploaded));
        assert_eq!(phone.sync(0), Err(SyncError::OtherKey));
        pc.quiet([0, 1]);
        phone.device.session.with_mut(|v| v.remember_key(new())).unwrap();
        for at in [0, 1] {
            phone.on(at, |d| check_again(&d.store));
        }
        settle(&mut pc, &mut phone, [0, 1], in_turn);
        assert!(pc.device.uses_key("new") && phone.device.uses_key("new"));
        assert!(Vault::open(&pc.path(1), Some("new"), None).is_ok());
        assert_eq!(pc.device.password_here("Mail"), "from the phone");
    }

    #[test]
    fn a_file_that_differs_in_anything_is_taken_whatever_its_hash() {
        // Written again and again, so its hash falls on both sides of ours.
        for n in 0..8 {
            let s = setup();
            s.elsewhere(|db| db.meta.color = format!("#00000{n}").parse().ok());
            let theirs = fs::read(&s.remote.path).unwrap();
            assert!(matches!(s.sync(), Ok(Outcome::Downloaded(_))));
            assert_eq!(fs::read(&s.remote.path).unwrap(), theirs);
        }
    }

    #[test]
    fn of_two_files_with_the_same_data_the_smaller_hash_stays() {
        let mut kept = [false, false];
        for _ in 0..40 {
            let s = setup();
            s.elsewhere(|_| ());
            s.sync().unwrap();
            let ours = fs::read(&s.remote.path).unwrap();
            s.elsewhere(|_| ()); // saved again as it is, with new random bytes
            let theirs = fs::read(&s.remote.path).unwrap();
            let smaller = hash_hex(&ours) < hash_hex(&theirs);
            assert_eq!(s.sync(), Ok(if smaller { Outcome::Uploaded } else { Outcome::Downloaded(Vec::new()) }));
            assert_eq!(fs::read(&s.remote.path).unwrap(), if smaller { ours } else { theirs });
            assert_eq!(s.sync(), Ok(Outcome::UpToDate));
            kept[usize::from(smaller)] = true;
            if kept == [true, true] {
                return;
            }
        }
        panic!("one side only was tried: {kept:?}");
    }

    /// Changes the remote file `at` as another program on the same key does.
    fn changed_in(device: &TwoStores, at: usize, change: impl FnOnce(&mut Database)) {
        let mut db = Database::open(&mut File::open(device.path(at)).unwrap(), key()).unwrap();
        change(&mut db);
        db.config.version = keepass::config::DatabaseVersion::KDB4(1);
        db.save(&mut File::create(device.path(at)).unwrap(), key()).unwrap();
    }

    #[test]
    fn a_difference_only_in_a_group_a_setting_or_a_deletion_reaches_both_stores() {
        let later = || Some(keepass::db::Times::now() + chrono::Duration::seconds(5));
        for order in [[0, 1], [1, 0]] {
            let (mut pc, mut phone) = TwoStores::pair();
            let gone = uuid::Uuid::from_u128(7);
            let mut group = None;
            changed_in(&pc, 0, |db| {
                let id = db.iter_all_groups().find(|g| g.parent().is_some()).unwrap().id();
                let mut g = db.group_mut(id).unwrap();
                g.name = "Renamed".into();
                g.times.last_modification = later();
                group = Some(id);
                db.deleted_objects.insert(gone, later());
            });
            changed_in(&pc, 1, |db| {
                db.meta.database_name = Some("Named elsewhere".into());
                db.meta.database_name_changed = later();
                db.root_mut().add_group().name = "Empty".into();
            });
            assert!(matches!(pc.sync(0), Ok(Outcome::Downloaded(_))));
            assert!(matches!(phone.sync(1), Ok(Outcome::Downloaded(_))));
            settle(&mut pc, &mut phone, order, false);
            for at in [0, 1] {
                let db = Database::open(&mut File::open(pc.path(at)).unwrap(), key()).unwrap();
                assert_eq!(db.group(group.unwrap()).unwrap().name, "Renamed");
                assert!(db.deleted_objects.contains_key(&gone));
                assert_eq!(db.meta.database_name.as_deref(), Some("Named elsewhere"));
                assert_eq!(db.iter_all_groups().filter(|g| g.name == "Empty").count(), 1);
            }
        }
    }

    #[test]
    fn differences_no_time_tells_of_do_not_go_round_for_ever() {
        use crate::encryption::{Cipher, Encryption, Kdf};
        let encrypted = |iterations| Encryption { cipher: Cipher::ChaCha20, kdf: Kdf::Argon2id, iterations, memory: 8 << 20, parallelism: 1 };
        let (mut pc, mut phone) = TwoStores::pair();
        for (at, iterations) in [(0, 2), (1, 3)] {
            changed_in(&pc, at, |db| {
                crate::encryption::apply(&mut db.config, &encrypted(iterations)).unwrap();
                db.meta.last_selected_group = Some(uuid::Uuid::from_u128(iterations.into()));
            });
        }
        assert!(matches!(pc.sync(0), Ok(Outcome::Downloaded(_))));
        assert!(matches!(phone.sync(1), Ok(Outcome::Downloaded(_))));
        settle(&mut pc, &mut phone, [0, 1], false);
        let kept = [&pc, &phone].map(|d| d.device.store.read(|st| sibling(st.current.as_ref().unwrap(), ".folder.remote.bak").exists()));
        assert!(kept.contains(&true), "the file that gave way is kept");
    }

    #[test]
    fn encryption_changed_elsewhere_later_is_taken_in_a_merge() {
        use crate::encryption::{Cipher, Encryption, Kdf};
        let s = setup();
        let phone = s.other_device();
        let wanted = Encryption { cipher: Cipher::ChaCha20, kdf: Kdf::Argon2id, iterations: 2, memory: 8 << 20, parallelism: 1 };
        phone.session.with_mut(|v| v.set_encryption(&wanted)).unwrap();
        assert_eq!(phone.sync(), Ok(Outcome::Uploaded));
        s.edit_here("Mail", "from the PC");
        assert!(matches!(s.sync(), Ok(Outcome::Merged(_))));
        assert_eq!(s.session.read(|v| v.settings().encryption).unwrap(), wanted);
        assert_eq!(s.password_here("Mail"), "from the PC");
    }
}
