//! The corrections of books' text, the same on every device: each device
//! writes all it knows to the connected clouds and merges everyone's (see
//! Corrections sync in the spec). They are a set with removals (SyncKit's
//! class C): of each correction the latest change or removal counts.

use crate::clock::{now_ms, time_after};
use crate::cloud::{self, CloudStore};
use crate::store::{Correction, State, Store};
use crate::sync_cmds::device_id;
use crate::CmdResult;
use serde_json::Value;
use std::collections::BTreeMap;
use synckit::{Format, Json, Member};

/// What every device calls a correction: its book and its id. (A repaired
/// copy's corrections have the ids of the old book's.)
fn key(fingerprint: &str, id: &str) -> String {
    format!("{fingerprint}/{id}")
}

/// Keeps a correction of a book as changed here and now, in place of the one with its id.
pub fn put(state: &mut State, fingerprint: &str, correction: Correction) {
    let removed = state.removed_corrections.remove(&key(fingerprint, &correction.id)).unwrap_or(0);
    let list = state.corrections.entry(fingerprint.into()).or_default();
    let known = list.iter_mut().find(|c| c.id == correction.id);
    let changed = time_after(known.as_ref().map_or(0, |c| c.changed).max(removed));
    let correction = Correction { changed, by: String::new(), ..correction };
    match known {
        Some(known) => *known = correction,
        None => list.push(correction),
    }
}

/// Removes a correction here and for every device; a book left with none is forgotten.
pub fn remove(state: &mut State, fingerprint: &str, id: &str) {
    let Some(list) = state.corrections.get_mut(fingerprint) else { return };
    let Some(i) = list.iter().position(|c| c.id == id) else { return };
    let gone = list.remove(i);
    if list.is_empty() {
        state.corrections.remove(fingerprint);
    }
    state.removed_corrections.insert(key(fingerprint, id), time_after(gone.changed));
}

/// A correction as the clouds keep it, `device` its writer when it was changed here.
fn member(fingerprint: &str, correction: &Correction, device: &str) -> CmdResult<Member> {
    let mut data = serde_json::to_value(correction).map_err(|e| e.to_string())?;
    // The record itself says these.
    if let Some(fields) = data.as_object_mut() {
        ["id", "changed", "by"].iter().for_each(|name| drop(fields.remove(*name)));
    }
    let device = if correction.by.is_empty() { device } else { &correction.by };
    Ok(Member { key: key(fingerprint, &correction.id), added: correction.changed, removed: None, device: device.into(), data })
}

/// The book and the correction of a member; `None` for one this version can't
/// show, such as one without a place.
fn correction(member: &Member, device: &str) -> Option<(String, Correction)> {
    let (fingerprint, id) = member.key.split_once('/').filter(|(book, id)| !book.is_empty() && !id.is_empty())?;
    let read: Correction = serde_json::from_value(member.data.clone()).ok()?;
    let by = if member.device == device { String::new() } else { member.device.clone() };
    let placed = read.cfi.starts_with("epubcfi(") && read.cfi.ends_with(')') && !read.text.is_empty();
    placed.then(|| (fingerprint.into(), Correction { id: id.into(), changed: member.added, by, ..read }))
}

/// All this device knows: its corrections, and the removals.
fn known(state: &State, device: &str) -> CmdResult<BTreeMap<String, Member>> {
    let mut members = BTreeMap::new();
    for (book, list) in &state.corrections {
        for correction in list {
            let member = member(book, correction, device)?;
            members.insert(member.key.clone(), member);
        }
    }
    for (key, at) in &state.removed_corrections {
        members.insert(key.clone(), Member { key: key.clone(), added: 0, removed: Some(*at), device: String::new(), data: Value::Null });
    }
    Ok(members)
}

/// The members of a device's file; none when it isn't one, so a broken file costs only itself.
fn parse(body: &[u8]) -> Vec<Member> {
    Json.parse(body).unwrap_or_default()
}

