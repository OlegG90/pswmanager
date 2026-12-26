//! A database's first meeting with a service: the file of its sync name there
//! is looked for, and the database joined with it. Whether it is the same
//! database ([crate::identity]) decides what happens; another one, or one on a
//! key not known, is the person's question, and until it is answered nothing
//! is written to that service.
//!
//! What changes the database is done here, on this device; the sync after it
//! ([crate::sync_all]) sends it to the services. The callers run these where
//! no sync runs meanwhile ([crate::syncs]).

use crate::dbfile::{self, hash_hex, same_file, OpenError, Snapshot};
use crate::edit::newest_change;
use crate::encryption::check_header;
use crate::identity::Identity;
use crate::remote::{CloudFile, Location, RemoteError, Service};
use crate::session::Session;
use crate::store::{self, Known, Store};
use crate::sync::{self, cannot_open, SyncError};
use crate::vault::Vault;
use chrono::NaiveDateTime;
use keepass::{Database, DatabaseKey};
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};

/// How often something is tried again when the database or the service
/// changes meanwhile.
const ATTEMPTS: usize = 3;

/// What meeting a file in a service led to.
#[derive(Debug)]
pub enum Meeting {
    /// The database is joined; the next sync sends it, or merges the two.
    Joined(Joined),
    /// The file opens with no key known here: its key is asked for once
    /// ([with_key]), or it is replaced ([Answer::KeepOurs]).
    OtherKey(Box<Met>),
    /// Another database, or a file chosen by hand on another key: the person
    /// says what to do with the two ([answer]).
    OtherDatabase(Box<Met>),
    /// The service has several files that go by the name: they are listed
    /// until one is renamed or deleted there.
    Several(Vec<CloudFile>),
}

/// What joining left behind.
#[derive(Debug, Default)]
pub struct Joined {
    /// Where the file that gave way, or was merged with another database, is kept.
    pub kept: Option<PathBuf>,
    /// The file chosen by hand ([choose]), no longer needed there: the person
    /// is asked whether to delete it ([delete]).
    pub leftover: Option<Leftover>,
}

/// A file of another name left in the service, as it was read.
#[derive(Debug)]
pub struct Leftover {
    pub location: Location,
    revision: String,
    /// The database that was joined with it.
    database: PathBuf,
}

/// What the person says of two databases.
#[derive(Debug, Clone, Copy, PartialEq, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Answer {
    /// All entries of the two go into one database, on this device's key.
    Merge,
    /// This device's database replaces the file in the service.
    KeepOurs,
    /// The file in the service replaces this device's database, everywhere.
    UseTheirs,
}

/// One of the two files a question is about.
#[derive(Debug, Clone, PartialEq)]
pub struct Side {
    pub name: String,
    pub size: usize,
    /// How many entries it has; `None` for a file that is not opened.
    pub entries: Option<usize>,
    /// When anything in it was last changed. For a file that is not opened, its
    /// date in the service, when the service gives one.
    pub changed: Option<NaiveDateTime>,
}

/// A file met in a service that waits for the person's answer. It may hold the
/// key given for it, so it goes when the database locks.
pub struct Met {
    /// The file of the database that met it.
    database: PathBuf,
    pub location: Location,
    pub ours: Side,
    pub theirs: Side,
    /// Chosen by hand, under another name than the database's.
    pub(crate) chosen: bool,
    /// The file as it was read, still encrypted, and its revision then.
    raw: Vec<u8>,
    revision: String,
    /// The key that opens it, once one is known, and whether the person gave it
    /// for this file. Only one given may move the database onto it: another
    /// may be one it was moved off, which somebody else knows.
    key: Option<DatabaseKey>,
    given: bool,
}

/// Without the file and its key.
impl std::fmt::Debug for Met {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Met").field("location", &self.location).field("ours", &self.ours).field("theirs", &self.theirs).finish_non_exhaustive()
    }
}

impl Met {
    /// Which one to replace, going by the newest change: true for this
    /// device's. `None` when that cannot be told.
    pub fn ours_is_older(&self) -> Option<bool> {
        let (ours, theirs) = self.ours.changed.zip(self.theirs.changed)?;
        (ours != theirs).then_some(ours < theirs)
    }

    /// The file's revision when it was read.
    pub(crate) fn revision(&self) -> &str {
        &self.revision
    }

    /// Whether the file can be merged or taken: one that did not open can only
    /// be replaced.
    pub fn is_open(&self) -> bool {
        self.key.is_some()
    }
}

fn failed(message: impl ToString) -> SyncError {
    SyncError::Failed(message.to_string())
}

/// The unlocked current database, when it may join `service`: nothing stands
/// in the way of a file it has there already.
fn joining(store: &Store, session: &Session, service: Option<&Service>) -> Result<Known, SyncError> {
    if !session.is_unlocked() {
        return Err(failed("Unlock the database first"));
    }
    let known = store.read(|s| s.current().cloned()).ok_or_else(|| failed("Choose a database first"))?;
    if known.sync_off {
        return Err(failed("Syncing is turned off for this database"));
    }
    if service.is_some_and(|s| known.file_in(s).is_some()) {
        return Ok(known);
    }
    if service.is_some_and(|s| known.lives_in(s)) {
        return Err(failed("The database's own file is in that folder"));
    }
    if let Some(other) = store.read(|s| s.name_taken_by(&known.file).map(Known::title)) {
        return Err(failed(format!("{other} syncs as {} already: rename one of the two files", known.sync_name())));
    }
    Ok(known)
}

/// [joining] for the database that met a file: another may be open by now.
fn joining_with(store: &Store, session: &Session, service: Option<&Service>, database: &Path) -> Result<Known, SyncError> {
    let known = joining(store, session, service)?;
    if known.file != database {
        return Err(failed("Another database is open now"));
    }
    Ok(known)
}

