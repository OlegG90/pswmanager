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
    let config = WebDavConfig { address: login.address.clone(), user: login.user.clone(), password: Secret::new(login.password.clone()) };
    synckit::WebDav::new(&config).map_err(RemoteError::Failed)
}

/// The login kept, if there is one.
fn kept() -> Option<Login> {
    let text = secrets::read(CREDENTIAL)?;
    serde_json::from_str(&text).ok()
}

/// A store error as the sync shows it. SyncKit takes 401 and 403 alike as a
/// login turned down; only 401 is one, and asks to connect again, where the
/// clouds ask to sign in again. A 403 is a login that may read the folder
/// but not write there (a read-only share, say): connecting again won't help.
// SYNCKIT-CANDIDATE: a store error that tells a login turned down (401) from one
// that may not do this (403).
fn failed(e: synckit::StoreError) -> RemoteError {
    let forbidden = e.message.contains("(403)");
    match remote_error(e) {
        RemoteError::SignIn(_) if forbidden => {
            RemoteError::Failed("The WebDAV server does not let this login write to the folder (403): check its permissions on the server".into())
        }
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

/// Whether `address` names a host on the home network, which Android 17 lets
/// the app reach only once the user allows it: a private or link-local
/// address, or a name without a domain, or under `.local`, `.lan`,
/// `.home.arpa` or `.internal`. A Tailscale address goes through its VPN.
/// Android asks the user before the app reaches such a host.
pub fn on_home_network(address: &str) -> bool {
    let rest = address.trim().split_once("://").map_or(address.trim(), |(_, rest)| rest);
    let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
    let host = match authority.strip_prefix('[') {
        Some(v6) => v6.split(']').next().unwrap_or(""),
        None => authority.rsplit_once(':').map_or(authority, |(host, _)| host),
    }
    .trim_end_matches('.')
    .to_ascii_lowercase();
    match host.parse::<std::net::IpAddr>() {
        Ok(std::net::IpAddr::V4(ip)) => ip.is_private() || ip.is_link_local(),
        Ok(std::net::IpAddr::V6(ip)) => (ip.segments()[0] & 0xfe00) == 0xfc00 || (ip.segments()[0] & 0xffc0) == 0xfe80,
        Err(_) => !host.contains('.') || [".local", ".lan", ".home.arpa", ".internal"].iter().any(|d| host.ends_with(d)),
    }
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

    #[test]
    fn a_login_that_may_not_write_is_told_from_one_turned_down() {
        use synckit::{Kind, StoreError};
        let forbidden = failed(StoreError::new(Kind::SignIn, "WebDAV upload failed (403): Forbidden"));
        assert!(matches!(&forbidden, RemoteError::Failed(m) if m.contains("403")), "{forbidden:?}");
        let refused = failed(StoreError::new(Kind::SignIn, "WebDAV upload failed (401): Unauthorized"));
        assert!(matches!(refused, RemoteError::SignIn(_)), "{refused:?}");
    }

    #[test]
    fn a_home_server_is_told_from_one_on_the_internet() {
        for home in ["http://192.168.1.20:5000/PswManager", "https://nas:5006", "http://nas.local/dav", "http://10.0.0.2", "http://[fe80::1]:8080/"] {
            assert!(on_home_network(home), "{home}");
        }
        for away in ["https://dav.example.com/PswManager", "http://100.101.102.103/dav", "https://nas.tail1234.ts.net/", "https://203.0.113.5"] {
            assert!(!on_home_network(away), "{away}");
        }
    }
}
