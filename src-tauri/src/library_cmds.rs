//! The library folder: what it holds, and moving books into it.

use crate::books::history_entry;
use crate::formats;
use crate::correction_sync::{self, corrections_changed};
use crate::library;
use crate::metadata;
use crate::modules;
use crate::naming;
use crate::paths;
use crate::platform::{Active, Platform};
use crate::store::{BookName, Correction, Job, Position, RecentBook, State as Kept, Store};
use crate::sync_cmds::{cloud_position_jobs, freshen_positions, SyncEngine};
use crate::system_cmds::Originals;
use crate::windows::{saving_window, show_book, ReaderWindows};
use crate::CmdResult;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use tauri::{AppHandle, Emitter, State, Window, ipc::Response};

/// The books found by the last scan, with indexes so the hot paths (recent
/// books, covers, adding a book) never copy the whole list. The frontend
/// names books by their key (the path inside the library), which is only
/// accepted when the scan found it, so the frontend still cannot make the
/// app open arbitrary files.
#[derive(Default)]
pub(crate) struct LibraryBooks(Mutex<Scan>);

#[derive(Default)]
struct Scan {
    entries: Vec<library::Entry>,
    /// Fingerprint to an entry, for duplicate checks without copying the list.
    by_fingerprint: HashMap<String, usize>,
    /// Library-relative paths of books with covers, by fingerprint.
    covers: HashMap<String, String>,
    /// What was on disk at the last scan: (fingerprint, absolute path).
    /// Trusted for `exists` until the next scan, which runs on every visit
    /// to the library screen.
    present: HashSet<(String, PathBuf)>,
    /// The folder the scan ran in (for `forget`, after entries moved).
    root: PathBuf,
}

impl Scan {
    fn build(entries: Vec<library::Entry>, root: &Path) -> Self {
        let mut scan = Scan { entries, root: root.to_path_buf(), ..Default::default() };
        scan.reindex();
        scan
    }

    fn reindex(&mut self) {
        self.by_fingerprint.clear();
        self.covers.clear();
        self.present.clear();
        for (index, entry) in self.entries.iter().enumerate() {
            self.by_fingerprint.entry(entry.fingerprint.clone()).or_insert(index);
            if entry.cover.is_some() {
                self.covers.insert(entry.fingerprint.clone(), entry.path.clone());
            }
            self.present.insert((entry.fingerprint.clone(), entry.absolute(&self.root)));
        }
    }
}

impl LibraryBooks {
    pub(crate) fn entry(&self, key: &str) -> CmdResult<library::Entry> {
        let books = self.0.lock().unwrap();
        books.entries.iter().find(|b| b.path == key).cloned().ok_or_else(|| "That book is no longer in the library".into())
    }

    pub(crate) fn path_of(&self, store: &Store, key: &str) -> CmdResult<PathBuf> {
        Ok(self.entry(key)?.absolute(&library_root(store)?))
    }

    /// Takes a deleted book out of the list.
    pub(crate) fn forget(&self, key: &str) {
        let mut scan = self.0.lock().unwrap();
        scan.entries.retain(|b| b.path != key);
        scan.reindex();
    }

    /// The last scan's books; before any scan in this run, the cached ones.
    /// Only Organize needs the whole list; the hot paths use the indexes.
    pub(crate) fn snapshot(&self, store: &Store, root: &Path) -> Vec<library::Entry> {
        let books = self.0.lock().unwrap();
        if books.entries.is_empty() { library_cache(store).load(root) } else { books.entries.clone() }
    }

    /// Remembers a scan and rebuilds the indexes.
    pub(crate) fn replace(&self, entries: Vec<library::Entry>, root: &Path) {
        *self.0.lock().unwrap() = Scan::build(entries, root);
    }

    /// Forgets the last scan's books: they belonged to the old folder.
    pub(crate) fn clear(&self) {
        *self.0.lock().unwrap() = Scan::default();
    }

    /// Whether the scan is from this run (past the first scan, memory serves).
    pub(crate) fn is_scanned(&self) -> bool {
        !self.0.lock().unwrap().entries.is_empty()
    }

    /// The entry with `key`, without copying the list.
    pub(crate) fn find(&self, key: &str) -> Option<library::Entry> {
        self.0.lock().unwrap().entries.iter().find(|b| b.path == key).cloned()
    }

    /// The entry with a fingerprint, in the library or its disk cache.
    pub(crate) fn find_by_fingerprint(&self, store: &Store, fingerprint: &str) -> Option<library::Entry> {
        if let Some(entry) = self.0.lock().unwrap().entries.iter().find(|b| b.fingerprint == fingerprint).cloned() {
            return Some(entry);
        }
        let root = library_root(store).ok()?;
        self.cached(store, &root).into_iter().find(|b| b.fingerprint == fingerprint)
    }

    /// The library's fingerprints: from the scan, or from the disk cache
    /// before the first scan in the run.
    pub(crate) fn fingerprints(&self, store: &Store, root: &Path) -> HashSet<String> {
        let scan = self.0.lock().unwrap();
        if !scan.entries.is_empty() {
            return scan.by_fingerprint.keys().cloned().collect();
        }
        drop(scan);
        self.cached(store, root).into_iter().map(|e| e.fingerprint).collect()
    }

