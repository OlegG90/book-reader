//! OPDS catalogs: sources, feeds, search, covers, downloads.

use crate::catalog;
use crate::catalog_sync;
use crate::clock;
use crate::cloud;
use crate::discover::{self, Found};
use crate::fingerprint;
use crate::formats;
use crate::library_cmds::{library_root, put_in_library, record_book_source, AddMode, Added, CatalogBook, LibraryBooks, CACHE_DIR};
use crate::modules;
use crate::opds;
use crate::platform::{Active, Platform};
use crate::store::Store;
use crate::sync_cmds::SyncEngine;
use crate::CmdResult;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::sync::Mutex;
use tauri::{AppHandle, Emitter, Manager, State, ipc::Response};
use url::Url;

/// Search URL templates by source id, read once from each catalog.
#[derive(Default)]
pub(crate) struct SearchTemplates(Mutex<HashMap<String, String>>);

/// Says in every window that the catalogs changed; their search templates are
/// read anew, as they may have other addresses now.
pub(crate) fn catalogs_changed(app: &AppHandle) {
    app.state::<SearchTemplates>().0.lock().unwrap().clear();
    let _ = app.emit("catalogs-changed", ());
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct SourceView {
    #[serde(flatten)]
    source: catalog::Source,
    has_password: bool,
}

#[tauri::command(async)]
pub(crate) fn catalog_sources(store: State<Store>) -> CmdResult<Vec<SourceView>> {
    store.read(|s| modules::require(s, modules::id::CATALOGS))?;
    let sources = store.read(|s| s.sources.clone());
    // One bridge round-trip for all sources, not one per source.
    let ids: Vec<_> = sources.iter().map(|s| s.password_id().to_string()).collect();
    let kept = Active::has_passwords(&ids);
    Ok(sources.into_iter().zip(kept).map(|(source, has_password)| SourceView { has_password, source }).collect())
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct SourceInput {
    /// Missing for a new source.
    id: Option<String>,
    name: String,
    url: String,
    user: String,
    /// A new password; missing or empty keeps the one kept already.
    password: Option<String>,
    sync: bool,
    /// The versions of OPDS to keep, once the reader chose: a catalog for
    /// each. Missing to see what the server has.
    versions: Option<Vec<opds::Version>>,
    /// Keep it without looking for the catalog: its server is out of reach,
    /// and the reader saves it anyway.
    #[serde(default)]
    unchecked: bool,
}

/// What saving a catalog source came to.
#[derive(Serialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub(crate) enum SaveOutcome {
    /// Kept; `warning` is said when the address is plain HTTP across the internet.
    Saved { warning: Option<String> },
    /// Nothing is kept yet: the server has the catalog in several versions,
    /// and the reader chooses.
    Choose { options: Vec<Found> },
    /// Nothing is kept yet: the server is out of reach (`message` says how),
    /// and the reader may save the catalog anyway.
    Offline { message: String },
}

/// What a saved source starts from: an edit names an existing source (perhaps
/// by the id it had before it was joined with another device's), a new one
/// gets a fresh id. Ids are never taken from the page for a new source, as
/// the credential store keyed by them also keeps the clouds' tokens.
fn source_to_save(store: &Store, requested: Option<&str>) -> CmdResult<catalog::Source> {
    let Some(id) = requested.filter(|id| !id.is_empty()) else {
        return Ok(catalog::Source { id: format!("{:x}", clock::now_nanos()), ..Default::default() });
    };
    let known = store.read(|s| catalog_sync::source_now(s, id).cloned());
    known.filter(|source| !cloud::is_token_id(source.password_id())).ok_or_else(|| "This catalog source no longer exists.".into())
}

/// Adds or changes a catalog source, after finding its OPDS catalog (which
/// also checks the login). A server with both versions of OPDS is asked about
/// first; choosing both adds two sources. One source at most syncs progress.
/// With the server out of reach the reader may keep the source unchecked;
/// saving it again, from the page that opens it, looks for the catalog then.
/// The other devices learn of it through the clouds.
#[tauri::command(async)]
pub(crate) fn save_catalog_source(
    app: AppHandle,
    store: State<Store>,
    engine: State<SyncEngine>,
    input: SourceInput,
) -> CmdResult<SaveOutcome> {
    store.read(|s| modules::require(s, modules::id::CATALOGS))?;
    let url = catalog::check_url(&input.url)?;
    let editing = input.id.as_deref().is_some_and(|id| !id.is_empty());
    let before = source_to_save(&store, input.id.as_deref())?;
    let chosen = input.versions.filter(|v| !v.is_empty());
    if editing && chosen.as_ref().is_some_and(|v| v.len() > 1) {
        return Err("A catalog has one version: add the other as a new catalog.".into());
    }
    let name = match input.name.trim() {
        "" => url.host_str().unwrap_or("Catalog").to_string(),
        name => name.to_string(),
    };
    let wanted = catalog::Source { name, url: url.to_string(), user: input.user.trim().to_string(), sync: input.sync, ..before.clone() };
    // The reader types the server's address; the catalog may be under /opds.
    // The new password is tried first and kept only if the server takes it.
    let password = input.password.filter(|p| !p.is_empty());
    let found = if input.unchecked {
        None
    } else {
        crate::platform::may_reach(url.as_str())?;
        match discover::find(&url, chosen.as_deref(), catalog::login_with(&wanted, password.as_deref()).as_ref()) {
            Ok(found) if chosen.is_none() && found.len() > 1 => return Ok(SaveOutcome::Choose { options: found }),
            Ok(found) => Some(found),
            Err(failure) if failure.offline => return Ok(SaveOutcome::Offline { message: failure.message }),
            Err(failure) => return Err(failure.message),
        }
    };
    let _lock = catalog_sync::lock_sources();
    // Another device may have removed it, or joined it with its own, while the server was asked.
    let wanted = if editing {
        let catalog::Source { id, password_id, .. } = source_to_save(&store, Some(&wanted.id))?;
        catalog::Source { id, password_id, ..wanted }
    } else {
        wanted
    };
    let sources = match found {
        Some(found) => sources_for(&wanted, found),
        None => vec![as_typed(&before, wanted, chosen.as_deref())],
    };
    let warning = sources.iter().find_map(|s| catalog::insecure_warning(&Url::parse(&s.url).ok()?));
    if let Some(password) = password {
        for source in &sources {
            Active::save_password(source.password_id(), &password)?;
        }
    }
    store
        .update(|s| {
            for mut source in sources {
                catalog_sync::stamp(s, &mut source);
                put_source(&mut s.sources, source);
            }
        })
        .map_err(|e| e.to_string())?;
    // A saved catalog may carry the KOSync login that was turned down.
    engine.unblock("kosync");
    engine.request_catalogs();
    catalogs_changed(&app);
    Ok(SaveOutcome::Saved { warning })
}

/// The sources to keep for the catalogs found: `wanted` at each one's address
/// and version. The first keeps its id and is the one to sync progress.
fn sources_for(wanted: &catalog::Source, found: Vec<Found>) -> Vec<catalog::Source> {
    let source = |(i, found): (usize, Found)| catalog::Source {
        id: if i == 0 { wanted.id.clone() } else { format!("{}-{}", wanted.id, i + 1) },
        url: found.url,
        version: found.version,
        unchecked: false,
        sync: wanted.sync && i == 0,
        ..wanted.clone()
    };
    found.into_iter().enumerate().map(source).collect()
}

/// The source to keep when its server can't be asked: the catalog is still to
/// be found, unless the address and version are the ones found `before`.
fn as_typed(before: &catalog::Source, wanted: catalog::Source, chosen: Option<&[opds::Version]>) -> catalog::Source {
    let known = before.url == wanted.url && chosen.is_none_or(|versions| versions == [before.version]);
    catalog::Source { unchecked: before.unchecked || !known, ..wanted }
}

/// Puts a source in the list, in place of the one with its id. One that syncs
/// progress takes that from the others.
fn put_source(sources: &mut Vec<catalog::Source>, source: catalog::Source) {
    if source.sync {
        sources.iter_mut().for_each(|other| other.sync = false);
    }
    match sources.iter_mut().find(|other| other.id == source.id) {
        Some(existing) => *existing = source,
        None => sources.push(source),
    }
}

/// Removes a catalog source with its password, here and, through the clouds,
/// on the other devices.
#[tauri::command(async)]
pub(crate) fn delete_catalog_source(app: AppHandle, store: State<Store>, engine: State<SyncEngine>, id: String) -> CmdResult<()> {
    store.read(|s| modules::require(s, modules::id::CATALOGS))?;
    let _lock = catalog_sync::lock_sources();
    let mut removed = None;
    store.update(|s| removed = catalog_sync::remove(s, &id)).map_err(|e| e.to_string())?;
    if let Some(source) = removed {
        catalog::forget_password(&source);
    }
    engine.request_catalogs();
    catalogs_changed(&app);
    Ok(())
}

/// A catalog to reach: the app may reach its server (asked on the phone, see
/// `platform::may_reach`), and every request to it stays on that server.
fn source_by_id(store: &Store, id: &str) -> CmdResult<catalog::Source> {
    let source = store.read(|s| s.sources.iter().find(|source| source.id == id).cloned()).ok_or("That catalog was removed")?;
    crate::platform::may_reach(&source.url)?;
    Ok(source)
}

/// A page of a catalog: its root, or `url` on its server.
#[tauri::command(async)]
pub(crate) fn catalog_feed(store: State<Store>, id: String, url: Option<String>) -> CmdResult<opds::Feed> {
    store.read(|s| modules::require(s, modules::id::CATALOGS))?;
    let source = source_by_id(&store, &id)?;
    catalog::feed(&source, url.as_deref())
}

#[tauri::command(async)]
pub(crate) fn catalog_search(store: State<Store>, templates: State<SearchTemplates>, id: String, query: String) -> CmdResult<opds::Feed> {
    store.read(|s| modules::require(s, modules::id::CATALOGS))?;
    let source = source_by_id(&store, &id)?;
    let known = templates.0.lock().unwrap().get(&id).cloned();
    let template = match known {
        Some(template) => template,
        None => {
            let template = catalog::search_template(&source)?;
            templates.0.lock().unwrap().insert(id, template.clone());
            template
        }
    };
    catalog::search(&source, &template, &query)
}

#[tauri::command(async)]
pub(crate) fn catalog_image(store: State<Store>, id: String, url: String) -> CmdResult<Response> {
    store.read(|s| modules::require(s, modules::id::CATALOGS))?;
    catalog::image(&source_by_id(&store, &id)?, &url).map(Response::new)
}

/// Downloads a book from a catalog into the library, under the naming
/// template; a book the library already holds isn't added twice.
#[tauri::command(async)]
pub(crate) fn catalog_download(
    app: AppHandle,
    store: State<Store>,
    books: State<LibraryBooks>,
    id: String,
    url: String,
    format: opds::FileFormat,
    book: CatalogBook,
) -> CmdResult<Added> {
    store.read(|s| modules::require(s, modules::id::CATALOGS))?;
    let source = source_by_id(&store, &id)?;
    let reader = formats::by_module(format.module()).ok_or("Not a book file")?;
    store.read(|s| formats::check(s, reader))?;
    let downloads = store.dir().join(CACHE_DIR).join("downloads");
    let file = catalog::download(&source, &url, format, &downloads)?;
    let result = put_in_library(&store, &books, &file, AddMode::Move);
    // Left behind when the library already had the book, or on a failure.
    let _ = std::fs::remove_file(&file);
    let added = result?.added;
    // Remember where the book came from, for its details and for KOSync.
    // Best-effort: a good download must not fail over bookkeeping.
    if let Ok(path) = library_root(&store).map(|root| root.join(&added.path)) {
        if let Ok(fp) = fingerprint::fingerprint(&path) {
            let _ = record_book_source(&store, &fp, &source.name, book);
        }
    }
    let _ = app.emit("library-updated", ());
    Ok(added)
}

#[cfg(test)]
mod tests {
    use super::{as_typed, put_source, source_to_save, sources_for};
    use crate::catalog::Source;
    use crate::discover::Found;
    use crate::opds::Version;
    use crate::store::Store;

    #[test]
    fn source_ids_never_come_from_the_page_for_new_sources() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::load(dir.path().join("breader.json"));
        let source = |id: &str| crate::catalog::Source {
            id: id.into(),
            name: "CWA".into(),
            url: "https://books.example/opds".into(),
            user: String::new(),
            ..Default::default()
        };
        // "google" as if hand-written into the config.
        store.update(|s| s.sources.extend([source("1a"), source("google")])).unwrap();
        let source_id = |requested| source_to_save(&store, requested).map(|source| source.id);
        assert_eq!(source_id(Some("1a")).unwrap(), "1a", "an edit keeps its id");
        assert!(source_id(Some("dropbox")).is_err(), "a cloud token's id is refused");
        assert!(source_id(Some("google")).is_err(), "even when a source already has it");
        let fresh = source_id(None).unwrap();
        assert!(fresh.chars().all(|c| c.is_ascii_hexdigit()));
        assert_eq!(source_id(Some("")).unwrap().len(), fresh.len());
        store.update(|s| s.joined_sources.extend([("2b".into(), "1a".into())])).unwrap();
        assert_eq!(source_id(Some("2b")).unwrap(), "1a", "joined with another while its form was open");
    }

    #[test]
    fn a_source_saved_offline_is_looked_for_later_unless_it_was_found() {
        let found = Source { url: "https://h/opds".into(), version: Version::V2, ..Default::default() };
        let renamed = Source { name: "Renamed".into(), ..found.clone() };
        assert!(!as_typed(&found, renamed.clone(), Some(&[Version::V2])).unchecked, "only the name changed");
        assert!(as_typed(&found, renamed.clone(), Some(&[Version::V1])).unchecked, "another version");
        assert!(as_typed(&found, Source { url: "https://other/".into(), ..found.clone() }, None).unchecked, "another address");
        assert!(as_typed(&Source::default(), found.clone(), None).unchecked, "a new one");
        let waiting = Source { unchecked: true, ..found };
        assert!(as_typed(&waiting, waiting.clone(), None).unchecked, "still not found");
        assert!(!sources_for(&waiting, vec![Found { version: Version::V1, url: "https://h/opds".into(), title: String::new() }])[0].unchecked);
    }

    #[test]
    fn both_versions_make_two_sources() {
        let found = |version, url: &str| Found { version, url: url.into(), title: String::new() };
        let wanted = Source { id: "a".into(), name: "Books".into(), user: "u".into(), sync: true, ..Default::default() };
        let mut sources = vec![Source { id: "old".into(), sync: true, ..Default::default() }];
        for source in sources_for(&wanted, vec![found(Version::V2, "https://h/opds/v2"), found(Version::V1, "https://h/opds")]) {
            put_source(&mut sources, source);
        }
        let kept: Vec<_> = sources.iter().map(|s| (s.id.as_str(), s.version, s.sync)).collect();
        assert_eq!(kept, [("old", Version::V1, false), ("a", Version::V2, true), ("a-2", Version::V1, false)], "one syncs progress");
        assert_eq!((sources[2].name.as_str(), sources[2].user.as_str(), sources[2].url.as_str()), ("Books", "u", "https://h/opds"));

        put_source(&mut sources, Source { id: "a-2".into(), name: "Renamed".into(), ..Default::default() });
        assert_eq!((sources.len(), sources[1].name.as_str(), sources[2].name.as_str()), (3, "Books", "Renamed"));
    }
}
