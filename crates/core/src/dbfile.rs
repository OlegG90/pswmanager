//! The database file on disk: opened once with its key, and saved so that the
//! file is always either the old version or the complete new one.

use chrono::NaiveDateTime;
use keepass::config::DatabaseVersion;
use keepass::db::{CustomIconRef, EntryRef, GroupRef, Icon};
use keepass::error::{CryptographyError, DatabaseKeyError, DatabaseOpenError};
use keepass::{Database, DatabaseKey};
use sha2::{Digest, Sha256};
use std::fs::{self, File};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

/// What [OpenError::WrongKey] says.
pub const WRONG_KEY: &str = "Wrong password or key file";

/// Why a save did not happen.
#[derive(Debug, PartialEq)]
pub enum SaveError {
    /// The file changed since it was last read or written: read it again
    /// ([DbFile::reload]) and redo the change on top.
    Changed,
    Failed(String),
}

impl From<String> for SaveError {
    fn from(message: String) -> Self {
        SaveError::Failed(message)
    }
}

/// Where the database lives, the key to write it with (zeroed on drop), and
/// what the file held when it was last read or written.
pub struct DbFile {
    path: PathBuf,
    key: DatabaseKey,
    /// When `key` was set (the file's `MasterKeyChanged`): a copy on another
    /// key is weighed against it.
    key_changed: Option<NaiveDateTime>,
    /// Other keys a copy of the database may have, tried after `key`: ones
    /// the user gave for a copy that did not open. Kept in memory only, while
    /// the database is unlocked.
    other_keys: Vec<DatabaseKey>,
    /// Keys the file was moved off while unlocked (a change of key here, or
    /// another device's later one taken), tried last: a copy still on one is
    /// from before that change. Anyone who knows such a key can write a copy
    /// on it that says it changed to it later, so the file is not moved back
    /// onto one unless the user gives it again ([DbFile::remember_key]). Kept
    /// in memory only, as `other_keys`.
    replaced: Vec<DatabaseKey>,
    /// Which key did not open which copy, shared with each [Snapshot].
    failed: Failed,
    hash: [u8; 32],
}

/// Copies of the database (by hash) each key did not open, so the same bytes
/// are not tried with the same key again: each key derivation takes a second
/// or more, and a copy on another device's key is read on every sync and
/// every change on disk. A key added later is tried at once. Also a key the
/// file was moved off that opened a copy but was not followed onto it
/// ([Snapshot::parse]), kept apart ([Snapshot::not_followed]). Kept while the
/// database is unlocked.
#[derive(Clone, Default)]
struct Failed(Arc<Mutex<Vec<Attempt>>>);

/// A key, and the hash of a copy it was tried on.
type Attempt = (DatabaseKey, [u8; 32]);

impl Failed {
    /// The most kept, the oldest let go of first: two copies (the file on this
    /// PC and the remote one), with a few keys each. One let go of too early
    /// costs one more derivation.
    const KEPT: usize = 24;

    /// True when `key` did not open `copy`.
    fn contains(&self, key: &DatabaseKey, copy: &[u8; 32]) -> bool {
        self.0.lock().unwrap().iter().any(|(k, c)| c == copy && k == key)
    }

    /// Keeps that `key` did not open `copy`.
    fn add(&self, key: &DatabaseKey, copy: [u8; 32]) {
        let mut failed = self.0.lock().unwrap();
        if failed.len() == Self::KEPT {
            failed.remove(0);
        }
        failed.push((key.clone(), copy));
    }
}

/// Which key a copy of the database leaves the file on. The key follows the
/// newer `MasterKeyChanged`: a key another device changed later is taken, and
/// one it changed earlier (an older copy) gives way to this device's. A key
/// the file was moved off is not taken back that way ([Snapshot::parse]).
#[derive(Debug)]
pub enum KeyChange {
    /// The copy is on the file's own key.
    Same,
    /// Another device changed the key later: the file takes it.
    Newer(DatabaseKey),
    /// The copy is on an older key: the file keeps its own, and the copy is
    /// written again with it.
    Older,
}

impl KeyChange {
    /// True when the copy is on an older key ([KeyChange::Older]): it comes
    /// from before this device's change of key.
    pub fn is_older(&self) -> bool {
        matches!(self, KeyChange::Older)
    }
}

/// Why a copy of the database did not open, with the message to show.
#[derive(Debug, PartialEq)]
pub enum OpenError {
    /// The key given does not open it ([WRONG_KEY]).
    WrongKey,
    /// None of the keys known opens it: another device changed the key.
    OtherKey(String),
    /// Its header asks for too costly a key derivation
    /// ([crate::encryption::TOO_COSTLY]): no key was tried.
    TooCostly,
    /// Anything else: the file is missing, damaged, half-written.
    Other(String),
}

impl OpenError {
    /// [OpenError::OtherKey], as a copy that none of the keys opens says it.
    pub fn other_key() -> Self {
        OpenError::OtherKey("It opens with another master password or key file".into())
    }

    /// The same error, its message led by `context`.
    fn context(self, context: &str) -> Self {
        match self {
            OpenError::OtherKey(m) => OpenError::OtherKey(format!("{context}: {m}")),
            other => OpenError::Other(format!("{context}: {other}")),
        }
    }
}

impl std::fmt::Display for OpenError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            OpenError::WrongKey => WRONG_KEY,
            OpenError::TooCostly => crate::encryption::TOO_COSTLY,
            OpenError::OtherKey(m) | OpenError::Other(m) => m,
        })
    }
}

impl From<String> for OpenError {
    fn from(message: String) -> Self {
        OpenError::Other(message)
    }
}

impl From<&str> for OpenError {
    fn from(message: &str) -> Self {
        OpenError::Other(message.into())
    }
}

/// For a caller that only shows why.
impl From<OpenError> for String {
    fn from(error: OpenError) -> Self {
        error.to_string()
    }
}

impl From<crate::encryption::TooCostly> for OpenError {
    fn from(_: crate::encryption::TooCostly) -> Self {
        OpenError::TooCostly
    }
}

fn hash(bytes: &[u8]) -> [u8; 32] {
    Sha256::digest(bytes).into()
}

/// The same hash as text, as the sync state keeps it.
pub fn hash_hex(bytes: &[u8]) -> String {
    hex(&hash(bytes))
}

pub fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// Writes `bytes` to `tmp` (flushed to disk), then renames it over `path`, so
/// a reader sees either the old file or the whole new one.
pub fn replace_file(path: &Path, tmp: &Path, bytes: &[u8]) -> io::Result<()> {
    let written = (|| {
        let mut file = File::create(tmp)?;
        file.write_all(bytes)?;
        file.sync_all()?;
        fs::rename(tmp, path)
    })();
    if written.is_err() {
        let _ = fs::remove_file(tmp);
    }
    written
}

