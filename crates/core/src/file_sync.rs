//! A database synced with a folder or a WebDAV server goes through SyncKit's
//! class A (its spec §6.1): SyncKit decides between the working copy and the
//! remote file from what it remembers of the last sync, and the KeePass merge
//! is the app's hook. A database synced with a cloud keeps [crate::sync]'s own
//! decision until the clouds move onto SyncKit too.

use crate::dbfile::{hash_hex, sibling, KeyChange, OpenError, Snapshot, REMOTE_BAK};
use crate::encryption::TOO_COSTLY;
use crate::remote::{FileStore, Location, Remote};
use crate::session::Session;
use crate::store::{self, Store};
use crate::sync::{Outcome, SyncError};
use keepass::Database;
use std::cell::RefCell;
use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};
use synckit::{Engine, FileHooks, Handler, Job, Link, Local, Merge, Revision, StoreError, Synced, Verdict};

/// How many passes a sync runs before it gives up: a merge that found the
/// working copy changed under it, or a download the key had to rewrite, takes
/// another one.
const PASSES: usize = 3;

/// SyncKit's engine for the data folder `dir`: one per folder in the process,
/// shared by the window and the background upload, so two passes on one
/// database never overlap.
fn engine(dir: &Path) -> Result<Engine, SyncError> {
    static ENGINES: OnceLock<Mutex<HashMap<PathBuf, Engine>>> = OnceLock::new();
    let mut engines = ENGINES.get_or_init(Mutex::default).lock().unwrap();
    if let Some(engine) = engines.get(dir) {
        return Ok(engine.clone());
    }
    let engine = Engine::start(dir, None, Vec::new(), Arc::new(Passes)).map_err(|e| SyncError::Failed(format!("Cannot start syncing: {e}")))?;
    engines.insert(dir.to_path_buf(), engine.clone());
    Ok(engine)
}

/// The engine's handler. The app runs each pass itself when it syncs (its own
/// schedule, the unlock, the background upload), so the engine queues nothing.
struct Passes;

impl Handler for Passes {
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
    if let Some(id) = store_id(location) {
        if let Ok(engine) = engine(store.dir()) {
            engine.forget_file(&dataset(working, location), id);
        }
    }
}

/// The id of the SyncKit store `location` is in, for a store class A syncs.
fn store_id(location: &Location) -> Option<&'static str> {
    match location {
        Location::Folder { .. } => Some("folder"),
        Location::WebDav { .. } => Some("webdav"),
        _ => None,
    }
}

/// Remote files a pass found changed while the database was locked, by
/// dataset, at the store's strong tag: until that changes, a pass while still
/// locked waits for the unlock without reading the file again.
fn waiting() -> &'static Mutex<HashMap<String, Revision>> {
    static WAITING: OnceLock<Mutex<HashMap<String, Revision>>> = OnceLock::new();
    WAITING.get_or_init(Mutex::default)
}

/// Syncs the working copy with the remote file `file` ([crate::sync::sync]).
/// `remote` is the same file as the app reaches it, for the revision the
/// sync state keeps.
pub(crate) fn sync(file: &FileStore, remote: &dyn Remote, store: &Store, session: &Session) -> Result<Outcome, SyncError> {
    let (working, state) = synced(store).ok_or_else(|| SyncError::Failed("The database is not synced".into()))?;
    let engine = engine(store.dir())?;
    let dataset = dataset(&working, &state.location);
    let tag = strong_tag(file)?;
    if let Some(known) = known(&dataset, tag.as_ref(), session) {
        return known;
    }
    let mut taken = None;
    for _ in 0..PASSES {
        let hooks = Hooks::new(&working, session);
        let pass = match engine.sync_file(&dataset, file.store.as_ref(), &file.path, &hooks) {
            // Not linked yet in SyncKit (just linked, or linked before the
            // app synced through it), or the remote file is gone.
            Ok(Synced::Differs | Synced::Missing) => engine.link_file(&dataset, file.store.as_ref(), &file.path, &hooks, link_choice(&working, &state, remote)),
            other => other,
        };
        taken = hooks.taken.take().or(taken);
        let deferred = matches!(pass, Ok(Synced::Deferred));
        remember_waiting(&dataset, tag.as_ref(), deferred && !session.is_unlocked());
        if let Some(problem) = hooks.problem.take() {
            note_unopened(&problem, file, tag.as_ref(), session);
            return Err(problem);
        }
        let outcome = match pass.map_err(|e| SyncError::from((file.error)(e)))? {
            Synced::Nothing => Outcome::UpToDate,
            Synced::Uploaded => taken.take().unwrap_or(Outcome::Uploaded),
            // The key rewrote the remote file as it came down: it goes up next.
            Synced::Downloaded if matches!(taken, Some(Outcome::Merged(_))) => continue,
            Synced::Downloaded | Synced::Merged(_) => taken.take().unwrap_or(Outcome::Downloaded(Vec::new())),
            Synced::Deferred if !session.is_unlocked() => return Ok(Outcome::WaitingForUnlock),
            // The working copy changed under the merge: decided again.
            Synced::Deferred => continue,
            Synced::Differs | Synced::Missing => return Err(SyncError::Failed("The remote file could not be linked".into())),
        };
        keep_state(store, &working, remote, &outcome, hooks.in_step.take())?;
        return Ok(outcome);
    }
    Err(SyncError::Failed("The working copy keeps changing; try again in a moment".into()))
}

