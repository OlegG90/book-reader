//! Reading progress sync (KOSync): what the server says about a book.

use crate::catalog;
use crate::clock::now_ms;
use crate::cloud::{self, CloudStore, RemoteRecord};
use crate::fingerprint;
use crate::formats;
use crate::kosync;
use crate::library;
use crate::library_cmds::{library_root, LibraryBooks};
use crate::modules;
use crate::naming;
use crate::platform::{Active, Platform};
use crate::store::{self, BookName, Job, Position, Store};
use crate::sync_error::SyncError;
use crate::windows::ReaderWindows;
use crate::CmdResult;
use serde::Serialize;
use std::collections::{BTreeSet, HashMap, HashSet};
use std::path::{Component, Path, PathBuf};
use std::sync::LazyLock;
use tauri::{AppHandle, Emitter, Manager, State, Window};

pub(crate) mod devices;
mod engine;
pub(crate) use engine::{start as start_engine, SyncEngine};

/// The source that syncs progress, if one is set and sync is on: with the
/// module off the sync commands no-op (no network) instead of failing.
fn sync_source(store: &Store) -> Option<catalog::Source> {
    if store.read(|s| modules::is_off(s, modules::id::PROGRESS_SYNC)) {
        return None;
    }
    store.read(|s| s.sources.iter().find(|source| source.sync).cloned())
}

/// What a transport reads a book by: KOSync's document id, the cloud's fingerprint.
struct BookKey<'a> {
    document: &'a str,
    fingerprint: &'a str,
}

/// What a book is called, for KOSync: as the catalog it came from lists it,
/// since the server goes by its library and not by the file; else as the file
/// says, from the library or from the history (a book opened from elsewhere).
fn details_of(store: &Store, books: &LibraryBooks, fingerprint: &str) -> Option<kosync::Details> {
    let wanted = std::iter::once(fingerprint.to_string());
    let entry = library_root(store).ok().and_then(|root| books.entries_of(store, &root, wanted).pop());
    store.read(|s| {
        let (own, path) = match entry {
            Some(entry) => {
                let authors = entry.book.authors.iter().map(|a| a.display()).collect();
                (BookName { title: entry.book.title, authors }, PathBuf::from(entry.path))
            }
            None => {
                let recent = s.recent_book(fingerprint)?;
                (BookName { title: recent.title.clone(), authors: vec![recent.author.clone()] }, recent.path.clone())
            }
        };
        let name = s.book_names.get(fingerprint).unwrap_or(&own);
        kosync::Details::new(&name.title, &name.authors, &path)
    })
}

/// One way to carry positions between devices. KOSync today; a cloud store
/// next. Every transport speaks `Progress` and names itself, so pulling fans
/// out and pushing reports per transport without learning transports.
trait Transport {
    /// "kosync", "dropbox", … — the Modules reason and the frontend's pending set name it.
    fn id(&self) -> &'static str;
    /// False when the transport's module is off.
    fn enabled(&self, state: &store::State) -> bool;
    /// The newest remote position for the book, if any.
    fn pull(&self, store: &Store, book: &BookKey) -> Result<Option<kosync::Progress>, SyncError>;
    /// Sends the position; a cloud without a login answers `NotConnected`.
    /// `books` is for a transport that also says what the book is called.
    fn push(&self, store: &Store, books: &LibraryBooks, book: &BookKey, cfi: &str, fraction: f64) -> Result<(), SyncError>;
    /// The cloud's whole positions file, for the startup pull; transports
    /// without one (KOSync) have nothing to fetch in bulk.
    fn remote(&self, _store: &Store) -> Option<HashMap<String, RemoteRecord>> {
        None
    }
    /// Whether the transport can reach its store: a cloud needs a login (a
    /// refresh token is kept); KOSync needs nothing more than being enabled.
    /// Asked before book work, so no file is read and hashed for nothing;
    /// positions learn it from the `NotConnected` answer instead.
    fn connected(&self) -> bool {
        true
    }
    /// Whether the transport keeps book files (the clouds do, KOSync doesn't).
    fn keeps_books(&self) -> bool {
        false
    }
    /// The cloud's book manifest, empty while no device wrote one; `None` when
    /// it couldn't be read, or the transport keeps no books.
    fn books(&self) -> Option<HashMap<String, crate::cloud::BookRecord>> {
        None
    }
    /// How much of the cloud is used and how much there is (bytes), if it says.
    fn space(&self) -> Option<(u64, u64)> {
        None
    }
    /// Removes a book from the cloud for every device (a removal record in
    /// this device's manifest, then the file goes).
    fn remove_book(&self, store: &Store, fingerprint: &str, record: &crate::cloud::BookRecord) -> Result<(), SyncError> {
        let _ = (store, fingerprint, record);
        Ok(())
    }
    /// Downloads a book file by its cloud name; `None` when the cloud never
    /// saw it.
    fn pull_book(&self, remote_name: &str) -> Result<Option<Vec<u8>>, SyncError> {
        let _ = remote_name;
        Ok(None)
    }
    /// Uploads a book file the cloud lacks, and records it in this device's
    /// manifest there; true when the cloud gained the book.
    fn push_book(&self, store: &Store, fingerprint: &str, record: &crate::cloud::BookRecord, bytes: &[u8]) -> Result<bool, SyncError> {
        let _ = (store, fingerprint, record, bytes);
        Ok(false)
    }
    /// Forgets this device's removal records older than `synckit::KEEP_MS`
    /// in the cloud; true when its manifest changed.
    fn tidy_removals(&self, store: &Store, now: u64) -> Result<bool, SyncError> {
        let _ = (store, now);
        Ok(false)
    }
}

/// Progress sync through the catalog server (see kosync.rs).
struct Kosync;

impl Transport for Kosync {
    fn id(&self) -> &'static str {
        "kosync"
    }

    fn enabled(&self, state: &store::State) -> bool {
        // KOSync works through the catalog server (its own transport rule,
        // not a module edge, so clouds survive catalogs being turned off),
        // and needs a source marked for sync.
        !modules::is_off(state, modules::id::PROGRESS_SYNC)
            && !modules::is_off(state, modules::id::CATALOGS)
            && state.sources.iter().any(|s| s.sync)
    }

    fn pull(&self, store: &Store, book: &BookKey) -> Result<Option<kosync::Progress>, SyncError> {
        let Some(source) = sync_source(store) else { return Ok(None) };
        Ok(kosync::pull(&source, book.document)?)
    }

    fn push(&self, store: &Store, books: &LibraryBooks, book: &BookKey, cfi: &str, fraction: f64) -> Result<(), SyncError> {
        let Some(source) = sync_source(store) else { return Ok(()) };
        let device_id = device_id(store)?;
        Ok(kosync::push(
            &source,
            &kosync::Update {
                document: book.document,
                progress: cfi,
                percentage: fraction,
                device: DEVICE_NAME,
                device_id: &device_id,
                metadata: details_of(store, books, book.fingerprint).as_ref(),
            },
        )?)
    }
}

/// Progress and book files through a cloud store (Dropbox, OneDrive, Google Drive):
/// the same for every cloud, see cloud.rs.
struct CloudTransport<'a>(&'a dyn CloudStore);

impl Transport for CloudTransport<'_> {
    fn id(&self) -> &'static str {
        self.0.id()
    }

    fn enabled(&self, state: &store::State) -> bool {
        self.0.carries_reading(state)
    }

    fn pull(&self, _store: &Store, book: &BookKey) -> Result<Option<kosync::Progress>, SyncError> {
        Ok(cloud::pull(self.0, book.fingerprint))
    }

    fn push(&self, store: &Store, _books: &LibraryBooks, book: &BookKey, cfi: &str, fraction: f64) -> Result<(), SyncError> {
        let device_id = device_id(store)?;
        cloud::push(self.0, || store.read(|s| s.positions.clone()), book.fingerprint, cfi, fraction, DEVICE_NAME, &device_id)
    }

    fn remote(&self, _store: &Store) -> Option<HashMap<String, RemoteRecord>> {
        cloud::remote_positions(self.0)
    }

    fn connected(&self) -> bool {
        self.0.connected()
    }

    fn keeps_books(&self) -> bool {
        true
    }

    fn books(&self) -> Option<HashMap<String, cloud::BookRecord>> {
        cloud::book_manifest(self.0)
    }

    fn pull_book(&self, remote_name: &str) -> Result<Option<Vec<u8>>, SyncError> {
        cloud::download_book(self.0, remote_name)
    }

    fn push_book(&self, store: &Store, fingerprint: &str, record: &cloud::BookRecord, bytes: &[u8]) -> Result<bool, SyncError> {
        cloud::push_book(self.0, &device_id(store)?, fingerprint, record, bytes)
    }

    fn remove_book(&self, store: &Store, fingerprint: &str, record: &cloud::BookRecord) -> Result<(), SyncError> {
        cloud::remove_book(self.0, &device_id(store)?, fingerprint, record)
    }

    fn tidy_removals(&self, store: &Store, now: u64) -> Result<bool, SyncError> {
        cloud::tidy_removals(self.0, &device_id(store)?, now)
    }

    fn space(&self) -> Option<(u64, u64)> {
        cloud::space(self.0)
    }
}

static KOSYNC: Kosync = Kosync;
static CLOUDS: LazyLock<Vec<CloudTransport<'static>>> = LazyLock::new(|| cloud::stores().into_iter().map(CloudTransport).collect());

/// Every transport, in merge order (first wins timestamp ties): KOSync, then the clouds.
fn transports() -> Vec<&'static dyn Transport> {
    std::iter::once(&KOSYNC as &dyn Transport).chain(CLOUDS.iter().map(|cloud| cloud as &dyn Transport)).collect()
}

/// Whether a transport's modules are on.
fn enabled(store: &Store, t: &dyn Transport) -> bool {
    store.read(|s| t.enabled(s))
}

/// The transports among `transports` that keep book files and can take
/// part now: enabled and connected (asked up front, so no book file is read
/// and hashed for nothing).
fn book_stores<'a>(store: &Store, transports: &[&'a dyn Transport]) -> Vec<&'a dyn Transport> {
    transports.iter().copied().filter(|t| t.keeps_books() && enabled(store, *t) && t.connected()).collect()
}

/// The newest remote position across the transports. A transport that fails
/// reports nothing instead of failing the pull, so a dead transport never
/// blocks a live one.
fn pull_merged(store: &Store, transports: &[&dyn Transport], book: &BookKey) -> Option<kosync::Progress> {
    let mut remote = None;
    for t in transports {
        if !enabled(store, *t) {
            continue;
        }
        if let Ok(found) = t.pull(store, book) {
            remote = newest(remote, found);
        }
    }
    remote
}

