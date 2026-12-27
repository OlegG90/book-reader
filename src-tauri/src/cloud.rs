//! What the cloud transports (Dropbox, OneDrive, Google Drive, a WebDAV
//! server, a folder) share. Each cloud is a `CloudStore`: a flat folder of
//! named files, which SyncKit reaches with its own login. On top of that,
//! written once here: the fingerprint-keyed positions file and the book
//! manifest in the shapes Book Reader released (SyncKit's classes merge
//! them), book files, and a slot for the last failure each cloud shows in
//! the settings.

use crate::kosync;
use crate::platform::{Active, Platform};
use crate::modules;
use crate::store::{Position, State};
use crate::sync_error::{Kind, SyncError};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::sync::{Mutex, MutexGuard, PoisonError};
use synckit::{Format, Layout, Member, Precondition, Register, Revision, StoreError};

/// One cloud as the sync code sees it: named files in the app's own folder,
/// reached through its login. Each cloud only knows its HTTP;
/// what lives in the files is the same everywhere (see the functions below).
pub trait CloudStore: Sync {
    /// The transport id ("dropbox", "google") that the frontend's pending set names.
    fn id(&self) -> &'static str;
    /// The Modules switch that turns the cloud off.
    fn module(&self) -> &'static str;
    /// Where the refresh token is kept in the credential store.
    fn token_id(&self) -> &'static str;
    /// The cloud's name in messages ("Dropbox", "Google Drive").
    fn label(&self) -> &'static str;
    /// A file's bytes by name; `None` when the cloud has no such file.
    fn get(&self, name: &str) -> Result<Option<Vec<u8>>, SyncError>;
    /// Writes a file by name, creating it or replacing what is there.
    fn put(&self, name: &str, bytes: &[u8]) -> Result<(), SyncError>;
    /// The names of the files whose name starts with `prefix` ("" lists
    /// every file); an app folder not made yet lists nothing.
    fn list(&self, prefix: &str) -> Result<Vec<String>, SyncError>;
    /// Deletes a file by name; a file that isn't there is no failure.
    fn delete(&self, name: &str) -> Result<(), SyncError>;
    /// How much of the account is used and how much there is (bytes);
    /// `None` when the cloud doesn't say (no limit).
    fn space(&self) -> Result<Option<(u64, u64)>, SyncError> {
        Ok(None)
    }
    /// The cloud's last failure, for the settings.
    fn errors(&self) -> &ErrorSlot;

    /// Whether a refresh token is kept (a login happened).
    fn connected(&self) -> bool {
        Active::has_password(self.token_id())
    }

    /// Whether what the reader does in books goes through this cloud while it
    /// is connected: its module and Progress sync are on.
    fn carries_reading(&self, state: &State) -> bool {
        !modules::is_off(state, modules::id::PROGRESS_SYNC) && !modules::is_off(state, self.module())
    }

    /// Whether file calls can go: `NotConnected` when no login is kept.
    fn ready(&self) -> Result<(), SyncError>;

}

/// Each device writes only its own files in a cloud's app folder, so two
/// devices never overwrite each other: `positions-<device id>.json`,
/// `books-<device id>.json`, `catalogs-<device id>.json` and
/// `corrections-<device id>.json`. Readers merge
/// every device's file, and the shared files earlier versions wrote
/// (`sync-state.json`, `sync-books.json`), still read so nothing they hold
/// is lost, and never written again.
fn layout(prefix: &str, legacy: Option<&str>) -> Layout {
    Layout { prefix: prefix.into(), suffix: ".json".into(), legacy: legacy.map(String::from) }
}

/// Where the positions files are.
fn positions_layout() -> Layout {
    layout("positions-", Some("sync-state.json"))
}

/// Where the book manifests are.
fn books_layout() -> Layout {
    layout("books-", Some("sync-books.json"))
}

/// Where the lists of catalogs are.
pub fn catalogs_layout() -> Layout {
    layout("catalogs-", None)
}

/// Where the corrections are.
pub fn corrections_layout() -> Layout {
    layout("corrections-", None)
}

/// The positions file's envelope version.
const POSITIONS_VERSION: u32 = 1;
/// The book manifest's envelope version.
const BOOKS_VERSION: u32 = 1;

/// A cloud that is ready, as SyncKit's classes reach a store: a flat
/// folder that writes without conditions (only a device's own file is
/// written, so none are needed).
struct Bound<'a> {
    cloud: &'a dyn CloudStore,
}

impl<'a> Bound<'a> {
    /// The cloud, signed in; fails when it has no login.
    fn of(cloud: &'a dyn CloudStore) -> Result<Self, SyncError> {
        cloud.ready()?;
        Ok(Bound { cloud })
    }
}

impl synckit::Store for Bound<'_> {
    /// The cloud's id, as the settings and the engine name it.
    fn id(&self) -> &'static str {
        self.cloud.id()
    }

    /// The cloud's name, for messages.
    fn label(&self) -> &'static str {
        self.cloud.label()
    }

    /// What the cloud offers SyncKit: no conditional writes and no quota through
    /// this adapter, and it needs the network.
    fn caps(&self) -> synckit::Caps {
        synckit::Caps { conditional: synckit::Conditional::None, quota: false, needs_network: true }
    }

    /// The files whose names start with `dir`; no revisions or sizes come back.
    fn list(&self, dir: &str) -> Result<Vec<synckit::Entry>, StoreError> {
        let names = self.cloud.list(dir)?;
        Ok(names.into_iter().map(|name| synckit::Entry { name, revision: None, size: 0 }).collect())
    }

    /// A file's bytes, with a revision taken from its content.
    fn get(&self, path: &str) -> Result<(Vec<u8>, Revision), StoreError> {
        let bytes = self.cloud.get(path)?.ok_or_else(|| StoreError::new(synckit::Kind::NotFound, format!("{path} is not in {}", self.cloud.label())))?;
        let revision = Revision::of_content(&bytes);
        Ok((bytes, revision))
    }

    /// Writes a file whole; the cloud can't check a precondition.
    fn put(&self, path: &str, data: &[u8], _when: Precondition) -> Result<Revision, StoreError> {
        self.cloud.put(path, data)?;
        Ok(Revision::of_content(data))
    }

    /// Deletes a file; the cloud can't check a precondition.
    fn delete(&self, path: &str, _when: Precondition) -> Result<(), StoreError> {
        Ok(self.cloud.delete(path)?)
    }

    /// Space is asked of the cloud elsewhere, so none is reported here.
    fn quota(&self) -> Result<Option<synckit::Quota>, StoreError> {
        Ok(None)
    }
}

