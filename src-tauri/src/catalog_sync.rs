//! The list of catalogs, the same on every device: each device writes its own
//! list to the connected clouds and merges everyone's (see Catalog sync in the
//! spec). Passwords never travel, and each device chooses for itself which
//! catalog syncs its reading progress.

use crate::catalog::{self, Source};
use crate::clock::{now_nanos, time_after};
use crate::cloud::{self, CloudStore, Synced};
use crate::modules;
use crate::opds::Version;
use crate::platform::{Active, Platform};
use crate::store::{State, Store};
use crate::sync_cmds::device_id;
use crate::CmdResult;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{BTreeMap, HashMap};
use std::sync::{Mutex, MutexGuard, PoisonError};

/// The file's envelope version.
const CATALOGS_VERSION: u32 = 1;

/// Held while the sources and their passwords change together, so a save and
/// a sync never mix one catalog's address with another's password.
static SOURCES: Mutex<()> = Mutex::new(());

/// Waits for another change of the sources to end, and keeps others out.
pub fn lock_sources() -> MutexGuard<'static, ()> {
    SOURCES.lock().unwrap_or_else(PoisonError::into_inner)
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
    /// Its address is as typed (see `Source`): the first device that reaches
    /// the server finds the catalog for all.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    unchecked: bool,
}

impl Catalog {
    /// What a source shares.
    fn of(source: &Source) -> Self {
        Catalog {
            changed: source.changed,
            name: source.name.clone(),
            url: source.url.clone(),
            user: source.user.clone(),
            version: source.version,
            unchecked: source.unchecked,
        }
    }

    /// What makes two catalogs the same one, whatever ids their devices gave
    /// them: the address, the user and the version of OPDS.
    fn key(&self) -> (&str, &str, Version) {
        (self.url.trim_end_matches('/'), &self.user, self.version)
    }

    /// Whether the password kept for a source is this catalog's too: the same
    /// user on the same server.
    fn same_login(&self, source: &Source) -> bool {
        self.user == source.user && catalog::same_server(&self.url, &source.url)
    }
}

/// Whether an id is like those the app makes. Only such ids go to the clouds
/// or come from them: others could name a cloud's token in the credential store.
fn shared_id(id: &str) -> bool {
    !id.is_empty() && id.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f' | b'-')) && !cloud::is_token_id(id)
}

/// Whether a catalog may go to the clouds or come from them: a web address
/// under an id of ours. One with a password written into it stays on its device.
fn shared(id: &str, catalog: &Catalog) -> bool {
    shared_id(id) && catalog::check_url(&catalog.url).is_ok_and(|url| url.password().is_none())
}

/// A device's list of catalogs by id, and what it knows of ids no longer used.
#[derive(Debug, Default, Clone, PartialEq)]
struct Catalogs {
    kept: BTreeMap<String, Catalog>,
    /// When a catalog was removed (ms).
    removed: BTreeMap<String, u64>,
    /// The id a catalog goes on under since it was found to be the same as
    /// another: always a smaller one, so following them ends.
    joined: BTreeMap<String, String>,
}

/// The list as its file keeps it; unknown fields are tolerated on load.
#[derive(Serialize, Deserialize)]
struct CatalogsFile<T> {
    version: u32,
    catalogs: BTreeMap<String, T>,
    #[serde(default)]
    removed: BTreeMap<String, u64>,
    #[serde(default)]
    joined: BTreeMap<String, String>,
}

/// The id a catalog goes on under, by what was joined: its own when nothing was.
fn id_now<'a>(joined: &'a BTreeMap<String, String>, id: &'a str) -> &'a str {
    let mut id = id;
    while let Some(next) = joined.get(id).filter(|next| next.as_str() < id) {
        id = next;
    }
    id
}

/// Whether this version reads all that a device's file says; else the file has more than was merged.
fn reads_whole(body: &[u8]) -> bool {
    let (Ok(file), Some(list)) = (serde_json::from_slice::<Value>(body), Catalogs::parse(body)) else { return false };
    let known = |value: &Value, catalog: &Catalog| serde_json::to_value(catalog).is_ok_and(|read| cloud::only_known(value, &read));
    let taken = |(id, value): (&String, &Value)| list.kept.get(id).is_some_and(|catalog| known(value, catalog));
    let count = |name: &str| file[name].as_object().map_or(0, |all| all.len());
    cloud::first_version(body)
        && file.as_object().is_some_and(|all| all.keys().all(|name| ["version", "catalogs", "removed", "joined"].contains(&name.as_str())))
        && file["catalogs"].as_object().is_some_and(|all| all.iter().all(taken))
        && count("joined") == list.joined.len()
}

