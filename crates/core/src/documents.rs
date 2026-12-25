//! Files the platform reaches by a reference rather than a path (on Android,
//! a document in a folder or a file the user picked). As a database's remote
//! file ([DocumentFile]) such a document is synced like any other: the core
//! works on its own copy, and SyncKit's class A decides what goes where.
//! The platform installs its store once at start, as with [crate::secrets].

use crate::remote::{revision_of, revision_text, FileStore, Remote, RemoteError};
use std::sync::{Arc, OnceLock};
use synckit::{Document, DocumentStore as OneFile, Kind, Precondition, Store, StoreError};

pub trait DocumentStore: Send + Sync {
    /// The document's content, or `None` when it is gone.
    fn read(&self, uri: &str) -> Result<Option<Vec<u8>>, DocumentError>;
    /// Replaces the document's content.
    fn write(&self, uri: &str, bytes: &[u8]) -> Result<(), DocumentError>;
}

/// Why the platform could not reach a document.
#[derive(Debug, PartialEq)]
pub enum DocumentError {
    /// The platform took back the access given when the person picked it:
    /// only picking it again gives it back.
    Withdrawn,
    Failed(String),
}

impl std::fmt::Display for DocumentError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            DocumentError::Withdrawn => f.write_str("PswManager no longer has access to it: choose it again"),
            DocumentError::Failed(message) => f.write_str(message),
        }
    }
}

impl From<DocumentError> for String {
    fn from(e: DocumentError) -> String {
        e.to_string()
    }
}

static STORE: OnceLock<Box<dyn DocumentStore>> = OnceLock::new();

/// Sets how documents are reached: once, at start; only the first call counts.
pub fn install(store: Box<dyn DocumentStore>) {
    let _ = STORE.set(store);
}

/// A document's content through the installed store; `None` when it is gone.
pub fn read(uri: &str) -> Result<Option<Vec<u8>>, String> {
    Ok(store().map_err(|e| e.message())?.read(uri)?)
}

fn store() -> Result<&'static dyn DocumentStore, RemoteError> {
    STORE.get().map(|s| s.as_ref()).ok_or_else(|| RemoteError::Failed("This device has no documents".into()))
}

/// A document as a database's remote file: SyncKit's store of one file in a
/// document (its spec §4.6), which the sync goes through like a folder's.
/// Its revision is the hash of its content, as Android's modification times
/// and sizes cannot always tell an edit; SyncKit writes it in place (a
/// document cannot be renamed over) and reads it back.
pub struct DocumentFile {
    pub uri: String,
    /// The file's name, as the store and its messages call it.
    pub name: String,
}

/// A document through the installed store, as SyncKit reaches it.
struct Picked {
    uri: String,
    name: String,
}

impl Picked {
    /// Access withdrawn is SyncKit's `SignIn` (its spec §4.6): only the
    /// person can give it again. The platform tells no other failures apart.
    fn failed(&self, e: DocumentError) -> StoreError {
        match e {
            DocumentError::Withdrawn => StoreError::new(Kind::SignIn, format!("PswManager no longer has access to {}: choose the file again", self.name)),
            DocumentError::Failed(message) => StoreError::other(message),
        }
    }
}

impl Document for Picked {
    fn read(&self) -> Result<Vec<u8>, StoreError> {
        let store = store().map_err(|e| StoreError::other(e.message()))?;
        store.read(&self.uri).map_err(|e| self.failed(e))?.ok_or_else(|| StoreError::not_found("The database file is gone"))
    }

    fn replace(&self, bytes: &[u8]) -> Result<(), StoreError> {
        let store = store().map_err(|e| StoreError::other(e.message()))?;
        store.write(&self.uri, bytes).map_err(|e| self.failed(e))
    }
}

/// A document's failure as the sync says it.
fn failed(e: StoreError) -> RemoteError {
    match e.kind {
        Kind::Changed => RemoteError::Changed,
        Kind::SignIn => RemoteError::SignIn(e.message),
        _ => RemoteError::Failed(e.message),
    }
}

impl DocumentFile {
    fn store(&self) -> OneFile {
        OneFile::new(Picked { uri: self.uri.clone(), name: self.name.clone() }, &self.name)
    }
}

impl Remote for DocumentFile {
    fn revision(&self) -> Result<Option<String>, RemoteError> {
        match self.store().get(&self.name) {
            Ok((_, revision)) => Ok(Some(revision_text(revision))),
            Err(e) if e.kind == Kind::NotFound => Ok(None),
            Err(e) => Err(failed(e)),
        }
    }

    fn download(&self) -> Result<(Vec<u8>, String), RemoteError> {
        let (bytes, revision) = self.store().get(&self.name).map_err(failed)?;
        Ok((bytes, revision_text(revision)))
    }

    fn upload(&self, bytes: &[u8], expected: Option<&str>) -> Result<String, RemoteError> {
        let when = expected.map_or(Precondition::IfAbsent, |text| Precondition::IfMatch(revision_of(text)));
        self.store().put(&self.name, bytes, when).map(revision_text).map_err(failed)
    }

