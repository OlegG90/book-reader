//! The list of catalogs, the same on every device: each device writes its own
//! list to the connected clouds and merges everyone's (see Catalog sync in the
//! spec). Passwords never travel, and each device chooses for itself which
//! catalog syncs its reading progress.

use crate::catalog::{self, Source};
use crate::clock::now_ms;
use crate::cloud::{self, CloudStore};
use crate::modules;
use crate::opds::Version;
use crate::platform::{Active, Platform};
use crate::store::{State, Store};
use crate::sync_cmds::device_id;
use crate::CmdResult;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeMap;
use std::sync::{Mutex, MutexGuard, PoisonError};
use url::Url;

/// The file's envelope version.
const CATALOGS_VERSION: u32 = 1;

/// Held while the sources and their passwords change together, so a save and
/// a sync never mix one catalog's address with another's password.
static CHANGING: Mutex<()> = Mutex::new(());

/// Waits for another change of the sources to end, and keeps others out.
pub fn changing() -> MutexGuard<'static, ()> {
    CHANGING.lock().unwrap_or_else(PoisonError::into_inner)
}

/// What the devices share of a catalog. The order decides which of two
/// versions of it stays: the one changed later, and for changes at the same
/// time the same one on every device.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
struct Catalog {
    /// When a device last changed it (ms); 0 for one saved before lists synced.
    #[serde(default)]
    changed: u64,
    name: String,
    url: String,
    #[serde(default)]
    user: String,
    #[serde(default)]
    version: Version,
}

impl Catalog {
    /// What a source shares.
    fn of(source: &Source) -> Self {
        Catalog { changed: source.changed, name: source.name.clone(), url: source.url.clone(), user: source.user.clone(), version: source.version }
    }

    /// What makes two catalogs the same one, whatever ids their devices gave
    /// them: the address, the user and the version of OPDS.
    fn key(&self) -> (&str, &str, Version) {
        (self.url.trim_end_matches('/'), &self.user, self.version)
    }

    /// Whether a password kept for `before` is still this catalog's: the same
    /// user on the same server (scheme, host and port).
    fn same_login(&self, before: &Catalog) -> bool {
        let origin = |catalog: &Catalog| Url::parse(&catalog.url).map(|url| url.origin());
        self.user == before.user && matches!((origin(self), origin(before)), (Ok(a), Ok(b)) if a == b)
    }
}

/// Whether a catalog may go to the clouds or come from them. Its id names a
/// password in the credential store, which also keeps the clouds' tokens, so
/// only ids like those the app makes are taken. An address with a password
/// written into it stays on its device.
fn shared(id: &str, catalog: &Catalog) -> bool {
    !id.is_empty()
        && id.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f' | b'-'))
        && !cloud::is_token_id(id)
        && catalog::check_url(&catalog.url).is_ok_and(|url| url.password().is_none())
}

/// A device's list of catalogs by id, and when it learned that others were removed.
#[derive(Debug, Default, Clone, PartialEq)]
struct Catalogs {
    kept: BTreeMap<String, Catalog>,
    removed: BTreeMap<String, u64>,
}

/// The list as its file keeps it; unknown fields are tolerated on load.
#[derive(Serialize, Deserialize)]
struct CatalogsFile<T> {
    version: u32,
    catalogs: BTreeMap<String, T>,
    #[serde(default)]
    removed: BTreeMap<String, u64>,
}

impl Catalogs {
    /// This device's list.
    fn of(state: &State) -> Self {
        Catalogs {
            kept: state.sources.iter().map(|source| (source.id.clone(), Catalog::of(source))).collect(),
            removed: state.removed_sources.clone(),
        }
    }

    /// Reads a device's file; `None` when it isn't one. A catalog this build
    /// can't read or may not take is left out, without costing the others.
    fn parse(body: &[u8]) -> Option<Self> {
        let file: CatalogsFile<Value> = serde_json::from_slice(body).ok()?;
        let read = |(id, value)| Some((id, serde_json::from_value::<Catalog>(value).ok()?));
        let kept = file.catalogs.into_iter().filter_map(read).filter(|(id, catalog)| shared(id, catalog)).collect();
        Some(Catalogs { kept, removed: file.removed })
    }