/// The files in `service` that go by `name`: exactly, or else in another
/// letter case, as some services find them.
fn named(files: Vec<CloudFile>, name: &str) -> Vec<CloudFile> {
    let (exact, others): (Vec<_>, Vec<_>) = files.into_iter().partition(|f| f.name == name);
    if exact.is_empty() { others.into_iter().filter(|f| f.name.to_lowercase() == name.to_lowercase()).collect() } else { exact }
}

/// The one of `files` that goes by `name`, if any; several, which are for the
/// person ([Meeting::Several]), are the error.
fn only_one(files: Vec<CloudFile>, name: &str) -> Result<Option<CloudFile>, Vec<CloudFile>> {
    let mut there = named(files, name);
    if there.len() > 1 { Err(there) } else { Ok(there.pop()) }
}

/// Joins the unlocked database with `service`: with the file of its sync name
/// there, or by uploading it as a new one. For a service it is joined with
/// already, whose file another device replaced, it asks the same.
pub fn join(store: &Store, session: &Session, service: &Service) -> Result<Meeting, SyncError> {
    let known = joining(store, session, Some(service))?;
    sync::service_on(store, service)?;
    if let Some(location) = known.file_in(service).cloned() {
        return meet(store, session, &known, location, false);
    }
    let name = known.sync_name();
    for _ in 0..ATTEMPTS {
        match only_one(service.list()?, &name) {
            Err(several) => return Ok(Meeting::Several(several)),
            Ok(Some(file)) => return meet(store, session, &known, service.location(file), false),
            Ok(None) => {}
        }
        let bytes = read(&known.file)?;
        match service.create(&name, &bytes) {
            Ok((location, revision)) => {
                connect_equal(store, &known, location, revision, &bytes)?;
                return Ok(Meeting::Joined(Joined::default()));
            }
            // Another device made one meanwhile.
            Err(RemoteError::Changed) => {}
            Err(e) => return Err(e.into()),
        }
    }
    Err(failed(format!("{name} keeps changing in {}; try again in a moment", service.name())))
}

/// The files in `service` the unlocked database may be joined with by hand:
/// not the one it has there, nor another listed database's.
pub fn choices(store: &Store, session: &Session, service: &Service) -> Result<Vec<CloudFile>, SyncError> {
    let known = joining(store, session, Some(service))?;
    sync::service_on(store, service)?;
    let name = known.sync_name();
    let files = service.list()?;
    let own = named(files.clone(), &name);
    let free = |file: &CloudFile| !own.contains(file) && store.read(|s| !taken(s, &service.location(file.clone())));
    Ok(files.into_iter().filter(free).collect())
}

/// Whether the file at `location` is a listed database's: its own file, or
/// the one it syncs with.
fn taken(state: &store::State, location: &Location) -> bool {
    let is_it = |other: &Location| match (other, location) {
        (Location::Folder { path: other }, Location::Folder { path }) => same_file(other, path),
        _ => other == location,
    };
    matches!(location, Location::Folder { path } if state.lists(path, None)) || state.databases.iter().flat_map(Known::remotes).any(|r| is_it(&r.location))
}

/// Joins the unlocked database with `file`, one of another name the person
/// chose in `service`. A file of the sync name there is joined first, and what
/// that asks is what this gives; the result is written under the sync name.
pub fn choose(store: &Store, session: &Session, service: &Service, file: CloudFile) -> Result<Meeting, SyncError> {
    let known = joining(store, session, Some(service))?;
    sync::service_on(store, service)?;
    let files = service.list()?;
    if let Err(several) = only_one(files.clone(), &file.name) {
        return Ok(Meeting::Several(several));
    }
    let own = named(files, &known.sync_name());
    if own.contains(&file) {
        return join(store, session, service);
    }
    let location = service.location(file);
    if store.read(|s| taken(s, &location)) {
        return Err(failed("That file is another listed database's"));
    }
    if !own.is_empty() {
        let first = join(store, session, service)?;
        if !matches!(first, Meeting::Joined(_)) {
            return Ok(first);
        }
        // Merged now, not at the next sync: the answer about the chosen file
        // may replace this database, and what that file had with it.
        let joined = store.read(|s| s.current().and_then(|d| d.file_in(service).cloned())).ok_or_else(|| failed("The database is not synced"))?;
        sync::sync_one(&joined, store, session, &known.file)?;
    }
    let known = joining_with(store, session, Some(service), &known.file)?;
    meet(store, session, &known, location, true)
}

/// Reads the file at `location` and says what it is to the database.
fn meet(store: &Store, session: &Session, known: &Known, location: Location, chosen: bool) -> Result<Meeting, SyncError> {
    if matches!(&location, Location::Folder { path } if store.read(|s| s.lists(path, None))) {
        return Err(failed("The file there is a database in the list, not a copy to sync with"));
    }
    let (raw, revision) = location.open().download()?;
    let (entries, changed) = session.read(Vault::size_and_age).map_err(failed)?;
    let ours = Side { name: crate::remote::file_name(&known.file), size: read(&known.file)?.len(), entries: Some(entries), changed };
    let theirs = Side { name: location.file_name(), size: raw.len(), entries: None, changed: None };
    weigh(store, session, known, Met { database: known.file.clone(), location, ours, theirs, chosen, raw, revision, key: None, given: false }, None)
}

/// The key the person gave for a file on another key: it is tried on it, and
/// a file it opens is joined or asked about as any other. One it does not open
/// is asked for again.
pub fn with_key(store: &Store, session: &Session, met: Met, key: DatabaseKey) -> Result<Meeting, SyncError> {
    let known = joining_with(store, session, met.location.service().as_ref(), &met.database)?;
    weigh(store, session, &known, met, Some(key))
}