/// The positions file as Book Reader writes it, `{ version, positions:
/// { fingerprint: record } }`: a register per book, its writer's device id
/// telling apart two saved in the same millisecond.
struct PositionsFile;

impl Format<Register> for PositionsFile {
    /// The positions in a device's file, each a register keyed by book.
    fn parse(&self, bytes: &[u8]) -> Result<Vec<Register>, String> {
        let file: SyncFile = serde_json::from_slice(bytes).map_err(|e| format!("positions file is not ours: {e}"))?;
        file.positions
            .into_iter()
            .map(|(key, record)| {
                let (time, device) = (record.time, record.device_id.clone());
                Ok(Register { key, value: serde_json::to_value(record).map_err(|e| e.to_string())?, time, device })
            })
            .collect()
    }

    /// A device's positions as the file released versions read.
    fn render(&self, records: &[Register]) -> Result<Vec<u8>, String> {
        let positions = records.iter().map(|r| Ok((r.key.clone(), remote_record(r)?))).collect::<Result<_, String>>()?;
        serde_json::to_vec(&SyncFile { version: POSITIONS_VERSION, positions }).map_err(|e| e.to_string())
    }
}

/// A register's position record.
fn remote_record(register: &Register) -> Result<RemoteRecord, String> {
    serde_json::from_value(register.value.clone()).map_err(|e| e.to_string())
}

/// The book manifest as Book Reader writes it, `{ version, books:
/// { fingerprint: record } }`: a member per book, there until removed.
struct BooksFile;

impl Format<Member> for BooksFile {
    /// The books in a device's manifest, each a member keyed by book.
    fn parse(&self, bytes: &[u8]) -> Result<Vec<Member>, String> {
        parse_manifest(bytes)?
            .into_iter()
            .map(|(key, record)| {
                let (added, removed) = (record.added, record.removed);
                Ok(Member { key, added, removed, device: String::new(), data: serde_json::to_value(record).map_err(|e| e.to_string())? })
            })
            .collect()
    }

    /// A device's books as the manifest released versions read.
    fn render(&self, members: &[Member]) -> Result<Vec<u8>, String> {
        render_manifest(&members.iter().map(|m| Ok((m.key.clone(), book_record(m)?))).collect::<Result<_, String>>()?)
    }
}

/// A member's book record.
fn book_record(member: &Member) -> Result<BookRecord, String> {
    serde_json::from_value(member.data.clone()).map_err(|e| e.to_string())
}

/// Members by key, as book records.
fn book_records(members: impl IntoIterator<Item = (String, Member)>) -> Result<HashMap<String, BookRecord>, SyncError> {
    members.into_iter().map(|(key, member)| Ok((key, book_record(&member).map_err(SyncError::data)?))).collect()
}


/// Every cloud, in merge order: the stores SyncKit gives (none in a build
/// without it).
pub fn stores() -> Vec<&'static dyn CloudStore> {
    crate::kit_stores::stores()
}

/// Records a cloud call's outcome for the settings. A cloud without a login
/// has nothing to report.
fn settle<T>(store: &dyn CloudStore, result: Result<T, SyncError>) -> Result<T, SyncError> {
    match &result {
        Err(e) if e.kind == Kind::NotConnected => result,
        _ => store.errors().track(result),
    }
}

/// Every device's positions, merged newest per book: `None` when no device
/// ever wrote one. A device's file also holds positions it took from others,
/// still under their writer, so a tie is the same record. Another device's
/// broken file is passed over, so it never stops the rest.
fn all_positions(store: &dyn CloudStore) -> Result<Option<HashMap<String, RemoteRecord>>, SyncError> {
    let Some(merged) = synckit::registers(&Bound::of(store)?, &positions_layout(), &PositionsFile)? else { return Ok(None) };
    let records = merged.into_iter().map(|(key, register)| Ok((key, remote_record(&register).map_err(SyncError::data)?)));
    Ok(Some(records.collect::<Result<_, SyncError>>()?))
}

/// The cloud's positions from every device, if any device ever synced; a
/// dead cloud reports nothing (its failure goes to the settings).
pub fn remote_positions(store: &dyn CloudStore) -> Option<HashMap<String, RemoteRecord>> {
    settle(store, all_positions(store)).ok().flatten()
}

/// The open book's position in the cloud, in KOSync's shape (time in
/// seconds) so it merges with the other transports' answers; a dead cloud
/// reports nothing instead of failing the pull.
pub fn pull(store: &dyn CloudStore, fingerprint: &str) -> Option<kosync::Progress> {
    remote_positions(store)?.remove(fingerprint).map(|r| kosync::Progress {
        progress: r.cfi,
        percentage: r.fraction,
        device: r.device,
        device_id: r.device_id,
        timestamp: r.time / 1000,
    })
}