/// The store's strong tag of the remote file, if it gives one: a weak one
/// can name two versions.
fn strong_tag(file: &FileStore) -> Result<Option<Revision>, SyncError> {
    let revision = file.store.revision(&file.path).map_err(|e| SyncError::from((file.error)(e)))?;
    Ok(revision.filter(|r| matches!(r, Revision::Strong(_))))
}

/// What a sync gives without reading the remote file, when its tag says it
/// is one already found waiting: for the unlock, or for a key no device here
/// knows ([Snapshot::known_unopened]), or refused ([Snapshot::known_refused]).
fn known(dataset: &str, tag: Option<&Revision>, session: &Session) -> Option<Result<Outcome, SyncError>> {
    let tag = tag?;
    let Ok(Some(since)) = session.read(|v| v.snapshot()) else {
        return (waiting().lock().unwrap().get(dataset) == Some(tag)).then_some(Ok(Outcome::WaitingForUnlock));
    };
    let text = crate::remote::revision_text(tag.clone());
    if since.known_unopened(&text) {
        return Some(Err(SyncError::OtherKey));
    }
    since.known_refused(&text).then(|| Err(too_costly()))
}

/// Keeps, or forgets, that the remote file at `tag` waits for the unlock.
fn remember_waiting(dataset: &str, tag: Option<&Revision>, waits: bool) {
    let mut waiting = waiting().lock().unwrap();
    match tag {
        Some(tag) if waits => waiting.insert(dataset.to_string(), tag.clone()),
        _ => waiting.remove(dataset),
    };
}

/// Keeps that the remote file at `tag` opens with no key known, or was
/// refused, so it is not read again until it changes or a key is added: when
/// the store still names it so, it is the file the pass read.
fn note_unopened(problem: &SyncError, file: &FileStore, tag: Option<&Revision>, session: &Session) {
    let Some(tag) = tag else { return };
    if strong_tag(file).ok().flatten().as_ref() != Some(tag) {
        return;
    }
    let Ok(Some(since)) = session.read(|v| v.snapshot()) else { return };
    let text = crate::remote::revision_text(tag.clone());
    match problem {
        SyncError::OtherKey => since.note_unopened(&text),
        SyncError::Failed(message) if *message == too_costly_message() => since.note_refused(&text),
        _ => {}
    }
}

fn too_costly_message() -> String {
    format!("The remote copy cannot be opened: {TOO_COSTLY}")
}

fn too_costly() -> SyncError {
    SyncError::Failed(too_costly_message())
}

/// How a database not linked in SyncKit yet links with a remote file that
/// differs, from the app's sync state: the person's choice when linking
/// ([crate::sync::link]), or, for a database the app synced before, which
/// side changed since. A remote file gone is put back whatever the choice.
fn link_choice(working: &Path, state: &store::Remote, remote: &dyn Remote) -> Link {
    let local = fs::read(working).ok().map(|bytes| hash_hex(&bytes));
    match (&state.revision, &state.synced) {
        // Keep this file: only the local side counts as changed.
        (Some(_), None) => Link::KeepLocal,
        // Nothing changed here since: the remote file is taken.
        (_, Some(synced)) if local.as_ref() == Some(synced) => Link::UseRemote,
        // Nothing changed there since: this file goes up.
        (Some(revision), _) if remote.revision().ok().flatten().as_ref() == Some(revision) => Link::KeepLocal,
        _ => Link::Merge,
    }
}

/// Keeps the app's sync state in step with a pass that ended with both sides
/// equal: the working copy's version (`in_step`), and the store's revision
/// when the remote file changed, which unlocking with another key compares
/// ([crate::sync::take_remote_with_key]).
fn keep_state(store: &Store, working: &Path, remote: &dyn Remote, outcome: &Outcome, in_step: Option<String>) -> Result<(), SyncError> {
    let Some(synced) = in_step else { return Ok(()) };
    let before = store.read(|s| s.databases.iter().find(|d| d.file == working).and_then(|d| d.remote.clone()));
    let unchanged = *outcome == Outcome::UpToDate && before.as_ref().is_some_and(|r| r.revision.is_some() && r.synced.as_ref() == Some(&synced));
    if unchanged {
        return Ok(());
    }
    let revision = remote.revision().ok().flatten();
    crate::sync::update(store, working, |r| {
        r.synced = Some(synced);
        if revision.is_some() {
            r.revision = revision;
        }
    })
}

