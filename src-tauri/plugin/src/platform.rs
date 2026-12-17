//! What the app needs from the OS: the contract both platforms implement.
//! `Active` is the one running now (`Desktop` on Windows, `Android` on a phone),
//! so adding a method here fails to compile until both sides implement it.

use crate::store::Store;
use crate::system_cmds::Outside;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;
use tauri::{AppHandle, Builder, Window, Wry};

pub(crate) trait Platform {
    /// The platform's Tauri plugins: file dialogs on the desktop, `SystemPlugin.kt` on a phone.
    fn plugins(builder: Builder<Wry>) -> Builder<Wry>;

    /// The library folder offered on first run.
    fn suggested_library(app: &AppHandle) -> Result<PathBuf, String>;

    /// The suggested folder, or one the reader picks (`None` when cancelled).
    /// On a phone this needs All files access, and may open Android's setting instead.
    fn chosen_library(window: &Window, pick: bool) -> Result<Option<PathBuf>, String>;

    /// Fails when the app cannot read its library folder (a phone with All
    /// files access off); nothing to check on the desktop.
    fn check_library_access(app: &AppHandle) -> Result<(), String>;

    /// A book file the reader picks (`None` when cancelled); the dialog
    /// offers only `extensions` (without dots), so disabled formats stay out.
    fn pick_book(window: &Window, extensions: &[&str]) -> Result<Option<Outside>, String>;

    /// A book handed to the app from outside ("Open with", "Share" on a
    /// phone); nothing waits on the desktop.
    fn take_incoming() -> Result<Option<Outside>, String>;

    /// A Google sign-in answer waiting on a phone (the browser back on the
    /// app's scheme); nothing waits on the desktop, whose login listens on
    /// a loopback address instead.
    fn take_oauth_answer() -> Result<Option<String>, String>;

    /// Deletes the original of a book moved into the library; false where
    /// that isn't allowed, and always false on the desktop.
    fn delete_original(original: &str) -> bool;

    /// Deletes a book file from the library: to the Recycle Bin on the
    /// desktop, for good on a phone (which asked first).
    fn delete_book(path: &Path) -> Result<(), String>;

    /// A book is open (`on`) or closed: on a phone the screen stays on, the
    /// system bars hide, the volume keys turn pages if `volume_keys` (the
    /// setting) is on, and a finger on the left side sets the brightness if
    /// `brightness_swipe` (the setting) is on. Nothing to do on the desktop.
    fn set_reading(on: bool, volume_keys: bool, brightness_swipe: bool) -> Result<(), String>;

    /// While reading on a phone: the navigation bar shows (`shown`) with the
    /// reading menu, and hides with it. Nothing to do on the desktop.
    fn set_navigation_bar(shown: bool) -> Result<(), String>;

    /// Keeps a catalog's password: the OS credential store on the desktop,
    /// encrypted with a Keystore key on a phone.
    fn save_password(source_id: &str, password: &str) -> Result<(), String>;

    /// Whether a catalog has a password kept (without decrypting it).
    fn has_password(source_id: &str) -> bool;

    /// Whether each catalog has a password kept, in one call: one bridge
    /// round-trip on a phone, whatever the source count.
    fn has_passwords(source_ids: &[String]) -> Vec<bool>;

    /// A catalog's password, if one is kept.
    fn password(source_id: &str) -> Option<String>;

    /// Removes a catalog's password.
    fn forget_password(source_id: &str);

    /// Sends the app to the background (Back on the library screen of a
    /// phone); nothing to leave on the desktop.
    fn leave(app: &AppHandle) -> Result<(), String>;

    /// Whether the active network is metered (a phone on mobile data).
    /// Book files wait for an unmetered network; on the desktop every
    /// network counts as one.
    fn network_metered() -> bool;

    /// Whether the app may reach the home network. Android 17 keeps it off
    /// until the reader allows it (Nearby devices), so the reader is asked the
    /// first time; waits for the answer, so never on the main thread. Always
    /// on the desktop.
    fn local_network() -> Result<bool, String>;
}

/// Lets the app reach the server at `url`, or says why it may not. Without the
/// home network allowed, Android drops the connections to a server there,
/// which reads as one that doesn't answer; so before reaching one (see
/// `net::on_home_network`) the reader is asked, and a refusal says what to turn
/// on. Waits for the answer. When Android can't be asked, the connection
/// itself tells.
pub(crate) fn may_reach(url: &str) -> Result<(), String> {
    if crate::net::on_home_network(url) && !local_network().unwrap_or(true) {
        return Err("Book Reader may not reach your home network: allow Nearby devices for it in Android's settings.".into());
    }
    Ok(())
}

/// Asks for the home network once a run, in the background, when a catalog or
/// the WebDAV server is there, so that syncing reaches them: a setup made
/// before Android 17 asked has never been allowed.
pub(crate) fn ask_for_home_servers(store: &Store) {
    static ASKED: AtomicBool = AtomicBool::new(false);
    if cfg!(desktop) || !store.read(|s| s.server_urls().any(crate::net::on_home_network)) || ASKED.swap(true, Ordering::Relaxed) {
        return;
    }
    std::thread::spawn(|| {
        // Android not ready yet: the next scan asks.
        if local_network().is_err() {
            ASKED.store(false, Ordering::Relaxed);
        }
    });
}

/// `Platform::local_network`, one question at a time: a second request while
/// Android shows the first could leave one of them unanswered. A yes is kept
/// for the run, as Android ends the app when the permission is taken back.
fn local_network() -> Result<bool, String> {
    static ASKING: Mutex<()> = Mutex::new(());
    static GRANTED: AtomicBool = AtomicBool::new(false);
    if GRANTED.load(Ordering::Relaxed) {
        return Ok(true);
    }
    let _one = ASKING.lock().unwrap_or_else(|e| e.into_inner());
    let granted = Active::local_network()?;
    GRANTED.store(granted, Ordering::Relaxed);
    Ok(granted)
}

#[cfg(desktop)]
#[path = "platform_desktop.rs"]
mod imp;
#[cfg(mobile)]
#[path = "platform_android.rs"]
mod imp;

#[cfg(desktop)]
pub(crate) use imp::Desktop as Active;
#[cfg(mobile)]
pub(crate) use imp::Android as Active;