impl DbFile {
    pub fn open(path: &Path, key: DatabaseKey) -> Result<(Database, DbFile), OpenError> {
        let bytes = fs::read(path).map_err(|e| format!("Cannot open the database: {e}"))?;
        crate::encryption::check_header(&bytes)?;
        let db = parse(&bytes, key.clone()).map_err(|e| open_error(&e))?;
        let key_changed = db.meta.master_key_changed;
        let file = DbFile {
            path: path.to_path_buf(),
            key,
            key_changed,
            other_keys: Vec::new(),
            replaced: Vec::new(),
            failed: Failed::default(),
            hash: hash(&bytes),
        };
        Ok((db, file))
    }

    /// The file as it is now, if it changed since it was last read or written
    /// (another device, a sync client); see [Snapshot::read_changed].
    #[cfg(test)]
    pub fn reload(&mut self) -> Result<Option<Database>, OpenError> {
        let since = self.snapshot();
        Ok(since.read_changed()?.and_then(|read| self.adopt(&since, read)).map(|(db, _)| db))
    }

    /// What reading the file again needs, so the slow part (deriving the key)
    /// can run without holding anything; see [Snapshot::read_changed].
    pub fn snapshot(&self) -> Snapshot {
        // A replaced key the user gave again counts as given: it is followed.
        let replaced = self.replaced.iter().filter(|k| !self.other_keys.contains(k));
        let keys = std::iter::once(&self.key).chain(&self.other_keys).chain(replaced).cloned().collect();
        Snapshot {
            path: self.path.clone(),
            keys,
            followed: 1 + self.other_keys.len(),
            key_changed: self.key_changed,
            failed: self.failed.clone(),
            hash: self.hash,
        }
    }

    /// Takes a file read with [Snapshot::read_changed], unless the file was
    /// read or written again since the snapshot (then that is newer), and the
    /// newer key when it is on one (see [KeyChange]). True when the file is
    /// on an older key: it keeps its own, and the database is to be written
    /// again with it.
    pub fn adopt(&mut self, since: &Snapshot, read: Read) -> Option<(Database, bool)> {
        (self.hash == since.hash).then(|| {
            self.hash = read.hash;
            let older = match read.key_change {
                KeyChange::Older => true,
                KeyChange::Newer(key) => {
                    self.use_key(key);
                    false
                }
                KeyChange::Same => false,
            };
            if !older {
                self.key_changed = read.db.meta.master_key_changed;
            }
            (read.db, older)
        })
    }

    /// Keeps `key`, which the user gave, among the other keys a copy may have
    /// (see [DbFile::snapshot]). Given, a key the file was moved off may be
    /// followed again: the user confirmed it.
    pub fn remember_key(&mut self, key: DatabaseKey) {
        if key != self.key && !self.other_keys.contains(&key) {
            self.other_keys.push(key);
        }
    }

    /// Lets go of a key [DbFile::remember_key] kept (one that opened nothing),
    /// also when the file was moved off it: a copy on it is then asked for as
    /// one on a key not known.
    pub fn forget_key(&mut self, key: &DatabaseKey) {
        self.other_keys.retain(|k| k != key);
        self.replaced.retain(|k| k != key);
    }

    /// Keeps `key`, of another database merged into this one, as one the file
    /// was moved off: it opens a copy still on it, and is never followed.
    pub fn keep_as_replaced(&mut self, key: DatabaseKey) {
        self.forget_key(&key);
        if key != self.key {
            self.replaced.push(key);
        }
    }

    /// Writes the file with `key` from now on (another device's newer one),
    /// keeping the one it had among the replaced ones.
    fn use_key(&mut self, key: DatabaseKey) {
        self.forget_key(&key);
        let old = std::mem::replace(&mut self.key, key);
        if old != self.key {
            self.replaced.push(old);
        }
    }

    /// Writes `db` over the file. Refuses when the file changed since it was
    /// last read or written (the caller reloads and retries), never leaves a half-written file, checks
    /// the new file reads back as exactly `db` before it replaces the old one,
    /// and keeps the old one as `<name>.bak`. The file is written as KDBX 4.1,
    /// the only version keepass-rs writes, and `db` says so afterwards; the
    /// cipher and key derivation stay as they were.
    pub fn save(&mut self, db: &mut Database) -> Result<(), SaveError> {
        let key = self.key.clone();
        self.save_as(db, &key)
    }

    /// Like [DbFile::save], with `key` in place of the file's key from now on
    /// (kept only when the file was written).
    /// The key it had is kept among the replaced ones, for a copy still on it.
    pub fn save_with_key(&mut self, db: &mut Database, key: DatabaseKey) -> Result<(), SaveError> {
        self.save_as(db, &key)?;
        self.use_key(key);
        Ok(())
    }

    /// Writes a copy of the database, parsed from `raw` with [Snapshot::parse],
    /// over the file, with the key it leaves the file on: byte for byte when
    /// it is on the file's own key and was not `merged` into, otherwise saved
    /// again. True when it was saved again (the file is not `raw`).
    pub fn save_copy(&mut self, copy: &mut Database, raw: &[u8], key_change: KeyChange, merged: bool) -> Result<bool, SaveError> {
        match key_change {
            KeyChange::Same if !merged => {
                self.write(raw)?;
                self.key_changed = copy.meta.master_key_changed;
                Ok(false)
            }
            KeyChange::Same | KeyChange::Older => self.save(copy).map(|()| true),
            KeyChange::Newer(key) => self.save_with_key(copy, key).map(|()| true),
        }
    }

    /// [DbFile::save], the file written with `key`.
    fn save_as(&mut self, db: &mut Database, key: &DatabaseKey) -> Result<(), SaveError> {
        db.config.version = DatabaseVersion::KDB4(1);
        // Every saved file keeps the history within the database's limits,
        // so versions a merge brought back are trimmed again.
        crate::edit::trim_all_history(db);
        self.check_unchanged()?;
        let bytes = written(db, key.clone())?;
        let db = &*db;
        let reread = parse(&bytes, key.clone())
            .map_err(|e| format!("The new file did not open again ({e}); nothing was saved"))?;
        if !same_content(&reread, db) {
            return Err(SaveError::Failed("The new file did not read back the same; nothing was saved".into()));
        }
        // Writing and checking takes seconds (the key is derived twice):
        // `write` looks again, so a change brought in meanwhile is not lost.
        self.write(&bytes)?;
        self.key_changed = db.meta.master_key_changed;
        Ok(())
    }