/// Held while this device writes its own positions file, and while it writes
/// its own manifest: forgetting devices changes both, and must not cross a
/// push or an upload that writes them from what it read before.
static POSITIONS_FILE: Mutex<()> = Mutex::new(());
static BOOKS_FILE: Mutex<()> = Mutex::new(());

/// Waits for the other writers of a file of this device's, and keeps them out.
pub fn hold(file: &'static Mutex<()>) -> MutexGuard<'static, ()> {
    file.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Writes this device's positions file: every local position (read once the
/// file is free), with the open book's new one, stamped with this device.
/// Only this device writes it, so nothing needs reading first.
pub fn push(
    store: &dyn CloudStore,
    local: impl FnOnce() -> HashMap<String, Position>,
    fingerprint: &str,
    cfi: &str,
    fraction: f64,
    device: &str,
    device_id: &str,
) -> Result<(), SyncError> {
    let _held = hold(&POSITIONS_FILE);
    let mut local = local();
    local.insert(fingerprint.into(), Position { cfi: cfi.into(), fraction, time: crate::clock::now_ms(), by: None });
    write_positions(store, &local, device, device_id)
}

/// Writes this device's positions file from the local positions, each under
/// the device that saved it. The caller holds `POSITIONS_FILE`.
fn write_positions(store: &dyn CloudStore, local: &HashMap<String, Position>, device: &str, device_id: &str) -> Result<(), SyncError> {
    let pushed = (|| {
        let bound = Bound::of(store)?;
        let mine = own_records(local, device, device_id)
            .into_iter()
            .map(|(key, record)| {
                let (time, device) = (record.time, record.device_id.clone());
                Ok(Register { key, value: serde_json::to_value(record).map_err(|e| SyncError::data(e.to_string()))?, time, device })
            })
            .collect::<Result<Vec<_>, SyncError>>()?;
        Ok(synckit::write_own(&bound, &positions_layout(), device_id, &PositionsFile, &mine)?)
    })();
    settle(store, pushed)
}

/// What every device recorded about each book, the latest event winning: an
/// upload, or a removal from the clouds (`removed`). `None` when no device
/// ever uploaded a book. Another device's broken manifest is passed over.
fn all_books(bound: &Bound) -> Result<Option<HashMap<String, BookRecord>>, SyncError> {
    synckit::members(bound, &books_layout(), &BooksFile)?.map(book_records).transpose()
}

/// Every book the cloud knows, removed ones included (`removed` set): `None`
/// when no book was ever uploaded, an error when the cloud could not be read
/// (never mistaken for an empty one).
pub fn book_events(store: &dyn CloudStore) -> Result<Option<HashMap<String, BookRecord>>, SyncError> {
    all_books(&Bound::of(store)?)
}

/// The books the cloud holds now (removed ones left out); `None` and errors
/// as in `book_events`.
pub fn manifest(store: &dyn CloudStore) -> Result<Option<HashMap<String, BookRecord>>, SyncError> {
    Ok(book_events(store)?.map(|mut books| {
        books.retain(|_, record| record.removed.is_none());
        books
    }))
}

/// Every book the cloud knows, removed ones included: none for a cloud no
/// device wrote a list of books to yet. `None` when the cloud couldn't be read,
/// or none of the lists it has (the failure goes to the settings), so it is
/// never taken for an empty one.
pub fn book_manifest(store: &dyn CloudStore) -> Option<HashMap<String, BookRecord>> {
    let read = book_events(store).and_then(|books| match books {
        Some(books) => Ok(books),
        None if books_layout().files(&store.list("")?).is_empty() => Ok(HashMap::new()),
        None => Err(SyncError::data(format!("The lists of books in {} are broken.", store.label()))),
    });
    settle(store, read).ok()
}

/// Every device's file of a layout in the cloud, whole, by name; `None` when
/// the cloud couldn't be read whole (its failure goes to the settings). A file
/// that went after the listing is empty, as a broken one: what it said isn't known.
pub fn device_files(store: &dyn CloudStore, layout: &Layout) -> Option<HashMap<String, Vec<u8>>> {
    let read = store.ready().and_then(|()| {
        let mut files = HashMap::new();
        for name in layout.files(&store.list("")?) {
            let body = store.get(&name)?.unwrap_or_default();
            files.insert(name, body);
        }
        Ok(files)
    });
    settle(store, read).ok()
}

/// A cloud's files as `device_files` read them, for SyncKit to merge: the app
/// then judges the same bytes, without asking the cloud again. Only for reading.
pub struct ReadFiles<'a> {
    pub cloud: &'a dyn CloudStore,
    /// `None` when the cloud couldn't be read.
    pub files: Option<HashMap<String, Vec<u8>>>,
}

impl synckit::Store for ReadFiles<'_> {
    /// The cloud's id.
    fn id(&self) -> &'static str {
        self.cloud.id()
    }

    /// The cloud's name, for messages.
    fn label(&self) -> &'static str {
        self.cloud.label()
    }

    /// Nothing is asked of the network any more.
    fn caps(&self) -> synckit::Caps {
        synckit::Caps { conditional: synckit::Conditional::None, quota: false, needs_network: false }
    }

    /// Every file that was read; fails when the cloud couldn't be.
    fn list(&self, _dir: &str) -> Result<Vec<synckit::Entry>, StoreError> {
        let files = self.files.as_ref().ok_or_else(|| StoreError::new(synckit::Kind::Offline, format!("{} couldn't be read", self.label())))?;
        Ok(files.iter().map(|(name, body)| synckit::Entry { name: name.clone(), revision: None, size: body.len() as u64 }).collect())
    }

    /// A file's bytes as they were read.
    fn get(&self, path: &str) -> Result<(Vec<u8>, Revision), StoreError> {
        let body = self.files.as_ref().and_then(|files| files.get(path)).ok_or_else(|| StoreError::new(synckit::Kind::NotFound, format!("{path} is not in {}", self.label())))?;
        Ok((body.clone(), Revision::of_content(body)))
    }

    /// Never written through this.
    fn put(&self, _path: &str, _data: &[u8], _when: Precondition) -> Result<Revision, StoreError> {
        Err(StoreError::new(synckit::Kind::Unsupported, "These files are only for reading".to_string()))
    }

    /// Never deleted through this.
    fn delete(&self, _path: &str, _when: Precondition) -> Result<(), StoreError> {
        Err(StoreError::new(synckit::Kind::Unsupported, "These files are only for reading".to_string()))
    }

    /// Space is asked of the cloud elsewhere.
    fn quota(&self) -> Result<Option<synckit::Quota>, StoreError> {
        Ok(None)
    }
}

