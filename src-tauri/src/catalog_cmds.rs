//! OPDS catalogs: sources, feeds, search, covers, downloads.

use crate::catalog;
use crate::catalog_sync;
use crate::clock;
use crate::cloud;
use crate::discover::{self, Found};
use crate::fingerprint;
use crate::formats;
use crate::library_cmds::{library_root, put_in_library, record_book_source, AddMode, Added, LibraryBooks, CACHE_DIR};
use crate::modules;
use crate::opds;
use crate::platform::{Active, Platform};
use crate::store::Store;
use crate::sync_cmds::SyncEngine;
use crate::CmdResult;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::sync::Mutex;
use tauri::{AppHandle, Emitter, State, ipc::Response};
use url::Url;

/// Search URL templates by source id, read once from each catalog.
#[derive(Default)]
pub(crate) struct SearchTemplates(Mutex<HashMap<String, String>>);

impl SearchTemplates {
    /// Forgets them all: the catalogs may have other addresses now.
    pub(crate) fn clear(&self) {
        self.0.lock().unwrap().clear();
    }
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
    let ids: Vec<_> = sources.iter().map(|s| s.id.clone()).collect();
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
}

/// The id a saved source keeps: an edit names an existing source, a new one
/// gets a fresh id. Ids are never taken from the page for a new source, as
/// the credential store keyed by them also keeps the clouds' tokens.
fn source_id(store: &Store, requested: Option<String>) -> CmdResult<String> {
    match requested.filter(|id| !id.is_empty()) {
        None => Ok(format!("{:x}", clock::now_nanos())),
        Some(id) if !cloud::is_token_id(&id) && store.read(|s| s.sources.iter().any(|source| source.id == id)) => Ok(id),
        Some(_) => Err("This catalog source no longer exists.".into()),
    }
}

/// Adds or changes a catalog source, after finding its OPDS catalog (which
/// also checks the login). A server with both versions of OPDS is asked about
/// first; choosing both adds two sources. One source at most syncs progress.
/// The other devices learn of it through the clouds.
#[tauri::command(async)]
pub(crate) fn save_catalog_source(
    app: AppHandle,
    store: State<Store>,
    templates: State<SearchTemplates>,
    engine: State<SyncEngine>,
    input: SourceInput,
) -> CmdResult<SaveOutcome> {
    store.read(|s| modules::require(s, modules::id::CATALOGS))?;
    let url = catalog::check_url(&input.url)?;
    let editing = input.id.as_deref().is_some_and(|id| !id.is_empty());
    let id = source_id(&store, input.id)?;
    let chosen = input.versions.filter(|v| !v.is_empty());
    if editing && chosen.as_ref().is_some_and(|v| v.len() > 1) {
        return Err("A catalog has one version: add the other as a new catalog.".into());
    }
    let name = match input.name.trim() {
        "" => url.host_str().unwrap_or("Catalog").to_string(),
        name => name.to_string(),
    };
    let wanted = catalog::Source { id, name, url: url.to_string(), user: input.user.trim().to_string(), sync: input.sync, ..Default::default() };
    // The reader types the server's address; the catalog may be under /opds.
    // The new password is tried first and kept only if the server takes it.
    let password = input.password.filter(|p| !p.is_empty());
    let found = discover::find(&url, chosen.as_deref(), catalog::login_with(&wanted, password.as_deref()).as_ref())?;
    if chosen.is_none() && found.len() > 1 {
        return Ok(SaveOutcome::Choose { options: found });
    }
    let warning = found.iter().find_map(|f| catalog::insecure_warning(&Url::parse(&f.url).ok()?));
    let sources = sources_for(&wanted, found);
    let _changing = catalog_sync::changing();
    // Another device may have removed it while the server was asked.
    if editing {
        source_id(&store, Some(wanted.id))?;
    }
    if let Some(password) = password {
        for source in &sources {
            Active::save_password(&source.id, &password)?;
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
    templates.clear();
    engine.request_catalogs();
    let _ = app.emit("catalogs-changed", ());
    Ok(SaveOutcome::Saved { warning })
}

/// The sources to keep for the catalogs found: `wanted` at each one's address
/// and version. The first keeps its id and is the one to sync progress.
fn sources_for(wanted: &catalog::Source, found: Vec<Found>) -> Vec<catalog::Source> {
    let source = |(i, found): (usize, Found)| catalog::Source {
        id: if i == 0 { wanted.id.clone() } else { format!("{}-{}", wanted.id, i + 1) },
        url: found.url,
        version: found.version,
        sync: wanted.sync && i == 0,
        ..wanted.clone()
    };
    found.into_iter().enumerate().map(source).collect()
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
    let _changing = catalog_sync::changing();
    let mut removed = false;
    store.update(|s| removed = catalog_sync::remove(s, &id)).map_err(|e| e.to_string())?;
    // Only a real source's password: the credential store also keeps the
    // clouds' tokens, which no catalog id may reach.
    if removed && !cloud::is_token_id(&id) {
        Active::forget_password(&id);
    }
    engine.request_catalogs();
    let _ = app.emit("catalogs-changed", ());
    Ok(())
}

fn source_by_id(store: &Store, id: &str) -> CmdResult<catalog::Source> {
    store.read(|s| s.sources.iter().find(|source| source.id == id).cloned()).ok_or_else(|| "That catalog was removed".into())
}

/// A page of a catalog: its root, or `url` on its server.
#[tauri::command(async)]
pub(crate) fn catalog_feed(store: State<Store>, id: String, url: Option<String>) -> CmdResult<opds::Feed> {
    store.read(|s| modules::require(s, modules::id::CATALOGS))?;
    catalog::feed(&source_by_id(&store, &id)?, url.as_deref())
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
    blurb: Option<String>,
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
    // Remember where the book came from, for its details. Best-effort:
    // a good download must not fail over bookkeeping.
    if let Ok(path) = library_root(&store).map(|root| root.join(&added.path)) {
        if let Ok(fp) = fingerprint::fingerprint(&path) {
            let _ = record_book_source(&store, &fp, &source.name, blurb.as_deref());
        }
    }
    let _ = app.emit("library-updated", ());
    Ok(added)
}

#[cfg(test)]
mod tests {
    use super::{put_source, source_id, sources_for};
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
        assert_eq!(source_id(&store, Some("1a".into())).unwrap(), "1a", "an edit keeps its id");
        assert!(source_id(&store, Some("dropbox".into())).is_err(), "a cloud token's id is refused");
        assert!(source_id(&store, Some("google".into())).is_err(), "even when a source already has it");
        let fresh = source_id(&store, None).unwrap();
        assert!(fresh.chars().all(|c| c.is_ascii_hexdigit()));
        assert_eq!(source_id(&store, Some(String::new())).unwrap().len(), fresh.len());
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