impl Catalogs {
    /// This device's list.
    fn of(state: &State) -> Self {
        Catalogs {
            kept: state.sources.iter().map(|source| (source.id.clone(), Catalog::of(source))).collect(),
            removed: state.removed_sources.clone(),
            joined: state.joined_sources.clone(),
        }
    }

    /// Reads a device's file; `None` when it isn't one. A catalog this build
    /// can't read or may not take is left out, without costing the others.
    fn parse(body: &[u8]) -> Option<Self> {
        let file: CatalogsFile<Value> = serde_json::from_slice(body).ok()?;
        let read = |(id, value)| Some((id, serde_json::from_value::<Catalog>(value).ok()?));
        let kept = file.catalogs.into_iter().filter_map(read).filter(|(id, catalog)| shared(id, catalog)).collect();
        let joined = file.joined.into_iter().filter(|(id, into)| shared_id(id) && shared_id(into)).collect();
        Some(Catalogs { kept, removed: file.removed, joined })
    }

    /// The file of this list: the same bytes for the same list.
    fn render(&self) -> CmdResult<Vec<u8>> {
        let catalogs = self.kept.iter().filter(|(id, catalog)| shared(id, catalog)).map(|(id, catalog)| (id.clone(), catalog)).collect();
        let file = CatalogsFile { version: CATALOGS_VERSION, catalogs, removed: self.removed.clone(), joined: self.joined.clone() };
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
        for (id, into) in other.joined {
            let now = self.joined.entry(id).or_insert_with(|| into.clone());
            if into < *now {
                *now = into;
            }
        }
    }

    /// Leaves each catalog once: kept or removed, whichever came later, and
    /// the same catalog added on several devices under the smallest of its
    /// ids. What a device still says of a joined id, it says of the catalog
    /// that id goes on under.
    fn combine(&mut self) {
        let Catalogs { kept, removed, joined } = self;
        for (id, catalog) in std::mem::take(kept) {
            let latest = kept.entry(id_now(joined, &id).to_string()).or_insert_with(|| catalog.clone());
            if catalog > *latest {
                *latest = catalog;
            }
        }
        for (id, at) in std::mem::take(removed) {
            let latest = removed.entry(id_now(joined, &id).to_string()).or_default();
            *latest = at.max(*latest);
        }
        kept.retain(|id, catalog| removed.get(id).is_none_or(|at| catalog.changed > *at));
        removed.retain(|id, _| !kept.contains_key(id));
        let mut once: Vec<(String, Catalog)> = Vec::new();
        for (id, catalog) in std::mem::take(kept) {
            match once.iter_mut().find(|(_, first)| first.key() == catalog.key()) {
                Some((first_id, first)) => {
                    joined.insert(id, first_id.clone());
                    if catalog > *first {
                        *first = catalog;
                    }
                }
                None => once.push((id, catalog)),
            }
        }
        kept.extend(once);
    }

    /// The id a source goes on under: its own or the one it was joined with,
    /// else that of the same catalog added anew; `None` when it is gone.
    fn id_of(&self, source: &Source) -> Option<&str> {
        let catalog = Catalog::of(source);
        let own = self.kept.get_key_value(id_now(&self.joined, &source.id));
        own.or_else(|| self.kept.iter().find(|(_, kept)| kept.key() == catalog.key())).map(|(id, _)| id.as_str())
    }
}

/// This device's sources for a combined list: in their order here, new ones at
/// the end. Each keeps this device's choice of the one that syncs progress and
/// its password, the latest one kept when several sources became one; a
/// catalog that is new here, or went to another server or user, starts without.
fn sources_from(list: &Catalogs, here: &[Source], has_password: impl Fn(&Source) -> bool) -> Vec<Source> {
    let mut before: Vec<(&str, Vec<&Source>)> = Vec::new();
    for source in here {
        let Some(id) = list.id_of(source) else { continue };
        match before.iter_mut().find(|(known, _)| *known == id) {
            Some((_, same)) => same.push(source),
            None => before.push((id, vec![source])),
        }
    }
    let new: Vec<&str> = list.kept.keys().map(String::as_str).filter(|id| before.iter().all(|(known, _)| known != id)).collect();
    before.extend(new.into_iter().map(|id| (id, Vec::new())));
    let source = |(id, mut same): (&str, Vec<&Source>)| {
        let catalog = &list.kept[id];
        let sync = same.iter().any(|source| source.sync);
        same.retain(|source| catalog.same_login(source));
        same.sort_by_key(|source| std::cmp::Reverse(source.changed));
        let login = match same[..] {
            [only] => Some(only),
            _ => same.iter().copied().find(|source| has_password(source)),
        };
        let password_id = login.map_or_else(|| format!("{id}-{:x}", now_nanos()), |source| source.password_id().to_string());
        let Catalog { changed, name, url, user, version, unchecked } = catalog.clone();
        Source { id: id.into(), name, url, user, sync, version, unchecked, changed, password_id }
    };
    before.into_iter().map(source).collect()
}

