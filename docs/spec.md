# PswManager — MVP Specification

A personal, minimal password manager for Windows 11 that lives in the tray. The data is a standard
KeePass database (KDBX 4), so the same file stays usable in the rest of the KeePass ecosystem. The guiding
principle: **fast access to one's own passwords**. Anything that is not finding, copying or editing an entry
stays out.

## Product

| | |
|---|---|
| Display name | PswManager (working name) |
| Executable / CLI | `pswm.exe` |
| Repository / data folder | `pswmanager` |
| Platform | Windows 11 (WebView2 is part of the OS); Android phones — see [`spec-android.md`](spec-android.md) |
| UI language | English only |
| Distribution | A single portable `pswm.exe`: no installer, not code-signed, no auto-update |
| License | MIT |

### Devices

| Device | Client |
|---|---|
| Windows PCs | PswManager |
| Android phones | PswManager for Android ([`spec-android.md`](spec-android.md)), beside Keepass2Android (which opens the same file in the same store with its own client and merges on conflict) until PswManager replaces it |
| iPad | **Out of scope for now** |

### Out of scope

An own browser extension (the KeePassXC-Browser extension works with PswManager, see *Browser integration*; Auto-Type types into any window; Android's autofill is the Android app's, #236), an own sync server, a database shared between people (each person
syncs their own), several people editing one file at the same moment, iPad, several databases unlocked
at once (one is open at a time; switching locks the other), importing from other password managers
other than from a file they exported (*Import from a file*; Android also imports through the system's
Credential Transfer, `spec-android.md`; SafeInCloud migration stays with `sic2kdbx.py`), saving changes
made to an opened attachment, sharing, KDBX 3 writing.

## Databases

A **database** is a KDBX 4 file on this PC — always a visible file the user can see, back up and open in
KeePassXC. **Syncing** is a separate property of a database: it keeps that file paired with a file
elsewhere (see *Synchronisation with a remote store*). The two are never mixed: choosing a database never
uploads anything, and setting up sync never picks another database.

- **Several databases, one open.** The app remembers a list of databases; the unlock screen shows which
  one it opens and switches between them. Each database has its own key file (if any) and its own sync.
  Only one is unlocked at a time; opening another locks the current one first.
- **Adding a database** (the choose-database screen) — three explicit actions:
  - **Create a new database**: a new, empty KDBX 4 file (AES-256 with Argon2id at 64 MiB, like KeePassXC's
    default, the recycle bin on) where the user chooses (the dialog starts in `Documents\PswManager`),
    protected by a master password (typed twice, with the strength indicator, meeting the *rules for a new
    master password*) and/or an existing key file.
    It is never made over a file already there.
  - **Open a local file**: an existing `.kdbx`.
  - **Open from a store** (a LAN folder, Dropbox, Google Drive, OneDrive): sign in, pick an
    existing file there, choose where its local file goes (by default `Documents\PswManager\<name>.kdbx`).
    The file is downloaded there and sync with that remote file is on from the start. A file the user
    chose to replace is kept as `<name>.kdbx.bak`. A synced database whose file went missing is downloaded
    to it again at the next unlock.
- **Removing a database from the list** forgets it (and its sync); the file itself stays where it is.
- Unlocked with a master password, a key file, or both. The unlock screen shows the database's key file with
  *Key file…* and *Remove*; for a database without one, a link *Use a key file…* and a line saying what it is:
  only for a database set up with one, a `.keyx` or `.key` file kept apart from it, new ones made in
  *Settings → Database*.
- **Windows Hello** (#235), as the phone's fingerprint: with *Unlock with Windows Hello* on (the default;
  offered only where Windows Hello is set up), an unlock with the master password seals it for that
  database when none is sealed or it was due, once the window has the database: Windows Hello asks once
  (the first time twice, to make the app's key first). The unlock screen then shows **Unlock with Windows Hello** (face, fingerprint or PIN), and
  *Unlock* with no password typed does the same; shown from the tray or the hotkey, the window asks at
  once. Closing Windows Hello's prompt goes back to the password field.
  - Sealed: the master password, encrypted with DPAPI for this Windows user with the signature of a random
    challenge by the user's Windows Hello key (`KeyCredentialManager`, in the TPM, signing only after Windows
    Hello asks) as the entropy, kept in the Credential Manager (`pswmanager:hello:<database file>`) with the
    challenge and the time it was sealed. The key file stays where it is and is read as for any unlock;
    choosing another key file or none deletes what was sealed.
  - The **master password is asked again every 14 days** (*Master password*: 1–90 days), after the key
    changed (here: *Change…* or a key another device set), when the sealed one no longer opens the database
    (it is deleted), and after Windows Hello was set up again. Turning the setting off deletes every sealed
    password and the app's Windows Hello key; removing a database from the list deletes its own.
