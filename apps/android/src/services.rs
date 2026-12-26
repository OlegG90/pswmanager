//! The services the database is kept in (`docs/spec-android.md`, *Syncing with
//! every connected service*): connected and disconnected, and the questions a
//! file met there raises. The syncs themselves run in `syncing`; what they do
//! is `pswm_core::services`'.

use crate::app::{off_main, status_of, Status};
use crate::database::{key, read_key_file, NewKeyFile};
use crate::documents::Picked;
use crate::syncing::{alone, forget, start, sync_and_wait};
use pswm_core::join::{self, Answer};
use pswm_core::remote::{CloudFile, Service};
use pswm_core::services::{self, Going, Services, Step};
use pswm_core::session::Session;
use pswm_core::store::Store;
use tauri::{AppHandle, Emitter, Manager, State};
use zeroize::Zeroizing;

/// The question the person is answering; the phone names a key file by its document.
pub type Asking = services::Asking<Picked>;

/// Connects a service, signed in to already: the database is kept there from
/// now on, at once while it is unlocked.
#[tauri::command(async)]
pub fn connect_service(app: AppHandle, service: Service) -> Result<Status, String> {
    let store = app.state::<Store>();
    services::connect(&store, service)?;
    start(app.clone());
    Ok(status_of(&store, &app.state::<Session>()))
}

/// Whether the database has changes `service` lacks, by its title, to say before disconnecting it.
#[tauri::command(async)]
pub fn disconnect_preview(store: State<Store>, service: Service) -> Vec<String> {
    services::behind_there(&store, &service)
}

/// Forgets a service and signs out of it; the file there stays. After the last
/// one the visible copy is the database's file.
#[tauri::command]
pub async fn disconnect_service(app: AppHandle, service: Service) -> Result<Status, String> {
    off_main(move || {
        let store = app.state::<Store>();
        alone(&app, || {
            services::disconnect(&store, &service)?;
            crate::visible::becomes_the_file(&store)
        })?;
        forget(&app);
        start(app.clone());
        Ok(status_of(&store, &app.state::<Session>()))
    })
    .await
}

/// Turns *Sync this database* on or off; its files in the services stay as they are.
#[tauri::command]
pub async fn set_database_sync(app: AppHandle, on: bool) -> Result<Status, String> {
    off_main(move || {
        let store = app.state::<Store>();
        alone(&app, || services::set_sync(&store, on))?;
        forget(&app);
        start(app.clone());
        Ok(status_of(&store, &app.state::<Session>()))
    })
    .await
}

/// What the person has to agree to before the database goes to every service;
/// empty when there is nothing to ask.
#[tauri::command(async)]
pub fn every_service_plan(store: State<Store>) -> Vec<Going> {
    services::plan(&store)
}

/// The person agreed: the database is kept in every service.
#[tauri::command(async)]
pub fn start_every_service(app: AppHandle) -> Result<(), String> {
    services::start(&app.state::<Store>())?;
    start(app);
    Ok(())
}

/// Looks at the database's file in `service` and says what it asks.
#[tauri::command]
pub async fn ask_about_service(app: AppHandle, service: Service) -> Result<Step, String> {
    step(app, move |_, asking, store, session| asking.ask(store, session, &service)).await
}

/// The files of other names in `service` the database may be joined with.
#[tauri::command]
pub async fn service_files(app: AppHandle, service: Service) -> Result<Vec<CloudFile>, String> {
    off_main(move || join::choices(&app.state::<Store>(), &app.state::<Session>(), &service).map_err(services::message)).await
}

/// Joins the database with `file`, one of [service_files].
#[tauri::command]
pub async fn choose_service_file(app: AppHandle, service: Service, file: CloudFile) -> Result<Step, String> {
    step(app, move |_, asking, store, session| asking.choose(store, session, &service, file)).await
}

/// The master password and / or key file of the file question `id` is about.
#[tauri::command]
pub async fn give_service_key(app: AppHandle, id: u64, password: String, key_file: NewKeyFile) -> Result<Step, String> {
    let password = Zeroizing::new(password);
    step(app, move |app, asking, store, session| {
        let key_file = key_file.chosen(crate::app::key_file(store));
        let content = key_file.as_ref().map(|picked| read_key_file(app, picked)).transpose()?;
        asking.give_key(store, session, id, key(&password, content.as_ref())?, key_file)
    })
    .await
}

/// What to do with the file question `id` is about.
#[tauri::command]
pub async fn answer_service(app: AppHandle, id: u64, answer: Answer) -> Result<Step, String> {
    step(app, move |_, asking, store, session| asking.answer(store, session, id, answer)).await
}

/// Deletes the file chosen by hand from its service, once the database went there.
#[tauri::command]
pub async fn delete_leftover(app: AppHandle) -> Result<(), String> {
    off_main(move || {
        sync_and_wait(&app);
        alone(&app, || app.state::<Asking>().delete(&app.state()))
    })
    .await
}

/// One step of a joining, while no sync runs. Once the database moved with it,
/// the page reads it again, the sync that sends it runs, and the database may
/// take the key given.
async fn step(app: AppHandle, take: impl FnOnce(&AppHandle, &Asking, &Store, &Session) -> Result<Step, String> + Send + 'static) -> Result<Step, String> {
    off_main(move || {
        let (asking, store, session) = (app.state::<Asking>(), app.state::<Store>(), app.state::<Session>());
        let (step, moved) = alone(&app, || Ok(services::step_and_moved(&store, || take(&app, &asking, &store, &session))))?;
        if moved {
            // The other database may be the open one now, or merged into it.
            let _ = app.emit("database-changed", ());
            app.state::<Services>().look_again(&store);
            // The key follows the newer change with the sync's merge, waited
            // for so that the page finds it done.
            if asking.key_waits() { sync_and_wait(&app) } else { start(app.clone()) }
        }
        step
    })
    .await
}
