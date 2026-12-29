use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};

/// Everything the app remembers between runs, kept in one JSON file.
#[derive(Debug, Default, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct State {
    /// Owned by the frontend; the backend stores it as-is.
    pub settings: Map<String, Value>,
    /// Reading positions keyed by book fingerprint.
    pub positions: HashMap<String, Position>,
    pub window: Option<WindowGeometry>,
    /// Recently read books, newest first (see `State::in_reading_order`).
    pub recent: Vec<RecentBook>,
    /// When the history was last cleared (ms): positions from other devices
    /// older than that bring no book back to it.
    pub recent_cleared: u64,
    /// The library folder; `None` until the first-run choice is made.
    pub library: Option<PathBuf>,
    /// Fingerprints of books the reader never wants offered for the library.
    pub declined: BTreeSet<String>,
    /// Bookmarks keyed by book fingerprint; owned by the frontend like settings.
    pub bookmarks: HashMap<String, Value>,
    /// What the reader noted to correct in books' text, by book fingerprint.
    pub corrections: HashMap<String, Vec<Correction>>,
    /// Corrections removed on any device, as `<fingerprint>/<id>`, and when
    /// (ms): another device's older record of one doesn't bring it back.
    pub removed_corrections: BTreeMap<String, u64>,
    /// OPDS catalogs (their passwords are in the OS credential store).
    pub sources: Vec<crate::catalog::Source>,
    /// Catalogs removed on any device, by id, and when (ms): another device's
    /// list still holding one doesn't bring it back.
    pub removed_sources: BTreeMap<String, u64>,
    /// Ids of catalogs that turned out to be the same as another one (added by
    /// hand on two devices), and the id both go on under.
    pub joined_sources: BTreeMap<String, String>,
    /// Which catalog a book came from: fingerprint to the source's name at
    /// download time, for the book details.
    pub book_sources: HashMap<String, String>,
    /// What catalogs said about books: fingerprint to the feed's summary at
    /// download time, shown when the file itself carries no annotation.
    pub book_blurbs: HashMap<String, String>,
    /// What catalogs call books, by fingerprint, at download time: a catalog's
    /// title may differ from the one in the file. KOSync goes by the catalog's,
    /// and the catalogs' *In library* tag by either.
    pub book_names: HashMap<String, BookName>,
    /// This install's id for progress sync, so its own positions on the
    /// server can be told from another device's.
    pub device_id: String,
    /// Sync work still owed to the transports (see sync_cmds::engine); kept
    /// here so it survives a restart.
    #[serde(deserialize_with = "lenient_outbox")]
    pub outbox: Vec<Pending>,
    /// Books deleted from this device's library that the clouds still hold:
    /// not downloaded again here, and listed under Removed books until they
    /// are removed from the clouds too (or come back).
    pub removed_here: BTreeSet<String>,
    /// The library folder and when this device first scanned it (ms): books
    /// found then count as arriving then, whatever their file dates say.
    pub library_since: Option<(PathBuf, u64)>,
    /// The sync stores set up on this device besides the clouds: a WebDAV
    /// server and a folder (the WebDAV password is in the OS credential store).
    pub sync_stores: SyncStores,
    /// The Python the reader picked to run the tools with; without one the app looks for it.
    pub python: Option<PathBuf>,
}

/// A slip in a book's text and how it should read. The file stays as it is;
/// the page finds the place and draws a line under it.
#[derive(Debug, Default, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Correction {
    pub id: String,
    /// The place of the wrong text, as a range.
    pub cfi: String,
    pub fraction: f64,
    pub chapter: String,
    /// The wrong text, and what should stand there (nothing takes it out).
    pub text: String,
    pub fix: String,
    /// The text right around it, to know the place by.
    pub before: String,
    pub after: String,
    /// When it was last changed (ms).
    pub changed: u64,
    /// The device that changed it, when it wasn't this one.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub by: String,
}

/// The WebDAV server and the folder sync runs through, when set up.
#[derive(Debug, Default, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct SyncStores {
    pub webdav: Option<WebDavSetup>,
    pub folder: Option<PathBuf>,
}

/// A WebDAV server's address and user name.
#[derive(Debug, Default, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct WebDavSetup {
    pub address: String,
    pub user: String,
}

/// Reads the outbox, skipping entries this build doesn't know (a job kind
/// from a newer version), so they never cost the rest of the config.
fn lenient_outbox<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Vec<Pending>, D::Error> {
    let raw = Vec::<Value>::deserialize(d)?;
    Ok(raw.into_iter().filter_map(|v| serde_json::from_value(v).ok()).collect())
}