/// Opens the file met, with the keys known or the one `given`, and joins it
/// when nothing is to be asked.
fn weigh(store: &Store, session: &Session, known: &Known, mut met: Met, given: Option<DatabaseKey>) -> Result<Meeting, SyncError> {
    met.given = given.is_some();
    let opened = match given {
        Some(key) => open_given(&met.raw, key)?,
        None => match snapshot(session)?.open(&met.raw) {
            Ok(opened) => Some(opened),
            Err(OpenError::OtherKey(_)) => None,
            Err(e) => return Err(cannot_open(e)),
        },
    };
    let Some((theirs, key)) = opened else {
        // Another wrong key does not ask for the date again.
        met.theirs.changed = met.theirs.changed.or_else(|| dated(&met.location));
        return Ok(Meeting::OtherKey(Box::new(met)));
    };
    (met.theirs.entries, met.theirs.changed) = (Some(theirs.iter_all_entries().count()), newest_change(&theirs));
    let same_key = session.read(|v| v.uses_key(&key)).map_err(failed)?.map_err(failed)?;
    met.key = Some(key);
    if !is_same(session, &theirs)? || met.chosen && !same_key {
        return Ok(Meeting::OtherDatabase(Box::new(met)));
    }
    remember_given(session, &met)?;
    if met.chosen {
        merge_same(session, &met)?;
    } else {
        link(store, known, &met.location)?;
    }
    Ok(Meeting::Joined(finish(store, session, met, None)))
}

/// When the file at `location` was last written, as its service says: all there
/// is to go by for one that does not open. Only shown to the person, so not
/// knowing it is no failure.
fn dated(location: &Location) -> Option<NaiveDateTime> {
    let file = location.open().file_store().ok()?;
    let since = file.store.modified(&file.path).ok()??.duration_since(std::time::UNIX_EPOCH).ok()?;
    chrono::DateTime::from_timestamp(since.as_secs().try_into().ok()?, 0).map(|at| at.naive_utc())
}

/// Keeps the key the person gave for the file met, a copy of this very
/// database, for its merge, which keeps the newer key.
fn remember_given(session: &Session, met: &Met) -> Result<(), SyncError> {
    match &met.key {
        Some(key) if met.given => session.with_mut(|v| v.remember_key(key.clone())).map_err(failed),
        _ => Ok(()),
    }
}

/// The file `raw` opened with the key the person gave; `None` when it does not open it.
fn open_given(raw: &[u8], key: DatabaseKey) -> Result<Option<(Database, DatabaseKey)>, SyncError> {
    check_header(raw).map_err(|e| cannot_open(OpenError::from(e)))?;
    match dbfile::parse(raw, key.clone()) {
        Ok(db) => Ok(Some((db, key))),
        Err(keepass::error::DatabaseOpenError::Key(_)) => Ok(None),
        Err(e) => Err(cannot_open(e)),
    }
}

/// Does what the person said with the file met. A copy of the file that gives
/// way, or that is merged into another database, is kept beside the
/// database's. Nothing is done when the file in the service changed since the
/// question was asked, which is then asked anew ([join]).
pub fn answer(store: &Store, session: &Session, met: Met, answer: Answer) -> Result<Joined, SyncError> {
    let known = joining_with(store, session, met.location.service().as_ref(), &met.database)?;
    if let Some(service) = met.location.service() {
        sync::service_on(store, &service)?;
    }
    if met.location.open().revision()?.as_ref() != Some(&met.revision) {
        return Err(failed(format!("{} changed meanwhile: look at it again", met.location.file_name())));
    }
    let kept = match (answer, &met.key) {
        (Answer::UseTheirs, Some(key)) => {
            let kept = session.with_mut(|v| use_theirs(v, &known.file, &met.raw, key.clone())).map_err(failed)?;
            if !met.chosen {
                connect_equal(store, &known, met.location.clone(), met.revision.clone(), &met.raw)?;
            }
            kept
        }
        (Answer::Merge, Some(key)) => {
            let (theirs, _) = open_given(&met.raw, key.clone())?.ok_or_else(|| failed("The file does not open any more"))?;
            let kept = keep(&known.file, &met.raw).map_err(failed)?;
            if is_same(session, &theirs)? {
                remember_given(session, &met)?;
                merge_same(session, &met)?;
            } else {
                session.with_mut(|v| v.merge_database(&theirs, key)).map_err(failed)?;
            }
            if !met.chosen {
                // The two are one database now: the sync merges what else is there.
                link(store, &known, &met.location)?;
            }
            kept
        }
        (Answer::KeepOurs, _) => {
            let kept = keep(&known.file, &met.raw).map_err(failed)?;
            if !met.chosen {
                let bytes = read(&known.file)?;
                let revision = met.location.open().upload(&bytes, Some(&met.revision))?;
                connect_equal(store, &known, met.location.clone(), revision, &bytes)?;
            }
            kept
        }
        (_, None) => return Err(failed("A file that does not open can only be replaced")),
    };
    sync::remember_identity(store, &known.file, &identity(session)?);
    Ok(finish(store, session, met, Some(kept)))
}

/// What there is to say once the file met is dealt with. A chosen one leaves
/// the database to go to the service under its own name, when it is not there
/// yet; what that asks, or why it fails, the next [join] says again.
fn finish(store: &Store, session: &Session, met: Met, kept: Option<PathBuf>) -> Joined {
    // Another service may have refused a file that is this database by now.
    sync::check_again(store);
    if !met.chosen {
        return Joined { kept, leftover: None };
    }
    if let Some(service) = met.location.service() {
        let there = store.read(|s| s.current().is_some_and(|d| d.file_in(&service).is_some()));
        if !there {
            let _ = join(store, session, &service);
        }
    }
    Joined { kept, leftover: Some(Leftover { location: met.location, revision: met.revision, database: met.database }) }
}

