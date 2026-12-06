//! One-off system commands: file types, updates, outside books, the library screen.

use crate::cli::Launch;
use crate::cloud::CloudStore;
use crate::dropbox;
use crate::onedrive;
use crate::google;
use crate::formats;
use crate::modules;
use crate::oauth::PendingLogin;
use crate::platform::{Active, Platform};
use crate::store::Store;
use crate::register;
use crate::updates;
use crate::windows::{open_or_focus, show_book, show_here, ReaderWindows};
use crate::CmdResult;
use serde::Serialize;
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Mutex;
use tauri::{AppHandle, Manager, State, Window};
use tauri_plugin_opener::OpenerExt;

/// Registers the app for its book file types (see register::register).
#[tauri::command(async)]
pub(crate) fn register_file_types(store: State<Store>) -> CmdResult<()> {
    store.read(|s| modules::require(s, modules::id::FILE_TYPES))?;
    std::env::current_exe().and_then(|exe| register::register(&exe)).map_err(|e| e.to_string())
}

/// Removes the app's file associations again.
#[tauri::command(async)]
pub(crate) fn unregister_file_types(store: State<Store>) -> CmdResult<()> {
    store.read(|s| modules::require(s, modules::id::FILE_TYPES))?;
    register::unregister().map_err(|e| e.to_string())
}

/// Whether the app is registered for its book file types.
#[tauri::command(async)]
pub(crate) fn file_types_registered() -> bool {
    register::registered()
}

/// One cloud's connection for the settings: whether a refresh token is
/// kept, and the last sync failure, if any (sync stays quiet, but the
/// settings show what went wrong).
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct CloudConnection {
    id: &'static str,
    connected: bool,
    last_error: Option<String>,
    /// Used and total space in bytes, as the sync engine last learned it.
    space: Option<(u64, u64)>,
    /// Where a store SyncKit gives is: a WebDAV address, a folder's path.
    detail: Option<String>,
}

/// Every cloud's connection, for the settings' rows; every connected cloud
/// syncs at once.
#[tauri::command(async)]
pub(crate) fn cloud_connections(store: State<Store>, engine: State<crate::sync_cmds::SyncEngine>) -> Vec<CloudConnection> {
    crate::cloud::stores()
        .iter()
        .map(|cloud| CloudConnection {
            id: cloud.id(),
            connected: cloud.connected(),
            last_error: cloud.errors().last(),
            space: engine.space(cloud.id()),
            detail: crate::kit_stores::detail(&store, cloud.id()),
        })
        .collect()
}

/// Sets up a WebDAV server to sync through (positions, books, catalogs),
/// beside the clouds. The catalogs of the devices already there come at once.
#[tauri::command(async)]
pub(crate) fn webdav_connect(
    store: State<Store>,
    engine: State<crate::sync_cmds::SyncEngine>,
    address: String,
    user: String,
    password: String,
) -> CmdResult<()> {
    store.read(|s| modules::require(s, modules::id::WEBDAV))?;
    crate::kit_stores::connect_webdav(&store, &address, &user, &password)?;
    engine.request_catalogs();
    engine.request_reconcile();
    Ok(())
}

/// Sets up a folder the reader picks to sync through, beside the clouds;
/// false when the pick was cancelled.
#[tauri::command(async)]
pub(crate) fn folder_connect(window: Window, store: State<Store>, engine: State<crate::sync_cmds::SyncEngine>) -> CmdResult<bool> {
    store.read(|s| modules::require(s, modules::id::FOLDER))?;
    let Some(path) = Active::chosen_library(&window, true)? else { return Ok(false) };
    crate::kit_stores::connect_folder(&store, &path)?;
    engine.request_catalogs();
    engine.request_reconcile();
    Ok(true)
}

/// The cloud the settings name by its id.
fn cloud_by_id(id: &str) -> CmdResult<&'static dyn CloudStore> {
    crate::cloud::stores().into_iter().find(|cloud| cloud.id() == id).ok_or_else(|| format!("Unknown cloud: {id}."))
}

/// A cloud's way to finish a login the browser came back from.
type LoginFinish = fn(PendingLogin) -> CmdResult<()>;

