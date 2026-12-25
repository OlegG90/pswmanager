//! A database synced with a folder, a WebDAV server, a cloud or a document on
//! Android goes through SyncKit's class A (its spec §6.1): SyncKit decides
//! between the working copy and the remote file from what it remembers of the
//! last sync, and the KeePass merge is the app's hook.

use crate::dbfile::{hash_hex, remote_bak, sibling, KeyChange, OpenError, Snapshot};
use crate::identity::Identity;
use crate::remote::{revision_of, FileStore, Location, Remote};
use crate::session::Session;
use crate::store::{self, Store};
use crate::sync::{cannot_open, Outcome, SyncError};
use crate::syncs::{OTHER_DATABASE, OTHER_KEY};
use crate::vault::Tie;
use keepass::Database;
use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};
use synckit::{Engine, FileHooks, Handler, Job, Kind, Link, Local, Merge, Revision, StoreError, Synced, Verdict};

/// How often a pass is decided again when the working copy changes under it.
const ATTEMPTS: usize = 3;

/// SyncKit's engine for the data folder `dir`: one per folder in the process,
/// shared by the window and the background upload, so two passes on one
/// database never overlap.
fn engine(dir: &Path) -> Result<Engine, SyncError> {
    static ENGINES: OnceLock<Mutex<HashMap<PathBuf, Engine>>> = OnceLock::new();
    let mut engines = ENGINES.get_or_init(Mutex::default).lock().unwrap();
    if let Some(engine) = engines.get(dir) {
        return Ok(engine.clone());
    }
    let engine = Engine::start(dir, None, Vec::new(), Arc::new(Unscheduled)).map_err(|e| SyncError::Failed(format!("Cannot start syncing: {e}")))?;
    engines.insert(dir.to_path_buf(), engine.clone());
    Ok(engine)
}

/// The engine's handler. The app runs each pass itself when it syncs (its own
/// schedule, the unlock, the background upload), so the engine queues nothing.
struct Unscheduled;

impl Handler for Unscheduled {
    fn run(&self, _: &Job) -> Result<(), StoreError> {
        Ok(())
    }

    fn stores(&self, _: &str) -> Vec<String> {
        Vec::new()
    }
}

/// The class A dataset of the database whose working copy is `working`,
/// synced with `location`: what SyncKit remembers of one never stands for
/// another, nor for the same database linked to another file.
fn dataset(working: &Path, location: &Location) -> String {
    let both = format!("{}\n{}", working.display(), serde_json::to_string(location).unwrap_or_default());
    format!("database-{}", &hash_hex(both.as_bytes())[..16])
}

/// Forgets what SyncKit remembers of the database's file in `location`: it
/// was linked anew, and the next sync starts from the app's choice.
pub(crate) fn forget(store: &Store, working: &Path, location: &Location) {
    if let Ok(engine) = engine(store.dir()) {
        engine.forget_file(&dataset(working, location), store_id(location));
    }
}

/// The id of the SyncKit store `location` is in.
fn store_id(location: &Location) -> &'static str {
    match location {
        Location::Folder { .. } => "folder",
        Location::WebDav { .. } => "webdav",
        Location::Dropbox { .. } => "dropbox",
        Location::GoogleDrive { .. } => "gdrive",
        Location::OneDrive { .. } => "onedrive",
        Location::Document { .. } => "document",
    }
}

/// The databases whose remote file changed while they were locked, by
/// dataset. While one stays locked, every pass would wait for the unlock
/// again, so none runs.
fn waiting() -> &'static Mutex<HashSet<String>> {
    static WAITING: OnceLock<Mutex<HashSet<String>>> = OnceLock::new();
    WAITING.get_or_init(Mutex::default)
}

/// Keeps, or forgets, that the dataset's remote file waits for the unlock.
fn set_waiting(dataset: &str, waits: bool) {
    let mut waiting = waiting().lock().unwrap();
    if waits {
        waiting.insert(dataset.to_string());
    } else {
        waiting.remove(dataset);
    }
}

/// Makes the next pass read again a remote file it refused: the person gave
/// a key, or asked to sync now. Nothing for a database not synced.
pub(crate) fn check_again(store: &Store) {
    if !store.read(|s| s.remote().is_some()) {
        return;
    }
    if let Ok(engine) = engine(store.dir()) {
        engine.sync_now();
    }
}

/// The sync state of the database at `working` with its file at `location`.
fn state_of(store: &Store, working: &Path, location: &Location) -> Option<store::Remote> {
    store.read(|s| s.databases.iter().find(|d| d.file == working)?.syncing().iter().find(|r| r.location == *location).cloned())
}