    /// Replaces the file with `bytes`, another database on a key of its own,
    /// and returns it. The keys known were the other's.
    pub fn replace_with(&mut self, bytes: &[u8], key: DatabaseKey) -> Result<Database, SaveError> {
        crate::encryption::check_header(bytes).map_err(|e| OpenError::from(e).to_string())?;
        let db = parse(bytes, key.clone()).map_err(|e| open_error(&e).to_string())?;
        self.write(bytes)?;
        self.key_changed = db.meta.master_key_changed;
        self.key = key;
        self.other_keys.clear();
        self.replaced.clear();
        Ok(db)
    }

    /// True when the file opens with `key`.
    pub fn has_key(&self, key: &DatabaseKey) -> bool {
        &self.key == key
    }

    /// True when the file was not read or written since `since` was taken.
    pub fn is_at(&self, since: &Snapshot) -> bool {
        self.hash == since.hash
    }

    /// The file as it is, when it did not change since it was last read or written.
    fn check_unchanged(&self) -> Result<Vec<u8>, SaveError> {
        let current = fs::read(&self.path).map_err(|e| SaveError::Failed(format!("Cannot read the database file: {e}")))?;
        if hash(&current) != self.hash {
            return Err(SaveError::Changed);
        }
        Ok(current)
    }

    /// Replaces the file with `bytes` — a whole database, already opened with
    /// the key — atomically, keeping the old file as `<name>.bak`, when the file
    /// did not change since it was last read or written.
    fn write(&mut self, bytes: &[u8]) -> Result<(), SaveError> {
        let current = self.check_unchanged()?;
        fs::write(self.sibling(BAK), &current)
            .and_then(|()| replace_file(&self.path, &self.sibling(".pswm-tmp"), bytes))
            .map_err(|e| SaveError::Failed(format!("Cannot save the database: {e}")))?;
        self.hash = hash(bytes);
        Ok(())
    }

    fn sibling(&self, suffix: &str) -> PathBuf {
        sibling(&self.path, suffix)
    }
}

/// `base.kdbx` → `base.kdbx<suffix>`, in the same folder (so a rename stays
/// on one drive).
pub fn sibling(path: &Path, suffix: &str) -> PathBuf {
    let mut name = path.file_name().unwrap_or_default().to_os_string();
    name.push(suffix);
    path.with_file_name(name)
}

/// True when two paths name the same file as Windows sees it (letter case
/// does not matter).
pub fn same_file(a: &Path, b: &Path) -> bool {
    a.to_string_lossy().to_lowercase() == b.to_string_lossy().to_lowercase()
}

/// The path with `.kdbx` added unless it already ends so: added, never put
/// in place of a dot in the name ("Work.2024").
pub fn with_kdbx(path: PathBuf) -> PathBuf {
    if path.extension().is_some_and(|e| e.eq_ignore_ascii_case("kdbx")) {
        return path;
    }
    let mut name = path.into_os_string();
    name.push(".kdbx");
    PathBuf::from(name)
}

/// Beside a database file: its previous version, kept before each save.
pub const BAK: &str = ".bak";
/// Beside a synced database's file: a remote file as it was before the last
/// merge (or before linking replaced it), after the service's tag
/// ([remote_bak]). Alone in a file kept by a version with one store.
const REMOTE_BAK: &str = ".remote.bak";

/// The suffix of the copy kept of the file in the service `tag` names
/// ([crate::store::State::copy_tag]): `.dropbox.remote.bak`.
pub fn remote_bak(tag: &str) -> String {
    format!(".{tag}{REMOTE_BAK}")
}

/// Whether `tag` is a service's in [remote_bak].
fn is_tag(tag: &str) -> bool {
    let folder = tag.strip_prefix("folder-").is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()));
    folder || crate::remote::store_plugins().iter().any(|plugin| plugin.id() == tag)
}

/// A database file and what is kept beside it, by their suffixes: the file
/// itself (none), its previous version and the remote files' copies.
pub fn with_kept(path: &Path) -> Vec<String> {
    let mut kept = vec![String::new(), BAK.to_string(), REMOTE_BAK.to_string()];
    let name = path.file_name().unwrap_or_default().to_string_lossy().to_lowercase();
    let beside = path.parent().and_then(|dir| fs::read_dir(dir).ok()).into_iter().flatten().flatten();
    kept.extend(beside.filter_map(|file| {
        let file = file.file_name().to_string_lossy().to_lowercase();
        let suffix = file.strip_prefix(&name)?;
        let tag = suffix.strip_prefix('.')?.strip_suffix(REMOTE_BAK)?;
        is_tag(tag).then(|| suffix.to_string())
    }));
    kept
}

/// Where a database file goes when renamed to `name` in its folder (`.kdbx`
/// added when missing). A name with a folder in it is refused.
pub fn renamed(path: &Path, name: &str) -> Result<PathBuf, String> {
    let name = name.trim();
    if name.is_empty() || Path::new(name).file_name() != Some(name.as_ref()) {
        return Err("Type a file name, without a folder".into());
    }
    Ok(with_kdbx(path.with_file_name(name)))
}

/// Renames a database file, and the files kept beside it, within its folder:
/// all of them or, when one cannot be renamed, none. Refused when the file is
/// missing, or any of the new names is taken by another file (the file itself
/// may take its own name in another case).
pub fn rename(from: &Path, to: &Path) -> Result<(), String> {
    if !from.is_file() {
        return Err(format!("{} is not on this PC: open the database first (a synced one is downloaded again)", from.display()));
    }
    let pairs: Vec<(PathBuf, PathBuf)> = with_kept(from)
        .iter()
        .map(|suffix| (sibling(from, suffix), sibling(to, suffix)))
        .filter(|(old, _)| old.exists())
        .collect();
    if let Some((_, taken)) = pairs.iter().find(|(old, new)| new.exists() && !same_file(old, new)) {
        return Err(format!("{} is already there: choose another name", taken.display()));
    }
    for (done, (old, new)) in pairs.iter().enumerate() {
        if let Err(e) = fs::rename(old, new) {
            for (old, new) in &pairs[..done] {
                let _ = fs::rename(new, old);
            }
            return Err(format!("Cannot rename {}: {e}", old.display()));
        }
    }
    Ok(())
}

/// A database file as it was when the snapshot was taken, with the keys a
/// copy of it may have: its own first, set at `key_changed`.
pub struct Snapshot {
    path: PathBuf,
    keys: Vec<DatabaseKey>,
    /// How many of `keys`, from the first, a copy may move the file onto:
    /// its own and the ones the user gave. The rest are ones it was moved off.
    followed: usize,
    key_changed: Option<NaiveDateTime>,
    failed: Failed,
    hash: [u8; 32],
}

/// A changed file, read and decrypted.
pub struct Read {
    db: Database,
    hash: [u8; 32],
    key_change: KeyChange,
}

