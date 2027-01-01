//! The unlocked database. Everything decrypted stays here: the frontend gets
//! summaries without secrets, a secret only when asked for one field, and a
//! whole entry only while it is being edited.

use crate::dbfile::{same_content, DbFile, KeyChange, OpenError, Read, SaveError, Snapshot};
use crate::edit::{self, EntryData, Taking, NOT_FOUND};
use crate::identity::Identity;
use crate::sync::Outcome;
use crate::{autotype, browser, encryption, icons, otp};
use chrono::NaiveDateTime;
use keepass::db::{fields, EntryId, EntryRef, GroupId, Value};
use keepass::Database;
/// A database's key, as [key] and [key_reading] make it.
pub use keepass::DatabaseKey;
use serde::Serialize;
use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::fs::File;
use std::path::Path;
use uuid::Uuid;
use zeroize::Zeroizing;

// Each feature of the open database has a file: its methods of `Vault`, the
// types only it uses, and its tests.
mod cards;
mod editing;
mod extension;
mod logins;
mod passkeys;
mod reading;
mod typing;

pub use cards::{CardChoice, CardSaveChoice, TypedCard};
pub use logins::{LoginError, LoginPlace, APP_CERTIFICATE, CANDIDATES, UNCONFIRMED};

/// An entry offered to a site or app: for its passkey, or its login.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct EntryChoice {
    /// The entry's id.
    pub id: String,
    pub title: String,
    pub username: String,
}

impl EntryChoice {
    fn of(entry: &EntryRef<'_>, username: Option<&str>) -> EntryChoice {
        EntryChoice {
            id: entry.id().uuid().to_string(),
            title: entry.get(fields::TITLE).unwrap_or_default().to_string(),
            username: username.unwrap_or_default().to_string(),
        }
    }
}

/// Two versions of the database neither of which has anything for the other
/// ([Vault::tie]).
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Tie {
    /// They hold the same data.
    Same,
    /// They differ in something no time tells the newer version of (an icon
    /// no entry uses, say, or edits made within the same second).
    Undecided,
}

pub struct Vault {
    db: Database,
    /// The file it came from; `None` only in tests that never save.
    file: Option<DbFile>,
    /// `db` holds changes the file lacks (kept from an older file that was
    /// read back); the next [Vault::change] writes them even if it changes nothing.
    unsaved: bool,
}

/// What the list shows about an entry. No password, no protected field.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct EntrySummary {
    pub id: String,
    pub title: String,
    pub username: String,
    pub url: String,
    /// The site the entry's URL points to, for its icon.
    pub host: Option<String>,
    /// The URL opens in the browser ([icons::link]).
    pub link: bool,
    /// Group names from the top, without the root group.
    pub group: Vec<String>,
    pub tags: Vec<String>,
    pub notes: String,
    /// Key into [Listing::custom_icons] when the entry has its own icon.
    pub custom_icon: Option<String>,
    /// The KeePass standard icon chosen for it (not the default key, 0).
    pub icon: Option<usize>,
    pub has_password: bool,
    /// Where the entry is: in use, a template, or in the recycle bin.
    pub kind: Kind,
    /// It has a TOTP secret.
    pub otp: bool,
    /// It has a passkey KeePassXC stored.
    pub passkey: bool,
    /// When it expires (UTC, RFC 3339), if it does.
    pub expires: Option<String>,
    /// When it was last changed (UTC, RFC 3339), if the file says; the
    /// entry view shows it and the list sorts by it (#390).
    pub modified: Option<String>,
}

/// Where an entry is, for the sidebar's groups.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Kind {
    Entry,
    Template,
    /// In the recycle bin (a template there too).
    Trash,
}

/// An additional attribute. A protected one comes without its value.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Field {
    pub name: String,
    pub value: Option<String>,
    pub protected: bool,
    /// A further URL (`KP2A_URL_n`) that opens in the browser (#254).
    pub link: bool,
}

/// A file attached to an entry: its name and size, never its content.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Attachment {
    pub name: String,
    pub size: usize,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct EntryDetail {
    #[serde(flatten)]
    pub summary: EntrySummary,
    pub fields: Vec<Field>,
    pub attachments: Vec<Attachment>,
    /// How many older versions its history keeps.
    pub versions: usize,
}

/// The kept entry as a merge would leave it, shown before it is done: as the
/// entry view shows it (secrets masked), with what it gets marked.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MergePreview {
    pub entry: EntryDetail,
    pub added: crate::similar::Added,
    /// The entries whose passkey it does not get: it has another one.
    pub passkeys_left: Vec<String>,
}

/// An older version of an entry, as its history lists it.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Version {
    /// When it was saved (UTC, RFC 3339).
    pub modified: Option<String>,
    /// What changed from it to the next newer version: names, never values.
    pub changed: Vec<String>,
}

/// An older version shown read only, with how it differs from the entry now.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct VersionDetail {
    #[serde(flatten)]
    pub detail: EntryDetail,
    pub differs: Vec<Difference>,
}

/// A field whose value in a version is not the entry's current one.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Difference {
    pub name: String,
    /// The current value, when it is not a secret (and the entry has the field).
    pub current: Option<String>,
    /// The current value is a secret: the window only says it differs.
    pub protected: bool,
}

/// An entry the editor saved, and the listing after it.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Saved {
    pub id: String,
    pub listing: Listing,
    /// Fields another device also changed; this edit replaced them.
    pub conflicts: Vec<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Listing {
    pub entries: Vec<EntrySummary>,
    /// The database's own icons used by the entries, as `data:` URLs.
    pub custom_icons: BTreeMap<String, String>,
    /// The name, description and default user name the file keeps.
    pub database: DatabaseSettings,
    /// How many entries are in the groups older imports made ([crate::cxf::tidy]).
    pub in_import_groups: usize,
}

/// The settings kept in the database file itself (see [edit::Setting]);
/// empty when the file has none.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DatabaseSettings {
    pub name: String,
    pub description: String,
    pub default_username: String,
    /// Old versions kept per entry; -1 for no limit.
    pub history_max_items: isize,
    /// Bytes of old versions kept per entry; -1 for no limit.
    pub history_max_size: isize,
    /// The cipher and key derivation, from the file's header.
    pub encryption: encryption::Encryption,
}

impl Vault {
    /// Opens a KDBX file with a password, a key file, or both.
    pub fn open(path: &Path, password: Option<&str>, key_file: Option<&Path>) -> Result<Vault, OpenError> {
        Self::open_with_key(path, key(password, key_file)?)
    }

    /// [Vault::open_with_key] for the current database in `store`: when its
    /// copy here does not open with `key` and it is synced, the key is tried
    /// on the remote file, which another device may have moved to a new key
    /// while this one was locked (#203; [crate::sync::take_remote_with_key]).
    pub fn open_current(store: &crate::store::Store, path: &Path, key: DatabaseKey) -> Result<Vault, OpenError> {
        match Self::open_with_key(path, key.clone()) {
            Err(OpenError::WrongKey) => match crate::sync::take_remote_with_key(store, path, &key)? {
                crate::sync::RemoteKey::Taken => Self::open_with_key(path, key),
                crate::sync::RemoteKey::NotThere => Err(OpenError::WrongKey),
            },
            opened => opened,
        }
        .inspect(|vault| crate::sync::remember_identity(store, path, &vault.identity()))
    }

