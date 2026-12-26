//! Every database in every connected service: which services the current
//! database still has to join, what the last syncs did in each, and the
//! questions a file met there raises ([crate::join]). The apps show what this
//! says; the syncs in the services it has are [crate::sync_all]'s.

use crate::join::{self, Answer, Leftover, Meeting, Met, Side};
use crate::remote::{CloudFile, Location, Service};
use crate::session::Session;
use crate::store::{Known, State, Store};
use crate::sync::{self, behind, merged_entries, Outcome, SyncError};
use crate::sync_all::{sync_all, Pass};
use crate::vault;
use chrono::{DateTime, Local};
use keepass::DatabaseKey;
use serde::Serialize;
use std::path::PathBuf;
use std::sync::Mutex;

/// What the last sync did in a service.
struct Seen {
    service: Service,
    result: Result<Outcome, SyncError>,
    at: DateTime<Local>,
    /// Since when it is offline, while it is.
    since: DateTime<Local>,
}

/// A file met in a service the database has not joined, which waits for the
/// person: it is not read again while it stays as it was.
struct Refused {
    service: Service,
    location: Location,
    revision: String,
    why: SyncError,
}

/// The current database's services, as the last syncs left them.
#[derive(Default)]
pub struct Services {
    seen: Mutex<Vec<Seen>>,
    refused: Mutex<Vec<Refused>>,
}

/// How a service stands, for its dot.
#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Standing {
    Good,
    Waiting,
    Bad,
}

/// What the person has to do for a service to go on.
#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Needs {
    SignIn,
    /// The master password or key file of the file there.
    Key,
    /// What to do with the two databases.
    Decision,
}

/// A connected service, as the settings list it for the current database.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ServiceStatus {
    pub service: Service,
    /// "Dropbox", "Folder Passwords".
    pub title: String,
    /// With the folder's path or the server's address.
    pub name: String,
    pub text: String,
    pub standing: Standing,
    pub needs: Option<Needs>,
    /// Whether the current database may be joined with a file of another name there.
    pub joinable: bool,
}

impl Services {
    /// One sync of the current database with every connected service: those it
    /// has a file in, then, while it is unlocked, those it has to join.
    pub fn sync(&self, store: &Store, session: &Session) -> Pass {
        let mut pass = sync_all(store, session);
        let missing = store.read(|s| s.current().map(|d| s.missing(d)).unwrap_or_default());
        let met = if session.is_unlocked() { self.join(store, session, missing) } else { self.unmet(missing) };
        if met.iter().any(|(_, result)| result.is_none()) {
            pass.then(sync_all(store, session));
        }
        let name = store.read(|s| s.current().map(Known::sync_name)).unwrap_or_default();
        for (service, result) in met {
            if let Some(result) = result {
                pass.add_unjoined(service.file(&name), result);
            }
        }
        self.note(&pass);
        pass
    }

    /// Joins the database with the services `missing`, all at once: what keeps
    /// it from each, `None` for one it joined.
    fn join(&self, store: &Store, session: &Session, missing: Vec<Service>) -> Vec<(Service, Option<Result<Outcome, SyncError>>)> {
        std::thread::scope(|threads| {
            let joining: Vec<_> = missing.into_iter().map(|service| (service.clone(), threads.spawn(move || self.join_one(store, session, &service)))).collect();
            let failed = || Err(SyncError::Failed("Something went wrong".into()));
            joining.into_iter().map(|(service, one)| (service, one.join().unwrap_or_else(|_| failed()).err().map(Err))).collect()
        })
    }

    fn join_one(&self, store: &Store, session: &Session, service: &Service) -> Result<(), SyncError> {
        sync::service_on(store, service)?;
        let before = {
            let refused = self.refused.lock().unwrap();
            refused.iter().find(|r| r.service == *service).map(|r| (r.location.clone(), r.revision.clone(), r.why.clone()))
        };
        if let Some((location, revision, why)) = before {
            if location.open().revision()? == Some(revision) {
                return Err(why);
            }
            self.refused.lock().unwrap().retain(|r| r.service != *service);
        }
        let (met, why) = match join::join(store, session, service)? {
            Meeting::Joined(_) => return Ok(()),
            Meeting::Several(files) => return Err(SyncError::Failed(several(&files))),
            Meeting::OtherKey(met) => (met, SyncError::OtherKey),
            Meeting::OtherDatabase(met) => (met, SyncError::OtherDatabase),
        };
        let refused = Refused { service: service.clone(), location: met.location.clone(), revision: met.revision().into(), why: why.clone() };
        self.refused.lock().unwrap().push(refused);
        Err(why)
    }

