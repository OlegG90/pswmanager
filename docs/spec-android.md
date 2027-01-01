# PswManager for Android — Specification

PswManager on an Android phone: the same KeePass database (KDBX 4) as on Windows, the same groups, tags,
merge and sync rules, in a phone's shape. The guiding principle stays **fast access to one's own
passwords**.

This document says what is **different or new on Android**. Everything it does not mention follows
[`spec.md`](spec.md): the file format and what survives a round trip (*Databases*), the merge rules
(*Saving and synchronisation*, *Merge*), the sync decision and conditional upload (*Synchronisation with a
remote store*), groups and tags, entry history, entry icons, TOTP and the generator. Those rules live in one
Rust crate shared by both apps (see *Technology*), so they cannot drift apart.

The look is in [`design/android/`](design/android/) (mockups from Claude Design). This spec describes
behaviour, the mockups describe the look; where they disagree, this spec wins. `PswManager Android v2.dc.html` is
the current file; v1, kept for reference, also shows things that come in later stages (the *Backup* settings tab, a database switch); see *Stages*.

## Product

| | |
|---|---|
| Display name | PswManager |
| Application id | `io.github.olegg90.pswmanager` |
| Platform | Android 10 (API 29) or newer; phones, portrait only |
| Reference device | Samsung Galaxy S24 Ultra |
| UI language | English only |
| Distribution | A signed APK attached to the GitHub Release; installed by hand. A **Google Play build** of the same commit (#394), without *All files access*, as a bundle for the Play Console. No F-Droid, no auto-update |
| License | MIT |

### Role

At first PswManager **complements** Keepass2Android on the phone: quick search, viewing and copying, and
(from stage A2) editing, and filling in and saving passwords in other apps and browsers (*Autofill*, #236, #270).
Keepass2Android stays for what PswManager does not do yet.
Both open the same file in the same store and merge each other's changes. Replacing Keepass2Android
completely is a goal for later stages.

### Out of scope for now

Several databases in the list (one database on the phone), backup, managing tags
(rename, merge, remove), password health, restoring a history version, a LAN folder as a store, tablets and
landscape. Importing from another password manager (#152) and exporting to one (#153) are in
(*Screens*); SafeInCloud's migration stays with `sic2kdbx.py`.

## The database on the phone

One database at a time. It is **synced** with every connected service (a cloud store or a WebDAV folder, see
*Syncing with every connected service*), or it is a **local file**, which syncs with the services too once some are
connected.

Android's file access gives documents, not paths, and a document cannot be renamed over. So in both cases
the core works, as on Windows, on a **working copy** in the app's private storage (with its `.bak` and
`.<service>.remote.bak` beside it), and the rules of *Saving and synchronisation* in `spec.md` apply to it unchanged.

### A synced database and its visible copy

The working copy syncs with its file in each service, as on Windows. Besides them, a database without a file of its
own on the phone is kept as one **visible file** the user can see and back up:

- It lives in a folder the user picks **once** with Android's folder picker (Storage Access Framework);
  the picker starts in `Documents`. The app keeps the permission for that folder (a persisted URI
  permission), so it is never asked again — after a reinstall the folder is picked again. No broad storage
  permission (`MANAGE_EXTERNAL_STORAGE`) is asked for.
- After every save and every sync that changed the working copy, the working copy is written there (in
  place, read back). Offline changes reach it at once, so it always holds the latest state, also what has
  not reached the services yet. A sync that changed nothing leaves the file alone (it is not even read), so a
  copy the user removed is made again, and one something else changed is reported, with the next change.
- It is a **copy for the user**, never read back: Keepass2Android and the PC use the services. If
  something else changed it since the app last wrote it, the app does not overwrite it and says so.
- When the **last service is disconnected**, it becomes the database's own file, synced like a local file: changes it
  lacks go there, and nothing is lost. It stays that file when services are connected again. Without a copy the
  database stays in the app only, until a folder is chosen for it.
- A file of the same name already in the folder at first run is kept as `<name>.kdbx.bak` before it is
  replaced, and the screen says so first.

### Files and folders on the phone

Android's pickers (files and folders) refuse some folders for every app — one named *Data*, say, whose
files they hide and which they will not let be used. So, as an option, the user can turn on **All files
access** for PswManager (Android's own setting, offered from the app the first time something is to be
chosen; never needed otherwise). With it on, every place the app opens or writes something on the phone
browses the phone's own storage in the app instead (its sheet keeps *Android's picker…* for an SD card or another volume): a key file (chosen or made), a database to open, the folder
for a new database or for the visible copy, a file to attach, an attachment saved. What was chosen is then
kept by its path and read and written as a picked document is. Without it, Android's pickers work as
before. Google Play's policy keeps that permission from password managers, so the **Google Play build**
(#394) leaves it out of its manifest: it never offers *All files access* and opens Android's pickers
straight away; the APK on the GitHub Release keeps the option.

### A local file

**Open a local file** picks an existing `.kdbx` anywhere Android's file picker reaches (the phone, an SD
card, a folder another program syncs), with a persisted permission for that one file. That document is the
database's **own file**, synced with the working copy by the same rules as a cloud store or a LAN folder
on Windows (*Synchronisation with a remote store* in `spec.md`). Android's pickers refuse some folders for
every app (one named *Data*, say): with **All files access** turned on for PswManager (asked for only then,
as for a key file), the phone's folders are browsed in the app instead, and the file chosen is synced by its
path, as a LAN folder's file is on Windows (through SyncKit's folder store, as there):

- Its revision is the hash of its content (Android's modification times and sizes cannot always tell an
  edit), so a change made elsewhere — Keepass2Android, Syncthing, another app — is seen at the next sync.
- It syncs at the moments in *Synchronisation* below: unlock, coming to the front, after a change, going
  to the background, and every few minutes in front; syncing by hand (*Sync now*, the pull) is there once a
  service is connected. No network is needed, so it is always "online".
- **Access withdrawn:** Android takes the app's access to a picked document back when the file is deleted or
  renamed in its Files app, even if a file of that name is put there again. The sync then says *PswManager no
  longer has access to base.kdbx: choose the file again*; the database stays usable, its changes wait, and the
  file is not touched. SyncKit hears of it as `SignIn` (its spec §4.6), so the background job does not keep
  trying.
- **Choosing the file again** (*File on this phone* in Settings › Sync and in the *Sync* sheet, which also has
  **Choose the file again…** after a sync that could not use it) picks the file anew, by the same pickers as *Open a local file*. The same file is only reached again: changes waiting
  go up as before. Another one (the file was moved) takes its place and is merged; it must open with the
  database's key. A database that locked behind the picker keeps the choice and merges at the next unlock.
  A file that is another database is refused.
