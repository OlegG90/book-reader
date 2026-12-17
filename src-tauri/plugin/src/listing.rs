//! The library as a list for other programs (`--print-library`). It only reads
//! what the app keeps, so it works while the app runs too.

use crate::library::{Cache, Entry};
use crate::library_cmds::CACHE_DIR;
use crate::metadata::Author;
use crate::store::State;
use serde::Serialize;
use std::path::{Path, PathBuf};

/// The library as the app last scanned it.
#[derive(Debug, Serialize)]
pub struct Listing {
    /// The library folder; `None` until one is chosen.
    pub folder: Option<PathBuf>,
    pub books: Vec<ListedBook>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ListedBook {
    title: String,
    /// "First Last".
    authors: Vec<String>,
    series: Option<String>,
    /// As written in the book ("3", "2.5").
    series_index: Option<String>,
    /// The ISO language code the file states.
    language: Option<String>,
    /// "EPUB", "FB2", "PDF".
    format: &'static str,
    path: PathBuf,
    size: u64,
    /// When the book came into the library (ms since the Unix epoch).
    added: u64,
    /// Share read, 0 to 1; `None` for a book not started.
    fraction: Option<f64>,
    finished: bool,
    /// When it was last read, on any synced device (ms).
    last_read: Option<u64>,
}

impl Listing {
    /// Reads the library kept beside the state file `state_file`. Books whose
    /// file is gone are left out; ones the app hasn't scanned yet are too.
    pub fn read(state_file: &Path) -> Result<Self, String> {
        let state: State = match std::fs::read(state_file) {
            Ok(bytes) => serde_json::from_slice(&bytes).map_err(|e| format!("{}: {e}", state_file.display()))?,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => State::default(),
            Err(e) => return Err(format!("{}: {e}", state_file.display())),
        };
        let Some(root) = state.library.clone() else { return Ok(Listing { folder: None, books: Vec::new() }) };
        let cache = Cache::new(state_file.with_file_name(CACHE_DIR));
        let books = cache.load(&root).into_iter().filter_map(|entry| listed(&state, &root, entry)).collect();
        Ok(Listing { folder: Some(root), books })
    }

    /// One line per book: its authors, title and file.
    pub fn text(&self) -> String {
        let line = |b: &ListedBook| format!("{} - {}\t{}", b.authors.join(", "), b.title, b.path.display());
        self.books.iter().map(line).collect::<Vec<_>>().join("\n")
    }

    /// The whole listing as JSON.
    pub fn json(&self) -> String {
        serde_json::to_string_pretty(self).expect("a listing is plain data")
    }
}

fn listed(state: &State, root: &Path, entry: Entry) -> Option<ListedBook> {
    let path = entry.absolute(root);
    if !path.is_file() {
        return None;
    }
    let format = entry.reader()?.label();
    let position = state.positions.get(&entry.fingerprint);
    Some(ListedBook {
        authors: entry.book.authors.iter().map(Author::display).collect(),
        format,
        path,
        size: entry.size,
        added: entry.added,
        title: entry.book.title,
        series: entry.book.series,
        series_index: entry.book.series_index,
        language: entry.book.language,
        fraction: position.map(|p| p.fraction),
        finished: position.is_some_and(|p| p.finished()),
        last_read: position.map(|p| p.time).filter(|&time| time > 0),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::library;
    use crate::store::{Position, Store};

    #[test]
    fn lists_the_scanned_books_with_their_progress() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("lib");
        std::fs::create_dir(&root).unwrap();
        let samples = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../samples");
        for name in ["alice-in-wonderland.epub", "sample-utf8.fb2.zip"] {
            std::fs::copy(samples.join(name), root.join(name)).unwrap();
        }
        let state_file = dir.path().join("breader.json");
        assert!(Listing::read(&state_file).unwrap().books.is_empty());

        let books = library::scan(&root, &Cache::new(dir.path().join(CACHE_DIR)), &mut |_| ()).unwrap();
        let store = Store::load(state_file.clone());
        let position = Position { cfi: String::new(), fraction: 0.99, time: 5, by: None };
        store
            .update(|s| {
                s.library = Some(root.clone());
                s.positions.insert(books[0].fingerprint.clone(), position);
            })
            .unwrap();
        std::fs::remove_file(root.join("sample-utf8.fb2.zip")).unwrap();

        let listing = Listing::read(&state_file).unwrap();
        let json: serde_json::Value = serde_json::from_str(&listing.json()).unwrap();
        assert_eq!(json["books"].as_array().unwrap().len(), 1);
        let book = &json["books"][0];
        assert_eq!((&book["title"], &book["format"]), (&"Alice's Adventures in Wonderland".into(), &"EPUB".into()));
        assert_eq!((&book["finished"], &book["lastRead"]), (&true.into(), &5.into()));
        assert!(listing.text().starts_with("Lewis Carroll - Alice's Adventures in Wonderland\t"));
    }
}
