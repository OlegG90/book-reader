//! The sync engine is SyncKit's (see its spec, §5): one worker thread that
//! keeps the sync work as jobs in `synckit.json`, retries each failure with a
//! growing wait, holds book files on metered networks, and runs the startup
//! pull once per start. This module is Book Reader's side of it: its datasets,
//! what each job does, what the library and the catalogs are compared with,
//! and what the windows hear. Windows report what happened (a position moved,
//! a book closed, a download was asked for) by queueing jobs.

use super::{book_stores, book_transfer_allowed, cloud_books, enabled, latest_of, pull_all_clouds, pull_book_from_cloud, push_book_to_cloud, transports, BookKey, Transport};
use crate::catalog_cmds::catalogs_changed;
use crate::catalog_sync;
use crate::library_cmds::{delete_library_file, library_root, LibraryBooks};
use crate::cloud::BookRecord;
use crate::library::Entry;
use crate::store::{Job, Store};
use std::collections::{BTreeSet, HashMap, HashSet};
use crate::sync_error::{Kind, SyncError};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};
use synckit::{Action, Dataset, StoreError};
use tauri::{AppHandle, Emitter, Manager};

/// How often the library and the catalogs are compared with the clouds with
/// nothing asking: another device may have changed them meanwhile.
const RECONCILE: Duration = Duration::from_secs(10 * 60);
/// Up to this much the engine downloads new cloud books by itself; more
/// waits for the reader's yes (the library's download offer).
const AUTO_BOOKS: usize = 10;
const AUTO_BYTES: u64 = 100 * 1024 * 1024;
/// The app coming back reads the clouds at most this often: every cloud's
/// positions and catalogs are read whole each time.
const COME_BACK_MS: u64 = 60_000;
/// Old removal records are looked for at most this often.
const TIDY_MS: u64 = 24 * 60 * 60 * 1000;
/// The longest a closing app waits for the positions it owes: the window
/// gives closing as long (`SYNC_ON_CLOSE_MS`).
const CLOSE_WAIT: Duration = Duration::from_secs(3);

/// Book Reader's datasets: a position per transport; book files (held on
/// metered networks); the books' removals from the clouds, with the library
/// compared on a timer; the list of catalogs, compared on a timer.
const POSITIONS: &str = "positions";
const BOOK_FILES: &str = "book-files";
const BOOKS: &str = "books";
const CATALOGS: &str = "catalogs";

/// The datasets as SyncKit's engine knows them. Positions go at once: a
/// window already sends them only when the reader stops turning pages.
fn datasets() -> Vec<Dataset> {
    vec![
        Dataset { name: POSITIONS, settle: Duration::ZERO, wifi_only: false, reconcile_every: None },
        Dataset { name: BOOK_FILES, settle: Duration::ZERO, wifi_only: true, reconcile_every: None },
        Dataset { name: BOOKS, settle: Duration::ZERO, wifi_only: false, reconcile_every: Some(RECONCILE) },
        Dataset { name: CATALOGS, settle: Duration::ZERO, wifi_only: false, reconcile_every: Some(RECONCILE) },
    ]
}

/// A job as SyncKit's engine keeps it. Positions are per transport; book
/// work goes across the clouds, as before.
pub(crate) fn to_kit(job: &Job) -> synckit::Job {
    match job {
        Job::Position { transport, fingerprint, document, cfi, fraction } => synckit::Job::new(POSITIONS, Action::Push)
            .key(fingerprint.as_str())
            .store(transport.as_str())
            .payload(serde_json::json!({ "document": document, "cfi": cfi, "fraction": fraction })),
        Job::Upload { fingerprint } => synckit::Job::new(BOOK_FILES, Action::Upload).key(fingerprint.as_str()),
        Job::Download { fingerprint } => synckit::Job::new(BOOK_FILES, Action::Download).key(fingerprint.as_str()),
        Job::Remove { fingerprint } => synckit::Job::new(BOOKS, Action::Remove).key(fingerprint.as_str()),
    }
}