    /// The services `missing` while the database is locked: as they were, or
    /// waiting for the unlock.
    fn unmet(&self, missing: Vec<Service>) -> Vec<(Service, Option<Result<Outcome, SyncError>>)> {
        let seen = self.seen.lock().unwrap();
        let last = |service: &Service| seen.iter().find(|s| s.service == *service && s.result.is_err()).map(|s| s.result.clone());
        missing.into_iter().map(|service| (service.clone(), Some(last(&service).unwrap_or(Ok(Outcome::WaitingForUnlock))))).collect()
    }

    fn note(&self, pass: &Pass) {
        let now = Local::now();
        let offline = |result: &Result<Outcome, SyncError>| matches!(result, Err(SyncError::Offline(_)));
        let mut seen = self.seen.lock().unwrap();
        for one in pass.services() {
            let Some(service) = one.location.service() else { continue };
            let before = seen.iter().position(|s| s.service == service).map(|at| seen.remove(at));
            let since = before.filter(|b| offline(&b.result) && offline(&one.result)).map_or(now, |b| b.since);
            seen.push(Seen { service, result: one.result.clone(), at: now, since });
        }
    }

    /// Reads again the files refused before: the person asked to sync, gave a
    /// key, or unlocked the database.
    pub fn look_again(&self, store: &Store) {
        self.refused.lock().unwrap().clear();
        sync::check_again(store);
    }

    /// Forgets what the syncs did: another database is the current one, or
    /// where this one syncs changed.
    pub fn forget(&self) {
        self.seen.lock().unwrap().clear();
        self.refused.lock().unwrap().clear();
    }

    /// The connected services and how the current database stands in each.
    pub fn list(&self, store: &Store) -> Vec<ServiceStatus> {
        let (services, known, started) = store.read(|s| (s.services.clone(), s.current().cloned(), s.every_service));
        let seen = self.seen.lock().unwrap();
        // Reads the whole file: only when some row says it.
        let waiting: Vec<_> = known.as_ref().filter(|d| !d.sync_off && !seen.is_empty()).map(behind).unwrap_or_default().iter().filter_map(Location::service).collect();
        let status = |service: Service| {
            // Nothing goes anywhere new before the person agreed, nor to the
            // folder the database's own file is in.
            let joinable = known.as_ref().is_some_and(|d| !d.sync_off && (d.file_in(&service).is_some() || started && !d.lives_in(&service)));
            let last = seen.iter().find(|s| s.service == service);
            let (text, standing, needs) = match &known {
                None => (String::new(), Standing::Waiting, None),
                Some(known) if known.sync_off => ("This database is kept out of it".into(), Standing::Waiting, None),
                Some(known) if known.file_in(&service).is_none() && known.lives_in(&service) => {
                    ("This database's own file is in this folder".into(), Standing::Good, None)
                }
                Some(known) if known.file_in(&service).is_none() && !started => ("This database is not there yet".into(), Standing::Waiting, None),
                Some(known) => match last {
                    Some(last) => last.describe(known.file_in(&service).is_some(), waiting.contains(&service)),
                    None => ("Not checked yet".into(), Standing::Waiting, None),
                },
            };
            ServiceStatus { title: service.title(), name: service.describe(), text, standing, needs, joinable, service }
        };
        services.into_iter().map(status).collect()
    }
}

