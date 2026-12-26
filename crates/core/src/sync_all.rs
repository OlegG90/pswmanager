//! One sync of the current database with every service it has a file in. Each
//! service is decided on its own ([crate::file_sync]), and one that is
//! offline, turned off or waits for a sign-in does not hold up the others.

use crate::remote::Location;
use crate::session::Session;
use crate::store::Store;
use crate::sync::{self, behind, Outcome, SyncError};
use std::path::Path;
use std::sync::mpsc;

/// How many times at most a sync goes back to the services done before one
/// that changed the working copy; what is left then waits for the next sync.
const ROUNDS: usize = 3;

/// What a sync did in one service.
#[derive(Debug, PartialEq)]
pub struct ServiceSync {
    pub location: Location,
    pub result: Result<Outcome, SyncError>,
    /// False for a service the database has not joined yet: nothing of it is there.
    pub joined: bool,
}

/// What a sync did in every service of the database.
#[derive(Debug, Default, PartialEq)]
pub struct Pass {
    services: Vec<ServiceSync>,
    taken: Option<Vec<String>>,
}

impl Pass {
    /// A pass over these services, none done yet.
    pub fn over(locations: impl IntoIterator<Item = Location>) -> Pass {
        let services = locations.into_iter().map(|location| ServiceSync { location, result: Ok(Outcome::UpToDate), joined: true }).collect();
        Pass { services, taken: None }
    }

    /// A pass that did this with the file at `location`.
    pub(crate) fn of(location: Location, result: Result<Outcome, SyncError>) -> Pass {
        let mut pass = Pass::over([location]);
        pass.keep(0, result);
        pass
    }

    /// Notes what syncing the service `at` did. One synced again only to send
    /// it what others brought still says what it brought itself.
    pub fn keep(&mut self, at: usize, result: Result<Outcome, SyncError>) {
        if let Ok(Outcome::Downloaded(changed) | Outcome::Merged(changed)) = &result {
            let taken = self.taken.get_or_insert_default();
            taken.extend(changed.iter().cloned());
            taken.sort();
            taken.dedup();
        }
        let before = &mut self.services[at].result;
        let only_sent = matches!(result, Ok(Outcome::UpToDate | Outcome::Uploaded));
        if !(only_sent && matches!(before, Ok(Outcome::Downloaded(_) | Outcome::Merged(_)))) {
            *before = result;
        }
    }

    /// Adds what a further sync of the database did.
    pub(crate) fn then(&mut self, next: Pass) {
        for one in next.services {
            let at = self.services.iter().position(|s| s.location == one.location).unwrap_or_else(|| {
                self.services.push(ServiceSync { location: one.location, result: Ok(Outcome::UpToDate), joined: true });
                self.services.len() - 1
            });
            self.keep(at, one.result);
        }
    }

    /// Adds a service the database has not joined, and what keeps it from it.
    pub(crate) fn add_unjoined(&mut self, location: Location, result: Result<Outcome, SyncError>) {
        self.services.push(ServiceSync { location, result, joined: false });
    }

    pub fn services(&self) -> &[ServiceSync] {
        &self.services
    }

    /// The entries that differ, when the database took something from a service.
    pub fn taken(&self) -> Option<&[String]> {
        self.taken.as_deref()
    }

    /// Whether a background upload is done in every service ([sync::settled]).
    pub fn settled(&self) -> bool {
        self.services.iter().all(|s| sync::settled(&s.result))
    }

    /// How many services are in step with the database.
    pub fn in_step(&self) -> usize {
        self.services.iter().filter(|s| in_step(&s.result)).count()
    }

    /// The services the database has joined.
    fn joined(&self) -> impl Iterator<Item = &ServiceSync> {
        self.services.iter().filter(|s| s.joined)
    }

    /// Whether the database's file in some service is on a key not known here.
    pub fn other_key(&self) -> bool {
        self.joined().any(|s| s.result == Err(SyncError::OtherKey))
    }

    /// The service the status speaks of: one that needs the person, then one
    /// that failed, then one that brought something.
    pub fn shown(&self) -> Option<&ServiceSync> {
        most_urgent(self.services.iter())
    }