    /// [Vault::open] with the key already made ([key_reading]).
    pub fn open_with_key(path: &Path, key: DatabaseKey) -> Result<Vault, OpenError> {
        let (db, file) = DbFile::open(path, key)?;
        Ok(Vault { db, file: Some(file), unsaved: false })
    }

    /// Creates a new database, holding only the starter templates, at `path`
    /// (never over a file already there): KDBX 4 with AES-256 and Argon2id, as
    /// KeePassXC makes them, the recycle bin on, the root group named `name`.
    pub fn create(path: &Path, name: &str, password: Option<&str>, key_file: Option<&Path>) -> Result<(), String> {
        if password.is_none() && key_file.is_none() {
            return Err("A database needs a master password, a key file, or both".into());
        }
        if path.exists() {
            return Err(format!("{} is already there: choose another name", path.display()));
        }
        let key = key(password, key_file)?;
        let mut db = Database::with_config(new_database_config());
        db.meta.database_name = Some(name.to_string());
        db.meta.recyclebin_enabled = Some(true);
        db.meta.history_max_items = Some(10);
        db.root_mut().name = name.to_string();
        edit::add_starter_templates(&mut db)?;
        let mut bytes = Vec::new();
        db.save(&mut bytes, key.clone()).map_err(|e| format!("Cannot write the database: {e}"))?;
        Database::parse(&bytes, key).map_err(|e| format!("The new database did not open again ({e})"))?;
        crate::store::write_atomically(path, &bytes).map_err(|e| format!("Cannot write {}: {e}", path.display()))
    }

    #[cfg(test)]
    pub fn from_database(db: Database) -> Vault {
        Vault { db, file: None, unsaved: false }
    }

