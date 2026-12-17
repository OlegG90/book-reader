//! Another app showing the library in a window of its own (see `src/host.ts`):
//! that window is the library window, and books open in their own windows.

use crate::data_dir;
use std::path::PathBuf;
use tauri::{AppHandle, Manager};

/// The app around the library.
pub struct Host {
    /// The label of its window that shows the library.
    pub window: &'static str,
    /// The page of a book's window: this repository's `index.html` as the app serves it.
    pub page: &'static str,
    /// The folder of Book Reader's exe. Its settings and library are used, so
    /// the app and Book Reader show the same books.
    pub reader_dir: Option<PathBuf>,
    /// Shows the library: brings the window forward, from the tray too, or
    /// opens it again.
    pub show: fn(&AppHandle),
}

/// The app around the library, if it isn't Book Reader itself.
pub(crate) fn of(app: &AppHandle) -> Option<&Host> {
    app.try_state::<Host>().map(|host| host.inner())
}

/// Whether the window is the other app's.
#[cfg(desktop)]
pub(crate) fn owns(app: &AppHandle, label: &str) -> bool {
    of(app).is_some_and(|host| host.window == label)
}

/// The folder whose Book Reader this is: its exe's.
pub(crate) fn reader_dir(app: &AppHandle) -> Option<PathBuf> {
    match of(app) {
        Some(host) => host.reader_dir.clone(),
        None => data_dir::exe_dir(),
    }
}