impl Snapshot {
    /// The file as it is now, if it changed since the snapshot. A file that
    /// cannot be read — the key changed elsewhere, or a sync client is half-way
    /// through writing it — is an error; saving refuses until it can be read.
    pub fn read_changed(&self) -> Result<Option<Read>, OpenError> {
        let bytes = fs::read(&self.path).map_err(|e| format!("Cannot read the database file: {e}"))?;
        let now = hash(&bytes);
        if now == self.hash {
            return Ok(None);
        }
        let (db, key_change) = self.parse(&bytes).map_err(|e| e.context("The database file changed on disk and cannot be read now"))?;
        Ok(Some(Read { db, hash: now, key_change }))
    }

    /// What [Failed] keeps when a key the file was moved off opened `copy` (a
    /// copy's hash) but was not followed onto it: apart from a key not opening
    /// it, so that it counts only while the key is still one the file was
    /// moved off (given again, it is tried at once, whatever a sync that took
    /// its snapshot before kept), and with the time the file's key was set,
    /// which that depends on.
    fn not_followed(&self, copy: &[u8; 32]) -> [u8; 32] {
        hash(format!("not followed onto {copy:?} since {:?}", self.key_changed).as_bytes())
    }

    /// True when the `i`th key is known not to open `copy`, or, one the file
    /// was moved off, not to be followed onto it ([Snapshot::not_followed]).
    fn passed_over(&self, i: usize, copy: &[u8; 32]) -> bool {
        let key = &self.keys[i];
        self.failed.contains(key, copy) || i >= self.followed && self.failed.contains(key, &self.not_followed(copy))
    }

    /// Opens another copy of the database (a downloaded one) with the first
    /// key that opens it, and says which key that leaves the file on. None
    /// opening it is [OpenError::OtherKey], and so is a copy that would move
    /// the file back onto a key it was moved off. A key is not tried again on
    /// bytes it did not open ([Failed]). A copy whose header asks for too
    /// costly a key derivation is refused before any key is tried
    /// ([crate::encryption::check_header]).
    pub fn parse(&self, bytes: &[u8]) -> Result<(Database, KeyChange), OpenError> {
        self.open_copy(bytes).map(|(db, key_change, _)| (db, key_change))
    }

    /// [Snapshot::parse] for a file that may be another database, with the key
    /// that opened it.
    pub fn open(&self, bytes: &[u8]) -> Result<(Database, DatabaseKey), OpenError> {
        self.open_copy(bytes).map(|(db, _, key)| (db, key))
    }

    fn open_copy(&self, bytes: &[u8]) -> Result<(Database, KeyChange, DatabaseKey), OpenError> {
        crate::encryption::check_header(bytes)?;
        let copy = hash(bytes);
        for (i, key) in self.keys.iter().enumerate() {
            if self.passed_over(i, &copy) {
                continue;
            }
            match parse(bytes, key.clone()) {
                Ok(db) => {
                    let key_change = match i {
                        0 => KeyChange::Same,
                        _ if db.meta.master_key_changed <= self.key_changed => KeyChange::Older,
                        _ if i < self.followed => KeyChange::Newer(key.clone()),
                        // A key the file was moved off, on a copy that says it
                        // changed to it later: anyone who knows that key can
                        // write that. Until the user gives the key again, the
                        // copy is reported as one no key opens, and nothing
                        // is merged into it or written over it.
                        _ => {
                            self.failed.add(key, self.not_followed(&copy));
                            continue;
                        }
                    };
                    return Ok((db, key_change, key.clone()));
                }
                Err(DatabaseOpenError::Key(DatabaseKeyError::IncorrectKey)) => self.failed.add(key, copy),
                Err(e) => return Err(open_error(&e)),
            }
        }
        Err(OpenError::other_key())
    }
}

/// True when two databases hold the same data — everything a KDBX file
/// stores, compared field by field. `Database`'s own equality cannot be used:
/// keepass-rs also keeps in-memory bookkeeping the file does not store (the
/// group each history version was made in, custom-icon back-references per
/// history index), which an edit leaves different from a saved-and-read copy.
pub(crate) fn same_content(a: &Database, b: &Database) -> bool {
    a.config == b.config
        && a.meta == b.meta
        && a.deleted_objects == b.deleted_objects
        && a.num_groups() == b.num_groups()
        && a.num_entries() == b.num_entries()
        && icon_pool(a) == icon_pool(b)
        && a.iter_all_groups().all(|g| b.group(g.id()).is_some_and(|h| same_group(&g, &h)))
        && a.iter_all_entries().all(|e| {
            b.entry(e.id()).is_some_and(|f| e.parent().id() == f.parent().id() && same_version(&e, &f) && same_history(&e, &f))
        })
}

fn icon_pool(db: &Database) -> Vec<Vec<u8>> {
    let mut data: Vec<Vec<u8>> = db.iter_all_custom_icons().map(|i| i.data.clone()).collect();
    data.sort();
    data
}

/// Borrowed where it can be: this runs over every entry and version on each save.
fn same_icon(a: (Option<&Icon>, Option<CustomIconRef<'_>>), b: (Option<&Icon>, Option<CustomIconRef<'_>>)) -> bool {
    let builtin = |icon: Option<&Icon>| match icon {
        Some(Icon::BuiltIn(n)) => Some(*n),
        _ => None,
    };
    builtin(a.0) == builtin(b.0) && a.1.as_ref().map(|c| c.data.as_slice()) == b.1.as_ref().map(|c| c.data.as_slice())
}

fn same_group(a: &GroupRef<'_>, b: &GroupRef<'_>) -> bool {
    a.parent().map(|p| p.id()) == b.parent().map(|p| p.id())
        && a.name == b.name
        && a.notes == b.notes
        && a.tags == b.tags
        && a.times == b.times
        && a.custom_data == b.custom_data
        && a.is_expanded == b.is_expanded
        && a.default_autotype_sequence == b.default_autotype_sequence
        && a.enable_autotype == b.enable_autotype
        && a.enable_searching == b.enable_searching
        && same_icon((a.icon(), a.custom_icon()), (b.icon(), b.custom_icon()))
}

fn same_history(a: &EntryRef<'_>, b: &EntryRef<'_>) -> bool {
    let count = crate::edit::history_count;
    count(a) == count(b)
        && (0..count(a)).all(|i| match (a.historical(i), b.historical(i)) {
            (Some(x), Some(y)) => same_version(&x, &y),
            _ => false,
        })
}

