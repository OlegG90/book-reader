# Book Reader — Specification

A personal, compact e-book reader for Windows and Android, with a local library and access to a Calibre-Web-Automated (CWA) / Calibre library. It is a fork of [Simple Reader](https://github.com/OlegG90/simple-reader): reading stays the core, and the library and the servers are built around it.

Guiding principles: **no installation step on the desktop, small size, fast start, a limited feature set, offline-first.** The server is optional; reading never needs the network.

## Product

| | |
|---|---|
| Display name | Book Reader |
| Executable | `breader.exe` |
| Android package | `com.olegg90.bookreader` |
| Data folder | `book-reader` |
| Platforms | Windows 11 (WebView2 is part of the OS), Android (system WebView) |
| UI language | English only |
| Distribution | Windows: a single portable `breader.exe`, no installer, not code-signed, no auto-update. Android: an APK installed by hand (sideload), signed with a stable personal key so updates install over the previous version; no Google Play |
| Audience | Personal tool |
| License | MIT |

### Supported formats

- `.fb2`, `.fb2.zip` and `.fbz` — encoding taken from the XML declaration (UTF-8, windows-1251 and others). A chapter longer than about 80k characters is laid out in parts (reader-core 0.4), so a book that is one long chapter opens as fast as any other; each part starts on a new page, and the page within the chapter counts within the part.
- `.epub` — EPUB 2 and EPUB 3, reflowable

Both are layer-1 modules (`format:epub`, `format:fb2`) and can be turned off in Settings › Modules. A disabled format is refused by picking, opening, catalog and cloud downloads with a sentence, and left out of the file dialog; books in the library stay visible (dimmed, `turned off` in place of their progress, keeping their added date) but refuse to open.

### Out of scope

Markdown, fixed-layout EPUB, DRM-protected books, PDF, MOBI/AZW3, TXT, highlights and notes, dictionary / translation, text-to-speech, format conversion, syncing bookmarks or appearance settings, more than one library folder. Full-text search comes later (second priority).

### Optional modules

Layer 0 (the core) is never modular: book identity and fingerprints, positions and bookmarks, the library scan and cache, the naming template, the network policy, the settings merge across windows. Layer 1 can be turned off in Settings › Modules. The section lists every module with its switch, grouped into formats and capabilities, and says when one is built in. The settings keep `disabledModules`: a list of module ids (missing or corrupt entries are tolerated on load, like every other setting; writes refuse unknown and mandatory modules with a sentence).

A disabled module removes its interface entries and refuses its actions with a sentence (never a broken button):

- `"<Label> is turned off in Settings > Modules"` — every refused action, e.g. `FB2 is turned off in Settings > Modules` when opening, picking, adding or downloading an FB2 book with the format off; `Catalogs is turned off in Settings > Modules` for every `catalog_*` action.

Off behavior per module:

- `format:epub`, `format:fb2` (covers `.fb2/.fb2.zip/.fbz`) — reading formats (see [Supported formats](#supported-formats)).
- `capability:catalogs` — OPDS browsing and downloads. Turned off, the Catalogs page, its navigation items and the settings tab are gone, and KOSync through a catalog stops; clouds keep working. The list of catalogs and their passwords stay on the device, out of [Catalog sync](#catalog-sync), so one device can do without catalogs while the others keep theirs. Turned on again, the list is back and catches up with the other devices.
- `capability:progress-sync` — the user's intent ("sync my positions"); KOSync syncs through the catalog server and needs catalogs on plus a sync-marked source, while cloud transports need only their own module. Turning it off stops push/pull and hides the sync badge and the jump offer; books still open, positions still save locally. A source marked for sync reports `Progress sync is turned off` instead of failing.
- `capability:organize` — the Organize button leaves Settings › System; preview and apply refuse.
- `capability:file-types` — the File types row leaves Settings › System (on a phone it is never offered); registering and unregistering refuse.
- `capability:update-check` — the Updates row leaves Settings › About; the check and the release page refuse.
- `capability:dropbox`, `capability:onedrive`, `capability:googledrive` — the cloud transports (see [Progress sync](#progress-sync)). Turned off, connecting, pushing and pulling through that cloud refuse with a sentence; disconnecting still works.

No `reader-core` changes: the modules only switch the app's own areas on and off.

## Reading

Inherited from Simple Reader unless noted:

- **Modes:** paginated (default) and scrolled.
- **Appearance:** theme (light / dark / sepia, follows the system by default; chosen with page swatches), font, font size, line spacing, line length. In a book they are in the **Aa** pop-up (`S` / `Ctrl+,`, or the Aa button; a sheet from the bottom on the phone), with Paginated / Scrolled and **All settings…**; in the library, under Settings › Reading. Settings are per device and not synced.
- **Reading chrome:** a slim top bar (← Library, Contents · the book's title and author · Bookmark, Aa, the mode, ⋯ with Shortcuts, About, Full screen) and a bottom bar: the chapter · a track with a tick at each chapter and a knob (click or drag to go there) · `p. 14 of 30 · 12%` (pages count within the chapter; the book-wide position is the percentage). Both come and go together: the mouse near the top or bottom edge, or a tap in the page's middle; while hidden, a hairline shows the progress. On the phone the top bar keeps ←, the title and the bookmark, and the bottom bar adds Contents / Appearance / Mode / More under the slider.
- **Navigation:** a drawer with **Contents | Bookmarks (n)** (`T`; the current chapter in the accent; the last tab stays for the session), the reading chrome's progress row, footnotes in a pop-up, images.
- **Bookmarks:** new. Local to each device. `B` (or the top bar's bookmark, filled when the page has one) bookmarks the page or removes the bookmark on it; the list is the drawer's Bookmarks tab. A bookmark is a point in the text, so it stays found when the font or window size changes the pages. Bookmarks, positions and synced positions saved before an FB2 book's long chapters were cut into parts still lead to the same place (or, when it can't be found, the start of its chapter); a window that saves rewrites the book's bookmarks for the parts when it opens the book, and the position is saved in the new form at the next page turn. `--no-save` windows keep none.
- **Reading position:** saved automatically, synced between devices through the server or a cloud (see [Progress sync](#progress-sync)).

### Android interaction

- Tap zones: left third — previous page, right third — next page, centre — shows or hides the top and bottom bars.
- Swipe to turn pages (a setting, on by default: **Swipe turns pages** in Settings › Reading; taps turn them either way).
- **Swipe opens the navigation** (a setting, on by default, in Settings › Reading): on the library screen a swipe to the right opens the navigation drawer and a swipe to the left closes it. It takes a clear sideways move (half again as far as up or down, and quick); a swipe that starts on a field, a slider or anything that scrolls sideways is theirs, and the screen's edges belong to the system's back gesture.
- Volume keys turn pages while a book is open (a setting, off by default).
- Full screen while reading: the status bar and the navigation bar are hidden (a swipe from the edge shows them for a moment). The navigation bar comes back with the reading chrome (a tap in the page's middle) and goes with it; the status bar stays hidden. The bars come and go over the page, so it never reflows.
- The screen stays on while a book is open.
- Orientation follows the system; no orientation lock in the first version.
- One window: a book opens in place of the library, and the library comes back in its place (the desktop keeps a window per book).
- Back, one step at a time: closes a footnote or a panel (contents, Aa, the ⋯ menu, settings, Organize), then returns from the book to the library (also while the book is still opening: a large one takes a few seconds, and it doesn't show up over the library afterwards); in the library it goes up a catalog folder, then from the catalogs or the settings to the books; at the books it sends the app to the background, as Android apps do.

## Library

### Library folder

- **One** library folder, stored in the config.
- **First run** asks which folder to use as the library:
  - Desktop: default is `lib` next to the exe. If the exe's folder is not writable, the default becomes `%USERPROFILE%\Documents\Book Reader`.
  - Android: `Documents/Books` in shared storage, through the **All files access** permission (`MANAGE_EXTERNAL_STORAGE`; fine for a sideloaded app, not allowed on Google Play). Android 11 (API 30) is the minimum: All files access starts there. The first-run button opens Android's setting for it; after turning it on the reader comes back and taps the button again. With it on, the library is a plain folder that the same Rust code scans and organizes as on Windows; if the access is later turned off, the library screen says how to turn it back on. **Change…** (in the settings, and on the first-run screen) opens Android's folder picker; the folder must be on the phone's own storage (not a memory card) and is then used as a plain path. The Storage Access Framework was not chosen as the library's backend: every file operation would have to go through `content://` URIs in Kotlin, a second library backend.
- The folder is scanned recursively for supported formats; metadata (title, author, series, cover) is cached.
- **Watching the folder:** books put into the folder (or a subfolder) by hand show up by themselves. Windows watches the folder: once a copy has settled for a second (at most ten), every library window rescans; a folder deleted and made again is watched again. Android can't watch shared storage reliably, so the phone rescans whenever the app comes to the front, and every 30 seconds while the library shows. Such a 30-second look that finds the same books redraws nothing and asks the clouds nothing.

### Library screen

- **Continue reading** and **Books** are separate pages. Continue reading shows the last books read (1–5, a setting; 3 by default; the app remembers the last 10) as cover cards; the library opens on it when there is a history, else on the books. A book there opens at its saved place, without a question.
- Library: a grid of books with covers and how far each is read as a line under the cover (`New`, `NN%`, `Finished`); a book in a series shows the series and its number in it, and a long series name is cut short so the number always shows; search (title, author, series). Beside the search (under it on the phone), three compact buttons that keep to one line:
  - the reading status, showing the chosen one with its count; its menu lists all, not started, reading and finished (98% or more, since books often end in notes), each with how many of the books matching the search it holds;
  - the sort (an icon and its name), whose menu offers author (series in reading order), title or recently added;
  - **covers / list**: the books show as cover cards or as a compact list, one line a book (title; author and series; format, cloud mark and progress at the end).
  The status, the sort and the layout are remembered as settings.
- **Covers or a list, page by page:** Books, Continue reading and Series each remember their own choice. Books has the switch in its bar; Continue reading and Series have it at the end of their heading line (Series: one choice for both the list of series and a series' books). As a list, Continue reading shows a line a book (title; author; progress at the end) and Series a line a series (its name; its authors; how many books and how many read, at the end). A series card names its authors under its name in either layout. Removed is always a list.
- Opening a book from Library: a book already started asks first — **Continue · NN%** or **Start from the beginning** (the saved position stays until reading on saves a new one; a window already showing the book reads it again from the start). A new book just opens.
- A book's menu (right click on Windows; on the phone, see choosing books below) has the same choices plus **Mark as finished** (unless it is) and **Delete from library…**, which asks first: on Windows the file goes to the Recycle Bin, on the phone it is deleted. The reading position and bookmarks stay (they belong to the book's content), so the book picks up where it was if it comes back; Continue reading forgets it. The clouds keep the book until it is removed from them as well (see [Library sync](#library-sync)).
- **Choosing many books** on Books and on Continue reading: a **Select** switch beside each page's covers / list switch starts it, and so do a long press on a book on the phone, Ctrl+click or Shift+click on Windows (Shift takes in every book between the last one chosen and this one, as the page shows them), and the menu's **Select**. While it lasts, a click chooses or unchooses a book instead of opening it, each card shows a check, and a bar at the bottom says how many are chosen and offers **Mark as finished**, **Delete…**, **Select all** and **Cancel**; with one book chosen, **⋯** opens that book's own menu (the phone's way to it). Unchoosing the last book, Cancel, Esc / Back or another page ends it.
  - **Delete…** is Delete from library for each chosen book, after one question; on Continue reading, a book from outside the library only leaves the list (its file stays). A file that can't be deleted is named, and the rest are deleted all the same.
  - **Mark as finished** sets each book's position to 100% (it counts as finished; its place in the text, if it had one, is kept, so opening it goes there) and takes it off Continue reading. The new position syncs like a page turned in the book: to the clouds, and to KOSync for a book whose file is at hand (KOSync knows books by their file). A Continue reading card has a menu too (right click): **Select**, **Continue** (or **Remove from the list** for a missing file), **Mark as finished** and **Delete from library…**, each for that book; the Books menu starts with **Select** as well. Two copies of one book in the library are two cards, chosen and deleted apart.
- A book's menu also has **Book details…**, which opens without opening the book: title and author, series with its number, the language the file states, the file (library path, size, format, fingerprint) and its blurb — taken from the file, or from the catalog's summary when the file carries none. It names the catalog the book came from, when that was recorded at download, and tells for each connected cloud whether it holds the book (recorded, missing, or unknown while offline). The dialog closes with its button, Esc, or a click outside it. The reading window's ⋯ (more) menu has the same item for the open book.
- **Series**: a page listing the library's series as cover cards (the first book's cover, how many books, how many of them finished, with a line for that); a series opens to its books in reading order, with a breadcrumb back to the list. Books without a series aren't there.
- "Recently added" is when the book came into the library (remembered by the scan cache), not the file date, which a copy keeps.
- Navigation, desktop: the library window has a navigation pane (WinUI style) — **Library** folding out to Continue reading, Books, Series and Removed (Removed only while a cloud is connected, see [Library sync](#library-sync)); Catalogs (see [Servers](#servers)); and **Settings** folding out to Reading, Catalogs, Modules, System, Shortcuts and About. The content beside it shows the one chosen. A group opens by itself when one of its pages shows, and its heading folds it by hand; nothing about the folds is kept between runs. The pane's edge drags to resize it (the width is kept in this PC's WebView storage, not the config; a double click resets it). Esc closes a book's menu, goes up a catalog folder or from a series to the list of them, then back to the books; `S` / `Ctrl+,` open the settings and go back to the page they left.
- **Settings → About:** the version; **Open on GitHub** opens the repository in the browser; **Check for updates** asks GitHub's API for the latest release, only when pressed (GitHub sees the device's address and the app's name and version, `BookReader/X.Y.Z`, nothing else), and says whether this copy is the latest; for a newer one, **Open the release** opens its page, with the exe and APK files. The app itself downloads and installs nothing.
- Navigation, phone: the same pane as a drawer from the left (no Shortcuts), opened by ☰ beside the page's name at the top, or by a swipe to the right (see above). The button and the name stay at the top as the page scrolls. Choosing a page closes the drawer, as do a swipe to the left (even with the setting off), a tap beside it and Back; with it closed, Back steps back the way Esc does.
- Settings › System groups its rows: **Library** (the library folder with **Change…** and **Organize…**, the offer for books from elsewhere, and on Windows closing the library to the tray), **History** (how many books Continue reading shows, clearing the history), **Sync** (one row per cloud with its own Connect / Disconnect and state, and on the phone `Sync books only on Wi-Fi` — the desktop counts every network as unmetered, so it has no such row; with [Library sync](#library-sync), also each cloud's space); file types and the interface font (Classical — Lora with Cormorant Garamond headings — or System, or Georgia, Cambria, Segoe UI, Calibri on Windows) stand on their own.
- Desktop: each book opens in its own window (as in Simple Reader); the settings there are a page over the window (from Aa's **All settings…**).
- **Close the library to the tray** (a setting, off by default, in Settings › System, Windows only): closing the library window hides it behind an icon in the notification area, and the app keeps running and syncing even with no window on screen. Book windows close as usual. A click on the icon (or its **Show library**), opening the library from a book window, or launching the exe again without a book brings the window back and takes the icon away; the icon's **Quit** closes every window, each saving as it goes.

### File naming

Every file the app puts into the library follows one template:

```
{Last First}/{Series} {NN} - {Title}.{ext}     # book in a series
{Last First}/{Title}.{ext}                     # no series
Unknown Author/{original file name}            # no metadata
```

- First author only, name as `Last First`.
- Cyrillic and other Unicode characters are kept as is (no transliteration).
- A subtitle colon (`: `) becomes ` - `; other characters not allowed in file names (`\/:*?"<>|`) are replaced with `_`; names are truncated to 120 characters, trailing dots and spaces dropped, and Windows device names (`CON`, `COM1`…) prefixed with `_`.
- **Collision:** if a file with the same name but different content exists, ` (2)`, ` (3)`… is appended. If the library already holds the same book (same fingerprint, under any name), nothing is copied or moved and the window switches to the library copy. A file is never overwritten; a move that can't remove the original undoes its copy.
- **Existing files** in the chosen folder are never renamed automatically. A manual "Organize library" command shows a preview of all renames and applies them only after confirmation.

### Files outside the library

Opening a file that is not inside the library folder shows an unobtrusive bar: **Move to library** and **Copy to library**, **Not now**, and **⋯**, which shows **Never for this file**.

- The last choice between copy and move comes first, outlined in the accent; both are always shown.
- A setting (Settings › System) turns the offer off.
- After a move the window keeps showing the book from its new path.
- The reading position survives copying and moving: book identity is a content fingerprint, not a path (as in Simple Reader).
- If no library folder has been chosen yet (the app was first started on a book), the bar offers **Choose library folder** instead, which opens the library's first-run choice.
- **Android:** books come from **Open with** / **Share** (EPUB and FB2; FB2 has no settled MIME type, so `application/octet-stream` is accepted too) or are copied into `Documents/Books` by hand (see Watching the folder in [Library folder](#library-folder); there is no Add book button). Android hands over a `content://` document, not a path, so the book is copied into the app's own storage (the 20 newest copies are kept, so **Not now** and the recent books keep working) and opened from there, with the same bar. Copy and Move both put the copy into the library; Move then also deletes the original where Android allows it, and says so when it can't (a document from another app's storage may stay, and after a restart the original is no longer known). When the library already holds the book, nothing is deleted.

## Servers

### Sources

- A list of OPDS sources, kept in **Settings → Catalogs**: name, server address, user name, password. Each catalog is a row like the other settings: its name, format version and address, then **Edit** and **Remove**. The list is the same on every device with a connected cloud (see [Catalog sync](#catalog-sync)); a catalog with a user name but no password on this device is marked `Password needed`, and **Edit** takes it (when such a catalog doesn't open, its page says so). Expected: CWA as the main library, the Calibre Content Server as a secondary one.
- The reader types the **server's address** (`http://host:8083`); saving finds the OPDS catalog behind it and keeps that address. It looks at the address itself, at `/opds` under it (unless it ends so already) and at the server's root (where CWA, Calibre-Web and the Calibre Content Server keep it), at `v2` and `v1.2` under those, and where a catalog found links to its other version. A site that redirects to its `www.` name (or from it), or from http to https, is followed there; any other redirect off the server (to another site or port) is not. A refused login, or an address with no catalog, is reported in the form, and nothing is saved.
- **A server that is out of reach** (no answer within 10 seconds, or only errors of its own, 5xx) is reported too, in plain words (it doesn't answer, wasn't found, the secure connection failed…), with **Save anyway**: the catalog is kept as typed, with its password, and marked `Not checked yet` in place of its format version. Opening it on the Catalogs page looks for the catalog then, with the same question when the server has both versions, and keeps what is found, for the other devices too. A catalog already found that only gets another name, user or password is not looked for again.
- **Format version:** OPDS 1.x (Atom) and OPDS 2.0 (JSON) are both read. A catalog keeps the version it was added in and is always asked for and read in that one; a catalog saved before 2.0 was supported is 1.x. A server with one version is added without questions. For a server with both, the reader chooses 2.0 (offered first), 1.x or both, and nothing is saved before that, the password included. Both are two catalogs in the list, edited and removed on their own, and only the first of them can sync progress; the second version can also be added later as a new catalog. **Edit** switches a catalog's version; a new address is looked at again.
- One source is marked as the **progress-sync source** (KOSync; in practice CWA).
- Authentication: HTTP Basic sent with the first request (what CWA expects), Digest when the server answers with a Digest challenge (the Calibre Content Server).
- Passwords are stored in the OS credential store: the Windows Credential Manager, and on Android a key in the Android Keystore that encrypts them in the app's private storage. The config file stays portable and holds no secrets.
- Plain `http://` is allowed. Saving a source whose host is outside private ranges, single-label home-network names, `.local` / `.lan` and Tailscale (`100.64.0.0/10`, `*.ts.net`) shows a warning.
- The app only ever requests addresses on a source's own server (scheme, host and port), so a feed or a book can't make it fetch anything else.

### Catalog browsing

- **Catalogs** is a page of the library (the pane's item, the drawer's on the phone). With several sources, a list at the top picks one. The format version is shown there and beside the breadcrumbs, so two versions of one catalog can be told apart. Choosing a catalog clears the one before it at once; when the new one doesn't open, the page stays empty but for its name, that it isn't available and why, with **Try again** and **Catalog settings**. A folder or a search that fails says so above the page it was opened from.
- Navigation follows the server's OPDS feeds (new, authors, series, categories…), with breadcrumbs of the way (the catalog's name, then each folder as it was named; each a step back; Esc and Android's Back go up one), **More** for the next page of a long list, and OPDS search (the server's OpenSearch template; in OPDS 2.0 the template in the catalog's start page).
- OPDS 2.0 groups: a group's folders are listed on the page, and its books are behind one folder that opens all of them; a group without a page of its own lists its books directly. Facets (filters, sorting) are not shown. Samples, and books to buy or borrow, are left out, like books with no EPUB or FB2 file.
- Covers in the lists, fetched through the app with the source's login.
- An **In library** tag on books the library seems to hold (same title and first author's surname: a hint; downloading checks the content); outlined download buttons.
- Download format: EPUB if available, otherwise FB2. CWA serves FB2 as `text/xml`, so the download link tells the format. (Choosing another format by hand: later.)
- Downloaded books go into the library folder under the [naming template](#file-naming), the same way as Copy / Move: a book the library already holds isn't added twice.

### Progress sync

- Only between the user's own devices (Windows ↔ Android); compatibility with KOReader or Kobo is not a goal.
- **Intent vs transports:** `capability:progress-sync` is the user's intent ("sync my positions"); KOSync, Dropbox and later clouds are transports behind it. Each transport brings its own needs (KOSync needs catalogs, Dropbox needs nothing). Turning the intent off stops every push and pull; a transport alone never syncs positions or books. The list of catalogs isn't progress: it syncs with the intent off too (see [Catalog sync](#catalog-sync)).
- **Transport:** the KOSync protocol built into CWA, at `/kosync` on the sync source's server, with the CWA login over HTTP Basic (CWA doesn't accept KOReader's md5 key). It must be turned on in CWA's settings; when it's off, pushes and pulls fail quietly.
- **Transports:** sync fans out to every enabled transport (KOSync, Dropbox, …); a cloud without a login is skipped, never counted as failed. A dead transport reports nothing instead of failing the pull, and a failed push is retried for that transport alone — one down never blocks the others, and a new position still goes to every transport. Book files follow the same rule: an upload or download that fails on one cloud (or a copy that fails its hash) goes on with the next. When several transports answer, the newest position wins (ties keep the first); the device and newness rules below apply to the winner. Local saving never waits for any transport. A cloud login's browser tab says to go back to the app, where its code is traded for tokens. A phone blocks the app's network while the browser is in front, so there the trade keeps trying for up to five minutes until the reader is back in the app; a desktop fails at once when the network is out of reach.
- **Where sync shows:** every transport has a switch in Settings › Modules. The `sync` badge on a catalog source means KOSync syncs through it; clouds need no per-source badge (a cloud syncs every local book, its state lives in the System rows). The Catalogs status line names the blocker when the intent is off (`Progress sync is turned off`) or when nothing can sync (no sync-marked source and no connected cloud).
- **Dropbox:** the first cloud transport (`capability:dropbox`), independent of catalogs. Settings › System has one row per cloud (Dropbox, OneDrive, Google Drive), each with its state — not connected, syncing, or its last failure — and its own Connect or Disconnect. Every connected cloud is used at once: positions and book files go to each of them, and pulls merge them newest-wins. A cloud whose module is off cannot connect, but can still disconnect. Login once through Dropbox in the browser (OAuth PKCE over a loopback address (listening on `::1` and `127.0.0.1` only, never the network; requests without this login's `state`, such as a favicon, are turned away and the wait goes on), always `http://localhost:51943/dropbox` — register exactly this URI in the App Console with "Allow public clients" on, as the app has no secret). The refresh token is kept like a catalog password, never in the config (the app key lives in `dropbox::APP_KEY` — a public client identifier, not a secret; with the OneDrive client ID, the only checked-in values the never-commit-secrets rule allows). Positions live in the app's own Dropbox folder, keyed by fingerprint exactly like local ones (see *Cloud files* below); airplane-mode edits converge on the next push. Works with catalogs turned off.
- **Google Drive:** the second cloud transport (`capability:googledrive`), independent of catalogs. The same shape as Dropbox: OAuth 2.0 for Desktop apps (external browser, loopback `http://localhost:51944/googledrive` — Desktop-type clients accept any loopback port, so it needs no registration; PKCE S256, offline access with consent), the refresh token kept like a catalog password, the same files in the hidden per-app folder (`appDataFolder`, the narrow `drive.appdata` scope), newest-wins merge, offline edits converge on the next push. Client IDs bake in at build time from the environment, never committed; so does the Desktop client's secret, which Google requires on the token call even with PKCE and documents as not confidential for installed apps. The phone uses its own Android OAuth client (package plus release-key SHA-1 in the console): the sign-in answer comes back on the app's scheme (`com.olegg90.bookreader:/oauth2redirect`, an intent filter) instead of loopback, and that client has no secret. Works with catalogs turned off.
- **OneDrive:** the third cloud transport (`capability:onedrive`), independent of catalogs. The same shape as Dropbox: OAuth 2.0 through the Microsoft identity platform for personal Microsoft accounts (`consumers`), PKCE S256 over loopback (`http://localhost:51945/onedrive`, registered under *Mobile and desktop applications*; the phone uses the same address), a public client with no secret (the application ID lives in `onedrive::CLIENT_ID`, a public identifier like the Dropbox app key). The narrow `Files.ReadWrite.AppFolder` scope (plus `offline_access`) keeps it to the app's own folder (`Apps/Book Reader`), which holds the same files as the other clouds. Microsoft issues a new refresh token with every refresh; the newest is kept like a catalog password, so the login does not run out while the app is used. File names OneDrive refuses keep their place with `_` for `"*:<>?|`. Files are uploaded in one request. Works with catalogs turned off.
- **Cloud files:** each device writes only its own files in a cloud's app folder — `positions-<device id>.json` (every position it holds, each under the device that saved it — a place taken from another device keeps that device's name), `books-<device id>.json` (the book files it uploaded) and `catalogs-<device id>.json` (its list of catalogs, see [Catalog sync](#catalog-sync)) — so two devices never overwrite each other. Readers merge every device's file: the newest position per book wins, the books are the union, and of each catalog the latest change or removal counts. Another device's broken file is passed over. The shared `sync-state.json` and `sync-books.json` of earlier versions are still read, never written; a device still on such a version doesn't see the others' new files, so every device should be updated.
- **Document id:** KOReader's partial MD5 of the file (1 KiB samples at 0, 1K, 4K, 16K … 1G). Sync is therefore guaranteed only when both devices hold byte-identical files — in practice books downloaded from the same server; CWA computes the same hash for its library's files and matches them. A book without a match on the server simply does not sync; this is not an error.
- **Time source:** KOSync positions carry the CWA server's timestamp, so both devices agree on what is newer. Cloud records carry the client's own wall clock, so a skewed clock can misorder them; timestamp ties keep the first transport's answer. Conflicts resolve newest-wins, silently — the only prompt in sync is the jump offer on pull, never a conflict dialog.
- **Newer / another device:** each install has a device id; positions keep the time they were saved. A server position counts only if it comes from another device, differs from the local one and is newer.
- **Payload:** `progress` holds the foliate-js position (EPUB CFI); `percentage` is filled in truthfully, so other clients could at least jump by percent.
- **Sync engine:** one worker in the app does all sync in the background; windows only hand it work. What it owes is kept in an outbox in the config, so it survives a restart: a book's newest position per transport (an older one waiting is replaced), book uploads and downloads. A failed job waits before its next try — 30 s, doubling up to 30 min, at least 5 min when the server asks to slow down — each transport on its own; a job that still fails after a dozen tries is dropped until the same work is queued again. It looks at the outbox when work is queued, when the app comes back to the front, and at least once a minute.
- **Push:** a moved position is handed to the engine when a book is closed, when the app goes to the background, and once a minute while reading. A closed window disappears at once and finishes saving out of sight, 3 s at most. While another window stays open (the library hidden in the tray counts) the engine sends its position in the background; closing the last window (or several together) sends the positions still owed right away within those 3 s (the engine ends with the app). `--no-save` windows don't sync.
- **Pull:** when a book is opened. If the server has a different, newer position, a bar offers to jump to it, e.g. "Jump to 63% (Android, 2 h ago)?" — never a silent jump.
- **Startup pull:** once per start the engine downloads each cloud's positions file and refreshes the local positions where the cloud is newer (the same newest-wins as pull on open, but silent: no offers, no pushes). Continue reading shows the fresh percent; opening such a book goes straight to it. A library book never opened on this device takes the cloud's place too (so it counts as being read), and so does a book just downloaded from a cloud.
- **Offline:** failures never interrupt reading — no dialog, no toast; the outbox keeps the work and the engine retries it. The cloud connection row in Settings › System shows that cloud's last failure until a sync succeeds, so a broken login can be found.
- **Book files:** positions sync for every book; the files themselves travel by the library, see [Library sync](#library-sync).

### Catalog sync

A catalog added, changed or removed on one device changes the same way on the others.

- **When:** a connected cloud and the Catalogs module on are enough; there is no switch of its own, and Progress sync may be off. The engine compares the lists when the app starts, every 10 minutes, when a catalog is saved or removed, when a cloud is connected, and when modules are switched. It writes a cloud's file only when this device's list differs from it.
- **What travels:** a catalog's id, name, address, user name and format version (or that it isn't checked yet), with the time of its last change, the ids of removed catalogs with the time of removal, and which ids were joined into one. Each device chooses for itself which catalog syncs reading progress, so that mark stays.
- **Passwords never travel.** On a new device the catalog comes without its password, which is typed there once. An address with a password written into it (`https://user:password@…`) stays on its device.
- **Which version wins:** the latest change of a catalog, or its removal, silently. A change made on a device always counts as later than what that device had seen, whatever its clock says. A removal leaves its record, so another device's old list doesn't bring the catalog back; **Remove** therefore removes it on every device, its passwords included. To do without catalogs on one device only, turn the module off there.
- **The same catalog added by hand on several devices** (same address, user and format version) becomes one, under one of the ids. Each device keeps the password and the mark for progress it had for it, and a device that still knows it by the other id follows later changes and removals. Two versions of one catalog, or two users of it, are different catalogs.
- **Another server or user:** when a change from another device takes a catalog to another server (scheme, host or port) or user, the password kept here is never sent there: it is forgotten and asked for again. A catalog that comes from another device keeps its password under a name of this install's own in the credential store, so it never finds one that was kept for something else.
- **What a cloud may bring** is checked: only web addresses, and only ids of the kind the app makes, never one under which a cloud's token is kept. A catalog this version of the app can't read (a later format) is left out; the rest of the list counts.

### Library sync

The catalog (CWA, Calibre) is the big library to browse and download from. The **library on a device is the small one**: the same on every device, every book in it readable offline at once. File sync covers exactly the books in the library; reading positions sync for every book, as above, independent of files.

- **Adding:** a book is in the library when its file is in the library folder — put there by a catalog download, Copy / Move from the bar, Open file… on Windows, or by hand (see Watching the folder in [Library folder](#library-folder)). Each connected cloud that lacks the file gets it: the engine compares the library with the clouds after every scan (after the phone's 30-second look only when books came or went) and every 10 minutes, and queues the uploads.
- **Arriving from another device:** library books a device lacks download **automatically** and land by the [naming template](#file-naming) (a name taken by another book gains ` (2)`), not under the other device's path; the bytes are verified against the recorded hash before they land. Up to 10 books (100 MB) at a time the engine downloads by itself; more — the first time a cloud full of books is connected, say — wait for the reader's yes in the library's offer, which says how many books and how much.
- **Moves and renames** (Organize, or by hand) keep the fingerprint, so they are neither additions nor removals.
- **Removing here:** Delete from library… (or a file deleted outside the app, missing from the scan) touches no cloud. The book becomes *removed here*: it isn't downloaded again on this device, and it joins the **Removed** page (the library's navigation, while a cloud is connected; with none removed, the page says how books get there). A book that comes back to the folder leaves the list, and so does one brought back with **Download again**: it is no longer removed here, and its file downloads from the clouds the way a book from another device does (on Wi-Fi, when that rule is on).
- **Removing from the clouds** is its own command: **Remove from clouds** on the Removed page, for one book or for all. The file is deleted from every cloud and a removal record (fingerprint and time, in this device's manifest) stays in its place; a book stays in the list until every connected cloud has the removal, and is never downloaded back meanwhile. Every other device that holds the book then moves it out of its library the way Delete from library does (Recycle Bin on Windows, deleted on the phone) — unless it came into that library after the removal. Positions and bookmarks stay everywhere: they belong to the book's content.
- **Coming back:** adding the same file again (same fingerprint) by any of the ways above clears the removal record, and the book syncs again. Books a device's first scan of its library finds count as arriving at that scan, whatever their file dates, so an old collection copied onto a new device keeps them. Removal and arrival times come from each device's clock; a clock far off can misorder them.
- **Safety:** a scan that finds the folder empty adds nothing to Removed (an unreachable folder looks the same), and Remove from clouds asks first, naming how many books.
- **Every connected cloud** holds the library: a book is uploaded to each cloud that lacks it and has room, and downloaded from the first cloud with a good copy; one cloud down never blocks the others.
- **Cloud space** is a limit of its own. Each book's card shows whether the clouds hold it — a small cloud mark before its format: *in the cloud* (every connected cloud holds it), *waiting* to upload, or *doesn't fit* (a cloud is full) — and each cloud's row in Settings › System says how much of it is used, as the engine last learned. A full cloud never counts towards giving up: the books try again every 30 minutes (once a cloud says it is full, the round's other uploads wait with it), so they go up within half an hour of space freeing. Uploads go in order — books being read first, then the newest added — and when space frees (a removal, a bigger plan) waiting books go up on the next try. A book that doesn't fit stays readable on this device.
- **Book files wait for Wi-Fi:** the `booksWifiOnly` setting (on by default) holds book uploads and downloads on metered networks in the outbox, and they go once an unmetered network is back (the engine looks every minute); positions always sync, they are tiny. On the desktop every network counts as unmetered; on the phone a network it can't check counts as metered.
- **Cloud layout:** each device writes only its own records in the cloud (its books and removals, its positions; see *Cloud files*); readers merge them — the union of books minus removals, newest-wins for positions — so two devices never overwrite each other. Book files are stored once per fingerprint (`book-<fingerprint>-<name>`).

### Later: editing on the server (phase "e")

- Read / unread status and shelves through CWA's web endpoints (no public API, so they may break with CWA updates).
- Metadata editing through the Calibre Content Server JSON API (`/cdb/set-fields`).
- Details are written down before the phase starts.

## State

- **Desktop:** one JSON config next to the exe (`breader.json`), falling back to `%APPDATA%\book-reader` when the folder is not writable (as in Simple Reader). It holds settings, the library folder, sources (without passwords) and which were removed, reading positions, bookmarks, window geometry. (The library pane's width is kept in the WebView's storage on that PC instead.)
- **Android:** the same data in the app's private storage. Catalog passwords are encrypted with a key kept in the Android Keystore.
- **Book identity:** content fingerprint (from Simple Reader); the KOSync hash is computed separately for sync.
- **Library cache:** metadata and covers, rebuilt by rescanning.

## Technology

- **Shell:** Tauri 2 (Rust) on both platforms; WebView2 on Windows, system WebView on Android.
- **Frontend:** plain TypeScript, no framework. The look follows `docs/design/ui-refresh.md` (the "Classical" tokens: warm neutrals, one gold accent used as strokes). Interface fonts Cormorant Garamond and Lora, bundled (woff2 from the Fontsource packages, Latin and Cyrillic only; their SIL OFL 1.1 licences ship in `licenses/`), never loaded from the internet; icons from Lucide (ISC), one inline SVG sprite.
- **Keyboard:** shortcuts read what a key types when that is Latin (AZERTY and QWERTZ keep their letters) and the key's place on the keyboard otherwise, so `T`, `B`, `S`, `Ctrl+,`… work in a Ukrainian layout too.
- **Rendering:** the shared [reader-core](https://github.com/OlegG90/reader-core) package (public, MIT), also used by Simple Reader: `BookView` over [foliate-js](https://github.com/johnfactotum/foliate-js) (vendored there, without PDF, MOBI, comics, fixed-layout EPUB and TTS), appearance, page layout, touch. An npm git dependency pinned to a tag (`git+https://github.com/OlegG90/reader-core.git#vX.Y.Z`; `.npmrc` allows this one git dependency, which npm 12 refuses by default). Key bindings, settings, the library and everything else stay in the app.
- **Removed from Simple Reader:** Markdown support with marked, Mermaid and highlight.js.
- **Native pieces** (All files access, credential stores, keep-screen-on, volume keys) via small app-level Tauri plugins in Kotlin (`SystemPlugin.kt`) called from Rust (`platform_android.rs`). The page itself only listens to their events (a volume key, a book handed over, a sign-in answer), and that one command is all it is permitted (`capabilities/android.json`, declared in `build.rs`).
- **One crate for both platforms:** `src-tauri` builds the Windows exe and the Android library; desktop-only parts (file associations, the console, single-instance, the command line, window placement) are behind `cfg(desktop)` / `cfg(windows)`.
- **Build:** Windows locally, `npm run build:win` → portable `breader.exe`. Android in GitHub Actions only (workflow *Android*): the Android SDK and NDK have no Windows-on-ARM64 builds. Each push that touches the app builds an arm64 release APK (an artifact), signed with a personal release key kept in the repository's secrets (`ANDROID_KEYSTORE`, `ANDROID_KEYSTORE_PASSWORD`; alias `book-reader`, one password for the store and the key; a backup copy lives outside the repo; without the secrets the build fails), so a new APK installs over the previous one with `adb install -r`. The Gradle project (`src-tauri/gen/android`) was made by `tauri android init` and is kept in the repo, changed by hand from there.
- **Version control:** GitHub repository `OlegG90/book-reader`.

## Testing

- Automated tests for the app's own logic: config and data location, FB2 encodings, fingerprinting, the naming template (authors, series, invalid characters, collisions), library scanning, OPDS feed parsing (1.x and 2.0), finding a server's catalogs, merging the devices' lists of catalogs, KOSync client and conflict rule, Digest/Basic auth.
- Rendering and touch interaction are checked by hand against sample files (EPUB, windows-1251 FB2, `.fb2.zip`) and a real CWA / Calibre instance.

See [roadmap.md](roadmap.md) for the stages and open questions.