- The file is read with the [`keepass`](https://crates.io/crates/keepass) crate and written as KDBX 4.1
  (`save_kdbx4` feature; 4.1 is the only version it writes, so a 4.0 file becomes 4.1 on its first save —
  KeePassXC 2.7+, KeePass 2.48+ and Keepass2Android read it). The cipher and key derivation are kept
  unless changed in *Database settings*.
- A file whose elements are out of KeePass's order (as older `sic2kdbx` versions and pykeepass write)
  opens like any other: since 0.18.6 the crate decrypts its protected values in the order they have in the
  file (sseemayer/keepass-rs#407).
- **Nothing is lost on a round trip.** Data the app does not show or change — entry history, custom
  attributes, `CustomData` (including the `SafeInCloud` JSON written by `sic2kdbx`), icons, the recycle
  bin, `DeletedObjects`, and attachments the user did not change — is written back unchanged.
- The key and every decrypted value stay in the Rust backend. The frontend receives only what it has to
  show; a password reaches the frontend only while it is revealed or being edited. Secrets in Rust are held
  in `zeroize`-on-drop types.

### Database settings

What belongs to the database itself, not to this PC, is kept **in the file** (KeePass's `Meta` and header),
so KeePassXC and Keepass2Android see the same values and change them too. *Settings → Database*, for the
open database (unlocked: every change is a save), next to *Settings → Sync*.

| Setting | Stored as | Used by the app |
|---|---|---|
| Name | `DatabaseName` | the unlock screen and the list of databases show it (as last unlocked), with the file under it, and the window title while it is unlocked; the file name when empty |
| Description | `DatabaseDescription` | shown under the name on the unlock screen |
| Default user name | `DefaultUserName` | filled in on a new blank entry (not one from a template) |
| History: versions per entry | `HistoryMaxItems` (10 by default, 0–100) | see *Entry history* |
| History: size per entry | `HistoryMaxSize` (6 MiB by default, as KeePass; 1–64 MiB) | the oldest versions go first when an entry's history is larger |
| Master password and key file | the key | see below |
| Encryption | the header: cipher (AES-256 or ChaCha20) and key derivation (Argon2id, Argon2d or AES-KDF with its rounds / memory / parallelism) | see below |
| Browser extensions | the database's custom data `KPXC_BROWSER_<name>`, as KeePassXC keeps them | listed with when they connected; **Remove…** (after asking) makes the extension connect again, an open connection included; a mark (`PSWM_BROWSER_REMOVED_<name>`) keeps a sync from bringing it back from another copy, until it is associated again; see *Browser integration* |

- **Renaming the database** changes its name, not its file. **Rename file…** (on the choose-database screen,
  beside *Remove from the list*, while locked) renames the local file in its folder, and its `.bak` and
  `.<service>.remote.bak` files with it — all of them or none; refused when the file is missing (it is opened, or downloaded
  again, first), when a file of any of those names is there, when another database in the list has it, or
  when it is the remote file a folder-synced database syncs with. A synced database keeps syncing with the same remote file, whose name stays.
- **History limits:** lowering one trims every entry's history at once (saved and synced like an edit), after
  a confirmation that says how many versions go. A version's size counts its fields, tags and files. Every
  save trims to the limits, so a merge does not bring trimmed versions back, and the files only the trimmed
  versions used leave the file (keepass-rs's `Database::remove_unused_attachments`, sseemayer/keepass-rs#386). A limit another
  client set that the lists do not offer (no limit, say) shows as one more choice.
- **The recycle bin** is not a setting: the app needs it (see *Editing*), and **Empty trash** is in the trash.
- **Changing the master password or key file** (*Change…* in *Settings → Database*, a dialog): the current
  master password is asked first (checked with the key file the database uses now); the new one is typed
  twice, with the strength indicator, and left empty for none. The first field has the eye to show what
  was typed. **Rules for a new master password** (#224), on both apps and for a new database too: at
  least 6 characters, upper- and lower-case letters, and a character that is neither a letter nor a
  digit (letters and digits of any script; a space counts; a script without cases still needs a letter
  of each case). They are listed under the field before anything is typed, each
  ticked once met, and a password that misses one is refused (with what it misses). A database opened
  elsewhere keeps the password it has: the rules apply only when a new one is chosen. A key file can be added, replaced (an existing
  file, or a new one the app makes — KeePass's XML key file, version 2.0, a `.keyx` which KeePassXC and
  Keepass2Android read — where the user chooses, never over a file already there) or removed, as long as a
  password or a key file remains. The list of databases then uses the new key file. `MasterKeyChanged` is set. The confirmation warns
  that other devices need the new key, and that the old one still opens the `.bak` files and the store's
  version history.
- **Changing the encryption** (*Change…* beside *Encryption* in *Settings → Database*, a dialog): the cipher
  (AES-256 or ChaCha20; a database with Twofish, which KeePassXC offers, keeps it) and the key derivation
  (Argon2id, Argon2d or AES-KDF) with its iterations or rounds, and Argon2's memory and threads; a kind the
  database does not have yet starts from KeePassXC's defaults. Argon2 memory above 256 MiB or an unlock
  slower than about 2 s on this PC (a **Test** button measures it: an empty database is written with these settings,
  which derives the key as an unlock does, and timed; saving measures it too when Test did not) warns that a phone may be slow or run out of
  memory, and asks before saving. Saved and synced like an edit; a sync merge keeps the
  encryption changed later (see *Merge*).
- **With sync**, a change of key syncs first, then the file with the new key goes up at once. While the
  database stays unlocked the app keeps the old key in memory to read a remote file another device changed
  meanwhile; after a lock, a remote file that does not open with the current key is reported, and the app
  asks once for that file's key to merge it. The result's key follows the newer `MasterKeyChanged` (see
  *Merge* below): when this device changed its key later, the result goes up with it; when another device
  did (the password was changed in Keepass2Android, say), the app takes that key — the working copy is saved
  with it, the result goes up with it, and the next unlock asks for it — so a key change is never undone
  silently. Nor is it undone by a copy on a key the database was moved off while unlocked (the old key, or
  the one it had before taking another device's) that says it changed to that key later, which anyone who
  knows the old key could write: such a copy is reported and asked for like one on a key not known, nothing
  goes up over it (changes here wait), and the database goes back to that key only once the user gives it
  (when another device really changed back to it, say). A copy on such a key that changed earlier is merged
  as above. A working copy another program replaced with a file that no longer opens asks for its key the
  same way. It is asked in a dialog once per unlock (*Not now* leaves an *Enter key…* button beside the
  sync status); a key given is kept in memory only, and when the database takes it, the list takes its key
  file.
- **Locked meanwhile** (#203): when the key another device moved a synced database to does not open the
  copy here, unlocking tries it on the remote file, if that changed since the last sync. When it opens and
  nothing here waits to go up, the remote file becomes the working copy (the old one kept as `.bak`) and
  the database unlocks with the new key. A change here not sent yet opens only with the old key, so the app
  says to unlock with that first (the new key is then asked for, as above). Otherwise (a wrong key, the
  remote file unchanged or out of reach) it is the usual *Wrong password or key file*. On the phone, the
  same.
- A copy on an older key (it came back from before the change) is never taken byte for byte: it is
  merged like an older file coming back, takes this device's key time and the encryption that goes with the
  key, and is written again with this device's key (a remote one kept as `.<service>.remote.bak` first).
- **Merge:** each setting is matched by its own time (`DatabaseNameChanged`, `DatabaseDescriptionChanged`,
  `DefaultUserNameChanged`, `RecycleBinChanged` for the recycle bin turned on or off, `SettingsChanged` for the history
  limits, the colour and the advice on changing the key together); the newer wins. The key follows
  `MasterKeyChanged` the same way (back to a key the database was moved off only once the user gives it,
  above), and the encryption goes with the key and, on keys changed at the same time, with its own
  later change, which this app keeps in the database's custom data (`PSWM_ENCRYPTION_CHANGED`, Unix seconds), as
  KeePass has no time for it; with equal times, or none on the
  other side, the key and the encryption stay this device's. A file on this PC that another program changed on
  the same key is taken as it is now, its encryption too.

## Window

- Search-first: the search field has focus when the window opens. Search covers title, user name, URL,
  tags and notes (not passwords). Results update as you type. Before it, a small keyboard button shows the
  keyboard shortcuts (see *Keyboard shortcuts*); the field takes the toolbar's room up to Sync and Lock.
- The **sidebar** is always shown; beside it is what its choice shows. Above its sections is **Home**
  (see *Home*); then it holds three sections:
  **Records** (the fixed **Groups**, each with its icon as on the phone, and under them **Tags**, a
  section of its own with the tags as `#work`), **Tools** and **Settings** (its tabs). Every heading has
  its icon, in bold, and folds what it holds away and back, downwards; what a heading holds is indented
  under it. Every section is folded when the app starts; two buttons at the sidebar's top right fold and
  unfold them all. When the open sections do not fit, the sidebar scrolls.
- Beside the sidebar: for Home, its page; for a group or a tag, the **list** of its entries and the
  selected **entry** (see *Groups and tags*); for a tool, its page (*Password health*, *Similar entries*,
  *Import from a file* with *Import from Google Authenticator* reached from it, *Export to a file*; chosen
  again, a tool starts over); for a settings
  tab, the settings at that tab (see *Settings*). Typing a search shows the list again. The sidebar marks what is shown. There is no filter
  menu.
- The sidebar's width is changed by dragging its edge (140 to 420 px, the list and the entry keeping their
  room; ← / →, Home and End on the edge too; a double click puts the usual width back) and is kept on this
  PC. A long tag name is cut short with an ellipsis; its ⋯ menu and count stay in place, the counts in
  one column.
- The entry view shows title, tags as yellow chips (the Favorite star stays separate), user name, password (masked, `Ctrl+H` or click to reveal), URL, TOTP code,
  notes, additional attributes, attached files (name and size) and when the entry was last changed
  (KeePass's modification time, as a date and time on this PC); an entry with older versions also offers
  **History** (see *Entry history*). Protected attributes are masked like the
  password. Each line ends in its commands as icons, as on the phone: **copy**, the **eye** to show a
  secret (crossed out to hide it again; they are hidden again once the entry is saved, merged or changed on
  another device, #367) and **open** (the URL in the browser; see *Web addresses*). Next to a file, **open**
  opens it in the app Windows uses for its type and **save** writes it where the user chooses; files are
  added (the paperclip), renamed (the pencil) and removed (the bin) in the editor
  (see *Editing*). A file's content goes between the database and the disk in the backend, never through
  the webview.
  In each value row, the field name sits above its value, as on Android.
- **Web addresses** (#254): **open** is offered on the URL and on each further URL Keepass2Android keeps
  (`KP2A_URL_1`, `KP2A_URL_2`…) whose value is an http or https address, on both apps. A value without a
  scheme counts as https, a port included (`example.com:8443/login`, `192.168.1.10:5000`); a host may be
  a domain, an IP address, or a local name with a scheme or a port (`http://router`, `nas:5000`). A bare
  word (`router`) or a number (`12`, `10:30`) is text, not an address. Site icons still come only from a named domain over https.
- Clicking a value in the entry view copies it, as its copy icon does (clipboard clearing included); a
  mouse selection inside a value stays a selection.
- Every entry in the list and the entry view shows an icon (see *Entry icons*).
- Standard Windows frame. Closing the window hides it to the tray; the app keeps running.
- The webview's own right-click menu (Refresh, Save as, Print, Share) is off; text fields keep theirs,
  for cut, copy and paste.
- The look follows WinUI 3 (Fluent), as in `docs/design/winui3`: the toolbar and the sidebar on the
  window's ground, the list and the entry on a lighter layer, an entry's values in one card, the accent
  blue of Windows.
- Theme: light or dark, or as Windows is set (the default); a setting.

### Home

- **Home** (#351) is the page beside the sidebar after unlocking, and its item above the sidebar's
  sections; Esc goes back to it from the list, a tool's page or the settings (see *Keyboard shortcuts*),
  and from Home hides the window. The search field keeps the focus: typing a search shows the list. On
  Home, `Ctrl+N`, `Ctrl+,` and `F1` work as over the list.
- It shows the database's name (or *Home*), where it is kept (as under the toolbar) and how many entries
  are in use; then four figures: *Password health*'s reused, weak and old passwords, each opening that
  report with its list alone, and the entries expired or expiring soon, opening the *Expired* group. A
  figure at zero is not a control.
- **Quick actions**: **New entry** (as `Ctrl+N`), **Scan a QR code…** (read as the editor's scan reads
  one, see *QR code*, into a new entry: the title from the URI's issuer or its label's issuer part, the
  user name from the rest of the label, the URI as its TOTP) and **Import from a file…**.
- **Generate a password** for a need: **Website** (every kind of character, 20 long, 12–64), **PIN**
  (digits, 6, 4–12), **Wi-Fi** (letters and digits without look-alikes, easy to type in by hand, 16,
  8–63 as WPA2 takes) or **Custom** (the kinds chosen as in the editor's generator, 8–64). The password
  is made by the backend's generator (the OS CSPRNG); **Again** makes another, **Copy** copies it with
  the clipboard cleared as for a copied field, and **New entry with it** opens a new entry with it as its
  password. The need and its settings are kept for the session.

### Groups and tags

The sidebar has two parts. **Groups** are fixed: an entry is in one because of what it is or what was done
to it, never by picking the group. **Tags** are the user's own way to sort entries. First is **Untagged**,
which shows entries without user tags (the `Favorite` star does not count); then every tag of entries in use
(not templates or the trash). Every group and tag shows its number of entries, the counts in one column
(#223).

| Group | Shows |
|---|---|
| All | every entry except the deleted ones and the templates |
| Favorites | entries marked with the star (the entry view and the list toggle it); stored as the tag `Favorite`, which `sic2kdbx` also writes for SafeInCloud's star and other clients see as a tag — it is not listed among the tags |
| Expired | entries whose expiry date has passed; those expiring within 14 days are listed too, marked as soon |
| 2FA | entries with a TOTP secret (not an HOTP one, which gives no code here) |
| Passkey | entries with a passkey KeePassXC stored (its `KPEX_PASSKEY_*` attributes); made here only through the browser extension (#285) |
| Templates | the database's templates (KeePass's templates group) |
| Trash | the deleted entries (the recycle bin) |

- The KDBX groups an entry sits in are not shown or edited any more; entries stay where they are in the
  file, and new ones go to its top group (new templates to the templates' group), imported ones too.
  Search runs within the chosen group or tag (the phone lists the other matches too: `spec-android.md`, *Screens*).
- **The list's order** (#390): a choice above the list sorts it by name, A to Z (the default) or Z to A
  (by the language's rules, case and accents aside), or by the time each entry was last changed, newest
  or oldest first (the same time by name; one the file keeps no time for counts as the oldest). It
  applies to every group and tag, the templates and the trash too, and to search results, and is kept in
  the settings, so it stays across restarts.
- **Several entries at once:** Ctrl+click and Shift+click select several entries in the list; a bar then
  offers **Add tag**, **Remove tag**, **Favorite** / **Not favorite** and **Delete** for all of them, saved as one
  change (tags, the star among them, keep no version in history: see *Entry history*).
- **The list's menu** (#255): a right-click on an entry, or Shift+F10 / the menu key for the chosen one,
  opens a menu for it, or for all the chosen entries when it is one of them (a right-click elsewhere
  chooses that entry first). An entry in use offers **Auto-Type** and **Duplicate** (one entry only), **Add tag**, **Remove
  tag** (when it has tags) and **Delete**, which asks first and moves it to the recycle bin; two entries in
  use also **Merge** (#348); a template
  only **Delete**; one in the trash **Restore** and **Delete permanently**. Tags work as for several
  entries above. **Duplicate** copies the entry next to it, as KeePassXC's Clone does: a new UUID,
  " (Copy)" after the title, no history, created now; its fields, tags, files, icon, colours, auto-type
  and custom data are the original's. The copy is shown and saved at once. **Merge** merges one of the
  two into the other as *Similar entries* does, whatever they have in common: a dialog keeps the entry
  the menu was opened on (the other can be chosen) and shows it as the merge would leave it, as Proceed
  does; **Merge** can be pressed only once that is shown, and the other entry goes to the recycle bin.
  **Cancel** (or Esc) merges nothing.
- **A tag in the sidebar** can be **renamed** (in every entry; to a name another tag has, the two merge)
  or **removed** from every entry, after a confirmation. The entries themselves stay.
- **Trash:** **Restore** puts an entry back where it was (the group it was deleted from, which KDBX 4.1
  keeps, a template among the templates; the top group when that group is gone, unknown or in the trash
  itself, and for an entry of a group deleted into the trash); **Delete permanently** (after a confirmation)
  removes it, its history and the files only it used, and records the deletion for other devices; **Empty
  trash** does that for everything in the trash, groups deleted into it included. A deletion for good
  stands in a merge and when an older file comes back, unless the other side changed the entry later. Several chosen entries in
  the trash can be restored or deleted permanently at once. (keepass-rs 0.15 misnumbered the other
  entries' files after a removal and kept the files only a removed entry's history used; fixed in 0.15.3
  by sseemayer/keepass-rs#374 and #375.)
- **Templates:** **New entry** (`Ctrl+N`) asks for a blank entry or one of the templates. An entry made
  from a template gets its fields (names, values, protection), icon and tags, not its title, expiry, TOTP
  secret (each entry has its own, nor the attributes another client keeps a TOTP in) or star; a
  template's own view also offers **New entry from it**. Templates are edited like entries in the Templates
  group (and deleted into the trash, restored among the templates), and **New template** (the list's button
  and `Ctrl+N` there) makes one there, in KeePass's templates group, made when the database has none.
  They are never listed
  under All, and nothing else treats them as entries (search, health report, favorites).
- **Starter templates** (#338): a new database starts with **Credit card** (Cardholder, Card number, Expiry,
  CVV, PIN; the last two protected), **Bank account** (Bank, Account holder, IBAN, SWIFT/BIC), **ID document**
  (Full name, Document number, Issued by, Issue date, Expiry date), **Email account** (IMAP server, SMTP
  server) and **Wi-Fi** (Network name, Security), their fields empty, each with its standard icon. An existing
  database never gains them by itself, as other clients share the file: while it has no templates (those in the
  trash do not count), the Templates group offers **Add starter templates**. A template's own view lists its
  empty fields too, which an entry's view leaves out.

### Entry history

Every change to an entry keeps its previous version in the entry's history (KeePass's own history, which
KeePassXC and Keepass2Android keep too, so their changes show here as well), up to the database's limits
(`HistoryMaxItems`, 10 when the database does not say, and `HistoryMaxSize`; see *Database settings*).
Tags are the exception (#181): adding, removing or renaming a tag, the Favorite star included, changes
the entry without a new version, whether in the editor, for several entries or from the sidebar; the
entry is still the newer one for a merge, and a merge files no version that differs only in its tags. An
edit that changes anything else keeps the previous version as usual, its tags included. So when another
device edits the same entry later, the newer edit wins whole: a tag change made here before it is not
kept, not even in history.

- **History (N)** in the entry view lists the older versions, newest first: when each was saved and what
  changed from it to the next newer version — the names of the fields (title, user name, password, URL,
  notes, TOTP, additional attributes), tags, icon, expiry and files. Never the values.
- Opening a version shows it like the entry view, read only: protected values stay masked until
  revealed, **Copy** works as in the entry view (clipboard clearing included), and the version's files
  can be opened or saved (its URL is not opened from there, nor its TOTP codes shown: the secret is).
  Under it, **The entry now** lists the fields whose current value differs: an unprotected one with its
  current value, a protected one only saying that it differs.
- **Restore this version** (after a confirmation) makes it the entry's current content (fields, tags, icon,
  expiry, files); the version it replaces goes into the history, as with an edit. It is saved and synced
  like an edit. If another device's change has shifted the history meanwhile, it is refused and the
  history opens again.
  Offered for entries in use and templates, not in the trash.
- Versions are not deleted one by one; the history is trimmed to the database's limit.
- **Order.** In the file the versions are oldest first, as KeePass and KeePassXC keep them: those drop the
  versions at the front when they trim. The app goes by when each version was saved, whatever the order in the
  file: its releases up to 0.26.1 wrote them newest first, and a file edited by both was in neither order. The
  order alone is no change: it is put right the next time the file is saved. A device still on such a release
  takes the order in the file for its own, and over the limit drops the newer versions, as it does with
  KeePassXC's files: every device is to be updated.
- As everywhere, the window gets the dates and the names of what changed; a value leaves the backend
  only when it is shown, revealed or copied.

### Entry icons

- An entry whose URL is an `http(s)` address and whose site has its own icon shows that icon; every
  other entry shows the default icon.
- Order: a custom icon stored on the entry in the KDBX file → a standard icon chosen for it → the site's
  icon → the default icon (the key).
- The editor chooses the icon: **Auto** (the site's icon, else the key), one of the app's own drawings
  (key, web site, account, e-mail, bank, card, identity, phone, computer, server, wireless, terminal, home,
  certificate, note, star — stored as KeePass standard icon numbers, so other clients show their own
  picture for them), or an **image file** (PNG, JPEG, GIF or WebP up to 256 KB — formats Keepass2Android can
  show) kept in the database as the entry's custom icon; an image already there is shared, not stored
  twice. Changing the icon is an edit: the previous version keeps its icon in history.
- The site's icon is downloaded **the way a browser opening the site gets it**: the start page (following
  its redirects, also to another domain), the icons its `<link rel="icon">` declares (wherever the site keeps
  them, e.g. its CDN), then `/favicon.ico`. Only https addresses on named hosts are fetched (no plain http,
  no IP addresses), each redirect checked before it is followed, so not even a redirect makes the app
  contact a plain-http or IP address. Never through a third-party favicon service, so no one else learns
  the list of sites. Only the host goes over the network — never the path, query, user name or anything
  from the entry.
- Certificates are checked against the Windows trust store. Sites behind a bot check (a "Just a moment…"
  page) answer no program but a browser and keep the default icon.
- Downloads run in the background after unlock and never delay the window; a site that fails is retried
  at most once a week.
- Icons are cached in the data folder (`icons/`), not written into the database, so fetching icons never
  changes the file and never causes a sync. A cache file is named by its host hashed with a key
  (HMAC-SHA256), so the folder does not say which sites the databases hold: the key is 32 random bytes kept
  in the Windows Credential Manager for the Windows user, made on first use. Without it the icons are kept in
  memory for the session only. Files earlier versions named by host are renamed, or removed.
- A setting turns downloading off (on by default); with it off, cached icons are still used.
- Window size and position are remembered.

### Keyboard shortcuts

| Key | Action |
|---|---|
| global hotkey (default `Ctrl+Alt+P`; changed in the settings by pressing the new combination, which needs Ctrl, Alt or Win; one another app holds is refused) | Show / hide the window |
| type anywhere | Search |
| `↑` / `↓` | Move in the list (the selected entry shows on the right) |
| `Ctrl+B` | Copy user name |
| `Ctrl+C` | Copy password |
| `Ctrl+T` | Copy TOTP code |
| `Ctrl+U` | Open URL in the default browser |
| `Ctrl+H` | Reveal / hide password |
| Auto-Type hotkey (default `Ctrl+Alt+A`; set or turned off in *Settings → General*) | Type an entry into the window in front (see *Auto-Type*) |
| `Ctrl+Shift+V` | Auto-Type the entry shown into the window behind PswManager |
| `Ctrl+N` / `Ctrl+E` / `Del` | New entry (blank or from a template; a new template in the Templates group) / edit / delete (in the trash: delete permanently) |
| `Shift+F10` / menu key | The chosen entries' menu, as a right-click opens it (#255) |
| `Ctrl+L` | Lock |
| `Ctrl+,` | Settings |
| `Esc` | Clear search, close panel (a tool's page, the settings), then Home, then hide to tray (#351) |
| `F1` | These shortcuts |

A keyboard button before the search field (and `F1`) shows every shortcut in a dialog, by group (window,
list, entry), with the global hotkey as set now. The Ctrl shortcuts the window reacts to are read from the
same table the dialog shows.

### Settings

*Settings* (`Ctrl+,`, or a tab in the sidebar's *Settings*, which opens there) shows its groups one tab at
a time, titled with the tab's name. Unlocked, they are beside the sidebar, whose *Settings* list is their
tabs; choosing a group or a tag there, or Esc, goes back. Locked (over the unlock screen), they have their
tabs down their left side and **Done**. Locking closes them, so the unlock screen asks for the password
(#262). The tabs: **General** (locking, the clipboard, Auto-Type and the browser extension), **Window** (theme, global
hotkey, start with Windows, site icons), **Database** (the open database's own settings, see *Database
settings*; disabled while locked), **Sync**, **Backup** (see *Backup*) and **About** (the version, the
database format, KDBX 4.1, with what reads it, **Check for updates** and **Open on GitHub** for the source). ↑/↓ (and ←/→) move
between the tabs, Home and End to the first and last. The tab shown stays while the app runs, through the
redraw after each change (every change is saved at once). Esc closes the settings.

About's **Check for updates** asks GitHub's API for the repository's latest release, only when pressed
(GitHub sees the PC's address and the app's name, `PswManager`, and nothing else), and says whether
this copy is up to date; for a newer one, **Open the release** opens its page in the browser. The app
itself downloads and installs nothing.

### Backup

*Settings → Backup*, for each database in the list (kept in the list, beside its key file and sync; it works
while the database is locked):
- **Back up every** *Never* (the default), *2 days*, *7 days* or *30 days*, and a **backup folder**
  (*Select…*, *Show* opens it in Explorer). Without a folder there is no backup.
- A backup is the database file as it is on this PC — encrypted, byte for byte; for a synced database, the
  working copy. **One copy** is kept: `base.kdbx` → `base.backup.kdbx` in that folder, replaced each time,
  written beside it first so it is never half-written. A folder another database of the same file name keeps
  its copy in is refused; a new folder gets a copy at once. One backup runs at a time.
- It runs at start and every hour while the app runs (tray included) for each database whose interval has
  passed since its last backup, and at once when a folder or interval is set and one is due. *Backup now*
  makes one whatever the interval. The tab shows the last and the next backup; a failure (folder gone, drive
  offline) is shown there and tried again at the next check.

## Tray

- The app lives in the notification area. Left click shows / hides the window.
- Menu: Show, Lock, Sync now (with a remote store), Start with Windows (a check mark), Settings, Quit.
- Optional start with Windows (off by default); it starts hidden in the tray, locked. The entry it adds
  under `HKCU\…\Run` launches `pswm --autostart`.
- The global hotkey shows the window, or hides it when it is already in front. A hotkey another app has
  taken is reported on the unlock screen.
- Single instance: launching `pswm` again brings the running window forward.

## Auto-Type

Windows has no system autofill for passwords, so PswManager types them, as KeePass and KeePassXC do
(#272; why, and the other ways considered: [`desktop-autofill-research.md`](desktop-autofill-research.md)).
It works in any app, browsers included, with no extension.

- **The hotkey** (default `Ctrl+Alt+A`, as in KeePass; changed or turned off in *Settings → General →
  Auto-Type*; it cannot be the window's hotkey) takes the window in front — not PswManager's own (pressed
  there, it says to press it in the other window, or to use entry-level Auto-Type), the desktop or the
  taskbar. Windows reads `Ctrl+Alt` as `AltGr`, which some keyboard layouts type characters with (Polish
  `ą` is `AltGr+A`): the settings say so beside a hotkey with `Ctrl+Alt`, which then is better changed
  (the defaults stay KeePass's, #306). While locked, the chooser (below) asks for the master password (or
  Windows Hello, which asks at once where it is set up) and the key file (the unlock screen's, or one
  chosen there), then which entry to type (always: the unlock may have been for something else); an
  unlock in the main window does as well. The window waits to be typed into for two minutes, and a
  browser that shows another page by the time the entry is typed gets nothing.
- **Which entries fit**, among the entries in use with Auto-Type on:
  - in a **browser**, those that fit the page its address bar shows, as in KeePassXC (see *Pages and
    entries* under *Browser integration*). The address is read through UI Automation: Firefox's (and
    the browsers made from it) by its id, the Chromium browsers' as the window's first text field
    outside the page, so a field the page shows never counts. A browser is any window of Firefox's
    engine (Firefox, LibreWolf, Zen, Floorp…; not Thunderbird), a known Chromium browser (Chrome, Edge,
    Brave, Vivaldi, Opera, Yandex, Arc, Thorium, Whale…), or any Chromium window that shows an address
    (apps made with Electron share its windows but show none). Browsers leave the
    scheme out of the address bar, so it is compared only when the address shows it. Never by the
    window's title, which the page chooses: a page titled like a bank gets nothing. No address read
    (asked again a few times, as a browser just started may not have it yet): nothing fits, and an entry
    chosen from the window is not typed there either;
  - in **another app**, those whose title is part of the window's title (ignoring case), or one of whose
    window associations matches it: `*` stands for any text, `//…//` is a regular expression, both
    ignoring case; without `*` the whole title must match.
- **One entry fits**: it is typed at once, unless **Always ask** is on (off by default). Otherwise the
  **chooser** asks (#307): a small window of its own, on top and centred over the window the hotkey was
  pressed in, so the main window never covers it; the main window stays as it was, hidden or shown. It says
  *Type into "<title>"* (with the site, in a browser) and lists the entries that fit; typing searches
  every entry in use. ↑ / ↓ choose, Enter or **Type** types the entry's sequence; **User name**,
  **Password** and **TOTP** type that value alone. Cancel, Esc or closing it types nothing. It steps
  aside to type and comes back to say why typing failed. Once it has gone (typed or cancelled) with
  the main window hidden, the database locks or syncs as hiding the window does (*Lock when hidden*). Why the hotkey's window was
  not typed into at once (one entry fit, but it cannot be typed there) is said in the chooser too.
- **Entry-level Auto-Type**: `Ctrl+Shift+V` or *Auto-Type* in the entry's menu hides the window and types
  the entry into the window that comes forward then (the one in front before PswManager).
- **The sequence** is that of the entry's first window association matching the window's title; else
  (no association matches, or it has no sequence) the entry's own, else its group's (the nearest group
  that has one; the root group's acts as the database's), else `{USERNAME}{TAB}{PASSWORD}{ENTER}`.
  Auto-Type is off for an entry that turns it off, or whose nearest group saying so does.
- **Sequence syntax**, KeePass's, keywords ignoring case: `{TITLE}` `{USERNAME}` `{PASSWORD}` `{URL}`
  `{NOTES}` `{TOTP}` (`{TIMEOTP}`) and `{S:Field name}`; the keys `{TAB}` `{ENTER}` (`~`) `{SPACE}`
  `{BACKSPACE}` `{DELETE}` `{ESC}` `{INSERT}` `{HOME}` `{END}` `{PGUP}` `{PGDN}` `{UP}` `{DOWN}` `{LEFT}`
  `{RIGHT}` `{CAPSLOCK}` `{F1}`–`{F16}`, repeated as `{TAB 3}` (up to 100); `{DELAY 500}` waits,
  `{DELAY=50}` sets the pause between keys (up to 10 s; 10 ms by default); `{CLEARFIELD}` empties the
  field; `+` Shift, `^` Ctrl, `%` Alt, `#` Win hold for the next key or character (for every key of
  a repeat, `+{TAB 3}`); `{{}` `{}}` `{+}`
  `{^}` `{%}` `{~}` `{#}` and the like type those characters. Anything else (`{CMD:…}`, `{REF:…}`,
  `{APPACTIVATE …}`, `{VKEY …}`, `{PICKCHARS}` …) refuses the whole sequence rather than typing part of
  it. Values are typed as they are (placeholders inside them are not read); a line break presses Enter.
- **Typing**: once the hotkey's keys are let go, characters are typed as Unicode (`SendInput`), whatever
  the keyboard layout; a key with modifiers uses the window's layout, and one that layout has no key
  for (`^a` in a Ukrainian layout) stops the sequence before its first key. Before every key the window must
  still be in front, and before every step a browser must still show the same page (not one it went
  on to after an Enter or a pause, nor another tab): otherwise typing stops and says so. A window whose program runs as
  administrator gets nothing (Windows drops the keys) and the app says why. Keys go with their scan codes,
  which remote desktops and some apps read; apps that take keys but not Unicode characters (remote
  desktops, virtual machines, some games) may still not type the values. A window chosen before a lock
  is not typed into after it, and a lock while typing stops it before the next key. The copies of the
  values the app keeps for typing are wiped as they go.
- **Editing**: the editor's *Auto-Type* part turns it on or off for the entry and sets its own sequence
  and window associations (a window title and a sequence each; one without a title is dropped). An
  entry that never had settings gets none written unless they are changed; KeePass's obfuscation
  setting, which the editor does not show, is kept. Groups' sequences and switches are used, not edited.

## Browser integration

The **KeePassXC-Browser** extension (Chrome, Edge, Brave, Vivaldi, Chromium, Firefox) fills in logins from
PswManager as it does from KeePassXC (#273; why this way: [`desktop-autofill-research.md`](desktop-autofill-research.md)).
PswManager speaks KeePassXC's protocol, so no extension of its own is needed.

- **Turning it on**: *Settings → General → Browser → KeePassXC-Browser extension* (off by default) writes
  the extension's native messaging manifests into the data folder and registers them for each browser
  under `HKCU\Software\{Google\Chrome|Chromium|Microsoft\Edge|Mozilla}\NativeMessagingHosts\org.keepassxc.keepassxc_browser`
  (Brave and Vivaldi read Chrome's), pointing at the running `pswm.exe`; again at every start, so a copy
  that moved is found. The extension knows only KeePassXC's host name, so this **replaces KeePassXC's
  registration**, and KeePassXC takes it back when it starts with its own integration on: one of the two
  serves the extension at a time, and the setting says when KeePassXC has it. Turning it off removes
  PswManager's registration (never another program's) and ends the connections.
- **The connection**: the browser starts `pswm.exe` as the extension's host (it passes the extension's
  origin, or Firefox's manifest and extension id), which only hands the messages on to the tray app over
  a named pipe of this Windows user's, `\\.\pipe\pswmanager-browser-<SID>` (only this user and the system
  may open it; no other PC). The host talks only to a pipe served by a program of the same Windows user,
  and lets it identify the host but not act as it (#295): another account on the PC that made a pipe of
  that name first gets nothing from the browser (PswManager then cannot serve it: it says so, in a notice
  and in the setting, and turning the setting off and on tries again, #306). PswManager
  not running: it is started hidden in the tray, locked. The messages are KeePassXC's: temporary X25519
  keys swapped in the clear, then every message NaCl `crypto_box`. PswManager reports KeePassXC version
  2.7.10, so the extension offers the password generator, TOTP and passkeys. A message that stops coming
  halfway ends the connection after 10 seconds; no answer is longer than the 1 MB a browser takes from
  its host.
- **Connecting an extension** (`associate`): the window asks *A browser extension asks to connect to
  "<database>"* and a name for the connection (a name in use is replaced after asking; Cancel refuses).
  The extension's identification key is kept in the database file as KeePassXC keeps it, so an extension
  connected in KeePassXC works with PswManager at once, and the other way round; sync carries it (a merge
  keeps the custom data of both copies). A connection proves its association once; another database
  opened later gives it nothing until it proves that one.
- **Pages and entries**: the extension and Auto-Type find a page's logins as KeePassXC does with its
  default settings, so they give what KeePassXC would (Android's autofill keeps its own, stricter
  rule). An entry's URL or one of its further URLs (`KP2A_URL_n`) fits a page when its scheme is the
  page's (a URL without one is https: a plain-http page, such as a service on the local network,
  needs `http://` in the entry), the port it names, if any, is the page's, and the page's host is its
  host or one below it on the same site (`login.example.com` for `example.com`, never the other way;
  the site by the public suffix list; an IP address or a local name only itself; `www.` aside). So
  `http://192.168.1.10:2283` fits that service, and `example.com` fits `https://accounts.example.com`.
- **Logins** (`get-logins`): the entries in use that fit the browser's tab. The tab's address comes
  from the browser, not from the page. Entries KeePassXC's settings keep from the site are left out: hidden from the
  extension (`BrowserHideEntry` on the entry or its nearest group saying so) or denied to the host (the
  entry's `KeePassXC-Browser Settings`). There is no question per entry, unlike KeePassXC. Each login
  carries its current TOTP code; `get-totp` gives it again, never of an entry hidden from the extension
  (it names no page, so the per-host Deny list counts when `get-logins` gives the entry). More logins
  than 1 MB holds: the first that fit.
- **Saving** (`set-login`): a new login becomes an entry titled after the page's host, with its address,
  in the group the extension names, else `KeePassXC-Browser Passwords` (made when missing), saved and
  synced like an edit. The window then comes up with the entry the login went to, new or replaced, among
  All when the chosen group, tag or search leaves it out (an open editor stays): the extension only says
  the login was saved (#322). Replacing the password (and user name) of a login the database has is
  asked in the window first, only for an entry that fits the page and that the extension may have there
  (not hidden from it nor denied to the host); the old version goes into its history. The extension can
  list the groups and make one (`get-database-groups`, `create-new-group`).
- **Generating** (`generate-password`): 20 characters of every kind without look-alikes, as the editor's
  generator starts.
- **Locked**: the extension is told the database is not open; when it asks to unlock (the user clicked
  it), the window comes up to unlock. Every connected extension is told when the database locks or
  unlocks, also while a question of its own waits in the window; `lock-database` (from a connected
  extension) locks it.
- **Questions** in the window wait two minutes for the user; one unanswered by then closes as cancelled
  (#306), as the extension has given up.
- **Passkeys** (#285), when the extension's own *Passkeys* option is on (off by default): the extension
  takes over the page's `navigator.credentials` and asks PswManager, which answers as KeePassXC does, with
  the passkeys kept as KeePassXC keeps them (made and signed by the core, ES256, as on Android).
  - Both requests are checked as KeePassXC checks them: an https page on a named host, and a site (RP id)
    that is a registrable domain (never a public suffix such as `co.uk`) and the page's host or a parent
    of it. To make one, a site that lists the page among its related origins counts too (the extension
    reads them from the site only then), and the request needs a challenge of 16 characters or more, a
    user id of 1 to 64 bytes, and ES256 among the algorithms the site lists. The client data is made
    here, for the page's origin.
  - **Signing in** (`passkeys-get`): the site's passkeys among the entries in use, but those hidden from
    the extension (`BrowserHideEntry`, as in KeePassXC, #306; they are still offered on the phone), and
    only those the request allows, when it names some. The window asks *Sign in to <site> with a
    passkey:*; choosing one is the user's verification, as in KeePassXC. With none in the database, the
    extension falls back to the browser's own WebAuthn (Windows Hello, a phone, a key) when its fallback
    option is on (on by default).
  - **Making one** (`passkeys-register`): refused when a credential the site excludes is in the database
    already. The window asks where to keep it: a new entry (titled with the site's name, its user name
    and `https://<site>`, in the group the extension names, else `KeePassXC-Browser Passkeys`), or one of
    the site's entries that has no passkey yet and is not hidden from the extension (an answer naming
    another entry cancels). It is saved and synced like an edit.
  - The authenticator data always says the user is verified (UV), even when the site prefers
    `discouraged`, as KeePassXC does: the database was unlocked with the master password or Windows
    Hello, and the user chooses in the window.
  - Refusals and Cancel answer KeePassXC's error codes, so the extension says why or falls back. Not
    done: PRF and other WebAuthn extensions (answered empty), keys other than ES256 (the site is
    refused), passkeys on localhost or `file://`.
- Not done: `request-autotype`, HTTP authentication dialogs, KeePassXC's per-entry *Allow* question.

## Security behaviour

| Setting | Default |
|---|---|
| Lock after inactivity | 5 min (1–60, or never) |
| Lock when Windows locks / the session is switched | on |
| Lock when hidden to tray | off |
| Unlock with Windows Hello (where it is set up) | on; the master password every 14 days (1–90) |
| Clear clipboard after copying | 20 s (5–120) |

- Locking drops the key and all decrypted data in the backend; the frontend clears its view.
- The clipboard is cleared only if it still holds the copied value. Copied secrets are excluded from Windows
  clipboard history and cloud clipboard.
- Nothing secret is written to logs, the state file or the console.
- An attachment opened in another app is the one secret written to disk by the app itself, because that
  app needs a file: a read-only copy in a folder of its own (`%TEMP%\pswm-open\<random>\<name>`), which
  is deleted when the database locks, when the app quits and when it starts (after a crash). A copy the other
  app still holds open cannot be deleted on Windows; the next clean-up tries again. Changes made to the copy
  are not saved back. Programs and scripts (`.exe`, `.bat`, `.ps1`, `.lnk`, `.hta` and the like) are not
  opened: Windows would run them, without the warning a downloaded file gets. They can still be saved.

## Editing

- While the editor is open, choosing something outside it (an entry in the list or its star, a group, a
  tag or its menu, a tool, a settings tab, **New entry**, **Empty trash**) first asks *Leave editing?*:
  **Yes** drops the changes, shows the entry as it was and then does what was chosen; **No** (or Esc)
  goes back into the editor where it was. Sync, Lock and the search field do not ask.
- Create, edit and delete entries. Delete asks for confirmation in the entry view, then moves the entry to
  the recycle bin (as KeePass does; created if missing). A database with the bin turned off is refused:
  entries are removed for good only from the trash.
- Values the editor only reformats (line breaks an input cannot hold, spaces around a URL, tag
  spelling, a TOTP value the app cannot read) are saved as they were, so an untouched entry saves
  unchanged. An edited entry stays in its KDBX group.
- Editable: title, user name, password, URL, notes, tags, favorite, expiry date (KeePass's *Expires*, set to the start of the chosen day on this PC; a time another client set stays while the day is unchanged; none
  by default), TOTP secret, additional attributes (add / rename / remove, protected or not: the padlock, closed when protected; the eye shows a value),
  Auto-Type (see *Auto-Type*). The group is not edited (see *Groups and tags*).
- On Windows, an additional field's name offers, as it is typed (#347), **Email**, **PIN** and **Code** while no other
  field of the entry has that name (in any case), and the entry's next further URL, `KP2A_URL_n` numbered
  after the highest it has (`KP2A_URL_1` when it has none). Any other name can still be typed.
- **A passkey is one thing**, though KeePassXC keeps it in several attributes (`KPEX_PASSKEY_*`). The entry view
  (an older version too) shows one row, *Passkey*, with its user name (`KPEX_PASSKEY_USERNAME`), its site
  when it has none; the other attributes, the private key among them, are not shown. The history, what differs in
  an older version and what another device also changed name it once, as *Passkey*. The editor has a *Passkey* section
  with that name and **Edit passkey**: only after it are the attributes shown, as additional fields, to change or
  remove, with a warning that this can break signing in. Without it they are saved as they were.
- Tags are chips: each has a remove button; new ones are typed (Enter or a comma adds one) with the
  database's other tags offered.
- **Attachments** are part of editing, as in SafeInCloud and Keepass2Android: in the editor's *Files* a
  file can be added (up to 20 MB — the whole database is synced on every change); each file's name is
  shown as text, and its pencil renames it and its bin removes it, so a file is never lost by editing its name. Other
  content for a file is a removal and an addition: no *Replace*, which would hide that the old content goes.
  Each line says what Save will do to its file (*new*, *renamed from …*). Nothing changes until **Save**, which saves the files with the rest
  of the entry as one edit (one previous version in history); Cancel drops them. The entry view only
  opens and saves files; a template's files are not changed. A picked file is read by the backend at
  once and held there until the entry is saved, the editor is cancelled or the database locks: its
  content never passes through the window. A name the entry already uses gets a number (`scan (2).pdf`)
  rather than replacing the file. A file another device removed meanwhile needs nothing to remove, and a
  new name for it has nothing left to name. A removed file stays in the database for the history version that has it:
  keepass-rs drops a file no version uses from the database's file pool, so the previous version goes into
  the history before the file is taken off the entry.
  keepass-rs cannot rename a file either: renaming lets the entry go of the file the same way and attaches
  its content under the new name (history keeps the old name). Renaming to a name another file of the
  entry has is refused.
- Every edit pushes the previous version into the entry's history, except one that changes only the tags
  (see *Entry history*).
- **Password generator** in the editor: length (default 20, 8–64; the backend allows 4 for Home's PIN),
  upper / lower / digits / symbols, exclude look-alike characters. Generated with the OS CSPRNG.
- **Strength indicator** (zxcvbn) next to the password field.
- **TOTP** (#278, `docs/totp-research.md`): codes with a countdown, from whichever layout the entry keeps
  them in, looked for in KeePassXC's order so both apps show the same code:
  1. KeeTrayTOTP's `TOTP Seed` (base32) with `TOTP Settings` (`period;digits`, `S` for Steam);
  2. `otp`: an `otpauth://totp/` URI (as `sic2kdbx` and KeePassXC write it), a bare base32 secret, or a
     KeeOtp string (`key=…&step=…&size=…&otpHashMode=…`);
  3. KeePass 2's `TimeOtp-Secret` (UTF-8), `-Hex`, `-Base32` or `-Base64` with `TimeOtp-Length`,
     `TimeOtp-Period` and `TimeOtp-Algorithm`.

  SHA-1, SHA-256 and SHA-512; 6 to 10 digits; any period. **Steam** secrets (`encoder=steam` in the URI,
  `S` in `TOTP Settings`) give Steam's five letters. HOTP (`otpauth://hotp/`, `HmacOtp-*`) has no code and
  is saved as it is; an `otpauth://hotp/` URI typed or imported (Aegis, #282) goes to `otp` as it is. Such an
  entry is not one with a TOTP (#298): no TOTP row, no copying, not in the 2FA filter (the editor shows its URI). The editor shows the TOTP as `otp` holds it, or another layout's as an
  `otpauth://totp/` URI. Saved unchanged, the attributes stay exactly as they were; changed, the TOTP is
  written back into the layouts the entry has, as KeePassXC does, so the plugin that wrote each keeps
  working: KeeTrayTOTP's pair and KeePass 2's attributes where they can hold it (removed where they
  cannot: KeeTrayTOTP takes SHA-1 only, KeePass no Steam and at most 8 digits), and `otp` when the entry
  had it or nothing else holds it (a bare secret becomes a URI there). Cleared, all of them go. The 2FA
  filter, copying, Auto-Type's `{TOTP}`, the export (a KeeOtp string as a URI in CSV; a Steam secret as a
  field in CXF, which has no place for it) and *Similar entries* use the same TOTP.
- **QR code** (#279): the scan button by the editor's TOTP field reads the `otpauth://totp/` URI from a
  QR code into the field, as if it had been typed: from the picture on the clipboard (a `Win+Shift+S`
  snip of the code a site shows), or, when the clipboard holds no such code, from a PNG or JPEG the user
  picks. A picture without a QR code, a code holding something else, or Google Authenticator's export
  (`otpauth-migration://`, read by *Import from Google Authenticator* instead) is said so; a picture with several codes gives the first
  TOTP one. Pictures over 20 MB or 16,384 pixels a side are not read. The file's bytes are wiped once
  read; the code's text goes to the editor as a typed secret does, and is never logged. The phone also reads
  the code with its camera (`spec-android.md`, #280).

## Password health

- A report, shown beside the sidebar from its *Tools* (a group or a tag, or Esc, goes back), of passwords worth changing among the entries in
  use (not the recycle bin): **reused** (the same password in more than one entry), **weak** (zxcvbn score 0–1, as the
  strength indicator rates it) and **unchanged for over a year**. Each entry is listed once, under the
  first of these that applies.
- Above the lists, a figure for each says how many entries it holds. A figure with entries shows its list
  alone (#352), marked as chosen; clicked again, every list shows. A figure at zero is not a control.
- A password's age runs from when it was last set: the oldest version in the entry's history with the
  same password, so an edit to anything else does not make it newer.
- Worked out in the backend on demand: the window gets titles and reasons, never a password, and nothing
  is sent anywhere or stored.
- Each listed entry opens in the editor with the password field focused.

## Similar entries

- A page beside the sidebar, from its *Tools* (*Similar entries*; a group or a tag, or Esc, goes back): it
  says what it looks for, with check boxes for what makes entries similar (#267): **Title**, **User name**
  and **URL** (the last two ticked at first; the choice holds while the app runs). Nothing is looked for
  until **Scan** (off while nothing is ticked), which lists under it, on the same page, the entries in use
  (not the recycle bin or templates) alike in every ticked one; an entry without what a ticked one
  compares (no title, no URL) is like no other.
  - **URL:** the same site (#176): their URLs share a registrable domain (Public Suffix List, so
    `mail.google.com` and `accounts.google.com` are both `google.com`), or are the same address when it is
    not a site's (`androidapp://…`; a web address on an IP address goes by the address). A port given in
    the address is part of the site (#267): `nas.example.com:5001` and `nas.example.com:8443` are two. The
    further URLs (`KP2A_URL_n`) count as well as the URL: one address in common is enough, and an entry
    sharing one with each of two others joins all three; the section goes by the site most of them have.
  - **Title:** trimmed, any case.
- **User name:** it tells accounts apart (#227): entries are grouped by user name (trimmed, any case),
  and entries with different user names are never offered to merge. Entries without a user name go with
  the only user name among those for the same site or with the same title; when there are several, they
  are a section of their own. By the user name alone, an entry without one is like no other. Entries
  split into accounts are joined by site again among themselves: one that linked two sites may have
  gone to another account.
- Each section is headed with what its entries share, of what is ticked
  (`google.com · Gmail · me@example.com`; *No user name* when that is all there is).
- Each section's entries are listed most recently changed first. One is **kept** (the first, at first; any
  can be chosen), the others are **ticked** to merge into it; per section:
  - **Proceed**: the kept entry as the merge would leave it, shown as the entry view shows an entry
    (secrets masked: they do not leave the backend), with what the merge adds in another colour and
    starred (*), and a passkey not carried over named. The backend works it out by merging on a copy, so
    it is what the merge does. From there **Merge** or **Cancel** (back to the sites, the ticks as they
    were).
  - **Merge**: what the ticked ones have goes into the kept entry, as one edit (its previous version goes to its
    history), and they go to the recycle bin. An empty field of the kept entry is filled from them; a
    value that differs from its own becomes an additional field named after the entry it came from
    (`Password (Gmail)`, numbered when taken; a password or TOTP secret protected; a TOTP fills the kept
    entry's only when it works, or is an HOTP URI), but for an address:
    another URL (and the other's own further URLs) becomes one of its further URLs, `KP2A_URL_1`,
    `KP2A_URL_2`… as Keepass2Android and KeePassXC keep them, so their autofill finds it. A value
    already there (under any name) is not added again. Tags are joined; files are carried over (a name
    already taken gets a number, the same content is not added twice); the kept entry's icon is taken
    from them when it has none of its own. A passkey is its fields together, and an entry holds one: it
    comes whole to a kept entry without one; when both have one (not the same credential), the other's
    is not carried over in any part, and Proceed says so: it stays in its entry, in the recycle bin.
  - **Leave as is**: the section leaves the report until it is opened again.
- No delete here: merging is risky enough, and the merged entries go to the recycle bin anyway.
- Worked out and applied in the backend, which gets only ids from the window.

## Import from a file

- *Tools → Import from a file* (#238; on the phone a *Tools* item of its own): a file another password
  manager exported, as Windows has no system transfer between managers (`docs/cxp-research.md`). Its
  page beside the sidebar says what it takes first; then the file is picked, and the page says what came
  over and what did not, and offers to delete the file (or import another). On Windows (#354) the page
  lists the sources as rows in a card, as *Password health* lists its entries: each row a button (**CSV**,
  **JSON**, **Aegis**) with what it reads beside it, the button opening the picker with that kind's
  filter (the file is still read by what it holds), and a last row **Google Authenticator** that opens
  *Import from Google Authenticator*.
  - **CSV**, its columns found by the names in its first line (any case; the usual names, e.g. title
    `name` or `title`, URL `url`, `login_uri` or `website`, TOTP `totp` or `otpauth`): title, URL (one a
    line in the cell: more go to `KP2A_URL_n`), user name, password, notes, TOTP, folder or group (a path
    `Work/Mail` or `Work\Mail`; KeePassXC's starts with its top group, which is left out), favourite (the
    star), tags; Bitwarden's `fields` column as one field a line (unprotected: a CSV does not say which
    were hidden); what an app keeps for itself (ids, the item's type, times, Firefox's form origin and
    realm, an icon) is left out, and any other column becomes an additional field.
    So Google Password Manager, Chrome, Edge, Firefox, Bitwarden, 1Password, KeePass and KeePassXC files
    all read. A row with no title is titled after its URL's host. A file whose first line names no URL,
    user name or password column is refused.
  - **Bitwarden's JSON** (the unencrypted export; the encrypted one is refused with a word on why):
    logins with their URLs (more as `KP2A_URL_n`), TOTP, custom fields (hidden ones protected; linked
    ones left out), **passkeys** (as KeePassXC keeps them, a credential id Bitwarden made, a GUID, as its
    bytes), notes, cards and identities as additional fields, SSH keys, folders as groups, the star, and
    the times.
  - A **CXF** JSON file reads as the phone's Credential Transfer does.
  - An **Aegis** export (#282, the authenticator's vault JSON, `docs/totp-research.md`), plain or
    encrypted: an encrypted one waits, read and held in memory, while its password is asked for (a wrong
    one can be typed again; Cancel lets the file go), its key derived with scrypt and the vault opened with
    AES-256-GCM as Aegis documents it. Each token is an entry: the title from the issuer (or the name),
    the user name from the name, notes, the star, the token's groups as tags, its icon when it is one
    every client shows (PNG, JPEG, GIF or WebP, 256 KB at most); TOTP and Steam as an `otpauth://totp/` URI, HOTP as an `otpauth://hotp/` one (kept for
    other clients, no code here); mOTP and Yandex tokens are named among what did not come over. *Similar
    entries* then merges the tokens into the logins they belong to; after any import that added entries,
    the page says so. An export with no password slot (a fingerprint's only) is said so.
- The entries are added as the phone's import adds them: each a **new entry** in the top group with the
  tag *Imported from <file name> <date>* (#335; a comma or semicolon in the name gives way to a space, as
  tags cannot hold them), and the folder it was in as a tag (`Work/Mail`), nothing changed or replaced,
  saved and synced as one change, all or nothing.
  Then what came in and what did not (with the reason) is shown.
- **Tidy up imported folders** (#335; *Tools*, on the phone too, only while entries are in such a group):
  earlier versions put an import in a group *Imported from <name> <date>* at the top of the file, with the
  source's folders below it. After a confirmation that says how many entries, they move to the top group
  with the tags an import gives now (no version in history, as for any tag or move), and the emptied groups
  go to the trash (*Empty trash* removes them; with the bin turned off they stay, empty). Saved and synced
  as one change. The groups go to the trash rather than for good so that an entry another device put in one
  meanwhile ends up in the trash, not gone with the group. Other groups are never touched, as
  their Auto-Type and browser settings are what their entries inherit, and neither is a group that holds
  the templates or the recycle bin; an import group's own such settings, which only another client could
  have set, no longer apply to its entries.
- The file holds every password in clear text: its content is held in memory only and wiped once read,
  never logged. Both apps say so before the file is picked; Windows then offers to **delete the file**
  (*Delete the file* / *Keep it*, only the file just imported). The phone picks the file as it picks a key
  file (#207): with All files access on, in the phone's folders (exports listed first), and then offers to
  delete it the same way; through Android's picker, it reminds the user to delete it, as the app may not
  delete another app's file.

## Import from Google Authenticator

- *Import from Google Authenticator* (#281, `docs/totp-research.md`; on Windows the last row of *Tools →
  Import from a file*'s list, #354, which stays marked in the sidebar; on the phone a *Tools* item of
  its own): Google Authenticator's *Transfer accounts → Export accounts* shows one or more QR codes
  `otpauth-migration://offline?data=…`, each a protobuf of some of the accounts (Google publishes no schema;
  the field numbers are the community's, as GNOME Authenticator reads them).
- The page reads the codes one by one, as the editor's scan reads a TOTP code (*QR code*): on Windows the
  picture on the clipboard (a `Win+Shift+S` snip) or a picked PNG / JPEG; on the phone the camera or a
  picked screenshot. It says which of the export's codes are read and how many accounts they hold; a code
  of another export starts over with it, one read again changes nothing (on Windows a snip of a code read
  already is passed over for the picture picker), a code holding something else (one account's TOTP, a
  URL) is said so; an export said to have more than 255 codes is taken as damaged.
- **Import** adds the accounts read (*Import what is read* while codes are missing, which are then named
  among what did not come over), as *Import from a file* adds a file's entries: each a new entry with the
  tag *Imported from Google Authenticator <date>*, the title from the issuer (or the label's issuer part),
  the user name from the name, `otp` as an `otpauth://totp/` URI (SHA-1, SHA-256 or SHA-512; 6 or 8 digits;
  30 seconds, as the export has no period), HOTP accounts as `otpauth://hotp/` with their counter (no code,
  *TOTP*); MD5 accounts are named among what did not come over. Then *Find similar entries* is pointed to.
- The codes read are held in memory only, and let go of when the page is left (or the phone's sheet
  closed), the tool chosen again, the import saved or the database locked; a read that ends after that
  keeps nothing. An import whose save fails keeps them, to import again (#306).

## Export to a file

- *Tools → Export to a file* (#240; on the phone a *Tools* item too): the entries in use (not the recycle
  bin or templates) written to a file another password manager imports, the reverse of *Import from a
  file*. Its page beside the sidebar offers the formats, each with what it carries (on Windows a row in a
  card, its button with the text beside it, #353; the master password, when asked for, is typed there too;
  then the page says what was written):
  - **CSV**: `name,url,username,password,note,totp`, the columns Google Password Manager and Chrome
    write (browsers, Google Password Manager, Bitwarden and 1Password read them); logins only.
  - **CXF JSON**: the Credential Exchange file the phone's Credential Transfer hands over
    (`docs/cxp-research.md`): passwords, more URLs, TOTP, passkeys, notes, additional fields, groups as
    collections; few managers read such a file yet.
- The file holds every secret in clear, so being unlocked is not enough: the user is **checked again**
  first, with Windows Hello (the phone: the fingerprint) where it unlocks, else the master password (with
  the database's key file); that allows the export for 5 minutes, until a file is written. The file is
  then named in the save dialog (the phone: in its folders with All files access, #207, or with
  Android's save picker), `<database> export <date>.csv` / `.json` offered, and written **only as a new
  file**, never over one there. Its content is built in memory that is wiped when dropped, never logged.
- Afterwards the app says how many entries were written, what the format left out (CSV: passkeys,
  additional fields, attachments, groups, tags, icons, expiry and history; CXF: attachments, icons,
  expiry and history), and to delete the file once it is imported.

## Saving and synchronisation

The app always works on the database's own file on this PC. Without sync the app keeps that file
consistent when something else changes it (below) but cannot tell when another program delivers it to
other devices; with sync (a LAN folder, Dropbox, OneDrive or Google Drive — see *Synchronisation with a
remote store*) the app itself keeps it paired with the remote file. That is the way to share the database
with a phone. Saving, change detection and the per-change merge below apply either way.

- **Save:** write to a temporary file in the same folder, then rename it over the original atomically, so
  no reader ever picks up a half-written file. The new file is opened again with the key before it
  replaces the old one. Before each save the previous file is kept as `<name>.kdbx.bak` next to it. Saving
  an entry that did not change does not write the file.
- **Change detection:** the app remembers the file's hash when it loads or saves it. Every save, and every
  time the window is shown from the tray, checks the file on disk first. The file's folder is also watched
  (`notify`; sync clients replace a file by renaming a new one over it), so a change that arrives while the
  app is open is read at once: the list updates in place, and an entry being viewed is shown again.
- **Merge:** the app saves every change as soon as it is made, so it never holds unsaved edits beyond the
  one being saved. Instead of merging two databases, it **makes each change on the file as it is now**:
  - the file is read again if it changed (and again if it changes while saving — up to three tries);
  - the change is applied on top: other devices' changes to other entries are kept as they are;
  - the editor sends the entry as it opened it along with the edit, and only the fields the edit changed
    are applied — what another device changed in the same entry meanwhile (another field, its group, a
    renamed group) stays;
  - where both changed the same field, this change is the newer one and wins; the other version goes into
    the entry's history, so nothing is lost, and the window says which fields;
  - an entry deleted elsewhere (recycle bin or `DeletedObjects`) and edited here comes back with its id —
    the edit is newer than the deletion; deleting an entry already gone elsewhere does nothing;
  - nothing is removed from the file except by deleting for good in the trash (a removed attachment
    stays for the entry's history).
- **An older file coming back** (a sync client restores a stale copy, or a conflict copy wins): when the
  file is read again, entries changed here later than in the file (`LastModificationTime`), newer moves,
  and entries missing from it without a deletion recorded at or after this device's change are kept and
  written back — the same rule as KeePass's merge: the newer version wins, the other goes to history.
  The newer version's attached files go with it: where this device's version wins, files it has are added
  and files it does not have leave the entry (the other version, with its files, goes to history). Where the
  other version wins, its files stand (keepass-rs cannot give an older version in history its own files).
- Reading the file again (deriving the key) happens without holding the database, so the window, tray and
  hotkey stay responsive while a sync client delivers a change.
- An entry open in the editor is never replaced silently: if another device changed it, the editor says so,
  and saving keeps this version with the other one in history.
- A file that cannot be read (wrong key, corrupt, mid-sync) is never overwritten; the app shows the error
  and keeps the in-memory data; saving works again once the file can be read (the next change is read
  when the sync client finishes).
- **A wrong key to a KDBX 3 or KeePass 1 file** is told as one everywhere: at unlock, joining a service and
  syncing, and the next key known is tried. In these formats the key is checked only on the decrypted data.
  Damage to a KDBX 3 file is told as damage, unless it is in the key's values in the header or at the start of
  the data: that looks like another key. In KeePass 1 all damage does, except a file cut short (half-synced),
  told as damaged when its data is not whole 16-byte blocks. A file that looks like one on another key has its
  key asked for, and a password sealed for it counts as one that no longer opens it; in a service it gives way
  only when the person replaces it, and a copy stays here. One told as damaged is kept as any that cannot be
  read, and joining its service says that it cannot be opened. In KDBX 4 the header and the key are checked
  first, and such damage is told as damage.
- **A key derivation no KeePass app sets is refused** before the key is derived with it: nothing in the
  header is checked until then, so a replaced file (on this PC or the remote store) could otherwise make
  every unlock or sync run out of memory or never finish. A database file (opened, read again, or
  downloaded) is refused, with the reason, when it asks for Argon2 memory above 4 GiB, more than 256
  threads, more work than 100 iterations of 4 GiB, or more than 2^20 iterations times threads, or for more
  than 1,000,000,000 AES-KDF rounds (KDBX 4, KDBX 3 and KeePass 1 alike). These are this app's own
  strongest settings, with room for what KeePass, Keepass2Android and KeePassXC make (their benchmarks
  give little memory thousands of iterations). A refused remote revision is not downloaded again while
  the database stays unlocked, until it changes.
- Saving checks that the new file reads back with the same content before it replaces the old one. (Old
  versions in history are compared by what the file keeps of them: keepass-rs also remembers in memory
  which group each was made in, which the file does not store.)

### Synchronisation with a remote store

One person uses the database, from a few devices, and rarely edits on two of them at the same moment. So
the app does not keep the remote file live: the database's local file is the working copy, and at defined
moments the app **compares** it with the remote file and decides what to do. The window always shows what
the last sync did.

**Stores:** a LAN folder (`\\server\share\…`, e.g. a NAS), a WebDAV server (a NAS reached from anywhere),
Dropbox, OneDrive, Google Drive. Each person uses their own account. This section says how a database and its file
in one store are kept in step; *Syncing with every connected service* below says how a database is kept in several.

**What the app remembers** (in the state file): where the remote file is, the remote revision it last
synced with (Dropbox `rev`, OneDrive `eTag`, Google Drive `version`, a WebDAV file's `ETag`, a LAN file's
hash), and whether the
working copy has changed since that sync.

**The decision:**

| Remote file since the last sync | Working copy since the last sync | What happens |
|---|---|---|
| unchanged | unchanged | nothing |
| unchanged | changed | upload: the working copy replaces the remote file |
| changed | unchanged | download: the remote file replaces the working copy |
| changed | changed | merge the two, save the result as the working copy, upload it |

- **Merge** follows KeePass's rules: entries and groups are matched by UUID; for each, the version with the
  newer `LastModificationTime` wins and the other goes into its history (histories are joined); moves
  follow `LocationChanged`; an entry deleted on one side (`DeletedObjects`, or moved to the recycle bin)
  stays deleted unless the other side changed it later; new entries from both sides are kept, one that
  is in the trash already in the trash. A move to the
  bin is carried over also into a copy with its bin turned off: the entry goes to the bin there (created if
  missing), which stays turned off. An entry deleted on both sides keeps its place in that copy's bin
  and the group it was deleted from there, and takes the later deletion's time. An entry
  taken from the other side keeps its own times, not the merge's: a new one all of them, a newer one its
  `LastModificationTime`, a moved one its `LocationChanged` (one a later edit brings back from the recycle
  bin: that edit's time). Stamped with the merge's time, it would win over an edit made elsewhere before
  the merge, and a new entry would no longer say when it was created. The window
  lists the entries that were merged. The remote file as it was before is kept as `<name>.kdbx.<service>.remote.bak`
  beside the database's file (the clouds also keep their own version history).
- **Groups** are merged by their own times: one only this device has is added, unless it was deleted there
  after its last change here; a newer name, icon, note or other detail is taken, and so is a newer place. Two
  groups with one name in one place, made on two devices, are one group. A group moved to the bin on one
  side goes there on the other, with every entry in it, unless one was changed or moved into it there later:
  then the group stays, or comes back, with what is in it. One deleted for good goes only when every entry in
  it is deleted too: an entry the deleting device did not know of keeps the group. An entry new or moved here goes into its group under the
  name that group has there.
- **The database's settings and encryption** are merged as *Database settings* says.
- **Two equal versions:** devices can make files that hold the same data and differ in their bytes, and would
  go on replacing each other's for ever. Of two such files on the same key, the one with the smaller SHA-256
  is kept, on every device. A difference in an entry, a group, a setting, the encryption, custom data or a
  deletion is merged, not settled by the hash. Only what no time tells the newer version of is settled so, and
  only when both files changed since the last sync: an icon no entry uses, say, or two edits within the same
  second. The file that gives way is then kept: the remote one as `<name>.kdbx.<service>.remote.bak`, this device's as
  `<name>.kdbx.bak`.
- **Upload is conditional:** it succeeds only if the remote file is still at the revision the decision was
  made on (Dropbox `update` mode with `rev`, OneDrive `If-Match`; Google Drive: the revision is checked
  right before the upload; a LAN file: its hash is checked before the rename). Otherwise the sync starts
  again from the decision, so another device's upload is never overwritten.
- A remote file that cannot be read (wrong key, corrupt, half-uploaded) never replaces the working copy
  and is never overwritten; the window says so and the app keeps working on the working copy.
- Only files verified the same way as a local save are uploaded; a download is opened with the key before
  it replaces the working copy.

**When it syncs:**

| Moment | Sync |
|---|---|
| Unlock (including after start) | yes; the working copy shows at once, the list updates when the sync finishes |
| An entry is created, edited, moved or deleted | upload about 10 s after the last such change, so several edits go up as one |
| Only an entry's tags changed | waits for the next moment in this table |
| The window is hidden to the tray | yes |
| Lock (by hand, after inactivity, Windows lock) | an upload only: the key is dropped at once, so a merge waits for the next unlock |
| Quit | an upload only, waiting at most 10 s; what did not go up is synced at the next start |
| **Sync now** (a button in the window, an item in the tray menu) | yes; while the database syncs with no service the button is disabled and names *Settings → Sync* (#226) |
| While unlocked | the remote revision is checked every 5 min (1–60, or off); the file is downloaded only when it changed |

- **Offline:** everything works on the working copy; the status says changes are waiting, and the next
  sync moment sends them.
- **Status** in the window and the tray tooltip: *Syncing…*, or what the last sync did (*Status* below). A sync
  error never blocks reading or editing.

**Connecting a cloud account:**

- OAuth 2 with PKCE in the system browser and a loopback redirect (`http://localhost:53134/<store>`). The
  app has no client secret; its public app ids are in the source. Any program on the computer can connect
  there, so the app reads at most 8 KiB of a request line and gives a connection 5 seconds to send it; a
  connection past either limit is dropped and the app goes on waiting for the browser.
- The refresh token is kept in the Windows Credential Manager (protected for the Windows user), never in
  the state file or logs. **Disconnect** removes it; the database's local file stays.
- Each store gets the narrowest access that still reaches a file Keepass2Android can open: Dropbox — its
  app folder (`Apps/PswManager Sync`); Google Drive — `drive.file`, the files the app created itself, in a
  `PswManager` folder the app makes at the top of the Drive, which the user may move anywhere (e.g. into an
  `Apps` folder, like Dropbox's; so a database gets there by uploading it from the app);
  OneDrive — `Files.ReadWrite.AppFolder`, its app folder (`Apps/PswManager`, named after the app's
  registration), for personal Microsoft accounts. A file is downloaded from the short-lived address
  OneDrive gives for it, so the access token is never sent to another host; Microsoft hands out a new
  refresh token on each renewal, and the app keeps the newest, unless the account was signed out of
  or signed in to again while the renewal ran.
- The clouds' files are reached through [SyncKit](https://github.com/OlegG90/synckit)'s stores (#439):
  Dropbox, `GoogleDrive::in_folder` on the `PswManager` folder, OneDrive. A file is found by its name in
  the app's folder (a database linked before by a Drive or OneDrive id keeps its link, by its name; a
  file renamed in the cloud is then not found, and the next sync uploads the database again under the
  name it was linked by, as a new file beside it). The
  app still signs in itself, as above; SyncKit's store renews the access token with the refresh token the
  app keeps, under the same key in the Credential Manager, so nobody signs in again. Each upload is
  conditional: Dropbox writes only over the revision the last sync saw (`rev`), OneDrive with `If-Match`
  on the item's `eTag`, Google Drive after checking the file's `headRevisionId` right before the write
  (Drive has no conditional write, so another device's write in that moment is not caught; Drive keeps the
  overwritten version in the file's history). A new file is never written over one already there.
- Google Drive's OAuth client secret (not a secret for installed apps, but not kept in the source either)
  is given at build time as `PSWM_GOOGLE_CLIENT_SECRET`; a build without it offers no Google Drive. While
  the Google app is in testing, Google asks to sign in again every 7 days; the status says so and the
  changes wait meanwhile.
- One account per store: every database uses the same sign-in. A store's account is signed out when the store is
  disconnected (*Disconnect…*), or when connecting it or opening a database from it is given up on the way.
- **WebDAV**: one folder on one server for the app, like a cloud's app folder — its address
  (`https://nas.local:5006/PswManager`), a user name and a password, entered in a form instead of the
  browser. They are kept together in the Windows Credential Manager (the Android Keystore on the phone), and
  only once the server has listed the folder with them, so a wrong server or password is said at once (a
  folder that is not there yet lists as empty, and the first upload makes it).
  The folder's name may have spaces and letters beyond ASCII, typed as they are or escaped (`My Sync`,
  `My%20Sync`).
  The databases are the `.kdbx` files in that folder; **Open from WebDAV** and **Connect a service…** work as
  for a cloud. It is reached through [SyncKit](https://github.com/OlegG90/synckit)'s WebDAV store: an
  upload is a `PUT` the server refuses unless the file is still at the `ETag` the last sync saw
  (`If-None-Match: *` for a new file), and a file's strong `ETag` is read first, so an unchanged file is not
  downloaded. A login the server turns down (401) asks to connect again; one it lets read but not write
  (403, a read-only share) says to check its permissions on the server.
  `https://` is needed, except to a server on the home network or
  Tailscale (a private address, a single-label or `.local` / `.lan` name, `100.64.0.0/10`, `*.ts.net`),
  where `http://` is allowed and the form says the password then travels in the clear. A server with a
  self-signed certificate is refused (a real one: `tailscale cert`, Let's Encrypt). A password that
  changed on the server makes the sync ask to connect again: *Sign in* on the server's row in
  *Settings → Sync* on Windows, the service's sheet on the phone. The form starts from the address and user
  name kept, so another folder or login replaces them; *Disconnect…* forgets them.

**The stores and SyncKit:**

- A LAN folder needs no account; it is picked with the folder dialog. It is reached through
  [SyncKit](https://github.com/OlegG90/synckit)'s folder store, as WebDAV, the clouds and Android's documents are
  through its others. The file is replaced through a temporary file in a `.synckit-tmp-<random>` folder beside
  it, each write's own (removed again after it), and only after its content is checked to be what the last sync left there. A folder that cannot be reached (a share that is offline,
  a drive that is gone) is offline, never empty: it is not made again.
- **A LAN folder, WebDAV, the clouds and Android's documents sync through SyncKit's class A** (its spec §6.1): SyncKit makes the decision above
  from what it keeps of the last sync in `synckit.json` in the data folder (the remote file's hash and the
  working copy's), and the KeePass merge, the key handling and the `.<service>.remote.bak` stay the app's, as its hooks.
  A remote file that changed is read with the unlocked database's keys; while the database is locked it waits
  for the unlock, and is not downloaded again meanwhile. One no key here opens, or that cannot be opened, is
  refused: SyncKit keeps why, and does not download it again while the store names it by the same strong
  revision (a WebDAV `ETag`, Dropbox's `rev`, OneDrive's `eTag`, Drive's `headRevisionId`),
  until it changes, a key is given or the person asks to sync now. A download the database saves
  otherwise (on a newer key) goes up in the same sync. One engine runs per data folder, shared by the window
  and the background upload, so two syncs of one database never overlap. A database linked before this kept
  its link: the first sync through SyncKit takes the side that changed since the app's last sync, and merges
  when both did.
- Only the stores' own APIs (and the WebDAV server the user gave) are contacted.

**Compatibility gate:** a file saved by PswManager must open in KeePassXC and in Keepass2Android, and a
change made in Keepass2Android must merge back without loss — for a local file and through each supported
store. This is checked before every release.

### Syncing with every connected service

What differs on the phone is in `spec-android.md`, under the same heading.
The screens were designed in [design/sync-every-service.html](design/sync-every-service.html).

**Every database syncs with every connected service**, at the moments in *When it syncs*. A service is a
place that holds databases for the app: a cloud account, the WebDAV folder, a LAN folder (any number of
them, each a service of its own). Services belong to the app, not to one database; each has the state, the
status and the errors of its own, and one that is offline, turned off or waits for a sign-in never holds up
the others.

- **One database is one file in each service, under the same name everywhere:** its *sync name*. That is the
  local file's name when the database first syncs, or the remote file's name for one already synced or
  opened from a store. *Rename file…* does not change it, as now: other devices look for the file by that name.
- A service may hold several databases, each under a name of its own. A database syncs only with the file of
  its name; the app never touches the other files there.
- Two databases in the list cannot share a sync name (compared without regard to case). A database that would
  take a name in use does not sync, and says so, until *Rename file…* gives it another. Two that already sync
  under one name in different stores each go on with their own store, and join no other service until one is
  renamed: that one then goes up under its new name, and the file of the old name is asked about as below.
- **Sync this database** (on by default), turned off, keeps one database out of it: its files in the services stay as
  they are.
- **The folder a database's own file is in** is no service for that database, only for the others. That file is
  watched for other programs' changes also while the database syncs.
- **Opening a database from a store** (*Open from Dropbox*, *Open from a folder*) connects that store, or that folder.

**Joining a service.** The first time a database meets a service (the service was connected, or the database
added), and only while the database is unlocked, the app looks there for the file of its sync name. Until the
question a row asks is answered, nothing is written to that service; the others go on.

| What is there | What happens |
|---|---|
| no such file | the database is uploaded as a new file |
| the same database, on the same key | merged, without asking |
| a file on another key | its key is asked for once. If it is the same database, it is merged and the newer key stays (*Changing the master password or key file → With sync*); if not, the next row |
| another database | asked: **merge both**, or **replace the older one** |
| two files of that name (Google Drive allows it) | the service stops with both listed, until one is renamed or deleted there. When a second one appears after the database joined, the service stops too and names the file: nothing is taken from or written to either |

- **The same database** means the same root group UUID: renaming the file or changing its key keeps it, and two
  databases made apart differ in it even under one name. When two databases are merged, the result records the
  UUID it does not keep in its custom data, and a file with a recorded UUID counts as the same database; so
  neither the next service nor another device that still has the other one asks again. The record is an item
  `PSWM_MERGED_<uuid>` (32 lowercase hex digits; the value is `1` and means nothing) for each UUID, so that a merge
  adds up those of two copies. It has no time to go by: KDBX 4.0 keeps none. A client that drops the item
  costs one more question, never data.
- **Two databases merged** are on this device's key and encryption, and the root group UUID of the service's file
  stays. When that file was on another key, the key counts as changed at the merge, so a device that has that
  database asks for the key and takes it. The key of that file only opens it until it is written again: a file on it
  never moves this database onto it, unless the person gives the key again.
- This is checked before every download and merge, not only when joining: a file that another device replaced
  with another database is asked about here too, never taken silently. While the database is locked, the UUIDs it
  had when last unlocked (*State*) tell another database from this one on a new key.
- **An answer given late** replaces nothing: when the file in the service changed since the question was asked, it
  is asked again.
- The name is looked for exactly, then in another letter case, as some services find it.
- **The key is not known:** *Not now* leaves the service waiting, with *Enter key…* beside its status. *I don't know
  it…* says what is left: the file can still be replaced by this device's database, but not merged or taken; one
  that cannot be read never replaces the local file. The window asks by itself once per unlock for each service, not over
  the editor or the settings; after that the buttons in *Settings → Sync* ask (*Enter key…*, *Decide…*). A question waits
  only while the database is unlocked: locking forgets it, and the key given for it.
- **A key given** is tried on the file it was asked for; a service on yet another key asks for its own.
- **A file that waits for an answer** is not downloaded again while it stays as it was. *Sync now* and an unlock read it
  again.
- **Which one is older:** once both are open, by their newest change. While the other file cannot be opened, by
  its date in the service, when the service gives one (*File dated …*: it is when the file was put there, not when an
  entry was changed); with neither, the app says that it cannot tell and suggests nothing. The person always sees
  both files and can choose the other way.
- **Choose another file…** (on a service's row) joins with a file of another name: one on another key is always
  asked about (*merge both* or *replace the older one*); one on the same key goes by the table. A file that is
  another listed database's is not offered. When the service has a file of the sync name as well, that one is
  joined first, by the table. The result is written under the sync name. The app then asks whether to delete the
  file that was chosen, and leaves it unless told to: another device or app may still use it, and one that syncs
  with it would upload it again.

**Copies.**

- Before a usual merge the remote file is kept as `<name>.kdbx.<service>.remote.bak`
  (`base.kdbx.dropbox.remote.bak`; LAN folders are `folder`, `folder-2` and so on), one per service, replaced by
  that service's next merge. *Rename file…* renames these with the file.
- A file that is **replaced**, or merged with another database, is kept beside the local one as
  `<name>.replaced-<date>-<time>.kdbx` (`base.replaced-20261225-1204.kdbx`; a second one in that minute ends in
  `-2`), wherever it came from. The app never writes over such a copy and never
  removes it: a `.bak` would be gone after the next save.

**Keeping the services in step.**

- The decision table above is applied to each service on its own, with its own last revision and hash. A pass
  that changed the working copy makes the services done before it due again, in the same sync.
- **None waits for another:** the services are asked at the same time, and each gets what it lacks at once.
  One whose file changed is merged as it answers, one after another, as each merge changes the working copy.
- **Two equal versions** are settled by their hash, as for one store (above): devices that reached different
  services make them.
- **A key change** goes to every service. One out of reach keeps the file on the old key, which the old password
  still opens, until it is reached; its status says that changes wait. The key can be changed as
  long as one service synced first and the database's file in none is on a key not known here. A file the database has not
  joined, whatever its key, does not stand in the way. Unlocking a locked device with a
  key its copy does not open (*Locked meanwhile*) tries the changed file of each service, first one that has
  every change made here; only a change that no service has makes it wait for the old key.
- **A working copy taken from one service** (by such an unlock, or downloaded again because it was gone) never
  just replaces the others' files: they may hold changes that one never got, or be on a newer key than the one it
  opened with (someone who knows an old key could have put it there). The next sync reads and merges them,
  and asks once for the key of those it does not open.
- **Quit** uploads to every service at once, within the 10 s there are now; one that does not answer takes no time
  from the others.
- Traffic grows with the services: a change uploads the whole file to each.

**Status.** The line sums the services up, by the one that needs the person most; clicking it opens *Settings → Sync*.
A LAN folder is called by its name: *Folder Passwords*.

| Services | Status |
|---|---|
| all in step | *Synced 12:04*, or *Merged 3 entries from Dropbox at 12:04* |
| some out of reach | *Synced with 2 of 3 — Folder Passwords offline* |
| one needs the person | *Google Drive: sign in again*, *WebDAV: another database is there*, *Dropbox: its file has another password* |
| one failed | its name and the error |
| none reached | *Changes waiting — offline*, or *Offline* when none wait |

**Settings → Sync** has *Sync this database* for the current one, and the list of services, each with its path or address
and how the current database stands there: *Synced 12:04*, *Offline since 09:40 — changes waiting* (since this
start of the app), *Sign in again*, *Another database is there under this name*, the error. Its buttons are *Sign in*,
*Enter key…* or *Decide…* while it needs that, *Choose another file…* (unlocked) and *Disconnect…*.

- **Connect a service…** says that every database will be kept there, then picks a folder or signs in to a store. The open
  database goes there at once, the others when they are next unlocked.
- **Disconnect…** asks, and names the databases with changes the service lacks. It signs out and forgets the
  service for all databases; the files there and on this PC stay as they are.
- A service stays connected when no database uses it. One that is connected cannot be turned off in *Modules*.

**After the update** each database keeps the store it syncs with, and that store becomes a service. Before
anything goes anywhere new, the app shows at the unlock which database will go to which service: **Start**, or **Later**,
which leaves everything as it was and asks again at the next unlock. Until then *Settings → Sync* has **Start…**, and
*Connect a service…* asks the same first. When nothing would change (every database
is in the one service there is, say), nothing is asked. The state
file keeps the agreement (`everyService`); without it the services are those the databases sync with.

## Command line

```
pswm [<file.kdbx>] [--data-dir <path>]
pswm --help | --version
```

| Option | Meaning |
|---|---|
| `<file.kdbx>` | Open this database; a file not in the list is added to it (without sync) |
| `--data-dir <path>` | Use an explicit data location |
| `--help` / `--version` | Print to the console the exe was launched from |

A second launch with a file hands it to the running app, which opens it when it is locked (and not
waiting to sync changes); otherwise the window says why not. An unknown option prints the usage and exits
with code 2.

## State

- One JSON file: settings, the services (clouds, the WebDAV folder, LAN folders), the list of databases (for
  each: its file, key file, sync — its remote file and sync state in each service, its sync name and
  whether its sync is off — and its name, description and UUIDs as last unlocked, for the unlock screen and
  a locked sync, which cannot read the encrypted file), which one opens next, window geometry. **Never** the master password, a
  cloud token or any secret. Site icons are cached in `icons/` beside it.
- An older state file (one database, a working copy in `sync/`) is read as a list of one; its working
  copy stays where it is and keeps syncing. One with a single remote file per database is read as a list of
  one, its service among the services, and the remote file's name as the sync name.
- **An older version of the app** opens a newer state file: each database's first remote file is written the old
  way too, so it goes on syncing with that one, and a database whose sync is off does not sync there. The first
  time it saves, it drops what it does not know. Back in the newer version, the databases sync with the store
  the older one left them, from where it got to; other services are connected again, a sync name is the remote
  file's name again, and *Sync this database* is on.
- **Location:** `pswm.json` next to the exe if that folder is writable; otherwise
  `%APPDATA%\pswmanager\pswm.json`. An exe in the `target` of a checkout keeps it in `.dev-data` at the
  checkout's root, each build in a folder of its own (`.dev-data/release`), so that `npm run clean` leaves
  it. `--data-dir` overrides all of these.

## Technology

- **Shell:** Tauri 2 (Rust) + WebView2, tray via Tauri's `tray-icon` feature.
- **Code:** one Cargo workspace: `crates/core` holds what does not depend on the platform (the database,
  editing, merging, syncing and the stores, TOTP, the generator, password health, similar entries, site icons) and is
  shared with the Android app (see `spec-android.md`); `src-tauri` is the Windows app around it (the
  window, tray, hotkey, clipboard, file watching, the Credential Manager, which the core reaches through
  its secret-store hook).
- **Frontend:** plain TypeScript, no framework.
- **Crates:** `keepass` (`save_kdbx4`), `zeroize`, `notify`, `zxcvbn`, `totp-lite`; `ureq` (native TLS;
  on Android rustls on ring) for site icons and the cloud APIs; the Windows Credential Manager for tokens; `synckit` (by its tag) for
  the LAN folder and WebDAV; WebDAV brings rustls on ring, so an ARM64 build needs LLVM's clang
  (`.cargo/config.toml`).
- **Plugins:** single-instance, global-shortcut, autostart, opener, dialog. Clipboard handling is done in
  Rust, so it can set the history-exclusion formats and clear only its own value.
- **Build:** Tauri bundling (MSI/NSIS) disabled; only `pswm.exe` is produced. `npm run build` builds it for
  the local architecture; `npm run build:x64` / `build:arm64` for a given one. `npm run build:fast`
  (the Cargo profile `fast`: no LTO, incremental) is for trying a change on the PC and is never released.
- **CI:** GitHub Actions builds `pswm.exe` for **ARM64 and x64** on `v*` tags (the tag must match the
  version in the root `Cargo.toml`) and attaches both, as `pswm-x64.exe` and `pswm-arm64.exe`, to the
  GitHub Release, together with the Android APK and only once the tests and every build passed. A manual run
  builds them as artifacts without publishing.
- The exe is unsigned, so SmartScreen asks for confirmation on first run.

## Modules

PswManager's feature groups that can each be present or not — import and export formats, cloud stores,
icon packs, autofill categories — follow one pattern: **in-tree optional modules** behind registries,
compiled in, toggled in settings where it makes sense (#412). Nothing is loaded at runtime: no DLLs, no
`.so`, no dex, no JS `eval`; the single portable `pswm.exe` and the single APK/AAB stay so.

Three levels:

- **L0 core (never modular):** the KDBX read/write, merge and the sync decision, crypto and key, TOTP,
  passkeys/WebAuthn, the autofill router's policy (who asks, the privileged-browser allowlist, locked
  behaviour, limits, "Trust this app?", linking), the site-icon fetching policy, lock/clipboard/screenshots.
- **L1 built-in modules:** `Importer` (CSV, Bitwarden, CXF, Aegis), `Exporter` (CSV, CXF), `StorePlugin`
  (a folder, Dropbox, Google Drive, OneDrive, a platform document) and `CategoryFiller` (logins now, cards
  as the pilot). Each is listed through a registry as a `Module` carrying its label and hint — the single
  source the tools and *Settings → Modules* render from, with no copy in the frontend (Android's first
  run and Sync tab keep their longer texts for a store, naming the app's folder there). A missing or disabled module's UI
  entries disappear, never a broken action.
- **L2 data packs:** icon sets and template/field vocabularies, validated data only.

The boundary is: the core owns the routing and the policy around a module; the module owns its own
detection / format / stores / fields. Passkeys and TOTP are never modules (they are identity primitives
with no off switch), site-icon fetching stays in the core (only static icon packs may be modular), and
list sorting stays the closed built-in list.

The traits live in `crates/core/src/modules.rs`; the handlers and their registries live in
`file_import.rs`, `file_export.rs`, `remote.rs`, `autofill.rs` and `card.rs`. A `CategoryFiller` is only
the category's id, label and hint: the behaviour lives beside it (the login decisions on `LoginFiller`,
the card ones in `card.rs`), and the autofill router reads which fillers are turned off.

- **Phase 0** introduced the registries and routed the existing code through them with no change in
  behaviour.
- **Phase 1** put the import and export tools behind the registry: the Windows tools and sheets render
  their sources and formats from it, the import picker filters from each importer's extensions, a module
  turned off in Settings is not offered, and a file whose importer is off is refused with that said.
  The per-device `disabledModules` setting (a list of `kind:id` keys) turns a module off. The
  Settings screen's *Modules* section behaves the same on both apps (`src/modules-settings.ts`: the
  groups, the rows' text, when a switch cannot be used, the setting it saves); Windows offers the cloud
  stores only — where off has a point; the import
  and export formats stay on, as hiding one only loses a feature. A folder (and Android's platform
  document) cannot be turned off: it is how the app reaches a file at all, with no connection of its own
  (`StorePlugin::optional`), and a setting that says otherwise is ignored. A connected store, or one a
  database in the list syncs with, cannot be turned off either: its switch is disabled, saying why, and the core refuses
  the setting until it is disconnected. The autofill categories are not offered on Windows: the autofill router runs on Android only,
  so a switch here would change nothing while Auto-Type and the browser extension go on filling.
  Disabled means absent, the same on both apps: a hidden tool is not offered; a file whose importer or
  exporter is off is refused with that said; nothing new links to a store that is off, and a database
  synced there (only with a setting kept from before a store in use could not be turned off) pauses
  until the store is turned back on or disconnected — its status line says the store is turned off and
  that changes wait here, never "Synced"; a filler that is off offers nothing
  and refuses, read again at each unlock on the device that autofills.
- **Phase 2** put the list of stores behind the registry too, and `docs/adding-a-store.md`
  describes how a new store is added (a `StorePlugin` plus its `Location` variant, UI labels and specs).
  Windows' choose screen leaves out a store that is off, too. Both apps refuse a module that is off
  through the same core checks (`modules::check_importer`, `check_exporter`, `check_cloud`).
- **Phase 3** is the `CardFiller` pilot on Android's autofill (`spec-android.md` *Autofill → Cards* and
  *Saving a card*): the core offers the cards redacted (brand and last four), gives one card's fields only
  after the phone verified the user, and keeps a card typed into a form as a new card or into one in use. Windows has no card filling: the KeePassXC-Browser protocol has none, and
  Auto-Type has no card semantics.

## SafeInCloud migration

`sic2kdbx.py` stays a separate, one-off Python tool, in `tools/sic2kdbx` (see its README). It is not part of the app and not part of
the release.

## Testing

- Automated (Rust): KDBX round trip preserves everything listed under *Database*; merge cases (edit / edit,
  edit / delete, move, new on both sides, history union); atomic save and `.bak`; change detection;
  the sync decision, conditional upload and retry against a fake store; merging two databases;
  database settings (merge by their times, history trimmed by count and size, a key change synced with a
  remote file still on the old key, a key changed on another device taken over by the newer
  `MasterKeyChanged`);
  generator character sets; TOTP against RFC 6238 vectors; icon choice order and `<link rel="icon">`
  parsing; data-location selection; CLI parsing.
- Automated (TypeScript): search / filter, keyboard handling.
- Test databases are generated by the tests or kept in `tests/`; real exports and databases never go to git.
- By hand, before a release: the compatibility gate above, tray / hotkey / auto-lock / clipboard behaviour.

## Milestones

1. Scaffold, unlock a KDBX file, list / search / view entries, copy with clipboard clearing, entry icons
2. Tray, global hotkey, single instance, auto-lock, start with Windows
3. Editing, generator, strength indicator, TOTP; atomic save with `.bak`
4. Change detection, file watching, merge; compatibility gate with KeePassXC and Keepass2Android
5. Settings panel, CLI flags, portable exe build and release CI
6. Synchronisation with a remote store: the sync mechanism with a LAN folder and Dropbox, then OneDrive,
   then Google Drive (one PR each); can land before 5
7. Databases and sync apart: a list of databases (one open), create a new database, open a local file,
   open from a store into a visible local file; sync set up per database (upload, link with an explicit
   merge / use remote / keep local choice, stop); state migration
8. Groups and tags: the three-column window with fixed groups (All, Favorites, Expired, 2FA, Passkey,
   Templates, Trash) and tags in the sidebar; the favorite star and expiry date; tags on several entries
   at once, renaming and removing a tag; restore, delete permanently and empty in the trash; new entries
   from templates; no group field
9. Entry history: when an entry was last changed in the entry view; its older versions listed with what
   changed; a version shown read only, with its files; restoring a version
10. Database settings: name, description and default user name kept in the file and merged by their
    times; renaming the local file; history limits by count and size; changing the master password / key
    file and the encryption, also with sync (the old key kept for the remote file, asked for after a lock)