/// Keeps a job in the config's outbox for the next start; the same work
/// already waiting is replaced, as in the engine's own queue.
fn keep_in_outbox(outbox: &mut Vec<crate::store::Pending>, job: Job) {
    let kit = to_kit(&job);
    outbox.retain(|p| !to_kit(&p.job).same_work(&kit));
    outbox.push(crate::store::Pending { job, attempts: 0, not_before: 0, no_room: false });
}

/// The job a kept SyncKit job is, if Book Reader knows it.
pub(crate) fn from_kit(job: &synckit::Job) -> Option<Job> {
    let fingerprint = job.key.clone()?;
    Some(match (job.dataset.as_str(), job.action) {
        (POSITIONS, Action::Push) => Job::Position {
            transport: job.store.clone()?,
            fingerprint,
            document: job.payload["document"].as_str()?.to_string(),
            cfi: job.payload["cfi"].as_str()?.to_string(),
            fraction: job.payload["fraction"].as_f64()?,
        },
        (BOOK_FILES, Action::Upload) => Job::Upload { fingerprint },
        (BOOK_FILES, Action::Download) => Job::Download { fingerprint },
        (BOOKS, Action::Remove) => Job::Remove { fingerprint },
        _ => return None,
    })
}

/// What one try of a job came to.
#[derive(Debug, PartialEq)]
pub(super) enum Verdict {
    /// Done, or nothing left to do (the transport is off or has no login).
    Done,
    /// Failed; tried again later, the wait set by the failure's kind.
    Retry(SyncError),
}

/// A try's verdict in SyncKit's terms, which set the retry: a turned-down
/// login waits for the reader, a full cloud waits without giving up.
fn kit_result(verdict: Verdict) -> Result<(), StoreError> {
    match verdict {
        Verdict::Done => Ok(()),
        Verdict::Retry(e) => Err(e.into()),
    }
}

/// Removes a book from every cloud that holds it; done when none does. A
/// connected cloud that can't be read counts as failed, so the removal
/// reaches it later. Until then the book stays in Removed books, so it is
/// never downloaded back meanwhile.
fn remove_everywhere(store: &Store, transports: &[&dyn Transport], fingerprint: &str) -> Verdict {
    let mut failed = None;
    for t in book_stores(store, transports) {
        let Some(books) = t.books() else {
            failed = Some(SyncError::offline(format!("{} could not be read.", t.id())));
            continue;
        };
        let Some(record) = books.get(fingerprint).filter(|r| r.removed.is_none()) else { continue };
        if let Err(e) = t.remove_book(store, fingerprint, record) {
            failed = Some(e);
        }
    }
    if failed.is_none() {
        let _ = store.update(|s| {
            s.removed_here.remove(fingerprint);
        });
    }
    failed.map_or(Verdict::Done, Verdict::Retry)
}

/// What a round knows of the clouds and what it brought: books that arrived
/// from a cloud, and whether any book went up (the clouds then hold more than
/// the engine knew).
#[derive(Debug, Default, PartialEq)]
pub(super) struct Outcome {
    pub(super) arrived: Vec<String>,
    pub(super) uploaded: bool,
    /// Clouds found full this round: its other uploads don't send them books
    /// only to be refused, and wait for space instead.
    pub(super) full: BTreeSet<String>,
    /// Clouds whose login was turned down: book files skip them until they are
    /// connected again, when a reconcile queues what they lack.
    pub(super) blocked: BTreeSet<String>,
}

impl Outcome {
    /// The transports a book file may go to or come from now.
    fn open<'a>(&self, transports: &[&'a dyn Transport], uploading: bool) -> Vec<&'a dyn Transport> {
        transports.iter().copied().filter(|t| !self.blocked.contains(t.id()) && !(uploading && self.full.contains(t.id()))).collect()
    }
}

