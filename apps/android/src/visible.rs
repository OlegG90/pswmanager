//! A synced database's visible copy (`docs/spec-android.md`): the working copy
//! written into a folder the user picked, after every change, so the user sees
//! the database and can back it up. There is one, whatever the number of
//! services. It is never read back (other devices use the services), and never
//! written over a change something else made to it.

use crate::documents::Documents;
use pswm_core::dbfile::{hash_hex, BAK};
use pswm_core::documents::DocumentStore;
use pswm_core::remote::Location;
use pswm_core::store::{Remote, Store};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use tauri::{AppHandle, Manager, Wry};

/// Where it is kept in the state file (the phone has one database).
const KEY: &str = "visibleCopy";

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct VisibleCopy {
    /// The folder the user picked, and its name for messages.
    folder: String,
    folder_name: String,
    /// The file's name there.
    name: String,
    /// The file, as last found or made.
    uri: String,
    /// The hash of what the app wrote there last; `None` before the first write.
    written: Option<String>,
}

fn get(store: &Store) -> Option<VisibleCopy> {
    store.read(|s| s.settings.get(KEY).cloned()).and_then(|v| serde_json::from_value(v).ok())
}

fn set(store: &Store, copy: Option<&VisibleCopy>) -> Result<(), String> {
    store
        .update(|s| match copy {
            Some(copy) => {
                s.settings.insert(KEY.into(), serde_json::to_value(copy).unwrap_or(Value::Null));
            }
            None => {
                s.settings.remove(KEY);
            }
        })
        .map_err(|e| format!("Cannot save the copy's place: {e}"))
}

/// Whether the visible copy is there and holds what the working copy does.
pub fn has_everything(app: &AppHandle) -> bool {
    let Some(copy) = get(&app.state::<Store>()) else { return false };
    let there = app.state::<Documents<Wry>>().read(&copy.uri).ok().flatten();
    there.is_some_and(|there| working(app).ok().flatten() == Some(there))
}

/// Whether `folder` already has a file named `name` (the screen says it will
/// be kept as `.bak` first).
#[tauri::command]
pub async fn copy_name_taken(app: AppHandle, folder: String, name: String) -> Result<bool, String> {
    crate::app::off_main(move || Ok(app.state::<Documents<Wry>>().find(&folder, &name)?.is_some())).await
}

/// Makes `folder` the place of the database's visible copy and writes it; a
/// different file of the same name there is kept as `<name>.bak` first.
pub fn place(app: &AppHandle, folder: &str, folder_name: &str, name: &str) -> Result<(), String> {
    let documents = app.state::<Documents<Wry>>();
    let uri = documents.child(folder, name)?;
    if let Some(there) = documents.read(&uri)?.filter(|b| !b.is_empty()) {
        if Some(hash_hex(&there)) != working(app)?.map(|w| hash_hex(&w)) {
            documents.write(&documents.child(folder, &format!("{name}{BAK}"))?, &there)?;
        }
    }
    let mut copy = VisibleCopy { folder: folder.into(), folder_name: folder_name.into(), name: name.into(), uri, written: None };
    let result = write(app, &mut copy);
    set(&app.state::<Store>(), Some(&copy))?;
    result
}

/// The folder the visible copy is in, if there is one.
pub fn folder_name(store: &Store) -> Option<String> {
    get(store).map(|c| c.folder_name)
}

/// Forgets the visible copy's place; the file stays.
pub fn forget(store: &Store) -> Result<(), String> {
    set(store, None)
}

/// Once no service is left: the visible copy is the database's own file from
/// now on, a document it syncs with like a local file, as it was last written
/// there, so changes the copy lacks go there at the next sync and a change
/// something else made to it is merged. It stays so beside services connected
/// later. Without a copy the database syncs with nothing.
pub fn becomes_the_file(store: &Store) -> Result<(), String> {
    let Some(copy) = get(store).filter(|_| store.read(|s| s.services.is_empty())) else { return Ok(()) };
    store
        .update(|s| {
            if let Some(known) = s.current_mut() {
                known.set_own_file(Remote {
                    location: Location::Document { uri: copy.uri, name: copy.name },
                    revision: copy.written.clone(),
                    synced: copy.written,
                });
            }
            s.settings.remove(KEY);
        })
        .map_err(|e| format!("Cannot save the change: {e}"))
}

fn working(app: &AppHandle) -> Result<Option<Vec<u8>>, String> {
    let Some(file) = app.state::<Store>().read(|s| s.current.clone()) else { return Ok(None) };
    std::fs::read(&file).map(Some).map_err(|e| format!("Cannot read the working copy: {e}"))
}

/// Writes the working copy into the visible copy when they differ (after a
/// sync or a save): `None` when that went well or there is no visible copy,
/// else what went wrong.
pub fn refresh(app: &AppHandle) -> Option<String> {
    let store = app.state::<Store>();
    let before = get(&store)?;
    let mut copy = before.clone();
    let result = write(app, &mut copy);
    // The state file is saved only when the copy's place or hash changed.
    let saved = if copy == before { Ok(()) } else { set(&store, Some(&copy)) };
    saved.err().or(result.err())
}

/// The working copy into `copy`, unless it is the same already or something
/// else changed it since the app last wrote it. A file the user removed is
/// made again at the next change.
fn write(app: &AppHandle, copy: &mut VisibleCopy) -> Result<(), String> {
    let Some(bytes) = working(app)? else { return Ok(()) };
    let hash = hash_hex(&bytes);
    // Most syncs change nothing (the periodic one above all): the working copy
    // is then what the app wrote last, and the file is not read through SAF.
    if copy.written.as_ref() == Some(&hash) {
        return Ok(());
    }
    let documents = app.state::<Documents<Wry>>();
    let there = documents.read(&copy.uri)?.map(|b| hash_hex(&b));
    if there.as_ref() == Some(&hash) {
        copy.written = Some(hash);
        return Ok(());
    }
    match there {
        None => copy.uri = documents.child(&copy.folder, &copy.name)?,
        Some(_) if copy.written.is_some() && there != copy.written => {
            return Err(format!("The copy in {} was changed by something else, so it is not updated", copy.folder_name));
        }
        Some(_) => {}
    }
    documents.write(&copy.uri, &bytes)?;
    if documents.read(&copy.uri)?.as_deref() != Some(&bytes) {
        return Err(format!("The copy in {} did not read back as written", copy.folder_name));
    }
    copy.written = Some(hash);
    Ok(())
}