/// Deletes the file chosen by hand from the service, as the person said to;
/// not before the database is there with all it took from it, nor one that
/// changed since it was read, nor one of two that share its name.
pub fn delete(store: &Store, leftover: &Leftover) -> Result<(), SyncError> {
    let name = leftover.location.file_name();
    let changed = || failed(format!("{name} changed meanwhile: it was not deleted"));
    if let Some(service) = leftover.location.service() {
        let known = store.read(|s| s.databases.iter().find(|d| d.file == leftover.database).cloned());
        let sent = known.is_some_and(|d| d.file_in(&service).is_some_and(|there| !sync::behind(&d).contains(there)));
        if !sent {
            return Err(failed(format!("{name} is kept until the database is synced there")));
        }
    }
    let file = leftover.location.open().file_store()?;
    // The conditional delete leaves both of two such files alone, but would say
    // that the file changed.
    file.only_one()?;
    let when = synckit::Precondition::IfMatch(crate::remote::revision_of(&leftover.revision));
    file.store.delete(&file.path, when).map_err(|e| match (file.error)(e) {
        RemoteError::Changed => changed(),
        e => e.into(),
    })
}

/// This device's database replaced by the file `raw`, which `key` opens; where
/// the one it had is kept.
fn use_theirs(vault: &mut Vault, file: &Path, raw: &[u8], key: DatabaseKey) -> Result<PathBuf, String> {
    vault.save_pending().map_err(|e| e.to_string())?;
    let ours = fs::read(file).map_err(|e| format!("Cannot read {}: {e}", file.display()))?;
    let kept = keep(file, &ours)?;
    vault.replace_with(raw, key)?;
    Ok(kept)
}

/// Merges the file met, a copy of this very database whose key is known, into it.
fn merge_same(session: &Session, met: &Met) -> Result<(), SyncError> {
    for _ in 0..ATTEMPTS {
        session.with_mut(|v| v.reload().map(|_| ()).map_err(|e| e.to_string())).map_err(failed)?;
        let since = snapshot(session)?;
        let (theirs, key_change) = since.parse(&met.raw).map_err(cannot_open)?;
        if session.with_mut(|v| v.take_remote(&since, theirs, key_change, &met.raw, true)).map_err(failed)?.is_some() {
            return Ok(());
        }
    }
    Err(failed("The database keeps changing; try again in a moment"))
}

/// Links the database with the same database at `location`; the next sync
/// merges the two. One linked already only has its file read again.
fn link(store: &Store, known: &Known, location: &Location) -> Result<(), SyncError> {
    if known.remotes().iter().any(|r| r.location == *location) {
        sync::check_again(store);
        return Ok(());
    }
    connect(store, known, store::Remote { location: location.clone(), revision: None, synced: None })
}

/// Keeps the file at `location`, at `revision`, as the database's in its
/// service: both are `bytes` now.
fn connect_equal(store: &Store, known: &Known, location: Location, revision: String, bytes: &[u8]) -> Result<(), SyncError> {
    connect(store, known, store::Remote { location, revision: Some(revision), synced: Some(hash_hex(bytes)) })
}

/// Keeps `remote` as the database's file in its service.
fn connect(store: &Store, known: &Known, remote: store::Remote) -> Result<(), SyncError> {
    crate::file_sync::forget(store, &known.file, &remote.location);
    store
        .update(|s| s.databases.iter_mut().filter(|d| d.file == known.file).for_each(|d| d.join(remote.clone())))
        .map_err(|e| failed(format!("Cannot save the sync state: {e}")))
}

/// Writes `bytes` beside the database `file` as `<name>.replaced-<date>-<time>.kdbx`,
/// never over a file: such copies are the person's to remove.
fn keep(file: &Path, bytes: &[u8]) -> Result<PathBuf, String> {
    let stem = file.file_stem().unwrap_or_default().to_string_lossy();
    let name = format!("{stem}.replaced-{}", chrono::Local::now().format("%Y%m%d-%H%M"));
    for n in 1.. {
        let path = file.with_file_name(if n == 1 { format!("{name}.kdbx") } else { format!("{name}-{n}.kdbx") });
        let written = fs::File::create_new(&path).and_then(|mut copy| copy.write_all(bytes).and_then(|()| copy.sync_all()));
        match written {
            Ok(()) => return Ok(path),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
            Err(e) => return Err(format!("Cannot keep a copy as {}: {e}", path.display())),
        }
    }
    unreachable!("some name is free")
}

/// The copies [keep] made beside the database `file`.
pub fn kept_beside(file: &Path) -> Vec<PathBuf> {
    let start = format!("{}.replaced-", file.file_stem().unwrap_or_default().to_string_lossy());
    let beside = file.parent().and_then(|dir| fs::read_dir(dir).ok()).into_iter().flatten().flatten();
    beside.filter(|f| f.file_name().to_string_lossy().starts_with(&start)).map(|f| f.path()).collect()
}

fn read(file: &Path) -> Result<Vec<u8>, SyncError> {
    fs::read(file).map_err(|e| failed(format!("Cannot read {}: {e}", file.display())))
}

fn snapshot(session: &Session) -> Result<Snapshot, SyncError> {
    session.read(Vault::snapshot).map_err(failed)?.ok_or_else(|| failed("This database cannot be saved"))
}

fn identity(session: &Session) -> Result<Identity, SyncError> {
    session.read(Vault::identity).map_err(failed)
}