    /// The file of this list: the same bytes for the same list.
    fn render(&self) -> CmdResult<Vec<u8>> {
        let catalogs = self.kept.iter().filter(|(id, catalog)| shared(id, catalog)).map(|(id, catalog)| (id.clone(), catalog)).collect();
        let file = CatalogsFile { version: CATALOGS_VERSION, catalogs, removed: self.removed.clone() };
        serde_json::to_vec(&file).map_err(|e| e.to_string())
    }

    /// Adds another device's list: of each catalog the later change and the later removal.
    fn add(&mut self, other: Catalogs) {
        for (id, catalog) in other.kept {
            if self.kept.get(&id).is_none_or(|have| catalog > *have) {
                self.kept.insert(id, catalog);
            }
        }
        for (id, at) in other.removed {
            let latest = self.removed.entry(id).or_default();
            *latest = at.max(*latest);
        }
    }

    /// Leaves each catalog once: kept or removed, whichever came later, and
    /// the same catalog added on several devices under one of its ids, which
    /// every device picks alike. The other ids count as removed.
    fn settle(&mut self) {
        let Catalogs { kept, removed } = self;
        kept.retain(|id, catalog| removed.get(id).is_none_or(|at| catalog.changed > *at));
        removed.retain(|id, _| !kept.contains_key(id));
        let mut first_ids: Vec<(String, Catalog)> = Vec::new();
        for (id, catalog) in std::mem::take(kept) {
            match first_ids.iter_mut().find(|(_, first)| first.key() == catalog.key()) {
                Some((_, first)) => {
                    removed.insert(id, catalog.changed);
                    if catalog > *first {
                        *first = catalog;
                    }
                }
                None => first_ids.push((id, catalog)),
            }
        }
        kept.extend(first_ids);
    }

    /// The id a source goes on under: its own, or that of the same catalog
    /// under another id; `None` when the catalog is gone.
    fn id_of(&self, source: &Source) -> Option<&str> {
        let catalog = Catalog::of(source);
        let own = self.kept.get_key_value(&source.id);
        own.or_else(|| self.kept.iter().find(|(_, kept)| kept.key() == catalog.key())).map(|(id, _)| id.as_str())
    }
}

/// What the merged list changes on this device.
#[derive(Debug, Default, PartialEq)]
struct Change {
    sources: Vec<Source>,
    removed: BTreeMap<String, u64>,
    /// Sources whose password is for another login than the one that came:
    /// forgotten before the new address is ever used.
    other_login: Vec<String>,
    /// Passwords to take along, from a source's old id to the one it goes on under.
    moved: Vec<(String, String)>,
    /// Ids no longer used, whose passwords go.
    gone: Vec<String>,
}

/// What merging the other devices' lists comes to: the sources in their order
/// here (new ones at the end), each keeping this device's choice of the one
/// that syncs progress.
fn merge(state: &State, others: Catalogs) -> Change {
    let mut merged = Catalogs::of(state);
    merged.add(others);
    merged.settle();
    let mut change = Change::default();
    let mut order: Vec<&str> = Vec::new();
    let mut syncs = None;
    for source in &state.sources {
        let id = merged.id_of(source);
        if id != Some(&source.id) {
            change.gone.push(source.id.clone());
        }
        let Some(id) = id else { continue };
        if id != source.id {
            change.moved.push((source.id.clone(), id.into()));
        } else if !merged.kept[id].same_login(&Catalog::of(source)) {
            change.other_login.push(id.into());
        }
        if source.sync {
            syncs = Some(id);
        }
        if !order.contains(&id) {
            order.push(id);
        }
    }
    let new: Vec<&str> = merged.kept.keys().map(String::as_str).filter(|id| !order.contains(id)).collect();
    order.extend(new);
    change.sources = order
        .into_iter()
        .map(|id| {
            let Catalog { changed, name, url, user, version } = merged.kept[id].clone();
            Source { id: id.into(), name, url, user, sync: syncs == Some(id), version, changed }
        })
        .collect();
    change.removed = merged.removed;
    change
}