/// Connects a cloud on the desktop: opens its login in the browser, waits
/// for the answer and keeps the refresh token like a catalog password. (A
/// phone's Google login comes back on the app's scheme instead, see
/// `google_connect_android`.) The catalogs of the devices already there come
/// at once.
#[tauri::command(async)]
pub(crate) fn cloud_connect(app: AppHandle, store: State<Store>, engine: State<crate::sync_cmds::SyncEngine>, id: String) -> CmdResult<()> {
    let cloud = cloud_by_id(&id)?;
    store.read(|s| modules::require(s, cloud.module()))?;
    // Each cloud has its own login; a cloud without one here can't connect.
    let (begin, finish): (fn() -> CmdResult<PendingLogin>, LoginFinish) = match cloud.id() {
        id if id == dropbox::STORE.id() => (dropbox::begin, dropbox::finish),
        id if id == onedrive::STORE.id() => (onedrive::begin, onedrive::finish),
        id if id == google::STORE.id() => (google::begin, google::finish),
        id => return Err(format!("{id} has no login yet.")),
    };
    let pending = begin()?;
    app.opener().open_url(&pending.url, None::<&str>).map_err(|e| e.to_string())?;
    finish(pending)?;
    engine.request_catalogs();
    Ok(())
}

/// Forgets a cloud's login; connecting again starts over. Works with the
/// module off too, so a switched-off cloud never keeps its token.
#[tauri::command(async)]
pub(crate) fn cloud_disconnect(store: State<Store>, id: String) -> CmdResult<()> {
    let cloud = cloud_by_id(&id)?;
    if crate::kit_stores::is_kit_store(&id) {
        return crate::kit_stores::disconnect(&store, &id);
    }
    // Google also forgets a phone login still waiting for the browser.
    if cloud.id() == google::STORE.id() {
        google::disconnect();
    } else {
        crate::cloud::disconnect(cloud);
    }
    Ok(())
}

/// Starts the phone's Google login: opens its page in the browser, and the
/// answer comes back through the app's intent filter (`google_finish`).
/// The desktop waits on a loopback address instead (`cloud_connect`).
#[tauri::command(async)]
pub(crate) fn google_connect_android(app: AppHandle, store: State<Store>) -> CmdResult<String> {
    store.read(|s| modules::require(s, modules::id::GOOGLE_DRIVE))?;
    let url = google::begin_android()?;
    app.opener().open_url(&url, None::<&str>).map_err(|e| e.to_string())?;
    Ok(url)
}

/// Finishes the phone's Google login with the address the browser came back
/// to; the catalogs of the devices already there come at once.
#[tauri::command(async)]
pub(crate) fn google_finish(answer: String, store: State<Store>, engine: State<crate::sync_cmds::SyncEngine>) -> CmdResult<()> {
    store.read(|s| modules::require(s, modules::id::GOOGLE_DRIVE))?;
    google::finish_answer(&answer)?;
    engine.request_catalogs();
    Ok(())
}

/// A Google sign-in answer waiting on a phone, if one arrived. The settings drain
/// it at startup and on every oauth event, so a cold start cannot lose it.
#[tauri::command(async)]
pub(crate) fn google_take_answer() -> CmdResult<Option<String>> {
    Active::take_oauth_answer()
}

/// The app version (from Cargo.toml), shown in the About panel.
#[tauri::command]
pub(crate) fn app_version() -> String {
    env!("CARGO_PKG_VERSION").to_string()
}

/// Opens the app's repository on GitHub in the browser (Settings → About).
#[tauri::command]
pub(crate) fn open_repository(app: AppHandle) -> CmdResult<()> {
    app.opener().open_url(updates::REPOSITORY, None::<&str>).map_err(|e| e.to_string())
}

/// Opens the latest release's page, where its files are, in the browser.
#[tauri::command]
pub(crate) fn open_latest_release(app: AppHandle, store: State<Store>) -> CmdResult<()> {
    store.read(|s| modules::require(s, modules::id::UPDATE_CHECK))?;
    app.opener().open_url(format!("{}/releases/latest", updates::REPOSITORY), None::<&str>).map_err(|e| e.to_string())
}