/// The newer of two remote positions; ties keep the earlier transport. KOSync
/// times come from the server, cloud records from each device's clock.
fn newest(current: Option<kosync::Progress>, next: Option<kosync::Progress>) -> Option<kosync::Progress> {
    match (current, next) {
        (None, next) => next,
        (current, None) => current,
        (Some(a), Some(b)) if b.timestamp > a.timestamp => Some(b),
        (Some(a), _) => Some(a),
    }
}

/// Refreshes local positions from one cloud file: the cloud wins per book
/// when it is newer and from another device (this install's own echoes are
/// skipped); books the cloud never saw keep their place. A library book never
/// opened here (say, one just downloaded) takes the cloud's place too, so it
/// opens there without a jump offer. Returns how many books changed.
fn merge_remote(
    local: &mut HashMap<String, Position>,
    remote: &HashMap<String, RemoteRecord>,
    own_device: &str,
    library: &BTreeSet<String>,
) -> usize {
    let mut changed = 0;
    for (fingerprint, record) in remote {
        // A book with no position here takes one only when it is in the library.
        let newer = match local.get(fingerprint) {
            Some(here) => record.time > here.time,
            None => library.contains(fingerprint) && record.time > 0,
        };
        if newer && record.device_id != own_device {
            let by = Some(crate::store::Writer { device: record.device.clone(), device_id: record.device_id.clone() });
            local.insert(fingerprint.clone(), Position { cfi: record.cfi.clone(), fraction: record.fraction, time: record.time, by });
            changed += 1;
        }
    }
    changed
}

/// Merges every enabled cloud's positions file into the local positions, for
/// the whole library (newest-wins, the same rule as pull on open): Continue
/// reading shows the fresh percent, and opening such a book goes straight to
/// it. The engine runs it once per start; returns how many books changed.
fn pull_all_clouds(store: &Store, books: &LibraryBooks, transports: &[&dyn Transport]) -> CmdResult<usize> {
    let library: BTreeSet<String> =
        library_root(store).map(|root| books.snapshot(store, &root).into_iter().map(|b| b.fingerprint).collect()).unwrap_or_default();
    let enabled_now: Vec<_> = transports.iter().copied().filter(|t| enabled(store, *t)).collect();
    merge_cloud_positions(store, &enabled_now, &library)
}

/// Takes what other devices read meanwhile from the clouds. Offline, the
/// positions stay as they are.
pub(crate) fn freshen_positions(store: &Store, books: &LibraryBooks) {
    let _ = pull_all_clouds(store, books, &transports());
}

/// Merges these clouds' positions files into the local positions; books in
/// `library` never opened here take the cloud's place too. Returns how many
/// books changed.
fn merge_cloud_positions(store: &Store, clouds: &[&dyn Transport], library: &BTreeSet<String>) -> CmdResult<usize> {
    let device = device_id(store)?;
    let mut updated = 0;
    for t in clouds {
        if let Some(remote) = t.remote(store) {
            store
                .update(|s| {
                    updated += merge_remote(&mut s.positions, &remote, &device, library);
                })
                .map_err(|e| e.to_string())?;
        }
    }
    Ok(updated)
}

/// Uploads a library book's file to every cloud that keeps books and lacks it;
/// true when one gained it. A cloud that turns out full is added to `full`. A
/// cloud's failure is reported only when no cloud gained the book.
fn push_book_to_cloud(
    store: &Store,
    books: &LibraryBooks,
    transports: &[&dyn Transport],
    fingerprint: &str,
    full: &mut std::collections::BTreeSet<String>,
) -> Result<bool, SyncError> {
    let clouds = book_stores(store, transports);
    if clouds.is_empty() {
        return Ok(false);
    }
    let root = library_root(store)?;
    let entry = books.snapshot(store, &root).into_iter().find(|b| b.fingerprint == fingerprint);
    let Some(entry) = entry else { return Ok(false) };
    let path = entry.absolute(&root);
    // The scan may be older than the file: never upload changed bytes.
    if fingerprint::fingerprint(&path).map_err(|e| e.to_string())? != fingerprint {
        return Ok(false);
    }
    let bytes = std::fs::read(&path).map_err(|e| e.to_string())?;
    let record = crate::cloud::BookRecord {
        name: entry.path.clone(),
        size: bytes.len() as u64,
        sha256: fingerprint::full_sha256(&path).map_err(|e| e.to_string())?,
        added: now_ms(),
        removed: None,
    };
    let mut pushed = false;
    let mut failed = None;
    // One cloud down never keeps the book from the others.
    for t in clouds {
        let result = t.push_book(store, fingerprint, &record, &bytes);
        if result.as_ref().is_err_and(|e| e.kind == crate::sync_error::Kind::NoSpace) {
            full.insert(t.id().to_string());
        }
        match result {
            Ok(gained) => pushed |= gained,
            // A full cloud outweighs another failure: the book waits for space.
            Err(e) if failed.as_ref().is_none_or(|f: &SyncError| f.kind != crate::sync_error::Kind::NoSpace) => failed = Some(e),
            Err(_) => {}
        }
    }
    match failed {
        Some(e) if !pushed => Err(e),
        _ => Ok(pushed),
    }
}

/// Book files travel only on unmetered networks when the setting says so
/// (on by default); positions are tiny and always sync. The desktop counts
/// every network as unmetered.
fn book_transfer_allowed(store: &Store) -> bool {
    book_transfer_gate(
        store.read(|s| s.settings.get("booksWifiOnly").and_then(|v| v.as_bool()).unwrap_or(true)),
        Active::network_metered(),
    )
}

/// The Wi-Fi gate as a pure rule, for tests: holding books back needs both
/// the setting on and a metered network.
fn book_transfer_gate(wifi_only: bool, metered: bool) -> bool {
    !wifi_only || !metered
}

/// A cloud book the library lacks, for the download offer.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct MissingBook {
    fingerprint: String,
    name: String,
    size: u64,
}

/// What the clouds say about each book, the latest event across them
/// winning (an upload, or a removal from the clouds); `None` when no cloud
/// that keeps books could be read.
fn latest_books(store: &Store, transports: &[&dyn Transport]) -> Option<HashMap<String, crate::cloud::BookRecord>> {
    latest_of(&cloud_books(store, transports))
}

/// Each cloud's books (removed ones included), for the clouds that keep
/// books and could be read.
fn cloud_books(store: &Store, transports: &[&dyn Transport]) -> Vec<HashMap<String, crate::cloud::BookRecord>> {
    book_stores(store, transports).iter().filter_map(|t| t.books()).collect()
}

/// The latest event per book across clouds; `None` without any cloud.
fn latest_of(per_cloud: &[HashMap<String, crate::cloud::BookRecord>]) -> Option<HashMap<String, crate::cloud::BookRecord>> {
    if per_cloud.is_empty() {
        return None;
    }
    let mut all: HashMap<String, crate::cloud::BookRecord> = HashMap::new();
    for books in per_cloud {
        for (fingerprint, record) in books {
            if all.get(fingerprint).is_none_or(|have| record.event_time() > have.event_time()) {
                all.insert(fingerprint.clone(), record.clone());
            }
        }
    }
    Some(all)
}

/// The cloud books the library lacks: present in the clouds, not removed
/// here on purpose, and a book file this device opens.
fn collect_missing(
    store: &Store,
    latest: &HashMap<String, crate::cloud::BookRecord>,
    local: &BTreeSet<String>,
    removed_here: &BTreeSet<String>,
) -> Vec<MissingBook> {
    latest
        .iter()
        .filter(|(fingerprint, record)| {
            record.removed.is_none() && !local.contains(*fingerprint) && !removed_here.contains(*fingerprint) && book_format_allowed(store, &record.name).is_ok()
        })
        .map(|(fingerprint, record)| MissingBook { fingerprint: fingerprint.clone(), name: record.name.clone(), size: record.size })
        .collect()
}

/// The cloud books the library lacks, for the download offer. Silent like a
/// pull: transports that are off or disconnected report nothing.
#[tauri::command(async)]
pub(crate) fn sync_missing_books(store: State<Store>, books: State<LibraryBooks>) -> CmdResult<Vec<MissingBook>> {
    missing_cloud_books(&store, &books, &transports())
}

/// The books the clouds hold and the library lacks, leaving out names this
/// device wouldn't open.
fn missing_cloud_books(store: &Store, books: &LibraryBooks, transports: &[&dyn Transport]) -> CmdResult<Vec<MissingBook>> {
    let root = library_root(store)?;
    let local: BTreeSet<String> = books.snapshot(store, &root).into_iter().map(|b| b.fingerprint).collect();
    let Some(latest) = latest_books(store, transports) else { return Ok(Vec::new()) };
    let removed_here = store.read(|s| s.removed_here.clone());
    Ok(collect_missing(store, &latest, &local, &removed_here))
}

/// A manifest name is a library-relative path: absolute paths and parent
/// climbs never land in the library, whatever the cloud claims.
fn safe_relative(name: &str) -> Result<PathBuf, String> {
    let path = Path::new(name);
    if path.is_absolute() || path.components().any(|c| !matches!(c, Component::Normal(_))) {
        return Err("The cloud name is not a library path.".into());
    }
    Ok(path.to_path_buf())
}

/// A hidden folder in the library where a download waits while its metadata
/// is read: scans skip it, and it is on the library's drive, so the move out
/// is a rename.
const INCOMING: &str = ".incoming";

/// Places a verified download in the library under the naming template, from
/// the book's own metadata as Copy / Move do, not under the other device's
/// path; a name another book holds gains ` (2)`, like Organize. False when
/// the library already has this very book there. Names that aren't book files
/// the app opens never land, whatever the cloud claims.
fn land_book(root: &Path, name: &str, fingerprint: &str, bytes: &[u8]) -> CmdResult<bool> {
    safe_relative(name)?;
    let (_, reader) = formats::split(name).ok_or("The cloud name is not a book file.")?;
    let extension = reader.extension_for(name).unwrap_or("epub");
    // One staging file per book, so two landings never meet; the name comes
    // from the cloud, so only a fingerprint's characters may make it.
    if !crate::fingerprint::looks_like_one(fingerprint) {
        return Err("The cloud's book id is not one the app makes.".into());
    }
    let incoming = root.join(INCOMING);
    let staged = incoming.join(format!("{fingerprint}.{extension}"));
    // A copy an interrupted download left behind.
    let _ = std::fs::remove_file(&staged);
    naming::write_new(&staged, bytes).map_err(|e| e.to_string())?;
    let landed = move_into_place(root, &staged, name, fingerprint, extension);
    let _ = std::fs::remove_file(&staged);
    let _ = std::fs::remove_dir(&incoming);
    landed
}