/// One version of an entry: everything but its place and history.
fn same_version(a: &EntryRef<'_>, b: &EntryRef<'_>) -> bool {
    let attachments = |e: &EntryRef<'_>| {
        let mut all: Vec<(String, Vec<u8>)> = e.attachments_named().map(|(n, att)| (n.to_string(), att.data.get().clone())).collect();
        all.sort_unstable_by(|x, y| x.0.cmp(&y.0));
        all
    };
    a.fields == b.fields
        && a.tags == b.tags
        && a.times == b.times
        && a.custom_data == b.custom_data
        && a.autotype == b.autotype
        && a.foreground_color == b.foreground_color
        && a.background_color == b.background_color
        && a.override_url == b.override_url
        && a.quality_check == b.quality_check
        && same_icon((a.icon(), a.custom_icon()), (b.icon(), b.custom_icon()))
        && attachments(a) == attachments(b)
}

/// `Database::parse`, where a key that does not open the file is always
/// [DatabaseKeyError::IncorrectKey], and the histories come newest first
/// ([crate::edit::history_from_file]): every file is opened with this.
pub(crate) fn parse(bytes: &[u8], key: DatabaseKey) -> Result<Database, DatabaseOpenError> {
    let mut db = Database::parse(bytes, key).map_err(|e| wrong_key_told(bytes, e))?;
    crate::edit::history_from_file(&mut db);
    Ok(db)
}

/// The file `db` makes, with the histories oldest first, as KeePass has them;
/// `db` stays as it was.
fn written(db: &mut Database, key: DatabaseKey) -> Result<Vec<u8>, String> {
    let mut bytes = Vec::new();
    crate::edit::reverse_history(db);
    let saved = db.save(&mut bytes, key);
    crate::edit::reverse_history(db);
    saved.map_err(|e| format!("Cannot write the database: {e}"))?;
    Ok(bytes)
}

/// The error `e` of opening `bytes`, with a wrong key told as one. In KDBX 3
/// and KeePass 1 files nothing checks the key before the data is decrypted
/// with it, and keepass-rs takes off the padding first: of 256 wrong keys
/// about 255 fail there. A damaged end of such a file fails the same way
/// with the right key, so it counts as a wrong key too, unless the data is
/// not whole blocks of the cipher (16 bytes): that is a file cut short, as
/// one half-synced. In KDBX 4 the key and the data are checked before, and
/// bad padding is damage.
fn wrong_key_told(bytes: &[u8], e: DatabaseOpenError) -> DatabaseOpenError {
    let data = crate::encryption::unchecked_data_start(bytes).and_then(|start| bytes.get(start..));
    let whole = data.is_some_and(|data| !data.is_empty() && data.len() % 16 == 0);
    match e {
        DatabaseOpenError::Cryptography(CryptographyError::InvalidPadding(_)) if whole => DatabaseKeyError::IncorrectKey.into(),
        other => other,
    }
}

fn open_error(e: &DatabaseOpenError) -> OpenError {
    match e {
        DatabaseOpenError::Key(DatabaseKeyError::IncorrectKey) => OpenError::WrongKey,
        DatabaseOpenError::Key(DatabaseKeyError::EmptyKey) => "Enter the password or choose a key file".into(),
        DatabaseOpenError::Io(e) => format!("Cannot read the database: {e}").into(),
        DatabaseOpenError::UnsupportedVersion => "This database version is not supported".into(),
        other => format!("Cannot open the database: {other}").into(),
    }
}

#[cfg(test)]
pub mod tests {
    use super::*;

    pub fn key() -> DatabaseKey {
        DatabaseKey::new().with_password("pw")
    }

    /// Saves `db` to a new file in `dir` and opens it.
    pub fn saved(dir: &Path, db: &Database) -> (Database, DbFile) {
        let path = dir.join("t.kdbx");
        db.save(&mut File::create(&path).unwrap(), key()).unwrap();
        DbFile::open(&path, key()).unwrap()
    }

    /// A KDBX 3.1 file, which keepass-rs reads but does not write: one made-up
    /// entry in a root group with the id `root`, on `password`.
    pub fn kdbx31(root: uuid::Uuid, password: &str) -> Vec<u8> {
        use aes_gcm::aes::cipher::{BlockCipherEncrypt, KeyInit};
        use aes_gcm::aes::Aes256;
        use base64::{engine::general_purpose::STANDARD, Engine};
        const SEED: [u8; 32] = [7; 32];
        const IV: [u8; 16] = [9; 16];
        const START: [u8; 32] = [5; 32];

        let mut file = vec![0x03, 0xd9, 0xa2, 0x9a, 0x67, 0xfb, 0x4b, 0xb5, 0x01, 0x00, 0x03, 0x00];
        let aes = [0x31, 0xc1, 0xf2, 0xe6, 0xbf, 0x71, 0x43, 0x50, 0xbe, 0x58, 0x05, 0x21, 0x6a, 0xfc, 0x5a, 0xff];
        // The cipher, no compression, the seeds, one round, the IV, the inner stream (Salsa20) and the start bytes.
        let header: [(u8, &[u8]); 10] = [
            (2, &aes),
            (3, &[0; 4]),
            (4, &SEED),
            (5, &SEED),
            (6, &1u64.to_le_bytes()),
            (7, &IV),
            (8, &SEED),
            (9, &START),
            (10, &[2, 0, 0, 0]),
            (0, b"\r\n\r\n"),
        ];
        for (kind, value) in header {
            file.push(kind);
            file.extend((value.len() as u16).to_le_bytes());
            file.extend(value);
        }

        let id = |id: uuid::Uuid| STANDARD.encode(id.as_bytes());
        let xml = format!(
            "<KeePassFile><Meta><Generator>Test</Generator></Meta><Root><Group><UUID>{}</UUID><Name>Root</Name>\
             <Entry><UUID>{}</UUID><String><Key>Title</Key><Value>In the 3.1 file</Value></String></Entry></Group></Root></KeePassFile>",
            id(root),
            id(uuid::Uuid::from_u128(31))
        );
        let mut data = START.to_vec();
        for (n, block) in [xml.as_bytes(), b""].into_iter().enumerate() {
            data.extend((n as u32).to_le_bytes());
            data.extend(if block.is_empty() { [0; 32] } else { hash(block) });
            data.extend((block.len() as u32).to_le_bytes());
            data.extend(block);
        }
        let padding = 16 - data.len() % 16;
        data.extend(vec![padding as u8; padding]);

        let mut transformed = hash(&hash(password.as_bytes()));
        for half in transformed.as_chunks_mut::<16>().0 {
            Aes256::new(&SEED.into()).encrypt_block(half.into());
        }
        let cipher = Aes256::new(&hash(&[SEED, hash(&transformed)].concat()).into());
        let mut last = IV;
        for block in data.as_chunks::<16>().0 {
            for (byte, plain) in last.iter_mut().zip(block) {
                *byte ^= plain;
            }
            cipher.encrypt_block((&mut last).into());
            file.extend(last);
        }
        file
    }

    /// The same file, its last byte damaged.
    pub fn damaged(mut file: Vec<u8>) -> Vec<u8> {
        *file.last_mut().unwrap() ^= 1;
        file
    }

