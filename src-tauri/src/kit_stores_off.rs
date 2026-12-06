//! A build without SyncKit (no `sync` feature): no WebDAV server or folder to
//! sync through, and the commands that would set one up say so.

use crate::store::Store;
use std::path::Path;

/// Nothing to put in place.
pub fn restore(_store: &Store) {}

/// Refuses: this build has no sync stores.
pub fn connect_webdav(_store: &Store, _address: &str, _user: &str, _password: &str) -> Result<(), String> {
    Err(OFF.into())
}

/// Refuses: this build has no sync stores.
pub fn connect_folder(_store: &Store, _path: &Path) -> Result<(), String> {
    Err(OFF.into())
}

/// No store is one SyncKit gives.
pub fn is_kit_store(_id: &str) -> bool {
    false
}

/// Nothing to forget.
pub fn disconnect(_store: &Store, _id: &str) -> Result<(), String> {
    Ok(())
}

/// No store has more to say than its name.
pub fn detail(_store: &Store, _id: &str) -> Option<String> {
    None
}

/// Why a sync store can't be set up in this build.
const OFF: &str = "This build of Book Reader syncs without SyncKit: WebDAV and folders are not part of it.";