/// Merges other members into this device's; true when its corrections
/// changed. A removal older than `synckit::KEEP_MS` is forgotten once no
/// file still has the correction, or it would come back; `all` says that
/// every cloud could be asked.
fn merge(state: &mut State, others: &[Member], device: &str, all: bool, now: u64) -> CmdResult<bool> {
    let mut merged = known(state, device)?;
    for other in others.iter().filter(|m| !m.present() || correction(m, device).is_some()) {
        if merged.get(&other.key).is_none_or(|have| other.beats(have)) {
            merged.insert(other.key.clone(), other.clone());
        }
    }
    let old = |m: &Member| !m.present() && m.event_time().saturating_add(synckit::KEEP_MS) < now;
    let still_there = |key: &str| others.iter().any(|m| m.key == key && m.present());
    merged.retain(|key, m| !(all && old(m)) || still_there(key));
    let mut changed = false;
    let mut removed = BTreeMap::new();
    for (key, member) in merged {
        let Some((book, id)) = key.split_once('/') else { continue };
        if !member.present() {
            if let Some(list) = state.corrections.get_mut(book) {
                let before = list.len();
                list.retain(|c| c.id != id);
                changed |= list.len() < before;
            }
            removed.insert(key, member.event_time());
        } else if let Some((book, correction)) = correction(&member, device) {
            let list = state.corrections.entry(book).or_default();
            match list.iter_mut().find(|c| c.id == correction.id) {
                Some(have) if (have.changed, &have.by) == (correction.changed, &correction.by) => {}
                Some(have) => {
                    *have = correction;
                    changed = true;
                }
                None => {
                    list.push(correction);
                    changed = true;
                }
            }
        }
    }
    state.corrections.retain(|_, list| !list.is_empty());
    state.removed_corrections = removed;
    Ok(changed)
}

/// Brings this device's corrections and the clouds' into step; true when the
/// corrections here changed.
pub fn sync(store: &Store) -> CmdResult<bool> {
    let clouds: Vec<_> = cloud::stores().into_iter().filter(|cloud| store.read(|s| cloud.carries_reading(s)) && cloud.connected()).collect();
    sync_through(store, &clouds, now_ms())
}