    /// The entries of these fingerprints (those the library has), copying
    /// only them: from the scan, or from the disk cache before the first
    /// scan in the run.
    pub(crate) fn entries_of(&self, store: &Store, root: &Path, fingerprints: impl Iterator<Item = String>) -> Vec<library::Entry> {
        let scan = self.0.lock().unwrap();
        if !scan.entries.is_empty() {
            return fingerprints.filter_map(|f| scan.by_fingerprint.get(&f).and_then(|&index| scan.entries.get(index)).cloned()).collect();
        }
        drop(scan);
        let wanted: HashSet<String> = fingerprints.collect();
        self.cached(store, root).into_iter().filter(|e| wanted.contains(&e.fingerprint)).collect()
    }

    /// The last scan's books from the disk cache, for the pre-scan run.
    pub(crate) fn cached(&self, store: &Store, root: &Path) -> Vec<library::Entry> {
        library_cache(store).load(root)
    }

    /// Library-relative paths of books with covers, by fingerprint: from the
    /// scan, or from the disk cache before the first scan in the run.
    pub(crate) fn covers(&self, store: &Store, root: &Path) -> HashMap<String, String> {
        let scan = self.0.lock().unwrap();
        if !scan.entries.is_empty() {
            return scan.covers.clone();
        }
        drop(scan);
        Self::cached_map(&library_cache(store).load(root))
    }

    fn cached_map(entries: &[library::Entry]) -> HashMap<String, String> {
        entries.iter().filter(|e| e.cover.is_some()).map(|e| (e.fingerprint.clone(), e.path.clone())).collect()
    }

    /// The library key already holding `fingerprint` (a copy on disk), if any:
    /// from the scan, or from the disk cache before the first scan in the run.
    pub(crate) fn duplicate(&self, store: &Store, root: &Path, fingerprint: &str) -> Option<String> {
        let scan = self.0.lock().unwrap();
        if !scan.entries.is_empty() {
            let entry = scan.by_fingerprint.get(fingerprint).and_then(|&index| scan.entries.get(index))?;
            return entry.absolute(root).is_file().then(|| entry.path.clone());
        }
        drop(scan);
        self.cached(store, root)
            .into_iter()
            .find(|e| e.fingerprint == fingerprint && e.absolute(root).is_file())
            .map(|e| e.path)
    }

    /// Whether the scan saw `fingerprint` at `path` (checked live otherwise).
    pub(crate) fn is_present(&self, fingerprint: &str, path: &Path) -> bool {
        self.0.lock().unwrap().present.contains(&(fingerprint.to_string(), path.to_path_buf()))
    }
}

pub(crate) fn library_root(store: &Store) -> CmdResult<PathBuf> {
    store.read(|s| s.library.clone()).ok_or_else(|| "No library folder is set".into())
}

/// Deletes a library book's file (to the Recycle Bin on Windows) and then
/// the folders it leaves empty, such as its author's, so the library keeps
/// no empty folders behind.
pub(crate) fn delete_library_file(root: &Path, path: &Path) -> Result<(), String> {
    Active::delete_book(path)?;
    if let Some(dir) = path.parent() {
        naming::remove_empty_dirs(root, dir.to_path_buf());
    }
    Ok(())
}

/// The app's cache folder, next to its settings.
pub(crate) const CACHE_DIR: &str = "breader-cache";