/// One piece of sync work the engine still owes.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum Job {
    /// Send a book's position through one transport.
    #[serde(rename_all = "camelCase")]
    Position { transport: String, fingerprint: String, document: String, cfi: String, fraction: f64 },
    /// Upload a library book's file to the clouds that lack it.
    Upload { fingerprint: String },
    /// Download a cloud book the library lacks.
    Download { fingerprint: String },
    /// Remove a book from every cloud, for every device.
    Remove { fingerprint: String },
}

/// A job in the outbox with its retry state.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Pending {
    pub job: Job,
    /// Failed tries so far; sets how long the next one waits.
    #[serde(default)]
    pub attempts: u32,
    /// Not tried before this time (ms since the Unix epoch).
    #[serde(default)]
    pub not_before: u64,
    /// The last try found the cloud full: the book doesn't fit (yet).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub no_room: bool,
}

/// How many books the start screen lists.
pub const RECENT_LIMIT: usize = 10;

/// A book read this far counts as finished (books often end in notes); the
/// frontend's `FINISHED_AT` is the same.
pub const FINISHED_AT: f64 = 0.98;

/// A book's title and authors, as a catalog lists them.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BookName {
    pub title: String,
    pub authors: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RecentBook {
    pub path: PathBuf,
    pub title: String,
    pub author: String,
    /// Links the entry to its saved position (for "% read").
    pub fingerprint: String,
    /// When it was opened here (ms); 0 for a book that joined from another
    /// device, and for entries older than this field.
    #[serde(default)]
    pub opened: u64,
}

impl State {
    /// The addresses of the servers the app reaches by itself: the catalogs
    /// (and their KOSync) and the WebDAV server.
    pub fn server_urls(&self) -> impl Iterator<Item = &str> {
        let webdav = self.sync_stores.webdav.iter().map(|w| w.address.as_str());
        self.sources.iter().map(|source| source.url.as_str()).chain(webdav)
    }

    /// When a history book was last read, or opened here if that came later:
    /// a library book by its newest position, wherever it was saved; a book
    /// from outside the library by this device's own reading only.
    pub fn read_at(&self, book: &RecentBook, in_library: bool) -> u64 {
        let position = self.positions.get(&book.fingerprint).filter(|p| in_library || p.by.is_none());
        position.map_or(0, |p| p.time).max(book.opened)
    }

    /// History books in reading order, newest first, so every device lists
    /// the same books the same way; as many as the history keeps.
    /// `in_library` tells the library's books by fingerprint.
    pub fn in_reading_order(&self, mut books: Vec<RecentBook>, in_library: impl Fn(&str) -> bool) -> Vec<RecentBook> {
        books.sort_by_cached_key(|book| std::cmp::Reverse(self.read_at(book, in_library(&book.fingerprint))));
        books.truncate(RECENT_LIMIT);
        books
    }

    /// Puts a book at the top of the recent list, once (by fingerprint, like
    /// positions), keeping the list short.
    pub fn remember(&mut self, book: RecentBook) {
        self.recent.retain(|r| r.fingerprint != book.fingerprint);
        self.recent.insert(0, book);
        self.recent.truncate(RECENT_LIMIT);
    }

    /// The file the history knows for a book, by fingerprint.
    pub fn recent_path(&self, fingerprint: &str) -> Option<PathBuf> {
        self.recent_book(fingerprint).map(|r| r.path.clone())
    }

    /// The history's entry for a book, by fingerprint.
    pub fn recent_book(&self, fingerprint: &str) -> Option<&RecentBook> {
        self.recent.iter().find(|r| r.fingerprint == fingerprint)
    }

    /// Whether the history holds a book, by fingerprint.
    pub fn in_history(&self, fingerprint: &str) -> bool {
        self.recent.iter().any(|r| r.fingerprint == fingerprint)
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Position {
    pub cfi: String,
    pub fraction: f64,
    /// When it was saved (ms since the Unix epoch), to compare with the
    /// server's; 0 for positions saved before sync existed.
    #[serde(default)]
    pub time: u64,
    /// The device that saved it, when it came from another one through a
    /// cloud; `None` when this device saved it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub by: Option<Writer>,
}

impl Position {
    /// Whether the book was read to the end (see `FINISHED_AT`).
    pub fn finished(&self) -> bool {
        self.fraction >= FINISHED_AT
    }
}

/// Another device that saved a position, so this one passes it on under
/// that device's name instead of claiming it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Writer {
    pub device: String,
    pub device_id: String,
}

/// Window placement in logical pixels.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct WindowGeometry {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
    pub maximized: bool,
}

/// What `Store::on_write_change` keeps: told why writes fail, or `None`
/// once they work again.
type WriteNotice = Box<dyn Fn(Option<&str>) + Send + Sync>;

