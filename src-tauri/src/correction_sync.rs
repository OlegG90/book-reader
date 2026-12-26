//! The corrections of books' text, the same on every device: each device
//! writes all it knows to the connected clouds and merges everyone's (see
//! Corrections sync in the spec). They are a set with removals (SyncKit's
//! class C): of each correction the latest change or removal counts.

use crate::clock::{now_ms, time_after};
use crate::cloud::{self, CloudStore, ReadFiles, Synced};
use crate::store::{Correction, State, Store};
use crate::sync_cmds::device_id;
use crate::CmdResult;
use serde_json::Value;
use std::collections::{BTreeMap, HashMap};
use std::sync::Mutex;
use synckit::{Format, Json, Member, MergedSet, MAX_RECORDS_BYTES};
use tauri::{AppHandle, Emitter};

/// Says in every window that corrections changed.
pub fn corrections_changed(app: &AppHandle) {
    let _ = app.emit("corrections-changed", ());
}

/// What every device calls a correction: its book and its id. (A repaired
/// copy's corrections have the ids of the old book's.)
fn key(fingerprint: &str, id: &str) -> String {
    format!("{fingerprint}/{id}")
}

/// Keeps a correction of a book as changed here and now, in place of the one with its id.
pub fn put(state: &mut State, fingerprint: &str, correction: Correction) {
    let changed = time_after(last_event(state, fingerprint, &correction.id));
    keep(state, fingerprint, Correction { changed, by: String::new(), ..correction });
}

/// Removes a correction here and for every device; a book left with none is forgotten.
pub fn remove(state: &mut State, fingerprint: &str, id: &str) {
    if let Some(gone) = take_out(state, fingerprint, id) {
        state.removed_corrections.insert(key(fingerprint, id), time_after(gone.changed));
    }
}

/// Gives a book corrections that came over from another copy of it, as old as
/// they were: one changed or removed later in this copy stays so.
pub fn take_over(state: &mut State, fingerprint: &str, corrections: Vec<Correction>) {
    for correction in corrections {
        if comes_over(state, fingerprint, &correction) {
            keep(state, fingerprint, correction);
        }
    }
}

/// Whether a correction of a book would come over to a copy of it: not when the copy
/// has it in its text, or had it changed or removed later.
pub fn comes_over(state: &State, copy: &str, correction: &Correction) -> bool {
    correction.changed > last_event(state, copy, &correction.id)
}

/// Notes that a copy of the book `from` has these corrections in its text: they don't
/// come over to it with the others, here or on another device. Neither do those
/// that `from` had in its text already, from the book it was made of.
pub fn written_in(state: &mut State, from: &str, copy: &str, corrections: &[Correction]) {
    let earlier: Vec<_> = state.removed_corrections.iter().filter_map(|(k, at)| Some((key(copy, k.strip_prefix(from)?.strip_prefix('/')?), *at))).collect();
    for (key, at) in earlier {
        let known = state.removed_corrections.entry(key).or_default();
        *known = at.max(*known);
    }
    for correction in corrections {
        let seen = last_event(state, copy, &correction.id).max(correction.changed);
        take_out(state, copy, &correction.id);
        state.removed_corrections.insert(key(copy, &correction.id), time_after(seen));
    }
}

/// When a correction was last changed or removed, as this device knows; 0 for one it never had.
fn last_event(state: &State, fingerprint: &str, id: &str) -> u64 {
    let changed = state.corrections.get(fingerprint).and_then(|list| list.iter().find(|c| c.id == id)).map_or(0, |c| c.changed);
    let removed = state.removed_corrections.get(&key(fingerprint, id)).copied().unwrap_or(0);
    changed.max(removed)
}

/// Puts a correction in a book's list, in place of the one with its id or its removal.
fn keep(state: &mut State, fingerprint: &str, correction: Correction) {
    state.removed_corrections.remove(&key(fingerprint, &correction.id));
    let list = state.corrections.entry(fingerprint.into()).or_default();
    match list.iter_mut().find(|c| c.id == correction.id) {
        Some(known) => *known = correction,
        None => list.push(correction),
    }
}