fn library_cache(store: &Store) -> library::Cache {
    library::Cache::new(store.dir().join(CACHE_DIR))
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct LibraryInfo {
    /// The library folder, once chosen.
    folder: Option<String>,
    /// What the first-run screen offers.
    suggested: String,
}

#[tauri::command(async)]
pub(crate) fn library_info(app: AppHandle, store: State<Store>) -> CmdResult<LibraryInfo> {
    Ok(LibraryInfo {
        folder: store.read(|s| s.library.as_ref().map(|p| p.display().to_string())),
        suggested: Active::suggested_library(&app)?.display().to_string(),
    })
}

/// Sets the library folder: the suggested one, or one the reader picks.
/// Returns the folder, or `None` when the picker was cancelled.
#[tauri::command(async)]
pub(crate) fn set_library(window: Window, store: State<Store>, books: State<LibraryBooks>, pick: bool) -> CmdResult<Option<String>> {
    let Some(folder) = Active::chosen_library(&window, pick)? else { return Ok(None) };
    std::fs::create_dir_all(&folder).map_err(|e| format!("{}: {e}", folder.display()))?;
    let folder = std::path::absolute(&folder).unwrap_or(folder);
    store.update(|s| s.library = Some(folder.clone())).map_err(|e| e.to_string())?;
    // The last scan's keys belong to the old folder.
    books.clear();
    let _ = window.emit("library-changed", ());
    Ok(Some(folder.display().to_string()))
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct LibraryBook {
    key: String,
    /// The book's content identity, for sync and details from any window.
    fingerprint: String,
    title: String,
    /// "First Last", one per author.
    authors: Vec<String>,
    /// What the catalog it was downloaded from calls it, for the catalogs' *In library* tag.
    catalog_name: Option<BookName>,
    /// "Last First" of the first author, for sorting.
    author_sort: String,
    series: Option<String>,
    series_index: Option<String>,
    format: &'static str,
    /// Share read, if a position is saved.
    fraction: Option<f64>,
    /// When the book came into the library (ms), for "recently added".
    added: u64,
    has_cover: bool,
    /// A copy a tool made (see `metadata::Book`).
    repaired: bool,
    /// How many corrections the reader noted in it.
    corrections: usize,
    /// Its format is turned off in Modules: shown, but it won't open.
    disabled: bool,
}

/// Scans the library folder (cheap after the first time: see library::scan).
/// A `quiet` scan (the phone's look every 30 s) asks the clouds nothing unless
/// books came or went; any other has the engine compare the library with them.
#[tauri::command(async)]
pub(crate) fn scan_library(
    app: AppHandle,
    store: State<Store>,
    books: State<LibraryBooks>,
    engine: State<crate::sync_cmds::SyncEngine>,
    quiet: Option<bool>,
) -> CmdResult<Vec<LibraryBook>> {
    let root = library_root(&store)?;
    Active::check_library_access(&app)?;
    crate::platform::ask_for_home_servers(&store);
    let before: HashSet<String> = books.snapshot(&store, &root).into_iter().map(|b| b.fingerprint).collect();
    if store.read(|s| s.library_since.as_ref().is_none_or(|(at, _)| *at != root)) {
        store.update(|s| s.library_since = Some((root.clone(), crate::clock::now_ms()))).map_err(|e| e.to_string())?;
    }
    // Books whose format module is off stay listed, marked, and refuse to open.
    let disabled = store.read(modules::disabled_ids);
    // A file count while it runs, so the library screen shows the scan is moving.
    let entries = library::scan(
        &root,
        &library_cache(&store),
        &mut |done| {
            if done % 25 == 0 {
                let _ = app.emit("scan-progress", done);
            }
        },
    )
    .map_err(|e| format!("{}: {e}", root.display()))?;
    let views = store.read(|s| {
        entries
            .iter()
            .map(|e| {
                let reader = e.reader();
                LibraryBook {
                    key: e.path.clone(),
                    fingerprint: e.fingerprint.clone(),
                    title: e.book.title.clone(),
                    authors: e.book.authors.iter().map(metadata::Author::display).collect(),
                    catalog_name: s.book_names.get(&e.fingerprint).cloned(),
                    author_sort: e.book.authors.first().map(metadata::Author::sort_name).unwrap_or_default(),
                    series: e.book.series.clone(),
                    series_index: e.book.series_index.clone(),
                    format: reader.map_or("", |r| r.label()),
                    disabled: reader.is_some_and(|r| disabled.contains(r.module())),
                    fraction: s.positions.get(&e.fingerprint).map(|p| p.fraction),
                    added: e.added,
                    has_cover: e.cover.is_some(),
                    repaired: e.book.repaired,
                    corrections: s.corrections.get(&e.fingerprint).map_or(0, Vec::len),
                }
            })
            .collect()
    });
    let now: HashSet<&str> = entries.iter().map(|e| e.fingerprint.as_str()).collect();
    let changed = now.len() != before.len() || now.iter().any(|f| !before.contains(*f));
    note_removals(&store, &before, &entries);
    books.replace(entries, &root);
    // The engine compares the library with the clouds: always after a scan the
    // reader asked for (it also retries a reconcile that failed offline), and
    // after a quiet one (any the app makes by itself) only when books came or
    // went.
    if changed || quiet != Some(true) {
        engine.request_reconcile();
    }
    Ok(views)
}

/// Keeps Removed books in step with the folder: a book whose file is gone
/// since the last scan (deleted outside the app) counts as removed here; a
/// book back in the library no longer does.
fn note_removals(store: &Store, before: &HashSet<String>, entries: &[library::Entry]) {
    // A folder that suddenly holds nothing is far likelier unreachable (a
    // drive gone, a permission lost) than emptied on purpose.
    if entries.is_empty() {
        return;
    }
    let now: HashSet<&str> = entries.iter().map(|e| e.fingerprint.as_str()).collect();
    let gone: Vec<&String> = before.iter().filter(|f| !now.contains(f.as_str())).collect();
    let back = store.read(|s| s.removed_here.iter().any(|f| now.contains(f.as_str())));
    if gone.is_empty() && !back {
        return;
    }
    let _ = store.update(|s| {
        s.removed_here.retain(|f| !now.contains(f.as_str()));
        s.removed_here.extend(gone.into_iter().cloned());
    });
}

#[tauri::command(async)]
pub(crate) fn library_cover(store: State<Store>, books: State<LibraryBooks>, key: String) -> CmdResult<Response> {
    // Before the first scan the history's covers come from the cache, as recent_books found them.
    let cover = match books.find(&key).and_then(|entry| entry.cover) {
        Some(cover) => cover,
        None if books.is_scanned() => return Err("No cover".into()),
        None => {
            let root = library_root(&store)?;
            books.cached(&store, &root).into_iter().find(|b| b.path == key).and_then(|b| b.cover).ok_or("No cover")?
        }
    };
    std::fs::read(library_cache(&store).covers().join(cover)).map(Response::new).map_err(|e| e.to_string())
}

/// Whether a connected cloud holds the book: recorded, missing, or unknown
/// (the manifest could not be fetched).
#[derive(Serialize, PartialEq, Eq, Debug)]
#[serde(rename_all = "lowercase")]
pub(crate) enum CloudState {
    Synced,
    Absent,
    Unknown,
}

/// One cloud's verdict for the details dialog.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct CloudStatus {
    id: &'static str,
    label: String,
    state: CloudState,
}

/// Everything the details dialog shows about one library book, except the
/// cloud verdicts (those arrive separately, as they may wait on the network).
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct BookDetails {
    title: String,
    authors: Vec<String>,
    series: Option<String>,
    series_index: Option<String>,
    language: Option<String>,
    annotation: Option<String>,
    repaired: bool,
    path: String,
    size: u64,
    format: String,
    fingerprint: String,
    catalog_source: Option<String>,
}

/// One connected cloud's verdict for the book: unknown when the manifest
/// cannot be fetched, otherwise recorded or not.
fn cloud_state(manifest: Result<HashMap<String, crate::cloud::BookRecord>, crate::sync_error::SyncError>, fingerprint: &str) -> CloudState {
    match manifest {
        Err(_) => CloudState::Unknown,
        Ok(books) if books.contains_key(fingerprint) => CloudState::Synced,
        Ok(_) => CloudState::Absent,
    }
}

/// The details dialog's contents for one library book, by fingerprint: the
/// reading window knows only that, so both windows share this command.
/// Nothing touches the network; the cloud verdicts come separately.
#[tauri::command(async)]
pub(crate) fn book_details(store: State<Store>, books: State<LibraryBooks>, fingerprint: String) -> CmdResult<BookDetails> {
    book_details_for(&store, &books, &fingerprint)
}

fn book_details_for(store: &Store, books: &LibraryBooks, fingerprint: &str) -> CmdResult<BookDetails> {
    let entry = books.find_by_fingerprint(store, fingerprint).ok_or("That book is no longer in the library")?;
    // The file's own blurb wins; a catalog summary fills the gap for books
    // whose files carry none.
    let annotation = entry.book.annotation.clone().or_else(|| store.read(|s| s.book_blurbs.get(&entry.fingerprint).cloned()));
    Ok(BookDetails {
        title: entry.book.title.clone(),
        authors: entry.book.authors.iter().map(|a| a.display()).collect(),
        series: entry.book.series.clone(),
        series_index: entry.book.series_index.clone(),
        language: entry.book.language.clone(),
        repaired: entry.book.repaired,
        annotation,
        path: entry.path.clone(),
        size: entry.size,
        format: entry.reader().map(|r| r.label().to_string()).unwrap_or_default(),
        fingerprint: entry.fingerprint.clone(),
        catalog_source: store.read(|s| s.book_sources.get(&entry.fingerprint).cloned()),
    })
}

/// The cloud verdicts for one fingerprint, for the details dialog: one per
/// cloud that syncs (its module and progress sync on, a login kept). Slow when
/// the login is stale (the manifest fetch has the network timeout); the
/// dialog shows local details first and fills these in on arrival.
#[tauri::command(async)]
pub(crate) fn book_cloud(store: State<Store>, fingerprint: String) -> CmdResult<Vec<CloudStatus>> {
    book_cloud_for(&store, &fingerprint)
}

/// The cloud verdicts for one fingerprint (see `book_cloud`).
fn book_cloud_for(store: &Store, fingerprint: &str) -> CmdResult<Vec<CloudStatus>> {
    let labels: HashMap<&str, &str> = store.read(modules::list).into_iter().map(|m| (m.id, m.label)).collect();
    let mut out = Vec::new();
    for cloud in crate::cloud::stores() {
        let module = cloud.module();
        let off = store.read(|s| modules::is_off(s, module) || modules::is_off(s, modules::id::PROGRESS_SYNC));
        if off || !cloud.connected() {
            continue;
        }
        out.push(CloudStatus {
            id: module,
            label: labels.get(module).copied().unwrap_or(module).into(),
            state: cloud_state(crate::cloud::manifest(cloud), fingerprint),
        });
    }
    Ok(out)
}

/// What a catalog says about a book that is downloaded from it.
#[derive(Deserialize)]
pub(crate) struct CatalogBook {
    #[serde(flatten)]
    name: BookName,
    summary: String,
}

/// Remembers which catalog a book came from and what it said about it, for
/// the details dialog, and what it calls the book, for KOSync and the
/// *In library* tag. Best-effort: a good download must not fail over bookkeeping.
pub(crate) fn record_book_source(store: &Store, fingerprint: &str, source: &str, book: CatalogBook) -> CmdResult<()> {
    store
        .update(|s| {
            s.book_sources.insert(fingerprint.into(), source.into());
            let blurb = book.summary.trim();
            if !blurb.is_empty() {
                s.book_blurbs.insert(fingerprint.into(), blurb.into());
            }
            // Half a name is no better than the file's own.
            if !book.name.title.trim().is_empty() && !book.name.authors.is_empty() {
                s.book_names.insert(fingerprint.into(), book.name);
            }
        })
        .map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::metadata::{Author, Book};
    use std::collections::HashMap;

    fn bookish_state() -> (tempfile::TempDir, Store, LibraryBooks) {
        bookish_state_with(Some("Blurb."))
    }

    fn bookish_state_with(annotation: Option<&str>) -> (tempfile::TempDir, Store, LibraryBooks) {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::load(dir.path().join("breader.json"));
        store
            .update(|s| {
                s.settings.insert("disabledModules".into(), serde_json::json!(crate::cloud::stores().into_iter().map(|cloud| cloud.module()).collect::<Vec<_>>()));
            })
            .unwrap();
        let books = LibraryBooks::default();
        books.replace(
            vec![crate::library::Entry {
                path: "Author/Book.epub".into(),
                size: 10,
                modified: 0,
                fingerprint: "fp1".into(),
                book: Book {
                    title: "T".into(),
                    authors: vec![Author { first: "A".into(), last: "B".into() }],
                    series: Some("S".into()),
                    series_index: Some("1".into()),
                    language: Some("en".into()),
                    annotation: annotation.map(str::to_string),
                    repaired: true,
                },
                cover: Some("fp1.jpg".into()),
                added: 0,
            }],
            dir.path(),
        );
        (dir, store, books)
    }

    /// A history entry named by its fingerprint.
    fn recent(fingerprint: &str, opened: u64) -> RecentBook {
        RecentBook { path: format!("{fingerprint}.epub").into(), title: fingerprint.into(), author: String::new(), fingerprint: fingerprint.into(), opened }
    }

    fn at(cfi: &str, fraction: f64) -> Position {
        Position { cfi: cfi.into(), fraction, time: 5, by: None }
    }

    #[test]
    fn a_repaired_copy_takes_over_from_the_old_book() {
        let mut s = Kept { recent: vec![recent("other", 9), recent("old", 7)], ..Default::default() };
        s.positions.insert("old".into(), at("old place", 0.3));
        let listed = BookName { title: "Old".into(), authors: vec!["Ann Lee".into()] };
        s.book_names.insert("old".into(), listed.clone());
        let taken = take_over(&mut s, "old", recent("new", 0), Some(at("place", 0.31)), vec!["mark".into()], vec![Correction { id: "c".into(), changed: 1, ..Default::default() }]).unwrap();
        assert_eq!((taken.cfi.as_str(), taken.fraction), ("place", 0.31));
        assert_eq!(s.positions["new"], taken);
        assert_eq!(s.bookmarks["new"], serde_json::json!(["mark"]));
        assert_eq!(s.corrections["new"][0].id, "c");
        assert_eq!(s.book_names["new"], listed, "KOSync goes on finding it");
        // Continue reading goes on with the copy, where the old book stood.
        assert_eq!(s.recent, [recent("other", 9), recent("new", 7)]);
        assert_eq!(s.in_reading_order(s.recent.clone(), |_| true), s.recent);
    }

    #[test]
    fn a_repaired_copy_already_read_keeps_its_own_place() {
        let mut s = Kept { recent: vec![recent("new", 9), recent("old", 7)], ..Default::default() };
        s.positions.insert("new".into(), at("own", 0.6));
        assert_eq!(take_over(&mut s, "old", recent("new", 0), Some(at("place", 0.31)), vec![], vec![]), None);
        assert_eq!(s.positions["new"].cfi, "own");
        assert!(s.bookmarks.is_empty());
        assert_eq!(s.recent, [recent("new", 9), recent("old", 7)], "the old one leaves when its file is deleted");
    }

    #[test]
    fn a_repaired_copy_only_opened_takes_the_old_place() {
        let mut s = Kept::default();
        s.positions.insert("new".into(), at("start", 0.0));
        assert!(take_over(&mut s, "old", recent("new", 0), Some(at("place", 0.31)), vec![], vec![]).is_some());
        assert_eq!(s.positions["new"].cfi, "place");
    }

    #[test]
    fn cloud_state_names_every_case() {
        let books: HashMap<String, crate::cloud::BookRecord> =
            [("fp".into(), crate::cloud::BookRecord { name: "a".into(), size: 1, sha256: "s".into(), added: 0, removed: None })]
                .into_iter()
                .collect();
        assert_eq!(cloud_state(Err("down".into()), "fp"), CloudState::Unknown);
        assert_eq!(cloud_state(Ok(HashMap::new()), "fp"), CloudState::Absent);
        assert_eq!(cloud_state(Ok(books.clone()), "fp"), CloudState::Synced);
        assert_eq!(cloud_state(Ok(books), "other"), CloudState::Absent);
    }

    #[test]
    fn book_details_names_everything() {
        let (_dir, store, books) = bookish_state();
        record_book_source(&store, "fp1", "CWA", CatalogBook { name: BookName { title: "Book".into(), authors: Vec::new() }, summary: String::new() }).unwrap();
        let d = book_details_for(&store, &books, "fp1").unwrap();
        assert_eq!(d.title, "T");
        assert_eq!(d.authors, vec!["A B".to_string()]);
        assert_eq!(d.series.as_deref(), Some("S"));
        assert_eq!(d.series_index.as_deref(), Some("1"));
        assert_eq!(d.language.as_deref(), Some("en"));
        assert!(d.repaired);
        assert_eq!(d.annotation.as_deref(), Some("Blurb."));
        assert_eq!(d.path, "Author/Book.epub");
        assert_eq!(d.size, 10);
        assert_eq!(d.format, "EPUB");
        assert_eq!(d.fingerprint, "fp1");
        assert_eq!(d.catalog_source.as_deref(), Some("CWA"));
    }

    #[test]
    fn record_book_source_remembers_the_catalog() {
        let (_dir, store, _books) = bookish_state();
        // As the page sends it, with fields that are of no use here.
        let listed = |title: &str, summary: &str| -> CatalogBook {
            serde_json::from_value(serde_json::json!({ "kind": "book", "title": title, "authors": ["Ann Lee"], "summary": summary, "files": [] })).unwrap()
        };
        record_book_source(&store, "fp9", "CWA", listed("Times", "A blurb.  ")).unwrap();
        assert_eq!(store.read(|s| s.book_sources.get("fp9").cloned()).as_deref(), Some("CWA"));
        assert_eq!(store.read(|s| s.book_blurbs.get("fp9").cloned()).as_deref(), Some("A blurb."));
        assert_eq!(store.read(|s| s.book_names.get("fp9").cloned()), Some(BookName { title: "Times".into(), authors: vec!["Ann Lee".into()] }));
        record_book_source(&store, "fp8", "CWA", listed(" ", "   ")).unwrap();
        assert_eq!(store.read(|s| s.book_blurbs.get("fp8").cloned()), None);
        assert_eq!(store.read(|s| s.book_names.get("fp8").cloned()), None);
    }

    #[test]
    fn book_details_falls_back_to_the_catalog_blurb() {
        let (_dir, store, books) = bookish_state_with(None);
        store.update(|s| { s.book_blurbs.insert("fp1".into(), "Catalog says hi.".into()); }).unwrap();
        let d = book_details_for(&store, &books, "fp1").unwrap();
        assert_eq!(d.annotation.as_deref(), Some("Catalog says hi."));
    }

    #[test]
    fn book_details_refuses_a_missing_book() {
        let (_dir, store, books) = bookish_state();
        assert!(book_details_for(&store, &books, "Missing/Book.epub").is_err());
    }

    #[test]
    fn book_cloud_lists_only_clouds_that_sync() {
        // The test state switches the clouds off: no rows, no network.
        let (_dir, store, _books) = bookish_state();
        assert!(book_cloud_for(&store, "fp1").unwrap().is_empty());
    }
}

/// Opens a library book: in a window of its own, or on a phone in its one window.
#[tauri::command(async)]
pub(crate) fn open_library_book(
    window: Window,
    store: State<Store>,
    books: State<LibraryBooks>,
    key: String,
    from_start: bool,
) -> CmdResult<()> {
    let path = books.path_of(&store, &key)?;
    if let Some(reader) = formats::of(&path) {
        store.read(|s| formats::check(s, reader))?;
    }
    show_book(&window, path, from_start);
    Ok(())
}

/// Deletes books from the library: those of Books by their library key, those
/// of Continue reading by their history entry (`recent`, by fingerprint). Each
/// file goes to the Recycle Bin (a phone deletes it), and a folder left empty
/// goes with it. Their reading positions and bookmarks stay, so a book picks
/// up where it was if it comes back; the history forgets them. A history book
/// that lies outside the library only leaves the history. One file that can't
/// be deleted doesn't stop the others; the error names each such file.
#[tauri::command(async)]
pub(crate) fn delete_library_books(
    app: AppHandle,
    store: State<Store>,
    books: State<LibraryBooks>,
    keys: Vec<String>,
    recent: Vec<String>,
) -> CmdResult<()> {
    let root = library_root(&store)?;
    let mut failed = Vec::new();
    let mut entries = Vec::new();
    for key in keys {
        match books.entry(&key) {
            Ok(entry) => entries.push(entry),
            Err(e) => failed.push(e),
        }
    }
    // A history book is the library copy at its path, if there is one.
    let mut gone = HashSet::new();
    for fingerprint in recent {
        let entry = store
            .read(|s| s.recent_path(&fingerprint))
            .and_then(|path| library::relative(&root, &path))
            .and_then(|key| books.find(&key))
            .filter(|entry| entry.fingerprint == fingerprint);
        match entry {
            Some(entry) => entries.push(entry),
            None => {
                gone.insert(fingerprint);
            }
        }
    }
    delete_entries(&store, &books, &root, entries, &mut gone, &mut failed)?;
    let _ = app.emit("library-updated", ());
    if failed.is_empty() { Ok(()) } else { Err(failed.join("\n")) }
}

/// Deletes library books' files and takes them, and the books already `gone`,
/// out of the history. Adds the deleted ones to `gone` and a sentence to
/// `failed` for each file that stays.
fn delete_entries(
    store: &Store,
    books: &LibraryBooks,
    root: &Path,
    entries: Vec<library::Entry>,
    gone: &mut HashSet<String>,
    failed: &mut Vec<String>,
) -> CmdResult<()> {
    // The clouds keep the books until they are removed from them too (Removed
    // books); noted first, so the engine never downloads one back in between.
    store.update(|s| s.removed_here.extend(entries.iter().map(|e| e.fingerprint.clone()))).map_err(|e| e.to_string())?;
    let mut kept = HashSet::new();
    for entry in entries {
        let path = entry.absolute(root);
        match delete_library_file(root, &path) {
            Ok(()) => {
                books.forget(&entry.path);
                gone.insert(entry.fingerprint);
            }
            Err(e) => {
                failed.push(format!("{}: {e}", paths::file_name(&path)));
                kept.insert(entry.fingerprint);
            }
        }
    }
    store
        .update(|s| {
            s.removed_here.retain(|f| !kept.contains(f));
            s.recent.retain(|r| !gone.contains(&r.fingerprint));
        })
        .map_err(|e| e.to_string())
}

/// A library book's file, for finding its places in another copy of it.
#[tauri::command(async)]
pub(crate) fn read_library_book(store: State<Store>, books: State<LibraryBooks>, key: String) -> CmdResult<Response> {
    std::fs::read(books.path_of(&store, &key)?).map(Response::new).map_err(|e| e.to_string())
}

/// Where a book was left, and what is bookmarked and corrected in it on this device.
#[derive(Serialize)]
pub(crate) struct Places {
    position: Option<Position>,
    bookmarks: Value,
    corrections: Vec<Correction>,
}

/// A book's places, after asking the clouds whether it was read on or
/// corrected elsewhere, so that what goes over to a repaired copy is the latest.
/// For the copy `into`, without the corrections that it has in its text.
#[tauri::command(async)]
pub(crate) fn book_places(app: AppHandle, store: State<Store>, books: State<LibraryBooks>, fingerprint: String, into: Option<String>) -> Places {
    freshen_positions(&store, &books);
    // Without the clouds, what this device knows goes over.
    if correction_sync::sync(&store).is_ok_and(|synced| synced.changed) {
        corrections_changed(&app);
    }
    store.read(|s| Places {
        position: s.positions.get(&fingerprint).cloned(),
        bookmarks: s.bookmarks.get(&fingerprint).cloned().unwrap_or_else(|| Value::Array(vec![])),
        corrections: s
            .corrections
            .get(&fingerprint)
            .into_iter()
            .flatten()
            .filter(|c| into.as_ref().is_none_or(|copy| correction_sync::comes_over(s, copy, c)))
            .cloned()
            .collect(),
    })
}

/// Puts the repaired copy `new` in the place of the library book `old` (both
/// by key): it takes over the reading position, unless it has one of its own,
/// the bookmarks and corrections, and the place in Continue reading; then the old file is
/// deleted like any library book, from the clouds too when `clouds` says so.
/// The frontend found `position`, `bookmarks` and `corrections` in the copy's own text.
#[tauri::command(async)]
#[allow(clippy::too_many_arguments)]
pub(crate) fn replace_with_fixed(
    app: AppHandle,
    store: State<Store>,
    books: State<LibraryBooks>,
    windows: State<ReaderWindows>,
    engine: State<SyncEngine>,
    old: String,
    new: String,
    position: Option<Position>,
    bookmarks: Vec<Value>,
    corrections: Vec<Correction>,
    clouds: bool,
) -> CmdResult<()> {
    let root = library_root(&store)?;
    let (old, new) = (books.entry(&old)?, books.entry(&new)?);
    if !new.book.repaired || old.fingerprint == new.fingerprint {
        return Err("That is not a repaired copy of the book".into());
    }
    if !new.absolute(&root).is_file() {
        return Err("The repaired copy is no longer in the library".into());
    }
    // An open window would go on saving places of its own.
    if [&old, &new].iter().any(|entry| windows.showing(&entry.absolute(&root), None).is_some()) {
        return Err("Close the book first".into());
    }
    // The other devices delete the old book as soon as they hear of it, so
    // they must be able to get the copy.
    if clouds && !engine.in_clouds().contains(&new.fingerprint) {
        return Err("The clouds don't hold the repaired copy yet".into());
    }
    let mut taken = None;
    store
        .update(|s| taken = take_over(s, &old.fingerprint, history_entry(&new, &root), position, bookmarks, corrections))
        .map_err(|e| e.to_string())?;
    let mut jobs = taken.map_or_else(Vec::new, |p| cloud_position_jobs(&store, &new.fingerprint, &p));
    let (mut gone, mut failed) = (HashSet::new(), Vec::new());
    let fingerprint = old.fingerprint.clone();
    let deleted = delete_entries(&store, &books, &root, vec![old], &mut gone, &mut failed);
    if clouds && gone.contains(&fingerprint) {
        jobs.push(Job::Remove { fingerprint });
    }
    engine.queue(&store, jobs);
    engine.request_corrections();
    let _ = app.emit("library-updated", ());
    deleted?;
    if failed.is_empty() { Ok(()) } else { Err(failed.join("\n")) }
}

/// Gives a book's position, bookmarks, corrections, catalog name and place in the history to
/// the copy that replaces it. A copy that was read already (not just opened) keeps its
/// own position. Returns the position it took, which stays as old as it was,
/// so Continue reading keeps its order.
fn take_over(
    s: &mut Kept,
    old: &str,
    new: RecentBook,
    position: Option<Position>,
    bookmarks: Vec<Value>,
    corrections: Vec<Correction>,
) -> Option<Position> {
    let fingerprint = new.fingerprint.clone();
    if !bookmarks.is_empty() {
        s.bookmarks.insert(fingerprint.clone(), Value::Array(bookmarks));
    }
    correction_sync::take_over(s, &fingerprint, corrections);
    if let Some(name) = s.book_names.get(old).cloned() {
        s.book_names.entry(fingerprint.clone()).or_insert(name);
    }
    let known = s.in_history(&fingerprint);
    if let Some(book) = s.recent.iter_mut().find(|r| r.fingerprint == old).filter(|_| !known) {
        *book = RecentBook { opened: book.opened, ..new };
    }
    let read = s.positions.get(&fingerprint).is_some_and(|p| p.fraction > 0.0);
    let position = position.filter(|_| !read)?;
    s.positions.insert(fingerprint, position.clone());
    Some(position)
}

#[derive(Serialize, Default)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Added {
    /// Where the book is now, inside the library.
    pub(crate) path: String,
    /// The library already held this book, so nothing was copied or moved.
    existed: bool,
    /// Moved, but the original (a phone's document) couldn't be deleted.
    original_kept: bool,
}