/// Writes this device's own file of a layout, under its `own` name.
pub fn put_file(store: &dyn CloudStore, name: &str, body: &[u8]) -> Result<(), SyncError> {
    settle(store, store.ready().and_then(|()| store.put(name, body)))
}

/// A book file by its cloud name; `None` when the cloud never saw it.
pub fn download_book(store: &dyn CloudStore, remote_name: &str) -> Result<Option<Vec<u8>>, SyncError> {
    settle(store, store.ready().and_then(|()| store.get(remote_name)))
}

/// The cloud's used and total space, if it says. A failure here isn't a
/// sync failure, so the settings' last error stays as sync left it.
pub fn space(store: &dyn CloudStore) -> Option<(u64, u64)> {
    store.ready().and_then(|()| store.space()).ok().flatten()
}

/// Removes a book from the cloud: this device's manifest records the removal
/// (so every device learns of it, and the book isn't uploaded again), then
/// the file is deleted.
pub fn remove_book(store: &dyn CloudStore, device_id: &str, fingerprint: &str, record: &BookRecord) -> Result<(), SyncError> {
    let _held = hold(&BOOKS_FILE);
    let removed = Bound::of(store).and_then(|bound| {
        let gone = BookRecord { removed: Some(crate::clock::now_ms()), ..record.clone() };
        synckit::record_member(&bound, &books_layout(), device_id, &BooksFile, member(fingerprint, &gone)?)?;
        store.delete(&remote_book_name(fingerprint, &record.name))
    });
    settle(store, removed)
}

/// Uploads a book file the cloud lacks and records it in this device's
/// manifest; true when the cloud gained the book.
pub fn push_book(store: &dyn CloudStore, device_id: &str, fingerprint: &str, record: &BookRecord, bytes: &[u8]) -> Result<bool, SyncError> {
    let layout = books_layout();
    let _held = hold(&BOOKS_FILE);
    let pushed = Bound::of(store).and_then(|bound| {
        push_book_missing(
            fingerprint,
            record,
            bytes,
            || all_books(&bound),
            |name, bytes| store.put(name, bytes),
            // A broken own manifest starts over: the books it named are
            // uploaded again under the same names. A failed read stops.
            || {
                let mine = synckit::own_members(&bound, &layout, device_id, &BooksFile)?;
                Ok(Some(book_records(mine.into_iter().map(|m| (m.key.clone(), m)))?))
            },
            |books| {
                let members = books.iter().map(|(key, record)| member(key, record)).collect::<Result<Vec<_>, _>>()?;
                Ok(synckit::write_own(&bound, &layout, device_id, &BooksFile, &members)?)
            },
        )
    });
    settle(store, pushed)
}

/// Forgets, in this device's manifest, the books removed from the clouds more
/// than `synckit::KEEP_MS` ago (see Devices gone quiet in the spec); true when
/// the manifest changed.
pub fn tidy_removals(store: &dyn CloudStore, device_id: &str, now: u64) -> Result<bool, SyncError> {
    let _held = hold(&BOOKS_FILE);
    let tidied = Bound::of(store).and_then(|bound| Ok(synckit::tidy_removals(&bound, &books_layout(), device_id, &BooksFile, now)?));
    settle(store, tidied)
}

/// When each other device last wrote its positions and books to the cloud
/// (ms): the newest time in its files, which stays put once the device is gone.
pub fn device_writes(store: &dyn CloudStore, device_id: &str) -> Result<HashMap<String, u64>, SyncError> {
    let read = Bound::of(store).and_then(|bound| {
        let mut last = synckit::last_written(&bound, &positions_layout(), device_id, &PositionsFile)?;
        keep_newest(&mut last, synckit::last_written(&bound, &books_layout(), device_id, &BooksFile)?);
        Ok(last)
    });
    settle(store, read)
}

/// Adds times by device id to `last`, keeping the newest of each.
pub fn keep_newest(last: &mut HashMap<String, u64>, found: impl IntoIterator<Item = (String, u64)>) {
    for (id, time) in found {
        let newest = last.entry(id).or_default();
        *newest = time.max(*newest);
    }
}

/// How another device names itself, as its own positions file says; `None`
/// when the file names no position it saved.
pub fn device_name(store: &dyn CloudStore, id: &str) -> Option<String> {
    store.ready().ok()?;
    let bytes = store.get(&positions_layout().own(id)).ok()??;
    let registers = PositionsFile.parse(&bytes).ok()?;
    registers.iter().filter(|r| r.device == id).find_map(|r| remote_record(r).ok()).map(|r| r.device)
}

