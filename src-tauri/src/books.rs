//! The books around the reader: the window's book, positions, the recent list.

use crate::cli::Launch;
use crate::clock::now_ms;
use crate::fingerprint;
use crate::formats;
use crate::library_cmds::{library_root, LibraryBooks};
use crate::modules;
use crate::paths;
use crate::library::Entry;
use crate::metadata::Author;
use crate::store::{Correction, Position, RecentBook, Store, RECENT_LIMIT};
use crate::sync_cmds::SyncEngine;
use crate::windows::{show_book, ReaderWindows};
use crate::CmdResult;
use serde::Serialize;
use serde_json::{Map, Value};
use std::path::Path;
use tauri::{Emitter, Manager, State, Window, ipc::Response};

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct BookInfo {
    file_name: String,
    fingerprint: String,
    position: Option<Position>,
    no_save: bool,
    offer: Option<Offer>,
}

/// What the bar under a book offers.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) enum Offer {
    /// The book lies outside the library: copy or move it in.
    Add,
    /// No library folder has been chosen yet (the app was first started on a book).
    Setup,
}

#[tauri::command(async)]
pub(crate) fn current_book(window: Window, windows: State<ReaderWindows>, store: State<Store>) -> CmdResult<Option<BookInfo>> {
    let Launch { file: Some(path), no_save, .. } = windows.get(window.label()) else {
        return Ok(None);
    };
    // "From the beginning" in the library: this time without the saved position.
    let from_start = windows.take_from_start(window.label());
    let file_name = paths::file_name(&path);
    let fingerprint = fingerprint::fingerprint(&path).map_err(|e| format!("{file_name}: {e}"))?;
    let (position, offer) = store.read(|s| {
        let offer = match s.library.as_deref() {
            _ if no_save => None,
            None => Some(Offer::Setup),
            Some(root) if !paths::is_inside(root, &path) && !s.declined.contains(&fingerprint) => Some(Offer::Add),
            Some(_) => None,
        };
        (s.positions.get(&fingerprint).cloned().filter(|_| !from_start), offer)
    });
    Ok(Some(BookInfo { file_name, fingerprint, position, no_save, offer }))
}

#[tauri::command(async)]
pub(crate) fn read_book(window: Window, windows: State<ReaderWindows>, store: State<Store>) -> CmdResult<Response> {
    // The backstop for every way to open a book: a disabled format refuses here.
    let path = windows.path_of(window.label())?;
    if let Some(reader) = formats::of(&path) {
        store.read(|s| formats::check(s, reader))?;
    }
    std::fs::read(path).map(Response::new).map_err(|e| e.to_string())
}