    /// All entries the user works with: not in the recycle bin, not templates.
    fn visible_entries(&self) -> impl Iterator<Item = EntryRef<'_>> {
        let hidden = self.hidden_groups();
        self.db.iter_all_entries().filter(move |e| !is_in(e, &hidden))
    }

    fn hidden_groups(&self) -> HashSet<GroupId> {
        edit::hidden_groups(&self.db)
    }

    /// The settings kept in the database file, empty where it has none.
    pub fn settings(&self) -> DatabaseSettings {
        let meta = &self.db.meta;
        let or_empty = |value: &Option<String>| value.clone().unwrap_or_default();
        let (max_items, max_size) = edit::history_limits(meta);
        DatabaseSettings {
            name: or_empty(&meta.database_name),
            description: or_empty(&meta.database_description),
            default_username: or_empty(&meta.default_username),
            history_max_items: as_stored(max_items),
            history_max_size: as_stored(max_size),
            encryption: encryption::of(&self.db.config),
        }
    }

    /// Saves the database with another cipher and / or key derivation, as a
    /// change on the file as it is now.
    pub fn set_encryption(&mut self, wanted: &encryption::Encryption) -> Result<(), String> {
        self.change(|db, _| encryption::change(db, wanted))
    }

    /// Saves the database with a new master password and / or key file (at
    /// least one of them), once the current ones (`current`) proved right, as
    /// a change on the file as it is now; the time of the change is kept in the
    /// file (KeePass's `MasterKeyChanged`).
    pub fn change_key(&mut self, current: (Option<&str>, Option<&Path>), password: Option<&str>, key_file: Option<&Path>) -> Result<(), String> {
        let current = key(current.0, current.1)?;
        let new = if password.is_none() && key_file.is_none() { None } else { Some(key(password, key_file)?) };
        self.change_key_to(&current, new)
    }

    /// [Vault::change_key] with the keys made already (a key file read from a
    /// document, say); `new` is none when it would have neither a master
    /// password nor a key file.
    pub fn change_key_to(&mut self, current: &DatabaseKey, new: Option<DatabaseKey>) -> Result<(), String> {
        if !self.file()?.has_key(current) {
            return Err("The current master password is not right".into());
        }
        let new = new.ok_or("A database needs a master password, a key file, or both")?;
        self.save_change(Some(&new), |db, _| {
            db.meta.master_key_changed = Some(keepass::db::Times::now());
            Ok(())
        })
        .map_err(|e| e.to_string())
    }

    /// How many old versions these history limits would remove.
    pub fn versions_over_limits(&self, max_items: isize, max_size: isize) -> usize {
        edit::versions_over_limits(&self.db, max_items, max_size)
    }

    /// Sets the history limits and saves the file, every entry's history
    /// trimmed to them.
    pub fn set_history_limits(&mut self, max_items: isize, max_size: isize) -> Result<(), String> {
        // What the lists offer (no history at all, but some room for it), or
        // what the file has already: another client may have set it.
        let (items_now, size_now) = edit::history_limits(&self.db.meta);
        let items_ok = (0..=100).contains(&max_items) || max_items == as_stored(items_now);
        let size_ok = (1 << 20..=64 << 20).contains(&max_size) || max_size == as_stored(size_now);
        if !items_ok || !size_ok {
            return Err("Not a history limit".into());
        }
        self.change(|db, _| {
            edit::set_history_limits(db, max_items, max_size);
            Ok(())
        })
    }

    /// Changes a setting kept in the database file and saves the file.
    pub fn set_setting(&mut self, setting: edit::Setting, value: &str) -> Result<(), String> {
        self.change(|db, _| {
            edit::set_setting(db, setting, value);
            Ok(())
        })
    }

    /// An entry by id, to show or copy from: templates and the recycle bin's too.
    fn entry(&self, id: &str) -> Option<EntryRef<'_>> {
        self.db.entry(parse_id(id).ok()?)
    }

    /// The file as it is now, if it changed on disk since it was last read or
    /// written: it becomes the database, and the ids of the entries that
    /// differ are returned (added, changed, moved or gone).
    pub fn reload(&mut self) -> Result<Option<Vec<String>>, OpenError> {
        let Some(since) = self.snapshot() else { return Ok(None) };
        Ok(since.read_changed()?.and_then(|read| self.adopt(&since, read)))
    }

    /// For reading the file again without holding the vault: see [Vault::adopt].
    pub fn snapshot(&self) -> Option<Snapshot> {
        self.file.as_ref().map(DbFile::snapshot)
    }

    /// Takes a changed file read since `since`, keeping this device's changes
    /// it lacks (an older file came back); those are written by the next
    /// change or [Vault::save_pending]. Returns the ids of the entries that
    /// differ from before, or `None` when the file was read or written since.
    /// A file on another key (see [KeyChange]) takes that key, or is written
    /// again with this one.
    pub fn adopt(&mut self, since: &Snapshot, read: Read) -> Option<Vec<String>> {
        let (mut db, older_key) = self.file.as_mut()?.adopt(since, read)?;
        if edit::keep_ours(&mut db, &self.db, Taking::Adopted, older_key) {
            self.unsaved = true;
        }
        let changed = changed_entries(&self.db, &db);
        self.db = db;
        Some(changed)
    }

    /// Takes the remote file `theirs` (opened from `raw`). With `merge` —
    /// this device has changes since the last sync — they are merged into it
    /// and saved ([Outcome::Merged]: the working copy then has what the remote
    /// file lacks); otherwise it replaces the working copy byte for byte
    /// ([Outcome::Downloaded]). Either carries the entries that differ from
    /// before. `None` when the working copy was written since `since`.
    /// A remote file on another key (see [KeyChange]) is never taken byte for
    /// byte: it is written with the key that goes on.
    pub fn take_remote(
        &mut self,
        since: &Snapshot,
        mut theirs: Database,
        key_change: KeyChange,
        raw: &[u8],
        merge: bool,
    ) -> Result<Option<Outcome>, String> {
        if !self.file_mut()?.is_at(since) {
            return Ok(None);
        }
        // A copy on an older key comes from before this device's change of key:
        // it is merged like an older file coming back, whatever changed here.
        let older = key_change.is_older();
        let kept_ours = (merge || older) && edit::keep_ours(&mut theirs, &self.db, Taking::Merged, older);
        // Not the remote file byte for byte: what goes up replaces it, so it is kept first.
        let rewritten = match self.file_mut()?.save_copy(&mut theirs, raw, key_change, kept_ours) {
            Ok(rewritten) => rewritten,
            Err(SaveError::Changed) => return Ok(None),
            Err(SaveError::Failed(message)) => return Err(message),
        };
        let changed = changed_entries(&self.db, &theirs);
        self.db = theirs;
        self.unsaved = false;
        Ok(Some(if rewritten { Outcome::Merged(changed) } else { Outcome::Downloaded(changed) }))
    }

    /// How this database compares with the remote file `theirs`, on the same
    /// key, when neither has anything a merge would give the other: which of
    /// the two files stays is then the caller's choice, the same on every
    /// device. `None` when they are to be merged or taken, or the working copy
    /// is not this database (written since `since`, or with changes to write).
    /// `both_changed`: this device changed its file since the last sync too.
    pub fn tie(&self, since: &Snapshot, theirs: &Database, both_changed: bool) -> Option<Tie> {
        if self.unsaved || !self.file.as_ref()?.is_at(since) {
            return None;
        }
        if same_content(theirs, &self.db) {
            return Some(Tie::Same);
        }
        // Only there: a change no time tells of is simply taken.
        if !both_changed {
            return None;
        }
        let mut ours = self.db.clone();
        if encryption::undecided(theirs, &ours) {
            ours.config = theirs.config.clone();
        }
        let adds_nothing = |from: &Database, to: &Database| {
            let mut merged = to.clone();
            edit::keep_ours(&mut merged, from, Taking::Merged, false);
            edit::trim_all_history(&mut merged); // as saving does
            same_content(&merged, to)
        };
        (adds_nothing(&ours, theirs) && adds_nothing(theirs, &ours)).then_some(Tie::Undecided)
    }

    /// The ids this database goes by.
    pub fn identity(&self) -> Identity {
        Identity::of(&self.db)
    }

    /// How many entries it has, and when anything in it was last changed.
    pub fn size_and_age(&self) -> (usize, Option<NaiveDateTime>) {
        (self.db.iter_all_entries().count(), edit::newest_change(&self.db))
    }

    /// Merges `theirs`, another database, into this one, which keeps its key
    /// and encryption. When `theirs` was on a key of its own (`their_key`),
    /// the key counts as changed now: for a device that still has the other
    /// database, it is. Its file opens with that key until it is written with
    /// this one's, but never moves this database onto it.
    pub fn merge_database(&mut self, theirs: &Database, their_key: &DatabaseKey) -> Result<(), String> {
        let same_key = self.uses_key(their_key)?;
        self.change(|db, _| {
            let mut merged = theirs.clone();
            edit::keep_ours(&mut merged, db, Taking::Merged, true);
            if !same_key {
                merged.meta.master_key_changed = theirs.meta.master_key_changed.max(Some(keepass::db::Times::now()));
            }
            *db = merged;
            Ok(())
        })?;
        self.file_mut()?.keep_as_replaced(their_key.clone());
        Ok(())
    }

    /// The database is the file `raw` from now on, another one that `key`
    /// opens. Changes not written yet are to be saved before.
    pub fn replace_with(&mut self, raw: &[u8], key: DatabaseKey) -> Result<(), String> {
        self.db = self.file_mut()?.replace_with(raw, key).map_err(|e| match e {
            SaveError::Changed => "The database file changed meanwhile; try again".into(),
            SaveError::Failed(message) => message,
        })?;
        self.unsaved = false;
        Ok(())
    }

    fn file(&self) -> Result<&DbFile, String> {
        self.file.as_ref().ok_or_else(|| "This database cannot be saved".into())
    }

    fn file_mut(&mut self) -> Result<&mut DbFile, String> {
        self.file.as_mut().ok_or_else(|| "This database cannot be saved".into())
    }

    /// Keeps a key the user gave for a copy that opened with no key known
    /// (another device changed it), to try on the next read of that copy.
    pub fn remember_key(&mut self, key: DatabaseKey) -> Result<(), String> {
        self.file_mut()?.remember_key(key);
        Ok(())
    }

    /// Lets go of a key [Vault::remember_key] kept, when it opened nothing.
    pub fn forget_key(&mut self, key: &DatabaseKey) -> Result<(), String> {
        self.file_mut()?.forget_key(key);
        Ok(())
    }

    /// True when the file is written with `key`.
    pub fn uses_key(&self, key: &DatabaseKey) -> Result<bool, String> {
        Ok(self.file()?.has_key(key))
    }

    /// True when the database holds changes its file lacks (kept from an
    /// older file, not written yet).
    pub fn has_unsaved(&self) -> bool {
        self.unsaved
    }

    /// Writes changes kept from an older file, if any. The file may have been
    /// replaced again meanwhile, on another key: [OpenError::OtherKey].
    pub fn save_pending(&mut self) -> Result<(), OpenError> {
        if self.unsaved {
            self.save_change(None, |_, _| Ok(()))?;
        }
        Ok(())
    }

    /// Makes a change and saves it. The change is made on the file as it is
    /// now — reloaded first, and again if it changes while saving — so a
    /// change from another device is kept, and where both touched an entry
    /// this newer one wins with the other version in the entry's history.
    /// An untouched database does not rewrite the file (and wake the sync
    /// client). Nothing changes when saving fails.
    fn change<R>(&mut self, change: impl Fn(&mut Database, &HashSet<GroupId>) -> Result<R, String>) -> Result<R, String> {
        // A command only shows why: a file on another key is not told apart.
        self.save_change(None, change).map_err(|e| e.to_string())
    }

    /// [Vault::change], the file written with `key` from now on when one is
    /// given, telling a file on another key apart.
    fn save_change<R>(
        &mut self,
        key: Option<&DatabaseKey>,
        change: impl Fn(&mut Database, &HashSet<GroupId>) -> Result<R, String>,
    ) -> Result<R, OpenError> {
        const ATTEMPTS: usize = 3;
        for _ in 0..ATTEMPTS {
            self.reload()?;
            let mut db = self.db.clone();
            let result = change(&mut db, &self.hidden_groups())?;
            if db == self.db && !self.unsaved && key.is_none() {
                return Ok(result);
            }
            let file = self.file_mut()?;
            let saved = match key {
                Some(key) => file.save_with_key(&mut db, key.clone()),
                None => file.save(&mut db),
            };
            match saved {
                Ok(()) => {
                    self.db = db;
                    self.unsaved = false;
                    return Ok(result);
                }
                Err(SaveError::Changed) => continue,
                Err(SaveError::Failed(message)) => return Err(message.into()),
            }
        }
        Err(String::from("The database file keeps changing on disk; try again in a moment").into())
    }
}