/// Tries one job, noting in `outcome` what it brought.
pub(super) fn work(store: &Store, books: &LibraryBooks, transports: &[&dyn Transport], job: &Job, outcome: &mut Outcome) -> Verdict {
    match job {
        Job::Position { transport, fingerprint, document, cfi, fraction } => {
            let Some(t) = transports.iter().find(|t| t.id() == transport) else { return Verdict::Done };
            if !enabled(store, *t) {
                return Verdict::Done;
            }
            match t.push(store, &BookKey { document, fingerprint }, cfi, *fraction) {
                Ok(()) => Verdict::Done,
                Err(e) if e.kind == Kind::NotConnected => Verdict::Done,
                Err(e) => Verdict::Retry(e),
            }
        }
        Job::Upload { fingerprint } => {
            // A cloud already found full this round may lack the book: the
            // upload waits for space with it.
            let held_full = book_stores(store, transports).iter().any(|t| outcome.full.contains(t.id()));
            let open = outcome.open(transports, true);
            match push_book_to_cloud(store, books, &open, fingerprint, &mut outcome.full) {
                Ok(pushed) => {
                    outcome.uploaded |= pushed;
                    if held_full {
                        Verdict::Retry(SyncError::new(Kind::NoSpace, "A cloud is full."))
                    } else {
                        Verdict::Done
                    }
                }
                Err(e) => Verdict::Retry(e),
            }
        }
        Job::Download { fingerprint } => match pull_book_from_cloud(store, &outcome.open(transports, false), fingerprint) {
            Ok(landed) => {
                if landed {
                    outcome.arrived.push(fingerprint.clone());
                }
                Verdict::Done
            }
            Err(message) => Verdict::Retry(SyncError::new(Kind::Other, message)),
        },
        Job::Remove { fingerprint } => remove_everywhere(store, transports, fingerprint),
    }
}

/// What a reconcile changed in the library, and learned of the clouds.
#[derive(Debug, Default, PartialEq)]
pub(super) struct Reconciled {
    /// The work found: uploads and downloads, queued unless already waiting.
    pub(super) jobs: Vec<Job>,
    /// Library books removed from the clouds on another device, moved out here.
    pub(super) moved_out: usize,
    /// What it learned of the clouds; `None` when no cloud could be read
    /// (offline), so what was known stays.
    pub(super) known: Option<Known>,
}

/// What each library book needs: an upload (a cloud lacks it, or it came
/// back after its removal), or to leave this library (another device removed
/// it from the clouds after it came here). Returns the uploads' fingerprints
/// and the books to move out.
/// A book found by the library's first scan carries its file's date, which
/// says nothing about when it came to this device; for removals it counts as
/// arriving at that first scan (`since`), so a copied-in old collection never
/// loses books removed before it arrived.
pub(super) fn sort_library(
    library: &[Entry],
    per_cloud: &[HashMap<String, BookRecord>],
    latest: &HashMap<String, BookRecord>,
    since: u64,
) -> (Vec<String>, Vec<Entry>) {
    let mut uploads = Vec::new();
    let mut moved_out = Vec::new();
    for entry in library {
        let arrived = entry.added.max(since);
        match latest.get(&entry.fingerprint) {
            Some(record) if record.removed.is_some_and(|at| at >= arrived) => moved_out.push(entry.clone()),
            _ if per_cloud.iter().any(|books| books.get(&entry.fingerprint).is_none_or(|r| r.removed.is_some())) => {
                uploads.push(entry.fingerprint.clone());
            }
            _ => {}
        }
    }
    (uploads, moved_out)
}