/// Syncs the working copy with its remote file at `location`
/// ([crate::sync::sync_one]): `file` in SyncKit's store, and `remote` as the
/// app reaches it, for the revision the sync state keeps.
pub(crate) fn sync(file: &FileStore, remote: &dyn Remote, store: &Store, session: &Session, working: &Path, location: &Location) -> Result<Outcome, SyncError> {
    let state = state_of(store, working, location).ok_or_else(|| SyncError::Failed("The database is not synced".into()))?;
    let remote_bak = sibling(working, &remote_bak(&store.read(|s| s.copy_tag(location))));
    let engine = engine(store.dir())?;
    let dataset = dataset(working, location);
    if !session.is_unlocked() && waiting().lock().unwrap().contains(&dataset) {
        return Ok(Outcome::WaitingForUnlock);
    }
    let mut taken = None;
    for _ in 0..ATTEMPTS {
        let hooks = Hooks::new(working, &remote_bak, store, session);
        let pass = match engine.sync_file(&dataset, file.store.as_ref(), &file.path, &hooks) {
            // Not linked yet in SyncKit (just linked, or linked before the
            // app synced through it), or the remote file is gone.
            Ok(unlinked @ (Synced::Differs | Synced::Missing)) => {
                engine.link_file(&dataset, file.store.as_ref(), &file.path, &hooks, link_choice(&unlinked, working, &state, remote))
            }
            other => other,
        };
        taken = hooks.taken.take().or(taken);
        let waits = matches!(pass, Ok(Synced::Deferred)) && !session.is_unlocked();
        set_waiting(&dataset, waits);
        if let Some(problem) = hooks.problem.take() {
            return Err(problem);
        }
        let outcome = match pass.map_err(|e| failure(e, file)) {
            Ok(Synced::Nothing) => Outcome::UpToDate,
            Ok(Synced::Uploaded) => taken.take().unwrap_or(Outcome::Uploaded),
            // A download the database saved otherwise went up as saved.
            Ok(Synced::Downloaded | Synced::Merged(_)) => taken.take().unwrap_or(Outcome::Downloaded(Vec::new())),
            // Refused before for a key: locked, the key can't be asked for.
            Ok(Synced::Deferred) | Err(SyncError::OtherKey | SyncError::OtherDatabase) if !session.is_unlocked() => return Ok(Outcome::WaitingForUnlock),
            // The working copy changed under the merge: decided again.
            Ok(Synced::Deferred) => continue,
            Ok(Synced::Differs | Synced::Missing) => return Err(SyncError::Failed("The remote file could not be linked".into())),
            Err(e) => return Err(e),
        };
        keep_state(store, working, location, remote, &outcome, hooks.in_step.take())?;
        settle_identity(store, session, working).map_err(|e| SyncError::Failed(format!("Cannot save the sync state: {e}")))?;
        return Ok(outcome);
    }
    Err(SyncError::Failed("The working copy keeps changing; try again in a moment".into()))
}

/// A pass's failure as the sync says it. A remote file refused before fails
/// with the reason `verify` gave, which for one no key here opens is
/// [OTHER_KEY], and for another database [OTHER_DATABASE]: the person is asked
/// again. SyncKit keeps that reason in `synckit.json`, so rewording either
/// turns a refusal kept from before into a plain failure until the file changes.
fn failure(e: StoreError, file: &FileStore) -> SyncError {
    match (&e.kind, e.message.as_str()) {
        (Kind::Data, OTHER_KEY) => SyncError::OtherKey,
        (Kind::Data, OTHER_DATABASE) => SyncError::OtherDatabase,
        _ => SyncError::from((file.error)(e)),
    }
}

/// How a database not linked in SyncKit yet links with the remote file, from
/// the app's sync state: the person's choice when linking
/// ([crate::sync::link]), or, for a database the app synced before, which
/// side changed since. A remote file gone is put back.
fn link_choice(unlinked: &Synced, working: &Path, state: &store::Remote, remote: &dyn Remote) -> Link {
    if *unlinked == Synced::Missing {
        return Link::KeepLocal;
    }
    let local = fs::read(working).ok().map(|bytes| hash_hex(&bytes));
    // The remote file is still the one the app last saw (or the person chose
    // over): a weak tag can name two versions, so it never says so.
    let unchanged_there = || state.revision.as_ref().is_some_and(|seen| !matches!(revision_of(seen), Revision::Weak(_)) && remote.revision().ok().flatten().as_ref() == Some(seen));
    match &state.synced {
        // Nothing changed here since: the remote file is taken.
        Some(synced) if local.as_ref() == Some(synced) => Link::UseRemote,
        // Nothing changed there since (Keep this file, or only this side
        // changed): this file goes up.
        _ if unchanged_there() => Link::KeepLocal,
        _ => Link::Merge,
    }
}