/// Merges the other devices' lists into this device's; true when its catalogs
/// changed. A password that can't be moved or forgotten stops the change, to
/// be tried again next time.
fn apply(store: &Store, others: Catalogs) -> CmdResult<bool> {
    let _changing = changing();
    let state = store.read(State::clone);
    let change = merge(&state, others);
    if change.sources == state.sources && change.removed == state.removed_sources {
        return Ok(false);
    }
    for id in &change.other_login {
        Active::forget_password(id);
        if Active::has_password(id) {
            return Err("The password of a changed catalog could not be forgotten".into());
        }
    }
    for (from, to) in &change.moved {
        if cloud::is_token_id(from) || Active::has_password(to) {
            continue;
        }
        if let Some(password) = Active::password(from) {
            Active::save_password(to, &password)?;
        }
    }
    let changed = change.sources != state.sources;
    store
        .update(|s| {
            s.sources = change.sources;
            s.removed_sources = change.removed;
        })
        .map_err(|e| e.to_string())?;
    // Never a cloud's token, which a source written into the config by hand could name.
    change.gone.iter().filter(|id| !cloud::is_token_id(id)).for_each(|id| Active::forget_password(id));
    Ok(changed)
}

/// The clouds the list goes through now: connected, with their modules on.
/// None while Catalogs is off. (Progress sync may be off: it is about
/// reading positions.)
fn clouds(store: &Store) -> Vec<&'static dyn CloudStore> {
    let on = |cloud: &&dyn CloudStore| store.read(|s| !modules::is_off(s, modules::id::CATALOGS) && !modules::is_off(s, cloud.module()));
    cloud::stores().into_iter().filter(on).filter(|cloud| cloud.connected()).collect()
}

/// Brings this device's catalogs and the clouds' into step; true when the
/// catalogs here changed.
pub fn sync(store: &Store) -> CmdResult<bool> {
    sync_through(store, &clouds(store))
}

/// Merges the lists in these clouds into this device's, then writes it to each
/// cloud that holds another one. A cloud that can't be read is left for the
/// next time; its failure shows in the settings.
fn sync_through(store: &Store, clouds: &[&dyn CloudStore]) -> CmdResult<bool> {
    let read: Vec<_> = clouds.iter().filter_map(|cloud| Some((*cloud, cloud::catalog_files(*cloud)?))).collect();
    if read.is_empty() {
        return Ok(false);
    }
    let mut others = Catalogs::default();
    read.iter().flat_map(|(_, files)| files.values()).filter_map(|body| Catalogs::parse(body)).for_each(|list| others.add(list));
    let changed = apply(store, others)?;
    let mine = store.read(Catalogs::of);
    let body = mine.render()?;
    let own = cloud::catalogs_file(&device_id(store)?);
    for (cloud, files) in read {
        let written = files.get(&own);
        // A device that never had a catalog has nothing to say.
        if written != Some(&body) && (written.is_some() || mine != Catalogs::default()) {
            let _ = cloud::put_catalogs(cloud, &own, &body);
        }
    }
    Ok(changed)
}

/// A time for a change made here: now, but always after what this device saw
/// last, so another device's fast clock can't undo it.
fn after(seen: u64) -> u64 {
    now_ms().max(seen.saturating_add(1))
}

/// Stamps a source about to be saved here. A change the devices don't share
/// (which catalog syncs progress) keeps the time, so it never wins over
/// another device's change.
pub fn stamp(state: &State, source: &mut Source) {
    let before = state.sources.iter().find(|s| s.id == source.id);
    source.changed = before.map_or(0, |s| s.changed);
    if before.is_none_or(|s| Catalog::of(s) != Catalog::of(source)) {
        source.changed = after(source.changed);
    }
}