pub struct Store {
    path: PathBuf,
    state: Mutex<State>,
    /// Why the last write of the state file failed, until one works.
    failure: Mutex<Option<String>>,
    /// Told when writing the state file starts to fail, and when it works again.
    on_change: OnceLock<WriteNotice>,
}

impl Store {
    /// Loads the state file. A missing file gives an empty state; a corrupt
    /// one is moved aside to `<name>.bak` rather than silently overwritten.
    pub fn load(path: PathBuf) -> Self {
        let state = match fs::read_to_string(&path) {
            Ok(text) => serde_json::from_str(&text).unwrap_or_else(|_| {
                let _ = fs::rename(&path, path.with_extension("json.bak"));
                State::default()
            }),
            Err(_) => State::default(),
        };
        Store { path, state: Mutex::new(state), failure: Mutex::new(None), on_change: OnceLock::new() }
    }

    /// Has `notify` told, with the reason, when the state file can no longer
    /// be written (a full disk, a read-only folder), and with `None` when a
    /// write works again: once each way, not on every write. It is told while
    /// the store keeps the failure locked, so it must not ask `write_failure`.
    pub fn on_write_change(&self, notify: impl Fn(Option<&str>) + Send + Sync + 'static) {
        let _ = self.on_change.set(Box::new(notify));
    }

    /// Why the state file can't be written, while it can't: for a window that
    /// started listening after it was said.
    pub fn write_failure(&self) -> Option<String> {
        self.failure.lock().unwrap().clone()
    }

    /// The folder the state file lives in, where caches go too.
    pub fn dir(&self) -> PathBuf {
        self.path.parent().map(Path::to_path_buf).unwrap_or_default()
    }

    pub fn read<R>(&self, f: impl FnOnce(&State) -> R) -> R {
        f(&self.state.lock().unwrap())
    }

    /// Applies a change and writes the whole state to disk.
    pub fn update(&self, f: impl FnOnce(&mut State)) -> io::Result<()> {
        self.update_if(|state| {
            f(state);
            true
        })
    }

    /// Applies a change that may turn out to change nothing, and writes the
    /// state to disk only when it says it did.
    /// A failed write keeps the change in memory, for the next write to save.
    pub fn update_if(&self, f: impl FnOnce(&mut State) -> bool) -> io::Result<()> {
        let mut state = self.state.lock().unwrap();
        if !f(&mut state) {
            return Ok(());
        }
        let written = serde_json::to_vec_pretty(&*state).map_err(io::Error::from).and_then(|bytes| write_atomically(&self.path, &bytes));
        let reason = written.as_ref().err().map(|e| {
            format!("{}: {e}. What changed stays while the app runs and is saved by the next write that works.", self.path.display())
        });
        // Taken before the state's lock is let go, and held while telling, so
        // the turns of two writes are told in the order they were written.
        let mut failure = self.failure.lock().unwrap();
        drop(state);
        // Only a turn is told: from working to failing, or back.
        if failure.is_some() != reason.is_some() {
            if let Some(notify) = self.on_change.get() {
                notify(reason.as_deref());
            }
        }
        *failure = reason;
        written
    }
}