impl Seen {
    /// What the last sync did, for the service's row; `joined`: the database
    /// has a file there, `waiting`: which lacks changes made here.
    fn describe(&self, joined: bool, waiting: bool) -> (String, Standing, Option<Needs>) {
        let at = self.at.format("%H:%M");
        let and_waiting = |text: String| if waiting { format!("{text} — changes waiting") } else { text };
        match &self.result {
            Ok(Outcome::Merged(changed)) => (and_waiting(format!("{} at {at}", merged_entries(changed))), Standing::Good, None),
            Ok(Outcome::WaitingForUnlock) if joined => ("Changes there are merged at the next unlock".into(), Standing::Waiting, None),
            Ok(Outcome::WaitingForUnlock) => ("Joined when the database is unlocked".into(), Standing::Waiting, None),
            Ok(Outcome::Paused) => (and_waiting("Turned off in Settings › Modules".into()), Standing::Waiting, None),
            Ok(_) => (and_waiting(format!("Synced {at}")), Standing::Good, None),
            Err(SyncError::Offline(_)) => (and_waiting(format!("Offline since {}", self.since.format("%H:%M"))), Standing::Waiting, None),
            Err(SyncError::SignIn(_)) => (and_waiting("Sign in again".into()), Standing::Bad, Some(Needs::SignIn)),
            Err(SyncError::OtherKey) => ("Its file has another master password or key file".into(), Standing::Bad, Some(Needs::Key)),
            Err(SyncError::OtherDatabase) => ("Another database is there under this name".into(), Standing::Bad, Some(Needs::Decision)),
            Err(SyncError::Failed(message)) => (message.clone(), Standing::Bad, None),
        }
    }
}

/// The status line's words for a sync with every service, and whether it is a problem.
pub fn summary(store: &Store, pass: &Pass) -> (String, bool) {
    let Some(shown) = pass.shown() else { return (String::new(), false) };
    let title = shown.location.service().map_or_else(|| shown.location.name().to_string(), |s| s.title());
    let time = Local::now().format("%H:%M");
    match &shown.result {
        Ok(Outcome::Merged(changed)) => (format!("{} from {title} at {time}", merged_entries(changed)), false),
        Ok(Outcome::WaitingForUnlock) => (format!("{title} waits for the next unlock"), false),
        Ok(Outcome::Paused) => (format!("{title} is turned off in Settings › Modules"), true),
        Ok(_) => (format!("Synced {time}"), false),
        Err(SyncError::Offline(_)) if pass.in_step() > 0 => {
            let offline = pass.services().iter().filter(|s| matches!(s.result, Err(SyncError::Offline(_)))).filter_map(|s| s.location.service()).map(|s| s.title());
            (format!("Synced with {} of {} — {} offline", pass.in_step(), pass.services().len(), offline.collect::<Vec<_>>().join(", ")), true)
        }
        Err(SyncError::Offline(_)) if store.read(|s| s.current().is_some_and(sync::is_pending)) => ("Changes waiting — offline".into(), true),
        Err(SyncError::Offline(_)) => ("Offline".into(), true),
        Err(SyncError::SignIn(_)) => (format!("{title}: sign in again"), true),
        Err(SyncError::OtherKey) => (format!("{title}: its file has another password"), true),
        Err(SyncError::OtherDatabase) => (format!("{title}: another database is there"), true),
        Err(SyncError::Failed(message)) => (format!("{title}: {message}"), true),
    }
}

/// Several files that go by one name, for the person to leave one of.
fn several(files: &[CloudFile]) -> String {
    let names: Vec<_> = files.iter().map(|f| f.name.as_str()).collect();
    format!("{} files go by this name there ({}): rename or delete all but one", files.len(), names.join(", "))
}

/// Where a database goes once every database is kept in every service.
#[derive(Debug, PartialEq, Serialize)]
pub struct Going {
    pub database: String,
    /// The services it syncs with, and those it joins.
    pub now: Vec<String>,
    pub also: Vec<String>,
}

/// What changes for the databases once each is kept in every service, for the
/// person to agree to; empty when they did, or when nothing changes, which is
/// then settled without asking.
pub fn plan(store: &Store) -> Result<Vec<Going>, String> {
    let names = |services: Vec<Service>| services.iter().map(Service::describe).collect::<Vec<_>>();
    let going = store.read(|s| {
        if s.every_service {
            return Vec::new();
        }
        let of = |d: &Known| Going { database: d.title(), now: names(d.syncing().iter().filter_map(|r| r.location.service()).collect()), also: names(s.not_in(d)) };
        s.databases.iter().map(of).collect()
    });
    if going.iter().all(|g| g.also.is_empty()) {
        start(store)?;
        return Ok(Vec::new());
    }
    Ok(going)
}

/// From now on every database is kept in every connected service.
pub fn start(store: &Store) -> Result<(), String> {
    store
        .update_if(|s| !std::mem::replace(&mut s.every_service, true))
        .map_err(|e| format!("Cannot save the choice: {e}"))
}

