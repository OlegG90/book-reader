//! Devices that wrote nothing to the clouds for long: Settings › Sync shows
//! them, and forgets them when the reader asks (see Devices gone quiet in the
//! spec).
//! Forgetting loses nothing: what only they held moves into this device's
//! files first.

use super::{device_id, enabled, merge_remote, CloudTransport, DEVICE_NAME};
use crate::catalog_cmds::catalogs_changed;
use crate::catalog_sync;
use crate::correction_sync::{self, corrections_changed};
use crate::clock::now_ms;
use crate::cloud::{self, CloudStore, Synced};
use crate::store::Store;
use crate::sync_error::SyncError;
use crate::CmdResult;
use serde::Serialize;
use std::collections::{BTreeSet, HashMap};
use tauri::{AppHandle, Emitter, State};

/// A connected cloud, and which of this device's files go through it.
struct Cloud {
    store: &'static dyn CloudStore,
    /// Positions, books and corrections (its module and Progress sync are on).
    files: bool,
    /// The list of catalogs (its module and Catalogs are on).
    catalogs: bool,
}

/// The clouds that hold any of this device's files now.
fn clouds(store: &Store) -> Vec<Cloud> {
    cloud::stores()
        .into_iter()
        .filter(|cloud| cloud.connected())
        .map(|cloud| Cloud {
            store: cloud,
            files: enabled(store, &CloudTransport(cloud)),
            catalogs: catalog_sync::goes_through(store, cloud),
        })
        .filter(|cloud| cloud.files || cloud.catalogs)
        .collect()
}

/// When each other device last wrote to the clouds (ms): the newest time in
/// its positions and books across them. (Lists of catalogs and
/// corrections say when one changed, not when they were written, so they can't tell.) A cloud that
/// can't be read is passed over.
fn last_writes(clouds: &[Cloud], own: &str) -> HashMap<String, u64> {
    let mut last: HashMap<String, u64> = HashMap::new();
    for cloud in clouds.iter().filter(|cloud| cloud.files) {
        if let Ok(found) = cloud::device_writes(cloud.store, own) {
            cloud::keep_newest(&mut last, found);
        }
    }
    last
}

/// The devices quiet for `synckit::KEEP_MS` by `now`, the longest quiet first.
/// A device whose files carry no time can't be told quiet, so it never is.
fn quiet(last: HashMap<String, u64>, now: u64) -> Vec<(String, u64)> {
    let mut quiet: Vec<(String, u64)> = last.into_iter().filter(|(_, last)| *last > 0 && last + synckit::KEEP_MS < now).collect();
    quiet.sort_by(|a, b| a.1.cmp(&b.1).then_with(|| a.0.cmp(&b.0)));
    quiet
}

/// A device that wrote nothing to the clouds for long, for Settings › Sync.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct QuietDevice {
    id: String,
    /// How it names itself, when its positions say.
    name: Option<String>,
    /// When it last wrote (ms).
    last: u64,
}

/// The other devices that wrote nothing to the clouds for 180 days, the
/// longest quiet first.
#[tauri::command(async)]
pub(crate) fn sync_quiet_devices(store: State<Store>) -> CmdResult<Vec<QuietDevice>> {
    let own = device_id(&store)?;
    let clouds = clouds(&store);
    let name = |id: &str| clouds.iter().filter(|cloud| cloud.files).find_map(|cloud| cloud::device_name(cloud.store, id));
    Ok(quiet(last_writes(&clouds, &own), now_ms()).into_iter().map(|(id, last)| QuietDevice { name: name(&id), id, last }).collect())
}

/// Forgets these devices in every cloud, those of them still quiet (one may
/// have written since the page asked): the catalogs and corrections are brought
/// into step first, so this device's files keep what theirs held; then what only
/// they held of positions and books moves into this device's files, and their
/// files go. A cloud that fails is left as it was, and so are the files of a device
/// whose catalogs or corrections this version can't read whole; the first failure is told.
#[tauri::command(async)]
pub(crate) fn sync_forget_devices(app: AppHandle, store: State<Store>, ids: Vec<String>) -> CmdResult<()> {
    let own = device_id(&store)?;
    let clouds = clouds(&store);
    let gone: Vec<String> = quiet(last_writes(&clouds, &own), now_ms()).into_iter().map(|(id, _)| id).filter(|id| ids.contains(id)).collect();
    if gone.is_empty() {
        return Ok(());
    }
    let catalogs = catalog_sync::sync(&store)?;
    if catalogs.changed {
        catalogs_changed(&app);
    }
    let corrections = correction_sync::sync(&store)?;
    if corrections.changed {
        corrections_changed(&app);
    }
    let mut failed = None;
    for cloud in clouds {
        let why = match forget_taken(&store, &cloud, &own, &gone, &corrections, &catalogs) {
            Ok(forgotten) => {
                if forgotten.moved {
                    let _ = app.emit("sync-positions-updated", ());
                }
                forgotten.stay.then(|| "some corrections or catalogs there can't be read whole, so their devices stay. If a newer version of the app wrote them, update this one.".to_string())
            }
            Err(e) => Some(e.to_string()),
        };
        failed = failed.or(why.map(|why| format!("{}: {why}", cloud.store.label())));
    }
    failed.map_or(Ok(()), Err)
}