/// Compares the library with the clouds (see Library sync in the spec):
/// - books the clouds lack (or a book added again after its removal) are
///   queued for upload;
/// - new cloud books are queued for download when there are few of them (more
///   wait for the reader's yes); books removed here on purpose never are;
/// - books another device removed from the clouds after they came here go
///   the way Delete from library does (the Recycle Bin on Windows);
/// - Removed books forgets books the clouds no longer hold.
pub(super) fn reconcile(store: &Store, books: &LibraryBooks, transports: &[&dyn Transport]) -> Reconciled {
    let Ok(root) = library_root(store) else { return Reconciled::default() };
    let per_cloud = cloud_books(store, transports);
    let Some(latest) = latest_of(&per_cloud) else { return Reconciled::default() };
    let library = books.snapshot(store, &root);
    let removed_here = store.read(|s| s.removed_here.clone());
    let since = store.read(|s| s.library_since.as_ref().filter(|(at, _)| *at == root).map_or(0, |(_, t)| *t));
    let (mut uploads, moved_out) = sort_library(&library, &per_cloud, &latest, since);
    // Books being read go up first, then the newest added.
    let positions = store.read(|s| s.positions.clone());
    let added: HashMap<&str, u64> = library.iter().map(|e| (e.fingerprint.as_str(), e.added)).collect();
    let reading = |f: &String| positions.get(f).is_some_and(|p| p.fraction > 0.0 && !p.finished());
    uploads.sort_by_key(|f| (!reading(f), std::cmp::Reverse(added.get(f.as_str()).copied().unwrap_or(0))));
    let mut jobs: Vec<Job> = uploads.into_iter().map(|fingerprint| Job::Upload { fingerprint }).collect();
    let in_clouds: BTreeSet<String> = library
        .iter()
        .filter(|e| per_cloud.iter().all(|books| books.get(&e.fingerprint).is_some_and(|r| r.removed.is_none())))
        .map(|e| e.fingerprint.clone())
        .collect();
    let space: HashMap<String, (u64, u64)> = book_stores(store, transports).iter().filter_map(|t| Some((t.id().to_string(), t.space()?))).collect();
    let local: BTreeSet<String> = library.iter().map(|b| b.fingerprint.clone()).collect();
    let missing = super::collect_missing(store, &latest, &local, &removed_here);
    if missing.len() <= AUTO_BOOKS && missing.iter().map(|m| m.size).sum::<u64>() <= AUTO_BYTES {
        jobs.extend(missing.into_iter().map(|m| Job::Download { fingerprint: m.fingerprint }));
    }
    let _ = store.update(|s| {
        // Removed books forgets only books removed from the clouds: a cloud
        // that couldn't be read, or a book not uploaded yet, keeps its entry.
        s.removed_here.retain(|fingerprint| latest.get(fingerprint).is_none_or(|r| r.removed.is_none()));
    });
    // As Delete from library does: Continue reading forgets the books too.
    let mut gone = HashSet::new();
    for entry in moved_out {
        if delete_library_file(&root, &entry.absolute(&root)).is_ok() {
            books.forget(&entry.path);
            gone.insert(entry.fingerprint);
        }
    }
    if !gone.is_empty() {
        let _ = store.update(|s| s.recent.retain(|r| !gone.contains(&r.fingerprint)));
    }
    Reconciled { jobs, moved_out: gone.len(), known: Some(Known { in_clouds, space, books: Some(latest) }) }
}

/// Forgets this device's removal records older than `synckit::KEEP_MS` in
/// each cloud that keeps books (see Devices gone quiet in the spec). Quiet: a cloud
/// that fails is tried again the next day.
fn tidy_removals(store: &Store, transports: &[&dyn Transport], now: u64) {
    for t in book_stores(store, transports) {
        let _ = t.tidy_removals(store, now);
    }
}

/// What the last reconcile learned of the clouds.
#[derive(Debug, Default, PartialEq)]
pub(super) struct Known {
    /// The library books every cloud holds.
    pub(super) in_clouds: BTreeSet<String>,
    /// Each cloud's used and total space by transport id.
    pub(super) space: HashMap<String, (u64, u64)>,
    /// The latest record of every book in the clouds; `None` until a
    /// reconcile has read them.
    pub(super) books: Option<HashMap<String, BookRecord>>,
}

