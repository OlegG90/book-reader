//! Devices that wrote nothing to the clouds for long: Settings › Sync shows
//! them, and forgets them when the reader asks (see Cloud files in the spec).
//! Forgetting loses nothing: what only they held moves into this device's
//! files first.

use super::{device_id, merge_remote, DEVICE_NAME};
use crate::catalog_cmds::catalogs_changed;
use crate::catalog_sync;
use crate::clock::now_ms;
use crate::cloud::{self, CloudStore};
use crate::modules;
use crate::store::Store;
use crate::sync_error::SyncError;
use crate::CmdResult;
use serde::Serialize;
use std::collections::{BTreeSet, HashMap};
use tauri::{AppHandle, Emitter, State};

/// A connected cloud, and which of this device's files go through it.
struct Cloud {
    store: &'static dyn CloudStore,
    /// Positions and books (its module and Progress sync are on).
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
            files: store.read(|s| !modules::is_off(s, modules::id::PROGRESS_SYNC) && !modules::is_off(s, cloud.module())),
            catalogs: catalog_sync::goes_through(store, cloud),
        })
        .filter(|cloud| cloud.files || cloud.catalogs)
        .collect()
}

/// When each other device last wrote to the clouds (ms): the newest time in
/// its files across them. A cloud that can't be read is passed over.
fn last_writes(clouds: &[Cloud], own: &str) -> HashMap<String, u64> {
    let mut last: HashMap<String, u64> = HashMap::new();
    for cloud in clouds {
        let mut found = Vec::new();
        if cloud.files {
            found.extend(cloud::device_writes(cloud.store, own).into_iter().flatten());
        }
        if cloud.catalogs {
            found.extend(cloud::catalog_files(cloud.store).map(|files| catalog_sync::device_writes(&files, own)).unwrap_or_default());
        }
        for (id, time) in found {
            let newest = last.entry(id).or_default();
            *newest = time.max(*newest);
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

/// Forgets these devices in every cloud: the list of catalogs is brought into
/// step first, so this device's list keeps what theirs held; then what only
/// they held of positions and books moves into this device's files, and their
/// files go. A cloud that fails is left as it was; the first failure is told.
#[tauri::command(async)]
pub(crate) fn sync_forget_devices(app: AppHandle, store: State<Store>, ids: Vec<String>) -> CmdResult<()> {
    let own = device_id(&store)?;
    let gone: Vec<String> = ids.into_iter().filter(|id| *id != own).collect();
    if gone.is_empty() {
        return Ok(());
    }
    if catalog_sync::sync(&store)? {
        catalogs_changed(&app);
    }
    let mut failed = None;
    for cloud in clouds(&store) {
        match forget_in(&store, &cloud, &own, &gone) {
            Ok(true) => {
                let _ = app.emit("sync-positions-updated", ());
            }
            Ok(false) => {}
            Err(e) => {
                failed.get_or_insert_with(|| format!("{}: {e}", cloud.store.label()));
            }
        }
    }
    failed.map_or(Ok(()), Err)
}

/// Forgets devices in one cloud. The positions that moved here join the local
/// ones (newest wins), and this device's positions file is written again from
/// them, so a position sent meanwhile can't drop them. True when local
/// positions changed.
fn forget_in(store: &Store, cloud: &Cloud, own: &str, gone: &[String]) -> Result<bool, SyncError> {
    let mut changed = 0;
    if cloud.files {
        let moved = cloud::forget_devices(cloud.store, own, gone)?;
        if !moved.is_empty() {
            let books: BTreeSet<String> = moved.keys().cloned().collect();
            let mut local = HashMap::new();
            store
                .update(|s| {
                    changed = merge_remote(&mut s.positions, &moved, own, &books);
                    local = s.positions.clone();
                })
                .map_err(|e| e.to_string())?;
            cloud::write_positions(cloud.store, &local, DEVICE_NAME, own)?;
        }
    }
    if cloud.catalogs {
        cloud::forget_catalogs(cloud.store, gone)?;
    }
    Ok(changed > 0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_devices_quiet_for_180_days_are_offered_the_longest_quiet_first() {
        let day = 24 * 60 * 60 * 1000;
        let now = 400 * day;
        let last = HashMap::from([("recent".to_string(), now - 10 * day), ("old".to_string(), now - 200 * day), ("older".to_string(), now - 300 * day), ("untimed".to_string(), 0)]);
        assert_eq!(quiet(last, now), vec![("older".to_string(), now - 300 * day), ("old".to_string(), now - 200 * day)]);
    }
}