/// After a pass that left both sides equal: what the person chose when linking
/// another database is done, so the next file of another one is asked about,
/// and the ids are those of the database as it is now.
fn settle_identity(store: &Store, session: &Session, working: &Path) -> std::io::Result<()> {
    let now = session.read(|v| v.identity()).ok();
    store.update_if(|s| {
        let Some(known) = s.databases.iter_mut().find(|d| d.file == working) else { return false };
        let agreed = known.agreed.take().is_some();
        now.is_some_and(|now| known.remember_ids(&now)) || agreed
    })
}

/// Keeps the app's sync state in step with a pass that ended with both sides
/// equal: the working copy's version (`in_step`), and the store's revision
/// when the remote file changed, which unlocking with another key compares
/// ([crate::sync::take_remote_with_key]).
fn keep_state(store: &Store, working: &Path, location: &Location, remote: &dyn Remote, outcome: &Outcome, in_step: Option<String>) -> Result<(), SyncError> {
    let Some(synced) = in_step else { return Ok(()) };
    let before = state_of(store, working, location);
    let unchanged = *outcome == Outcome::UpToDate && before.as_ref().is_some_and(|r| r.revision.is_some() && r.synced.as_ref() == Some(&synced));
    if unchanged {
        return Ok(());
    }
    let revision = remote.revision().ok().flatten();
    crate::sync::update(store, working, location, |r| {
        r.synced = Some(synced);
        if revision.is_some() {
            r.revision = revision;
        }
    })
}

/// A remote file `verify` read with the database's keys, for the merge or the
/// download after it.
struct Read {
    hash: String,
    since: Snapshot,
    theirs: Database,
    key_change: KeyChange,
}

/// The app's side of a pass: the working copy, read and written through the
/// unlocked database, whose keys open the remote file. A mark is the working
/// copy's SHA-256, as the sync state keeps it.
struct Hooks<'a> {
    working: &'a Path,
    /// Where the remote file an upload replaces is kept.
    remote_bak: &'a Path,
    store: &'a Store,
    session: &'a Session,
    read: RefCell<Option<Read>>,
    /// What taking the remote file did, with the entries that differ.
    taken: RefCell<Option<Outcome>>,
    /// Why the pass stopped, when the app stopped it (a key, a refused file,
    /// the working copy unreadable): said as it is, not as a store failure.
    problem: RefCell<Option<SyncError>>,
    /// The working copy's mark when it was last found in step with the
    /// remote file, or saved so.
    in_step: RefCell<Option<String>>,
}

impl<'a> Hooks<'a> {
    fn new(working: &'a Path, remote_bak: &'a Path, store: &'a Store, session: &'a Session) -> Self {
        Hooks { working, remote_bak, store, session, read: RefCell::default(), taken: RefCell::default(), problem: RefCell::default(), in_step: RefCell::default() }
    }

    /// Stops the pass with `problem`, which [sync] gives.
    fn fail(&self, problem: SyncError) -> String {
        let message = match &problem {
            SyncError::OtherKey => OTHER_KEY.into(),
            SyncError::OtherDatabase => OTHER_DATABASE.into(),
            SyncError::Offline(m) | SyncError::SignIn(m) | SyncError::Failed(m) => m.clone(),
        };
        *self.problem.borrow_mut() = Some(problem);
        message
    }

    /// Notes that the working copy at `mark` is in step with the remote file.
    fn in_step(&self, mark: &str) {
        *self.in_step.borrow_mut() = Some(mark.to_string());
    }

    fn bytes(&self) -> Result<Vec<u8>, String> {
        fs::read(self.working).map_err(|e| self.fail(SyncError::Failed(format!("Cannot read the working copy: {e}"))))
    }

    /// Whether a remote file is this database, or one the person chose to link it with.
    fn is_same(&self, theirs: &Identity) -> bool {
        let agreed = || self.store.read(|s| s.databases.iter().any(|d| d.file == self.working && d.has_agreed(theirs)));
        self.session.read(|v| v.identity().is_same(theirs)).unwrap_or(false) || agreed()
    }

    fn unsaved(&self) -> bool {
        self.session.read(|v| v.has_unsaved()).unwrap_or(false)
    }