/// Moves a staged download to its template path, trying the next free name
/// when another file appears there meanwhile. A book whose metadata can't be
/// read is titled after its cloud name.
fn move_into_place(root: &Path, staged: &Path, name: &str, fingerprint: &str, extension: &str) -> CmdResult<bool> {
    let mut meta = formats::read(staged).unwrap_or_default();
    if meta.book.title.is_empty() {
        meta.book.title = library::title_from_file_name(Path::new(name));
    }
    let wanted = naming::template_path(&meta.book, extension);
    for _ in 0..3 {
        let rel = match naming::place(root, &wanted, fingerprint, &HashSet::new()).map_err(|e| e.to_string())? {
            naming::Placement::Free(rel) => rel,
            naming::Placement::Exists(_) => return Ok(false),
        };
        match naming::move_file(staged, &library::join(root, &rel)) {
            Ok(()) => return Ok(true),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e.to_string()),
        }
    }
    Err("No free name for the downloaded book.".into())
}

/// Whether a cloud name is a book file in a format turned on in Modules; the
/// refusal says why, as a catalog download does.
fn book_format_allowed(store: &Store, name: &str) -> CmdResult<()> {
    let (_, reader) = formats::split(name).ok_or("The cloud name is not a book file.")?;
    store.read(|s| formats::check(s, reader))
}

/// Downloads one book from the first cloud with a good copy and lands it in the
/// library; true when it landed.
fn pull_book_from_cloud(store: &Store, transports: &[&dyn Transport], fingerprint: &str) -> CmdResult<bool> {
    let root = library_root(store)?;
    let mut failed = None;
    // A cloud that fails, or sends a copy that fails its hash, hands over to the next.
    for t in book_stores(store, transports) {
        let Some(manifest) = t.books() else { continue };
        let Some(record) = manifest.get(fingerprint).filter(|r| r.removed.is_none()) else { continue };
        if let Err(e) = book_format_allowed(store, &record.name) {
            failed = Some(e);
            continue;
        }
        let remote_name = crate::cloud::remote_book_name(fingerprint, &record.name);
        let bytes = match t.pull_book(&remote_name) {
            Ok(Some(bytes)) => bytes,
            Ok(None) => continue,
            Err(e) => {
                failed = Some(e.message);
                continue;
            }
        };
        // Same bytes as recorded, or nothing lands in the library.
        if fingerprint::sha256_bytes(&bytes) != record.sha256 {
            failed = Some("The cloud copy failed its hash check.".into());
            continue;
        }
        let landed = land_book(&root, &record.name, fingerprint, &bytes)?;
        if landed {
            // The new book opens where the other device is, not with a jump
            // offer: its position comes from the cloud that sent it.
            let _ = merge_cloud_positions(store, &[t], &[fingerprint.to_string()].into_iter().collect());
        }
        return Ok(landed);
    }
    failed.map_or(Ok(false), Err)
}

/// This install's id for the sync server and the clouds, made once: 64
/// random bits, so two installs never share one (an id made by an earlier
/// version is kept).
pub(crate) fn device_id(store: &Store) -> CmdResult<String> {
    let id = store.read(|s| s.device_id.clone());
    if !id.is_empty() {
        return Ok(id);
    }
    let made = format!("{:016x}", rand::random::<u64>());
    // Checked again under the store's lock: a pull and a push may both get here.
    let mut id = String::new();
    store
        .update(|s| {
            if s.device_id.is_empty() {
                s.device_id = made;
            }
            id = s.device_id.clone();
        })
        .map_err(|e| e.to_string())?;
    Ok(id)
}

/// How this device names itself to the other devices (in the jump offer).
const DEVICE_NAME: &str = if cfg!(mobile) {
    "Book Reader on Android"
} else if cfg!(windows) {
    "Book Reader on Windows"
} else {
    "Book Reader"
};

/// The window's book's id on the sync server, when its progress syncs
/// (some transport is enabled, and the window keeps positions). The id is
/// the KOSync one; transports that key by fingerprint ignore it.
#[tauri::command(async)]
pub(crate) fn sync_document(window: Window, store: State<Store>) -> CmdResult<Option<String>> {
    let launch = window.state::<ReaderWindows>().get(window.label());
    let (Some(path), false) = (launch.file, launch.no_save) else { return Ok(None) };
    if !store.read(|s| transports().iter().any(|t| t.enabled(s))) {
        return Ok(None);
    }
    kosync::document_id(&path).map(Some).map_err(|e| e.to_string())
}

/// A newer position from another device, offered when a book opens.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct SyncOffer {
    cfi: String,
    fraction: f64,
    device: String,
    /// When the other device was there (ms since the Unix epoch).
    time: u64,
}

/// What the sync server's position means for the book just opened.
#[derive(Serialize, Default)]
#[serde(rename_all = "camelCase")]
pub(crate) struct SyncState {
    /// A newer position from another device, to offer.
    offer: Option<SyncOffer>,
    /// The position here is newer than the server's (a push that didn't get
    /// through, or reading while offline): send it.
    push: bool,
}

/// Asks the sync server about a book (`document` from `sync_document`; its
/// local position under `fingerprint`). A server position is offered only if
/// it comes from another device, differs from the one here and is newer.
#[tauri::command(async)]
pub(crate) fn sync_pull(store: State<Store>, document: String, fingerprint: String) -> CmdResult<SyncState> {
    let book = BookKey { document: &document, fingerprint: &fingerprint };
    let remote = pull_merged(&store, &transports(), &book);
    let local = store.read(|s| s.positions.get(&fingerprint).cloned());
    Ok(compare_positions(local.as_ref(), remote, &device_id(&store)?))
}

/// The newer position wins: the server's is offered when it comes from
/// another device; the local one is pushed when the server lags behind it.
fn compare_positions(local: Option<&Position>, remote: Option<kosync::Progress>, own_device: &str) -> SyncState {
    let Some(remote) = remote else { return SyncState { offer: None, push: local.is_some() } };
    let time = remote.timestamp * 1000;
    let here = local.map_or(0, |here| here.time);
    if local.is_some_and(|here| here.cfi == remote.progress) {
        return SyncState::default();
    }
    if here >= time || remote.device_id == own_device {
        return SyncState { offer: None, push: local.is_some() && here > time };
    }
    SyncState { offer: Some(SyncOffer { cfi: remote.progress, fraction: remote.percentage, device: remote.device, time }), push: false }
}

/// Queues a book's position for every enabled transport; the engine sends
/// it, and retries a transport that fails on its own.
#[tauri::command(async)]
pub(crate) fn sync_queue_position(
    store: State<Store>,
    engine: State<SyncEngine>,
    document: String,
    fingerprint: String,
    cfi: String,
    fraction: f64,
) -> CmdResult<()> {
    let ids = enabled_ids(&store);
    queue_jobs(&store, &engine, position_jobs(&ids, &fingerprint, Some(&document), &cfi, fraction))
}

/// Queues the position saved here for a book the other side lags behind on.
/// It is the saved one, not the place on screen: a finished book opens at its
/// old place, or at the start, and stays finished until a page is turned.
#[tauri::command(async)]
pub(crate) fn sync_queue_saved(store: State<Store>, engine: State<SyncEngine>, document: String, fingerprint: String) -> CmdResult<()> {
    let ids = enabled_ids(&store);
    queue_jobs(&store, &engine, saved_position_jobs(&store, &ids, &BookKey { document: &document, fingerprint: &fingerprint }))
}

/// The position saved here for a book as jobs for the transports `ids`; none when there is none.
fn saved_position_jobs(store: &Store, ids: &[&'static str], book: &BookKey) -> Vec<Job> {
    let saved = store.read(|s| s.positions.get(book.fingerprint).cloned());
    saved.map_or_else(Vec::new, |p| position_jobs(ids, book.fingerprint, Some(book.document), &p.cfi, p.fraction).collect())
}

/// The ids of the transports whose modules are on.
fn enabled_ids(store: &Store) -> Vec<&'static str> {
    transports().into_iter().filter(|t| enabled(store, *t)).map(|t| t.id()).collect()
}

/// A book's position as a job for each of the transports `ids`. KOSync knows
/// a book by its document id, so without one it is left out.
fn position_jobs<'a>(
    ids: &'a [&'static str],
    fingerprint: &'a str,
    document: Option<&'a str>,
    cfi: &'a str,
    fraction: f64,
) -> impl Iterator<Item = Job> + 'a {
    ids.iter().filter(move |id| document.is_some() || **id != KOSYNC.id()).map(move |id| Job::Position {
        transport: (*id).into(),
        fingerprint: fingerprint.into(),
        document: document.unwrap_or_default().into(),
        cfi: cfi.into(),
        fraction,
    })
}

/// A position as a job for each cloud. KOSync, which knows a book by its
/// file, hears of it when the book is read on.
pub(crate) fn cloud_position_jobs(store: &Store, fingerprint: &str, position: &Position) -> Vec<Job> {
    position_jobs(&enabled_ids(store), fingerprint, None, &position.cfi, position.fraction).collect()
}

/// Marks books as read to the end: each one's position becomes 100% (its place
/// in the text, if it had one, stays), the history forgets them, and the new
/// positions go to every sync transport like a page turned in the book. KOSync
/// knows a book by its file, so a book whose file is gone reaches the clouds only.
#[tauri::command(async)]
pub(crate) fn mark_finished(
    app: AppHandle,
    store: State<Store>,
    engine: State<SyncEngine>,
    books: State<LibraryBooks>,
    fingerprints: Vec<String>,
) -> CmdResult<()> {
    let time = now_ms();
    let marked: HashSet<&String> = fingerprints.iter().collect();
    // Each book's place in the text, and its file as the history knows it.
    let mut finished = Vec::new();
    store
        .update(|s| {
            for fingerprint in &fingerprints {
                let cfi = s.positions.get(fingerprint).map(|p| p.cfi.clone()).unwrap_or_default();
                s.positions.insert(fingerprint.clone(), Position { cfi: cfi.clone(), fraction: 1.0, time, by: None });
                finished.push((fingerprint, cfi, s.recent_path(fingerprint)));
            }
            s.recent.retain(|r| !marked.contains(&r.fingerprint));
        })
        .map_err(|e| e.to_string())?;
    let _ = app.emit("library-updated", ());
    let ids = enabled_ids(&store);
    let kosync = ids.contains(&KOSYNC.id());
    let root = library_root(&store).ok();
    let mut jobs = Vec::new();
    for (fingerprint, cfi, recent) in finished {
        // The KOSync id hashes the file (the history's, else the library's
        // copy): read only when KOSync takes part.
        let file = || recent.or_else(|| Some(books.find_by_fingerprint(&store, fingerprint)?.absolute(root.as_ref()?)));
        let document = if kosync { file().and_then(|path| kosync::document_id(&path).ok()) } else { None };
        jobs.extend(position_jobs(&ids, fingerprint, document.as_deref(), &cfi, 1.0));
    }
    queue_jobs(&store, &engine, jobs)
}