/// Forgets devices' positions and books in the cloud (see Devices gone quiet
/// in the spec): what only they held and still counts moves into this
/// device's files, then theirs go. This device writes its positions file whole
/// from its local positions, so `keep` adds the positions that moved (by book)
/// to them and returns them all, and the file is written from those. No push
/// of positions comes between, nor a change to this device's manifest.
pub fn forget_devices(
    store: &dyn CloudStore,
    device: &str,
    device_id: &str,
    gone: &[String],
    keep: impl FnOnce(&HashMap<String, RemoteRecord>) -> Result<HashMap<String, Position>, SyncError>,
) -> Result<(), SyncError> {
    let forgot = Bound::of(store).and_then(|bound| {
        {
            let _held = hold(&POSITIONS_FILE);
            let moved = synckit::forget_registers(&bound, &positions_layout(), device_id, &PositionsFile, gone)?;
            let moved: HashMap<String, RemoteRecord> = moved.into_iter().map(|r| Ok((r.key.clone(), remote_record(&r).map_err(SyncError::data)?))).collect::<Result<_, SyncError>>()?;
            if !moved.is_empty() {
                write_positions(store, &keep(&moved)?, device, device_id)?;
            }
        }
        let _held = hold(&BOOKS_FILE);
        Ok(synckit::forget_members(&bound, &books_layout(), device_id, &BooksFile, gone)?)
    });
    settle(store, forgot)
}

/// What bringing a list into step with the clouds came to.
#[derive(Default)]
pub struct Synced {
    /// The list here changed.
    pub changed: bool,
    /// The clouds that were read and hold all this device knows now, by id,
    /// each with the names of the files this device took over whole.
    pub taken: HashMap<&'static str, HashSet<String>>,
}

/// The names of the files that are `whole` to this version. Others are broken,
/// or a newer version wrote them: they hold more than was merged.
pub fn whole_files(files: &HashMap<String, Vec<u8>>, whole: fn(&[u8]) -> bool) -> HashSet<String> {
    files.iter().filter(|(_, body)| whole(body)).map(|(name, _)| name.clone()).collect()
}

/// Whether a device's file is of the first version, the only one this app knows.
pub fn first_version(body: &[u8]) -> bool {
    serde_json::from_slice::<serde_json::Value>(body).is_ok_and(|file| file["version"] == 1)
}

/// Whether a record has no field but those this version `read` from it.
pub fn only_known(record: &serde_json::Value, read: &serde_json::Value) -> bool {
    record.as_object().is_some_and(|fields| fields.keys().all(|name| read.get(name).is_some()))
}

/// Those of these devices whose file of a layout is in the cloud but wasn't
/// taken over whole, so it must not be deleted. Fails for a cloud that
/// wasn't brought into step.
pub fn not_taken(store: &dyn CloudStore, layout: &Layout, gone: &[String], synced: &Synced) -> Result<Vec<String>, SyncError> {
    let Some(taken) = synced.taken.get(store.id()) else {
        return Err(SyncError::offline("What the devices keep there couldn't be compared.".into()));
    };
    let listed = settle(store, store.ready().and_then(|()| store.list(&layout.prefix)))?;
    let stays = |id: &&String| Some(layout.own(id)).is_some_and(|name| listed.contains(&name) && !taken.contains(&name));
    Ok(gone.iter().filter(stays).cloned().collect())
}

/// Deletes devices' files of a layout whose files hold all their device knows
/// (the catalogs, the corrections) from the cloud, once this device's own is
/// there: written after merging theirs, it keeps what they held. A cloud
/// without it keeps theirs too.
pub fn forget_files(store: &dyn CloudStore, layout: &Layout, device_id: &str, gone: &[String]) -> Result<(), SyncError> {
    let forgot = store.ready().and_then(|()| {
        let listed = store.list(&layout.prefix)?;
        if !listed.contains(&layout.own(device_id)) {
            return Ok(());
        }
        for name in gone.iter().map(|id| layout.own(id)).filter(|name| listed.contains(name)) {
            store.delete(&name)?;
        }
        Ok(())
    });
    settle(store, forgot)
}

/// A book record as a member of the set of books.
fn member(fingerprint: &str, record: &BookRecord) -> Result<Member, SyncError> {
    let data = serde_json::to_value(record).map_err(|e| SyncError::data(e.to_string()))?;
    Ok(Member { key: fingerprint.into(), added: record.added, removed: record.removed, device: String::new(), data })
}

/// One book's synced position as a cloud file keeps it: the local shape
/// (see store::Position) plus who saved it, for the echo check.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteRecord {
    pub cfi: String,
    pub fraction: f64,
    /// ms since the Unix epoch, like local positions.
    pub time: u64,
    pub device: String,
    pub device_id: String,
}

/// The positions file envelope: the version plus the books.
/// Unknown fields are tolerated on load, for forward compatibility.
#[derive(Debug, Default, Serialize, Deserialize)]
struct SyncFile {
    pub version: u32,
    #[serde(default)]
    pub positions: HashMap<String, RemoteRecord>,
}

/// This device's records for its positions file: every local position,
/// stamped with the device that saved it — this one, or the device it came
/// from (the echo check and the jump offer need the real writer).
fn own_records(local: &HashMap<String, Position>, device: &str, device_id: &str) -> HashMap<String, RemoteRecord> {
    local
        .iter()
        .map(|(fingerprint, pos)| {
            let (device, device_id) = match &pos.by {
                Some(writer) => (writer.device.clone(), writer.device_id.clone()),
                None => (device.to_string(), device_id.to_string()),
            };
            (fingerprint.clone(), RemoteRecord { cfi: pos.cfi.clone(), fraction: pos.fraction, time: pos.time, device, device_id })
        })
        .collect()
}