/// In the templates' group: not in the trash, a template.
fn is_template(entry: &EntryRef<'_>) -> bool {
    in_group(entry, entry.database().meta.entry_templates_group)
}

/// A template in the recycle bin is in the trash.
fn kind(entry: &EntryRef<'_>) -> Kind {
    if in_group(entry, entry.database().meta.recyclebin_uuid) {
        Kind::Trash
    } else if is_template(entry) {
        Kind::Template
    } else {
        Kind::Entry
    }
}

/// True when the entry sits in `group` (if the database has one), at any depth.
fn in_group(entry: &EntryRef<'_>, group: Option<Uuid>) -> bool {
    group.is_some_and(|g| is_in(entry, &HashSet::from([GroupId::from(g)])))
}

/// `others` that can be merged into `keep`: entries in use (not in the
/// recycle bin, not templates), as `keep` must be.
fn mergeable(db: &Database, keep: EntryId, others: &[EntryId]) -> Result<Vec<EntryId>, String> {
    let usable = |id: &EntryId| db.entry(*id).is_some_and(|e| kind(&e) == Kind::Entry);
    if !usable(&keep) {
        return Err(NOT_FOUND.into());
    }
    Ok(others.iter().copied().filter(usable).collect())
}

fn parse_id(id: &str) -> Result<EntryId, String> {
    Uuid::parse_str(id).map(EntryId::from).map_err(|_| NOT_FOUND.into())
}

fn parse_ids(ids: &[String]) -> Result<Vec<EntryId>, String> {
    ids.iter().map(|id| parse_id(id)).collect()
}

/// The ids of entries that differ between two versions of the database.
fn changed_entries(old: &Database, new: &Database) -> Vec<String> {
    let ids: HashSet<EntryId> = old.iter_all_entries().chain(new.iter_all_entries()).map(|e| e.id()).collect();
    let mut changed: Vec<String> = ids
        .into_iter()
        .filter(|&id| match (old.entry(id), new.entry(id)) {
            (Some(a), Some(b)) => *a != *b,
            (None, None) => false,
            _ => true,
        })
        .map(|id| id.uuid().to_string())
        .collect();
    changed.sort();
    changed
}

/// The entry's URL or a further one, as Keepass2Android keeps them (`KP2A_URL_n`).
pub(crate) fn holds_url(name: &str) -> bool {
    name == fields::URL || name.starts_with(crate::cxf::MORE_URLS)
}

/// What the entry view shows of an entry or of one of its versions.
fn detail_of(entry: &EntryRef<'_>) -> EntryDetail {
    // Everything the summary does not carry, except the password (which has its own row).
    let mut fields: Vec<Field> = entry
        .fields
        .iter()
        .filter(|(name, value)| !in_summary(name, value) && name.as_str() != fields::PASSWORD)
        .map(|(name, value)| {
            let secret = is_secret(name, value);
            let link = !secret && holds_url(name) && icons::link(value.get()).is_some();
            Field { name: name.clone(), protected: secret, value: (!secret).then(|| value.get().clone()), link }
        })
        .collect();
    fields.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()));
    let mut attachments: Vec<Attachment> =
        entry.attachments_named().map(|(name, a)| Attachment { name: name.to_string(), size: a.data.get().len() }).collect();
    attachments.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()));
    EntryDetail { summary: summary(entry), fields, attachments, versions: versions_of(entry) }
}

/// A history limit as the window and the file write it: -1 for no limit.
fn as_stored(limit: Option<usize>) -> isize {
    limit.map_or(-1, |n| n as isize)
}

fn versions_of(entry: &EntryRef<'_>) -> usize {
    edit::history_count(entry)
}

/// What changed from `old` to `new`, by name: the standard fields first, then
/// the others, the tags, the icon, the expiry and the files.
fn changes(old: &EntryRef<'_>, new: &EntryRef<'_>) -> Vec<String> {
    const STANDARD: [(&str, &str); 6] = [
        (fields::TITLE, "Title"),
        (fields::USERNAME, "User name"),
        (fields::PASSWORD, "Password"),
        (fields::URL, "URL"),
        (fields::NOTES, "Notes"),
        (fields::OTP, "TOTP"),
    ];
    let differs = |name: &str| old.fields.get(name) != new.fields.get(name);
    let mut changed: Vec<String> = STANDARD.iter().filter(|(name, _)| differs(name)).map(|(_, label)| label.to_string()).collect();
    let others: BTreeSet<&String> =
        old.fields.keys().chain(new.fields.keys()).filter(|name| !STANDARD.iter().any(|(s, _)| s == name)).collect();
    let mut others: Vec<&String> = others.into_iter().filter(|name| differs(name)).collect();
    others.sort_by_key(|name| name.to_lowercase());
    changed.extend(others.into_iter().cloned());
    let files = |e: &EntryRef<'_>| {
        let mut all: Vec<(String, Zeroizing<Vec<u8>>)> =
            e.attachments_named().map(|(n, a)| (n.to_string(), Zeroizing::new(a.data.get().clone()))).collect();
        all.sort_by(|a, b| a.0.cmp(&b.0));
        all
    };
    let more = [
        (old.tags != new.tags, "Tags"),
        (old.icon() != new.icon(), "Icon"),
        (edit::expiry_of(&old.times) != edit::expiry_of(&new.times), "Expires"),
        (old.autotype != new.autotype, "Auto-Type"),
        (files(old) != files(new), "Files"),
    ];
    changed.extend(more.into_iter().filter(|(differ, _)| *differ).map(|(_, label)| label.to_string()));
    changed
}

/// Group names from the top, without the root group.
fn group_path(entry: &EntryRef<'_>) -> Vec<String> {
    edit::path_of(entry.database(), entry.parent().id())
}

/// True when the entry sits in one of `groups`, at any depth.
fn is_in(entry: &EntryRef<'_>, groups: &HashSet<GroupId>) -> bool {
    edit::ancestors(entry.database(), entry.parent().id()).iter().any(|g| groups.contains(g))
}

/// Values that only leave the backend on request: protected fields, and TOTP
/// secrets even when a client stored them unprotected (KeePassXC's `otp`,
/// KeePass's `TimeOtp-Secret*` / `HmacOtp-Secret*`, KeeTrayTOTP's `TOTP Seed`).
fn is_secret(name: &str, value: &Value<String>) -> bool {
    value.is_protected()
        || name == fields::OTP
        || name == "TOTP Seed"
        || name.starts_with("TimeOtp-Secret")
        || name.starts_with("HmacOtp-Secret")
}

/// The one rule for what the summary carries: a standard field that is not a
/// secret. Everything else is listed in the detail, masked if secret.
fn in_summary(name: &str, value: &Value<String>) -> bool {
    fields::KNOWN_FIELDS.contains(&name) && !is_secret(name, value)
}