#[derive(Deserialize, Clone, Copy)]
#[serde(rename_all = "camelCase")]
pub(crate) enum AddMode {
    Move,
    Copy,
}

/// Copies or moves the window's book into the library under the naming
/// template; the window then shows the library copy. If the library already
/// holds the same book (under any name), nothing is copied or moved and the
/// window switches to that copy.
#[tauri::command(async)]
pub(crate) fn add_to_library(
    window: Window,
    windows: State<ReaderWindows>,
    store: State<Store>,
    books: State<LibraryBooks>,
    originals: State<Originals>,
    mode: AddMode,
) -> CmdResult<Added> {
    let source = saving_window(&windows, &window)?;
    // A phone's book from outside is the app's own copy: it moves in, and
    // Move then deletes the document it came from.
    let original = originals.0.lock().unwrap().remove(&source);
    let placed = put_in_library(&store, &books, &source, if original.is_some() { AddMode::Move } else { mode })?;
    let mut added = placed.added;
    if let (Some(original), AddMode::Move, false) = (original, mode, added.existed) {
        added.original_kept = !Active::delete_original(&original);
    }
    let target = library::join(&library_root(&store)?, &added.path);
    windows.set_path(window.label(), target.clone());
    repath_recent(&store, &[(placed.fingerprint, target)])?;
    let _ = window.emit("library-updated", ());
    Ok(added)
}