/// Asks GitHub for the latest release and compares it with this copy.
#[tauri::command(async)]
pub(crate) fn check_for_update(store: State<Store>) -> CmdResult<updates::UpdateCheck> {
    store.read(|s| modules::require(s, modules::id::UPDATE_CHECK))?;
    updates::check()
}

/// Ctrl+O (on a phone, "Add book…"): asks for a book and opens it in this window.
#[tauri::command(async)]
pub(crate) fn pick_book(window: Window, originals: State<Originals>, store: State<Store>) -> CmdResult<()> {
    // The dialog offers only the enabled formats; a stale pick still refuses below.
    let enabled = store.read(|s| formats::enabled_extensions(&modules::disabled_ids(s)));
    if let Some(book) = Active::pick_book(&window, &enabled)? {
        if let Some(reader) = formats::of(&book.path) {
            store.read(|s| formats::check(s, reader))?;
        }
        open_outside(&window, &originals, book);
    }
    Ok(())
}

/// Opens a book handed to the app ("Open with", "Share" on a phone), if one waits.
#[tauri::command(async)]
pub(crate) fn open_incoming(window: Window, originals: State<Originals>) -> CmdResult<()> {
    if let Some(book) = Active::take_incoming()? {
        open_outside(&window, &originals, book);
    }
    Ok(())
}

/// A book from outside the library, as the platform hands it over: on the
/// desktop the file itself, on a phone a copy in the app's storage and the
/// document it came from (deleted when the reader moves the book in).
pub struct Outside {
    pub path: PathBuf,
    pub original: Option<String>,
}

/// The documents that books from outside were copied from on a phone (the
/// copy → its `content://` original), for Move.
#[derive(Default)]
pub(crate) struct Originals(pub(crate) Mutex<HashMap<PathBuf, String>>);

fn open_outside(window: &Window, originals: &Originals, book: Outside) {
    if let Some(original) = book.original {
        originals.0.lock().unwrap().insert(book.path.clone(), original);
    }
    show_book(window, book.path, false);
}

/// A book is open (or not): on a phone the screen stays on, the system bars
/// hide, and the volume keys turn pages and a finger on the left side sets the
/// brightness if those settings are on.
#[tauri::command(async)]
pub(crate) fn set_reading(on: bool, volume_keys: bool, brightness_swipe: bool) -> CmdResult<()> {
    Active::set_reading(on, volume_keys, brightness_swipe)
}

/// While reading on a phone: the navigation bar shows with the reading menu, and hides with it.
#[tauri::command(async)]
pub(crate) fn set_navigation_bar(shown: bool) -> CmdResult<()> {
    Active::set_navigation_bar(shown)
}

/// Brings the library window forward, opening it if needed; on a phone,
/// shows the library in its one window.
/// Async: on Windows, building a window in a sync command (which runs on the
/// main thread) deadlocks.
#[tauri::command(async)]
pub(crate) fn show_library(window: Window) -> CmdResult<()> {
    if cfg!(mobile) {
        show_here(&window, None, false);
        return Ok(());
    }
    open_or_focus(window.app_handle(), Launch::default()).map_err(|e| e.to_string())
}

/// Asked by a window being closed: true when the library went to the tray
/// instead, so its page stays.
#[tauri::command]
pub(crate) fn window_stays(window: Window, windows: State<ReaderWindows>) -> bool {
    windows.is_open(window.label())
}

/// Back on the library screen of a phone: the app goes to the background,
/// as Android apps do. Nothing happens on the desktop.
#[tauri::command(async)]
pub(crate) fn leave_app(app: AppHandle) -> CmdResult<()> {
    Active::leave(&app)
}

#[cfg(test)]
mod tests {
    use super::cloud_by_id;

    #[test]
    fn clouds_are_found_by_id_and_others_refused() {
        assert_eq!(cloud_by_id("dropbox").unwrap().label(), "Dropbox");
        assert_eq!(cloud_by_id("google").unwrap().label(), "Google Drive");
        assert_eq!(cloud_by_id("onedrive").unwrap().label(), "OneDrive");
        assert!(cloud_by_id("../etc").is_err());
    }
}