fn is_same(session: &Session, theirs: &Database) -> Result<bool, SyncError> {
    Ok(identity(session)?.is_same(&Identity::of(theirs)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dbfile::sibling;
    use crate::sync::tests::{key, rewrite, setup, Setup};
    use crate::sync::Outcome;
    use crate::sync_all::{sync_all, Pass};
    use keepass::db::fields;

    /// A database unlocked and in step with a folder, and a second folder, a
    /// service it has not met yet.
    struct Two {
        device: Setup,
        there: PathBuf,
    }

    fn two() -> Two {
        let device = setup();
        let there = device.store.dir().join("nas");
        fs::create_dir_all(&there).unwrap();
        Two { device, there }
    }

    fn new_key() -> DatabaseKey {
        DatabaseKey::new().with_password("theirs")
    }

    fn title(db: &mut Database, title: &str) {
        db.root_mut().add_entry().set_unprotected(fields::TITLE, title);
    }

    impl Two {
        fn service(&self) -> Service {
            Service::Folder { path: self.there.clone() }
        }

        fn file(&self) -> PathBuf {
            self.there.join("base.kdbx")
        }

        fn working(&self) -> PathBuf {
            self.device.store.read(|s| s.current.clone()).unwrap()
        }

        /// Puts another database there as `name`, on the password `password`.
        fn put_other(&self, name: &str, password: &str) -> Vec<u8> {
            let path = self.there.join(name);
            Vault::create(&path, "Other", Some(password), None).unwrap();
            let pw = || DatabaseKey::new().with_password(password);
            rewrite(&path, pw(), pw(), |db| {
                title(db, "Theirs");
                db.root_mut().add_group().name = "Empty there".into();
            });
            fs::read(path).unwrap()
        }

        /// Puts a copy of this database there as `name`, changed and written with `save`.
        fn put_same(&self, name: &str, save: DatabaseKey, change: impl FnOnce(&mut Database)) {
            let path = self.there.join(name);
            fs::copy(self.working(), &path).unwrap();
            rewrite(&path, key(), save, change);
        }

        fn join(&self) -> Result<Meeting, SyncError> {
            join(&self.device.store, &self.device.session, &self.service())
        }

        fn choose(&self, name: &str) -> Result<Meeting, SyncError> {
            choose(&self.device.store, &self.device.session, &self.service(), CloudFile { id: name.into(), name: name.into() })
        }

        fn with_key(&self, met: Box<Met>, key: DatabaseKey) -> Meeting {
            with_key(&self.device.store, &self.device.session, *met, key).unwrap()
        }

        fn answer(&self, met: Box<Met>, say: Answer) -> Result<Joined, SyncError> {
            answer(&self.device.store, &self.device.session, *met, say)
        }

        fn sync(&self) -> Pass {
            sync_all(&self.device.store, &self.device.session)
        }

        fn services(&self) -> usize {
            self.device.store.read(|s| s.current().unwrap().remotes().len())
        }

        fn titles(&self) -> Vec<String> {
            self.device.session.read(|v| v.listing().entries.into_iter().map(|e| e.title).collect()).unwrap()
        }

        fn has(&self, title: &str) -> bool {
            self.titles().iter().any(|t| t == title)
        }

        /// Syncs until both services have the working copy, and checks that they stay so.
        fn assert_settled(&self) {
            let pass = self.sync();
            assert_eq!(pass.in_step(), 2, "{pass:?}");
            let ours = fs::read(self.working()).unwrap();
            assert!(ours == fs::read(self.file()).unwrap() && ours == fs::read(&self.device.remote.path).unwrap(), "one file everywhere");
            let pass = self.sync();
            assert!(pass.services().iter().all(|s| s.result == Ok(Outcome::UpToDate)), "{pass:?}");
        }
    }

    fn joined(meeting: Meeting) -> Joined {
        match meeting {
            Meeting::Joined(joined) => joined,
            other => panic!("{other:?}"),
        }
    }

    fn other_database(meeting: Meeting) -> Box<Met> {
        match meeting {
            Meeting::OtherDatabase(met) => met,
            other => panic!("{other:?}"),
        }
    }

    fn other_key(meeting: Meeting) -> Box<Met> {
        match meeting {
            Meeting::OtherKey(met) => met,
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn with_no_file_there_the_database_goes_up() {
        let s = two();
        s.device.edit_here("Mail", "changed here");
        joined(s.join().unwrap());
        assert_eq!(fs::read(s.file()).unwrap(), fs::read(s.working()).unwrap());
        assert_eq!(s.services(), 2);
        s.assert_settled();
    }

    #[test]
    fn the_same_database_is_merged_without_asking() {
        let s = two();
        s.put_same("Base.KDBX", key(), |db| title(db, "Added there"));
        s.device.edit_here("Mail", "changed here");
        assert!(joined(s.join().unwrap()).kept.is_none());
        s.assert_settled();
        assert!(s.has("Added there"));
        assert_eq!(s.device.password_here("Mail"), "changed here");
        assert!(sibling(&s.working(), ".folder-2.remote.bak").exists());
    }

    #[test]
    fn the_same_database_on_another_key_is_merged_once_the_key_is_given() {
        let s = two();
        s.put_same("base.kdbx", new_key(), |db| {
            title(db, "Added there");
            db.meta.master_key_changed = Some(keepass::db::Times::now() + chrono::Duration::days(1));
        });
        let before = fs::read(s.file()).unwrap();
        s.device.edit_here("Mail", "changed here");
        let met = other_key(s.join().unwrap());
        assert!(!met.is_open() && met.theirs.entries.is_none() && met.ours.entries.is_some());
        // Not open, it goes by its date in the folder.
        let written = |at: std::time::SystemTime| fs::File::options().write(true).open(s.file()).unwrap().set_modified(at).unwrap();
        let day = std::time::Duration::from_secs(86_400);
        assert!(met.theirs.changed.is_some());
        written(std::time::SystemTime::now() - day);
        assert_eq!(other_key(s.join().unwrap()).ours_is_older(), Some(false));
        written(std::time::SystemTime::now() + day);
        assert_eq!(other_key(s.join().unwrap()).ours_is_older(), Some(true));
        // Unanswered, nothing goes there; the other service goes on.
        assert_eq!(s.sync().in_step(), 1);
        assert_eq!(fs::read(s.file()).unwrap(), before);
        let met = other_key(s.with_key(met, DatabaseKey::new().with_password("a guess")));
        joined(s.with_key(met, new_key()));
        s.assert_settled();
        assert!(s.has("Added there") && s.device.uses_key("theirs"), "the newer key stays");
        assert_eq!(s.device.password_here("Mail"), "changed here");
    }

    #[test]
    fn a_kdbx_3_file_on_another_key_asks_for_it_until_it_is_right() {
        let s = two();
        let root = s.device.session.read(|v| v.identity().to_ids()[0].parse().unwrap()).unwrap();
        let theirs = dbfile::tests::kdbx31(root, "theirs");
        fs::write(s.file(), &theirs).unwrap();
        let mut met = other_key(s.join().unwrap());
        for n in 0..8 {
            met = other_key(s.with_key(met, DatabaseKey::new().with_password(&format!("a guess {n}"))));
        }
        assert_eq!(fs::read(s.file()).unwrap(), theirs, "nothing goes there before");
        joined(s.with_key(met, new_key()));
        s.assert_settled();
        assert!(s.has("In the 3.1 file") && s.has("Mail"));
    }

    #[test]
    fn a_file_whose_key_is_not_known_can_only_be_replaced() {
        let s = two();
        let theirs = s.put_other("base.kdbx", "theirs");
        let ours = fs::read(s.working()).unwrap();
        for say in [Answer::Merge, Answer::UseTheirs] {
            assert!(s.answer(other_key(s.join().unwrap()), say).is_err());
        }
        assert!(fs::read(s.file()).unwrap() == theirs && fs::read(s.working()).unwrap() == ours && s.services() == 1);
        let kept = s.answer(other_key(s.join().unwrap()), Answer::KeepOurs).unwrap().kept.unwrap();
        assert_eq!(fs::read(&kept).unwrap(), theirs);
        assert_eq!(fs::read(s.file()).unwrap(), ours);
        s.assert_settled();
        assert!(!s.has("Theirs"));
    }

    #[test]
    fn another_database_is_asked_about_and_nothing_is_written_until_then() {
        let s = two();
        let theirs = s.put_other("base.kdbx", "test");
        std::thread::sleep(std::time::Duration::from_millis(1100)); // times are kept to the second
        s.device.edit_here("Mail", "changed here");
        let met = other_database(s.join().unwrap());
        assert_eq!((met.theirs.name.as_str(), met.theirs.size, met.theirs.entries.is_some()), ("base.kdbx", theirs.len(), true));
        assert!(met.is_open() && met.ours_is_older() == Some(false));
        assert_eq!(s.sync().in_step(), 1);
        assert_eq!(fs::read(s.file()).unwrap(), theirs);
        assert_eq!(s.services(), 1);
    }

    #[test]
    fn two_databases_merged_are_one_for_every_service_and_device() {
        let s = two();
        s.device.session.with_mut(|v| v.browser_create_group("Empty here").map(|_| ())).unwrap();
        s.sync();
        let before = fs::read(s.working()).unwrap();
        let theirs = s.put_other("base.kdbx", "theirs");
        let met = other_database(s.with_key(other_key(s.join().unwrap()), new_key()));
        let kept = s.answer(met, Answer::Merge).unwrap().kept.unwrap();
        assert_eq!(fs::read(&kept).unwrap(), theirs);
        s.assert_settled();
        assert!(s.has("Theirs") && s.has("Mail") && s.device.uses_key("test"));
        let db = Database::parse(&fs::read(s.file()).unwrap(), key()).unwrap();
        let groups: Vec<_> = db.iter_all_groups().map(|g| g.name.clone()).collect();
        assert!(["Empty here", "Empty there"].iter().all(|name| groups.iter().any(|g| g == name)), "{groups:?}");
        // Either of the two, found elsewhere, is this database.
        let merged = Identity::of(&db);
        for (raw, key) in [(&before, key()), (&theirs, new_key())] {
            assert!(merged.is_same(&Identity::of(&Database::parse(raw, key).unwrap())));
        }
        // For a device that has the other one, its key changed: the merged one's stays.
        assert!(db.meta.master_key_changed > Database::parse(&theirs, new_key()).unwrap().meta.master_key_changed);
        // The copy is the person's: a save, or another merge, leaves it.
        s.device.edit_here("Mail", "changed again");
        s.assert_settled();
        assert_eq!(fs::read(&kept).unwrap(), theirs);
    }

    #[test]
    fn a_device_with_the_other_database_goes_on_with_the_merged_one() {
        let s = two();
        s.put_other("base.kdbx", "theirs");
        // The other device syncs that file, and changes it later.
        let dir = tempfile::tempdir().unwrap();
        let store = Store::load(dir.path().join("pswm.json"));
        sync::start(&store, Location::Folder { path: s.file() }, dir.path().join("base.kdbx")).unwrap();
        let session = Session::default();
        session.set(Some(Vault::open_current(&store, &dir.path().join("base.kdbx"), new_key()).unwrap()));
        s.answer(other_database(s.with_key(other_key(s.join().unwrap()), new_key())), Answer::Merge).unwrap();
        s.sync();
        assert!(sync_all(&store, &session).other_key());
        session.with_mut(|v| v.remember_key(key())).unwrap();
        sync::check_again(&store);
        let pass = sync_all(&store, &session);
        assert_eq!(pass.in_step(), 1, "{pass:?}");
        assert!(session.read(|v| v.uses_key(&key())).unwrap().unwrap(), "the merged database's key");
        assert!(session.read(|v| v.listing().entries.iter().any(|e| e.title == "Mail")).unwrap());
        s.assert_settled();
    }

    #[test]
    fn the_other_database_replaces_this_one_in_every_service() {
        let s = two();
        s.device.edit_here("Mail", "not sent yet");
        let ours = fs::read(s.working()).unwrap();
        let theirs = s.put_other("base.kdbx", "theirs");
        let met = other_database(s.with_key(other_key(s.join().unwrap()), new_key()));
        let kept = s.answer(met, Answer::UseTheirs).unwrap().kept.unwrap();
        assert_eq!(fs::read(&kept).unwrap(), ours);
        assert_eq!(fs::read(s.working()).unwrap(), theirs);
        s.assert_settled();
        assert_eq!(fs::read(&s.device.remote.path).unwrap(), theirs);
        assert!(s.device.uses_key("theirs") && s.has("Theirs") && !s.has("Mail"));
        // The one given up is another database from now on.
        fs::write(&s.device.remote.path, &ours).unwrap();
        s.device.session.with_mut(|v| v.remember_key(key())).unwrap();
        assert_eq!(s.sync().services()[0].result, Err(SyncError::OtherDatabase));
    }

    #[test]
    fn a_question_answered_too_late_replaces_nothing() {
        let s = two();
        s.put_other("base.kdbx", "test");
        let met = other_database(s.join().unwrap());
        rewrite(&s.file(), key(), key(), |db| title(db, "Written meanwhile"));
        let theirs = fs::read(s.file()).unwrap();
        assert!(s.answer(met, Answer::KeepOurs).is_err());
        for say in [Answer::Merge, Answer::UseTheirs] {
            let met = other_database(s.join().unwrap());
            rewrite(&s.file(), key(), key(), |db| title(db, "And again"));
            assert!(s.answer(met, say).is_err());
        }
        assert_ne!(fs::read(s.file()).unwrap(), theirs);
        assert!(s.has("Mail") && !s.has("Theirs"));
        assert_eq!(s.services(), 1);
    }

    #[test]
    fn a_file_replaced_with_another_database_is_asked_about_at_the_next_sync() {
        let s = two();
        joined(s.join().unwrap());
        s.assert_settled();
        fs::remove_file(s.file()).unwrap();
        let theirs = s.put_other("base.kdbx", "test");
        s.device.edit_here("Mail", "changed here");
        let pass = s.sync();
        assert_eq!(pass.services()[1].result, Err(SyncError::OtherDatabase));
        assert_eq!(pass.in_step(), 1, "the others go on");
        assert_eq!(pass.refused(), None);
        assert!(crate::services::summary(&s.device.store, &pass).0.ends_with(": another database is there"));
        // Asked again, and locked: still nothing taken or written.
        assert_eq!(s.sync().services()[1].result, Err(SyncError::OtherDatabase));
        let working = s.working();
        s.device.session.set(None);
        assert_eq!(s.sync().services()[1].result, Ok(Outcome::WaitingForUnlock));
        assert_eq!(fs::read(s.file()).unwrap(), theirs);
        s.device.session.set(Some(Vault::open(&working, Some("test"), None).unwrap()));
        assert!(!s.has("Theirs"));
        let met = other_database(s.join().unwrap());
        s.answer(met, Answer::Merge).unwrap();
        s.assert_settled();
        assert!(s.has("Theirs"));
    }

    #[test]
    fn unlocking_never_takes_another_database_for_this_one() {
        let s = two();
        let working = s.working();
        s.device.session.set(Some(Vault::open_current(&s.device.store, &working, key()).unwrap()));
        joined(s.join().unwrap());
        s.device.session.set(None);
        fs::remove_file(s.file()).unwrap();
        s.put_other("base.kdbx", "theirs");
        let ours = fs::read(&working).unwrap();
        assert_eq!(Vault::open_current(&s.device.store, &working, new_key()).err(), Some(OpenError::WrongKey));
        assert_eq!(fs::read(&working).unwrap(), ours);
    }

    #[test]
    fn a_file_of_another_name_is_merged_and_can_be_deleted() {
        let s = two();
        s.put_same("Old.kdbx", key(), |db| title(db, "In the old file"));
        let left = joined(s.choose("Old.kdbx").unwrap()).leftover.unwrap();
        s.assert_settled();
        assert!(s.has("In the old file"));
        assert_eq!(s.services(), 2, "under the sync name, not the chosen one");
        assert!(s.there.join("Old.kdbx").exists(), "left unless told to delete it");
        delete(&s.device.store, &left).unwrap();
        assert!(!s.there.join("Old.kdbx").exists() && s.file().exists());
    }

    #[test]
    fn a_chosen_file_stays_until_the_database_is_sent_and_when_it_changed() {
        let s = two();
        s.put_same("base.kdbx", key(), |_| {});
        s.put_same("Old.kdbx", key(), |db| title(db, "In the old file"));
        let left = joined(s.choose("Old.kdbx").unwrap()).leftover.unwrap();
        assert!(delete(&s.device.store, &left).is_err(), "what it had is only here yet");
        s.assert_settled();
        rewrite(&s.there.join("Old.kdbx"), key(), key(), |db| title(db, "Later"));
        assert!(delete(&s.device.store, &left).is_err());
        assert!(s.there.join("Old.kdbx").exists());
    }

    #[test]
    fn a_chosen_file_on_another_key_is_asked_about_even_when_the_same() {
        let s = two();
        s.put_same("Old.kdbx", new_key(), |db| title(db, "In the old file"));
        let met = other_database(s.with_key(other_key(s.choose("Old.kdbx").unwrap()), new_key()));
        assert!(!s.file().exists(), "nothing is written before the answer");
        s.answer(met, Answer::Merge).unwrap();
        s.assert_settled();
        assert!(s.has("In the old file"));
    }

    #[test]
    fn a_chosen_database_is_replaced_or_taken_under_the_sync_name() {
        let s = two();
        let old = s.put_other("Old.kdbx", "test");
        let done = s.answer(other_database(s.choose("Old.kdbx").unwrap()), Answer::KeepOurs).unwrap();
        assert_eq!(fs::read(done.kept.unwrap()).unwrap(), old);
        assert_eq!(fs::read(s.there.join("Old.kdbx")).unwrap(), old, "the person says whether it goes");
        s.assert_settled();
        assert!(!s.has("Theirs"));
        s.answer(other_database(s.choose("Old.kdbx").unwrap()), Answer::UseTheirs).unwrap();
        s.assert_settled();
        assert!(s.has("Theirs") && !s.has("Mail"));
    }

    #[test]
    fn a_file_of_the_sync_name_comes_before_the_chosen_one() {
        let s = two();
        s.put_other("base.kdbx", "test");
        s.put_same("Old.kdbx", key(), |db| title(db, "In the old file"));
        let met = other_database(s.choose("Old.kdbx").unwrap());
        assert_eq!(met.location.file_name(), "base.kdbx");
        s.answer(met, Answer::Merge).unwrap();
        joined(s.choose("Old.kdbx").unwrap());
        s.assert_settled();
        assert!(s.has("In the old file") && s.has("Theirs"));
    }

    #[test]
    fn what_the_file_of_the_sync_name_had_is_kept_before_the_chosen_one_replaces_it() {
        let s = two();
        s.put_same("base.kdbx", key(), |db| title(db, "Only there"));
        s.put_other("Old.kdbx", "test");
        let kept = s.answer(other_database(s.choose("Old.kdbx").unwrap()), Answer::UseTheirs).unwrap().kept.unwrap();
        s.assert_settled();
        assert!(s.has("Theirs"));
        let old = Vault::open(&kept, Some("test"), None).unwrap();
        assert!(old.listing().entries.iter().any(|e| e.title == "Only there"));
    }

    #[test]
    fn a_key_not_given_never_moves_the_database_onto_it() {
        // An old copy, on the key the database was moved off.
        let s = two();
        s.put_same("base.kdbx", key(), |db| title(db, "Added there"));
        s.device.session.with_mut(|v| v.change_key((Some("test"), None), Some("theirs"), None)).unwrap();
        joined(s.join().unwrap());
        s.assert_settled();
        assert!(s.device.uses_key("theirs"));
        fn later(db: &mut Database) {
            db.meta.master_key_changed = Some(keepass::db::Times::now() + chrono::Duration::days(1));
        }
        rewrite(&s.file(), new_key(), key(), later);
        assert!(s.sync().other_key());
        assert!(s.device.uses_key("theirs"));
        // The key of another database merged into this one.
        let s = two();
        s.put_other("base.kdbx", "theirs");
        s.answer(other_database(s.with_key(other_key(s.join().unwrap()), new_key())), Answer::Merge).unwrap();
        s.assert_settled();
        rewrite(&s.file(), key(), new_key(), later);
        assert!(s.sync().other_key());
        assert!(s.device.uses_key("test"));
    }

    #[test]
    fn a_file_met_is_answered_for_the_database_that_met_it() {
        let s = two();
        s.put_other("base.kdbx", "test");
        let met = other_database(s.join().unwrap());
        s.device.store.update(|st| {
            st.select(s.there.join("other.kdbx"));
        }).unwrap();
        assert!(s.answer(met, Answer::KeepOurs).is_err());
    }

    #[test]
    fn another_databases_file_is_neither_offered_nor_joined() {
        let s = two();
        for name in ["Old.kdbx", "Work.kdbx", "base.kdbx"] {
            s.put_other(name, "test");
        }
        let working = s.working();
        s.device.store.update(|st| {
            st.select(s.there.join("Work.kdbx"));
            st.select(working.clone());
        }).unwrap();
        let offered: Vec<_> = choices(&s.device.store, &s.device.session, &s.service()).unwrap().into_iter().map(|f| f.name).collect();
        assert_eq!(offered, ["Old.kdbx"]);
        assert!(s.choose("Work.kdbx").is_err());
        // Nor one whose own file is the one there.
        s.device.store.update(|st| {
            st.select(s.there.join("base.kdbx")).set_remote(None);
            st.select(working);
        }).unwrap();
        assert!(s.join().is_err());
        assert_eq!(s.services(), 1);
    }

    #[test]
    fn nothing_joins_while_locked_kept_out_or_turned_off() {
        let s = two();
        let (store, session) = (&s.device.store, &s.device.session);
        store.update(|st| st.current_mut().unwrap().sync_off = true).unwrap();
        assert!(s.join().is_err());
        store.update(|st| st.current_mut().unwrap().sync_off = false).unwrap();
        session.set(None);
        assert!(s.join().is_err());
        assert!(!s.file().exists());
    }

    #[test]
    fn a_service_out_of_reach_is_offline_never_empty() {
        let s = two();
        fs::remove_dir(&s.there).unwrap();
        assert!(matches!(s.join(), Err(SyncError::Offline(_))));
        assert_eq!(s.services(), 1);
    }

    #[test]
    fn a_name_is_found_exactly_or_else_in_another_case() {
        let files = |names: &[&str]| names.iter().map(|n| CloudFile { id: n.to_string(), name: n.to_string() }).collect::<Vec<_>>();
        assert_eq!(named(files(&["Base.kdbx", "base.kdbx", "work.kdbx"]), "base.kdbx"), files(&["base.kdbx"]));
        assert_eq!(named(files(&["BASE.kdbx", "work.kdbx"]), "base.kdbx"), files(&["BASE.kdbx"]));
        // Google Drive allows two of one name.
        let two = files(&["base.kdbx", "base.kdbx"]);
        assert_eq!(only_one(two.clone(), "base.kdbx"), Err(two));
    }

    #[test]
    fn a_kept_copy_never_goes_over_another() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("base.kdbx");
        let (one, two) = (keep(&file, b"one").unwrap(), keep(&file, b"two").unwrap());
        assert_eq!((fs::read(&one).unwrap(), fs::read(&two).unwrap()), (b"one".to_vec(), b"two".to_vec()));
        assert!(one.file_name().unwrap().to_string_lossy().starts_with("base.replaced-2"));
        fs::write(dir.path().join("other.replaced-20260101-1200.kdbx"), b"another database's").unwrap();
        let mut kept = kept_beside(&file);
        kept.sort();
        let mut both = vec![one, two];
        both.sort();
        assert_eq!(kept, both);
    }
}