fn summary(e: &EntryRef<'_>) -> EntrySummary {
    let text = |name: &str| match e.fields.get(name) {
        Some(value) if in_summary(name, value) => value.get().clone(),
        _ => String::new(),
    };
    let url = text(fields::URL);
    let group = group_path(e);
    EntrySummary {
        id: e.id().uuid().to_string(),
        title: text(fields::TITLE),
        username: text(fields::USERNAME),
        host: icons::host_of(&url),
        link: icons::link(&url).is_some(),
        url,
        group,
        tags: e.tags.clone(),
        notes: text(fields::NOTES),
        custom_icon: e.custom_icon().map(|icon| icon.id().to_string()),
        icon: match e.icon() {
            Some(keepass::db::Icon::BuiltIn(id)) if *id != 0 => Some(*id),
            _ => None,
        },
        has_password: e.get_password().is_some_and(|p| !p.is_empty()),
        kind: kind(e),
        otp: otp::has(&e.fields),
        passkey: e.fields.keys().any(|name| name.starts_with(edit::passkey::PREFIX)),
        expires: edit::expiry_of(&e.times),
        modified: e.times.last_modification.map(edit::time_text),
    }
}

/// The key from a master password, a key file, or both.
pub fn key(password: Option<&str>, key_file: Option<&Path>) -> Result<DatabaseKey, String> {
    match key_file {
        Some(path) => {
            let mut file = File::open(path).map_err(|e| format!("Cannot read the key file: {e}"))?;
            key_reading(password, Some(&mut file))
        }
        None => key_reading(password, None),
    }
}

/// [key] with the key file's content read from `key_file` (on a phone, a
/// document read into memory rather than a path).
pub fn key_reading(password: Option<&str>, key_file: Option<&mut dyn std::io::Read>) -> Result<DatabaseKey, String> {
    let mut key = DatabaseKey::new();
    if let Some(password) = password {
        key = key.with_password(password);
    }
    if let Some(key_file) = key_file {
        key = key.with_keyfile(key_file).map_err(|e| format!("Cannot read the key file: {e}"))?;
    }
    Ok(key)
}

/// Makes a new key file at `path` (never over a file already there): 32
/// random bytes in KeePass's XML key file, version 2.0, which KeePassXC and
/// Keepass2Android read too.
pub fn create_key_file(path: &Path) -> Result<(), String> {
    let xml = new_key_file()?;
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(path)
        .map_err(|e| format!("Cannot make {}: {e}", path.display()))?;
    std::io::Write::write_all(&mut file, xml.as_bytes()).map_err(|e| format!("Cannot write {}: {e}", path.display()))
}

/// A new key file's content, as [create_key_file] writes it (for a file the
/// app reaches otherwise, such as an Android document).
pub fn new_key_file() -> Result<Zeroizing<String>, String> {
    let mut data = Zeroizing::new([0u8; 32]);
    getrandom::fill(data.as_mut()).map_err(|e| format!("Cannot make a key: {e}"))?;
    Ok(key_file_xml(&data))
}

/// KeePass's XML key file, version 2.0: the key in hex, in groups of four
/// bytes, two lines of four, and the first four bytes of its SHA-256 to check
/// it. Written straight into memory that is wiped: the hex is the key.
fn key_file_xml(data: &[u8; 32]) -> Zeroizing<String> {
    use sha2::Digest;
    use std::fmt::Write;
    // The hash checks the key, it does not reveal it.
    let hash = crate::dbfile::hex(&sha2::Sha256::digest(data)[..4]).to_uppercase();
    let mut xml = Zeroizing::new(String::with_capacity(400));
    xml.push_str("<?xml version=\"1.0\" encoding=\"utf-8\"?>\r\n<KeyFile>\r\n\t<Meta>\r\n\t\t<Version>2.0</Version>\r\n\t</Meta>\r\n\t<Key>\r\n");
    let _ = write!(xml, "\t\t<Data Hash=\"{hash}\">");
    for (i, byte) in data.iter().enumerate() {
        if i % 16 == 0 {
            xml.push_str("\r\n\t\t\t");
        } else if i % 4 == 0 {
            xml.push(' ');
        }
        let _ = write!(xml, "{byte:02X}");
    }
    xml.push_str("\r\n\t\t</Data>\r\n\t</Key>\r\n</KeyFile>\r\n");
    xml
}

/// How [Vault::create] encrypts.
#[cfg(not(test))]
const NEW_ENCRYPTION: encryption::Encryption = encryption::DEFAULT;
/// Cheap in this crate's tests: they make, open and save many databases, and
/// the default's 64 MiB of Argon2 each time took most of their time. The app's
/// own value is checked in tests/new_database.rs, which is built without it.
#[cfg(test)]
const NEW_ENCRYPTION: encryption::Encryption = encryption::Encryption { iterations: 2, memory: 1 << 20, ..encryption::DEFAULT };

/// What a new database is made with: KDBX 4.1, ChaCha20 for protected
/// values, and [NEW_ENCRYPTION].
fn new_database_config() -> keepass::config::DatabaseConfig {
    use keepass::config::{DatabaseConfig, DatabaseVersion};
    let mut config = DatabaseConfig::default();
    config.version = DatabaseVersion::KDB4(1);
    encryption::apply(&mut config, &NEW_ENCRYPTION).expect("the defaults are within bounds");
    config
}

#[cfg(test)]
pub mod tests {
    use super::*;

    /// A custom data item holding `value`, with no time, as KeePassXC writes it.
    pub(super) fn mark(value: &str) -> keepass::db::CustomDataItem {
        keepass::db::CustomDataItem { value: Some(keepass::db::CustomDataValue::String(value.into())), last_modification_time: None }
    }

    /// A small database like the ones `sic2kdbx` writes.
    pub fn sample() -> Database {
        let mut db = Database::new();
        let mut root = db.root_mut();
        let mut work = root.add_group();
        work.name = "Work".into();
        work.add_entry().edit(|e| {
            e.set_unprotected(fields::TITLE, "Mail");
            e.set_unprotected(fields::USERNAME, "me@example.com");
            e.set_protected(fields::PASSWORD, "s3cret");
            e.set_unprotected(fields::URL, "example.com/login");
            e.set_unprotected(fields::NOTES, "work mail");
            e.set_unprotected("Recovery phone", "+0 000");
            e.set("PIN", Value::protected("pin-1234".to_string()));
            e.tags.push("Favorite".into());
        });
        root.add_entry().edit(|e| {
            e.set_unprotected(fields::TITLE, "alpha router");
            e.set_unprotected(fields::URL, "router");
        });
        let mut trash = root.add_group();
        trash.name = "Recycle Bin".into();
        let trash_id = trash.id();
        trash.add_entry().edit(|e| e.set_unprotected(fields::TITLE, "Deleted"));
        db.meta.recyclebin_uuid = Some(trash_id.uuid());
        db
    }

    /// The listed entries in use: not templates, not in the recycle bin.
    pub fn in_use(vault: &Vault) -> Vec<EntrySummary> {
        vault.listing().entries.into_iter().filter(|e| e.kind == Kind::Entry).collect()
    }

    pub(super) fn kind_of(vault: &Vault, id: &str) -> Option<Kind> {
        vault.listing().entries.into_iter().find(|e| e.id == id).map(|e| e.kind)
    }