/// One book file the cloud keeps, keyed by fingerprint in `BookManifest`.
/// Same fingerprint means same bytes, so records never conflict; what
/// changes is whether the book is there, told by the latest event.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BookRecord {
    pub name: String,
    pub size: u64,
    pub sha256: String,
    /// When a device uploaded it (ms); 0 for records older than removals.
    #[serde(default)]
    pub added: u64,
    /// When it was removed from the clouds (ms), if it was.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub removed: Option<u64>,
}

impl BookRecord {
    /// When the record's latest event happened: its removal, else its upload.
    pub fn event_time(&self) -> u64 {
        self.removed.unwrap_or(self.added)
    }
}

/// The fingerprint-keyed book manifest envelope; unknown fields are
/// tolerated on load, for forward compatibility.
#[derive(Debug, Default, Serialize, Deserialize)]
struct BookManifest {
    pub version: u32,
    #[serde(default)]
    pub books: HashMap<String, BookRecord>,
}

/// Parses a cloud book manifest.
fn parse_manifest(bytes: &[u8]) -> Result<HashMap<String, BookRecord>, String> {
    let manifest: BookManifest =
        serde_json::from_slice(bytes).map_err(|e| format!("book manifest is not ours: {e}"))?;
    Ok(manifest.books)
}

/// Renders a cloud book manifest.
fn render_manifest(books: &HashMap<String, BookRecord>) -> Result<Vec<u8>, String> {
    let manifest = BookManifest { version: BOOKS_VERSION, books: books.clone() };
    serde_json::to_vec(&manifest).map_err(|e| e.to_string())
}

/// The cloud file name for a book: fingerprint first (unique), then the
/// library name made path-safe (it can hold folders). The manifest maps
/// the fingerprint back, so the name is only a hint.
pub fn remote_book_name(fingerprint: &str, name: &str) -> String {
    let safe: String = name
        .chars()
        .map(|c| if c == '/' || c == '\\' || c.is_control() { '_' } else { c })
        .collect();
    format!("book-{fingerprint}-{safe}")
}

/// Whether an id belongs to a cloud's secret (a refresh token, or the
/// phone's Google login waiting for the browser), kept in the same
/// credential store as catalog passwords: no catalog source may use one,
/// even one hand-written into the config.
pub fn is_token_id(id: &str) -> bool {
    TOKEN_IDS.contains(&id)
}

/// The ids the stores keep their logins under: Dropbox's, OneDrive's and
/// Google's refresh tokens, a phone's Google sign-in waiting for the browser,
/// and the WebDAV password. Reserved in every build, with SyncKit or without.
const TOKEN_IDS: [&str; 5] = ["dropbox", "onedrive", "google", "google-login", "webdav"];

/// Uploads a book file no device recorded yet, then adds it to this
/// device's own manifest: the fingerprint means same bytes, so an entry
/// already there means nothing to do. Only this device writes its manifest,
/// so two devices uploading at once never lose each other's books. Its own
/// manifest failing to load stops the upload: an empty one would drop every
/// book it recorded so far.
pub fn push_book_missing(
    fingerprint: &str,
    record: &BookRecord,
    bytes: &[u8],
    recorded: impl Fn() -> Result<Option<HashMap<String, BookRecord>>, SyncError>,
    upload: impl Fn(&str, &[u8]) -> Result<(), SyncError>,
    own: impl Fn() -> Result<Option<HashMap<String, BookRecord>>, SyncError>,
    store_own: impl Fn(&HashMap<String, BookRecord>) -> Result<(), SyncError>,
) -> Result<bool, SyncError> {
    if recorded()?.is_some_and(|books| books.get(fingerprint).is_some_and(|r| r.removed.is_none())) {
        return Ok(false);
    }
    let mut mine = own()?.unwrap_or_default();
    upload(&remote_book_name(fingerprint, &record.name), bytes)?;
    mine.insert(fingerprint.into(), record.clone());
    store_own(&mine)?;
    Ok(true)
}

/// One transport's last sync failure: a dead transport stays quiet, but the
/// settings show what went wrong instead of failing silently.
pub struct ErrorSlot(Mutex<Option<String>>);

impl ErrorSlot {
    /// An empty slot, for the transport's static.
    #[cfg_attr(not(feature = "sync"), allow(dead_code))]
    pub const fn new() -> Self {
        ErrorSlot(Mutex::new(None))
    }

    /// Remembers the outcome for the settings: failures stay visible there,
    /// successes clear them.
    pub fn track<T, E: std::fmt::Display>(&self, result: Result<T, E>) -> Result<T, E> {
        *self.0.lock().unwrap() = result.as_ref().err().map(E::to_string);
        result
    }

    /// Forgets the last failure.
    #[cfg_attr(not(feature = "sync"), allow(dead_code))]
    pub fn clear(&self) {
        *self.0.lock().unwrap() = None;
    }

    /// The last sync failure, if any.
    pub fn last(&self) -> Option<String> {
        self.0.lock().unwrap().clone()
    }
}

/// A cloud for tests.
#[cfg(test)]
pub mod mem {
    use super::*;

    /// A cloud in memory: always connected, its files in a map, or down.
    pub struct MemCloud {
        pub files: std::sync::Mutex<HashMap<String, Vec<u8>>>,
        down: bool,
        puts: std::sync::atomic::AtomicUsize,
        pub errors: ErrorSlot,
    }

    impl MemCloud {
        /// An empty cloud; one that is `down` fails every call.
        pub fn new(down: bool) -> Self {
            MemCloud { files: Default::default(), down, puts: Default::default(), errors: ErrorSlot::new() }
        }

        /// How many files were written so far.
        pub fn puts(&self) -> usize {
            self.puts.load(std::sync::atomic::Ordering::SeqCst)
        }