/// A book moved or copied into the library, with its fingerprint.
pub(crate) struct Placed {
    pub(crate) added: Added,
    pub(crate) fingerprint: String,
}

/// Moves or copies the book file `source` into the library under the naming
/// template. If the library already holds the same book (under any name),
/// nothing is moved or copied.
pub(crate) fn put_in_library(store: &Store, books: &LibraryBooks, source: &Path, mode: AddMode) -> CmdResult<Placed> {
    let root = library_root(store)?;
    let err = |e: std::io::Error| format!("{}: {e}", paths::file_name(source));
    let reader = formats::of(source).ok_or("Not a book file")?;
    store.read(|s| formats::check(s, reader))?;
    let (fingerprint, meta) = library::read_book(source).map_err(err)?;
    let known = books.duplicate(store, &root, &fingerprint).map(naming::Placement::Exists);
    let placement = match known {
        Some(found) => found,
        None => {
            let wanted = naming::template_path(&meta.book, reader.extension_for(&paths::file_name(source)).unwrap_or("epub"));
            naming::place(&root, &wanted, &fingerprint, &Default::default()).map_err(err)?
        }
    };
    let added = match placement {
        naming::Placement::Free(rel) => {
            let target = library::join(&root, &rel);
            match mode {
                AddMode::Move => naming::move_file(source, &target),
                AddMode::Copy => naming::copy_file(source, &target),
            }
            .map_err(err)?;
            Added { path: rel, ..Default::default() }
        }
        naming::Placement::Exists(rel) => Added { path: rel, existed: true, ..Default::default() },
    };
    Ok(Placed { added, fingerprint })
}