/// Refused until the person agreed that databases go to every service.
fn agreed(store: &Store) -> Result<(), String> {
    store.read(|s| s.every_service).then_some(()).ok_or_else(|| "Say first that databases may go to every service".into())
}

/// Connects `service`: every database is kept there from now on.
pub fn connect(store: &Store, service: Service) -> Result<(), String> {
    sync::service_on(store, &service).map_err(message)?;
    agreed(store)?;
    store
        .update_if(|s| {
            let new = !s.services.contains(&service);
            if new {
                s.services.push(service);
            }
            new
        })
        .map_err(|e| format!("Cannot save the service: {e}"))
}

/// The databases with changes `service` lacks.
pub fn behind_there(store: &Store, service: &Service) -> Vec<String> {
    let databases = store.read(|s| s.databases.clone());
    let lacks = |d: &&Known| behind(d).iter().any(|l| l.service().as_ref() == Some(service));
    databases.iter().filter(lacks).map(Known::title).collect()
}

/// Forgets `service` for every database and signs out of it; the files there
/// stay as they are.
pub fn disconnect(store: &Store, service: &Service) -> Result<(), String> {
    let mut left = Vec::new();
    store.update(|s| left = s.disconnect(service)).map_err(|e| format!("Cannot save the services: {e}"))?;
    left.iter().for_each(|(file, location)| crate::file_sync::forget(store, file, location));
    if let Service::Cloud { cloud } = service {
        cloud.sign_out();
    }
    Ok(())
}

/// Why a service did not do what the person asked, in words.
pub fn message(e: SyncError) -> String {
    match e {
        SyncError::Offline(message) | SyncError::SignIn(message) | SyncError::Failed(message) => message,
        SyncError::OtherKey => crate::syncs::OTHER_KEY.into(),
        SyncError::OtherDatabase => crate::syncs::OTHER_DATABASE.into(),
    }
}

/// One of the two files a question is about, for the window.
#[derive(Debug, Serialize)]
pub struct FileSide {
    name: String,
    size: usize,
    entries: Option<usize>,
    /// RFC 3339; `None` when it is not known.
    changed: Option<String>,
}

impl From<&Side> for FileSide {
    fn from(side: &Side) -> Self {
        let changed = side.changed.map(|t| t.and_utc().to_rfc3339());
        FileSide { name: side.name.clone(), size: side.size, entries: side.entries, changed }
    }
}

/// A file met in a service, for the person to say what to do with it.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Question {
    /// The answer names it: another file may have been met meanwhile.
    id: u64,
    /// The service, as [Service::title].
    service: String,
    ours: FileSide,
    theirs: FileSide,
    /// Whether this device's is the older one, when that can be told.
    ours_is_older: Option<bool>,
}

impl Question {
    fn of(met: &Met, id: u64) -> Question {
        let service = met.location.service().map_or_else(|| met.location.name().to_string(), |s| s.title());
        Question { id, service, ours: (&met.ours).into(), theirs: (&met.theirs).into(), ours_is_older: met.ours_is_older() }
    }
}

/// Where the joining the person started got to.
#[derive(Debug, Serialize)]
#[serde(tag = "step", rename_all = "camelCase")]
pub enum Step {
    Joined {
        /// The copy kept of a file that gave way.
        kept: Option<String>,
        /// The file chosen by hand, to delete or leave ([Asking::delete]).
        leftover: Option<String>,
    },
    /// The file is on another key: it is given ([Asking::give_key]), or the
    /// file is replaced.
    Key { question: Question },
    /// Another database ([Asking::answer]).
    Database { question: Question },
    /// Several files go by the name: said in words.
    Several { message: String },
}

/// A key given for a file met, and its key file.
pub type GivenKey = (DatabaseKey, Option<PathBuf>);

#[derive(Default)]
struct Asked {
    /// Of the last question.
    id: u64,
    met: Option<Met>,
    /// The key given for `met`.
    key: Option<GivenKey>,
    /// The key given for a file joined since, which the database may take at a
    /// sync ([Asking::key_taken]).
    joined_key: Option<GivenKey>,
    leftover: Option<Leftover>,
}

/// The question the person is answering, one at a time. It may hold a key:
/// the app forgets it when the database locks.
#[derive(Default)]
pub struct Asking(Mutex<Asked>);