/// The working copy and the remote it is synced with, if it is.
fn synced(store: &Store) -> Option<(PathBuf, store::Remote)> {
    store.read(|s| {
        let current = s.current()?;
        Some((current.file.clone(), current.remote.clone()?))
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
    fn new(working: &'a Path, session: &'a Session) -> Self {
        Hooks { working, session, read: RefCell::default(), taken: RefCell::default(), problem: RefCell::default(), in_step: RefCell::default() }
    }

    /// Stops the pass with `problem`, which [sync] gives.
    fn fail(&self, problem: SyncError) -> String {
        let message = match &problem {
            SyncError::OtherKey => "The remote file has another key".into(),
            SyncError::Offline(m) | SyncError::SignIn(m) | SyncError::Failed(m) => m.clone(),
        };
        *self.problem.borrow_mut() = Some(problem);
        message
    }

    fn bytes(&self) -> Result<Vec<u8>, String> {
        fs::read(self.working).map_err(|e| self.fail(SyncError::Failed(format!("Cannot read the working copy: {e}"))))
    }

    fn unsaved(&self) -> bool {
        self.session.read(|v| v.has_unsaved()).unwrap_or(false)
    }

    /// Takes the remote file `raw` that `read` holds into the unlocked
    /// database and the working copy, merged with this device's changes or
    /// not; false when the working copy changed since, or the database was
    /// locked meanwhile.
    fn take(&self, read: Read, raw: &[u8], merge: bool) -> Result<bool, String> {
        let taken = self.session.with_mut(|v| v.take_remote(&read.since, read.theirs, read.key_change, raw, merge));
        let outcome = match taken {
            Ok(Some(outcome)) => outcome,
            Ok(None) => return Ok(false),
            Err(_) if !self.session.is_unlocked() => return Ok(false),
            Err(message) => return Err(self.fail(SyncError::Failed(message))),
        };
        if matches!(outcome, Outcome::Merged(_)) {
            // What the upload replaces, in case the merge got it wrong.
            fs::write(sibling(self.working, REMOTE_BAK), raw).map_err(|e| self.fail(SyncError::Failed(format!("Cannot keep the remote copy: {e}"))))?;
        }
        *self.taken.borrow_mut() = Some(outcome);
        Ok(true)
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
        *self.in_step.borrow_mut() = Some(mark.clone());
        Ok(Local { bytes, mark })
    }

    /// Changes kept in the database and not written yet count too.
    fn local_changed_since(&self, mark: &str) -> bool {
        let changed = self.bytes().map_or(true, |bytes| hash_hex(&bytes) != mark) || self.unsaved();
        if !changed {
            *self.in_step.borrow_mut() = Some(mark.to_string());
        }
        changed
    }

    /// Reads the remote file with the unlocked database's keys. Locked, it
    /// waits for the unlock. A file no key opens, or one refused unopened,
    /// stops the pass and is read again on the next one, with whatever key the
    /// person gives meanwhile.
    fn verify(&self, remote: &[u8]) -> Verdict {
        let Ok(Some(since)) = self.session.read(|v| v.snapshot()) else { return Verdict::Defer };
        match since.parse(remote) {
            Ok((theirs, key_change)) => {
                *self.read.borrow_mut() = Some(Read { hash: hash_hex(remote), since, theirs, key_change });
                Verdict::Accept
            }
            Err(OpenError::OtherKey(_)) => {
                self.fail(SyncError::OtherKey);
                Verdict::Defer
            }
            Err(refused) => {
                self.fail(SyncError::Failed(format!("The remote copy cannot be opened: {refused}")));
                Verdict::Defer
            }
        }
    }

    /// Merges into the unlocked database, which saves the working copy.
    fn merge(&self, _local: &[u8], remote: &[u8]) -> Merge {
        let Some(read) = self.read_of(remote) else { return Merge::Defer };
        match self.take(read, remote, true) {
            Ok(true) => match self.bytes() {
                Ok(merged) => Merge::Done(merged, serde_json::Value::Null),
                Err(_) => Merge::Defer,
            },
            Ok(false) | Err(_) => Merge::Defer,
        }
    }

    /// The merge saved the working copy already; a download is taken into the
    /// unlocked database, which saves it. A remote file the key rewrites as it
    /// comes down is marked changed here, so the next pass sends it up.
    fn replace_local(&self, bytes: &[u8], mark: &str) -> Result<Option<String>, String> {
        let now = hash_hex(&self.bytes()?);
        if now == hash_hex(bytes) {
            *self.in_step.borrow_mut() = Some(now.clone());
            return Ok(Some(now));
        }
        if now != mark || self.unsaved() {
            return Ok(None);
        }
        let Some(read) = self.read_of(bytes) else { return Err(self.fail(SyncError::Failed("The remote copy was not checked".into()))) };
        if !self.take(read, bytes, false)? {
            return Ok(None);
        }
        let saved = hash_hex(&self.bytes()?);
        if matches!(*self.taken.borrow(), Some(Outcome::Merged(_))) {
            return Ok(Some(format!("rewritten {saved}")));
        }
        *self.in_step.borrow_mut() = Some(saved.clone());
        Ok(Some(saved))
    }
}