/// The engine as the windows see it: SyncKit's engine once it runs, and what
/// the last reconcile learned.
#[derive(Default)]
pub(crate) struct SyncEngine {
    kit: OnceLock<synckit::Engine>,
    /// What the last reconcile learned.
    known: Mutex<Known>,
    /// The startup pull changed positions (for a window that started
    /// listening after it said so).
    pulled: AtomicBool,
    /// When the app coming back last read the clouds (ms).
    came_back: AtomicU64,
    /// When old removal records were last looked for (ms).
    tidied: AtomicU64,
}

/// Whether `every` ms have passed since `last` by `now`; if so, `last`
/// becomes `now`, so of two asking at once only one is told yes.
fn due(last: &AtomicU64, now: u64, every: u64) -> bool {
    let then = last.load(Ordering::SeqCst);
    now.saturating_sub(then) >= every && last.compare_exchange(then, now, Ordering::SeqCst, Ordering::SeqCst).is_ok()
}

/// Whether a position is still owed now: due, and its store not waiting for
/// the reader to sign in again. A position that failed waits for its next
/// try, so it is not owed until then.
fn owes_positions(outbox: &[synckit::Pending], now: u64, blocked: impl Fn(&str) -> bool) -> bool {
    outbox.iter().any(|p| p.job.dataset == POSITIONS && p.not_before <= now && p.job.store.as_deref().is_none_or(|store| !blocked(store)))
}

impl SyncEngine {
    /// Tells the worker to look at its jobs now.
    pub(crate) fn wake(&self) {
        if let Some(kit) = self.kit.get() {
            kit.wake();
        }
    }

    /// Queues jobs (the same work waiting is replaced, so only a book's newest
    /// position per transport is kept) and wakes the worker. When the engine
    /// isn't running, or its file could not be written, the jobs wait in the
    /// config's outbox instead, and the next start moves them over.
    pub(crate) fn queue(&self, store: &Store, jobs: impl IntoIterator<Item = Job>) {
        let jobs: Vec<Job> = jobs.into_iter().collect();
        let queued = self.kit.get().is_some_and(|kit| kit.queue(jobs.iter().map(to_kit)).is_ok());
        if !queued {
            let _ = store.update(|s| jobs.into_iter().for_each(|job| keep_in_outbox(&mut s.outbox, job)));
        }
    }

    /// The jobs waiting, and whether each last found a cloud full.
    pub(crate) fn pending(&self) -> Vec<(Job, bool)> {
        let Some(kit) = self.kit.get() else { return Vec::new() };
        kit.outbox().iter().filter_map(|p| Some((from_kit(&p.job)?, p.full))).collect()
    }

    /// Asks for the library to be compared with the clouds, and wakes the worker.
    pub(crate) fn request_reconcile(&self) {
        if let Some(kit) = self.kit.get() {
            kit.request_reconcile(BOOKS);
        }
    }

    /// Asks for the list of catalogs to be compared with the clouds, and wakes
    /// the worker.
    pub(crate) fn request_catalogs(&self) {
        if let Some(kit) = self.kit.get() {
            kit.request_reconcile(CATALOGS);
        }
    }

    /// The app came back to the front: whether it's time to read the clouds
    /// again, so a change made on another device meanwhile shows without
    /// waiting for the 10-minute round. True at most once a minute.
    pub(crate) fn come_back(&self, now: u64) -> bool {
        due(&self.came_back, now, COME_BACK_MS)
    }

    /// Whether it's time to look for old removal records again: at the first
    /// reconcile of a start, then once a day.
    fn tidy_due(&self, now: u64) -> bool {
        due(&self.tidied, now, TIDY_MS)
    }

    /// A store was signed in to or set up again (for KOSync: its catalog was
    /// saved): its jobs, stopped by a turned-down login, may go again, and
    /// the books it missed meanwhile are looked for.
    pub(crate) fn unblock(&self, store: &str) {
        if let Some(kit) = self.kit.get() {
            kit.unblock(store);
            kit.request_reconcile(BOOKS);
        }
    }

    /// What a store whose login was turned down said, while it waits to be
    /// connected again.
    pub(crate) fn blocked(&self, store: &str) -> Option<String> {
        match self.kit.get()?.store_state(store) {
            synckit::StoreState::SignIn { message } | synckit::StoreState::Certificate { message } => Some(message),
            _ => None,
        }
    }