/// Removes books from every cloud, for every device: they leave the other
/// devices' libraries too, and Removed books forgets them.
#[tauri::command(async)]
pub(crate) fn sync_remove_from_clouds(store: State<Store>, engine: State<SyncEngine>, fingerprints: Vec<String>) -> CmdResult<()> {
    // The books stay in removed_here until every cloud has the removal (the
    // engine drops them then), so none is downloaded back meanwhile.
    queue_jobs(&store, &engine, fingerprints.into_iter().map(|fingerprint| Job::Remove { fingerprint }))
}

/// The books deleted from this library that the clouds still hold: the
/// Removed books list, from which they can be removed from the clouds too.
#[tauri::command(async)]
pub(crate) fn sync_removed_books(store: State<Store>, engine: State<SyncEngine>) -> Vec<MissingBook> {
    // A book on its way out of the clouds is no longer listed.
    let leaving: BTreeSet<String> = engine
        .pending()
        .into_iter()
        .filter_map(|(job, _)| match job {
            Job::Remove { fingerprint } => Some(fingerprint),
            _ => None,
        })
        .collect();
    let removed_here: BTreeSet<String> = store.read(|s| s.removed_here.iter().filter(|f| !leaving.contains(*f)).cloned().collect());
    if removed_here.is_empty() {
        return Vec::new();
    }
    // What the last reconcile read, so the page shows at once; the clouds
    // are asked only before the first one.
    let latest = engine.known_cloud_books(&removed_here).or_else(|| latest_books(&store, &transports())).unwrap_or_default();
    removed_here
        .iter()
        .filter_map(|fingerprint| {
            let record = latest.get(fingerprint).filter(|r| r.removed.is_none())?;
            Some(MissingBook { fingerprint: fingerprint.clone(), name: record.name.clone(), size: record.size })
        })
        .collect()
}

/// Brings books from Removed books back into this library: they are no
/// longer removed here, and their files come down from the clouds (on Wi-Fi,
/// if the reader asked for that). The windows hear `sync-books-arrived` as
/// they land.
#[tauri::command(async)]
pub(crate) fn sync_restore_books(store: State<Store>, engine: State<SyncEngine>, fingerprints: Vec<String>) -> CmdResult<()> {
    engine.queue(&store, restore_books(&store, &fingerprints)?);
    Ok(())
}

/// Takes books off Removed books; returns their downloads to queue.
fn restore_books(store: &Store, fingerprints: &[String]) -> CmdResult<Vec<Job>> {
    store
        .update(|s| {
            for fingerprint in fingerprints {
                s.removed_here.remove(fingerprint);
            }
        })
        .map_err(|e| e.to_string())?;
    Ok(fingerprints.iter().map(|fingerprint| Job::Download { fingerprint: fingerprint.clone() }).collect())
}

/// Queues downloads of cloud books the library lacks; the windows hear
/// `sync-books-arrived` as they land. Held on metered networks until Wi-Fi is back.
#[tauri::command(async)]
pub(crate) fn sync_queue_downloads(store: State<Store>, engine: State<SyncEngine>, fingerprints: Vec<String>) -> CmdResult<()> {
    queue_jobs(&store, &engine, fingerprints.into_iter().map(|fingerprint| Job::Download { fingerprint }))
}

/// Each library book's place in the clouds, for its card: `cloud` (every
/// connected cloud holds it), `waiting` (its upload is queued) or `nofit`
/// (a cloud is full). Books with no state yet are left out. No network: it
/// reads what the engine last learned.
#[tauri::command]
pub(crate) fn sync_book_states(engine: State<SyncEngine>) -> HashMap<String, &'static str> {
    let mut states: HashMap<String, &'static str> = engine.in_clouds().into_iter().map(|fingerprint| (fingerprint, "cloud")).collect();
    for (job, full) in engine.pending() {
        if let Job::Upload { fingerprint } = job {
            states.insert(fingerprint, if full { "nofit" } else { "waiting" });
        }
    }
    states
}

/// The app came back to the front: the engine looks at its outbox now, and
/// (at most once a minute) the catalogs, corrections and positions are compared with the
/// clouds', so what was read or changed on another device meanwhile shows
/// here, Continue reading's order included. The windows hear
/// `sync-positions-updated` when positions changed.
#[tauri::command(async)]
pub(crate) fn sync_wake(app: AppHandle, store: State<Store>, books: State<LibraryBooks>, engine: State<SyncEngine>) {
    engine.wake();
    if !engine.come_back(now_ms()) {
        return;
    }
    engine.request_lists();
    if pull_all_clouds(&store, &books, &transports()).is_ok_and(|updated| updated > 0) {
        let _ = app.emit("sync-positions-updated", ());
    }
}

/// Sends the positions still owed, before the last window closes: the engine's
/// worker ends with the app, so that window can't leave them to it. While
/// another window stays open (not closing too) the engine keeps running and
/// sends them itself.
#[tauri::command(async)]
pub(crate) fn sync_flush(window: Window, engine: State<SyncEngine>, windows: State<ReaderWindows>) {
    if windows.has_others(window.label()) {
        return;
    }
    engine.run_positions();
}

/// Whether the engine's startup pull changed positions, for a window that
/// started listening for `sync-positions-updated` after it was said.
#[tauri::command]
pub(crate) fn sync_pulled(engine: State<SyncEngine>) -> bool {
    engine.pulled()
}

/// Why the state file can't be written, if it can't: for a window that
/// started listening for `state-write-changed` after it was said.
#[tauri::command]
pub(crate) fn state_write_failure(store: State<Store>) -> Option<String> {
    store.write_failure()
}