    fn file_store(&self) -> Result<FileStore, RemoteError> {
        Ok(FileStore { store: Arc::new(self.store()), path: self.name.clone(), error: failed })
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::collections::HashMap;
    use std::sync::Mutex;

    /// Documents in memory; a write to `torn:` keeps only half the bytes
    /// once, one named in [WITHDRAWN] is out of reach, and `held:` ones do not
    /// answer while a test has [HELD].
    #[derive(Default)]
    struct Memory(Mutex<HashMap<String, Vec<u8>>>, Mutex<bool>);

    /// The documents whose access was taken back.
    static WITHDRAWN: Mutex<Vec<&str>> = Mutex::new(Vec::new());

    pub(crate) static HELD: Mutex<()> = Mutex::new(());

    impl DocumentStore for Memory {
        fn read(&self, uri: &str) -> Result<Option<Vec<u8>>, DocumentError> {
            if WITHDRAWN.lock().unwrap().contains(&uri) {
                return Err(DocumentError::Withdrawn);
            }
            let _held = uri.starts_with("held:").then(|| HELD.lock());
            Ok(self.0.lock().unwrap().get(uri).cloned())
        }
        fn write(&self, uri: &str, bytes: &[u8]) -> Result<(), DocumentError> {
            let mut torn = self.1.lock().unwrap();
            let kept = if uri.starts_with("torn:") && !*torn { &bytes[..bytes.len() / 2] } else { bytes };
            *torn |= uri.starts_with("torn:");
            self.0.lock().unwrap().insert(uri.to_string(), kept.to_vec());
            Ok(())
        }
    }

    /// The tests share one store (only the first install counts), so each uses its own documents.
    pub(crate) fn file(uri: &str) -> DocumentFile {
        install(Box::new(Memory::default()));
        DocumentFile { uri: uri.into(), name: "base.kdbx".into() }
    }

    #[test]
    fn a_document_is_uploaded_only_over_the_revision_expected() {
        let doc = file("mem:one");
        assert_eq!(doc.revision(), Ok(None));
        let first = doc.upload(b"first", None).unwrap();
        assert_eq!(doc.download(), Ok((b"first".to_vec(), first.clone())));
        assert_eq!(doc.upload(b"stale", None), Err(RemoteError::Changed));
        let second = doc.upload(b"second", Some(&first)).unwrap();
        assert_eq!(doc.revision(), Ok(Some(second)));
        assert_eq!(doc.upload(b"stale", Some(&first)), Err(RemoteError::Changed));
    }

    #[test]
    fn a_write_that_does_not_read_back_is_written_again() {
        let doc = file("torn:two");
        let revision = doc.upload(b"the whole database", None).unwrap();
        assert_eq!(doc.download(), Ok((b"the whole database".to_vec(), revision)));
    }

    #[test]
    fn a_missing_document_has_no_revision_and_cannot_be_downloaded() {
        let doc = file("mem:gone");
        assert_eq!(doc.revision(), Ok(None));
        assert!(matches!(doc.download(), Err(RemoteError::Failed(_))));
    }

    /// A database synced with a document holding the fixture, unlocked, and
    /// a way to change the document as another device would.
    struct Synced {
        _dir: tempfile::TempDir,
        store: crate::store::Store,
        session: crate::session::Session,
        doc: DocumentFile,
    }

    fn synced(uri: &str) -> Synced {
        use crate::remote::Location;
        let doc = file(uri);
        let fixture = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/sic2kdbx.kdbx");
        doc.upload(&std::fs::read(fixture).unwrap(), None).unwrap();
        let dir = tempfile::tempdir().unwrap();
        let store = crate::store::Store::load(dir.path().join("pswm.json"));
        let location = Location::Document { uri: uri.into(), name: doc.name.clone() };
        crate::sync::start(&store, location, dir.path().join("base.kdbx")).unwrap();
        let session = crate::session::Session::default();
        let working = store.read(|s| s.current.clone()).unwrap();
        session.set(Some(crate::vault::Vault::open(&working, Some("test"), None).unwrap()));
        Synced { _dir: dir, store, session, doc }
    }

    impl Synced {
        fn sync(&self) -> Result<crate::sync::Outcome, crate::sync::SyncError> {
            crate::sync::sync(&self.doc, &self.store, &self.session)
        }

        /// Another device adds an entry to the document.
        fn add_there(&self, title: &str) {
            let key = || keepass::DatabaseKey::new().with_password("test");
            let mut db = keepass::Database::open(&mut &read(&self.doc.uri).unwrap().unwrap()[..], key()).unwrap();
            db.root_mut().add_entry().set_unprotected(keepass::db::fields::TITLE, title);
            db.config.version = keepass::config::DatabaseVersion::KDB4(1);
            let mut bytes = Vec::new();
            db.save(&mut bytes, key()).unwrap();
            store().unwrap().write(&self.doc.uri, &bytes).unwrap();
        }

        fn add_here(&self, title: &str) {
            let mut data = crate::edit::EntryData::default();
            data.title = title.into();
            self.session.with_mut(|v| v.save_entry(None, None, &data, false, &[]).map(|_| ())).unwrap();
        }

        fn titles_there(&self) -> Vec<String> {
            let dir = tempfile::tempdir().unwrap();
            let path = dir.path().join("there.kdbx");
            std::fs::write(&path, read(&self.doc.uri).unwrap().unwrap()).unwrap();
            let vault = crate::vault::Vault::open(&path, Some("test"), None).unwrap();
            vault.listing().entries.into_iter().map(|e| e.title).collect()
        }
    }

    #[test]
    fn a_document_synced_before_class_a_takes_a_change_there_without_a_merge() {
        // The app's own sync state, as a database linked with a document
        // before SyncKit kept anything of it.
        let s = synced("mem:before");
        s.add_there("Added on the PC");
        assert!(matches!(s.sync(), Ok(crate::sync::Outcome::Downloaded(_))));
        assert_eq!(s.sync(), Ok(crate::sync::Outcome::UpToDate));
    }

    #[test]
    fn changes_on_both_sides_of_a_document_are_merged_and_written_back() {
        // Before its first sync through class A, so the link merges.
        let s = synced("mem:both");
        s.add_here("Added on the phone");
        s.add_there("Added on the PC");
        assert!(matches!(s.sync(), Ok(crate::sync::Outcome::Merged(_))));
        // Through SyncKit's class A, which keeps what it saw beside the state.
        assert!(s.store.dir().join("synckit.json").exists());
        let there = s.titles_there();
        assert!(there.contains(&"Added on the phone".to_string()) && there.contains(&"Added on the PC".to_string()));
        assert_eq!(s.sync(), Ok(crate::sync::Outcome::UpToDate));
    }

    #[test]
    fn a_change_waits_while_access_is_withdrawn_and_goes_up_once_the_file_is_chosen_again() {
        use crate::sync::{choose_again, has_pending, settled, Outcome, SyncError};
        let s = synced("mem:withdrawn");
        assert_eq!(s.sync(), Ok(Outcome::UpToDate));
        WITHDRAWN.lock().unwrap().push("mem:withdrawn");
        s.add_here("Added on the phone");
        let refused = s.sync();
        assert_eq!(refused, Err(SyncError::SignIn("PswManager no longer has access to base.kdbx: choose the file again".into())));
        assert!(settled(&refused), "trying again by itself changes nothing");
        assert!(has_pending(&s.store));

        // Picked again: the same document, so nothing is linked anew.
        WITHDRAWN.lock().unwrap().retain(|uri| *uri != "mem:withdrawn");
        let location = s.store.read(|st| st.remote().unwrap().location.clone());
        assert_eq!(choose_again(&s.store, location, None), Ok(false));
        assert_eq!(s.sync(), Ok(Outcome::Uploaded));
        assert!(s.titles_there().contains(&"Added on the phone".to_string()));
    }

    #[test]
    fn a_file_moved_and_chosen_again_takes_its_place_and_is_merged() {
        use crate::remote::Location;
        use crate::sync::{choose_again, Outcome};
        let mut s = synced("mem:old place");
        assert_eq!(s.sync(), Ok(Outcome::UpToDate));
        s.add_here("Added on the phone");
        s.add_there("Added on the PC");
        let moved = read("mem:old place").unwrap().unwrap();
        let location = Location::Document { uri: "mem:new place".into(), name: "base.kdbx".into() };
        s.doc = file("mem:new place");
        s.doc.upload(&moved, None).unwrap();

        // The database locked behind the file picker: the choice holds, and
        // the merge waits for the unlock.
        s.session.set(None);
        assert_eq!(choose_again(&s.store, location.clone(), None), Ok(true));
        assert_eq!(s.store.read(|st| st.remote().unwrap().location.clone()), location);
        assert_eq!(s.sync(), Ok(Outcome::WaitingForUnlock));
        let working = s.store.read(|st| st.current.clone()).unwrap();
        s.session.set(Some(crate::vault::Vault::open(&working, Some("test"), None).unwrap()));
        assert!(matches!(s.sync(), Ok(Outcome::Merged(_))));
        let there = s.titles_there();
        assert!(there.contains(&"Added on the phone".to_string()) && there.contains(&"Added on the PC".to_string()));
    }

    #[test]
    fn a_file_on_another_key_is_not_taken_while_unlocked() {
        use crate::remote::Location;
        use crate::sync::choose_again;
        let s = synced("mem:right");
        let mut other = Vec::new();
        keepass::Database::new().save(&mut other, keepass::DatabaseKey::new().with_password("other")).unwrap();
        file("mem:wrong").upload(&other, None).unwrap();
        let before = s.store.read(|st| st.remote().unwrap().location.clone());
        let key = s.session.read(crate::vault::Vault::snapshot).unwrap().unwrap();
        assert!(choose_again(&s.store, Location::Document { uri: "mem:wrong".into(), name: "other.kdbx".into() }, Some(&key)).is_err());
        assert_eq!(s.store.read(|st| st.remote().unwrap().location.clone()), before);
    }
}