    /// Why a change that needs the services in step first (a new key) cannot
    /// go on: a file on a key not known here, or no service synced. One out of
    /// reach among others does not stop it: it is synced when it is back. Nor
    /// does one the database has not joined, whose file is not its own.
    pub fn refused(&self) -> Option<&SyncError> {
        let stops = self.other_key() || self.joined().all(|s| s.result.is_err());
        most_urgent(self.joined()).filter(|_| stops).and_then(|s| s.result.as_ref().err())
    }

    /// What the sync with the document that is the database's own did, if it has one.
    pub fn own_file(&self) -> Option<&Result<Outcome, SyncError>> {
        self.services.iter().find(|s| s.location.service().is_none()).map(|s| &s.result)
    }
}

/// The one of `services` that needs the person most, by [Pass::shown]'s order.
fn most_urgent<'a>(services: impl Iterator<Item = &'a ServiceSync>) -> Option<&'a ServiceSync> {
    services.min_by_key(|s| match &s.result {
        Err(SyncError::OtherKey) => 0,
        Err(SyncError::OtherDatabase) => 1,
        Err(SyncError::SignIn(_)) => 2,
        Err(SyncError::Failed(_)) => 3,
        Err(SyncError::Offline(_)) => 4,
        Ok(Outcome::Paused) => 5,
        Ok(Outcome::WaitingForUnlock) => 6,
        Ok(Outcome::Merged(_)) => 7,
        Ok(Outcome::UpToDate | Outcome::Uploaded | Outcome::Downloaded(_)) => 8,
    })
}

pub(crate) fn in_step(result: &Result<Outcome, SyncError>) -> bool {
    matches!(result, Ok(Outcome::UpToDate | Outcome::Uploaded | Outcome::Downloaded(_) | Outcome::Merged(_)))
}

/// Syncs the current database with every service it has a file in. With
/// `session` locked it only sends; a service whose file changed waits for the
/// unlock. A service that brought something makes the others due again.
pub fn sync_all(store: &Store, session: &Session) -> Pass {
    let Some(known) = store.read(|s| s.current().cloned()) else { return Pass::default() };
    pass_over(store, session, &known.file, known.syncing().iter().map(|r| r.location.clone()).collect())
}

/// Sends the current database to the services that lack its changes, and asks
/// nothing of the others: what an upload without the key does, tried again
/// until they have them.
pub fn send_behind(store: &Store) -> Pass {
    let Some(known) = store.read(|s| s.current().cloned()) else { return Pass::default() };
    pass_over(store, &Session::default(), &known.file, behind(&known))
}

/// [sync_all] with these of its services.
fn pass_over(store: &Store, session: &Session, working: &Path, locations: Vec<Location>) -> Pass {
    let mut pass = Pass::over(locations);
    let mut due: Vec<usize> = (0..pass.services.len()).collect();
    for left in (0..ROUNDS).rev() {
        round(store, session, working, &mut pass, &due);
        let behind = store.read(|s| s.databases.iter().find(|d| d.file == working).map(behind)).unwrap_or_default();
        due = (0..pass.services.len()).filter(|&at| in_step(&pass.services[at].result) && behind.contains(&pass.services[at].location)).collect();
        if due.is_empty() {
            break;
        }
        if left == 0 {
            due.iter().for_each(|&at| pass.keep(at, Err(SyncError::Failed("The database keeps changing; try again in a moment".into()))));
        }
    }
    pass
}