/// Merges the other devices' lists into this device's; true when its catalogs
/// changed. Passwords no source uses any more are forgotten.
fn apply(store: &Store, others: Catalogs) -> CmdResult<bool> {
    let _lock = lock_sources();
    let (here, own) = store.read(|s| (s.sources.clone(), Catalogs::of(s)));
    let mut list = own.clone();
    list.add(others);
    list.combine();
    if list == own {
        return Ok(false);
    }
    let sources = sources_from(&list, &here, |source| Active::has_password(source.password_id()));
    let changed = list.kept != own.kept;
    let unused = here.into_iter().filter(|before| sources.iter().all(|source| source.password_id() != before.password_id())).collect::<Vec<_>>();
    store
        .update(|s| {
            s.sources = sources;
            s.removed_sources = list.removed;
            s.joined_sources = list.joined;
        })
        .map_err(|e| e.to_string())?;
    unused.iter().for_each(catalog::forget_password);
    Ok(changed)
}

/// The clouds the list goes through now: connected, with their modules on.
/// None while Catalogs is off. (Progress sync may be off: it is about
/// reading positions.)
fn clouds(store: &Store) -> Vec<&'static dyn CloudStore> {
    cloud::stores().into_iter().filter(|cloud| goes_through(store, *cloud) && cloud.connected()).collect()
}

/// Whether the list goes through this cloud while it is connected: its
/// module and Catalogs are on.
pub fn goes_through(store: &Store, cloud: &dyn CloudStore) -> bool {
    store.read(|s| !modules::is_off(s, modules::id::CATALOGS) && !modules::is_off(s, cloud.module()))
}


/// Brings this device's catalogs and the clouds' into step.
pub fn sync(store: &Store) -> CmdResult<Synced> {
    sync_through(store, &clouds(store))
}

/// Merges the lists in these clouds into this device's, then writes it to each
/// cloud that holds another one. A cloud that can't be read is left for the
/// next time; its failure shows in the settings.
fn sync_through(store: &Store, clouds: &[&dyn CloudStore]) -> CmdResult<Synced> {
    let layout = cloud::catalogs_layout();
    let read: Vec<_> = clouds.iter().filter_map(|cloud| Some((*cloud, cloud::device_files(*cloud, &layout)?))).collect();
    if read.is_empty() {
        return Ok(Synced::default());
    }
    let mut others = Catalogs::default();
    read.iter().flat_map(|(_, files)| files.values()).filter_map(|body| Catalogs::parse(body)).for_each(|list| others.add(list));
    let changed = apply(store, others)?;
    let mine = store.read(Catalogs::of);
    let body = mine.render()?;
    let own = layout.own(&device_id(store)?);
    let mut taken = HashMap::new();
    for (cloud, files) in read {
        let written = files.get(&own);
        // A device that never had a catalog has nothing to say.
        let settled = written == Some(&body) || (written.is_none() && mine == Catalogs::default());
        if settled || cloud::put_file(cloud, &own, &body).is_ok() {
            taken.insert(cloud.id(), cloud::whole_files(&files, reads_whole));
        }
    }
    Ok(Synced { changed, taken })
}

/// Stamps a source about to be saved here. A change the devices don't share
/// (which catalog syncs progress) keeps the time, so it never wins over
/// another device's change.
pub fn stamp(state: &State, source: &mut Source) {
    let before = state.sources.iter().find(|s| s.id == source.id);
    source.changed = before.map_or(0, |s| s.changed);
    if before.is_none_or(|s| Catalog::of(s) != Catalog::of(source)) {
        source.changed = time_after(source.changed);
    }
}

/// Removes a source here and for every device; returns it, for its password.
pub fn remove(state: &mut State, id: &str) -> Option<Source> {
    let i = state.sources.iter().position(|source| source.id == id)?;
    let source = state.sources.remove(i);
    state.removed_sources.insert(source.id.clone(), time_after(source.changed));
    Some(source)
}

