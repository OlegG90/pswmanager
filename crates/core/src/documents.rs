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
    fn read(&self, uri: &str) -> Result<Option<Vec<u8>>, String>;
    /// Replaces the document's content.
    fn write(&self, uri: &str, bytes: &[u8]) -> Result<(), String>;
}

static STORE: OnceLock<Box<dyn DocumentStore>> = OnceLock::new();

/// Sets how documents are reached: once, at start; only the first call counts.
pub fn install(store: Box<dyn DocumentStore>) {
    let _ = STORE.set(store);
}

/// A document's content through the installed store; `None` when it is gone.
pub fn read(uri: &str) -> Result<Option<Vec<u8>>, String> {
    store().map_err(|e| e.message())?.read(uri)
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

/// A document through the installed store, as SyncKit reaches it. The
/// platform tells no kinds of failure apart, so any is a plain failure.
struct Picked(String);

impl Document for Picked {
    fn read(&self) -> Result<Vec<u8>, StoreError> {
        let store = store().map_err(|e| StoreError::other(e.message()))?;
        store.read(&self.0).map_err(StoreError::other)?.ok_or_else(|| StoreError::not_found("The database file is gone"))
    }

    fn replace(&self, bytes: &[u8]) -> Result<(), StoreError> {
        let store = store().map_err(|e| StoreError::other(e.message()))?;
        store.write(&self.0, bytes).map_err(StoreError::other)
    }
}

/// A document's failure as the sync says it: only a write that came second
/// is told apart.
fn failed(e: StoreError) -> RemoteError {
    match e.kind {
        Kind::Changed => RemoteError::Changed,
        _ => RemoteError::Failed(e.message),
    }
}

impl DocumentFile {
    fn store(&self) -> OneFile {
        OneFile::new(Picked(self.uri.clone()), &self.name)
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

    fn file_store(&self) -> Result<Option<FileStore>, RemoteError> {
        Ok(Some(FileStore { store: Arc::new(self.store()), path: self.name.clone(), error: failed }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;
    use std::sync::Mutex;

    /// Documents in memory; a write to `torn:` keeps only half the bytes once.
    #[derive(Default)]
    struct Memory(Mutex<HashMap<String, Vec<u8>>>, Mutex<bool>);

    impl DocumentStore for Memory {
        fn read(&self, uri: &str) -> Result<Option<Vec<u8>>, String> {
            Ok(self.0.lock().unwrap().get(uri).cloned())
        }
        fn write(&self, uri: &str, bytes: &[u8]) -> Result<(), String> {
            let mut torn = self.1.lock().unwrap();
            let kept = if uri.starts_with("torn:") && !*torn { &bytes[..bytes.len() / 2] } else { bytes };
            *torn |= uri.starts_with("torn:");
            self.0.lock().unwrap().insert(uri.to_string(), kept.to_vec());
            Ok(())
        }
    }

    /// The tests share one store (only the first install counts), so each uses its own documents.
    fn file(uri: &str) -> DocumentFile {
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
}
