//! The clouds (Dropbox, Google Drive, OneDrive) as SyncKit's stores: a
//! database file in one syncs through SyncKit's class A ([crate::file_sync]),
//! like one in a folder or on a WebDAV server, and is reached by its name in
//! the app's folder there. Signing in is still the app's own ([crate::oauth]):
//! SyncKit's login reads the refresh token the app keeps, under the same
//! credential key, so nobody signs in again.

use crate::dbfile::hash_hex;
use crate::oauth::{Provider, PORT};
use crate::remote::{database_names, remote_error, revision_of, revision_text, Cloud, FileStore, Remote, RemoteError};
use crate::secrets;
use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock};
use synckit::{CloudSetup, Kind, Network, Platform, Precondition, Redirect, Secret, Store, StoreError};

/// SyncKit's platform: the logins are in the app's secret store. SyncKit
/// opens no browser, as the app signs in itself, and it does not ask about
/// the network.
#[derive(Default)]
struct Secrets {
    /// The hash of the login last read under each key: the one a renewal
    /// started from.
    read: Mutex<HashMap<String, String>>,
}

impl Platform for Secrets {
    fn credential_get(&self, key: &str) -> Option<Secret> {
        let secret = secrets::read(key)?;
        self.read.lock().unwrap().insert(key.to_string(), hash_hex(secret.as_bytes()));
        Some(Secret::new(secret.as_str()))
    }

    /// SyncKit writes a login only to keep the newer refresh token a renewal
    /// hands out (Microsoft's do every time); the app signs in itself. A
    /// renewal that ends after the account was signed out, or signed in to
    /// again, must not bring back the login it renewed, so it replaces only
    /// the login it started from.
    // SYNCKIT-CANDIDATE: a rotated refresh token kept only while the login it renewed is (synckit#55).
    fn credential_set(&self, key: &str, value: &Secret) -> Result<(), String> {
        let mut read = self.read.lock().unwrap();
        let kept = secrets::read(key).map(|secret| hash_hex(secret.as_bytes()));
        if !renews_kept(kept.as_deref(), read.get(key).map(String::as_str)) {
            return Ok(());
        }
        secrets::write(key, value.expose())?;
        read.insert(key.to_string(), hash_hex(value.expose().as_bytes()));
        Ok(())
    }

    fn credential_delete(&self, key: &str) {
        secrets::delete(key);
    }

    fn network(&self) -> Network {
        Network::Unmetered
    }

    fn open_browser(&self, _: &str) -> Result<(), String> {
        Err("The app signs in to the clouds itself".into())
    }
}

/// Whether a renewal that started from the login hashed `renewed` may replace
/// the one hashed `kept` now: only while it is still that login.
fn renews_kept(kept: Option<&str>, renewed: Option<&str>) -> bool {
    kept.is_some() && kept == renewed
}

/// The stores open now, by their login's credential key: each keeps its
/// access token in memory, so a sync does not ask for a new one every time.
fn stores() -> &'static Mutex<HashMap<&'static str, Arc<dyn Store>>> {
    static STORES: OnceLock<Mutex<HashMap<&'static str, Arc<dyn Store>>>> = OnceLock::new();
    STORES.get_or_init(Mutex::default)
}

/// The cloud's sign-in; every cloud has one, unlike a WebDAV server.
fn provider(cloud: Cloud) -> &'static Provider {
    cloud.provider().expect("a cloud signs in in the browser")
}

/// SyncKit's store on the cloud's app folder.
fn store(cloud: Cloud) -> Arc<dyn Store> {
    let provider = provider(cloud);
    let mut stores = stores().lock().unwrap();
    stores.entry(provider.credential).or_insert_with(|| open(cloud, provider)).clone()
}

fn open(cloud: Cloud, provider: &'static Provider) -> Arc<dyn Store> {
    let platform: Arc<dyn Platform> = Arc::new(Secrets::default());
    // The redirect is the app's, as it signs in itself; SyncKit only renews
    // the access token, which needs the client alone.
    let setup = CloudSetup {
        client_id: provider.client_id.into(),
        client_secret: provider.client_secret.map(Into::into),
        redirect: Redirect::Loopback { port: PORT, path: provider.path },
        credential_key: provider.credential.into(),
    };
    match cloud {
        Cloud::Dropbox => Arc::new(synckit::Dropbox::new(platform, setup)),
        Cloud::Google => Arc::new(synckit::GoogleDrive::in_folder(platform, setup, crate::google::FOLDER)),
        Cloud::OneDrive => Arc::new(synckit::OneDrive::new(platform, setup)),
        Cloud::WebDav => unreachable!("a WebDAV server is not a cloud store"),
    }
}

