//! The library in the notification area: with the setting on, closing the
//! library window hides it behind a tray icon instead, and the app keeps
//! running (and syncing) until Quit.

use crate::host;
use crate::store::Store;
use crate::windows::{focus_window, ReaderWindows};
use std::sync::atomic::{AtomicBool, Ordering};
use tauri::menu::{Menu, MenuItem};
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use tauri::{AppHandle, Manager, Window};

/// The settings key, owned by the frontend (`settings.ts`).
const TO_TRAY_SETTING: &str = "libraryToTray";
const TRAY_ID: &str = "library";

/// Set by Quit, the tray's or `--quit`: from then on the library window closes like any other.
static QUITTING: AtomicBool = AtomicBool::new(false);

/// Hides the library window in the tray when it is asked to close and the
/// setting is on; false when the window should close as usual.
pub(crate) fn keep_library(window: &Window) -> bool {
    if QUITTING.load(Ordering::Relaxed) {
        return false;
    }
    let app = window.app_handle();
    // Another app's window has that app's tray.
    if host::of(app).is_some() {
        return false;
    }
    let on = app.state::<Store>().read(|s| s.settings.get(TO_TRAY_SETTING).and_then(|v| v.as_bool())).unwrap_or(false);
    if !on || !app.state::<ReaderWindows>().is_library(window.label()) {
        return false;
    }
    if window.hide().is_err() {
        return false;
    }
    // Without an icon the window could never come back: then it closes after all.
    show_icon(app).is_ok()
}

/// Takes the tray icon away: the library is on screen again.
pub(crate) fn hide_icon(app: &AppHandle) {
    let _ = app.remove_tray_by_id(TRAY_ID);
}

/// Puts the icon in the tray: a click brings the library back, its menu also quits.
fn show_icon(app: &AppHandle) -> tauri::Result<()> {
    if app.tray_by_id(TRAY_ID).is_some() {
        return Ok(());
    }
    let menu = Menu::with_items(
        app,
        &[&MenuItem::with_id(app, "show", "Show library", true, None::<&str>)?, &MenuItem::with_id(app, "quit", "Quit", true, None::<&str>)?],
    )?;
    let mut builder = TrayIconBuilder::with_id(TRAY_ID)
        .tooltip("Book Reader")
        .menu(&menu)
        .show_menu_on_left_click(false)
        .on_menu_event(|app, event| match event.id().as_ref() {
            "show" => show_library(app),
            "quit" => quit(app),
            _ => {}
        })
        .on_tray_icon_event(|tray, event| {
            if let TrayIconEvent::Click { button: MouseButton::Left, button_state: MouseButtonState::Up, .. } = event {
                show_library(tray.app_handle());
            }
        });
    if let Some(icon) = app.default_window_icon() {
        builder = builder.icon(icon.clone());
    }
    builder.build(app).map(|_| ())
}

/// Brings the hidden library window back.
fn show_library(app: &AppHandle) {
    focus_window(app, app.state::<ReaderWindows>().library_window());
}

/// Closes every window still open, the hidden library too; each saves on its
/// way out, and the app ends with the last one.
pub fn quit(app: &AppHandle) {
    QUITTING.store(true, Ordering::Relaxed);
    let windows = app.state::<ReaderWindows>();
    // Not a window yet: still asking about the library another app has.
    if app.webview_windows().is_empty() {
        return app.exit(0);
    }
    for (label, window) in app.webview_windows() {
        if windows.is_open(&label) {
            let _ = window.close();
        }
    }
}