    /// Takes the remote file `raw` that `read` holds into the unlocked
    /// database and the working copy, merged with this device's changes or
    /// not; false when the working copy changed since, or the database was
    /// locked meanwhile.
    ///
    /// Of two files that tell the same the one with the smaller hash stays,
    /// on every device: devices that reached different stores make such files,
    /// and would go on replacing each other's.
    fn take(&self, read: Read, raw: &[u8], mut merge: bool) -> Result<bool, String> {
        let same_key = matches!(read.key_change, KeyChange::Same);
        let tie = if same_key { self.session.read(|v| v.tie(&read.since, &read.theirs, merge)).ok().flatten() } else { None };
        if let Some(tie) = tie {
            if hash_hex(&self.bytes()?) < read.hash {
                if tie == Tie::Undecided {
                    self.keep_remote(raw)?;
                }
                // SyncKit finds the working copy as it was and sends it.
                *self.taken.borrow_mut() = Some(Outcome::Uploaded);
                return Ok(true);
            }
            merge = false; // the remote file as it is
        }
        let taken = self.session.with_mut(|v| v.take_remote(&read.since, read.theirs, read.key_change, raw, merge));
        let outcome = match taken {
            Ok(Some(outcome)) => outcome,
            Ok(None) => return Ok(false),
            Err(_) if !self.session.is_unlocked() => return Ok(false),
            Err(message) => return Err(self.fail(SyncError::Failed(message))),
        };
        if matches!(outcome, Outcome::Merged(_)) {
            self.keep_remote(raw)?;
        }
        *self.taken.borrow_mut() = Some(outcome);
        Ok(true)
    }

    /// Keeps the remote file an upload replaces, in case the merge got it wrong.
    fn keep_remote(&self, raw: &[u8]) -> Result<(), String> {
        fs::write(self.remote_bak, raw).map_err(|e| self.fail(SyncError::Failed(format!("Cannot keep the remote copy: {e}"))))
    }

    /// The remote file `verify` read, if `raw` is that file.
    fn read_of(&self, raw: &[u8]) -> Option<Read> {
        self.read.borrow_mut().take().filter(|read| read.hash == hash_hex(raw))
    }
}

impl FileHooks for Hooks<'_> {
    fn read_local(&self) -> Result<Local, String> {
        let bytes = self.bytes()?;
        let mark = hash_hex(&bytes);
        self.in_step(&mark);
        Ok(Local { bytes, mark })
    }

    fn local_changed_since(&self, mark: &str) -> bool {
        let changed = self.bytes().map_or(true, |bytes| hash_hex(&bytes) != mark);
        if !changed {
            self.in_step(mark);
        }
        changed
    }

    /// Reads the remote file with the unlocked database's keys. Locked, it
    /// waits for the unlock. A file no key opens, or one that cannot be
    /// opened, is refused, and so is another database, which the person is asked
    /// about first: SyncKit reads it again once it changes, or when the
    /// person gives a key or asks to sync now ([check_again]). The reason it
    /// keeps names no key and nothing of the file.
    fn verify(&self, remote: &[u8]) -> Verdict {
        let Ok(Some(since)) = self.session.read(|v| v.snapshot()) else { return Verdict::Defer };
        match since.parse(remote) {
            Ok((theirs, _)) if !self.is_same(&Identity::of(&theirs)) => Verdict::Refuse(self.fail(SyncError::OtherDatabase)),
            Ok((theirs, key_change)) => {
                *self.read.borrow_mut() = Some(Read { hash: hash_hex(remote), since, theirs, key_change });
                Verdict::Accept
            }
            Err(OpenError::OtherKey(_)) => Verdict::Refuse(self.fail(SyncError::OtherKey)),
            Err(refused) => Verdict::Refuse(self.fail(cannot_open(refused))),
        }
    }

    /// Merges into the unlocked database, which saves the working copy.
    fn merge(&self, _local: &[u8], remote: &[u8]) -> Merge {
        let Some(read) = self.read_of(remote) else { return Merge::Defer };
        match self.take(read, remote, true) {
            Ok(true) => self.bytes().map_or(Merge::Defer, |merged| Merge::Done(merged, serde_json::Value::Null)),
            Ok(false) | Err(_) => Merge::Defer,
        }
    }

    /// The merge saved the working copy already; a download is taken into the
    /// unlocked database, which saves it, merged with the changes it keeps
    /// and has not written yet. SyncKit reads the working copy back: a remote
    /// file saved otherwise (by the key, or those changes) goes up as saved.
    fn replace_local(&self, bytes: &[u8], mark: &str) -> Result<Option<String>, String> {
        let now = hash_hex(&self.bytes()?);
        if now == hash_hex(bytes) {
            return Ok(Some(now));
        }
        if now != mark {
            return Ok(None);
        }
        let Some(read) = self.read_of(bytes) else { return Err(self.fail(SyncError::Failed("The remote copy was not checked".into()))) };
        if !self.take(read, bytes, self.unsaved())? {
            return Ok(None);
        }
        Ok(Some(hash_hex(&self.bytes()?)))
    }
}