pub fn write_atomically(path: &Path, bytes: &[u8]) -> io::Result<()> {
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir)?;
    }
    let tmp = path.with_extension("json.tmp");
    fs::write(&tmp, bytes)?;
    fs::rename(&tmp, path)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn position(cfi: &str) -> Position {
        Position { cfi: cfi.into(), fraction: 0.5, time: 0, by: None }
    }

    #[test]
    fn missing_file_gives_empty_state() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::load(dir.path().join("breader.json"));
        assert_eq!(store.read(State::clone), State::default());
    }

    #[test]
    fn updates_survive_reload() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("nested").join("breader.json");
        let store = Store::load(path.clone());
        store
            .update(|s| {
                s.positions.insert("book".into(), position("epubcfi(/6/4)"));
            })
            .unwrap();
        let reloaded = Store::load(path);
        assert_eq!(reloaded.read(|s| s.positions["book"].clone()), position("epubcfi(/6/4)"));
    }

    #[test]
    fn writes_turning_to_fail_and_back_are_told_once_each() {
        let dir = tempfile::tempdir().unwrap();
        // A file where the state file's folder should be: writing fails.
        let blocker = dir.path().join("blocked");
        fs::write(&blocker, "").unwrap();
        let store = Store::load(blocker.join("breader.json"));
        let told = std::sync::Arc::new(Mutex::new(Vec::<Option<String>>::new()));
        let sink = told.clone();
        store.on_write_change(move |reason| sink.lock().unwrap().push(reason.map(String::from)));
        let touch = |store: &Store| store.update(|s| s.recent_cleared += 1);

        assert!(touch(&store).is_err());
        assert!(touch(&store).is_err());
        assert_eq!(told.lock().unwrap().len(), 1);
        let reason = told.lock().unwrap()[0].clone().unwrap();
        assert!(reason.contains("breader.json"));
        assert_eq!(store.write_failure(), Some(reason));

        fs::remove_file(&blocker).unwrap();
        touch(&store).unwrap();
        touch(&store).unwrap();
        assert_eq!(store.write_failure(), None);
        assert_eq!(told.lock().unwrap().len(), 2);
        assert_eq!(told.lock().unwrap()[1], None);
        // The change made while failing was kept and is on disk now.
        assert_eq!(Store::load(blocker.join("breader.json")).read(|s| s.recent_cleared), 4);

        fs::remove_dir_all(&blocker).unwrap();
        fs::write(&blocker, "").unwrap();
        assert!(touch(&store).is_err());
        assert_eq!(told.lock().unwrap().len(), 3);
        assert!(told.lock().unwrap()[2].is_some());
    }

    #[test]
    fn recent_list_is_newest_first_without_duplicates() {
        let book = |path: &str| RecentBook {
            path: PathBuf::from(path),
            title: path.into(),
            author: String::new(),
            fingerprint: path.into(),
            opened: 0,
        };
        let mut state = State::default();
        for i in 0..12 {
            state.remember(book(&format!("{i}.epub")));
        }
        state.remember(book("5.epub"));
        let paths: Vec<_> = state.recent.iter().map(|r| r.path.to_string_lossy().into_owned()).collect();
        assert_eq!(paths.len(), RECENT_LIMIT);
        assert_eq!(&paths[..3], ["5.epub", "11.epub", "10.epub"]);
        assert_eq!(paths.iter().filter(|p| *p == "5.epub").count(), 1);
    }

    #[test]
    fn the_history_follows_the_newest_position_wherever_it_was_saved() {
        let book = |name: &str, opened: u64| RecentBook {
            path: PathBuf::from(name),
            title: name.into(),
            author: String::new(),
            fingerprint: name.into(),
            opened,
        };
        let at = |time: u64| Position { cfi: String::new(), fraction: 0.5, time, by: None };
        let mut state = State { recent: vec![book("opened-here", 3_000), book("read-elsewhere", 1_000), book("old", 500)], ..State::default() };
        state.positions.insert("read-elsewhere".into(), at(5_000));
        state.positions.insert("opened-here".into(), at(2_000));
        let order: Vec<_> = state.in_reading_order(state.recent.clone(), |_| true).into_iter().map(|r| r.fingerprint).collect();
        assert_eq!(order, ["read-elsewhere", "opened-here", "old"]);
        // A book from outside the library goes by this device's own time.
        state.positions.get_mut("read-elsewhere").unwrap().by = Some(Writer { device: "phone".into(), device_id: "p".into() });
        let order: Vec<_> = state.in_reading_order(state.recent.clone(), |f| f != "read-elsewhere").into_iter().map(|r| r.fingerprint).collect();
        assert_eq!(order, ["opened-here", "read-elsewhere", "old"]);
    }

    #[test]
    fn corrupt_file_is_backed_up() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("breader.json");
        fs::write(&path, "{ not json").unwrap();
        let store = Store::load(path.clone());
        assert_eq!(store.read(State::clone), State::default());
        assert_eq!(fs::read_to_string(path.with_extension("json.bak")).unwrap(), "{ not json");
    }

    #[test]
    fn disabled_modules_survive_reload_unknown_ids_included() {
        // Unknown ids are refused on write, but tolerated on load: an old
        // or newer config still opens, like with every other setting.
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("breader.json");
        fs::write(&path, r#"{"settings":{"disabledModules":["format:fb2","wizardry:fireball",42]}}"#).unwrap();
        let store = Store::load(path.clone());
        assert_eq!(
            store.read(|s| s.settings["disabledModules"].clone()),
            serde_json::json!(["format:fb2", "wizardry:fireball", 42])
        );
        let reloaded = Store::load(path);
        assert_eq!(reloaded.read(|s| s.settings["disabledModules"].clone()), serde_json::json!(["format:fb2", "wizardry:fireball", 42]));
    }

    #[test]
    fn unknown_and_missing_fields_are_tolerated() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("breader.json");
        fs::write(&path, r#"{"settings":{"flow":"scrolled"},"future":1}"#).unwrap();
        let store = Store::load(path);
        assert_eq!(store.read(|s| s.settings["flow"].clone()), "scrolled");
    }
}