/// What forgetting devices in one cloud came to.
struct Forgotten {
    /// Local positions changed.
    moved: bool,
    /// Some devices stay, since not all that their files say was taken over.
    stay: bool,
}

/// Forgets in one cloud those of these devices whose corrections and catalogs
/// were taken over whole; the others stay with all their files.
fn forget_taken(store: &Store, cloud: &Cloud, own: &str, gone: &[String], corrections: &Synced, catalogs: &Synced) -> Result<Forgotten, SyncError> {
    let mut stay = Vec::new();
    if cloud.files {
        stay.extend(cloud::not_taken(cloud.store, &cloud::corrections_layout(), gone, corrections)?);
    }
    if cloud.catalogs {
        stay.extend(cloud::not_taken(cloud.store, &cloud::catalogs_layout(), gone, catalogs)?);
    }
    let gone: Vec<String> = gone.iter().filter(|id| !stay.contains(id)).cloned().collect();
    let moved = !gone.is_empty() && forget_in(store, cloud, own, &gone)?;
    Ok(Forgotten { moved, stay: !stay.is_empty() })
}

/// Forgets devices in one cloud. The positions that moved here join the local
/// ones (newest wins), so this device keeps them when it writes its positions
/// file again. True when local positions changed.
fn forget_in(store: &Store, cloud: &Cloud, own: &str, gone: &[String]) -> Result<bool, SyncError> {
    let mut changed = 0;
    if cloud.files {
        cloud::forget_devices(cloud.store, DEVICE_NAME, own, gone, |moved| {
            let books: BTreeSet<String> = moved.keys().cloned().collect();
            let mut local = HashMap::new();
            store
                .update(|s| {
                    changed = merge_remote(&mut s.positions, moved, own, &books);
                    local = s.positions.clone();
                })
                .map_err(|e| e.to_string())?;
            Ok(local)
        })?;
        cloud::forget_files(cloud.store, &cloud::corrections_layout(), own, gone)?;
    }
    if cloud.catalogs {
        cloud::forget_files(cloud.store, &cloud::catalogs_layout(), own, gone)?;
    }
    Ok(changed > 0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cloud::mem::MemCloud;
    use std::collections::HashSet;

    #[test]
    fn only_devices_quiet_for_180_days_are_offered_the_longest_quiet_first() {
        let day = 24 * 60 * 60 * 1000;
        let now = 400 * day;
        let last = HashMap::from([("recent".to_string(), now - 10 * day), ("old".to_string(), now - 200 * day), ("older".to_string(), now - 300 * day), ("untimed".to_string(), 0)]);
        assert_eq!(quiet(last, now), vec![("older".to_string(), now - 300 * day), ("old".to_string(), now - 200 * day)]);
    }

    #[test]
    fn a_device_whose_file_was_not_taken_over_whole_stays() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::load(dir.path().join("breader.json"));
        let mem: &'static MemCloud = Box::leak(Box::new(MemCloud::new(false)));
        for name in ["corrections-pc.json", "corrections-phone.json", "corrections-tab.json", "positions-tab.json"] {
            mem.put(name, b"{}").unwrap();
        }
        let cloud = Cloud { store: mem, files: true, catalogs: false };
        let gone = ["phone", "tab"].map(String::from);
        let forget = |synced: &Synced| forget_taken(&store, &cloud, "pc", &gone, synced, &Synced::default());
        assert!(forget(&Synced::default()).is_err(), "the cloud wasn't brought into step");
        assert_eq!(mem.names().len(), 4);
        let taken = HashMap::from([("mem", HashSet::from(["corrections-pc.json".to_string(), "corrections-phone.json".to_string()]))]);
        assert!(forget(&Synced { changed: false, taken }).unwrap().stay);
        let names = mem.names();
        assert!(!names.contains(&"corrections-phone.json".to_string()));
        assert!(["corrections-tab.json", "positions-tab.json"].iter().all(|name| names.contains(&name.to_string())), "{names:?}");
    }
}