/// Points recent-list entries at the books' new places (by fingerprint), in one write.
fn repath_recent(store: &Store, moves: &[(String, PathBuf)]) -> CmdResult<()> {
    store
        .update(|s| {
            for (fingerprint, path) in moves {
                s.recent.iter_mut().filter(|r| &r.fingerprint == fingerprint).for_each(|r| r.path = path.clone());
            }
        })
        .map_err(|e| e.to_string())
}

#[derive(Serialize)]
pub(crate) struct Rename {
    from: String,
    to: String,
}

/// The renames that would make the last scan's books follow the naming template.
#[tauri::command(async)]
pub(crate) fn organize_preview(store: State<Store>, books: State<LibraryBooks>) -> CmdResult<Vec<Rename>> {
    store.read(|s| modules::require(s, crate::modules::id::ORGANIZE))?;
    let root = library_root(&store)?;
    let plan = library::organize_plan(&root, &books.snapshot(&store, &root)).map_err(|e| e.to_string())?;
    Ok(plan.into_iter().map(|(entry, to)| Rename { from: entry.path, to }).collect())
}

/// Applies the plan (recomputed here, so the frontend can't name arbitrary
/// files). Returns how many books were renamed.
#[tauri::command(async)]
pub(crate) fn organize_apply(app: AppHandle, store: State<Store>, books: State<LibraryBooks>, windows: State<ReaderWindows>) -> CmdResult<usize> {
    store.read(|s| modules::require(s, crate::modules::id::ORGANIZE))?;
    let root = library_root(&store)?;
    let plan = library::organize_plan(&root, &books.snapshot(&store, &root)).map_err(|e| e.to_string())?;
    let mut moved = Vec::new();
    let result = plan.iter().try_for_each(|(entry, to)| {
        let from = entry.absolute(&root);
        let target = library::join(&root, to);
        naming::move_file(&from, &target).map_err(|e| format!("{}: {e}", entry.path))?;
        if let Some(dir) = from.parent() {
            naming::remove_empty_dirs(&root, dir.to_path_buf());
        }
        windows.repath(&from, &target);
        moved.push((entry.fingerprint.clone(), target));
        Ok::<_, String>(())
    });
    // Books moved before a failure are recorded too.
    repath_recent(&store, &moved)?;
    let _ = app.emit("library-updated", ());
    result.map(|()| moved.len())
}
