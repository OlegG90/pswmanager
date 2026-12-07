//! A WebDAV server (a NAS) as a remote store, reached through SyncKit's
//! WebDAV store: one folder on one server for the app, like a cloud's app
//! folder, holding the database files. Its address, user name and password
//! are kept together in the secret store, never in the state file.

use crate::remote::{remote_error, revision_of, revision_text, Remote, RemoteError};
use crate::secrets;
use serde::{Deserialize, Serialize};
use synckit::{Precondition, Secret, Store, WebDavConfig};
use zeroize::{Zeroize, Zeroizing};

/// The login's name in the secret store.
const CREDENTIAL: &str = "webdav";

/// What the app connects to: the folder's address and the login for it.
#[derive(Serialize, Deserialize)]
struct Login {
    address: String,
    user: String,
    password: String,
}

impl Drop for Login {
    fn drop(&mut self) {
        self.password.zeroize();
    }
}

/// Where the app is connected, for the window: the folder's address and the
/// user name; never the password.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Connection {
    pub address: String,
    pub user: String,
}

/// SyncKit's store on the folder `login` names.
fn open(login: &Login) -> Result<synckit::WebDav, RemoteError> {
    let config = WebDavConfig { address: login.address.trim().to_string(), user: login.user.trim().to_string(), password: Secret::new(login.password.clone()) };
    synckit::WebDav::new(&config).map_err(RemoteError::Failed)
}

/// The login kept, if there is one.
fn kept() -> Option<Login> {
    let text = secrets::read(CREDENTIAL)?;
    serde_json::from_str(&text).ok()
}

/// A store error as the sync shows it. A login the server turns down asks to
/// connect again, where the clouds ask to sign in again: SyncKit's own text
/// only names the request that failed.
fn failed(e: synckit::StoreError) -> RemoteError {
    match remote_error(e) {
        RemoteError::SignIn(_) => RemoteError::SignIn("The WebDAV server turned the login down: connect to it again".into()),
        other => other,
    }
}

/// The store on the folder the app is connected to.
fn store() -> Result<synckit::WebDav, RemoteError> {
    let login = kept().ok_or_else(|| RemoteError::SignIn("Connect to the WebDAV server again".into()))?;
    open(&login)
}

/// Connects to the folder at `address` with this login: it is kept only
/// once the server has listed the folder with it, so a wrong server or
/// password is said at once. A folder that is not there lists as empty, and
/// the first upload makes it.
pub fn connect(address: &str, user: &str, password: &str) -> Result<(), RemoteError> {
    let login = Login { address: address.trim().to_string(), user: user.trim().to_string(), password: password.to_string() };
    open(&login)?.list("").map_err(failed)?;
    let text = Zeroizing::new(serde_json::to_string(&login).map_err(|e| RemoteError::Failed(e.to_string()))?);
    secrets::write(CREDENTIAL, &text).map_err(RemoteError::Failed)
}

/// Forgets the login; the files on the server stay.
pub fn disconnect() {
    secrets::delete(CREDENTIAL);
}

/// Where the app is connected, if it is.
pub fn connection() -> Option<Connection> {
    kept().map(|login| Connection { address: login.address.clone(), user: login.user.clone() })
}

/// The database files in the folder, by name.
pub fn list_databases() -> Result<Vec<String>, RemoteError> {
    let mut names: Vec<String> = store()?.list("").map_err(failed)?.into_iter().map(|e| e.name).filter(|n| n.to_lowercase().ends_with(".kdbx")).collect();
    names.sort_by_key(|n| n.to_lowercase());
    Ok(names)
}

/// A database file in the folder, by its name there.
pub struct WebDavFile {
    pub name: String,
}

// Merging stays the app's, as for a folder, until it moves onto SyncKit's
// class A (its spec §6.1) for every store at once.
impl Remote for WebDavFile {
    /// From the folder's listing, which carries each file's ETag, so an
    /// unchanged file is not downloaded to learn it is unchanged.
    fn revision(&self) -> Result<Option<String>, RemoteError> {
        let store = store()?;
        let listed = store.list("").map_err(failed)?.into_iter().find(|e| e.name == self.name);
        match listed {
            None => Ok(None),
            Some(entry) => match entry.revision {
                Some(revision) => Ok(Some(revision_text(revision))),
                // A server without ETags: the content is the revision.
                None => self.download().map(|(_, revision)| Some(revision)),
            },
        }
    }

    fn download(&self) -> Result<(Vec<u8>, String), RemoteError> {
        let (bytes, revision) = store()?.get(&self.name).map_err(failed)?;
        Ok((bytes, revision_text(revision)))
    }

    /// The server refuses the write unless the file is still at `expected`
    /// (`If-Match`; `If-None-Match: *` for a new one).
    fn upload(&self, bytes: &[u8], expected: Option<&str>) -> Result<String, RemoteError> {
        let when = expected.map_or(Precondition::IfAbsent, |text| Precondition::IfMatch(revision_of(text)));
        store()?.put(&self.name, bytes, when).map(revision_text).map_err(failed)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_public_server_over_plain_http_is_refused_before_anything_is_sent() {
        let login = Login { address: "http://example.com/sync".into(), user: "me".into(), password: "secret".into() };
        let Err(RemoteError::Failed(message)) = open(&login) else { panic!("plain http to the internet was taken") };
        assert!(message.contains("https"), "{message}");
    }

    #[test]
    fn a_login_in_the_address_is_refused() {
        let login = Login { address: "https://me:secret@nas.local/sync".into(), user: String::new(), password: String::new() };
        let Err(RemoteError::Failed(message)) = open(&login) else { panic!("a login in the address was taken") };
        assert!(!message.contains("secret"), "the password shows up in the message: {message}");
    }

    #[test]
    fn without_a_login_the_store_asks_to_connect() {
        assert!(matches!(WebDavFile { name: "base.kdbx".into() }.revision(), Err(RemoteError::SignIn(_))));
    }
}