/// Queues jobs and wakes the engine.
fn queue_jobs(store: &Store, engine: &SyncEngine, jobs: impl IntoIterator<Item = Job>) -> CmdResult<()> {
    engine.queue(store, jobs);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{book_format_allowed, details_of, device_id, book_transfer_allowed, book_transfer_gate, collect_missing, compare_positions, land_book, merge_remote, missing_cloud_books, pull_all_clouds, pull_book_from_cloud, pull_merged, push_book_to_cloud, safe_relative, saved_position_jobs, sync_source, transports, BookKey, CloudTransport, Kosync, Transport};
    // The clouds' transports, as the app has them.
    #[cfg(feature = "sync")]
    static DROPBOX: CloudTransport<'static> = CloudTransport(&crate::kit_stores::DROPBOX);
    #[cfg(feature = "sync")]
    static GOOGLE: CloudTransport<'static> = CloudTransport(&crate::kit_stores::GOOGLE);
    use crate::cloud::mem::MemCloud;
    use crate::sync_error::{Kind, SyncError};
    use crate::store::Job;
    use super::engine::{work, Outcome, Verdict};
    use crate::library_cmds::library_root;
    use crate::library_cmds::LibraryBooks;
    use crate::cloud::push_book_missing;
    use crate::kosync::Progress;
    use crate::store::{self, Position, Store};
    use std::collections::HashMap;

    /// A scripted transport: answers as told and records its calls.
    struct Fake {
        id: &'static str,
        on: bool,
        linked: bool,
        pull: Result<Option<Progress>, String>,
        push: Result<(), String>,
        calls: std::cell::RefCell<Vec<&'static str>>,
    }

    impl Fake {
        fn of(id: &'static str, pull: Result<Option<Progress>, String>, push: Result<(), String>) -> Self {
            Fake { id, on: true, linked: true, pull, push, calls: std::cell::RefCell::new(Vec::new()) }
        }

        fn off(mut self) -> Self {
            self.on = false;
            self
        }

        fn disconnected(mut self) -> Self {
            self.linked = false;
            self
        }
    }

    impl Transport for Fake {
        fn id(&self) -> &'static str {
            self.id
        }

        fn enabled(&self, _state: &store::State) -> bool {
            self.on
        }

        fn connected(&self) -> bool {
            self.linked
        }

        fn pull(&self, _store: &Store, _book: &BookKey) -> Result<Option<Progress>, SyncError> {
            if !self.linked {
                return Err(SyncError::new(Kind::NotConnected, "not connected"));
            }
            self.calls.borrow_mut().push("pull");
            Ok(self.pull.clone()?)
        }

        fn push(&self, _store: &Store, _books: &LibraryBooks, _book: &BookKey, _cfi: &str, _fraction: f64) -> Result<(), SyncError> {
            if !self.linked {
                return Err(SyncError::new(Kind::NotConnected, "not connected"));
            }
            self.calls.borrow_mut().push("push");
            Ok(self.push.clone()?)
        }
    }


    fn here(cfi: &str, time: u64) -> Position {
        Position { cfi: cfi.into(), fraction: 0.5, time, by: None }
    }

    fn server(cfi: &str, device_id: &str, timestamp: u64) -> Progress {
        Progress { progress: cfi.into(), percentage: 0.6, device: "phone".into(), device_id: device_id.into(), timestamp }
    }

    #[test]
    fn device_ids_are_made_once_and_differ_between_installs() {
        let made = || {
            let dir = tempfile::tempdir().unwrap();
            let store = Store::load(dir.path().join("breader.json"));
            let id = device_id(&store).unwrap();
            assert_eq!(device_id(&store).unwrap(), id);
            assert_eq!(Store::load(dir.path().join("breader.json")).read(|s| s.device_id.clone()), id);
            id
        };
        let (a, b) = (made(), made());
        assert!(a.len() == 16 && a.chars().all(|c| c.is_ascii_hexdigit()));
        assert_ne!(a, b);
    }

    fn synced_store(disabled: &[&str]) -> (tempfile::TempDir, Store) {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::load(dir.path().join("breader.json"));
        store
            .update(|s| {
                s.sources.push(crate::catalog::Source {
                    id: "1".into(),
                    name: "CWA".into(),
                    url: "https://books.example/opds".into(),
                    user: String::new(),
                    sync: true,
                    ..Default::default()
                });
                s.settings.insert(
                    "disabledModules".into(),
                    serde_json::json!(disabled.iter().collect::<Vec<_>>()),
                );
            })
            .unwrap();
        (dir, store)
    }

    #[test]
    fn no_sync_source_while_progress_sync_is_off() {
        let (_dir, store) = synced_store(&[]);
        assert!(sync_source(&store).is_some());
        let (_dir, store) = synced_store(&[crate::modules::id::PROGRESS_SYNC]);
        assert!(sync_source(&store).is_none(), "the sync commands no-op");
    }

    #[test]
    fn kosync_needs_a_sync_marked_source() {
        let (_dir, store) = synced_store(&[]);
        assert!(store.read(|s| Kosync.enabled(s)));
        store.update(|s| s.sources.iter_mut().for_each(|o| o.sync = false)).unwrap();
        assert!(!store.read(|s| Kosync.enabled(s)));
    }

    #[test]
    #[cfg(feature = "sync")]
    fn dropbox_needs_its_module_and_the_intent() {
        let (_dir, store) = synced_store(&[]);
        assert!(store.read(|s| DROPBOX.enabled(s)));
        let (_dir, store) = synced_store(&[crate::modules::id::DROPBOX]);
        assert!(!store.read(|s| DROPBOX.enabled(s)));
        let (_dir, store) = synced_store(&[crate::modules::id::PROGRESS_SYNC]);
        assert!(!store.read(|s| DROPBOX.enabled(s)), "the intent switch gates every transport");
        // KOSync additionally needs catalogs (its own transport rule).
        let (_dir, store) = synced_store(&[crate::modules::id::CATALOGS]);
        assert!(!store.read(|s| Kosync.enabled(s)));
    }

    #[test]
    #[cfg(feature = "sync")]
    fn clouds_work_with_catalogs_off() {
        // The spec promises it twice; KOSync alone goes quiet.
        let (_dir, store) = synced_store(&[crate::modules::id::CATALOGS]);
        // Turning catalogs off takes its sources with it (the write guard
        // refuses it while any exist); the intent stays on.
        store.update(|s| s.sources.clear()).unwrap();
        assert!(store.read(|s| DROPBOX.enabled(s)));
        assert!(store.read(|s| GOOGLE.enabled(s)));
        assert!(!store.read(|s| Kosync.enabled(s)));
    }

    fn cloud_record(cfi: &str, time: u64) -> crate::cloud::RemoteRecord {
        crate::cloud::RemoteRecord {
            cfi: cfi.into(),
            fraction: 0.5,
            time,
            device: "phone".into(),
            device_id: "phone".into(),
        }
    }

    #[test]
    fn startup_pull_takes_newer_remote_positions() {
        let mut local = HashMap::new();
        local.insert("newer-remote".into(), here("a", 100));
        local.insert("newer-local".into(), here("a", 300));
        local.insert("same".into(), here("a", 200));
        local.insert("unseen".into(), here("a", 50));
        let mut remote = HashMap::new();
        remote.insert("newer-remote".into(), cloud_record("b", 200));
        remote.insert("newer-local".into(), cloud_record("b", 100));
        remote.insert("same".into(), cloud_record("a", 200));
        remote.insert("elsewhere".into(), cloud_record("c", 400));
        remote.insert("downloaded".into(), cloud_record("d", 400));
        let library = ["downloaded".to_string()].into_iter().collect();
        assert_eq!(merge_remote(&mut local, &remote, "pc", &library), 2);
        assert_eq!(local["downloaded"].cfi, "d", "a library book never opened here takes the cloud's place");
        assert_eq!(local["newer-remote"].cfi, "b");
        assert_eq!(local["newer-remote"].time, 200);
        assert_eq!(local["newer-local"].cfi, "a");
        assert_eq!(local["same"].time, 200);
        assert!(
            !local.contains_key("elsewhere"),
            "books outside the library gain nothing"
        );
    }

    #[test]
    fn startup_pull_ignores_this_installs_echoes() {
        let mut local = HashMap::new();
        local.insert("fp".into(), here("a", 100));
        let mut remote = HashMap::new();
        let mut echo = cloud_record("b", 500);
        echo.device_id = "pc".into();
        remote.insert("fp".into(), echo);
        assert_eq!(merge_remote(&mut local, &remote, "pc", &["fp".to_string()].into_iter().collect()), 0);
        assert_eq!(local["fp"].cfi, "a");
    }

    fn book_record(name: &str, size: u64) -> crate::cloud::BookRecord {
        crate::cloud::BookRecord { name: name.into(), size, sha256: "abc".into(), added: 0, removed: None }
    }

    #[test]
    fn wifi_gate_needs_both() {
        assert!(book_transfer_gate(false, false));
        assert!(book_transfer_gate(false, true));
        assert!(book_transfer_gate(true, false));
        assert!(!book_transfer_gate(true, true));
    }

    #[test]
    fn wifi_setting_defaults_to_waiting() {
        // Absent key means on, like the frontend default.
        let (_dir, store) = synced_store(&[]);
        assert!(store.read(|s| s.settings.get("booksWifiOnly").is_none()));
        assert!(book_transfer_allowed(&store));
        store.update(|s| { s.settings.insert("booksWifiOnly".into(), serde_json::json!(false)); }).unwrap();
        assert!(book_transfer_allowed(&store));
    }

    #[test]
    fn collect_missing_lists_each_book_once() {
        let mut a = HashMap::new();
        a.insert("gone".into(), book_record("A.epub", 1));
        a.insert("here".into(), book_record("H.epub", 1));
        let mut b = HashMap::new();
        b.insert("gone".into(), book_record("A.epub", 1));
        b.insert("other".into(), book_record("O.epub", 2));
        let (_dir, store) = synced_store(&[]);
        let mut latest = a;
        latest.extend(b);
        let mut removed = book_record("R.epub", 3);
        removed.removed = Some(5);
        latest.insert("removed".into(), removed);
        latest.insert("dropped-here".into(), book_record("D.epub", 4));
        let local: std::collections::BTreeSet<String> = ["here".into()].into_iter().collect();
        let removed_here: std::collections::BTreeSet<String> = ["dropped-here".into()].into_iter().collect();
        let missing = collect_missing(&store, &latest, &local, &removed_here);
        assert_eq!(missing.len(), 2, "neither removed from the clouds nor removed here");
        assert!(missing.iter().any(|m| m.fingerprint == "gone" && m.name == "A.epub"));
        assert!(missing.iter().any(|m| m.fingerprint == "other"));
    }

    #[test]
    fn cloud_names_must_stay_inside_the_library() {
        assert!(safe_relative("Author/Book.epub").is_ok());
        assert!(safe_relative("/etc/passwd").is_err());
        assert!(safe_relative("../outside.epub").is_err());
        assert!(safe_relative("a/../../b.epub").is_err());
    }

    #[test]
    fn downloads_land_by_the_template_and_occupied_names_gain_a_counter() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        // Unreadable metadata: titled after the cloud name, not under its folder.
        assert!(land_book(root, "Other Device/Book.epub", "f0", b"one").unwrap());
        let dest = root.join("Unknown Author/Book.epub");
        assert_eq!(std::fs::read(&dest).unwrap(), b"one");
        assert!(!root.join("Other Device").exists());
        assert!(!root.join(super::INCOMING).exists(), "the staging folder goes");
        // Same book already there: nothing to do.
        let fp = crate::fingerprint::fingerprint(&dest).unwrap();
        assert!(!land_book(root, "Other Device/Book.epub", &fp, b"one").unwrap());
        // Another book under the same name: " (2)", like Organize.
        assert!(land_book(root, "Book.epub", "0a", b"two").unwrap());
        assert_eq!(std::fs::read(root.join("Unknown Author/Book (2).epub")).unwrap(), b"two");
    }

    #[test]
    fn a_download_takes_its_name_from_its_metadata() {
        let sample = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../samples/alice-in-wonderland.epub");
        let bytes = std::fs::read(&sample).unwrap();
        let wanted = crate::naming::template_path(&crate::formats::read(&sample).unwrap().book, "epub");
        let dir = tempfile::tempdir().unwrap();
        assert!(land_book(dir.path(), "Somewhere/else.epub", "f0", &bytes).unwrap());
        assert_eq!(std::fs::read(crate::library::join(dir.path(), &wanted)).unwrap(), bytes);
    }

    #[test]
    fn cloud_books_need_a_book_name_in_a_format_that_is_on() {
        let (_dir, store) = synced_store(&[crate::modules::id::FB2]);
        assert!(book_format_allowed(&store, "A/B.epub").is_ok());
        assert!(book_format_allowed(&store, "A/B.fb2").is_err(), "its module is off");
        assert!(book_format_allowed(&store, "A/run.exe").is_err());
    }

    #[test]
    fn only_book_files_land_and_never_over_a_file() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        assert!(land_book(root, "Author/run.exe", "fp", b"x").is_err(), "not a book file");
        assert!(land_book(root, "Author/link.lnk", "fp", b"x").is_err());
        assert!(land_book(root, "../B.epub", "fp", b"x").is_err(), "not a library path");
        assert!(land_book(root, "B.epub", "../x", b"x").is_err(), "not a fingerprint");
        // A double ending keeps both parts after the counter.
        assert!(land_book(root, "A/B.fb2.zip", "f0", b"one").unwrap());
        assert!(land_book(root, "A/B.fb2.zip", "0a", b"two").unwrap());
        assert_eq!(std::fs::read(root.join("Unknown Author/B (2).fb2.zip")).unwrap(), b"two");
        // A file that appears between choosing the name and writing is kept.
        std::fs::create_dir_all(root.join("A")).unwrap();
        std::fs::write(root.join("A/C.epub"), b"theirs").unwrap();
        assert_eq!(crate::naming::write_new(&root.join("A/C.epub"), b"ours").unwrap_err().kind(), std::io::ErrorKind::AlreadyExists);
        assert_eq!(std::fs::read(root.join("A/C.epub")).unwrap(), b"theirs");
    }

    /// What a `push_book_missing` run did: the books it stored as its own manifest.
    type Stored = std::cell::RefCell<Vec<HashMap<String, crate::cloud::BookRecord>>>;

    #[test]
    fn push_book_missing_uploads_and_records() {
        let uploaded: std::cell::RefCell<Vec<Vec<u8>>> = Default::default();
        let stored: Stored = Default::default();
        let record = book_record("A.epub", 10);
        let ok = push_book_missing(
            "fp",
            &record,
            b"bytes",
            || Ok(None),
            |_, bytes| {
                uploaded.borrow_mut().push(bytes.to_vec());
                Ok(())
            },
            || Ok(None),
            |books| {
                stored.borrow_mut().push(books.clone());
                Ok(())
            },
        )
        .unwrap();
        assert!(ok);
        assert_eq!(uploaded.borrow().as_slice(), [b"bytes".to_vec()]);
        assert_eq!(stored.borrow()[0]["fp"], record);
    }

    #[test]
    fn push_book_missing_keeps_this_devices_earlier_books() {
        let mut mine = HashMap::new();
        mine.insert("old".into(), book_record("O.epub", 1));
        let stored: Stored = Default::default();
        push_book_missing(
            "new",
            &book_record("N.epub", 2),
            b"bytes",
            || Ok(Some(mine.clone())),
            |_, _| Ok(()),
            || Ok(Some(mine.clone())),
            |books| {
                stored.borrow_mut().push(books.clone());
                Ok(())
            },
        )
        .unwrap();
        let stored = stored.borrow();
        assert!(stored[0].contains_key("new") && stored[0].contains_key("old"));
    }

    #[test]
    fn push_book_missing_skips_books_any_device_recorded() {
        let mut theirs = HashMap::new();
        theirs.insert("fp".into(), book_record("A.epub", 10));
        let uploaded = std::cell::Cell::new(false);
        let ok = push_book_missing(
            "fp",
            &book_record("A.epub", 10),
            b"bytes",
            || Ok(Some(theirs.clone())),
            |_, _| {
                uploaded.set(true);
                Ok(())
            },
            || Ok(None),
            |_| Ok(()),
        )
        .unwrap();
        assert!(!ok && !uploaded.get());
    }

    #[test]
    fn push_book_missing_never_overwrites_its_own_unreadable_manifest() {
        let uploaded = std::cell::Cell::new(false);
        let stored: Stored = Default::default();
        let result = push_book_missing(
            "fp",
            &book_record("A.epub", 10),
            b"bytes",
            || Ok(None),
            |_, _| {
                uploaded.set(true);
                Ok(())
            },
            || Err("offline".into()),
            |books| {
                stored.borrow_mut().push(books.clone());
                Ok(())
            },
        );
        assert!(result.is_err());
        assert!(!uploaded.get() && stored.borrow().is_empty(), "nothing moves, nothing is overwritten");
    }

    /// A positions file as a device writes it: (fingerprint, cfi, time, writer).
    fn positions_file(records: &[(&str, &str, u64, &str)]) -> Vec<u8> {
        let positions: serde_json::Map<String, serde_json::Value> = records
            .iter()
            .map(|(fp, cfi, time, by)| {
                (fp.to_string(), serde_json::json!({ "cfi": cfi, "fraction": 0.5, "time": time, "device": by, "deviceId": by }))
            })
            .collect();
        serde_json::json!({ "version": 1, "positions": positions }).to_string().into_bytes()
    }

    #[test]
    fn two_devices_keep_their_own_files_and_see_each_others() {
        let cloud = MemCloud::new(false);
        crate::cloud::push(&cloud, HashMap::new, "fp", "epubcfi(/6/2)", 0.2, "PC", "pc").unwrap();
        assert_eq!(cloud.names(), ["positions-pc.json"], "only its own file");
        // The phone read on later.
        cloud.files.lock().unwrap().insert("positions-phone.json".into(), positions_file(&[("fp", "epubcfi(/6/9)", u64::MAX, "phone")]));
        assert_eq!(crate::cloud::pull(&cloud, "fp").unwrap().progress, "epubcfi(/6/9)");
    }

    #[test]
    fn the_device_that_read_there_names_a_shared_place() {
        let cloud = MemCloud::new(false);
        // The PC took the phone's place at startup and passes it on under the phone's name.
        cloud.files.lock().unwrap().insert("positions-a-pc.json".into(), positions_file(&[("fp", "x", 100, "phone")]));
        cloud.files.lock().unwrap().insert("positions-phone.json".into(), positions_file(&[("fp", "x", 100, "phone")]));
        assert_eq!(crate::cloud::pull(&cloud, "fp").unwrap().device_id, "phone");
    }

    #[test]
    fn a_broken_or_old_file_never_hides_the_rest() {
        let cloud = MemCloud::new(false);
        cloud.files.lock().unwrap().insert("positions-broken.json".into(), b"not json".to_vec());
        cloud.files.lock().unwrap().insert("positions-phone.json".into(), positions_file(&[("fp", "new", 200, "phone")]));
        // The shared file of an earlier version is read too; a tie between
        // two devices goes to the greater device id.
        cloud.files.lock().unwrap().insert("sync-state.json".into(), positions_file(&[("fp", "old", 200, "alpha"), ("only-old", "o", 5, "alpha")]));
        assert_eq!(crate::cloud::pull(&cloud, "fp").unwrap().progress, "new");
        assert_eq!(crate::cloud::pull(&cloud, "only-old").unwrap().progress, "o");
    }

    /// A library with real files on disk and a matching scan.
    fn library_with(files: &[(&str, &str)]) -> (tempfile::TempDir, Store, LibraryBooks, std::path::PathBuf) {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("lib");
        let mut entries = Vec::new();
        for (name, content) in files {
            let path = root.join(name);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(&path, content).unwrap();
            entries.push(crate::library::Entry {
                path: name.to_string(),
                size: content.len() as u64,
                modified: 0,
                fingerprint: crate::fingerprint::fingerprint(&path).unwrap(),
                book: crate::metadata::Book { title: name.to_string(), authors: Vec::new(), series: None, series_index: None, language: None, annotation: None, repaired: false },
                cover: None,
                added: 0,
            });
        }
        let store = Store::load(dir.path().join("breader.json"));
        store
            .update(|s| {
                s.library = Some(root.clone());
                // Hermetic: the OS credential store may hold real logins, so
                // switch the clouds off here — no keyring, no network, ever.
                s.settings.insert(
                    "disabledModules".into(),
                    serde_json::json!(crate::cloud::stores().into_iter().map(|cloud| cloud.module()).collect::<Vec<_>>()),
                );
            })
            .unwrap();
        let books = LibraryBooks::default();
        books.replace(entries, &root);
        (dir, store, books, root)
    }

    #[test]
    fn kosync_hears_what_a_book_is_called() {
        let (_dir, store, books, root) = library_with(&[("Lee Ann/Times.fb2", "aaa")]);
        let mut entry = books.snapshot(&store, &root).remove(0);
        entry.book.authors = ["Ann Lee", "Bo Ray"].map(crate::metadata::Author::parse).to_vec();
        let fp = entry.fingerprint.clone();
        books.replace(vec![entry], &root);
        assert_eq!(details_of(&store, &books, &fp), crate::kosync::Details::new("Lee Ann/Times.fb2", &["Ann Lee".into(), "Bo Ray".into()], std::path::Path::new("Times.fb2")));
        // The catalog's name for it comes before the file's.
        let listed = crate::store::BookName { title: "Times, Vol. 1".into(), authors: vec!["A. Lee".into()] };
        store.update(|s| { s.book_names.insert(fp.clone(), listed); }).unwrap();
        assert_eq!(details_of(&store, &books, &fp), crate::kosync::Details::new("Times, Vol. 1", &["A. Lee".into()], std::path::Path::new("Times.fb2")));
        // A book outside the library is known from the history.
        assert_eq!(details_of(&store, &books, "elsewhere"), None);
        let recent = crate::store::RecentBook { path: "D:/x/Other.epub".into(), title: "Other".into(), author: "Bo Ray".into(), fingerprint: "elsewhere".into(), opened: 1 };
        store.update(|s| s.recent.push(recent)).unwrap();
        assert_eq!(details_of(&store, &books, "elsewhere"), crate::kosync::Details::new("Other", &["Bo Ray".into()], std::path::Path::new("Other.epub")));
    }

    #[test]
    fn missing_books_lists_what_no_cloud_has() {
        // No logins anywhere: nothing can be missing, and nothing touches
        // the network (the credential check fails first).
        let (_dir, store, books, _root) = library_with(&[("A.epub", "aaa")]);
        assert!(missing_cloud_books(&store, &books, &transports()).unwrap().is_empty());
    }

    #[test]
    fn push_book_stays_quiet_without_a_cloud() {
        let (_dir, store, books, root) = library_with(&[("A.epub", "aaa")]);
        let fp = books.snapshot(&store, &root).into_iter().next().unwrap().fingerprint;
        assert!(!push_book_to_cloud(&store, &books, &transports(), &fp, &mut Default::default()).unwrap());
    }

    #[test]
    fn pull_all_stays_quiet_without_a_cloud() {
        let (_dir, store, books, _root) = library_with(&[]);
        assert_eq!(pull_all_clouds(&store, &books, &transports()).unwrap(), 0);
    }

    #[test]
    fn a_book_travels_through_a_cloud_to_another_library() {
        let cloud = MemCloud::new(false);
        let via = CloudTransport(&cloud);
        let (_dir, store, books, _root) = library_with(&[("A/Book.epub", "the book")]);
        let fp = books.snapshot(&store, &library_root(&store).unwrap()).into_iter().next().unwrap().fingerprint;
        assert!(push_book_to_cloud(&store, &books, &[&via], &fp, &mut Default::default()).unwrap());
        let names = cloud.names();
        assert_eq!(names[0], format!("book-{fp}-A_Book.epub"));
        assert!(names[1].starts_with("books-") && names.len() == 2, "{names:?}");
        assert!(!push_book_to_cloud(&store, &books, &[&via], &fp, &mut Default::default()).unwrap(), "already there");
        // Another device: offered, then downloaded by the template, same bytes.
        let (_dir2, other, other_books, other_root) = library_with(&[]);
        let missing = missing_cloud_books(&other, &other_books, &[&via]).unwrap();
        assert_eq!((missing.len(), missing[0].name.as_str()), (1, "A/Book.epub"));
        assert!(pull_book_from_cloud(&other, &[&via], &fp).unwrap());
        assert_eq!(std::fs::read(other_root.join("Unknown Author/Book.epub")).unwrap(), b"the book");
    }

    #[test]
    fn a_reconcile_keeps_what_the_clouds_hold_for_the_removed_page() {
        let cloud = MemCloud::new(false);
        let via = CloudTransport(&cloud);
        let (_dir, store, books, _root) = library_with(&[("A/Book.epub", "the book")]);
        let fp = books.snapshot(&store, &library_root(&store).unwrap()).into_iter().next().unwrap().fingerprint;
        assert!(push_book_to_cloud(&store, &books, &[&via], &fp, &mut Default::default()).unwrap());
        let known = super::engine::reconcile(&store, &books, &[&via]).known.unwrap();
        assert!(known.in_clouds.contains(&fp));
        assert_eq!(known.books.unwrap()[&fp].name, "A/Book.epub");
        // No cloud read: nothing is learned, so what was known stays.
        assert_eq!(super::engine::reconcile(&store, &books, &[]).known, None);
    }

    #[test]
    fn the_library_goes_to_a_cloud_with_no_list_of_books_yet() {
        let empty = MemCloud::new(false);
        let (_dir, store, books, _root) = library_with(&[("Book.epub", "bytes")]);
        let fp = books.snapshot(&store, &library_root(&store).unwrap()).into_iter().next().unwrap().fingerprint;
        let upload = [Job::Upload { fingerprint: fp.clone() }];
        // Alone.
        let found = super::engine::reconcile(&store, &books, &[&CloudTransport(&empty)]);
        assert_eq!(found.jobs, upload);
        assert!(found.known.unwrap().in_clouds.is_empty(), "not in the cloud yet");
        // Beside a cloud that has the book.
        let full = MemCloud::new(false);
        assert!(push_book_to_cloud(&store, &books, &[&CloudTransport(&full)], &fp, &mut Default::default()).unwrap());
        let both = [&CloudTransport(&full) as &dyn Transport, &CloudTransport(&empty)];
        let found = super::engine::reconcile(&store, &books, &both);
        assert_eq!(found.jobs, upload);
        assert!(found.known.unwrap().in_clouds.is_empty(), "not in every cloud yet");
        assert_eq!(run(&store, &books, &both, &upload[0]).0, Verdict::Done);
        assert_eq!(empty.names(), full.names());
        let found = super::engine::reconcile(&store, &books, &both);
        assert!(found.jobs.is_empty() && found.known.unwrap().in_clouds.contains(&fp));
    }

    #[test]
    fn a_cloud_that_cannot_be_read_is_never_taken_for_an_empty_one() {
        let down = MemCloud::new(true);
        let broken = MemCloud::new(false);
        broken.files.lock().unwrap().insert("books-phone.json".into(), b"half a fi".to_vec());
        let (_dir, store, books, _root) = library_with(&[("Book.epub", "bytes")]);
        store.update(|s| { s.removed_here.insert("fp".into()); }).unwrap();
        for cloud in [&down, &broken] {
            let via = CloudTransport(cloud);
            assert_eq!(super::engine::reconcile(&store, &books, &[&via]), Default::default(), "nothing is queued or learned");
            assert!(cloud.errors.last().is_some(), "the settings show why");
            let (verdict, _) = run(&store, &books, &[&via], &Job::Remove { fingerprint: "fp".into() });
            assert!(matches!(verdict, Verdict::Retry(_)), "it may still hold the book");
            assert!(store.read(|s| s.removed_here.contains("fp")));
        }
    }

    #[test]
    fn a_removal_has_nothing_to_wait_for_in_an_empty_cloud() {
        let empty = MemCloud::new(false);
        let (_dir, store, books, _root) = library_with(&[]);
        store.update(|s| { s.removed_here.insert("fp".into()); }).unwrap();
        assert_eq!(run(&store, &books, &[&CloudTransport(&empty)], &Job::Remove { fingerprint: "fp".into() }).0, Verdict::Done);
        assert!(store.read(|s| !s.removed_here.contains("fp")));
        assert!(!pull_book_from_cloud(&store, &[&CloudTransport(&empty)], "fp").unwrap(), "nor to download");
    }

    #[test]
    fn a_cloud_that_is_down_never_keeps_a_book_from_the_others() {
        let down = MemCloud::new(true);
        let up = MemCloud::new(false);
        let (_dir, store, books, _root) = library_with(&[("Book.epub", "bytes")]);
        let fp = books.snapshot(&store, &library_root(&store).unwrap()).into_iter().next().unwrap().fingerprint;
        assert!(push_book_to_cloud(&store, &books, &[&CloudTransport(&down), &CloudTransport(&up)], &fp, &mut Default::default()).unwrap());
        assert_eq!(up.names().len(), 2);
        assert_eq!(down.errors.last().as_deref(), Some("Mem is down"), "the settings show why");
        // Only the down cloud: its failure is the answer.
        assert!(push_book_to_cloud(&store, &books, &[&CloudTransport(&down)], &fp, &mut Default::default()).is_err());
    }

    #[test]
    fn book_files_skip_a_blocked_cloud_and_wait_for_a_full_one() {
        let cloud = MemCloud::new(false);
        let via = CloudTransport(&cloud);
        let (_dir, store, books, _root) = library_with(&[("Book.epub", "bytes")]);
        let fp = books.snapshot(&store, &library_root(&store).unwrap()).into_iter().next().unwrap().fingerprint;
        let upload = Job::Upload { fingerprint: fp.clone() };
        let mut outcome = Outcome { blocked: ["mem".to_string()].into(), ..Outcome::default() };
        assert_eq!(work(&store, &books, &[&via], &upload, &mut outcome), Verdict::Done, "the reconcile queues it once signed in");
        assert_eq!(cloud.puts(), 0);
        let mut outcome = Outcome { full: ["mem".to_string()].into(), ..Outcome::default() };
        let Verdict::Retry(e) = work(&store, &books, &[&via], &upload, &mut outcome) else { panic!("a full cloud holds the upload") };
        assert_eq!((e.kind, cloud.puts()), (Kind::NoSpace, 0));
        assert_eq!(run(&store, &books, &[&via], &upload).0, Verdict::Done);
        assert_eq!(cloud.puts(), 2);
        // Another device whose login to the cloud was turned down waits for it.
        let (_dir2, other, other_books, _other_root) = library_with(&[]);
        let mut outcome = Outcome { blocked: ["mem".to_string()].into(), ..Outcome::default() };
        let download = Job::Download { fingerprint: fp };
        assert_eq!(work(&other, &other_books, &[&via], &download, &mut outcome), Verdict::Done);
        assert!(outcome.arrived.is_empty());
        assert_eq!(run(&other, &other_books, &[&via], &download).1.arrived.len(), 1);
    }

    #[test]
    fn positions_round_trip_through_a_cloud() {
        let cloud = MemCloud::new(false);
        crate::cloud::push(&cloud, HashMap::new, "fp", "epubcfi(/6/4)", 0.4, "Phone", "phone-id").unwrap();
        let progress = crate::cloud::pull(&cloud, "fp").unwrap();
        assert_eq!((progress.progress.as_str(), progress.device_id.as_str()), ("epubcfi(/6/4)", "phone-id"));
        // The startup pull gives a library book never opened here the cloud's place.
        let (_dir, store, books, _root) = library_with(&[("Book.epub", "bytes")]);
        let fp = books.snapshot(&store, &library_root(&store).unwrap()).into_iter().next().unwrap().fingerprint;
        crate::cloud::push(&cloud, HashMap::new, &fp, "epubcfi(/6/8)", 0.7, "Phone", "phone-id").unwrap();
        assert_eq!(pull_all_clouds(&store, &books, &[&CloudTransport(&cloud)]).unwrap(), 1);
        assert_eq!(store.read(|s| s.positions[&fp].cfi.clone()), "epubcfi(/6/8)");
    }

    /// A library book as the scan lists it, for the reconcile rules.
    fn entry(fingerprint: &str, added: u64) -> crate::library::Entry {
        crate::library::Entry {
            path: format!("{fingerprint}.epub"),
            size: 1,
            modified: 0,
            fingerprint: fingerprint.into(),
            book: crate::metadata::Book { title: fingerprint.into(), authors: Vec::new(), series: None, series_index: None, language: None, annotation: None, repaired: false },
            cover: None,
            added,
        }
    }

    #[test]
    fn the_library_and_the_clouds_are_brought_together() {
        let record = |added: u64, removed: Option<u64>| crate::cloud::BookRecord { added, removed, ..book_record("x.epub", 1) };
        let mut a = HashMap::new();
        a.insert("both".to_string(), record(1, None));
        a.insert("gone-elsewhere".to_string(), record(1, Some(50)));
        a.insert("came-back".to_string(), record(1, Some(50)));
        let mut b = a.clone();
        b.remove("both");
        let per_cloud = vec![a.clone(), b];
        let latest = super::latest_of(&per_cloud).unwrap();
        let library = [entry("both", 10), entry("new", 10), entry("gone-elsewhere", 10), entry("came-back", 90)];
        let (uploads, moved_out) = super::engine::sort_library(&library, &per_cloud, &latest, 0);
        // "both" is missing from the second cloud; "came-back" was added again after its removal.
        assert_eq!(uploads, ["both", "new", "came-back"]);
        assert_eq!(moved_out.iter().map(|e| e.fingerprint.as_str()).collect::<Vec<_>>(), ["gone-elsewhere"]);
        // A device whose first scan came after the removal keeps its old copy.
        let (_, moved_out) = super::engine::sort_library(&library, &per_cloud, &latest, 60);
        assert!(moved_out.is_empty());
    }

    #[test]
    fn a_restored_book_leaves_removed_books_and_comes_down_again() {
        let cloud = MemCloud::new(false);
        let via = CloudTransport(&cloud);
        let (_dir, store, books, root) = library_with(&[("Book.epub", "bytes")]);
        let fp = books.snapshot(&store, &library_root(&store).unwrap()).into_iter().next().unwrap().fingerprint;
        assert!(push_book_to_cloud(&store, &books, &[&via], &fp, &mut Default::default()).unwrap());
        std::fs::remove_file(root.join("Book.epub")).unwrap();
        store.update(|s| { s.removed_here.insert(fp.clone()); }).unwrap();
        let jobs = super::restore_books(&store, std::slice::from_ref(&fp)).unwrap();
        assert!(store.read(|s| !s.removed_here.contains(&fp)), "no longer removed here");
        assert_eq!(jobs, [Job::Download { fingerprint: fp.clone() }]);
        assert_eq!(run(&store, &books, &[&via], &jobs[0]).0, Verdict::Done);
        assert!(root.join("Unknown Author/Book.epub").exists(), "the file is back in the library");
    }

    #[test]
    fn a_removal_waits_for_a_cloud_that_cannot_be_read() {
        let down = MemCloud::new(true);
        let (_dir, store, books, _root) = library_with(&[]);
        store.update(|s| { s.removed_here.insert("fp".into()); }).unwrap();
        let (verdict, _) = run(&store, &books, &[&CloudTransport(&down)], &Job::Remove { fingerprint: "fp".into() });
        assert!(matches!(verdict, Verdict::Retry(_)), "retried, not done");
        assert!(store.read(|s| s.removed_here.contains("fp")), "and never downloaded back meanwhile");
    }

    #[test]
    fn a_book_removed_from_the_clouds_is_gone_for_every_device() {
        let cloud = MemCloud::new(false);
        let via = CloudTransport(&cloud);
        let (_dir, store, books, _root) = library_with(&[("Book.epub", "bytes")]);
        let fp = books.snapshot(&store, &library_root(&store).unwrap()).into_iter().next().unwrap().fingerprint;
        assert!(push_book_to_cloud(&store, &books, &[&via], &fp, &mut Default::default()).unwrap());
        assert_eq!(run(&store, &books, &[&via], &Job::Remove { fingerprint: fp.clone() }).0, Verdict::Done);
        assert!(!cloud.names().iter().any(|n| n.starts_with("book-")), "the file went");
        assert!(store.read(|s| !s.removed_here.contains(&fp)), "Removed books forgets it once every cloud has the removal");
        let latest = super::latest_books(&store, &[&via]).unwrap();
        assert!(latest[&fp].removed.is_some(), "and every device learns of it");
        // Another device lists it neither as missing nor as Removed books.
        let (_dir2, other, other_books, _r) = library_with(&[]);
        assert!(missing_cloud_books(&other, &other_books, &[&via]).unwrap().is_empty());
    }

    #[test]
    fn pull_book_stays_quiet_without_a_cloud() {
        let (_dir, store, _books, _root) = library_with(&[]);
        assert!(!pull_book_from_cloud(&store, &transports(), "fp").unwrap());
    }

    #[test]
    #[cfg(feature = "sync")]
    fn google_needs_its_module_and_the_intent() {
        let (_dir, store) = synced_store(&[]);
        assert!(store.read(|s| GOOGLE.enabled(s)));
        let (_dir, store) = synced_store(&[crate::modules::id::GOOGLE_DRIVE]);
        assert!(!store.read(|s| GOOGLE.enabled(s)));
        let (_dir, store) = synced_store(&[crate::modules::id::PROGRESS_SYNC]);
        assert!(!store.read(|s| GOOGLE.enabled(s)), "the intent switch gates every transport");
    }

    #[test]
    fn a_newer_position_from_another_device_is_offered() {
        let state = compare_positions(Some(&here("a", 1_000)), Some(server("b", "phone", 2)), "pc");
        assert_eq!(state.offer.map(|o| o.cfi).as_deref(), Some("b"));
        assert!(!state.push);
        let state = compare_positions(None, Some(server("b", "phone", 2)), "pc");
        assert!(state.offer.is_some(), "a book not read here yet");
    }

    #[test]
    fn a_position_the_server_lacks_goes_as_it_was_saved() {
        let (_dir, store) = synced_store(&[]);
        store.update(|s| { s.positions.insert("fp".into(), Position { cfi: "a".into(), fraction: 1.0, time: 1, by: None }); }).unwrap();
        let sent = Job::Position { transport: "kosync".into(), fingerprint: "fp".into(), document: "doc".into(), cfi: "a".into(), fraction: 1.0 };
        let jobs = |fingerprint| saved_position_jobs(&store, &["kosync"], &BookKey { document: "doc", fingerprint });
        assert_eq!(jobs("fp"), [sent]);
        assert!(jobs("other").is_empty());
    }

    #[test]
    fn a_newer_local_position_is_pushed() {
        let state = compare_positions(Some(&here("a", 3_000)), Some(server("b", "phone", 2)), "pc");
        assert!(state.offer.is_none() && state.push);
        let state = compare_positions(Some(&here("a", 1)), None, "pc");
        assert!(state.offer.is_none() && state.push, "the server has nothing yet");
    }

    #[test]
    fn the_same_place_or_this_devices_own_position_changes_nothing() {
        let state = compare_positions(Some(&here("b", 1_000)), Some(server("b", "phone", 2)), "pc");
        assert!(state.offer.is_none() && !state.push);
        let state = compare_positions(Some(&here("a", 1_000)), Some(server("b", "pc", 2)), "pc");
        assert!(state.offer.is_none() && !state.push);
        // Marked as finished without being opened: the place is empty.
        let state = compare_positions(None, Some(server("", "phone", 2)), "pc");
        assert!(state.offer.is_some_and(|o| o.cfi.is_empty()));
        let state = compare_positions(Some(&here("", 3_000)), Some(server("", "pc", 2)), "pc");
        assert!(state.offer.is_none() && !state.push);
    }

    const DOC: &str = "doc";
    const FP: &str = "fp";

    fn book() -> BookKey<'static> {
        BookKey { document: DOC, fingerprint: FP }
    }

    fn as_transports<'a>(fakes: &[&'a Fake]) -> Vec<&'a dyn Transport> {
        fakes
            .iter()
            .map(|f| {
                let t: &'a dyn Transport = *f;
                t
            })
            .collect()
    }

    #[test]
    fn fan_out_ignores_a_down_transport() {
        let (_dir, store) = synced_store(&[]);
        let live = Fake::of("live", Ok(Some(server("b", "phone", 2))), Ok(()));
        let dead = Fake::of("dead", Err("gone".into()), Err("gone".into()));
        let remote = pull_merged(&store, &as_transports(&[&live, &dead]), &book());
        assert_eq!(remote.map(|p| p.progress).as_deref(), Some("b"));
        assert_eq!(live.calls.borrow().as_slice(), ["pull"]);
        assert_eq!(dead.calls.borrow().as_slice(), ["pull"], "asked, then isolated");
    }

    #[test]
    fn newest_wins_across_transports_and_ties_keep_order() {
        let (_dir, store) = synced_store(&[]);
        let older = Fake::of("older", Ok(Some(server("a", "phone", 3))), Ok(()));
        let newer = Fake::of("newer", Ok(Some(server("b", "phone", 5))), Ok(()));
        let remote = pull_merged(&store, &as_transports(&[&older, &newer]), &book());
        assert_eq!(remote.map(|p| p.progress).as_deref(), Some("b"));
        let remote = pull_merged(&store, &as_transports(&[&newer, &older]), &book());
        assert_eq!(remote.map(|p| p.progress).as_deref(), Some("b"), "time decides, not order");
        let tie = Fake::of("tie", Ok(Some(server("c", "phone", 5))), Ok(()));
        let remote = pull_merged(&store, &as_transports(&[&newer, &tie]), &book());
        assert_eq!(remote.map(|p| p.progress).as_deref(), Some("b"), "ties keep the first");
    }

    /// Tries one job as the engine does, with what it brought.
    fn run(store: &Store, books: &LibraryBooks, transports: &[&dyn Transport], job: &Job) -> (Verdict, Outcome) {
        let mut outcome = Outcome::default();
        (work(store, books, transports, job, &mut outcome), outcome)
    }

    /// The transports a window's position for the book is still owed to,
    /// after one try each.
    fn owed(store: &Store, transports: &[&dyn Transport], ids: &[&str]) -> Vec<String> {
        ids.iter()
            .filter(|id| {
                let job = Job::Position { transport: id.to_string(), fingerprint: "fp".into(), document: "doc".into(), cfi: "a".into(), fraction: 0.5 };
                run(store, &LibraryBooks::default(), transports, &job).0 != Verdict::Done
            })
            .map(|id| id.to_string())
            .collect()
    }

    #[test]
    fn disabled_transports_are_skipped() {
        let (_dir, store) = synced_store(&[]);
        let off = Fake::of("off", Ok(Some(server("b", "phone", 2))), Ok(())).off();
        let remote = pull_merged(&store, &as_transports(&[&off]), &book());
        assert!(remote.is_none());
        assert!(owed(&store, &as_transports(&[&off]), &["off"]).is_empty(), "nothing to do for a transport that is off");
        assert!(off.calls.borrow().is_empty());
    }

    #[test]
    fn disconnected_transports_are_skipped_not_failed() {
        let (_dir, store) = synced_store(&[]);
        let kosync = Fake::of("kosync", Ok(None), Ok(()));
        let cloud = Fake::of("dropbox", Ok(Some(server("b", "phone", 2))), Err("not connected".into())).disconnected();
        assert!(pull_merged(&store, &as_transports(&[&kosync, &cloud]), &book()).is_none());
        assert!(owed(&store, &as_transports(&[&kosync, &cloud]), &["kosync", "dropbox"]).is_empty(), "a cloud without a login is never retried");
        assert!(cloud.calls.borrow().is_empty());
    }

    #[test]
    fn a_position_goes_to_its_own_transport_alone() {
        let (_dir, store) = synced_store(&[]);
        let ok = Fake::of("ok", Ok(None), Ok(()));
        let failing = Fake::of("failing", Ok(None), Err("down".into()));
        let both = as_transports(&[&ok, &failing]);
        assert_eq!(owed(&store, &both, &["ok", "failing"]), ["failing"]);
        assert_eq!(ok.calls.borrow().as_slice(), ["push"], "the failing one's job never sends to the clean one");
        assert_eq!(failing.calls.borrow().as_slice(), ["push"]);
    }

    #[test]
    fn book_files_go_up_and_arrive() {
        let cloud = MemCloud::new(false);
        let via = CloudTransport(&cloud);
        let (_dir, store, books, _root) = library_with(&[("Book.epub", "bytes")]);
        let fp = books.snapshot(&store, &library_root(&store).unwrap()).into_iter().next().unwrap().fingerprint;
        let (verdict, outcome) = run(&store, &books, &[&via], &Job::Upload { fingerprint: fp.clone() });
        assert_eq!((verdict, outcome.uploaded), (Verdict::Done, true));
        assert_eq!(cloud.names().len(), 2, "uploaded");
        // Another device asks for it: it lands and is reported as arrived.
        let (_dir2, other, other_books, other_root) = library_with(&[]);
        assert_eq!(run(&other, &other_books, &[&via], &Job::Download { fingerprint: fp.clone() }).1.arrived, [fp]);
        assert!(other_root.join("Unknown Author/Book.epub").is_file());
    }

}