/// Takes a correction out of a book's list, and the list too once it is empty.
fn take_out(state: &mut State, fingerprint: &str, id: &str) -> Option<Correction> {
    let list = state.corrections.get_mut(fingerprint)?;
    let gone = list.remove(list.iter().position(|c| c.id == id)?);
    if list.is_empty() {
        state.corrections.remove(fingerprint);
    }
    Some(gone)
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

/// Whether this version takes over all that a device's file says; else the file has more than was merged.
fn reads_whole(body: &[u8]) -> bool {
    let whole = |m: &Member| {
        let read = correction(m, "").and_then(|(book, correction)| member(&book, &correction, "").ok());
        !m.present() || read.is_some_and(|read| cloud::only_known(&m.data, &read.data))
    };
    body.len() as u64 <= MAX_RECORDS_BYTES && cloud::first_version(body) && Json.parse(body).is_ok_and(|members| members.iter().all(whole))
}

/// What merging the clouds' corrections did here.
#[derive(Default)]
struct Merged {
    /// Corrections came, changed or went.
    corrections: bool,
    /// Something is to be saved: those, or the record of a removal.
    state: bool,
}

/// Takes over what was merged from what this device `gave` and the clouds'
/// files. What changed here meanwhile stays.
fn take_merged(state: &mut State, gave: &BTreeMap<String, Member>, members: &HashMap<String, Member>, device: &str) -> CmdResult<Merged> {
    let mine = known(state, device)?;
    let mut merged = Merged::default();
    for (key, member) in members.iter().filter(|(key, member)| mine.get(*key).is_none_or(|have| member.beats(have))) {
        merged.state = true;
        if !member.present() {
            let gone = key.split_once('/').and_then(|(book, id)| take_out(state, book, id));
            merged.corrections |= gone.is_some();
            state.removed_corrections.insert(key.clone(), member.event_time());
        } else if let Some((book, correction)) = correction(member, device) {
            keep(state, &book, correction);
            merged.corrections = true;
        }
    }
    // Removals that every device can forget now.
    let before = state.removed_corrections.len();
    state.removed_corrections.retain(|key, at| members.contains_key(key) || gave.get(key).is_none_or(|had| had.removed != Some(*at)));
    merged.state |= state.removed_corrections.len() < before;
    Ok(merged)
}

/// This device's file: all it knows, then the corrections only a newer version
/// can show, unless it knows something later of them.
fn own_file(state: &State, unusable: HashMap<String, Member>, device: &str) -> CmdResult<Vec<Member>> {
    let mine = known(state, device)?;
    let kept: BTreeMap<_, _> = unusable.into_iter().filter(|(key, member)| mine.get(key).is_none_or(|have| member.beats(have))).collect();
    Ok(mine.into_values().chain(kept.into_values()).collect())
}

/// One comparison at a time, so an older list never lands over a newer one.
static COMPARING: Mutex<()> = Mutex::new(());

/// Brings this device's corrections and the clouds' into step.
pub fn sync(store: &Store) -> CmdResult<Synced> {
    let clouds: Vec<_> = cloud::stores().into_iter().filter(|cloud| store.read(|s| cloud.carries_reading(s)) && cloud.connected()).collect();
    sync_through(store, &clouds, now_ms())
}

/// Merges the corrections in these clouds into this device's, then writes them
/// to each cloud where this device's file says otherwise. A cloud that can't
/// be read is left for the next time; its failure shows in the settings.
fn sync_through(store: &Store, clouds: &[&dyn CloudStore], now: u64) -> CmdResult<Synced> {
    let _one = cloud::hold(&COMPARING);
    let layout = cloud::corrections_layout();
    let read: Vec<_> = clouds.iter().map(|cloud| ReadFiles { cloud: *cloud, files: cloud::device_files(*cloud, &layout) }).collect();
    if read.iter().all(|store| store.files.is_none()) {
        return Ok(Synced::default());
    }
    let device = device_id(store)?;
    let gave = store.read(|s| known(s, &device))?;
    let stores: Vec<&dyn synckit::Store> = read.iter().map(|store| store as &dyn synckit::Store).collect();
    let mine: Vec<Member> = gave.values().cloned().collect();
    let MergedSet { members, unusable, .. } = synckit::merge_set(&stores, &layout, &device, &Json, &mine, &|m| correction(m, &device).is_some(), now);
    let mut merged = Ok(Merged::default());
    store
        .update_if(|s| {
            merged = take_merged(s, &gave, &members, &device);
            merged.as_ref().is_ok_and(|m| m.state)
        })
        .map_err(|e| e.to_string())?;
    let records = store.read(|s| own_file(s, unusable, &device))?;
    // Compared with the files as they are now, not as `merge_set` saw them: the state may have changed since.
    let body = Json.render(&records)?;
    let own = layout.own(&device);
    let mut taken = HashMap::new();
    for ReadFiles { cloud, files } in read {
        let Some(files) = files else { continue };
        let written = files.get(&own);
        // A device that never had a correction has nothing to say. A broken file
        // of its own is started over: this device keeps its corrections itself.
        let settled = written == Some(&body) || (written.is_none() && records.is_empty());
        if settled || cloud::put_file(cloud, &own, &body).is_ok() {
            taken.insert(cloud.id(), cloud::whole_files(&files, reads_whole));
        }
    }
    Ok(Synced { changed: merged?.corrections, taken })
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
        let sync = |store: &Store| sync_through(store, &clouds, now_ms()).unwrap().changed;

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
        let sync = |store: &Store| sync_through(store, &[&cloud], now_ms()).unwrap().changed;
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
        assert!(sync_through(&phone, &[&cloud, &MemCloud::new(true)], later).unwrap().changed);
        assert_eq!((fixes(&phone).len(), removals(&phone)), (0, 1));
        for store in [&pc, &phone, &pc, &phone] {
            sync_through(store, &[&cloud], later).unwrap();
        }
        assert_eq!((removals(&pc), removals(&phone)), (0, 0));
        assert_eq!((fixes(&pc).len(), fixes(&phone).len()), (0, 0), "and it doesn't come back");
    }

    #[test]
    fn an_old_removal_stays_while_a_file_cant_be_read() {
        let dir = tempfile::tempdir().unwrap();
        let cloud = MemCloud::new(false);
        let pc = device(&dir, "pc");
        save(&pc, "a", "wrong");
        delete(&pc, "a");
        cloud.put("corrections-tab.json", b"not json").unwrap();
        let later = now_ms() + synckit::KEEP_MS + DAY;
        let removals = |store: &Store| store.read(|s| s.removed_corrections.len());
        sync_through(&pc, &[&cloud], later).unwrap();
        assert_eq!(removals(&pc), 1);
        cloud.delete("corrections-tab.json").unwrap();
        sync_through(&pc, &[&cloud], later).unwrap();
        assert_eq!(removals(&pc), 0);
    }

    #[test]
    fn an_old_removal_counts_for_a_correction_that_only_this_device_has() {
        let dir = tempfile::tempdir().unwrap();
        let cloud = MemCloud::new(false);
        let (pc, phone) = (device(&dir, "pc"), device(&dir, "phone"));
        save(&phone, "a", "wrong");
        sync_through(&phone, &[&cloud], now_ms()).unwrap();
        sync_through(&pc, &[&cloud], now_ms()).unwrap();
        delete(&pc, "a");
        sync_through(&pc, &[&cloud], now_ms()).unwrap();
        // The phone was away for long, and its file is gone meanwhile.
        cloud.delete("corrections-phone.json").unwrap();
        let later = now_ms() + synckit::KEEP_MS + DAY;
        assert!(sync_through(&phone, &[&cloud], later).unwrap().changed);
        for store in [&pc, &phone, &pc] {
            sync_through(store, &[&cloud], later).unwrap();
        }
        assert_eq!((fixes(&pc).len(), fixes(&phone).len()), (0, 0));
    }

    #[test]
    fn a_correction_this_version_cant_show_stays_in_its_file() {
        let dir = tempfile::tempdir().unwrap();
        let cloud = MemCloud::new(false);
        let pc = device(&dir, "pc");
        save(&pc, "a", "right");
        let newer = |key: &str, added: u64| Member { key: key.into(), added, removed: None, device: "tab".into(), data: serde_json::json!({ "place": "new" }) };
        let (shown_here, only_there) = (newer("book/a", now_ms() + DAY), newer("book/b", 5));
        cloud.put("corrections-tab.json", &Json.render(&[shown_here.clone(), only_there.clone()]).unwrap()).unwrap();
        assert!(!sync_through(&pc, &[&cloud], now_ms()).unwrap().changed);
        assert_eq!(fixes(&pc), [pair("a", "right")]);
        // The tablet's file goes, and the PC compares again.
        cloud.delete("corrections-tab.json").unwrap();
        sync_through(&pc, &[&cloud], now_ms()).unwrap();
        let puts = cloud.puts();
        sync_through(&pc, &[&cloud], now_ms()).unwrap();
        assert_eq!(cloud.puts(), puts, "nothing changed, nothing written");
        let written: Vec<Member> = Json.parse(&cloud.get("corrections-pc.json").unwrap().unwrap()).unwrap();
        assert_eq!(written.len(), 3);
        assert!(written.contains(&shown_here) && written.contains(&only_there));
    }

    #[test]
    fn a_broken_file_of_its_own_is_written_anew() {
        let dir = tempfile::tempdir().unwrap();
        let cloud = MemCloud::new(false);
        let pc = device(&dir, "pc");
        save(&pc, "a", "right");
        cloud.put("corrections-pc.json", b"{\"vers").unwrap();
        sync_through(&pc, &[&cloud], now_ms()).unwrap();
        assert!(reads_whole(&cloud.get("corrections-pc.json").unwrap().unwrap()));
        assert_eq!(fixes(&pc), [pair("a", "right")]);
    }

    #[test]
    fn what_changed_here_during_a_comparison_stays() {
        let mut s = State::default();
        let at = |id: &str, fix: &str, changed: u64| Correction { changed, ..slip(id, fix) };
        s.corrections.insert("book".into(), vec![at("a", "one", 5), at("b", "one", 5)]);
        s.removed_corrections.extend([("book/old".into(), 1), ("book/again".into(), 1)]);
        let gave = known(&s, "pc").unwrap();
        let theirs = Member { added: 6, ..member("book", &at("a", "theirs", 6), "tab").unwrap() };
        let members = HashMap::from([("book/a".to_string(), theirs), ("book/b".to_string(), gave["book/b"].clone())]);
        // Meanwhile the reader changed one, deleted another, and one was removed anew.
        keep(&mut s, "book", at("a", "mine", 7));
        remove(&mut s, "book", "b");
        s.removed_corrections.insert("book/again".into(), 9);
        let merged = take_merged(&mut s, &gave, &members, "pc").unwrap();
        assert!(merged.state && !merged.corrections);
        assert_eq!(s.corrections["book"].iter().map(|c| c.fix.as_str()).collect::<Vec<_>>(), ["mine"]);
        assert_eq!(s.removed_corrections.keys().collect::<Vec<_>>(), ["book/again", "book/b"], "only the old removal is forgotten");
    }

    #[test]
    fn a_file_with_more_than_this_version_takes_is_not_read_whole() {
        let file = |member: &str| format!(r#"{{"version":1,"records":[{member}]}}"#).into_bytes();
        assert!(reads_whole(&file(r#"{"key":"book/a","added":5,"removed":null,"device":"tab","data":{"cfi":"epubcfi(/6/2!/4)","text":"teh","fix":"the"}}"#)));
        assert!(reads_whole(&file(r#"{"key":"book/a","added":0,"removed":5,"device":"","data":null}"#)), "a removal");
        assert!(!reads_whole(&file(r#"{"key":"book/a","added":5,"removed":null,"device":"tab","data":{"place":"new"}}"#)));
        assert!(!reads_whole(&file(r#"{"key":"book/a","added":5,"removed":null,"device":"tab","data":{"cfi":"epubcfi(/6/2!/4)","text":"teh","colour":"red"}}"#)), "a field it doesn't know");
        assert!(!reads_whole(br#"{"version":2,"records":[]}"#));
        assert!(!reads_whole(b"not json"));
        let written = member("book", &Correction { changed: 5, ..slip("a", "wrong") }, "pc").unwrap();
        assert!(reads_whole(&Json.render(&[written]).unwrap()), "its own");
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
        assert!(sync_through(&pc, &[&cloud], now_ms()).unwrap().changed);
        assert_eq!(fixes(&pc), [pair("a", "the")]);
        assert_eq!(pc.read(|s| s.corrections["book"][0].by.clone()), "tab");
        assert!(!sync_through(&pc, &[&MemCloud::new(true)], now_ms()).unwrap().changed, "no cloud to read, nothing changes");
        assert_eq!(fixes(&pc).len(), 1);
    }

    #[test]
    fn corrections_from_the_old_copy_yield_to_what_was_done_later() {
        let mut s = State::default();
        let at = |id: &str, fix: &str, changed: u64| Correction { changed, ..slip(id, fix) };
        s.corrections.insert("book".into(), vec![at("edited", "copy", 5), at("stale", "copy", 5), at("own", "copy", 5)]);
        s.removed_corrections.extend([("book/removed".into(), 5), ("book/back".into(), 5)]);
        take_over(&mut s, "book", vec![at("edited", "old", 5), at("stale", "old", 6), at("removed", "old", 5), at("back", "old", 6), at("new", "old", 1)]);
        let fixes: Vec<_> = s.corrections["book"].iter().map(|c| (c.id.as_str(), c.fix.as_str(), c.changed)).collect();
        assert_eq!(fixes, [("edited", "copy", 5), ("stale", "old", 6), ("own", "copy", 5), ("back", "old", 6), ("new", "old", 1)]);
        assert_eq!(s.removed_corrections.keys().collect::<Vec<_>>(), ["book/removed"]);
    }

    #[test]
    fn corrections_written_into_a_copy_dont_come_over_to_it() {
        let mut s = State::default();
        let at = |id: &str, changed: u64| Correction { changed, ..slip(id, "x") };
        written_in(&mut s, "book", "copy", &[at("a", 5)]);
        take_over(&mut s, "copy", vec![at("a", 5), at("b", 5)]);
        assert_eq!(s.corrections["copy"].iter().map(|c| c.id.as_str()).collect::<Vec<_>>(), ["b"]);
        // Another device that replaces the book too hears of it.
        assert!(s.removed_corrections["copy/a"] > 5);
        // A copy of the copy has it in its text too.
        written_in(&mut s, "copy", "second", &[at("b", 5)]);
        assert!(!comes_over(&s, "second", &at("a", 5)) && !comes_over(&s, "second", &at("b", 5)));
        assert!(comes_over(&s, "second", &at("c", 5)));
    }

    #[test]
    fn a_cloud_is_in_step_only_when_it_was_read() {
        let dir = tempfile::tempdir().unwrap();
        let pc = device(&dir, "pc");
        save(&pc, "a", "right");
        assert!(sync_through(&pc, &[&MemCloud::new(true)], now_ms()).unwrap().taken.is_empty());
        let taken = sync_through(&pc, &[&MemCloud::new(true), &MemCloud::new(false)], now_ms()).unwrap().taken;
        assert_eq!(taken.keys().collect::<Vec<_>>(), [&"mem"]);
    }
}
