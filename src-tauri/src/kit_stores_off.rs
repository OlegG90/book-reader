//! A build without SyncKit (no `sync` feature): no store to sync through,
//! and the commands that would set one up or sign in to one say so.

use crate::cloud::CloudStore;
use crate::store::Store;
use std::path::Path;
use tauri::AppHandle;

/// No store at all.
pub fn stores() -> Vec<&'static dyn CloudStore> {
    Vec::new()
}

/// Nothing to put in place.
pub fn restore(_app: &AppHandle) {}

/// Refuses: this build has no sync stores.
pub fn connect_webdav(_store: &Store, _address: &str, _user: &str, _password: &str) -> Result<(), String> {
    Err(OFF.into())
}

/// Refuses: this build has no sync stores.
pub fn connect_folder(_store: &Store, _path: &Path) -> Result<(), String> {
    Err(OFF.into())
}

/// Refuses: this build has no clouds.
pub fn sign_in(_id: &str) -> Result<(), String> {
    Err(OFF.into())
}

/// Refuses: this build has no clouds.
pub fn begin_sign_in(_id: &str) -> Result<String, String> {
    Err(OFF.into())
}

/// Refuses: this build has no clouds.
pub fn finish_sign_in(_id: &str, _answer: &str) -> Result<(), String> {
    Err(OFF.into())
}

/// Nothing to forget.
pub fn disconnect(_store: &Store, _id: &str) -> Result<(), String> {
    Ok(())
}

/// No store has more to say than its name.
pub fn detail(_store: &Store, _id: &str) -> Option<String> {
    None
}

/// Why a store can't be set up in this build.
const OFF: &str = "This build of Book Reader has no sync: it was built without SyncKit.";