    /// Sends the positions still owed, in the caller's thread: a closing
    /// window waits for them, as the worker dies with the app. Positions the
    /// worker is already sending to the same store are waited for too, up to
    /// `CLOSE_WAIT`.
    // SYNCKIT-CANDIDATE: run_now leaves out every job of a dataset and store
    // the worker's round works on and returns at once; a closing app needs a
    // way to wait for that work as well. `owes_positions` repeats SyncKit's own
    // check of what may run, and goes with this loop.
    pub(crate) fn run_positions(&self) {
        let Some(kit) = self.kit.get() else { return };
        let until = Instant::now() + CLOSE_WAIT;
        loop {
            kit.run_now(|job| job.dataset == POSITIONS);
            if !owes_positions(&kit.outbox(), synckit::now_ms(), |store| self.blocked(store).is_some()) || Instant::now() >= until {
                return;
            }
            std::thread::sleep(Duration::from_millis(25));
        }
    }

    /// The library books every readable cloud holds, as last learned.
    pub(crate) fn in_clouds(&self) -> BTreeSet<String> {
        self.known.lock().unwrap().in_clouds.clone()
    }

    /// A cloud's used and total space, as last learned.
    pub(crate) fn space(&self, cloud: &str) -> Option<(u64, u64)> {
        self.known.lock().unwrap().space.get(cloud).copied()
    }

    /// The clouds' latest records of these books, as the last reconcile
    /// learned them; `None` until a reconcile has read the clouds.
    pub(crate) fn known_cloud_books(&self, fingerprints: &BTreeSet<String>) -> Option<HashMap<String, BookRecord>> {
        let known = self.known.lock().unwrap();
        let books = known.books.as_ref()?;
        Some(fingerprints.iter().filter_map(|f| Some((f.clone(), books.get(f)?.clone()))).collect())
    }

    /// Whether the startup pull changed positions.
    pub(crate) fn pulled(&self) -> bool {
        self.pulled.load(Ordering::SeqCst)
    }
}

/// Book Reader's side of SyncKit's engine.
struct Work {
    app: AppHandle,
    /// What the current round brought, for the windows.
    outcome: Mutex<Outcome>,
}

impl synckit::Handler for Work {
    /// Does one job. The round's shared outcome is locked only to read what
    /// it knows and to add what the job brought, so a closing window's
    /// positions never wait for a book still downloading.
    fn run(&self, job: &synckit::Job) -> Result<(), StoreError> {
        // A job this version doesn't know has nothing to do.
        let Some(job) = from_kit(job) else { return Ok(()) };
        let store = self.app.state::<Store>();
        let books = self.app.state::<LibraryBooks>();
        let engine = self.app.state::<SyncEngine>();
        let transports = transports();
        let mut outcome = Outcome {
            full: self.outcome.lock().unwrap().full.clone(),
            blocked: transports.iter().map(|t| t.id()).filter(|id| engine.blocked(id).is_some()).map(String::from).collect(),
            ..Outcome::default()
        };
        let verdict = work(&store, &books, &transports, &job, &mut outcome);
        let mut shared = self.outcome.lock().unwrap();
        shared.arrived.extend(outcome.arrived);
        shared.uploaded |= outcome.uploaded;
        shared.full.extend(outcome.full);
        kit_result(verdict)
    }

    /// Book Reader queues each position for its transports itself.
    fn stores(&self, _dataset: &str) -> Vec<String> {
        Vec::new()
    }