/// Forgets the store kept for the login under `credential`, with its access
/// token: the account was signed in to again, or signed out of.
pub(crate) fn forget(credential: &str) {
    stores().lock().unwrap().remove(credential);
}

/// A store error as the sync shows it: a login turned down asks to sign in again.
fn failed(cloud: Cloud, e: StoreError) -> RemoteError {
    match e.kind {
        Kind::SignIn | Kind::NotConnected => RemoteError::SignIn(provider(cloud).sign_in_again()),
        _ => remote_error(e),
    }
}

/// The database files in the cloud's app folder, by name.
pub fn list_databases(cloud: Cloud) -> Result<Vec<String>, RemoteError> {
    Ok(database_names(store(cloud).list("").map_err(|e| failed(cloud, e))?))
}

/// A database file in a cloud's app folder, by its name there.
pub struct InCloud {
    pub cloud: Cloud,
    pub name: String,
}

impl Remote for InCloud {
    /// From the file's metadata: the clouds name a file's revision without
    /// its bytes, so `None` means there is no file.
    fn revision(&self) -> Result<Option<String>, RemoteError> {
        let revision = store(self.cloud).revision(&self.name).map_err(|e| failed(self.cloud, e))?;
        Ok(revision.map(revision_text))
    }

    fn download(&self) -> Result<(Vec<u8>, String), RemoteError> {
        let (bytes, revision) = store(self.cloud).get(&self.name).map_err(|e| failed(self.cloud, e))?;
        Ok((bytes, revision_text(revision)))
    }

    /// The cloud refuses the write unless the file is still at `expected`
    /// (or, with `None`, there is none yet).
    fn upload(&self, bytes: &[u8], expected: Option<&str>) -> Result<String, RemoteError> {
        let when = expected.map_or(Precondition::IfAbsent, |text| Precondition::IfMatch(revision_of(text)));
        store(self.cloud).put(&self.name, bytes, when).map(revision_text).map_err(|e| failed(self.cloud, e))
    }

    fn file_store(&self) -> Result<Option<FileStore>, RemoteError> {
        // The sync takes a plain function, so each cloud has its own.
        let error: fn(StoreError) -> RemoteError = match self.cloud {
            Cloud::Dropbox => |e| failed(Cloud::Dropbox, e),
            Cloud::Google => |e| failed(Cloud::Google, e),
            Cloud::OneDrive => |e| failed(Cloud::OneDrive, e),
            Cloud::WebDav => unreachable!("a WebDAV server is not a cloud store"),
        };
        Ok(Some(FileStore { store: store(self.cloud), path: self.name.clone(), error }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_turned_down_login_asks_to_sign_in_to_that_cloud_again() {
        let refused = failed(Cloud::OneDrive, StoreError::new(Kind::SignIn, "OneDrive download failed (401)"));
        assert_eq!(refused, RemoteError::SignIn("Sign in to OneDrive again".into()));
        let never = failed(Cloud::Dropbox, StoreError::new(Kind::NotConnected, "Dropbox is not connected."));
        assert_eq!(never, RemoteError::SignIn("Sign in to Dropbox again".into()));
        assert_eq!(failed(Cloud::Google, StoreError::new(Kind::Changed, "moved")), RemoteError::Changed);
    }

    #[test]
    fn a_renewal_keeps_its_new_token_only_over_the_login_it_renewed() {
        assert!(renews_kept(Some("a"), Some("a")));
        // Signed out meanwhile.
        assert!(!renews_kept(None, Some("a")));
        // Signed in again meanwhile, maybe to another account.
        assert!(!renews_kept(Some("b"), Some("a")));
        assert!(!renews_kept(Some("a"), None));
    }

    #[test]
    fn a_store_is_kept_until_its_login_changes() {
        let first = store(Cloud::Dropbox);
        assert!(Arc::ptr_eq(&first, &store(Cloud::Dropbox)));
        forget(provider(Cloud::Dropbox).credential);
        assert!(!Arc::ptr_eq(&first, &store(Cloud::Dropbox)));
    }
}