        /// The names of its files, in order.
        pub fn names(&self) -> Vec<String> {
            let mut names: Vec<_> = self.files.lock().unwrap().keys().cloned().collect();
            names.sort();
            names
        }
    }

    impl CloudStore for MemCloud {
        fn id(&self) -> &'static str {
            "mem"
        }
        fn module(&self) -> &'static str {
            "capability:mem"
        }
        fn token_id(&self) -> &'static str {
            "mem"
        }
        fn label(&self) -> &'static str {
            "Mem"
        }
        fn connected(&self) -> bool {
            true
        }
        fn ready(&self) -> Result<(), SyncError> {
            if self.down { Err(SyncError::offline("Mem is down".into())) } else { Ok(()) }
        }
        fn get(&self, name: &str) -> Result<Option<Vec<u8>>, SyncError> {
            Ok(self.files.lock().unwrap().get(name).cloned())
        }
        fn put(&self, name: &str, bytes: &[u8]) -> Result<(), SyncError> {
            self.puts.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            self.files.lock().unwrap().insert(name.into(), bytes.to_vec());
            Ok(())
        }
        fn list(&self, prefix: &str) -> Result<Vec<String>, SyncError> {
            Ok(self.names().into_iter().filter(|n| n.starts_with(prefix)).collect())
        }
        fn delete(&self, name: &str) -> Result<(), SyncError> {
            self.files.lock().unwrap().remove(name);
            Ok(())
        }
        fn errors(&self) -> &ErrorSlot {
            &self.errors
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sync_error::Kind;

    fn record(cfi: &str, time: u64) -> RemoteRecord {
        RemoteRecord { cfi: cfi.into(), fraction: 0.5, time, device: "phone".into(), device_id: "phone".into() }
    }

    fn position(cfi: &str, time: u64) -> crate::store::Position {
        crate::store::Position { cfi: cfi.into(), fraction: 0.5, time, by: None }
    }

    #[test]
    fn a_device_passes_on_positions_under_their_writer() {
        let mut local = HashMap::new();
        local.insert("mine".into(), position("a", 100));
        let mut taken = position("b", 200);
        taken.by = Some(crate::store::Writer { device: "Phone".into(), device_id: "phone".into() });
        local.insert("taken".into(), taken);
        let records = own_records(&local, "PC", "pc");
        assert_eq!(records["mine"].device_id, "pc");
        assert_eq!((records["taken"].device.as_str(), records["taken"].device_id.as_str()), ("Phone", "phone"));
    }

    fn book_record(name: &str) -> BookRecord {
        BookRecord { name: name.into(), size: 10, sha256: "abc".into(), added: 0, removed: None }
    }

    #[test]
    fn manifest_round_trips_with_unknown_fields_tolerated() {
        let mut books = HashMap::new();
        books.insert("fp".into(), book_record("Author/Book.epub"));
        let back = parse_manifest(&render_manifest(&books).unwrap()).unwrap();
        assert_eq!(back["fp"], book_record("Author/Book.epub"));
        let future: BookManifest = serde_json::from_value(serde_json::json!({
            "version": 2,
            "books": { "fp": { "name": "a", "size": 1, "sha256": "b" } },
            "future": true,
        }))
        .unwrap();
        assert_eq!(future.books["fp"].name, "a");
    }

    #[test]
    fn positions_file_round_trips_with_unknown_fields_tolerated() {
        let mut positions = HashMap::new();
        positions.insert("fp".into(), record("a", 100));
        let json = serde_json::to_string(&SyncFile { version: POSITIONS_VERSION, positions }).unwrap();
        let back: SyncFile = serde_json::from_str(&json).unwrap();
        assert_eq!(back.positions["fp"], record("a", 100));
        let future: SyncFile = serde_json::from_value(serde_json::json!({
            "version": 2,
            "positions": { "fp": { "cfi": "a", "fraction": 0.5, "time": 100, "device": "phone", "deviceId": "phone" } },
            "future": true,
        }))
        .unwrap();
        assert_eq!(future.positions["fp"].cfi, "a");
    }

    #[test]
    fn the_files_keep_the_shapes_released_versions_read() {
        let cloud = mem::MemCloud::new(false);
        let mut local = HashMap::new();
        local.insert("old".into(), position("a", 100));
        push(&cloud, || local, "fp", "b", 0.5, "PC", "pc").unwrap();
        let file: SyncFile = serde_json::from_slice(&cloud.get("positions-pc.json").unwrap().unwrap()).unwrap();
        assert_eq!((file.version, file.positions.len(), file.positions["fp"].device_id.as_str()), (1, 2, "pc"));
        // A released version's file of another device, and the legacy shared one, merge in.
        let theirs = SyncFile { version: 1, positions: [("old".to_string(), record("c", 200))].into() };
        cloud.put("positions-phone.json", &serde_json::to_vec(&theirs).unwrap()).unwrap();
        let legacy = SyncFile { version: 1, positions: [("legacy".to_string(), record("d", 50))].into() };
        cloud.put("sync-state.json", &serde_json::to_vec(&legacy).unwrap()).unwrap();
        let merged = remote_positions(&cloud).unwrap();
        assert_eq!((merged["old"].cfi.as_str(), merged["fp"].cfi.as_str(), merged["legacy"].cfi.as_str()), ("c", "b", "d"));

        push_book(&cloud, "pc", "fp", &book_record("Book.epub"), b"bytes").unwrap();
        remove_book(&cloud, "pc", "fp", &book_record("Book.epub")).unwrap();
        let mine = parse_manifest(&cloud.get("books-pc.json").unwrap().unwrap()).unwrap();
        assert!(mine["fp"].removed.is_some(), "the removal is in this device's manifest");
        assert!(book_events(&cloud).unwrap().unwrap()["fp"].removed.is_some());
        assert_eq!(manifest(&cloud).unwrap(), Some(HashMap::new()));
    }

    #[test]
    fn a_forgotten_device_s_files_go_and_what_only_it_held_stays() {
        let cloud = mem::MemCloud::new(false);
        let theirs = |positions: Vec<(&str, RemoteRecord)>| {
            serde_json::to_vec(&SyncFile { version: 1, positions: positions.into_iter().map(|(k, r)| (k.to_string(), r)).collect() }).unwrap()
        };
        cloud.put("positions-phone.json", &theirs(vec![("only", record("a", 300)), ("both", record("old", 100))])).unwrap();
        cloud.put("catalogs-phone.json", b"{}").unwrap();
        let mut local = HashMap::new();
        local.insert("both".to_string(), position("new", 200));
        write_positions(&cloud, &local, "PC", "pc").unwrap();
        push_book(&cloud, "phone", "fp", &book_record("Book.epub"), b"bytes").unwrap();

        let last = device_writes(&cloud, "pc").unwrap();
        assert_eq!(last.keys().collect::<Vec<_>>(), ["phone"], "this device is never offered");
        assert_eq!(device_name(&cloud, "phone").as_deref(), Some("phone"));

        cloud.put("catalogs-pc.json", b"{}").unwrap();
        let mut moved = Vec::new();
        forget_devices(&cloud, "PC", "pc", &["phone".to_string()], |m| {
            moved = m.keys().cloned().collect();
            Ok(local.clone())
        })
        .unwrap();
        forget_files(&cloud, &catalogs_layout(), "pc", &["phone".to_string()]).unwrap();
        assert_eq!(moved, ["only"], "only the position no one else holds newer moves");
        assert!(cloud.names().iter().all(|name| !name.contains("phone")), "{:?}", cloud.names());
        // The positions file is written from what this device keeps, so the
        // caller must add what moved: here it doesn't, and the position goes.
        assert!(!remote_positions(&cloud).unwrap().contains_key("only"));
        assert!(manifest(&cloud).unwrap().unwrap().contains_key("fp"), "its book stays in the clouds");
    }

    /// A cloud whose every file call fails with `kind`.
    struct Failing {
        kind: Kind,
        errors: ErrorSlot,
    }

    impl CloudStore for Failing {
        fn id(&self) -> &'static str {
            "failing"
        }
        fn module(&self) -> &'static str {
            "capability:failing"
        }
        fn token_id(&self) -> &'static str {
            "failing"
        }
        fn label(&self) -> &'static str {
            "Failing"
        }
        fn ready(&self) -> Result<(), SyncError> {
            if self.kind == Kind::NotConnected {
                return Err(SyncError::new(Kind::NotConnected, "Failing is not connected."));
            }
            Ok(())
        }
        fn get(&self, _name: &str) -> Result<Option<Vec<u8>>, SyncError> {
            Err(SyncError::new(self.kind, "nope"))
        }
        fn put(&self, _name: &str, _bytes: &[u8]) -> Result<(), SyncError> {
            Err(SyncError::new(self.kind, "nope"))
        }
        fn list(&self, _prefix: &str) -> Result<Vec<String>, SyncError> {
            Err(SyncError::new(self.kind, "nope"))
        }
        fn delete(&self, _name: &str) -> Result<(), SyncError> {
            Err(SyncError::new(self.kind, "nope"))
        }
        fn errors(&self) -> &ErrorSlot {
            &self.errors
        }
    }

    fn failing(kind: Kind) -> Failing {
        Failing { kind, errors: ErrorSlot::new() }
    }

    #[test]
    fn each_kind_of_failure_is_handled_its_own_way() {
        // No login: nothing to report, nothing to retry.
        let store = failing(Kind::NotConnected);
        assert_eq!(push(&store, HashMap::new, "fp", "a", 0.5, "pc", "pc").unwrap_err().kind, Kind::NotConnected);
        assert_eq!(store.errors.last(), None);
        // A turned-down login shows.
        let store = failing(Kind::Rejected);
        assert!(remote_positions(&store).is_none());
        assert_eq!(store.errors.last().as_deref(), Some("nope"));
        // No network: the failure shows.
        let store = failing(Kind::Offline);
        assert!(download_book(&store, "book").is_err());
        assert_eq!(store.errors.last().as_deref(), Some("nope"));
    }

    #[test]
    fn failures_are_remembered_until_a_success() {
        let slot = ErrorSlot::new();
        assert_eq!(slot.last(), None);
        let _ = slot.track::<(), String>(Err("gone".into()));
        assert_eq!(slot.last().as_deref(), Some("gone"));
        let _ = slot.track::<(), String>(Ok(()));
        assert_eq!(slot.last(), None);
    }

    #[test]
    fn cloud_secrets_are_recognised_by_their_ids() {
        // In every build, so no catalog takes one over as its password.
        assert!(is_token_id("dropbox") && is_token_id("onedrive") && is_token_id("google") && is_token_id("google-login") && is_token_id("webdav"));
        assert!(!is_token_id(""), "a store without a password claims no id");
        assert!(!is_token_id("1a2b"));
    }

    #[test]
    fn remote_names_are_unique_and_path_safe() {
        assert_eq!(remote_book_name("fp", "Author/Book.epub"), "book-fp-Author_Book.epub");
        assert_eq!(remote_book_name("fp", "a\\b"), "book-fp-a_b");
        assert_ne!(remote_book_name("fp1", "Book.epub"), remote_book_name("fp2", "Book.epub"));
    }
}