/// Takes the fingerprint from the frontend so a position that is still
/// pending when another book replaces it is saved under the right book.
#[tauri::command(async)]
pub(crate) fn save_position(store: State<Store>, fingerprint: String, mut position: Position) -> CmdResult<()> {
    store
        .update(|s| {
            // The time says when the reader moved there (sync compares it), so
            // saving the same place again (a reflow) keeps it, and keeps the
            // device that saved it; a new place is this device's own.
            (position.time, position.by) = match s.positions.get(&fingerprint) {
                Some(old) if old.cfi == position.cfi => (old.time, old.by.clone()),
                _ => (now_ms(), None),
            };
            s.positions.insert(fingerprint, position);
        })
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub(crate) fn get_settings(store: State<Store>) -> Map<String, Value> {
    store.read(|s| s.settings.clone())
}

/// Merges changed settings (so windows never overwrite each other's changes)
/// and passes them on to the other windows. A `disabledModules` entry is
/// checked first: unknown and mandatory modules refuse with a sentence.
#[tauri::command(async)]
pub(crate) fn update_settings(window: Window, store: State<Store>, engine: State<SyncEngine>, changes: Map<String, Value>) -> CmdResult<()> {
    if let Some(value) = changes.get("disabledModules") {
        let next: Option<std::collections::BTreeSet<String>> =
            value.as_array().and_then(|items| items.iter().map(|item| item.as_str().map(str::to_owned)).collect());
        let Some(next) = next else {
            return Err("\"disabledModules\" must be a list of module names.".into());
        };
        modules::check_turning_off(&next)?;
    }
    store.update(|s| s.settings.extend(changes.clone())).map_err(|e| e.to_string())?;
    // Catalogs or a cloud may have been turned on: the other devices' catalogs come now.
    if changes.contains_key("disabledModules") {
        engine.request_catalogs();
    }
    for label in window.app_handle().webview_windows().into_keys().filter(|l| l != window.label()) {
        let _ = window.emit_to(&label, "settings-changed", &changes);
    }
    Ok(())
}

/// Adds the window's book to the recent list, with the title and author the
/// frontend read from it.
#[tauri::command(async)]
pub(crate) fn remember_book(
    window: Window,
    windows: State<ReaderWindows>,
    store: State<Store>,
    fingerprint: String,
    title: String,
    author: String,
) -> CmdResult<()> {
    let Launch { file: Some(path), no_save: false, .. } = windows.get(window.label()) else {
        return Ok(());
    };
    // Reopening the latest book (or reloading it) changes nothing: skip the write.
    if store.read(|s| s.recent.first().is_some_and(|r| r.fingerprint == fingerprint && r.path == path)) {
        return Ok(());
    }
    let book = RecentBook { path, title, author, fingerprint, opened: now_ms() };
    store.update(|s| s.remember(book)).map_err(|e| e.to_string())
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct RecentView {
    /// Identifies the entry (the book's fingerprint), so a click still finds
    /// the right book after the list changed in another window.
    key: String,
    title: String,
    author: String,
    file_name: String,
    /// Share read, if a position is saved.
    fraction: Option<f64>,
    /// False when the file has been moved or deleted.
    exists: bool,
    /// The library's key for the same book (by content), when it has a cover there.
    cover_key: Option<String>,
    /// The file's format label (`EPUB`, `PDF`, …); empty for a file the reader does not open.
    format: String,
}

#[tauri::command(async)]
pub(crate) fn recent_books(store: State<Store>, library: State<LibraryBooks>) -> Vec<RecentView> {
    // Books read on other devices meanwhile join the history first.
    let _ = follow_reading(&store, &library);
    let books = store.read(|s| {
        let fraction = |r: &RecentBook| s.positions.get(&r.fingerprint).map(|p| p.fraction);
        s.recent.iter().map(|r| (r.clone(), fraction(r))).collect::<Vec<_>>()
    });
    // The library's covers, by the books' content (a history entry may lie anywhere):
    // from the scan, or from the disk cache before the first scan in the run.
    let covers = library_root(&store).map(|root| library.covers(&store, &root)).unwrap_or_default();
    // `exists` trusts the last scan; anything else is checked on disk, outside
    // the store lock: a slow drive shouldn't hold up other windows.
    books
        .into_iter()
        .map(|(r, fraction)| RecentView {
            file_name: paths::file_name(&r.path),
            exists: library.is_present(&r.fingerprint, &r.path) || r.path.is_file(),
            cover_key: covers.get(&r.fingerprint).cloned(),
            format: formats::of(&r.path).map(|reader| reader.label().to_string()).unwrap_or_default(),
            key: r.fingerprint,
            title: r.title,
            author: r.author,
            fraction,
        })
        .collect()
}

/// Continue reading follows the reader across devices: library books whose
/// newest position came from another device join this device's history at
/// that position's time, books read to the end there leave it, and the
/// history goes in reading order (a position saved here since counts too).
/// A book read elsewhere before the history was last cleared here doesn't
/// join, and neither does one this library lacks (deleted here, or still to
/// arrive).
fn follow_reading(store: &Store, library: &LibraryBooks) -> CmdResult<()> {
    let root = library_root(store).ok();
    let shelf = root.as_ref().map(|root| library.fingerprints(store, root)).unwrap_or_default();
    let mut elsewhere: Vec<(String, u64)> = store.read(|s| {
        s.positions
            .iter()
            .filter(|(fingerprint, p)| {
                p.by.is_some()
                    && !p.finished()
                    && p.time > s.recent_cleared
                    && shelf.contains(*fingerprint)
                    && !s.removed_here.contains(*fingerprint)
                    && !s.in_history(fingerprint)
            })
            .map(|(fingerprint, p)| (fingerprint.clone(), p.time))
            .collect()
    });
    // Only the newest can make the list.
    elsewhere.sort_by_key(|(_, time)| std::cmp::Reverse(*time));
    let joining: Vec<RecentBook> = root
        .map(|root| library.entries_of(store, &root, elsewhere.into_iter().take(RECENT_LIMIT).map(|(f, _)| f)).iter().map(|e| history_entry(e, &root)).collect())
        .unwrap_or_default();
    // Under the store's lock: another window may remember a book meanwhile.
    store
        .update_if(|s| {
            let finished_elsewhere = |r: &RecentBook| s.positions.get(&r.fingerprint).is_some_and(|p| p.by.is_some() && p.finished());
            let mut all: Vec<RecentBook> = s.recent.iter().filter(|r| !finished_elsewhere(r)).cloned().collect();
            all.extend(joining.into_iter().filter(|b| !s.in_history(&b.fingerprint)));
            let merged = s.in_reading_order(all, |fingerprint| shelf.contains(fingerprint));
            let changed = merged != s.recent;
            s.recent = merged;
            changed
        })
        .map_err(|e| e.to_string())
}

/// A library book as the history keeps it, when it joins from another device.
pub(crate) fn history_entry(entry: &Entry, root: &Path) -> RecentBook {
    RecentBook {
        path: entry.absolute(root),
        title: entry.book.title.clone(),
        author: entry.book.authors.iter().map(Author::display).collect::<Vec<_>>().join(", "),
        fingerprint: entry.fingerprint.clone(),
        opened: 0,
    }
}

/// Opens a recent book in this window. Books are picked by their key, so the
/// frontend still never supplies a path.
#[tauri::command(async)]
pub(crate) fn open_recent(window: Window, store: State<Store>, key: String) -> CmdResult<()> {
    let path = store.read(|s| s.recent_path(&key)).ok_or("That book is no longer in the recent list")?;
    if let Some(reader) = formats::of(&path) {
        store.read(|s| formats::check(s, reader))?;
    }
    show_book(&window, path, false);
    Ok(())
}

#[tauri::command(async)]
pub(crate) fn forget_recent(store: State<Store>, key: String) -> CmdResult<()> {
    store.update(|s| s.recent.retain(|r| r.fingerprint != key)).map_err(|e| e.to_string())
}

/// Forgets the recent books list. Reading positions are kept, so reopened
/// books resume; books read on other devices before now don't come back.
#[tauri::command(async)]
pub(crate) fn clear_recent(store: State<Store>) -> CmdResult<()> {
    store
        .update(|s| {
            s.recent.clear();
            s.recent_cleared = now_ms();
        })
        .map_err(|e| e.to_string())
}

#[tauri::command(async)]
pub(crate) fn get_bookmarks(store: State<Store>, fingerprint: String) -> Value {
    store.read(|s| s.bookmarks.get(&fingerprint).cloned().unwrap_or_else(|| Value::Array(vec![])))
}

/// Replaces a book's bookmarks (an empty list forgets the book). Bookmarks
/// are keyed by fingerprint, so unlike positions they need no window;
/// `--no-save` is enforced by the frontend, which never sends them.
#[tauri::command(async)]
pub(crate) fn set_bookmarks(store: State<Store>, fingerprint: String, bookmarks: Value) -> CmdResult<()> {
    store
        .update(|s| match bookmarks.as_array() {
            Some(list) if !list.is_empty() => {
                s.bookmarks.insert(fingerprint, bookmarks);
            }
            _ => {
                s.bookmarks.remove(&fingerprint);
            }
        })
        .map_err(|e| e.to_string())
}

/// What the reader noted to correct in a book's text.
#[tauri::command(async)]
pub(crate) fn get_corrections(store: State<Store>, fingerprint: String) -> Vec<Correction> {
    store.read(|s| s.corrections.get(&fingerprint).cloned().unwrap_or_default())
}

/// Keeps a correction, in place of the one with its id if there is one, and
/// returns the book's corrections. (`--no-save` windows never send any.)
#[tauri::command(async)]
pub(crate) fn save_correction(store: State<Store>, fingerprint: String, correction: Correction) -> CmdResult<Vec<Correction>> {
    change_corrections(&store, &fingerprint, |list| put_correction(list, correction))
}

/// Puts a correction in a book's list, as changed now, in place of the one with its id.
fn put_correction(list: &mut Vec<Correction>, correction: Correction) {
    let correction = Correction { changed: now_ms(), ..correction };
    match list.iter_mut().find(|c| c.id == correction.id) {
        Some(known) => *known = correction,
        None => list.push(correction),
    }
}

/// Forgets a correction, and returns the ones the book has left.
#[tauri::command(async)]
pub(crate) fn delete_correction(store: State<Store>, fingerprint: String, id: String) -> CmdResult<Vec<Correction>> {
    change_corrections(&store, &fingerprint, |list| list.retain(|c| c.id != id))
}

/// Changes a book's corrections and returns them; a book left with none is forgotten.
fn change_corrections(store: &Store, fingerprint: &str, change: impl FnOnce(&mut Vec<Correction>)) -> CmdResult<Vec<Correction>> {
    let mut now = Vec::new();
    store
        .update(|s| {
            let mut list = s.corrections.remove(fingerprint).unwrap_or_default();
            change(&mut list);
            now = list.clone();
            if !list.is_empty() {
                s.corrections.insert(fingerprint.into(), list);
            }
        })
        .map_err(|e| e.to_string())?;
    Ok(now)
}

/// "Never for this file": stops offering this book for the library.
#[tauri::command(async)]
pub(crate) fn decline_library(store: State<Store>, fingerprint: String) -> CmdResult<()> {
    store
        .update(|s| {
            s.declined.insert(fingerprint);
        })
        .map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::{change_corrections, follow_reading, put_correction};
    use crate::library_cmds::LibraryBooks;
    use crate::store::{Correction, Position, RecentBook, Store, Writer};
    use std::path::PathBuf;

    /// A library of books named by their fingerprints, and a store that knows it.
    fn library(names: &[&str]) -> (tempfile::TempDir, Store, LibraryBooks) {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("lib");
        let entries = names
            .iter()
            .map(|name| crate::library::Entry {
                path: format!("{name}.epub"),
                size: 1,
                modified: 0,
                fingerprint: name.to_string(),
                book: crate::metadata::Book { title: name.to_string(), authors: Vec::new(), series: None, series_index: None, language: None, annotation: None, repaired: false },
                cover: None,
                added: 0,
            })
            .collect();
        let store = Store::load(dir.path().join("breader.json"));
        store.update(|s| s.library = Some(root.clone())).unwrap();
        let books = LibraryBooks::default();
        books.replace(entries, &root);
        (dir, store, books)
    }

    /// A position at `fraction`, saved at `time`, here or on another device.
    fn read(fraction: f64, time: u64, elsewhere: bool) -> Position {
        let by = elsewhere.then(|| Writer { device: "phone".into(), device_id: "p".into() });
        Position { cfi: String::new(), fraction, time, by }
    }

    #[test]
    fn books_read_on_another_device_join_continue_reading_in_order() {
        let (_dir, store, books) = library(&["here", "there", "finished", "older"]);
        store
            .update(|s| {
                s.recent = vec![RecentBook { path: PathBuf::from("here.epub"), title: "here".into(), author: String::new(), fingerprint: "here".into(), opened: 3_000 }];
                s.positions.insert("here".into(), read(0.2, 2_000, false));
                s.positions.insert("there".into(), read(0.4, 5_000, true));
                s.positions.insert("finished".into(), read(0.99, 6_000, true));
                s.positions.insert("older".into(), read(0.1, 1_000, true));
                // Read elsewhere, but this library lacks it.
                s.positions.insert("missing".into(), read(0.5, 7_000, true));
            })
            .unwrap();
        follow_reading(&store, &books).unwrap();
        let order: Vec<String> = store.read(|s| s.recent.iter().map(|r| r.fingerprint.clone()).collect());
        assert_eq!(order, ["there", "here", "older"]);
        // Cleared since: what was read elsewhere before stays out.
        store
            .update(|s| {
                s.recent.clear();
                s.recent_cleared = 4_000;
            })
            .unwrap();
        follow_reading(&store, &books).unwrap();
        assert_eq!(store.read(|s| s.recent.iter().map(|r| r.fingerprint.clone()).collect::<Vec<_>>()), ["there"]);
        // Finished on the other device: it leaves the history here too.
        store.update(|s| { s.positions.insert("there".into(), read(1.0, 8_000, true)); }).unwrap();
        follow_reading(&store, &books).unwrap();
        assert!(store.read(|s| s.recent.is_empty()));
    }

    #[test]
    fn a_book_deleted_here_never_rejoins_from_another_device() {
        let (_dir, store, books) = library(&["kept", "deleted", "gone"]);
        store
            .update(|s| {
                s.positions.insert("kept".into(), read(0.4, 5_000, true));
                s.positions.insert("deleted".into(), read(0.4, 6_000, true));
                s.positions.insert("gone".into(), read(0.4, 7_000, true));
                s.removed_here.insert("deleted".into());
            })
            .unwrap();
        // Its file went since the scan: the scan forgets it, the disk cache doesn't.
        books.forget("gone.epub");
        follow_reading(&store, &books).unwrap();
        assert_eq!(store.read(|s| s.recent.iter().map(|r| r.fingerprint.clone()).collect::<Vec<_>>()), ["kept"]);
    }

    #[test]
    fn corrections_are_kept_changed_and_forgotten_one_by_one() {
        let (_dir, store, _books) = library(&["book"]);
        let correction = |id: &str, fix: &str| Correction { id: id.into(), fix: fix.into(), ..Default::default() };
        let save = |c: Correction| change_corrections(&store, "book", |list| put_correction(list, c)).unwrap();
        save(correction("a", "one"));
        assert_eq!(save(correction("b", "two")).len(), 2);
        let now = save(correction("a", "three"));
        assert_eq!(now.iter().map(|c| (c.id.as_str(), c.fix.as_str())).collect::<Vec<_>>(), [("a", "three"), ("b", "two")]);
        assert!(now[0].changed > 0);
        for id in ["a", "b"] {
            change_corrections(&store, "book", |list| list.retain(|c| c.id != id)).unwrap();
        }
        assert!(store.read(|s| s.corrections.is_empty()), "a book without any leaves nothing behind");
    }
}