    fn password(password: &str) -> DatabaseKey {
        DatabaseKey::new().with_password(password)
    }

    #[test]
    fn every_wrong_key_to_a_kdbx_3_file_is_a_wrong_key() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("old.kdbx");
        let file = kdbx31(uuid::Uuid::from_u128(1), "pw");
        fs::write(&path, &file).unwrap();
        assert_eq!(DbFile::open(&path, key()).unwrap().0.num_entries(), 1);

        // keepass-rs says it in two ways, the plain one only now and then.
        let (mut padding, mut plain) = (0, 0);
        for n in 0..1000 {
            let wrong = password(&format!("wrong {n}"));
            match Database::parse(&file, wrong.clone()) {
                Err(DatabaseOpenError::Cryptography(CryptographyError::InvalidPadding(_))) => padding += 1,
                Err(DatabaseOpenError::Key(DatabaseKeyError::IncorrectKey)) => plain += 1,
                other => panic!("{other:?}"),
            }
            assert_eq!(DbFile::open(&path, wrong).err(), Some(OpenError::WrongKey), "{n}");
        }
        assert!(padding > plain && plain > 0, "{padding} and {plain}");
    }

    #[test]
    fn bad_padding_is_a_wrong_key_only_where_nothing_checked_the_key_before() {
        let bad_padding = |file: &[u8]| {
            let mut errors = (0..).map(|n| Database::parse(file, password(&format!("wrong {n}"))).unwrap_err());
            errors.find(|e| matches!(e, DatabaseOpenError::Cryptography(_))).unwrap()
        };
        let kdbx3 = kdbx31(uuid::Uuid::from_u128(1), "pw");
        // KeePass 1 with AES, one round, and data no key opens.
        let mut keepass1 = vec![0x03, 0xd9, 0xa2, 0x9a, 0x65, 0xfb, 0x4b, 0xb5, 2, 0, 0, 0];
        keepass1.resize(120, 0);
        keepass1.extend([1, 0, 0, 0]);
        keepass1.extend([3; 32]);
        for file in [&kdbx3, &keepass1] {
            assert_eq!(open_error(&wrong_key_told(file, bad_padding(file))), OpenError::WrongKey);
        }
        let mut kdbx4 = Vec::new();
        Database::new().save(&mut kdbx4, key()).unwrap();
        assert!(matches!(open_error(&wrong_key_told(&kdbx4, bad_padding(&kdbx3))), OpenError::Other(_)));
        // A file cut short is not the key's fault, in its header or in its data.
        let data = crate::encryption::unchecked_data_start(&kdbx3).unwrap();
        for length in [60, data, data + 40, kdbx3.len() - 1] {
            assert!(matches!(open_error(&parse(&kdbx3[..length], key()).unwrap_err()), OpenError::Other(_)), "{length}");
        }
        assert!(matches!(open_error(&parse(&keepass1[..keepass1.len() - 1], key()).unwrap_err()), OpenError::Other(_)));
    }

    #[test]
    fn each_key_known_is_tried_on_a_kdbx_3_copy() {
        let dir = tempfile::tempdir().unwrap();
        let (_, mut file) = saved(dir.path(), &Database::new());
        let copy = kdbx31(uuid::Uuid::from_u128(1), "theirs");
        for n in 0..8 {
            file.remember_key(password(&format!("known {n}")));
        }
        assert_eq!(file.snapshot().parse(&copy).err(), Some(OpenError::other_key()));
        file.remember_key(password("theirs"));
        assert!(file.snapshot().open(&copy).is_ok_and(|(_, key)| key == password("theirs")));
    }

    #[test]
    fn a_damaged_kdbx_3_file_is_never_written_over() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("t.kdbx");
        fs::write(&path, kdbx31(uuid::Uuid::from_u128(1), "pw")).unwrap();
        let (mut db, mut file) = DbFile::open(&path, key()).unwrap();
        let broken = damaged(fs::read(&path).unwrap());
        fs::write(&path, &broken).unwrap();
        assert!(matches!(file.reload(), Err(OpenError::OtherKey(_))));
        assert_eq!(file.save(&mut db), Err(SaveError::Changed));
        assert_eq!(fs::read(&path).unwrap(), broken);
    }

    #[test]
    fn a_new_name_stays_in_the_folder_and_ends_in_kdbx() {
        let path = Path::new(r"C:\Vault\base.kdbx");
        assert_eq!(renamed(path, " Home "), Ok(PathBuf::from(r"C:\Vault\Home.kdbx")));
        assert_eq!(renamed(path, "Work.2024"), Ok(PathBuf::from(r"C:\Vault\Work.2024.kdbx")));
        assert_eq!(renamed(path, "home.KDBX"), Ok(PathBuf::from(r"C:\Vault\home.KDBX")));
        for bad in ["", "  ", r"..\up", r"D:\other.kdbx", "sub/x"] {
            assert!(renamed(path, bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn renaming_takes_the_backups_along_and_never_overwrites() {
        let dir = tempfile::tempdir().unwrap();
        let (from, to) = (dir.path().join("base.kdbx"), dir.path().join("home.kdbx"));
        for (path, text) in [(&from, "db"), (&sibling(&from, BAK), "bak"), (&sibling(&from, REMOTE_BAK), "remote"), (&sibling(&from, &remote_bak("folder-2")), "nas")] {
            fs::write(path, text).unwrap();
        }
        rename(&from, &to).unwrap();
        assert!(!from.exists() && !sibling(&from, BAK).exists());
        assert_eq!(fs::read_to_string(&to).unwrap(), "db");
        assert_eq!(fs::read_to_string(sibling(&to, BAK)).unwrap(), "bak");
        assert_eq!(fs::read_to_string(sibling(&to, REMOTE_BAK)).unwrap(), "remote");
        assert_eq!(fs::read_to_string(sibling(&to, ".folder-2.remote.bak")).unwrap(), "nas");

        // A backup of that name is there: nothing moves.
        let other = dir.path().join("other.kdbx");
        fs::write(sibling(&other, BAK), "someone else's").unwrap();
        assert!(rename(&to, &other).unwrap_err().contains("already there"));
        assert!(to.exists() && !other.exists());

        // Only the case changes: the file keeps its own name.
        let upper = dir.path().join("Home.kdbx");
        rename(&to, &upper).unwrap();
        assert!(fs::read_dir(dir.path()).unwrap().any(|e| e.unwrap().file_name() == "Home.kdbx"));
    }

    #[test]
    fn a_missing_file_is_not_renamed() {
        let dir = tempfile::tempdir().unwrap();
        let err = rename(&dir.path().join("gone.kdbx"), &dir.path().join("new.kdbx")).unwrap_err();
        assert!(err.contains("not on this PC"), "{err}");
    }

    #[cfg(windows)]
    #[test]
    fn when_a_backup_cannot_follow_nothing_is_renamed() {
        use std::os::windows::fs::OpenOptionsExt;
        let dir = tempfile::tempdir().unwrap();
        let (from, to) = (dir.path().join("base.kdbx"), dir.path().join("home.kdbx"));
        fs::write(&from, "db").unwrap();
        fs::write(sibling(&from, BAK), "bak").unwrap();
        // Held open without sharing: Windows refuses to rename it.
        let _held = fs::OpenOptions::new().read(true).share_mode(0).open(sibling(&from, BAK)).unwrap();
        assert!(rename(&from, &to).unwrap_err().contains("Cannot rename"));
        assert!(from.exists() && !to.exists());
    }

    #[test]
    fn saves_atomically_and_keeps_the_previous_version() {
        let dir = tempfile::tempdir().unwrap();
        let (mut db, mut file) = saved(dir.path(), &Database::new());
        let before = fs::read(dir.path().join("t.kdbx")).unwrap();
        db.root_mut().add_entry().set_unprotected("Title", "New");
        file.save(&mut db).unwrap();

        let (reopened, _) = DbFile::open(&dir.path().join("t.kdbx"), key()).unwrap();
        assert_eq!(reopened.num_entries(), 1);
        assert_eq!(fs::read(dir.path().join("t.kdbx.bak")).unwrap(), before);
        assert!(!dir.path().join("t.kdbx.pswm-tmp").exists());
        // The next save starts from the file this one wrote.
        file.save(&mut db).unwrap();
    }

    #[test]
    fn an_edited_entry_with_its_own_icon_saves() {
        let dir = tempfile::tempdir().unwrap();
        let mut start = Database::new();
        start.root_mut().add_entry().set_icon_custom_new(vec![0x89, b'P', b'N', b'G', 0, 0]);
        let (mut db, mut file) = saved(dir.path(), &start);
        let id = db.iter_all_entries().next().unwrap().id();
        db.entry_mut(id).unwrap().track_changes().set_unprotected("Title", "edited");
        file.save(&mut db).unwrap();
        let (reopened, _) = DbFile::open(&dir.path().join("t.kdbx"), key()).unwrap();
        assert!(same_content(&reopened, &db));
    }

    fn at(second: u32) -> NaiveDateTime {
        chrono::NaiveDate::from_ymd_opt(2030, 1, 1).unwrap().and_hms_opt(12, 0, second).unwrap()
    }

    /// A database whose one entry, saved at second 50, has old versions in
    /// this order in the file: each by its title and the second it was saved.
    fn with_history(in_file: &[(&str, u32)]) -> Database {
        let mut db = Database::new();
        let id = db.root_mut().add_entry().id();
        let version = |db: &Database, title: &str, second: u32| {
            let mut version = (*db.entry(id).unwrap()).clone();
            version.set_unprotected("Title", title);
            version.times.last_modification = Some(at(second));
            version
        };
        let mut history = keepass::db::History::default();
        for (title, second) in in_file.iter().rev() {
            history.add_entry(version(&db, title, *second)); // adds at the front
        }
        let mut entry = db.entry_mut(id).unwrap();
        entry.history = Some(history);
        entry.times.last_modification = Some(at(50));
        db
    }

    /// The titles of the one entry's old versions, as they come.
    fn history_of(db: &Database) -> Vec<String> {
        let entry = db.iter_all_entries().next().unwrap();
        let versions = entry.history.as_ref().unwrap().get_entries();
        versions.iter().map(|v| v.get_title().unwrap().to_string()).collect()
    }

    #[test]
    fn the_history_limit_drops_the_oldest_versions_whoever_wrote_the_file() {
        // KeePassXC writes the oldest first, this app did the newest first,
        // and both edited the last one.
        for in_file in [[("a", 1), ("b", 2), ("c", 3)], [("c", 3), ("b", 2), ("a", 1)], [("b", 2), ("a", 1), ("c", 3)]] {
            let dir = tempfile::tempdir().unwrap();
            let mut start = with_history(&in_file);
            start.meta.history_max_items = Some(2);
            let (mut db, mut file) = saved(dir.path(), &start);
            assert_eq!(history_of(&db), ["c", "b", "a"], "the newest first, from {in_file:?}");
            file.save(&mut db).unwrap();
            assert_eq!(history_of(&db), ["c", "b"], "from {in_file:?}");
            // As KeePass has it, which drops versions from the front.
            let raw = Database::parse(&fs::read(dir.path().join("t.kdbx")).unwrap(), key()).unwrap();
            assert_eq!(history_of(&raw), ["b", "c"], "in the file, from {in_file:?}");
        }
    }

    #[test]
    fn versions_saved_in_the_same_second_keep_their_order() {
        let dir = tempfile::tempdir().unwrap();
        let (mut db, mut file) = saved(dir.path(), &with_history(&[("a", 1), ("b", 1), ("c", 1)]));
        for _ in 0..2 {
            assert_eq!(history_of(&db), ["c", "b", "a"]);
            file.save(&mut db).unwrap();
            db = DbFile::open(&dir.path().join("t.kdbx"), key()).unwrap().0;
        }
    }

    #[test]
    fn a_file_with_its_history_in_another_order_holds_the_same_data() {
        let theirs = with_history(&[("a", 1), ("b", 2)]);
        let mut ours = theirs.clone();
        let id = ours.iter_all_entries().next().unwrap().id();
        let mut turned = keepass::db::History::default();
        for version in theirs.entry(id).unwrap().history.as_ref().unwrap().get_entries() {
            turned.add_entry(version.clone());
        }
        ours.entry_mut(id).unwrap().history = Some(turned);
        let dir = tempfile::tempdir().unwrap();
        let (ours, theirs) = (saved(dir.path(), &ours).0, saved(dir.path(), &theirs).0);
        assert!(same_content(&ours, &theirs));
    }

    #[test]
    fn files_after_a_removed_one_keep_their_data() {
        use keepass::db::Value;
        let dir = tempfile::tempdir().unwrap();
        let mut db = Database::new();
        let ids: Vec<_> = [b"one", b"two", b"six"]
            .iter()
            .map(|data| {
                let mut root = db.root_mut();
                let mut entry = root.add_entry();
                entry.add_attachment("file.bin", Value::unprotected(data.to_vec()));
                entry.id()
            })
            .collect();
        // Removing the first file from the database leaves a gap in its numbering.
        db.entry_mut(ids[0]).unwrap().remove_attachment_by_name("file.bin");
        let (reopened, _) = saved(dir.path(), &db);
        let data = |i: usize| reopened.entry(ids[i]).unwrap().attachment_by_name("file.bin").map(|a| a.data.get().clone());
        assert_eq!((data(0), data(1), data(2)), (None, Some(b"two".to_vec()), Some(b"six".to_vec())));
    }

    #[test]
    fn reload_reads_a_file_changed_elsewhere_once() {
        let dir = tempfile::tempdir().unwrap();
        let (_, mut file) = saved(dir.path(), &Database::new());
        assert!(file.reload().unwrap().is_none());
        let mut other = Database::new();
        other.root_mut().add_entry();
        other.save(&mut File::create(dir.path().join("t.kdbx")).unwrap(), key()).unwrap();
        assert_eq!(file.reload().unwrap().unwrap().num_entries(), 1);
        assert!(file.reload().unwrap().is_none());
    }

    #[test]
    fn an_unreadable_file_is_reported_and_blocks_saving() {
        let dir = tempfile::tempdir().unwrap();
        let (mut db, mut file) = saved(dir.path(), &Database::new());
        fs::write(dir.path().join("t.kdbx"), b"half-synced").unwrap();
        assert!(file.reload().unwrap_err().to_string().contains("cannot be read now"));
        assert_eq!(file.save(&mut db), Err(SaveError::Changed));
        assert_eq!(fs::read(dir.path().join("t.kdbx")).unwrap(), b"half-synced");
    }

    #[test]
    fn refuses_to_overwrite_a_file_changed_elsewhere() {
        let dir = tempfile::tempdir().unwrap();
        let (mut db, mut file) = saved(dir.path(), &Database::new());
        let mut other = Database::new();
        other.root_mut().add_entry();
        other.save(&mut File::create(dir.path().join("t.kdbx")).unwrap(), key()).unwrap();
        let theirs = fs::read(dir.path().join("t.kdbx")).unwrap();

        assert_eq!(file.save(&mut db), Err(SaveError::Changed));
        assert_eq!(fs::read(dir.path().join("t.kdbx")).unwrap(), theirs);
    }

    #[test]
    fn a_key_is_not_tried_again_on_a_copy_it_did_not_open() {
        let dir = tempfile::tempdir().unwrap();
        let (_, mut file) = saved(dir.path(), &Database::new());
        let other = DatabaseKey::new().with_password("other");
        let mut copy = Vec::new();
        let mut db = Database::new();
        db.config.version = DatabaseVersion::KDB4(1);
        db.save(&mut copy, other.clone()).unwrap();

        let since = file.snapshot();
        assert!(matches!(since.parse(&copy), Err(OpenError::OtherKey(_))));
        assert!(since.failed.contains(&key(), &hash(&copy)));
        assert!(matches!(file.snapshot().parse(&copy), Err(OpenError::OtherKey(_))));

        // A key added later is tried at once.
        file.remember_key(other.clone());
        assert!(file.snapshot().parse(&copy).is_ok());
        assert!(!since.failed.contains(&other, &hash(&copy)));
    }

    #[test]
    fn a_replaced_key_taken_again_is_tried_at_once_on_a_copy_it_was_not_followed_onto() {
        let dir = tempfile::tempdir().unwrap();
        let (mut db, mut file) = saved(dir.path(), &Database::new());
        db.meta.master_key_changed = Some(keepass::db::Times::now());
        file.save_with_key(&mut db, DatabaseKey::new().with_password("new")).unwrap();
        // A copy on the old key that says it changed to it later is not followed.
        let mut theirs = db.clone();
        theirs.meta.master_key_changed = Some(keepass::db::Times::now() + chrono::Duration::days(1));
        let mut copy = Vec::new();
        theirs.save(&mut copy, key()).unwrap();
        assert!(matches!(file.snapshot().parse(&copy), Err(OpenError::OtherKey(_))));

        // Changed back to the old key here, the file reads that copy as on its own key.
        file.save_with_key(&mut db, key()).unwrap();
        assert!(matches!(file.snapshot().parse(&copy), Ok((_, KeyChange::Same))));
    }

    #[test]
    fn a_replaced_key_given_is_followed_whatever_a_sync_from_before_kept() {
        let dir = tempfile::tempdir().unwrap();
        let (mut db, mut file) = saved(dir.path(), &Database::new());
        db.meta.master_key_changed = Some(keepass::db::Times::now());
        file.save_with_key(&mut db, DatabaseKey::new().with_password("new")).unwrap();
        // Another device changed back to the old key later.
        let mut theirs = db.clone();
        theirs.meta.master_key_changed = Some(keepass::db::Times::now() + chrono::Duration::days(1));
        let mut copy = Vec::new();
        theirs.save(&mut copy, key()).unwrap();

        // A sync that took its snapshot before the user gave the old key does
        // not follow the copy, and keeps that, after the key was given.
        let before = file.snapshot();
        file.remember_key(key());
        assert!(matches!(before.parse(&copy), Err(OpenError::OtherKey(_))));
        assert!(matches!(file.snapshot().parse(&copy), Ok((_, KeyChange::Newer(k))) if k == key()));

        // Let go of (its first try failed, say) and given again, it still opens the copy.
        file.forget_key(&key());
        assert!(matches!(file.snapshot().parse(&copy), Err(OpenError::OtherKey(_))));
        file.remember_key(key());
        assert!(matches!(file.snapshot().parse(&copy), Ok((_, KeyChange::Newer(k))) if k == key()));
    }

    #[test]
    fn a_file_saved_with_its_own_key_is_moved_off_no_key() {
        let dir = tempfile::tempdir().unwrap();
        let (mut db, mut file) = saved(dir.path(), &Database::new());
        file.save_with_key(&mut db, key()).unwrap();
        assert!(file.replaced.is_empty());
        assert_eq!(file.snapshot().keys.len(), 1);
    }

    #[test]
    fn a_copy_asking_for_too_costly_a_key_derivation_is_refused_before_any_key_is_tried() {
        let dir = tempfile::tempdir().unwrap();
        let (_, file) = saved(dir.path(), &Database::new());
        let costly = crate::encryption::tests::too_costly(&fs::read(dir.path().join("t.kdbx")).unwrap());
        let since = file.snapshot();
        assert_eq!(since.parse(&costly).err(), Some(OpenError::TooCostly));
        assert!(!since.failed.contains(&key(), &hash(&costly)), "no key was tried");

        fs::write(dir.path().join("t.kdbx"), &costly).unwrap();
        assert_eq!(DbFile::open(&dir.path().join("t.kdbx"), key()).err().unwrap(), OpenError::TooCostly);
    }

    #[test]
    fn reports_a_wrong_password() {
        let dir = tempfile::tempdir().unwrap();
        saved(dir.path(), &Database::new());
        let wrong = DbFile::open(&dir.path().join("t.kdbx"), DatabaseKey::new().with_password("nope"));
        assert_eq!(wrong.err().unwrap(), OpenError::WrongKey);
    }
}