    /// The library against the clouds, and the list of catalogs; quiet like
    /// the rest: a failure is in the settings, and the next time tries again.
    fn reconcile(&self, dataset: &str) -> Vec<synckit::Job> {
        let store = self.app.state::<Store>();
        match dataset {
            BOOKS => {
                let now = crate::clock::now_ms();
                if self.app.state::<SyncEngine>().tidy_due(now) {
                    tidy_removals(&store, &transports(), now);
                }
                let found = reconcile(&store, &self.app.state::<LibraryBooks>(), &transports());
                if found.moved_out > 0 {
                    let _ = self.app.emit("library-updated", ());
                }
                if let Some(known) = found.known {
                    *self.app.state::<SyncEngine>().known.lock().unwrap() = known;
                    let _ = self.app.emit("sync-states-changed", ());
                }
                found.jobs.iter().map(to_kit).collect()
            }
            CATALOGS => {
                if catalog_sync::sync(&store).unwrap_or(false) {
                    catalogs_changed(&self.app);
                }
                Vec::new()
            }
            _ => Vec::new(),
        }
    }

    /// Every cloud's positions, once per start; silent when offline, the
    /// normal no-network case.
    fn start(&self) {
        let (store, books) = (self.app.state::<Store>(), self.app.state::<LibraryBooks>());
        if pull_all_clouds(&store, &books, &transports()).is_ok_and(|updated| updated > 0) {
            self.app.state::<SyncEngine>().pulled.store(true, Ordering::SeqCst);
            let _ = self.app.emit("sync-positions-updated", ());
        }
    }

    /// Whether book files may move on this network now.
    fn files_allowed(&self) -> bool {
        book_transfer_allowed(&self.app.state::<Store>())
    }

    /// A store's state changed: the settings' rows show a turned-down login
    /// until it is connected again.
    fn event(&self, _event: synckit::Event) {
        let _ = self.app.emit("sync-states-changed", ());
    }

    /// Books that landed are announced; books that went up have the next
    /// round learn which clouds hold them now.
    fn ran(&self, _results: &[(synckit::Job, Result<(), StoreError>)]) {
        let outcome = std::mem::take(&mut *self.outcome.lock().unwrap());
        if !outcome.arrived.is_empty() {
            let _ = self.app.emit("sync-books-arrived", ());
        }
        if outcome.uploaded {
            self.app.state::<SyncEngine>().request_reconcile();
            let _ = self.app.emit("sync-states-changed", ());
        }
    }
}