    #[test]
    fn opens_a_saved_file_and_reports_a_wrong_password() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("t.kdbx");
        sample().save(&mut File::create(&path).unwrap(), DatabaseKey::new().with_password("pw")).unwrap();
        let vault = Vault::open(&path, Some("pw"), None).unwrap();
        assert_eq!(in_use(&vault).len(), 2);
        assert_eq!(Vault::open(&path, Some("nope"), None).err().unwrap(), OpenError::WrongKey);
        assert_eq!(Vault::open(&path, None, None).err().unwrap().to_string(), "Enter the password or choose a key file");
    }

    pub(super) fn fixture_path(name: &str) -> std::path::PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures").join(name)
    }

    /// `unordered.kdbx` has entry fields after the history, as older sic2kdbx versions wrote them.
    /// keepass 0.18.6 decrypts protected values in document order (sseemayer/keepass-rs#407), so
    /// every field, current and in history, reads as in `sic2kdbx.kdbx`, the same export in
    /// KeePass's order. The two files were made separately, so only fields are compared, not UUIDs
    /// or times. `unordered.kdbx` also keeps the converter's own key derivation (Argon2, 64 MiB);
    /// the other one's is made cheap for the tests.
    #[test]
    fn reads_a_file_with_its_elements_out_of_order() {
        // Each entry's fields (value and whether it is protected) and those of its history, by title.
        let entries_of = |fixture: &str| {
            let vault = Vault::open(&fixture_path(fixture), Some("test"), None).unwrap();
            let mut entries: Vec<_> = vault
                .db
                .iter_all_entries()
                .map(|e| {
                    let history: Vec<_> = e.history.iter().flat_map(|h| h.get_entries()).map(|old| old.fields.clone()).collect();
                    (e.get_title().unwrap_or_default().to_string(), e.fields.clone(), history)
                })
                .collect();
            entries.sort_by(|a, b| a.0.cmp(&b.0));
            entries
        };
        let unordered = entries_of("unordered.kdbx");
        // Mail, Router, Car template, Say "hi" and Gone in the recycle bin.
        assert_eq!(unordered.len(), 5);
        assert_eq!(unordered, entries_of("sic2kdbx.kdbx"));
    }

    /// A fixture copied to a temporary folder, opened with its password.
    pub(super) fn fixture(name: &str, dir: &Path) -> Vault {
        let path = dir.join(name);
        std::fs::copy(fixture_path(name), &path).unwrap();
        Vault::open(&path, Some("test"), None).unwrap()
    }

    #[test]
    fn a_new_database_opens_and_is_never_made_over_a_file() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("new").join("Passwords.kdbx");
        Vault::create(&path, "Passwords", Some("pw"), None).unwrap();
        let mut vault = Vault::open(&path, Some("pw"), None).unwrap();
        assert!(in_use(&vault).is_empty());
        assert!(matches!(vault.db.config.kdf_config, keepass::config::KdfConfig::Argon2id { .. }));
        // It takes entries, and deleting one makes the recycle bin.
        let mut first = edit::EntryData::default();
        first.title = "First".into();
        let (id, _) = vault.save_entry(None, None, &first, false, &[]).unwrap();
        vault.delete_entries(std::slice::from_ref(&id)).unwrap();
        assert!(Vault::create(&path, "Again", Some("pw"), None).unwrap_err().contains("already there"));
        assert!(Vault::create(&dir.path().join("b.kdbx"), "B", None, None).is_err());
    }

    #[test]
    fn a_new_database_starts_with_the_starter_templates() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("Passwords.kdbx");
        Vault::create(&path, "Passwords", Some("pw"), None).unwrap();
        let mut vault = Vault::open(&path, Some("pw"), None).unwrap();
        let templates = |vault: &Vault| vault.listing().entries.into_iter().filter(|e| e.kind == Kind::Template).collect::<Vec<_>>();
        let made = templates(&vault);
        assert_eq!(made.len(), 5);
        assert_eq!(vault.listing().entries.len(), 5, "and nothing else");

        // Their empty fields survive the file, and the secret ones stay protected.
        let card = made.iter().find(|e| e.title == "Credit card").unwrap();
        let card = vault.edit_data(&card.id).unwrap();
        assert_eq!(card.icon, edit::IconChoice::Builtin { id: 66 });
        let field = |name: &str| card.fields.iter().find(|f| f.name == name).unwrap();
        assert!(field("CVV").protected && field("CVV").value.is_empty());
        assert!(!field("Card number").protected);

        // Deleted, they can be asked for again; asked for twice, they come once.
        let ids: Vec<String> = made.iter().map(|e| e.id.clone()).collect();
        vault.add_starter_templates().unwrap();
        assert_eq!(templates(&vault).len(), 5);
        vault.delete_entries(&ids).unwrap();
        assert!(templates(&vault).is_empty());
        vault.add_starter_templates().unwrap();
        assert_eq!(templates(&Vault::open(&path, Some("pw"), None).unwrap()).len(), 5, "saved to the file");
    }

    /// Another device changes the file: it is read, changed and written as a
    /// whole, the way a sync client delivers it.
    pub(super) fn elsewhere(path: &Path, change: impl FnOnce(&mut Database)) {
        let key = || DatabaseKey::new().with_password("test");
        let mut db = Database::open(&mut File::open(path).unwrap(), key()).unwrap();
        change(&mut db);
        db.config.version = keepass::config::DatabaseVersion::KDB4(1); // the only version keepass-rs writes
        db.save(&mut File::create(path).unwrap(), key()).unwrap();
    }

    pub(super) fn id_of(vault: &Vault, title: &str) -> EntryId {
        let id = vault.listing().entries.into_iter().find(|e| e.title == title).unwrap().id;
        parse_id(&id).unwrap()
    }

    #[test]
    fn a_change_from_elsewhere_is_kept_when_saving() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("sic2kdbx.kdbx");
        let mut vault = fixture("sic2kdbx.kdbx", dir.path());
        elsewhere(&path, |db| {
            db.root_mut().add_entry().set_unprotected(fields::TITLE, "Added on the phone");
        });
        let mail = id_of(&vault, "Mail").uuid().to_string();
        let mut data = vault.edit_data(&mail).unwrap();
        data.password = "from this PC".into();
        vault.save_entry(Some(&mail), None, &data, false, &[]).unwrap();

        let reopened = Vault::open(&path, Some("test"), None).unwrap();
        let titles: Vec<String> = reopened.listing().entries.into_iter().map(|e| e.title).collect();
        assert!(titles.contains(&"Added on the phone".to_string()), "{titles:?}");
        assert_eq!(reopened.field(&mail, fields::PASSWORD).unwrap().as_str(), "from this PC");
    }

    #[test]
    fn when_both_change_an_entry_this_edit_wins_and_the_other_goes_to_history() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("sic2kdbx.kdbx");
        let mut vault = fixture("sic2kdbx.kdbx", dir.path());
        let mail = id_of(&vault, "Mail");
        let base = vault.edit_data(&mail.uuid().to_string()).unwrap(); // the editor opens
        elsewhere(&path, |db| {
            db.entry_mut(mail).unwrap().track_changes().set_protected(fields::PASSWORD, "from the phone");
        });
        let mut data = base.clone();
        data.password = "from this PC".into();
        let (_, conflicts) = vault.save_entry(Some(&mail.uuid().to_string()), Some(&base), &data, false, &[]).unwrap();
        assert_eq!(conflicts, ["Password"]);

        let reopened = Vault::open(&path, Some("test"), None).unwrap();
        let entry = reopened.db.entry(mail).unwrap();
        assert_eq!(entry.get_password(), Some("from this PC"));
        assert_eq!(entry.history.as_ref().unwrap().get_entries()[0].get_password(), Some("from the phone"));
    }

    #[test]
    fn an_entry_deleted_elsewhere_and_edited_here_comes_back() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("sic2kdbx.kdbx");
        let mut vault = fixture("sic2kdbx.kdbx", dir.path());
        let mail = id_of(&vault, "Mail");
        let data = vault.edit_data(&mail.uuid().to_string()).unwrap();
        // Keepass2Android moves a deleted entry to its recycle bin.
        elsewhere(&path, |db| {
            let bin = db.recycle_bin().unwrap().id();
            db.entry_mut(mail).unwrap().move_to(bin).unwrap();
        });
        vault.save_entry(Some(&mail.uuid().to_string()), None, &data, false, &[]).unwrap();
        let reopened = Vault::open(&path, Some("test"), None).unwrap();
        assert_eq!(kind_of(&reopened, &mail.uuid().to_string()), Some(Kind::Entry));
    }

    #[test]
    fn reload_reports_what_changed_and_deleting_twice_is_fine() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("sic2kdbx.kdbx");
        let mut vault = fixture("sic2kdbx.kdbx", dir.path());
        assert_eq!(vault.reload().unwrap(), None);
        let mail = id_of(&vault, "Mail");
        elsewhere(&path, |db| {
            let bin = db.recycle_bin().unwrap().id();
            db.entry_mut(mail).unwrap().move_to(bin).unwrap();
        });
        assert_eq!(vault.reload().unwrap(), Some(vec![mail.uuid().to_string()]));
        assert_eq!(kind_of(&vault, &mail.uuid().to_string()), Some(Kind::Trash));
        vault.delete_entries(&[mail.uuid().to_string()]).unwrap();
    }

    #[test]
    fn a_saved_change_survives_an_older_file_coming_back() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("sic2kdbx.kdbx");
        let mut vault = fixture("sic2kdbx.kdbx", dir.path());
        let older = std::fs::read(&path).unwrap();
        let mail = id_of(&vault, "Mail").uuid().to_string();
        let mut data = vault.edit_data(&mail).unwrap();
        data.password = "saved here".into();
        vault.save_entry(Some(&mail), None, &data, false, &[]).unwrap();

        std::fs::write(&path, &older).unwrap(); // a sync client brings the old copy back
        vault.reload().unwrap();
        assert_eq!(vault.field(&mail, fields::PASSWORD).unwrap().as_str(), "saved here");
        vault.save_pending().unwrap();
        let reopened = Vault::open(&path, Some("test"), None).unwrap();
        assert_eq!(reopened.field(&mail, fields::PASSWORD).unwrap().as_str(), "saved here");
    }

    #[test]
    fn a_new_master_password_opens_the_file_and_the_old_one_no_longer_does() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("sic2kdbx.kdbx");
        let mut vault = fixture("sic2kdbx.kdbx", dir.path());
        let wrong = vault.change_key((Some("nope"), None), Some("new one"), None).unwrap_err();
        assert!(wrong.contains("not right"), "{wrong}");
        assert!(vault.change_key((Some("test"), None), None, None).is_err(), "a database needs a key");

        vault.change_key((Some("test"), None), Some("new one"), None).unwrap();
        assert!(vault.db.meta.master_key_changed.is_some());
        // The file's key is the new one from now on.
        assert!(vault.change_key((Some("test"), None), Some("x"), None).is_err());
        assert_eq!(Vault::open(&path, Some("test"), None).err().unwrap(), OpenError::WrongKey);
        let reopened = Vault::open(&path, Some("new one"), None).unwrap();
        assert_eq!(in_use(&reopened).len(), in_use(&vault).len());
        // The previous file, with the old key, is the backup.
        assert!(Vault::open(&dir.path().join("sic2kdbx.kdbx.bak"), Some("test"), None).is_ok());
    }

    #[test]
    fn new_encryption_is_saved_and_opens_with_the_same_key() {
        use crate::encryption::{Cipher, Encryption, Kdf};
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("sic2kdbx.kdbx");
        let mut vault = fixture("sic2kdbx.kdbx", dir.path());
        let wanted = Encryption { cipher: Cipher::ChaCha20, kdf: Kdf::Argon2d, iterations: 3, memory: 8 << 20, parallelism: 1 };
        vault.set_encryption(&wanted).unwrap();
        let reopened = Vault::open(&path, Some("test"), None).unwrap();
        assert_eq!(reopened.settings().encryption, wanted);
        assert_eq!(in_use(&reopened).len(), in_use(&vault).len());
    }

    #[test]
    fn a_working_copy_on_a_newer_key_asks_for_it_and_takes_it() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("sic2kdbx.kdbx");
        let mut vault = fixture("sic2kdbx.kdbx", dir.path());
        // Another program changes the key of the file on this PC.
        let mut db = vault.db.clone();
        db.meta.master_key_changed = Some(keepass::db::Times::now());
        db.config.version = keepass::config::DatabaseVersion::KDB4(1);
        db.save(&mut File::create(&path).unwrap(), DatabaseKey::new().with_password("other")).unwrap();

        let refused = vault.reload().unwrap_err();
        assert!(matches!(refused, OpenError::OtherKey(_)), "{refused}");
        vault.remember_key(DatabaseKey::new().with_password("other")).unwrap();
        vault.reload().unwrap();
        assert!(vault.uses_key(&DatabaseKey::new().with_password("other")).unwrap());
    }

    #[test]
    fn an_older_copy_on_the_old_key_is_written_again_with_the_new_one() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("sic2kdbx.kdbx");
        let mut vault = fixture("sic2kdbx.kdbx", dir.path());
        let older = std::fs::read(&path).unwrap();
        vault.change_key((Some("test"), None), Some("new"), None).unwrap();

        std::fs::write(&path, &older).unwrap(); // a sync client brings the old copy back
        vault.reload().unwrap();
        assert!(vault.has_unsaved());
        vault.save_pending().unwrap();
        assert!(Vault::open(&path, Some("new"), None).is_ok());
        assert!(Vault::open(&path, Some("test"), None).is_err());
    }

    #[test]
    fn saving_what_was_kept_tells_a_file_on_another_key_apart() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("sic2kdbx.kdbx");
        let mut vault = fixture("sic2kdbx.kdbx", dir.path());
        let older = std::fs::read(&path).unwrap();
        vault.change_key((Some("test"), None), Some("new"), None).unwrap();
        std::fs::write(&path, &older).unwrap();
        vault.reload().unwrap();

        // Before it is written, the file is replaced again, on a key not known here.
        let mut db = vault.db.clone();
        db.config.version = keepass::config::DatabaseVersion::KDB4(1);
        db.save(&mut File::create(&path).unwrap(), DatabaseKey::new().with_password("other")).unwrap();
        assert!(matches!(vault.save_pending(), Err(OpenError::OtherKey(_))));
    }

    #[test]
    fn a_copy_moved_back_to_the_replaced_key_waits_until_that_key_is_given() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("sic2kdbx.kdbx");
        let mut vault = fixture("sic2kdbx.kdbx", dir.path());
        let old = || DatabaseKey::new().with_password("test");
        vault.change_key((Some("test"), None), Some("new"), None).unwrap();
        // Someone who knows the old key writes the file on it, saying it changed to it later.
        let mut db = vault.db.clone();
        db.meta.master_key_changed = Some(keepass::db::Times::now() + chrono::Duration::days(1));
        db.config.version = keepass::config::DatabaseVersion::KDB4(1);
        db.save(&mut File::create(&path).unwrap(), old()).unwrap();
        let theirs = std::fs::read(&path).unwrap();

        assert!(matches!(vault.reload(), Err(OpenError::OtherKey(_))));
        assert!(vault.set_setting(edit::Setting::Name, "Named here").is_err());
        assert_eq!(std::fs::read(&path).unwrap(), theirs, "nothing is written over it");
        assert!(vault.uses_key(&DatabaseKey::new().with_password("new")).unwrap());

        // The user gives that key: the file follows it.
        vault.remember_key(old()).unwrap();
        vault.reload().unwrap();
        assert!(vault.uses_key(&old()).unwrap());
    }

    #[test]
    fn the_replaced_key_given_for_a_copy_it_did_not_open_is_let_go_of() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("sic2kdbx.kdbx");
        let mut vault = fixture("sic2kdbx.kdbx", dir.path());
        let older = std::fs::read(&path).unwrap();
        let old = DatabaseKey::new().with_password("test");
        vault.change_key((Some("test"), None), Some("new"), None).unwrap();
        // The old key, given for a copy it did not open, is not kept.
        vault.remember_key(old.clone()).unwrap();
        vault.forget_key(&old).unwrap();

        // An older copy on it is then asked for, as one on a key not known.
        std::fs::write(&path, &older).unwrap();
        assert!(matches!(vault.reload(), Err(OpenError::OtherKey(_))));
        assert!(vault.uses_key(&DatabaseKey::new().with_password("new")).unwrap());
    }

    #[test]
    fn a_new_key_file_alone_opens_the_file() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("sic2kdbx.kdbx");
        let mut vault = fixture("sic2kdbx.kdbx", dir.path());
        let key_file = dir.path().join("PswManager.keyx");
        create_key_file(&key_file).unwrap();
        assert!(create_key_file(&key_file).is_err(), "never over a file already there");

        vault.change_key((Some("test"), None), None, Some(&key_file)).unwrap();
        assert!(Vault::open(&path, None, Some(&key_file)).is_ok());
        assert!(Vault::open(&path, Some("test"), None).is_err());
    }

    #[test]
    fn a_key_file_read_into_memory_opens_the_file_as_its_path_does() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("sic2kdbx.kdbx");
        let mut vault = fixture("sic2kdbx.kdbx", dir.path());
        let key_file = dir.path().join("PswManager.keyx");
        create_key_file(&key_file).unwrap();
        vault.change_key((Some("test"), None), Some("pw"), Some(&key_file)).unwrap();
        let content = std::fs::read(&key_file).unwrap();
        let key = |password| key_reading(password, Some(&mut content.as_slice())).unwrap();
        assert!(Vault::open_with_key(&path, key(Some("pw"))).is_ok());
        assert!(Vault::open_with_key(&path, key(None)).is_err());
    }

    #[test]
    fn a_key_file_carries_the_hash_keepass_checks() {
        let data: [u8; 32] = std::array::from_fn(|i| i as u8);
        let xml = key_file_xml(&data);
        let hash = crate::dbfile::hex(&<sha2::Sha256 as sha2::Digest>::digest(data)[..4]).to_uppercase();
        assert!(xml.contains(&format!("<Data Hash=\"{hash}\">")), "{}", xml.as_str());
        assert!(xml.contains("00010203 04050607 08090A0B 0C0D0E0F\r\n"), "{}", xml.as_str());
        assert!(xml.contains("<Version>2.0</Version>"));
    }

    #[test]
    fn versions_another_device_kept_are_trimmed_by_the_next_save() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("sic2kdbx.kdbx");
        let mut vault = fixture("sic2kdbx.kdbx", dir.path());
        vault.set_history_limits(1, 1 << 20).unwrap();
        let mail = id_of(&vault, "Mail");
        // A client that ignores the limit keeps three versions.
        elsewhere(&path, |db| {
            for i in 0..3 {
                db.entry_mut(mail).unwrap().edit_tracking(|e| e.set_unprotected(fields::NOTES, format!("phone {i}")));
            }
        });
        let router = id_of(&vault, "Router").uuid().to_string();
        let mut data = vault.edit_data(&router).unwrap();
        data.notes = "a change here".into();
        vault.save_entry(Some(&router), None, &data, false, &[]).unwrap();

        let reopened = Vault::open(&path, Some("test"), None).unwrap();
        assert_eq!(reopened.detail(&mail.uuid().to_string()).unwrap().versions, 1);
    }

    #[test]
    fn history_limits_outside_the_lists_are_refused_unless_the_file_has_them() {
        let dir = tempfile::tempdir().unwrap();
        let mut vault = fixture("sic2kdbx.kdbx", dir.path());
        assert!(vault.set_history_limits(500, 6 << 20).is_err());
        assert!(vault.set_history_limits(10, 1).is_err());
        vault.set_history_limits(0, 1 << 20).unwrap();
        // Another client's own limit is kept while the other one changes.
        vault.db.meta.history_max_items = Some(-1);
        vault.set_history_limits(-1, 2 << 20).unwrap();
        assert_eq!((vault.settings().history_max_items, vault.settings().history_max_size), (-1, 2 << 20));
    }

    #[test]
    fn a_setting_changed_here_survives_an_older_file_coming_back() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("sic2kdbx.kdbx");
        let mut vault = fixture("sic2kdbx.kdbx", dir.path());
        let older = std::fs::read(&path).unwrap();
        vault.set_setting(edit::Setting::Name, "Named here").unwrap();

        std::fs::write(&path, &older).unwrap(); // a sync client brings the old copy back
        vault.reload().unwrap();
        assert_eq!(vault.settings().name, "Named here");
        assert!(vault.has_unsaved());
        vault.save_pending().unwrap();
        assert_eq!(Vault::open(&path, Some("test"), None).unwrap().settings().name, "Named here");
    }

    #[test]
    fn a_setting_can_be_emptied() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("sic2kdbx.kdbx");
        let mut vault = fixture("sic2kdbx.kdbx", dir.path());
        vault.set_setting(edit::Setting::Description, "Test").unwrap();
        vault.set_setting(edit::Setting::Description, "").unwrap();
        assert_eq!(Vault::open(&path, Some("test"), None).unwrap().settings().description, "");
    }

    #[test]
    fn nothing_is_saved_while_the_file_cannot_be_read() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("sic2kdbx.kdbx");
        let mut vault = fixture("sic2kdbx.kdbx", dir.path());
        std::fs::write(&path, b"half-synced").unwrap();
        let mail = id_of(&vault, "Mail").uuid().to_string();
        let mut data = vault.edit_data(&mail).unwrap();
        data.password = "x".into();
        assert!(vault.save_entry(Some(&mail), None, &data, false, &[]).unwrap_err().contains("cannot be read now"));
        assert_eq!(std::fs::read(&path).unwrap(), b"half-synced");
    }
}