impl Asking {
    /// Looks at the file in `service` afresh and says what it asks.
    pub fn ask(&self, store: &Store, session: &Session, service: &Service) -> Result<Step, String> {
        self.may_join(store, service)?;
        self.step(session, join::join(store, session, service))
    }

    /// Joins with `file`, one of another name, chosen by hand ([join::choose]).
    pub fn choose(&self, store: &Store, session: &Session, service: &Service, file: CloudFile) -> Result<Step, String> {
        self.may_join(store, service)?;
        self.step(session, join::choose(store, session, service, file))
    }

    /// Lets go of the last question; refused where the database has no file and
    /// the person did not agree yet that it may go there.
    fn may_join(&self, store: &Store, service: &Service) -> Result<(), String> {
        let mut asked = self.0.lock().unwrap();
        (asked.met, asked.key, asked.leftover) = (None, None, None);
        let joined = store.read(|s| s.current().is_some_and(|d| d.file_in(service).is_some()));
        if joined { Ok(()) } else { agreed(store) }
    }

    /// The key of the file question `id` is about; one that does not open it is asked for again.
    pub fn give_key(&self, store: &Store, session: &Session, id: u64, password: Option<&str>, key_file: Option<PathBuf>) -> Result<Step, String> {
        let key = vault::key(password, key_file.as_deref()).map_err(|e| e.to_string())?;
        let met = self.met(id)?;
        self.0.lock().unwrap().key = Some((key.clone(), key_file));
        self.step(session, join::with_key(store, session, met, key))
    }

    /// What to do with the two files question `id` is about.
    pub fn answer(&self, store: &Store, session: &Session, id: u64, answer: Answer) -> Result<Step, String> {
        let met = self.met(id)?;
        self.step(session, join::answer(store, session, met, answer).map(Meeting::Joined))
    }

    /// Deletes the file chosen by hand from its service, once the database is there.
    pub fn delete(&self, store: &Store) -> Result<(), String> {
        let leftover = self.0.lock().unwrap().leftover.take().ok_or("There is nothing to delete any more")?;
        join::delete(store, &leftover).map_err(|e| {
            // Out of reach, say: the person may try again.
            self.0.lock().unwrap().leftover = Some(leftover);
            message(e)
        })
    }

    /// Whether a key given for a file joined waits for the sync that decides
    /// if the database takes it.
    pub fn key_waits(&self) -> bool {
        self.0.lock().unwrap().joined_key.is_some()
    }

    /// The database took the key given for a file, at the sync just done: says
    /// so once, with its key file. A sync that reached nothing leaves it for a
    /// later one.
    pub fn key_taken(&self, session: &Session) -> Option<Option<PathBuf>> {
        let mut asked = self.0.lock().unwrap();
        let (key, _) = asked.joined_key.as_ref()?;
        if !matches!(session.read(|v| v.uses_key(key)), Ok(Ok(true))) {
            return None;
        }
        asked.joined_key.take().map(|(_, key_file)| key_file)
    }

    pub fn forget(&self) {
        let mut asked = self.0.lock().unwrap();
        *asked = Asked { id: asked.id, ..Asked::default() };
    }

    fn met(&self, id: u64) -> Result<Met, String> {
        let mut asked = self.0.lock().unwrap();
        let met = if asked.id == id { asked.met.take() } else { None };
        met.ok_or_else(|| "The question is not open any more: look at the service again".into())
    }

    fn step(&self, session: &Session, meeting: Result<Meeting, SyncError>) -> Result<Step, String> {
        let mut asked = self.0.lock().unwrap();
        asked.id += 1;
        let (step, met) = match meeting.map_err(message)? {
            Meeting::Joined(joined) => {
                let leftover = joined.leftover.as_ref().map(|l| l.location.file_name());
                asked.leftover = joined.leftover;
                if let Some(key) = asked.key.take() {
                    asked.joined_key = Some(key);
                }
                (Step::Joined { kept: joined.kept.map(|p| p.display().to_string()), leftover }, None)
            }
            Meeting::Several(files) => (Step::Several { message: several(&files) }, None),
            Meeting::OtherKey(met) => (Step::Key { question: Question::of(&met, asked.id) }, Some(met)),
            Meeting::OtherDatabase(met) => (Step::Database { question: Question::of(&met, asked.id) }, Some(met)),
        };
        asked.met = met.map(|met| *met);
        // Locked meanwhile: the lock forgot the question before it was here.
        if !session.is_unlocked() {
            *asked = Asked { id: asked.id, ..Asked::default() };
        }
        Ok(step)
    }
}