/// Merges the corrections in these clouds into this device's, then writes them
/// to each cloud where this device's file says otherwise. A cloud that can't
/// be read is left for the next time; its failure shows in the settings.
fn sync_through(store: &Store, clouds: &[&dyn CloudStore], now: u64) -> CmdResult<bool> {
    let layout = cloud::corrections_layout();
    let read: Vec<_> = clouds.iter().filter_map(|cloud| Some((*cloud, cloud::device_files(*cloud, &layout)?))).collect();
    if read.is_empty() {
        return Ok(false);
    }
    let device = device_id(store)?;
    let others: Vec<Member> = read.iter().flat_map(|(_, files)| files.values()).flat_map(|body| parse(body)).collect();
    let all = read.len() == clouds.len();
    // Tried on a copy first: the config is written only when something changed.
    let before = store.read(State::clone);
    let mut after = before.clone();
    merge(&mut after, &others, &device, all, now)?;
    let mut changed = Ok(false);
    if after != before {
        store.update(|s| changed = merge(s, &others, &device, all, now)).map_err(|e| e.to_string())?;
    }
    let mine: Vec<Member> = store.read(|s| known(s, &device))?.into_values().collect();
    let body = Json.render(&mine)?;
    let own = layout.own(&device);
    for (cloud, files) in read {
        let written = files.get(&own);
        // A device that never had a correction has nothing to say.
        if written != Some(&body) && (written.is_some() || !mine.is_empty()) {
            let _ = cloud::put_file(cloud, &own, &body);
        }
    }
    changed
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cloud::mem::MemCloud;

    const DAY: u64 = 24 * 60 * 60 * 1000;

    fn device(dir: &tempfile::TempDir, name: &str) -> Store {
        let store = Store::load(dir.path().join(name).join("breader.json"));
        store.update(|s| s.device_id = name.into()).unwrap();
        store
    }

    fn slip(id: &str, fix: &str) -> Correction {
        Correction { id: id.into(), cfi: "epubcfi(/6/2!/4/2,/1:0,/1:5)".into(), fraction: 0.1 + 0.2, text: "wrnog".into(), fix: fix.into(), ..Default::default() }
    }

    fn save(store: &Store, id: &str, fix: &str) {
        store.update(|s| put(s, "book", slip(id, fix))).unwrap();
    }

    fn delete(store: &Store, id: &str) {
        store.update(|s| remove(s, "book", id)).unwrap();
    }

    /// What a device's corrections of the book say, by id.
    fn fixes(store: &Store) -> Vec<(String, String)> {
        let mut found: Vec<_> = store.read(|s| s.corrections.get("book").cloned().unwrap_or_default()).into_iter().map(|c| (c.id, c.fix)).collect();
        found.sort();
        found
    }

    fn pair(id: &str, fix: &str) -> (String, String) {
        (id.into(), fix.into())
    }

    #[test]
    fn corrections_travel_and_the_latest_change_wins() {
        let dir = tempfile::tempdir().unwrap();
        let (cloud, down) = (MemCloud::new(false), MemCloud::new(true));
        let clouds: [&dyn CloudStore; 2] = [&down, &cloud];
        let (pc, phone) = (device(&dir, "pc"), device(&dir, "phone"));
        let sync = |store: &Store| sync_through(store, &clouds, now_ms()).unwrap();

        assert!(!sync(&pc));
        assert!(cloud.names().is_empty(), "a device without corrections has nothing to say");
        save(&phone, "a", "wrong");
        assert!(!sync(&phone));
        assert!(sync(&pc));
        assert_eq!(fixes(&pc), [pair("a", "wrong")]);
        assert_eq!(cloud.names(), ["corrections-pc.json", "corrections-phone.json"]);

        // Changed on the PC, whose clock doesn't matter: it saw the phone's.
        save(&pc, "a", "right");
        assert!(!sync(&pc));
        assert!(sync(&phone));
        assert_eq!(fixes(&phone), [pair("a", "right")]);

        let puts = cloud.puts();
        assert!(!sync(&pc) && !sync(&phone));
        sync(&pc);
        sync(&phone);
        let settled = cloud.puts();
        assert!(settled <= puts + 2, "each writes what it took once");
        assert!(!sync(&pc) && !sync(&phone));
        assert_eq!(cloud.puts(), settled, "nothing changed, nothing written");
    }

    #[test]
    fn a_removed_correction_stays_removed_unless_changed_later() {
        let dir = tempfile::tempdir().unwrap();
        let cloud = MemCloud::new(false);
        let (pc, phone) = (device(&dir, "pc"), device(&dir, "phone"));
        let sync = |store: &Store| sync_through(store, &[&cloud], now_ms()).unwrap();
        save(&phone, "a", "wrong");
        save(&phone, "b", "two");
        sync(&phone);
        sync(&pc);
        delete(&pc, "a");
        sync(&pc);
        assert!(sync(&phone), "the phone's own file still lists it");
        assert_eq!(fixes(&phone), [pair("b", "two")]);
        assert!(!sync(&pc));
        assert_eq!(fixes(&pc), [pair("b", "two")]);

        // A window that still showed it saves it: that is a later change.
        save(&phone, "a", "again");
        sync(&phone);
        assert!(sync(&pc));
        assert_eq!(fixes(&pc), [pair("a", "again"), pair("b", "two")]);
        assert!(pc.read(|s| s.removed_corrections.is_empty()));
    }

    #[test]
    fn an_old_removal_goes_once_no_file_has_the_correction() {
        let dir = tempfile::tempdir().unwrap();
        let cloud = MemCloud::new(false);
        let (pc, phone) = (device(&dir, "pc"), device(&dir, "phone"));
        save(&phone, "a", "wrong");
        sync_through(&phone, &[&cloud], now_ms()).unwrap();
        sync_through(&pc, &[&cloud], now_ms()).unwrap();
        delete(&pc, "a");
        let later = now_ms() + synckit::KEEP_MS + DAY;
        let removals = |store: &Store| store.read(|s| s.removed_corrections.len());
        // The phone was away all along: its file still has the correction.
        sync_through(&pc, &[&cloud], later).unwrap();
        assert_eq!((fixes(&pc).len(), removals(&pc)), (0, 1));
        // A cloud that can't be asked might have it too.
        assert!(sync_through(&phone, &[&cloud, &MemCloud::new(true)], later).unwrap());
        assert_eq!((fixes(&phone).len(), removals(&phone)), (0, 1));
        for store in [&pc, &phone, &pc, &phone] {
            sync_through(store, &[&cloud], later).unwrap();
        }
        assert_eq!((removals(&pc), removals(&phone)), (0, 0));
        assert_eq!((fixes(&pc).len(), fixes(&phone).len()), (0, 0), "and it doesn't come back");
    }

    #[test]
    fn what_a_cloud_brings_is_checked() {
        let dir = tempfile::tempdir().unwrap();
        let cloud = MemCloud::new(false);
        let pc = device(&dir, "pc");
        let file = |name: &str, body: &str| drop(cloud.files.lock().unwrap().insert(name.into(), body.as_bytes().to_vec()));
        file("corrections-broken.json", "not json");
        file(
            "corrections-tab.json",
            r#"{"version":2,"records":[
                {"key":"book/a","added":5,"removed":null,"device":"tab","data":{"cfi":"epubcfi(/6/2!/4)","text":"teh","fix":"the","colour":"red"}},
                {"key":"book/nowhere","added":5,"removed":null,"device":"tab","data":{"cfi":"page 5","text":"teh"}},
                {"key":"no-book","added":5,"removed":null,"device":"tab","data":{"cfi":"epubcfi(/6/2!/4)","text":"teh"}}
            ]}"#,
        );
        assert!(sync_through(&pc, &[&cloud], now_ms()).unwrap());
        assert_eq!(fixes(&pc), [pair("a", "the")]);
        assert_eq!(pc.read(|s| s.corrections["book"][0].by.clone()), "tab");
        assert!(!sync_through(&pc, &[&MemCloud::new(true)], now_ms()).unwrap(), "no cloud to read, nothing changes");
        assert_eq!(fixes(&pc).len(), 1);
    }
}