- It syncs through SyncKit's class A, as a LAN folder does on Windows, over SyncKit's store of one file in
  a document (its spec §4.6, synckit#61): the app hands it reading and replacing the document, SyncKit does the
  rest. An upload writes the document in place (mode `wt`) and reads it back, once more when a provider cut
  it short; it never writes over a change it has not merged (the content is compared first). An empty
  document counts as no file. A database linked with a document before kept its link, as on Windows.
- `.document.remote.bak` (the document as it was before a merge) is kept in the app's private storage: with access
  to one file only, the app cannot write beside it.

## First run

The screens in the mockups `1a`–`1d` (`1a` still shows a card for each service):

More services can be connected later, in *Settings → Sync*.

1. **Choose your database:** *Sync with a service* (a sheet then asks which: Dropbox, OneDrive, Google Drive
   or WebDAV, each with the folder its files are in), *Open a local file*, or **Create a new database** (#146): a name and a master password (twice, with the
   strength indicator, the eye and the rules for a new master password of `spec.md`, #224; a key file can be added later on Windows), made by the core as on Windows, then where it
   lives: uploaded to a cloud store's app folder as a new file (with a visible copy in a folder on the phone,
   synced from the start), or a new local file in a folder on the phone. A file of the same name already there
   is never replaced; then the unlock screen.
2. **A cloud store:** sign in (see *Connecting a cloud account*), then the `.kdbx` files in the app's folder
   (`Apps/PswManager Sync` in Dropbox, `Apps/PswManager` in OneDrive, `PswManager` in Google Drive, where
   it sees only the files PswManager made) are listed; pick one.
   PswManager sees only its app folder, so a file to be shared with PswManager for Windows (and
   Keepass2Android, which opens it there with full access) must be there.
3. **Where to keep it on this phone:** the folder for the visible copy (see above) and the file name; the
   file is downloaded, and sync is on from the start.
4. **Unlock** with the master password, an **eye** beside it to show what was typed, and/or the key file
   (picked with the file picker, permission kept).
5. With the *Unlock with fingerprint* setting on (the default), that unlock sets up **biometric unlock** (from stage A3).

A local file skips steps 2–3.

## Unlock

- **Master password and/or key file**, as on Windows. The unlock screen shows the database's name and
  description (as last unlocked), whether it syncs, and where its file is.
- **Biometric unlock** (stage A3): after a successful unlock with the master password, the database's key
  (the master password and the key file's content) is encrypted with a key in the **Android Keystore**
  that needs a strong biometric (`BIOMETRIC_STRONG`) to use and is invalidated when a new fingerprint or
  face is enrolled. The next unlocks ask for the fingerprint or face.
  - With the *Unlock with fingerprint* setting on (the default) and a strong biometric enrolled, an unlock
    with the master password seals the key when none is sealed or the password was due; it asks for the
    fingerprint once.
  - When a key is sealed and the password is not due, the unlock screen shows a **fingerprint button**
    beside the password field; it, or *Unlock* with no password typed, opens the prompt. Coming back to the
    app from another one, to the unlock screen, opens the prompt by itself; otherwise (the app started, Lock
    pressed) it waits for the button. *Use the master password* in it goes back to the field.
- The **master password is asked again every 14 days** (a setting: 1–90 days), after the Keystore key is
  invalidated, and when the database's key changed on another device (the stored key no longer opens it).
  Then the stored key is replaced.
- Turning biometric unlock off deletes the stored key.
- A key change made on another device is handled as in *Database settings → With sync* in `spec.md`: the
  app asks once for the other file's key to merge it.

## Screens

As in the mockups `2a`–`5a`.

- Every icon button is at least 44 × 44 px. A message at the bottom (the snackbar) stays for 3 s, a longer one for
  as long as it takes to read, up to 10 s; one with *Undo* for 7 s at least.
- **List**, laid out as in Keepass2Android: a toolbar on top (☰ for the drawer, the group or tag shown,
  *Sync now*, *Tools*, *Settings*, *Lock*), the entries with their icons, and floating buttons at the
  bottom right: **search** (the search field takes the toolbar's place; Back or ← closes it and clears it;
  search as on Windows: title, user name, URL, tags, notes, within the chosen group or tag; the other entries that
  match are listed under those, below *In other entries* with their count, so one outside the group is not taken for
  missing. With no match in the group itself the list says so, naming it. *Templates* and *Trash* are searched alone) and, from
  stage A2, **+** under it for a new entry (in *Templates*, a new template; see *Templates*). The sync status line stays at the bottom; only the entries scroll. Pull
  down to sync: a line over the list says *Pull down to sync*, then *Release to sync* once it is far enough. Syncing by hand (*Sync now* here, in the sync sheet and in *Settings → Sync*, and the pull)
  needs a connected service: without one the toolbar's button is *Set up sync* and opens
  *Settings → Sync*, the pull does nothing and the others are not shown (#225, #226). A local file still
  syncs at the moments in *Synchronisation*.
- **Swipes on the list** (#194): a swipe to the right brings the drawer in from the left, a swipe to the
  left the settings in from the right, in step with the finger; let go past a third of the way (or
  flicked) it opens, otherwise it goes back. The other way takes it away again: a swipe to the left closes
  the drawer, a swipe to the right anywhere on the settings below their toolbar goes back to the list (from one of
  their sections, where its Back goes), in
  step with the finger too, with the screen it goes back to under them from the start, as when they came in. Only a clearly
  sideways swipe counts (scrolling and pull-to-sync stay as they are), none while entries are chosen, and
  one that starts at the screen's edge stays Android's Back gesture. *Swipes on the list* in *Settings → Appearance* turns them off (on by
  default). The drawer slides in from ☰ too.
- **Drawer** (☰ or a swipe to the right on the list): the database's name and sync, the groups *All*,
  *Favorites*, *Expired*, *2FA*, *Passkey*, *Templates*, *Trash* (as defined in `spec.md`; each with its icon, as in the
  mockups: layers, star, clock, shield, key, the template's layout as on Windows, bin), then **Untagged** (entries with no user tags; Favorite
  does not count) and the tags (as `#work`) with their counts; *Expired*, *2FA* and *Passkey* are left out while they have no entries (unless shown in the list just then); the app's version at the bottom, under a rule (*Settings* and *Lock* are the
  toolbar's).
- **Tools** (#183; the toolbar's wrench, beside ⚙): a sheet with the commands that work on the whole
  database: *Import from another app…*, *Import from a file…*, *Export to a file…* (#240, as on Windows:
  `docs/spec.md`, *Export to a file*: the formats as a list, each its button with what it carries, from
  the core's registry, #412), *Find similar entries* and, while entries are in a group an older
  import made, *Tidy up imported folders* (#335, `docs/spec.md`, *Import from a file*).
- **Import from a file** (#238), laid out as on Windows (#353, #412): the sources as a list, each its button
  with what it reads — the importers from the core's registry (CSV, Bitwarden, Credential Exchange, Aegis)
  and **Google Authenticator** (#281, a sheet that reads the export's codes with the camera or from
  screenshots, then imports: `docs/spec.md`, *Import from Google Authenticator*; closing it lets the codes
  go). A file source has the file chosen as a key file is (#207: the phone's folders with All files access,
  that source's files first; otherwise Android's file picker), read by what it holds, and added as on
  Windows (`docs/spec.md`, *Import from a file*).
  An encrypted Aegis export (#282) asks for its password on a sheet first (a wrong one can be typed
  again; closing the sheet lets the file go).
  The sheet after it says how many entries came in and what did not; for a file chosen in the phone's
  folders it offers *Delete the file* / *Keep it*, for one from Android's picker it says to delete it, as it
  holds every password in clear text.
- **Find similar entries** (#215): a screen of the entries alike in the criteria ticked on it (**Title**,
  **User name**, **URL**; #267), as on Windows (`docs/spec.md`, *Similar entries*; the grouping, the merge
  and its preview are the shared core's). It scans when it opens and again when a tick changes.
  Per section (what its entries share) the entries are listed most recently changed first, each with a tick
  and *Keep* (the first, at first); *Proceed* shows the kept entry as the merge would leave it (what it
  adds in another colour and starred), with *Merge* and *Cancel* (Back too: the sections again, ticks as
  they were); *Leave as is* takes the section off the screen until it is opened from Tools again. No
  delete here. Back from the sections returns to the list.
- **Import from another app** (#152, after `docs/cxp-research.md`): a sheet says what it does, then
  Android's Credential Transfer lists the password managers on the phone that can export (Google Password
  Manager, Bitwarden, 1Password, …); the user picks one and confirms there. PswManager need not be a
  credential provider for this. The app hands over **everything** (FIDO CXF JSON), straight to the Rust
  side, never to the page, held in memory only and wiped after reading (the copies Android and the
  bridge to Rust make on the way cannot be wiped; nothing is written to a file or logged). The core adds every item as a
  **new entry** (nothing is changed, merged or replaced) in the top group with the tag *Imported from
  <app> <date>* (#335), and the collection it was in as a tag, shown under *All*: logins, more URLs and Android apps (`KP2A_URL_n`), TOTP (`otp`), passkeys (KeePassXC's
  `KPEX_PASSKEY_*`; a second passkey in one item gets an entry of its own), notes, and other kinds as
  additional attributes (the mapping in `docs/cxp-research.md`). The database is saved and synced as after
  any change, all or nothing. A sheet then says how many entries came in and lists what did not, with the
  reason (files, whose content an export does not carry; passkey extensions such as PRF; anything
  unreadable).
- **Export to another app** (#153): the other way, started in the app that imports. PswManager offers
  the database on the phone for export once it is unlocked (Android's `registerExport`: one entry, the
  database's name, under a secret random id in the app's private storage; cleared by *Forget*), so the
  system lists it among the apps to import from. Picked there, Android starts PswManager's export screen
  (outside the app's window; captured only if the settings allow screenshots): a request not from Google
  Play services or without that id is refused; the screen names the app the entries go to and asks for
  the master password or the fingerprint **every time**, unlocked or not. The database is then opened
  afresh with that key (the session is not touched) and every entry in use (not the recycle bin or
  templates) goes over as CXF: logins, URLs and Android apps, TOTP, passkeys, notes and additional
  attributes, groups as collections, the Favorite star; history, icons, the expiry and files stay. The
  JSON is handed to the system's content URI and never written anywhere else or logged. Nothing in the
  database changes.
- **Entry view** (Back returns to the list where it was, with the entry in view, after an edit too while
  the entry is still listed, #228): the title in full, with its icon, on a line of its own under the toolbar; user name, password (masked), TOTP with its countdown, URL, a passkey as one line (`spec.md` *Editing*), additional attributes (protected ones masked), notes, tags shown as chips (the Favorite star remains separate), attachments, when the entry was last changed, and **History (N)**
  (stage A2). Each line ends in its commands as icons, as in the mockups: **copy**, the **eye** to show a
  secret (crossed out to hide it again), and **open** (the URL or a further URL `KP2A_URL_n` in the browser, as *Web addresses* in spec.md says, an attachment in another
  app); tapping a value copies it too (not the notes: part of them can be selected). A snackbar confirms the copy and says when the clipboard clears.
  From stage A2 the toolbar has the **star** (filled for a favorite; it toggles it), the **pencil** (the
  editor) and the **bin**: the entry goes to the recycle bin at once, and the snackbar over the list offers
  **Undo** for 7 s, until another screen or message comes (it restores the entry, as *Restore* in *Trash* does).
- **Several entries** (#175): a **long press** on an entry chooses it, and taps then choose or let go
  of more (as in Gmail); a bar in place of the toolbar says how many, with **copy** (one chosen: *Copy
  user name*, *Copy password*, *Copy TOTP code*), **tag** (a sheet: a tag typed or picked among the
  database's is added to them all, or one of theirs taken off; tags keep no history version and go up with
  the next sync) and the **bin** (after a confirmation, all of them to the recycle bin). ✕ or Back clears
  the choice. In the Trash group a long press is the copy menu, as there is nothing to do to several; in
  Templates the bar has no **tag**, as Windows does not tag several templates.
- **Attachments:** listed with name and size; tapping one, or its **open** icon, hands the file to
  another app (Android's chooser), see *Security behaviour*; its **save** icon writes it to a file the
  user names with Android's save picker (no lasting access is kept). From stage A2 files are added, renamed and
  removed in the editor, as on Windows (`spec.md` *Editing*); a file to attach is picked with
  Android's file picker and read once, without keeping access to it.
- **Entry icons:** as in `spec.md` (custom icon → standard icon → site icon → key); site icons are
  downloaded the same way and cached in the app's private storage, with the same hashed file names (the
  hashing key kept in the Keystore). The *Download site icons* setting turns it off.
- **Theme:** light or dark, or as the system is set (the default).
- **Editor** (stage A2): as in `spec.md` *Editing*: title, user name, password with the generator and the
  strength indicator, URL, notes, tags as chips, favorite, expiry date, TOTP secret, additional attributes,
  the passkey behind its **Edit passkey**, files (saved with the entry). The scan button by the TOTP secret reads a QR code from a PNG or JPEG picked
  with Android's picker (a screenshot of the site's code; no permission is asked), as `spec.md` *QR code*
  says (#279), or with the **camera** (#280); a sheet asks which. Showing a password or TOTP secret is the eye, a field's *protected* switch a padlock (closed when protected), as in the entry view. A full screen, each label above its field; the toolbar has ← (cancel; it asks before discarding changes,
  as Back does) and ✓ (save, then the entry is shown). A new blank entry is in the top group, with the
  database's default user name; one from a template as *Templates* says. Saved, the entry is listed: when
  the group or tag chosen, or the search (its *other entries* too), leaves it out, the list goes back to *All* (a template to
  *Templates*) without the search. Deleting is in the entry view and the list's
  selection.
- **Templates**: as on Windows (`spec.md` *Groups and tags*, *Templates*). The drawer's *Templates*
  lists the database's templates (KeePass's templates group); one opens as any entry, its empty fields
  listed too, without the star,
  with the pencil (*Edit template*: no favorite and no files, as a template's files are not changed) and
  the **bin** (to the recycle bin, with *Undo*; restored, it goes back among the templates), and **New entry from
  it** under its lines. **+** asks, in a sheet, for a **Blank entry** or one of the templates when the
  database has any (else it is a blank entry straight away); in *Templates* it makes a **new template**,
  kept in the templates group, which is made when the database has none. A new database starts with the
  starter templates, and one with no templates offers **Add starter templates** above the empty list
  (`spec.md` *Groups and tags*, #338). An entry made from a template
  gets its fields (names, values, protection), icon and tags, not its title, expiry, TOTP (nor the
  attributes another client keeps a TOTP in) or star, and no default user name.
- **QR code with the camera** (#280): a screen of its own (CameraX) with the preview; each frame's brightness is read by
  ZXing in memory and never saved, at 1920×1080 where the camera offers it, trying hard (an export's code is dense). The first QR code read closes it, and the core
  checks it as a picture's (`spec.md` *QR code*), so a code holding something else is said so. The screen cannot be
  captured, whatever *Allow screenshots* says: it shows the secret's code. The camera permission is asked the first
  time, with what it is for on the screen behind; refused, the editor says so, and a picture still works. A phone
  without a camera still installs the app.
- **Trash** (#171): the entries in the database's recycle bin. One opens read only, as any entry, with
  **Restore** (back to its group) and **Delete permanently…** (after a confirmation) instead of the star,
  the pencil and the bin. Above the list, **Empty the recycle bin…** asks first, naming how many entries go. Each
  is saved and synced as any change, and acts as on Windows (`spec.md` *Groups and tags*, *Trash*): Restore puts
  it back in the group it was deleted from, and a deletion for good stands in a merge.
- **History** (stage A2): the list of older versions with what changed, and a version shown read only, its
  values copied as in the entry view. No restoring.

### Settings

A list of sections, each with its state under its name (when the app locks, whether autofill is on, the services
and the last sync), or what it holds; a tap opens the section on a screen of its own, and Back returns to the list (from *Sync*
opened with *Set up sync*, to the entries). Autofill that is off and a sync that went wrong are in the colour of
an error. The mockup `5a` still shows tabs, as Windows has.

| Section | Settings |
|---|---|
| Locking and unlock | locking (see *Security behaviour*); biometric unlock and how often the master password is asked (stage A3) |
| Autofill | whether PswManager is the phone's autofill service, and Android's choice of it (see *Autofill*) |
| Sync | the **services**, each with how the database stands there and a sheet of its own, **Connect a service…** and **Sync now**; **Sync this database**; the visible copy's folder, or the database's own file on this phone; how often to check for changes. See *Syncing with every connected service*. Another database is *Use another database…* on the unlock screen |
| Database | kept in the database file, as on Windows (`spec.md` *Database settings*, #193): first the **master password and key file** (below), then name, description, default user name, history limits (lowering one says how many versions go first), and the **encryption** (cipher and key derivation, with a **Test** that times an unlock on this phone and a warning when it is heavy for a phone). Each change is saved and synced like an edit. The **master password and key file** too, as on Windows: the current master password first, then a new one (typed twice, with the strength, the eye on the first field and the rules for a new master password, #224) and / or a key file chosen in a folder, or a **new key file** the app makes in a folder (as Windows' *New…*), or none. Android's pickers refuse some folders for every app (one named *Data*, say), so a key file is reached through a folder: Android's folder picker (the app then lists its files), or, with **All files access** turned on for PswManager (asked for only here, never needed otherwise; not in the Google Play build, see *Files and folders on the phone*), the app's own view of the phone's folders; the key file stays where it is and only it is read; after a confirmation that other devices will need the new key, a synced database syncs first and goes up at once after. The phone unlocks with the new key file from then on, and the key sealed for fingerprint unlock goes (sealed again at the next unlock with the password). When **another device** changed the key, the sync finds it: in a service it asks as for any file on another key (*Syncing with every connected service*); for the database's own file on the phone the **new key** screen opens by itself, as Windows' dialog does (*Not now* keeps working with the phone's copy, whose changes wait; the toolbar's key and the sync sheet's **Enter the new key…** offer it again): the file is synced with the key given (refused when it does not open it either), and the phone takes it from then on, as on Windows (a copy that says it changed back to a key the phone was moved off is asked for the same way, never followed by itself) |
| Appearance | theme; download site icons; swipes on the list (#194) |
| Clipboard and screenshots | clearing the clipboard, screenshots (see *Security behaviour*) |
| Modules | the **cloud stores** and the **autofill categories** (logins, cards), each with its switch, its label and hint from the core's registry (#412); see *Modules*. A folder and a document are how the app reaches a file at all and cannot be turned off; a connected store stays on (its switch disabled, with why) until it is disconnected. The import and export formats are not offered: turning one off only loses a feature |
| About | version; database format (KDBX 4.1); a link to the GitHub repository, opened in the browser |

The phone's own settings belong to this phone; they are not synced with the PC (the Database section's are the file's). Their names, defaults and limits are the
PC's where both have one (`crates/core/src/settings.rs`). The screen opens from the toolbar's ⚙ (and a swipe to the left on the list).

## Security behaviour

| Setting | Default |
|---|---|
| Lock when the app goes to the background | after 30 s (at once, 30 s, 1 min, 5 min, never) |
| Lock when the screen turns off | on |
| Lock after inactivity while in front | 5 min (1–60, or never) |
| Clear clipboard after copying | 20 s (5–120) |

- Locking drops the key and every decrypted value in the backend, as on Windows.
- **Inactivity** is timed by the backend, as on Windows (#378): the page reports a touch, a key or a
  scroll (at most every 5 s), coming back to the app and unlocking count as use, and the lock is checked
  every 10 s while the app is in front.
- **Clipboard:** a copied secret is marked sensitive (`ClipDescription.EXTRA_IS_SENSITIVE`, Android 13+),
  so the keyboard's clipboard suggestions and the system's copy preview do not show it. It is cleared after
  the set time only if it still holds the copied value, as far as Android lets the app tell (an app in the
  background cannot read the clipboard; it then relies on the change it last saw). The clearing outlives the
  app: if Android stops it first (swiped away from the recent apps, or ended in the background), WorkManager
  clears the clipboard 5 s after the set time, or as soon as Android lets it run (a force stop holds it until
  the app next starts). It keeps no secret, only a random token the copy carries in its description: with the
  app in front, only a clip with that token is cleared; in the background, whatever is there, as the app's
  own clearing does then.
- **Screens are not captured** unless *Allow screenshots* (Settings, Clipboard and screenshots; off by default, #192) is on:
  `FLAG_SECURE`, so screenshots and screen recording show nothing and the recent-apps thumbnail is blank.
  The switch applies at once to the app's window and to every screen opened after it, the credential
  provider's included; it is kept per phone, not in the database.
- **An opened attachment** is copied to a folder of its own in the app's cache (`cache/open/<random>/`)
  and handed to the other app through a content URI (`FileProvider`) with read permission only. The folder
  is deleted when the database locks and when the app starts. APKs and scripts are not opened.
- The app's private storage is **excluded from Android's backup** (Auto Backup and device-to-device
  transfer): it holds the encrypted tokens and the icon cache, which another device could not decrypt
  anyway.
- Nothing secret is written to logs (`logcat`), the state file or crash reports.

## Credential provider (stage A5)

PswManager is a credential provider on Android 14+ (`docs/credential-provider-research.md`): turned on
in *Settings → Passwords, passkeys & accounts* (and picked there, or as the *preferred service*, since
Android offers Google first). Android asks it when an app or a site in a browser wants a passkey.

- **The service** (`PswmCredentialService`) answers at once, from memory only. Locked, its one answer is
  **Unlock PswManager**: nothing about entries is told.
- **Unlock** (#161) is a small screen of its own, outside the app's window (Android often starts the
  process for the service alone): the fingerprint, with the key sealed for biometric unlock, when the
  setting allows it and the master password is not due; else the master password (with the key file, when
  the database has one). The database is then unlocked for the app too: the app and the provider share
  one session, and the app shows the list when it is opened. The typed master password counts as asked
  for (the fingerprint is offered again for the set days); the key is sealed for biometric unlock only by
  the app's own unlock. A sealed key that no longer opens the database is deleted, as in the app.
- **Locking after an unlock there:** as *Lock when the app goes to the background* says, but never sooner
  than a minute (a passkey is used right after), and not while the app is in front, or after it unlocked
  itself (its own rules apply then). *Never* keeps it unlocked. Without the app's window there is no
  screen-off or inactivity lock; they apply once the app is opened.
- **Signing in with a passkey** (#162): unlocked (or right after the unlock above), the service offers the
  passkeys whose relying party is the site's (compared case-blind; only those the site allows, when it
  names some), each with
  its entry's title and user name. Picking one asks for the fingerprint or the phone's screen lock (the
  system's prompt; the master password is asked only to unlock), then
  the core signs (`webauthn::sign`). A browser on Google's list of privileged apps (kept with the app)
  speaks for the site: its origin and client data hash are used; any other app signs for itself, its
  origin being its signing certificate (the site checks it is its own app).
- **Saving a new passkey** (#163): asked to make a passkey, the service always offers *PswManager*.
  Picked, it unlocks first if need be (the unlock above), then shows who asks (the site a browser speaks
  for, or the app) and asks where the passkey goes: a **new
  entry** for the site (its name, the user name, `https://<site>`), or one of the site's entries (its URL
  on the site or under it) that has no passkey yet (KeePassXC keeps one per entry). The user is verified
  (the fingerprint or the phone's screen lock), the core makes the passkey (ES256, attestation "none")
  and keeps it as KeePassXC does (`KPEX_PASSKEY_*`, `FLAG_BE`/`FLAG_BS`, tag *Passkey*); the database is
  saved and goes up with the next sync (or in the background), so the passkey also works in KeePassXC
  on Windows. When the database already has one of the passkeys the site names (`excludeCredentials`),
  none is made and the site hears so. A browser's page must be on the site it asks for (or under it). An
  app is not checked against the site (no Digital Asset Links): a passkey it makes works only for that
  app, as the site checks the app's signing certificate.
- **Passwords through Credential Manager** (#164): apps that ask Credential Manager for a password
  (`GetPasswordOption`) or offer one to save (`CreatePasswordRequest`) get PswManager too. This is not
  Android's autofill (`AutofillService`), through which most apps and every site in a browser fill:
  see *Autofill*. Who asks decides the entries: an **app** by its package, among an entry's URLs
  as Keepass2Android keeps it (`androidapp://<package>` in URL or `KP2A_URL_n`), and its signing
  certificate (below); a **browser** on the
  privileged list by its page's host, which must be that of the entry's URL or of one of its further
  URLs (`KP2A_URL_n`, #236; a `www.` aside; not the site's other hosts). Picking a login asks for the fingerprint or the phone's screen lock, then the user name and
  password go to the app, the entry checked again to be for it. Saving shows who asks and where it
  goes: a **new entry** (named after the app,
  or the site's host; URL `androidapp://<package>` or `https://<host>`), **updating** one of its
  entries (the one with the user name offered first; for one with another user name it says only the
  password is replaced): the password is replaced (the old version goes to history), the user name kept
  when the entry has one; or **another entry**, searched among all (*Picking an entry*), which is linked
  first. It is verified the same way, saved, and goes up with the next sync; a toast names the entry it
  went to, its title and user name (#322).
- **Picking an entry** (#270), as Keepass2Android does when no entry is for an app or site: a search
  over the entries in use (title, user name or URL holding the text, any case; those with a password
  first, at most 50). The entry picked is **linked** to who asks: the app's `androidapp://<package>`
  or the site's `https://<host>` becomes its URL when it has none, else its next further URL
  (`KP2A_URL_n`), and an app's entry keeps the app's certificate. An app is linked only once the user
  confirmed it (*Trust this app?*, showing its certificate): linking hands the entry to it. An entry
  that keeps another certificate for the app's package is not linked. The entry is saved (the old
  version goes to history) and goes up with the next sync; from then on it is offered to the app or
  site like its own.
- **An app's certificate:** any app can take any package name, so an app's entry keeps the app's
  signing certificate in an ordinary attribute, `PSWM_APP_CERT_<package>` (`android:apk-key-hash:` and
  its SHA-256, as for passkeys), which KeePassXC and Keepass2Android keep as it is. An entry that keeps
  another certificate for the package is not offered to the app, and it cannot change it. An entry
  for the package that keeps none yet (made in Keepass2Android, or saved before PswManager kept
  them) is offered, but its login goes, or its password is replaced, only once the user confirmed the
  app (*Trust this app?*, showing its certificate, after the fingerprint); the entry keeps it then.
  An app whose signing key changed gets its entries again once that attribute is deleted and the app is
  confirmed again.

## Autofill

PswManager as Android's **autofill service** (`AutofillService`, #236): the user name and password fields
of other apps and of pages in browsers offer the entries for them, under the field (or in the keyboard's
row, as the phone shows autofill).

- **Turning it on:** the phone keeps one autofill service, chosen in Android's settings. *Settings →
  Autofill* says whether PswManager is it and opens Android's choice. Chrome fills through it
  only with *Autofill using another service* on in its own settings; other browsers as they do.
- **The fields:** a screen's user name and password fields, by what they say they are (autofill hints,
  a page's `type`, the input type), else by words in their id or hint (*user*, *login*, *email*,
  *password*…); a text field just before the first password is taken for the user name. A sign-in in two
  steps gets the user name first, then the password. PswManager's own screens are not filled. A screen
  that cannot be read has no login fields: nothing is offered, and the autofill service keeps running.
- **Who asks**, as for the credential provider (*Credential provider*): an **app** by its package among
  an entry's URLs (`androidapp://<package>`, `KP2A_URL_n`) and its signing certificate (*An app's
  certificate*); a **page** by its host, which must be that of the entry's URL or of one of its further
  URLs (`KP2A_URL_n`; a `www.` aside), only when the
  browser showing it is on Google's list of privileged browsers, signed as listed: any app can put a
  web domain into its views; a plain `http` page (or one whose scheme the browser does not say), the
  browser's own screens and a page without a domain are no one's: nothing is offered or saved there. The
  core decides who asks from what the app reads of the screen and of the asking app (#315).
  A field in a frame from another site goes by that site. A page in another browser is taken for that
  browser, as an app. On a form that changes the password (current, new, again), the one saved is the
  new one: the field marked `new-password`, else the last. To read the
  certificate of the app being filled, the app declares a query for the apps with a launcher icon
  (Android 11 hides other apps otherwise), which makes them visible, browsers among them, without
  `QUERY_ALL_PACKAGES`, which Google Play keeps from a password manager (#306, #394): only the
  certificate of the app being filled is read. An app without a launcher icon stays hidden, and nothing
  is offered or saved there.
- **Locked:** the only offer is *Unlock PswManager*, which nothing about the entries is told with; it opens
  the unlock screen of the credential provider (fingerprint when allowed, else the master password), and
  the fields then offer the entries.
- **Unlocked:** each entry for who asks, if it has a password (expired or not), is offered by its title
  and user name only, at most 10 (all the offers go to Android in one call of limited size; the rest found
  through *More entries in PswManager…*, below). Its values leave the database once it is picked: the
  entry is checked again to be for who asks, and an app's entry that keeps no certificate for it asks
  *Trust this app?* first (and keeps it then). The phone's screen lock or fingerprint is not asked again:
  the database is unlocked, as in the app.
- **Another entry** (#270): last comes *Choose an entry in PswManager…* (*Another entry in
  PswManager…* when entries are offered, *More entries in PswManager…* when more than are
  offered): it opens *Picking an entry* (unlocking first if
  the database was locked meanwhile), links the entry picked to the app or site, and fills the fields
  from it. An entry made in Keepass2Android with only the server's address, say, is found this way once
  and offered from then on.
- **Saving** (#270): a password typed into a screen PswManager offered for (locked or not) is offered to
  save once the screen is done with (Android's *Save to PswManager?*, when the app's screen closes or a
  page's fields go), with the user name typed beside it, or in an earlier step of the same sign-in. A
  screen with no password field offers nothing to save; nor does a login filled from PswManager unchanged.
  *Save* opens PswManager's save screen: unlocked first if need be (as above), then who asks and where
  the login goes, as when an app offers one through Credential Manager (*Credential provider*): a **new
  entry** (named after the app, or the site's host), **updating** one of the entries for who asks (the
  password replaced, the old version in history, the user name kept when the entry has one), or
  **another entry** picked among all and linked, verified with the fingerprint or the phone's screen
  lock, *Trust this app?* for an app's entry that keeps no certificate and before linking an app. It is saved and goes up with the next sync; a toast names the entry it went to (its title and user name, #322), or tells why it was not saved.
  What was typed is held in memory only until the save screen takes it, not in the screen's intent,
  which Android would give back to the app started again (#306): then it is gone, and said so.
- **Cards** (#412): a form's card fields — by their autofill hints or `autocomplete`
  (`creditCardNumber`/`cc-number`, the security code, the expiry as one field or its month and year,
  the cardholder's name), else by words in their id, name or hint (*cardnumber*, *cvv*, *expiry*…) — are
  a card's only with a number field among them, on the number's page (a payment form may be a frame of
  its own), and are never taken for a login's (a code is often a password field). They offer the cards
  in use, each by its title, brand and last four (*Travel card · Visa •• 1111*), at most 10, to whoever
  asks (an app or a page, as above; a card is not for one of them). Picking one asks for the fingerprint
  or the phone's screen lock **every time**, even unlocked, since the number and the code are not for one
  app or site — or, when the database locked again since the offer was made (in the background, say),
  unlocks it first (the fingerprint when allowed, else the master password), which is the check then; then the number (as digits), the code, the cardholder's name and the expiry fill the form:
  one text field gets `MM/YY`, a date field the month's first day, and a month and a year as text (`12`,
  `2030`) or as the option of a list that names them (`12`, `December`, `2030`, `30`) — a page's lists are
  told apart by their options when nothing else says what they are. What makes an entry a card, and the names its fields
  may have (Keepass2Android's among them), is the core's (*Modules*). Locked, a card's fields offer
  *Unlock PswManager* too. With cards turned off in *Settings → Modules* nothing is offered for them;
  logins are untouched either way.
- **Saving a card** (#412): a card typed into a form PswManager offered for (locked or not) is offered to
  save once the form is done with (Android's *Save to PswManager?*, for the card's number with its other
  fields; a screen with a password field saves the login instead). *Save* opens PswManager's card save
  screen, unlocked first if need be: the card typed in is named by its last four, and it goes into **the
  card with the same number** (offered first), a **new card**, or **another card**, verified with the
  fingerprint or the phone's screen lock. A new card is titled by its brand and last four (*Visa •• 1111*)
  with the starter template's fields and icon (*Cardholder*, *Card number*, *Expiry*, *CVV*; the number
  and the code protected); an existing card keeps its own field names, a value the form lacked stays as
  it was, the old version goes to history, and an expiry it keeps as the entry's own date (as
  Keepass2Android's template does) stays there. The expiry is the form's own field, else its month and
  year (`MM/YYYY`). It goes up with the next sync; a toast names the entry it went to. What was typed is
  held in memory only until the save screen takes it, as a login is. Nothing is offered to save with
  cards turned off. A card is not linked to who asked: it is for any of them.
- **Not yet:** inline offers in the keyboard, and filling addresses and TOTP codes.

## Synchronisation

The sync decision, the merge and the conditional upload are those of `spec.md`, run by the same code.
What differs is **when**: Android stops apps in the background, so there is no polling from the
background.

| Moment | Sync |
|---|---|
| Unlock (including after start) | yes; the working copy shows at once, the list updates when the sync finishes |
| The app comes back to the front, unlocked, more than 1 min after the last sync | yes |
| An entry is created, edited or deleted (stage A2) | upload about 10 s after the last such change (tags and the star alone wait for the next sync, as on Windows) |
| The app goes to the background with changes not uploaded | an upload at once; if Android stops it, a WorkManager job (once there is a network, when every file it goes to is in a service) uploads the working copy later |
| Lock (by hand or on its own) | an upload only, as on Windows: a merge waits for the next unlock; the WorkManager job too when changes are waiting |
| Pull down on the list, or **Sync now** | yes, with a service connected |
| While the app is in front and unlocked | every service is checked every 5 min (1–60, or off), as on Windows: timed by the backend from the last sync's end, checked every 10 s (#388) |

- The background upload never needs the database's key: it uploads the encrypted working copy to each
  service that lacks its changes, conditional on the revision of the file there. A file that changed meanwhile is left
  alone: the merge waits for the next unlock.
  - The job runs the same Rust code through JNI. With the app alive in the process it is the app's own upload
    (after a sync that runs); in a process Android started for the job, the core reaches the Keystore and the
    picked documents through plain Kotlin classes (`Keystore.kt`, `DocumentIo.kt`), as the plugins do.
  - It is tried again only when a service was offline or failed, ten times at most (WorkManager's backoff from a
    minute), and then only with the services that still lack the changes. A database with a file of its own on the phone
    needs no network for that one: the job runs without one first, and what is left waits for a network. Waiting for the unlock or for signing in to the store again is left for the app. A job already
    waiting or running is kept: it sends whatever is waiting when it runs.
- **Offline:** everything works on the working copy; the status says changes are waiting.
- **Status line** (bottom of the list) with the same texts as on Windows (*Status* in *Syncing with every connected
  service*, `spec.md`), and *Syncing…*. The database's own file on the phone is not counted among the services and goes
  by its name: *base.kdbx has another password*. Tapping the line opens the **Sync** sheet: the last result, each
  service with how the database stands there (one that needs the person opens its sheet), the copy or the file on this
  phone, and *Sync now*. A sync error never blocks reading or editing.

### Connecting a cloud account

- OAuth 2 with PKCE, in the default browser, with no client secret. A loopback redirect does
  not work on a phone, so each store needs an Android redirect registered for the app:
  - **Dropbox** (stage A1): a custom-scheme redirect, `io.github.olegg90.pswmanager://dropbox`, registered
    in the Dropbox app console beside the localhost one (decided in A1: Dropbox accepts it, so no SDK).
  - The browser comes back to the app's scheme with the store as the host; only the sign-in waiting for
    that address takes the answer.
  - **OneDrive** (stage A4): a custom-scheme redirect, `io.github.olegg90.pswmanager://onedrive`, registered
    in the existing Entra app (*Mobile and desktop applications*) beside the localhost one, as for Dropbox;
    Microsoft accepts it for personal accounts (checked: a redirect not registered is refused).
  - **Google Drive** (stage A4): an Android OAuth client for the package name and the release key's SHA-1,
    with its *custom URI scheme* turned on (Google keeps it off for new Android clients); the redirect is
    `io.github.olegg90.pswmanager:/oauth2redirect`, and the client has no secret.
- The same narrow access as on Windows (Dropbox's app folder, OneDrive's app folder, Google's `drive.file`).
- The clouds' files are reached through SyncKit's stores and synced through its class A, as on Windows
  (#439, *Connecting a cloud account* in `spec.md`); the sign-in above stays the app's, and SyncKit renews
  the access token with the refresh token kept here.
- The refresh token is kept in the app's private storage, **encrypted with a key in the Android Keystore**
  (not bound to a biometric, so the background upload can use it). *Disconnect…* and *Use another database…* delete it.
- **A WebDAV server** is connected to as on Windows (*WebDAV* in `spec.md`): a sheet asks for the folder's
  address, the user name and the password instead of the browser, and they are kept, encrypted the same
  way, once the server has listed the folder with them. From then on it is one more service; its sheet's *Sign in* asks for them again when the server
  turns the password down, and *Another folder or login…* there opens the form with the address and user name kept.
  A server on the home network (a private address, or a name without a domain or
  under `.local`, `.lan`, `.home.arpa`) needs Android 17's *local network* permission (in *Nearby
  devices*), asked when it is connected to: without it Android drops the connection, which looks like a
  server that does not answer. A Tailscale address goes through its VPN and needs none.

### Syncing with every connected service

The database syncs with every connected service. The rules, the questions and the status texts are those of
*Syncing with every connected service* in `spec.md`; the screens were designed in
[design/sync-every-service.html](design/sync-every-service.html). What differs on the phone:

- **Services** are the clouds and the WebDAV folder. The first run still picks one, and the file in it;
  the rest are connected in *Settings → Sync* with **Connect a service…**, which offers those not connected yet and not
  turned off in *Modules*. The database goes there at once.
- **A service's sheet** (a tap on its row) has what there is to do: *Sign in*, *Enter key…* or *Decide…* while it
  needs that, *Choose another file…*, *Another folder or login…* for WebDAV, and *Disconnect…*, which signs out and
  leaves the file there as it is.
- **A local file** keeps its document as the database's own file and syncs with the connected services besides. The
  document is no service: it is not offered to another database, and *Sync this database* turned off leaves it syncing.
  The database's name in the services does not change when the file is chosen again.
- **The visible copy** stays one, whatever the number of services (*A synced database and its visible copy*). It is
  written while *Sync this database* is off too.
- **Questions** come up in a sheet over the list, each once per unlock and only while nothing else is open there; after
  that the service's sheet has them. The copy of a file that gives way is kept in the app's private storage, beside the
  working copy; the app has no screen to get it out yet.
- **The key** given for a service's file may use the key file the phone has, another one, or none. When the database takes
  that key, the phone unlocks with it from then on, as after the *new key* screen.
- **After the update** the store the database synced with becomes the one service, so there is nothing to ask. Should
  something change (a service connected before the person agreed), the app asks at the unlock: **Start** or **Later**.
- *Use another database…* signs out of every service and deletes the working copy with the copies kept beside it. It is
  refused while the database has changes that one of its files lacks (whether or not *Sync this database* is on), or
  has no file outside the app, unless the visible copy holds everything.

## State

- One JSON file in the app's private storage: settings, the services, the database (its file's URI, key file URI,
  sync — its remote files, the sync state and the sync name — and its name, description and UUIDs as last unlocked), as in
  `spec.md` *State*. Never the master
  password, a token or any secret.
- The encrypted tokens, the encrypted key for biometric unlock and the icon cache are beside it, in the
  app's private storage.

## Technology

- **Shell:** Tauri 2 mobile (Android), the same plain-TypeScript frontend approach as on Windows, with
  layouts of its own for the phone.
- **Shared core:** the KDBX handling, merge, sync decision, stores, TOTP, generator and icon fetching move
  from `src-tauri` into a crate `crates/core` that both apps use (stage A0), with no change in behaviour on
  Windows. Windows-only parts (tray, hotkey, Credential Manager, file watching, autostart) stay in the
  Windows app.
- **Kotlin plugins** for what only Android offers: file and folder access (SAF), the Keystore and
  biometric prompt, the sensitive clipboard, `FLAG_SECURE`, the app's lifecycle (front, background, screen
  off), WorkManager, opening attachments, the autofill service (apps and Chrome).
- **Build:** only in CI. The Android SDK, NDK and JDK have no Windows-on-ARM64 builds, so the APK is built
  on GitHub Actions (Ubuntu): every push to a branch with Android changes builds an APK as an artifact,
  a release build signed with the app's key, so it installs over the released app and keeps its data, and
  what is tried is what is released (a run without the key's secret, a fork's or Dependabot's, builds a
  debug APK). A `v*` tag builds the **release APK** the same way and attaches it to the GitHub Release beside
  the Windows exes. Both apps have one version (the root `Cargo.toml`), which the tag must match.
- **Google Play build** (#394): the same code, made with `PSWM_PLAY_BUILD=true`, which merges
  `app/src/play/AndroidManifest.xml` over the release build's manifest and so leaves out All files access
  (not a product flavor: Tauri's flavors, the ABIs, name the Gradle tasks its CLI runs). The app asks at run
  time whether its manifest requests the permission, so the code stays one. The tag's run also builds
  it as a bundle (AAB, arm64 only), signed with the same key and kept as the run's artifact
  `pswmanager-play` for the Play Console, not on the release; the *Android* workflow started by hand with
  *play* builds its APK to try on the phone, and its AAB.
- **Signing key:** made once: a PKCS#12 store (alias `pswmanager`, one password for the store and the key),
  kept in the CI secrets (base64) with its password, and a copy is kept by the owner outside the repo (as an
  attachment in the PswManager database). Any workflow in the repo can use the secrets, so a change to a
  workflow is reviewed before it runs on a branch. Losing it means the
  app cannot be updated in place, and the stores' Android registrations (which use its hash) must be made
  again.
- **On the PC:** only `adb` (platform-tools), to install the APK on the phone and read `logcat`. The phone
  has USB or wireless debugging on. There is no emulator on this PC (no ARM64 emulation); the app is tested
  on the reference phone.

## Modules

As in `spec.md` *Modules*: import and export formats, cloud stores, icon packs and autofill categories
are in-tree optional modules behind registries in the shared core (#412). The registries route the
existing code; the Tools sheets (*Import from a file*, *Export to a file*) and *Settings → Modules* render
from them (a `Module` carrying its label and hint — the single source, no copy in the frontend), and
the first run and the Sync section leave out a store turned off (their longer texts, naming the app's folder
in each store, are the phone's own); and a per-device `disabledModules` setting, switched in *Settings → Modules* (the cloud
stores and the autofill categories), turns a module off. A folder and a document cannot be turned off,
nor a connected store (the core refuses the setting). Disabled means absent: a store that is off is not offered
in the first run or the Sync section, and the backend refuses it before any sign-in; a file whose importer
is off, or an export to a format that is off, is refused with that said; nothing new links to a store that is off, and a
database synced there pauses, local-only, until the store is turned back on or disconnected, its
status saying the store is turned off and that changes wait here (never "Synced"); the router reads the
fillers' toggles again at each unlock, whether the database is unlocked in the app or from the autofill
service, and as soon as a switch changes. The `CardFiller` pilot (Phase 3) is the `card`
autofill category: the core owns what makes an entry a card, its brand and the redacted offer (brand and
last four, never the full number or CVV), and the fields a form takes. A card is read whichever app made
it: the importers' names (`Card number`, `Card code`, …), the starter template's (`Card number`, `CVV`,
`Cardholder`, `Expiry`), Keepass2Android's template in the language its UI had (`Number`/`Номер`/`Nummer`,
`CVV`/`Sicherheitscode`, `Card holder`/`Власник картки`, the expiry as the entry's own expiry date) and
the autofill hints K2A saves under (`cc-number`, `cc-csc`); names match without regard to case, a blank
field (a template's left empty) counts as none, and a generic `Number` counts only when it passes Luhn.
The expiry is the field named so (`Expiry`, `Expires`, `Valid thru`, `Дійсна до`…), else the one field
whose value reads as a month and a year (`12/30`, `1/2030`: SafeInCloud's cards keep their own names),
else the entry's own expiry date. The Kotlin autofill service detects card fields and
asks (*Autofill → Cards*); the router offers the cards redacted and gives one card's fields only on a
request of its own, after Kotlin verified the user, from memory, the number and code wiped once handed
over. Windows/browser parity is a documented follow-up (the KeePassXC-Browser protocol has no card
filling, and Auto-Type has no card semantics). Passkeys and TOTP are never modules, and the autofill router's
policy (who asks, locked behaviour, limits, confirmations) stays in the core.

## Testing

- **Automated:** everything the core does is tested on the PC as now (`cargo test`), once it is in
  `crates/core`; the Windows app's tests keep passing after A0 unchanged. The Android-only parts (SAF save,
  lifecycle triggers, Keystore) are thin and tested by hand.
- **By hand on the phone, before a release:** first run with Dropbox, OneDrive, Google Drive and a local file;
  a second service connected, one out of reach, a file of another database met there, each disconnected again (the
  visible copy is then the file); unlock;
  search, view, copy and the clipboard clearing; TOTP; lock on background, screen off and inactivity;
  screenshots blocked, and shown once *Allow screenshots* is on (the window at once, other screens as they
  open); opening an attachment and its clean-up; sync at each moment of the table, offline and
  back; biometric unlock and its invalidation (stage A3); importing from Google Password Manager (with
  test entries) and the entries then on Windows.
- **Compatibility gate** (as in `spec.md`), with the phone in it: a change made in PswManager on the phone
  reaches PswManager on Windows and Keepass2Android, and theirs reach the phone, without loss — through
  each supported store and for a local file.

### Known issues

- **A FORTIFY abort at exit.** In about a third of the closes with Back or a swipe from Recents,
  `adb logcat -b crash` shows one line,
  `F libc: FORTIFY: pthread_mutex_lock called on a destroyed mutex`,
  yet the process ends on its own with `exited cleanly (0)`, and no tombstone or backtrace is written
  (the exit wins the race). The exit is the Tauri runtime's: when the last window is destroyed, the event
  loop ends unless the app prevents it, and tao calls `std::process::exit` on the thread it runs the app
  on. The faulting thread was `RenderThread` (Android's hardware UI renderer, HWUI) in 3 of 3 traced
  runs, and the mutex has the same address in every run, so it lives in a library zygote preloads; most
  likely `exit` runs that library's C++ static destructors while `RenderThread` still works. The same
  abort happens in builds from before the background upload, and there is no sign of the app's own code
  in it. Nothing shows to the user. Left to Tauri/tao: ending the process with `_exit` in `RunEvent::Exit`
  would hide it, but would skip Tauri's own clean-up, which runs after that event.

## Stages

Each stage is a GitHub issue and lands in one or more PRs.

- **A0 — Shared core:** move the platform-free code into `crates/core`; the Windows app uses it with no
  change in behaviour; its tests run against the crate.
- **A1 — First usable app:** the Tauri Android project and CI (a signed APK per push and on
  tags); the signing key; Dropbox (the sign-in question decided first); a local file through SAF;
  the visible copy's folder; first run; unlock with a master password and/or key file; list, search, drawer
  (groups and tags), entry view, copying with the sensitive clipboard, TOTP, attachments opened, site
  icons; sync with every trigger and the status line and sheet; locking and `FLAG_SECURE`; settings
  (General, Appearance, Sync, About).
- **A2 — Editing:** the editor with the generator and strength indicator, new entry, delete to the recycle
  bin, the favorite star, tags as chips, expiry date, TOTP secret, files changed in the editor; entry
  history read only.
- **A3 — Biometric unlock:** the Keystore key, the biometric prompt, the master password every 14 days.
- **A4 — More stores:** OneDrive, then Google Drive (one PR each), with their Android registrations.
- **Autofill** (#236, #270): the autofill service, filling in and saving logins.
- **Later:** several databases and creating one; backup;
  managing tags; restoring a history version; password health.