/// Removes a source here and for every device; false when there is none with the id.
pub fn remove(state: &mut State, id: &str) -> bool {
    let Some(i) = state.sources.iter().position(|source| source.id == id) else { return false };
    let source = state.sources.remove(i);
    state.removed_sources.insert(source.id, after(source.changed));
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cloud::mem::MemCloud;

    fn source(id: &str, url: &str, changed: u64) -> Source {
        Source { id: id.into(), name: "Books".into(), url: url.into(), user: "me".into(), changed, ..Default::default() }
    }

    fn state(sources: &[Source]) -> State {
        State { sources: sources.to_vec(), ..Default::default() }
    }

    /// A device's list as it arrives through a cloud.
    fn sent(state: &State) -> Catalogs {
        Catalogs::parse(&Catalogs::of(state).render().unwrap()).unwrap()
    }

    /// The state after merging, as `apply` leaves it.
    fn merged(here: &State, others: &[&State]) -> State {
        let mut lists = Catalogs::default();
        others.iter().for_each(|other| lists.add(sent(other)));
        let change = merge(here, lists);
        State { sources: change.sources, removed_sources: change.removed, ..Default::default() }
    }

    const HOME: &str = "https://books.example/opds";

    #[test]
    fn an_added_catalog_reaches_the_other_device_without_its_sync_mark() {
        let mut pc = state(&[source("a1", HOME, 5)]);
        pc.sources[0].sync = true;
        pc.sources[0].version = Version::V2;
        let phone = merged(&state(&[]), &[&pc]);
        assert_eq!(phone.sources, [Source { sync: false, ..pc.sources[0].clone() }]);
        assert_eq!(merged(&pc, &[&phone]).sources, pc.sources, "and the mark stays where it was set");
    }

    #[test]
    fn the_later_change_wins_in_either_direction() {
        let older = state(&[source("a1", HOME, 5)]);
        let newer = state(&[Source { name: "Renamed".into(), ..source("a1", HOME, 6) }]);
        assert_eq!(merged(&older, &[&newer]).sources, newer.sources);
        assert_eq!(merged(&newer, &[&older]).sources, newer.sources);
    }

    #[test]
    fn a_removed_catalog_stays_removed_unless_changed_later() {
        let phone = state(&[source("a1", HOME, 5), source("b2", "https://other.example/opds", 5)]);
        let mut pc = phone.clone();
        assert!(remove(&mut pc, "a1"));
        assert!(!remove(&mut pc, "a1"));
        let after = merged(&phone, &[&pc]);
        assert_eq!(after.sources, [phone.sources[1].clone()]);
        assert_eq!(merged(&pc, &[&phone]).sources, after.sources, "the phone's old list doesn't bring it back");
        assert_eq!(merge(&phone, sent(&pc)).gone, ["a1"], "its password goes too");

        let edited = state(&[source("a1", HOME, u64::MAX)]);
        let back = merged(&pc, &[&edited]);
        assert!(back.sources.iter().any(|s| s.id == "a1"));
        assert!(back.removed_sources.is_empty());
    }

    #[test]
    fn the_same_catalog_added_on_two_devices_becomes_one_with_its_password() {
        // Saved before lists synced (no times), one address with a slash at the end.
        let pc = state(&[source("a1", HOME, 0)]);
        let mut phone = state(&[source("b2", &format!("{HOME}/"), 0)]);
        phone.sources[0].sync = true;
        let change = merge(&phone, sent(&pc));
        assert_eq!(change.moved, [("b2".to_string(), "a1".to_string())]);
        assert_eq!(change.gone, ["b2"]);
        assert!(change.other_login.is_empty());
        assert!(change.sources[0].sync, "the mark goes along");

        let (on_phone, on_pc) = (merged(&phone, &[&pc]), merged(&pc, &[&phone]));
        assert_eq!(Catalogs::of(&on_phone), Catalogs::of(&on_pc), "both devices come to the same list");
        assert_eq!(on_pc.sources.iter().map(|s| s.id.as_str()).collect::<Vec<_>>(), ["a1"]);
        // A third device still with the other id takes its password along too,
        // even though that id is already recorded as removed.
        let tablet = state(&[source("b2", HOME, 0)]);
        assert_eq!(merge(&tablet, sent(&on_pc)).moved, [("b2".to_string(), "a1".to_string())]);
    }

    #[test]
    fn two_versions_or_users_of_one_address_stay_apart() {
        let pc = state(&[source("a1", HOME, 1)]);
        let phone = state(&[
            Source { version: Version::V2, ..source("b2", HOME, 1) },
            Source { user: "other".into(), ..source("c3", HOME, 1) },
        ]);
        assert_eq!(merged(&pc, &[&phone]).sources.len(), 3);
    }

    #[test]
    fn a_password_never_follows_a_catalog_to_another_server_or_user() {
        let here = state(&[source("a1", HOME, 1)]);
        let other_login = |source: Source| merge(&here, sent(&state(&[source]))).other_login;
        for url in ["https://evil.example/opds", "http://books.example/opds", "https://books.example:8443/opds"] {
            assert_eq!(other_login(source("a1", url, 2)), ["a1"], "{url}");
        }
        assert_eq!(other_login(Source { user: "other".into(), ..source("a1", HOME, 2) }), ["a1"]);
        assert!(other_login(source("a1", "https://books.example/library/opds", 2)).is_empty(), "the same server");
    }

    #[test]
    fn what_a_cloud_may_not_bring_is_left_out() {
        let file = serde_json::json!({
            "version": 1,
            "future": true,
            "catalogs": {
                "a1": { "changed": 1, "name": "Fine", "url": HOME, "new": 1 },
                "a2": { "changed": 1, "name": "A later format", "url": HOME, "version": "3.0" },
                "a3": { "changed": 1, "name": "Not the web", "url": "file:///etc/passwd" },
                "a4": { "changed": 1, "name": "A password inside", "url": "https://me:secret@books.example/opds" },
                "google": { "changed": 1, "name": "A cloud's token", "url": HOME },
                "Google": { "changed": 1, "name": "The same to Windows", "url": HOME },
                "": { "changed": 1, "name": "No id", "url": HOME },
            },
        });
        let list = Catalogs::parse(file.to_string().as_bytes()).unwrap();
        assert_eq!(list.kept.keys().collect::<Vec<_>>(), ["a1"]);
        assert!(Catalogs::parse(b"not json").is_none());
    }

    #[test]
    fn an_address_with_a_password_in_it_stays_on_its_device() {
        let here = state(&[source("a1", "https://me:secret@books.example/opds", 1)]);
        assert!(!String::from_utf8(Catalogs::of(&here).render().unwrap()).unwrap().contains("secret"));
        assert_eq!(merged(&here, &[&state(&[])]).sources, here.sources);
    }

    #[test]
    fn only_a_shared_change_is_stamped_and_always_later_than_the_last() {
        let ahead = now_ms() + 1_000_000;
        let here = state(&[source("a1", HOME, ahead)]);
        let stamped = |mut source: Source| {
            stamp(&here, &mut source);
            source.changed
        };
        assert_eq!(stamped(Source { sync: true, ..source("a1", HOME, 0) }), ahead);
        assert_eq!(stamped(Source { name: "Renamed".into(), ..source("a1", HOME, 0) }), ahead + 1);
        assert!((1..ahead).contains(&stamped(source("b2", HOME, 0))), "a new one: now");
    }

    fn device(dir: &tempfile::TempDir, name: &str, sources: &[Source]) -> Store {
        let store = Store::load(dir.path().join(name).join("breader.json"));
        store
            .update(|s| {
                s.device_id = name.into();
                s.sources = sources.to_vec();
            })
            .unwrap();
        store
    }

    #[test]
    fn catalogs_travel_through_the_clouds_and_files_change_only_when_they_do() {
        let dir = tempfile::tempdir().unwrap();
        let (cloud, down) = (MemCloud::new(false), MemCloud::new(true));
        let clouds: [&dyn CloudStore; 2] = [&down, &cloud];
        let (pc, phone) = (device(&dir, "pc", &[source("a1", HOME, 0)]), device(&dir, "phone", &[]));

        assert!(!sync_through(&phone, &clouds).unwrap());
        assert!(cloud.names().is_empty(), "a device with no catalogs has nothing to say");
        assert!(!sync_through(&pc, &clouds).unwrap());
        assert_eq!(cloud.names(), ["catalogs-pc.json"]);
        assert!(sync_through(&phone, &clouds).unwrap());
        assert_eq!(phone.read(|s| s.sources.clone()), pc.read(|s| s.sources.clone()));
        assert_eq!(cloud.names(), ["catalogs-pc.json", "catalogs-phone.json"]);
        let puts = cloud.puts();
        assert!(!sync_through(&phone, &clouds).unwrap());
        assert!(!sync_through(&pc, &clouds).unwrap());
        assert_eq!(cloud.puts(), puts, "nothing changed, nothing written");

        // Another device's broken file costs nothing but itself.
        cloud.files.lock().unwrap().insert("catalogs-tab.json".into(), b"not json".to_vec());
        phone.update(|s| assert!(remove(s, "a1"))).unwrap();
        assert!(!sync_through(&phone, &clouds).unwrap());
        assert!(sync_through(&pc, &clouds).unwrap());
        assert!(pc.read(|s| s.sources.is_empty()));
    }

    #[test]
    fn with_no_cloud_to_read_nothing_changes() {
        let dir = tempfile::tempdir().unwrap();
        let pc = device(&dir, "pc", &[source("a1", HOME, 0), source("a2", HOME, 0)]);
        let before = pc.read(State::clone);
        assert!(!sync_through(&pc, &[&MemCloud::new(true)]).unwrap());
        assert!(!sync_through(&pc, &[]).unwrap());
        assert_eq!(pc.read(State::clone), before);
    }
}
