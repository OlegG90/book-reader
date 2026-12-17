//! Book Reader without its shell: the library, the windows with their books,
//! catalogs and sync, as a Tauri plugin. The app (`src-tauri`) runs it, and so
//! can another one.

mod books;
// Android uses only `Launch`: it has no command line.
mod catalog;
mod catalog_sync;
mod clock;
mod cloud;
// Android keeps its data in the app's storage: only `resolve_state_file` is shared.
#[cfg_attr(mobile, allow(dead_code))]
mod data_dir;
mod discover;
mod fingerprint;
mod formats;
mod host;
#[cfg_attr(not(feature = "sync"), path = "kit_stores_off.rs")]
mod kit_stores;
mod kosync;
mod library;
mod listing;
mod lock;
mod metadata;
mod modules;
mod naming;
mod net;
mod opds;
mod opds2;
mod paths;
#[cfg_attr(not(windows), path = "register_unsupported.rs")]
pub mod register;
// Where the library lives: a folder of the reader's choice, or Documents/Books on Android.
// The trait both platforms implement; `Active` is the one running now.
mod platform;
mod store;
mod updates;
#[cfg(windows)]
mod watch;
mod xml;
// Command handlers, by domain: windows, books, the library, catalogs, sync, system.
mod catalog_cmds;
mod library_cmds;
mod sync_cmds;
mod sync_error;
mod system_cmds;
#[cfg(desktop)]
mod tray;
mod windows;

pub use host::Host;
pub use listing::Listing;
pub use lock::{Holder, Taken};
#[cfg(desktop)]
pub use tray::quit;
pub use windows::{on_window_event, open_or_focus, Launch};

use lock::Lock;
use platform::Platform;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use store::Store;
use tauri::plugin::TauriPlugin;
use tauri::{AppHandle, Builder, Emitter, Manager, Wry};

/// The error every command reports: a sentence for the reader.
pub(crate) type CmdResult<T> = Result<T, String>;

/// The plugin's name: the page calls its commands as `plugin:books|…`
/// (`src/backend.ts`), and capabilities allow them with `books:default`.
const NAME: &str = "books";

/// The commands of the reader's page. They work once `start` has run.
pub fn init() -> TauriPlugin<Wry> {
    tauri::plugin::Builder::new(NAME)
        .invoke_handler(tauri::generate_handler![
            books::current_book,
            books::read_book,
            books::save_position,
            books::get_settings,
            books::update_settings,
            modules::list_modules,
            books::remember_book,
            books::recent_books,
            books::open_recent,
            books::forget_recent,
            books::clear_recent,
            system_cmds::register_file_types,
            system_cmds::unregister_file_types,
            system_cmds::file_types_registered,
            system_cmds::cloud_connections,
            system_cmds::cloud_connect,
            system_cmds::cloud_disconnect,
            system_cmds::webdav_connect,
            system_cmds::folder_connect,
            system_cmds::google_connect_android,
            system_cmds::google_finish,
            system_cmds::google_take_answer,
            system_cmds::app_version,
            system_cmds::open_repository,
            system_cmds::check_for_update,
            system_cmds::open_latest_release,
            system_cmds::open_incoming,
            library_cmds::delete_library_books,
            system_cmds::set_reading,
            system_cmds::set_navigation_bar,
            system_cmds::pick_book,
            library_cmds::library_info,
            library_cmds::set_library,
            library_cmds::scan_library,
            library_cmds::library_cover,
            library_cmds::book_details,
            library_cmds::book_cloud,
            library_cmds::open_library_book,
            system_cmds::show_library,
            system_cmds::window_stays,
            system_cmds::leave_app,
            catalog_cmds::catalog_sources,
            catalog_cmds::save_catalog_source,
            catalog_cmds::delete_catalog_source,
            catalog_cmds::catalog_feed,
            catalog_cmds::catalog_search,
            catalog_cmds::catalog_image,
            catalog_cmds::catalog_download,
            sync_cmds::sync_document,
            sync_cmds::sync_pull,
            sync_cmds::sync_missing_books,
            sync_cmds::sync_queue_position,
            sync_cmds::mark_finished,
            sync_cmds::sync_remove_from_clouds,
            sync_cmds::sync_removed_books,
            sync_cmds::sync_restore_books,
            sync_cmds::sync_book_states,
            sync_cmds::sync_queue_downloads,
            sync_cmds::sync_wake,
            sync_cmds::sync_flush,
            sync_cmds::sync_pulled,
            sync_cmds::state_write_failure,
            sync_cmds::devices::sync_quiet_devices,
            sync_cmds::devices::sync_forget_devices,
            library_cmds::add_to_library,
            books::decline_library,
            books::get_bookmarks,
            books::set_bookmarks,
            library_cmds::organize_preview,
            library_cmds::organize_apply,
        ])
        .setup(|app, _| {
            app.manage(windows::ReaderWindows::default());
            app.manage(library_cmds::LibraryBooks::default());
            app.manage(catalog_cmds::SearchTemplates::default());
            app.manage(system_cmds::Originals::default());
            Ok(())
        })
        .build()
}

/// Adds the platform's own plugins: file dialogs on the desktop, `SystemPlugin.kt` on a phone.
pub fn platform_plugins(builder: Builder<Wry>) -> Builder<Wry> {
    platform::Active::plugins(builder)
}

/// The settings and positions file: in `data_dir` when one is given, else
/// this exe's.
pub fn state_file(data_dir: Option<&Path>) -> PathBuf {
    data_dir::resolve_state_file(data_dir, data_dir::exe_dir().as_deref())
}

/// Loads the settings and positions, from `data_dir` when one is given, and
/// starts syncing. The first window may open after that. Fails while another
/// app has the library.
pub fn start(app: &AppHandle, data_dir: Option<&Path>) -> Result<(), Taken> {
    let path = state_file(data_dir);
    start_with(app, path)
}

fn start_with(app: &AppHandle, path: PathBuf) -> Result<(), Taken> {
    let me = Holder { app: app.package_info().name.clone(), exe: std::env::current_exe().unwrap_or_default() };
    // Held until the process ends. The state is read only now: the app that
    // had it may have changed it until it closed.
    app.manage(Lock::take(&path.with_extension("lock"), &me)?);
    let store = Store::load(path);
    let app_handle = app.clone();
    store.on_write_change(move |reason| {
        let _ = app_handle.emit("state-write-changed", reason);
    });
    app.manage(store);
    kit_stores::restore(app);
    sync_cmds::start_engine(app);
    #[cfg(windows)]
    watch::start(app);
    app.manage(Started);
    Ok(())
}

/// In place once the library is open, with all it needs.
struct Started;

/// Whether the library is open in this app.
pub fn is_started(app: &AppHandle) -> bool {
    app.try_state::<Started>().is_some()
}

/// Starts Book Reader inside another app, whose window `host` names; its page
/// may load the library after that. Fails while another app has the library;
/// it may be tried again then. Once started, this only tells that the window
/// is there (again).
pub fn start_in(app: &AppHandle, host: Host) -> Result<(), Taken> {
    static ONE: Mutex<()> = Mutex::new(());
    let _one = ONE.lock().unwrap();
    let window = host.window;
    if !is_started(app) {
        start_with(app, data_dir::resolve_state_file(None, host.reader_dir.as_deref()))?;
        app.manage(host);
    }
    app.state::<windows::ReaderWindows>().insert(window, Launch::default());
    Ok(())
}