/// Starts the engine; the store and the library must be managed already. Its
/// state file sits next to the app's config, and the device id stays the one
/// the clouds already know. Work an earlier version left in the config's
/// outbox moves into the engine's. The windows hear `sync-positions-updated`
/// after the startup pull changed positions, `catalogs-changed` when another
/// device changed the catalogs, and `sync-books-arrived` when downloaded
/// books land in the library.
pub(crate) fn start(app: &AppHandle) {
    app.manage(SyncEngine::default());
    let store = app.state::<Store>();
    let Ok(device_id) = super::device_id(&store) else { return };
    let work = Arc::new(Work { app: app.clone(), outcome: Mutex::default() });
    let kit = match synckit::Engine::start(&store.dir(), Some(&device_id), datasets(), work) {
        Ok(kit) => kit,
        Err(e) => return eprintln!("The sync engine could not start: {e}"),
    };
    let owed = store.read(|s| s.outbox.iter().map(|p| to_kit(&p.job)).collect::<Vec<_>>());
    // The config keeps them until the engine's file holds them.
    if !owed.is_empty() && kit.queue(owed).is_ok() {
        let _ = store.update(|s| s.outbox.clear());
    }
    let _ = app.state::<SyncEngine>().kit.set(kit);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn coming_back_reads_the_clouds_at_most_once_a_minute() {
        let engine = SyncEngine::default();
        assert!(engine.come_back(100_000));
        assert!(!engine.come_back(130_000), "half a minute later");
        assert!(engine.come_back(160_000));
    }

    #[test]
    fn a_closing_app_waits_only_for_positions_that_can_go_now() {
        let pending = |job: synckit::Job, not_before| synckit::Pending { job, attempts: 0, not_before, full: false };
        let position = |store: &str| synckit::Job::new(POSITIONS, Action::Push).key("fp").store(store);
        let blocked = |store: &str| store == "dropbox";
        assert!(owes_positions(&[pending(position("kosync"), 10)], 10, blocked), "due, or the worker is sending it");
        assert!(!owes_positions(&[pending(position("kosync"), 11)], 10, blocked), "it failed and waits for its next try");
        assert!(!owes_positions(&[pending(position("dropbox"), 0)], 10, blocked), "its store waits for a sign-in");
        assert!(!owes_positions(&[pending(synckit::Job::new(BOOK_FILES, Action::Upload).key("fp"), 0)], 10, blocked), "a book file is not waited for");
    }

    #[test]
    fn every_job_survives_the_engines_keeping() {
        let jobs = [
            Job::Position { transport: "kosync".into(), fingerprint: "fp".into(), document: "doc".into(), cfi: "epubcfi(/6/2)".into(), fraction: 0.5 },
            Job::Upload { fingerprint: "fp".into() },
            Job::Download { fingerprint: "fp".into() },
            Job::Remove { fingerprint: "fp".into() },
        ];
        for job in jobs {
            let kept: synckit::Job = serde_json::from_value(serde_json::to_value(to_kit(&job)).unwrap()).unwrap();
            assert_eq!(from_kit(&kept), Some(job));
        }
        assert_eq!(from_kit(&synckit::Job::new("bookmarks", Action::Push).key("x")), None, "a later version's job is passed over");
    }

    #[test]
    fn positions_are_per_transport_and_book_files_wait_for_wi_fi() {
        let a = to_kit(&Job::Position { transport: "kosync".into(), fingerprint: "fp".into(), document: "d".into(), cfi: "a".into(), fraction: 0.1 });
        let b = to_kit(&Job::Position { transport: "dropbox".into(), fingerprint: "fp".into(), document: "d".into(), cfi: "a".into(), fraction: 0.1 });
        assert!(!a.same_work(&b));
        let files: Vec<_> = datasets().into_iter().filter(|d| d.wifi_only).map(|d| d.name).collect();
        assert_eq!(files, [BOOK_FILES]);
        assert_eq!(to_kit(&Job::Upload { fingerprint: "fp".into() }).dataset, BOOK_FILES);
        assert_eq!(to_kit(&Job::Remove { fingerprint: "fp".into() }).dataset, BOOKS, "a removal moves no file");
    }

    #[test]
    fn the_config_keeps_only_the_newest_of_the_same_work() {
        let at = |cfi: &str| Job::Position { transport: "kosync".into(), fingerprint: "fp".into(), document: "d".into(), cfi: cfi.into(), fraction: 0.1 };
        let mut outbox = Vec::new();
        keep_in_outbox(&mut outbox, at("a"));
        keep_in_outbox(&mut outbox, Job::Upload { fingerprint: "fp".into() });
        keep_in_outbox(&mut outbox, at("b"));
        let jobs: Vec<_> = outbox.into_iter().map(|p| p.job).collect();
        assert_eq!(jobs, [Job::Upload { fingerprint: "fp".into() }, at("b")]);
    }

    #[test]
    fn a_verdict_keeps_its_meaning_for_the_retries() {
        let retry = |kind| Verdict::Retry(SyncError::new(kind, "said"));
        assert!(kit_result(Verdict::Done).is_ok());
        assert_eq!(kit_result(retry(Kind::NoSpace)).unwrap_err().kind, synckit::Kind::Full);
        let refused = kit_result(retry(Kind::Rejected)).unwrap_err();
        assert_eq!((refused.kind, refused.message.as_str()), (synckit::Kind::SignIn, "said"), "the store's own words reach the settings");
        assert_eq!(kit_result(retry(Kind::NotConnected)).unwrap_err().kind, synckit::Kind::NotConnected);
        let slow = SyncError { retry_after: Some(std::time::Duration::from_secs(600)), ..SyncError::new(Kind::RateLimited, "slow") };
        assert_eq!(kit_result(Verdict::Retry(slow)).unwrap_err().kind, synckit::Kind::RateLimited { after: Some(std::time::Duration::from_secs(600)) });
    }
}