/// Syncs the services `due`: all at once as if locked, so that each gets
/// what it lacks whatever the others do, and those that have something for the
/// database one after another as they answer, as each changes the working copy.
fn round(store: &Store, session: &Session, working: &Path, pass: &mut Pass, due: &[usize]) {
    let one = |location: &Location, session: &Session| sync::sync_one(location, store, session, working);
    if let &[at] = due {
        let result = one(&pass.services[at].location, session);
        return pass.keep(at, result);
    }
    let locked = Session::default();
    std::thread::scope(|threads| {
        let (answer, answers) = mpsc::channel();
        for &at in due {
            let (answer, one, locked) = (answer.clone(), &one, &locked);
            let location = pass.services[at].location.clone();
            threads.spawn(move || answer.send((at, one(&location, locked))));
        }
        drop(answer);
        for (at, mut result) in answers {
            if result == Ok(Outcome::WaitingForUnlock) && session.is_unlocked() {
                result = one(&pass.services[at].location, session);
            }
            pass.keep(at, result);
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dbfile::sibling;
    use crate::services::summary;
    use crate::store::Remote;
    use crate::sync::tests::{key, rewrite, setup, Setup};
    use crate::sync::{ensure_working_copy, has_pending};
    use crate::vault::Vault;
    use keepass::db::fields;
    use keepass::{Database, DatabaseKey};
    use std::fs;
    use std::path::PathBuf;

    /// A database unlocked and in step with the same file in three folders.
    struct Three {
        device: Setup,
        paths: [PathBuf; 3],
    }

    fn three() -> Three {
        let device = setup();
        let first = device.remote.path.clone();
        let share = first.parent().unwrap().to_path_buf();
        let paths = [first.clone(), share.join("nas").join("base.kdbx"), share.join("usb").join("base.kdbx")];
        for path in &paths[1..] {
            fs::create_dir(path.parent().unwrap()).unwrap();
            fs::copy(&first, path).unwrap();
            let known = device.store.read(|s| s.remote().cloned()).unwrap();
            let remote = Remote { location: Location::Folder { path: path.clone() }, ..known };
            device.store.update(|s| s.current_mut().unwrap().join(remote)).unwrap();
        }
        let three = Three { device, paths };
        assert_eq!(three.sync().in_step(), 3);
        three
    }

    impl Three {
        fn sync(&self) -> Pass {
            sync_all(&self.device.store, &self.device.session)
        }

        fn working(&self) -> PathBuf {
            self.device.store.read(|s| s.current.clone()).unwrap()
        }

        /// Takes the folder `at` out of reach, or puts it back.
        fn reach(&self, at: usize, there: bool) {
            let folder = self.paths[at].parent().unwrap();
            let away = folder.with_extension("away");
            if there { fs::rename(away, folder) } else { fs::rename(folder, away) }.unwrap();
        }

        /// Another device adds an entry to the file `at`.
        fn add_there(&self, at: usize, title: &str) {
            rewrite(&self.paths[at], key(), key(), |db| add(db, title));
        }

        fn locations(&self, at: &[usize]) -> Vec<Location> {
            at.iter().map(|&at| Location::Folder { path: self.paths[at].clone() }).collect()
        }

        fn behind(&self) -> Vec<Location> {
            self.device.store.read(|s| behind(s.current().unwrap()))
        }

        /// Checks that the files are all the working copy, and that the next sync does nothing.
        fn assert_settled(&self) {
            let ours = fs::read(self.working()).unwrap();
            assert!(self.paths.iter().all(|path| fs::read(path).unwrap() == ours), "one file everywhere");
            let pass = self.sync();
            assert!(pass.services().iter().all(|s| s.result == Ok(Outcome::UpToDate)), "{pass:?}");
            assert_eq!(pass.taken(), None);
        }

        fn titles(&self) -> Vec<String> {
            self.device.session.read(|v| v.listing().entries.into_iter().map(|e| e.title).collect()).unwrap()
        }
    }

    fn add(db: &mut Database, title: &str) {
        db.root_mut().add_entry().set_unprotected(fields::TITLE, title);
    }

    fn results(pass: &Pass) -> Vec<&Result<Outcome, SyncError>> {
        pass.services().iter().map(|s| &s.result).collect()
    }

    #[test]
    fn a_change_goes_to_every_service_in_reach_and_waits_for_the_other() {
        let s = three();
        s.reach(1, false);
        s.device.edit_here("Mail", "changed here");
        assert_eq!(s.behind(), s.locations(&[0, 1, 2]));
        let pass = s.sync();
        let of = results(&pass);
        assert!(matches!(of[..], [Ok(Outcome::Uploaded), Err(SyncError::Offline(_)), Ok(Outcome::Uploaded)]), "{of:?}");
        assert_eq!(s.behind(), s.locations(&[1]), "counted for the one that lacks it");
        assert!(has_pending(&s.device.store));
        assert!(!pass.settled(), "a background upload tries again");
        assert_eq!(pass.refused(), None, "a new key goes on without it");
        assert_eq!(summary(&s.device.store, &pass), ("Synced with 2 of 3 — Folder nas offline".into(), true));
        // Back in reach, it gets what it lacks, locked too, and it alone is asked.
        s.reach(1, true);
        s.device.session.set(None);
        let pass = send_behind(&s.device.store);
        assert_eq!(pass.services().iter().map(|s| s.location.clone()).collect::<Vec<_>>(), s.locations(&[1]));
        assert_eq!(results(&pass), [&Ok(Outcome::Uploaded)]);
        assert!(pass.settled());
        assert!(!has_pending(&s.device.store));
        s.assert_settled();
    }

    #[test]
    fn with_no_service_in_reach_the_changes_wait() {
        let s = three();
        s.device.edit_here("Mail", "changed here");
        s.reach(2, false);
        s.reach(1, false);
        // The first folder holds the other two: it goes last.
        fs::rename(s.paths[0].parent().unwrap(), s.device.store.dir().join("away")).unwrap();
        let pass = s.sync();
        assert!(matches!(pass.refused(), Some(SyncError::Offline(_))));
        assert_eq!(summary(&s.device.store, &pass).0, "Changes waiting — offline");
    }

    #[test]
    fn what_one_service_brings_reaches_the_others_in_the_same_sync() {
        let s = three();
        s.add_there(2, "From the USB drive");
        let pass = s.sync();
        assert_eq!(pass.taken().map(<[String]>::len), Some(1));
        assert!(matches!(results(&pass)[..], [Ok(Outcome::Uploaded), Ok(Outcome::Uploaded), Ok(Outcome::Downloaded(_))]), "{pass:?}");
        s.assert_settled();
    }

    #[test]
    fn changes_here_and_in_two_services_are_all_merged_and_each_file_is_kept() {
        let s = three();
        s.add_there(0, "Added there");
        s.add_there(1, "Added on the NAS");
        s.device.edit_here("Mail", "changed here");
        let theirs = [0, 1].map(|at| fs::read(&s.paths[at]).unwrap());
        let pass = s.sync();
        assert!(matches!(results(&pass)[..], [Ok(Outcome::Merged(_)), Ok(Outcome::Merged(_)), Ok(Outcome::Uploaded)]), "{pass:?}");
        let titles = s.titles();
        assert!(["Added there", "Added on the NAS"].iter().all(|t| titles.iter().any(|title| title == t)));
        assert_eq!(s.device.password_here("Mail"), "changed here");
        for (theirs, kept) in theirs.iter().zip([".folder.remote.bak", ".folder-2.remote.bak"]) {
            assert_eq!(&fs::read(sibling(&s.working(), kept)).unwrap(), theirs, "{kept}");
        }
        assert!(!sibling(&s.working(), ".folder-3.remote.bak").exists());
        s.assert_settled();
    }

    #[test]
    fn locked_what_can_go_up_does_and_only_the_changed_service_waits() {
        let s = three();
        s.device.edit_here("Mail", "changed here");
        s.add_there(1, "Added on the NAS");
        let working = s.working();
        s.device.session.set(None);
        assert_eq!(results(&s.sync()), [&Ok(Outcome::Uploaded), &Ok(Outcome::WaitingForUnlock), &Ok(Outcome::Uploaded)]);
        s.device.session.set(Some(Vault::open(&working, Some("test"), None).unwrap()));
        assert!(matches!(results(&s.sync())[1], Ok(Outcome::Merged(_))));
        s.assert_settled();
    }

    #[test]
    fn a_service_that_does_not_answer_takes_no_time_from_the_others() {
        use crate::documents::tests::{file, HELD};
        use crate::remote::Remote as _;
        let s = three();
        let document = file("held:sync all");
        let held = HELD.lock().unwrap();
        s.device.edit_here("Mail", "changed here");
        s.add_there(2, "From the USB drive");
        let location = Location::Document { uri: document.uri.clone(), name: document.name.clone() };
        s.device.store.update(|st| st.current_mut().unwrap().join(Remote { location, revision: None, synced: None })).unwrap();
        let ours = || s.device.store.read(|st| behind(st.current().unwrap()).len());
        std::thread::scope(|threads| {
            let syncing = threads.spawn(|| s.sync());
            // Sent to the two, and merged with the third, while the fourth holds.
            let kept = sibling(&s.working(), ".folder-3.remote.bak");
            let until = std::time::Instant::now() + std::time::Duration::from_secs(30);
            while !(kept.exists() && fs::read(&s.paths[2]).unwrap() == fs::read(s.working()).unwrap()) && std::time::Instant::now() < until {
                std::thread::sleep(std::time::Duration::from_millis(20));
            }
            let (merged, syncs) = (kept.exists(), !syncing.is_finished());
            drop(held);
            let pass = syncing.join().unwrap();
            assert!(merged && syncs, "{pass:?}");
        });
        assert_eq!(ours(), 0);
        assert_eq!(document.download().unwrap().0, fs::read(s.working()).unwrap());
        s.assert_settled();
    }

    #[test]
    fn a_new_key_goes_to_every_service_and_later_to_the_one_out_of_reach() {
        let s = three();
        s.reach(1, false);
        s.device.session.with_mut(|v| v.change_key((Some("test"), None), Some("new"), None)).unwrap();
        s.sync();
        s.reach(1, true);
        let opens = |at: usize, password: &str| Vault::open(&s.paths[at], Some(password), None).is_ok();
        assert!(opens(0, "new") && opens(2, "new"));
        assert!(opens(1, "test"), "the old key opens what was not reached");
        s.device.session.set(None);
        s.sync();
        assert!(opens(1, "new") && !opens(1, "test"));
        s.assert_settled();
    }

    #[test]
    fn a_service_on_an_unknown_key_is_asked_about_and_the_others_go_on() {
        let s = three();
        std::thread::sleep(std::time::Duration::from_millis(1100)); // times are kept to the second
        let new = || DatabaseKey::new().with_password("new");
        rewrite(&s.paths[1], key(), new(), |db| db.meta.master_key_changed = Some(chrono::Utc::now().naive_utc()));
        s.device.edit_here("Mail", "changed here");
        let pass = s.sync();
        assert_eq!(results(&pass), [&Ok(Outcome::Uploaded), &Err(SyncError::OtherKey), &Ok(Outcome::Uploaded)]);
        assert!(pass.other_key());
        assert_eq!(pass.refused(), Some(&SyncError::OtherKey));
        // Given, it opens that file and goes to all of them.
        s.device.session.with_mut(|v| v.remember_key(new())).unwrap();
        crate::sync::check_again(&s.device.store);
        s.sync();
        assert!(s.device.uses_key("new"));
        assert!(s.paths.iter().all(|path| Vault::open(path, Some("new"), None).is_ok()));
        s.assert_settled();
    }

    #[test]
    fn unlocking_finds_the_new_key_in_whichever_service_has_it() {
        for at in 0..3 {
            let s = three();
            s.device.session.set(None);
            let new = || DatabaseKey::new().with_password("new");
            rewrite(&s.paths[at], key(), new(), |db| add(db, "Added there"));
            s.reach(if at == 1 { 2 } else { 1 }, false);
            let vault = Vault::open_current(&s.device.store, &s.working(), new()).unwrap();
            s.device.session.set(Some(vault));
            s.reach(if at == 1 { 2 } else { 1 }, true);
            // The others are on the key this device no longer knows: asked for once.
            let pass = s.sync();
            assert_eq!(results(&pass).iter().filter(|r| ***r == Err(SyncError::OtherKey)).count(), 2, "{pass:?}");
            s.device.session.with_mut(|v| v.remember_key(key())).unwrap();
            crate::sync::check_again(&s.device.store);
            s.sync();
            assert!(s.titles().contains(&"Added there".to_string()));
            assert!(s.paths.iter().all(|path| Vault::open(path, Some("new"), None).is_ok()));
            s.assert_settled();
        }
    }

    #[test]
    fn unlocking_with_an_old_key_from_one_service_never_writes_over_the_others() {
        let s = three();
        let old = fs::read(&s.paths[1]).unwrap();
        s.device.session.with_mut(|v| v.change_key((Some("test"), None), Some("new"), None)).unwrap();
        s.sync();
        s.assert_settled();
        let theirs = fs::read(&s.paths[0]).unwrap();
        // Someone with the old key puts a file on it into the second service.
        fs::write(&s.paths[1], old).unwrap();
        rewrite(&s.paths[1], key(), key(), |db| add(db, "Planted"));
        s.device.session.set(None);
        s.device.session.set(Some(Vault::open_current(&s.device.store, &s.working(), key()).unwrap()));
        let pass = s.sync();
        assert_eq!((results(&pass)[0], results(&pass)[2]), (&Err(SyncError::OtherKey), &Err(SyncError::OtherKey)));
        assert!([0, 2].iter().all(|&at| fs::read(&s.paths[at]).unwrap() == theirs));
        // The newer key, given, is the one that stays.
        s.device.session.with_mut(|v| v.remember_key(DatabaseKey::new().with_password("new"))).unwrap();
        crate::sync::check_again(&s.device.store);
        s.sync();
        assert!(s.device.uses_key("new"));
        s.assert_settled();
    }

    #[test]
    fn a_change_no_service_has_keeps_a_new_key_waiting() {
        let new = || DatabaseKey::new().with_password("new");
        let s = three();
        s.device.edit_here("Mail", "changed here");
        s.device.session.set(None);
        rewrite(&s.paths[1], key(), new(), |_| {});
        let refused = Vault::open_current(&s.device.store, &s.working(), new()).err().unwrap().to_string();
        assert!(refused.contains("unlock with that first"), "{refused}");
    }

    #[test]
    fn a_change_another_service_has_does_not_keep_a_new_key_waiting() {
        let new = || DatabaseKey::new().with_password("new");
        // The second service, which gets the new key, never got the change.
        let s = three();
        s.reach(1, false);
        s.device.edit_here("Mail", "changed here");
        s.sync();
        s.device.session.set(None);
        s.reach(1, true);
        rewrite(&s.paths[1], key(), new(), |_| {});
        s.device.session.set(Some(Vault::open_current(&s.device.store, &s.working(), new()).unwrap()));
        s.device.session.with_mut(|v| v.remember_key(key())).unwrap();
        s.sync();
        assert_eq!(s.device.password_here("Mail"), "changed here");
        s.assert_settled();
    }

    #[test]
    fn a_new_key_opens_a_working_copy_downloaded_again_on_the_old_one() {
        let new = || DatabaseKey::new().with_password("new");
        let s = three();
        s.device.session.set(None);
        rewrite(&s.paths[1], key(), new(), |_| {});
        fs::remove_file(s.working()).unwrap();
        ensure_working_copy(&s.device.store).unwrap(); // from the first, still on the old key
        assert!(Vault::open_current(&s.device.store, &s.working(), new()).is_ok());
    }

    #[test]
    fn a_missing_working_copy_loses_nothing_the_other_services_have() {
        let s = three();
        // Only the second got the change made here.
        s.device.edit_here("Mail", "changed here");
        s.reach(1, false);
        let before = fs::read(&s.paths[0]).unwrap();
        s.sync();
        s.reach(1, true);
        s.sync();
        fs::write(&s.paths[0], before).unwrap(); // the first came back from a backup
        s.device.session.set(None);
        fs::remove_file(s.working()).unwrap();
        ensure_working_copy(&s.device.store).unwrap();
        assert_eq!(s.device.store.read(|st| st.current().unwrap().remotes().len()), 3);
        s.device.session.set(Some(Vault::open(&s.working(), Some("test"), None).unwrap()));
        s.sync();
        assert_eq!(s.device.password_here("Mail"), "changed here");
        s.assert_settled();
    }

    #[test]
    fn a_database_out_of_sync_or_with_no_service_has_nothing_to_do() {
        let s = three();
        s.device.edit_here("Mail", "changed here");
        s.device.store.update(|st| st.current_mut().unwrap().sync_off = true).unwrap();
        let pass = s.sync();
        assert_eq!((pass.services().len(), pass.settled(), pass.refused()), (0, true, None));
        assert!(!has_pending(&s.device.store));
    }

    #[test]
    fn the_status_speaks_first_of_what_needs_the_person() {
        let cloud = |name: &str| Location::Dropbox { path: name.into() };
        let mut pass = Pass::over([cloud("/a"), cloud("/b"), cloud("/c")]);
        pass.keep(0, Ok(Outcome::Merged(vec!["x".into()])));
        pass.keep(0, Ok(Outcome::Uploaded));
        assert_eq!(pass.shown().unwrap().result, Ok(Outcome::Merged(vec!["x".into()])), "sent again, it still says what it brought");
        pass.keep(1, Err(SyncError::Offline("no network".into())));
        assert_eq!(pass.shown().unwrap().location, cloud("/b"));
        pass.keep(2, Err(SyncError::SignIn("again".into())));
        assert_eq!(pass.shown().unwrap().location, cloud("/c"));
        assert!(!pass.settled());
        assert_eq!(pass.taken(), Some(&["x".to_string()][..]));
    }
}