/// The source with an id, or the one it was joined with since.
pub fn source_now<'a>(state: &'a State, id: &str) -> Option<&'a Source> {
    let id = id_now(&state.joined_sources, id);
    state.sources.iter().find(|source| source.id == id)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::clock::now_ms;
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

    /// The state after merging, as `apply` leaves it; every source here has a
    /// password but those named without one.
    fn merged_without(here: &State, others: &[&State], without: &[&str]) -> State {
        let mut list = Catalogs::of(here);
        others.iter().for_each(|other| list.add(sent(other)));
        list.combine();
        let sources = sources_from(&list, &here.sources, |source| !without.contains(&source.password_id()));
        State { sources, removed_sources: list.removed, joined_sources: list.joined, ..Default::default() }
    }

    fn merged(here: &State, others: &[&State]) -> State {
        merged_without(here, others, &[])
    }

    /// The lists are the same on both devices.
    fn agree(a: &State, b: &State) {
        assert_eq!(Catalogs::of(a), Catalogs::of(b));
    }

    const HOME: &str = "https://books.example/opds";

    #[test]
    fn an_added_catalog_reaches_the_other_device_without_its_sync_mark() {
        let mut pc = state(&[source("a1", HOME, 5)]);
        pc.sources[0].sync = true;
        pc.sources[0].version = Version::V2;
        pc.sources[0].unchecked = true;
        let phone = merged(&state(&[]), &[&pc]);
        agree(&phone, &pc);
        assert!(!phone.sources[0].sync);
        assert_ne!(phone.sources[0].password_id(), "a1", "a password another install keeps under the id isn't taken");
        let pc = merged(&pc, &[&phone]);
        assert!(pc.sources[0].sync, "the mark stays where it was set");
        assert_eq!(pc.sources[0].password_id(), "a1");
    }

    #[test]
    fn the_later_change_wins_in_either_direction() {
        let older = state(&[source("a1", HOME, 5)]);
        let newer = state(&[Source { name: "Renamed".into(), ..source("a1", HOME, 6) }]);
        agree(&merged(&older, &[&newer]), &newer);
        agree(&merged(&newer, &[&older]), &newer);
    }

    #[test]
    fn a_removed_catalog_stays_removed_unless_changed_later() {
        let phone = state(&[source("a1", HOME, 5), source("b2", "https://other.example/opds", 5)]);
        let mut pc = phone.clone();
        assert_eq!(remove(&mut pc, "a1"), Some(phone.sources[0].clone()));
        assert_eq!(remove(&mut pc, "a1"), None);
        let after = merged(&phone, &[&pc]);
        assert_eq!(after.sources.iter().map(|s| s.id.as_str()).collect::<Vec<_>>(), ["b2"]);
        agree(&merged(&pc, &[&phone]), &after);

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
        let (on_phone, on_pc) = (merged(&phone, &[&pc]), merged(&pc, &[&phone]));
        agree(&on_phone, &on_pc);
        let [source] = &on_phone.sources[..] else { panic!("one catalog") };
        assert_eq!((source.id.as_str(), source.password_id()), ("a1", "b2"), "with the password kept here");
        assert!(source.sync, "and the mark");
    }

    #[test]
    fn a_device_with_the_old_id_follows_a_joined_catalog() {
        let pc = merged(&state(&[source("a1", HOME, 1)]), &[&state(&[source("b2", HOME, 1)])]);
        // Changed on the PC before the phone, still with b2, synced.
        let mut changed = pc.clone();
        changed.sources[0] = Source { version: Version::V2, changed: 2, ..pc.sources[0].clone() };
        let mut phone = state(&[source("b2", HOME, 1)]);
        phone.sources[0].sync = true;
        let on_phone = merged(&phone, &[&changed]);
        agree(&on_phone, &changed);
        assert_eq!(on_phone.sources[0].password_id(), "b2");
        assert!(on_phone.sources[0].sync);

        // Or changed on the phone: the same catalog changes, no second one comes.
        let renamed = state(&[Source { name: "Renamed".into(), url: "https://books.example/new".into(), ..source("b2", HOME, 3) }]);
        let on_pc = merged(&changed, &[&renamed]);
        assert_eq!(on_pc.sources.iter().map(|s| (s.id.as_str(), s.name.as_str())).collect::<Vec<_>>(), [("a1", "Renamed")]);
        agree(&merged(&renamed, &[&changed]), &on_pc);

        // Or removed there: it is gone.
        remove(&mut phone, "b2").unwrap();
        assert!(merged(&changed, &[&phone]).sources.is_empty());
    }

    #[test]
    fn of_two_sources_here_that_are_one_the_latest_password_stays() {
        let here = state(&[source("a1", HOME, 1), source("b2", HOME, 2)]);
        assert_eq!(merged(&here, &[]).sources[0].password_id(), "b2");
        assert_eq!(merged_without(&here, &[], &["b2"]).sources[0].password_id(), "a1");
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
        let password_id = |source: Source| merged(&here, &[&state(&[source])]).sources[0].password_id().to_string();
        for url in ["https://evil.example/opds", "http://books.example/opds", "https://books.example:8443/opds"] {
            assert_ne!(password_id(source("a1", url, 2)), "a1", "{url}");
        }
        assert_ne!(password_id(Source { user: "other".into(), ..source("a1", HOME, 2) }), "a1");
        assert_eq!(password_id(source("a1", "https://books.example/library/opds", 2)), "a1", "the same server");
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
        agree(&merged(&here, &[&state(&[])]), &here);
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

    #[test]
    fn with_the_catalogs_off_no_cloud_is_asked() {
        let dir = tempfile::tempdir().unwrap();
        let phone = device(&dir, "phone", &[source("a1", HOME, 1)]);
        phone.update(|s| s.settings.extend([("disabledModules".into(), serde_json::json!([modules::id::CATALOGS]))])).unwrap();
        assert!(clouds(&phone).is_empty());
        assert_eq!(phone.read(|s| (s.sources.len(), s.removed_sources.len())), (1, 0), "the list waits");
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

        assert!(!sync_through(&phone, &clouds).unwrap().changed);
        assert!(cloud.names().is_empty(), "a device with no catalogs has nothing to say");
        assert!(!sync_through(&pc, &clouds).unwrap().changed);
        assert_eq!(cloud.names(), ["catalogs-pc.json"]);
        assert!(sync_through(&phone, &clouds).unwrap().changed);
        agree(&phone.read(State::clone), &pc.read(State::clone));
        assert_eq!(cloud.names(), ["catalogs-pc.json", "catalogs-phone.json"]);
        let puts = cloud.puts();
        assert!(!sync_through(&phone, &clouds).unwrap().changed);
        assert!(!sync_through(&pc, &clouds).unwrap().changed);
        assert_eq!(cloud.puts(), puts, "nothing changed, nothing written");

        // Another device's broken file costs nothing but itself.
        cloud.files.lock().unwrap().insert("catalogs-tab.json".into(), b"not json".to_vec());
        phone.update(|s| assert!(remove(s, "a1").is_some())).unwrap();
        assert!(!sync_through(&phone, &clouds).unwrap().changed);
        assert!(sync_through(&pc, &clouds).unwrap().changed);
        assert!(pc.read(|s| s.sources.is_empty()));
    }

    #[test]
    fn with_no_cloud_to_read_nothing_changes() {
        let dir = tempfile::tempdir().unwrap();
        let pc = device(&dir, "pc", &[source("a1", HOME, 0), source("a2", HOME, 0)]);
        let before = pc.read(State::clone);
        assert!(!sync_through(&pc, &[&MemCloud::new(true)]).unwrap().changed);
        assert!(!sync_through(&pc, &[]).unwrap().changed);
        assert_eq!(pc.read(State::clone), before);
    }

    #[test]
    fn a_file_with_more_than_this_version_takes_is_not_read_whole() {
        let file = |catalog: &str| format!(r#"{{"version":1,"catalogs":{{"1a":{catalog}}}}}"#).into_bytes();
        assert!(reads_whole(&file(r#"{"name":"Home","url":"https://a.example/opds"}"#)));
        assert!(!reads_whole(&file(r#"{"name":"Home","url":"https://a.example/opds","colour":"red"}"#)), "a field it doesn't know");
        assert!(!reads_whole(&file(r#"{"name":"Home","url":"newer://a.example"}"#)), "a catalog it leaves out");
        assert!(!reads_whole(br#"{"version":2,"catalogs":{}}"#));
        assert!(!reads_whole(b"{}"));
        let list = Catalogs::parse(&file(r#"{"name":"Home","url":"https://a.example/opds","unchecked":true}"#)).unwrap();
        assert!(reads_whole(&list.render().unwrap()), "its own");
    }
}