impl State {
    /// The connected services `known` has no file in, whether or not it may
    /// join them yet: none while its sync is off, another database has its
    /// name, or for the folder its own file is in.
    fn not_in(&self, known: &Known) -> Vec<Service> {
        if known.sync_off || self.name_taken_by(&known.file).is_some() {
            return Vec::new();
        }
        self.lacking(known)
    }

    fn lacking(&self, known: &Known) -> Vec<Service> {
        self.services.iter().filter(|s| known.file_in(s).is_none() && !known.lives_in(s)).cloned().collect()
    }

    /// The services `known` has to join. One whose name another database has
    /// is told so by the joining.
    pub(crate) fn missing(&self, known: &Known) -> Vec<Service> {
        if !self.every_service || known.sync_off {
            return Vec::new();
        }
        self.lacking(known)
    }

    /// Whether the current database syncs: it has a file in a service, or is to join one.
    pub fn syncs(&self) -> bool {
        self.current().is_some_and(|d| !d.syncing().is_empty() || !self.missing(d).is_empty())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sync::tests::{key, rewrite, setup, Setup};
    use crate::vault::Vault;
    use keepass::db::fields;
    use std::fs;
    use std::path::Path;

    /// A database in step with one folder, and a second folder, not connected yet.
    struct App {
        device: Setup,
        services: Services,
        asking: Asking,
        nas: PathBuf,
    }

    fn app() -> App {
        let device = setup();
        let nas = device.store.dir().join("nas");
        fs::create_dir_all(&nas).unwrap();
        App { device, services: Services::default(), asking: Asking::default(), nas }
    }

    /// [app] with the second folder connected.
    fn connected() -> App {
        let app = app();
        assert_eq!(plan(&app.device.store), Ok(Vec::new()), "one database in the one service: nothing to ask");
        connect(&app.device.store, app.nas()).unwrap();
        app
    }

    impl App {
        fn nas(&self) -> Service {
            Service::Folder { path: self.nas.clone() }
        }

        fn sync(&self) -> Pass {
            self.services.sync(&self.device.store, &self.device.session)
        }

        fn sync_locked(&self) -> Pass {
            self.services.sync(&self.device.store, &Session::default())
        }

        fn there(&self) -> PathBuf {
            self.nas.join("base.kdbx")
        }

        /// How the database stands in the second folder.
        fn stands(&self) -> ServiceStatus {
            self.services.list(&self.device.store).into_iter().find(|s| s.service == self.nas()).unwrap()
        }

        fn working(&self) -> PathBuf {
            self.device.store.read(|s| s.current.clone()).unwrap()
        }

        /// Puts another database there under this one's name.
        fn put_other(&self, password: &str) -> Vec<u8> {
            Vault::create(&self.there(), "Other", Some(password), None).unwrap();
            fs::read(self.there()).unwrap()
        }

        fn ask(&self) -> Step {
            self.asking.ask(&self.device.store, &self.device.session, &self.nas()).unwrap()
        }

        /// The second folder has the working copy, and the next sync does nothing.
        fn assert_settled(&self) {
            let pass = self.sync();
            assert_eq!((pass.in_step(), pass.services().len()), (2, 2), "{pass:?}");
            assert_eq!(fs::read(self.there()).unwrap(), fs::read(self.working()).unwrap());
            assert!(self.sync().services().iter().all(|s| s.result == Ok(Outcome::UpToDate)));
            assert_eq!(self.stands().standing, Standing::Good);
        }
    }

    #[test]
    fn a_connected_service_gets_the_database_at_the_next_sync_while_it_is_unlocked() {
        let app = connected();
        assert_eq!(app.stands().text, "Not checked yet");
        assert_eq!(summary(&app.device.store, &app.sync_locked()).0, "Folder nas waits for the next unlock");
        assert!(!app.there().exists(), "a locked database joins nothing");
        assert_eq!(app.stands().text, "Joined when the database is unlocked");
        app.assert_settled();
        assert!(app.stands().text.starts_with("Synced "));
        assert!(summary(&app.device.store, &app.sync()).0.starts_with("Synced "));
        app.device.edit_here("Mail", "changed here");
        assert!(app.stands().text.ends_with(" — changes waiting"));
    }

    #[test]
    fn joining_brings_what_the_service_has_in_the_same_sync() {
        let app = connected();
        fs::copy(app.working(), app.there()).unwrap();
        rewrite(&app.there(), key(), key(), |db| {
            db.root_mut().add_entry().set_unprotected(fields::TITLE, "Added there");
        });
        let pass = app.sync();
        assert!(pass.taken().is_some_and(|changed| changed.len() == 1), "the window is told: {pass:?}");
        app.assert_settled();
        assert_eq!(fs::read(&app.device.remote.path).unwrap(), fs::read(app.there()).unwrap());
    }

    #[test]
    fn nothing_goes_anywhere_new_until_the_person_agrees() {
        let app = app();
        // Two databases, each in a store of its own, as before the update.
        let other = app.nas.join("other.kdbx");
        Vault::create(&other, "Other", Some("test"), None).unwrap();
        let first = app.working();
        sync::start(&app.device.store, Location::Folder { path: other }, app.device.store.dir().join("other.kdbx")).unwrap();
        app.device.store.update(|s| s.current = Some(first)).unwrap();
        assert!(connect(&app.device.store, Service::Folder { path: app.device.store.dir().join("usb") }).is_err());

        let going = plan(&app.device.store).unwrap();
        let (share, nas) = (app.device.remote.path.parent().unwrap(), app.nas.as_path());
        let named = |path: &Path| vec![format!("Folder {}", path.display())];
        assert_eq!(going.iter().map(|g| (g.now.clone(), g.also.clone())).collect::<Vec<_>>(), [(named(share), named(nas)), (named(nas), named(share))]);
        assert_eq!(app.sync().services().len(), 1);
        assert!(!app.there().exists());
        assert_eq!((app.stands().text.as_str(), app.stands().joinable), ("This database is not there yet", false));
        assert!(app.asking.ask(&app.device.store, &app.device.session, &app.nas()).is_err());

        start(&app.device.store).unwrap();
        assert_eq!(plan(&app.device.store), Ok(Vec::new()), "asked once");
        app.assert_settled();
        assert!(!share.join("other.kdbx").exists(), "the other one joins when it is unlocked");
    }

    #[test]
    fn another_database_there_waits_for_the_person_and_holds_up_nothing() {
        let app = connected();
        let theirs = app.put_other("test");
        app.device.edit_here("Mail", "changed here");
        for _ in 0..2 {
            let pass = app.sync();
            assert_eq!((pass.in_step(), pass.services().len()), (1, 2));
            assert_eq!(pass.refused(), None, "the key may still be changed");
            assert_eq!(summary(&app.device.store, &pass), ("Folder nas: another database is there".into(), true));
        }
        assert_eq!(app.stands().needs, Some(Needs::Decision));
        app.sync_locked();
        assert_eq!(app.stands().needs, Some(Needs::Decision), "still so while it is locked");
        assert_eq!(fs::read(app.there()).unwrap(), theirs);

        let Step::Database { question } = app.ask() else { panic!("a question") };
        assert_eq!((question.service.as_str(), question.ours_is_older), ("Folder nas", Some(false)));
        let answer = |id| app.asking.answer(&app.device.store, &app.device.session, id, Answer::KeepOurs);
        assert!(answer(question.id + 1).is_err(), "another question's");
        let Step::Database { question } = app.ask() else { panic!("a question") };
        let answered = answer(question.id).unwrap();
        assert!(matches!(answered, Step::Joined { kept: Some(_), leftover: None }));
        assert!(answer(question.id).is_err(), "answered once");
        app.assert_settled();
    }

    #[test]
    fn a_file_replaced_there_is_looked_at_again_without_being_asked_to() {
        let app = connected();
        app.put_other("theirs");
        app.sync();
        assert_eq!(app.stands().needs, Some(Needs::Key));
        fs::remove_file(app.there()).unwrap();
        app.assert_settled();
    }

    #[test]
    fn the_key_is_asked_for_until_it_opens_the_file() {
        let app = connected();
        app.put_other("theirs");
        let Step::Key { question } = app.ask() else { panic!("a key") };
        let give = |id, password| app.asking.give_key(&app.device.store, &app.device.session, id, Some(password), None).unwrap();
        let Step::Key { question } = give(question.id, "a guess") else { panic!("the key again") };
        let Step::Database { question } = give(question.id, "theirs") else { panic!("another database") };
        app.asking.forget();
        assert!(app.asking.answer(&app.device.store, &app.device.session, question.id, Answer::Merge).is_err(), "gone with the lock");
        assert!(!app.asking.key_waits());
    }

    #[test]
    fn a_key_given_is_taken_over_at_the_sync_that_brings_the_newer_change_of_it() {
        let app = connected();
        app.assert_settled();
        // Another device moved the file there to a new key.
        let theirs = || DatabaseKey::new().with_password("theirs");
        rewrite(&app.there(), key(), theirs(), |db| db.meta.master_key_changed = Some(chrono::Utc::now().naive_utc() + chrono::Duration::days(1)));
        app.sync();
        assert_eq!(app.stands().needs, Some(Needs::Key));
        // Another listed database has its name: no reason to refuse the key.
        let working = app.working();
        app.device.store.update(|s| {
            s.select(app.device.store.dir().join("other").join("base.kdbx"));
            s.current = Some(working);
        }).unwrap();
        let Step::Key { question } = app.ask() else { panic!("a key") };
        let step = app.asking.give_key(&app.device.store, &app.device.session, question.id, Some("theirs"), Some("k.keyx".into()));
        assert!(step.is_err(), "no such key file");
        let step = app.asking.give_key(&app.device.store, &app.device.session, question.id, Some("theirs"), None).unwrap();
        assert!(matches!(step, Step::Joined { .. }), "{step:?}");
        assert!(app.asking.key_waits());
        assert_eq!(app.asking.key_taken(&app.device.session), None, "not before the sync");
        app.services.look_again(&app.device.store);
        app.sync();
        assert_eq!(app.asking.key_taken(&app.device.session), Some(None));
        assert_eq!(app.asking.key_taken(&app.device.session), None, "said once");
    }

    #[test]
    fn a_service_out_of_reach_is_offline_and_the_others_go_on() {
        let app = connected();
        app.assert_settled();
        app.device.edit_here("Mail", "changed here");
        let away = app.nas.with_extension("away");
        fs::rename(&app.nas, &away).unwrap();
        let pass = app.sync();
        assert_eq!(summary(&app.device.store, &pass), ("Synced with 1 of 2 — Folder nas offline".into(), true));
        let text = app.stands().text;
        assert!(text.starts_with("Offline since ") && text.ends_with(" — changes waiting"), "{text}");
        assert_eq!(behind_there(&app.device.store, &app.nas()).len(), 1);
        fs::rename(away, &app.nas).unwrap();
        app.assert_settled();
    }

    #[test]
    fn a_service_disconnected_is_left_as_it_is_and_stays_connected_without_databases() {
        let app = connected();
        app.assert_settled();
        disconnect(&app.device.store, &app.nas()).unwrap();
        let left = fs::read(app.there()).unwrap();
        app.device.edit_here("Mail", "changed here");
        assert_eq!(app.sync().services().len(), 1);
        assert_eq!(fs::read(app.there()).unwrap(), left);
        // Connected again, it is the same database: merged without asking.
        connect(&app.device.store, app.nas()).unwrap();
        app.assert_settled();
        let working = app.working();
        app.device.store.update(|s| s.remove(&working)).unwrap();
        assert_eq!(app.device.store.read(|s| s.services.len()), 2);
    }

    #[test]
    fn a_database_kept_out_goes_nowhere() {
        let app = connected();
        app.device.store.update(|s| s.current_mut().unwrap().sync_off = true).unwrap();
        assert!(!app.device.store.read(|s| s.syncs()));
        assert!(app.sync().services().is_empty() && !app.there().exists());
        assert_eq!(app.stands().text, "This database is kept out of it");
    }

    #[test]
    fn the_folder_a_database_lives_in_is_no_service_for_it() {
        let app = connected();
        let own = Service::Folder { path: app.working().parent().unwrap().to_path_buf() };
        connect(&app.device.store, own.clone()).unwrap();
        app.assert_settled();
        let stands = app.services.list(&app.device.store).into_iter().find(|s| s.service == own).unwrap();
        assert_eq!((stands.text.as_str(), stands.joinable), ("This database's own file is in this folder", false));
        assert!(app.asking.ask(&app.device.store, &app.device.session, &own).is_err());
    }
}
