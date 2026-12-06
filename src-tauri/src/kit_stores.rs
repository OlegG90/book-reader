//! The sync stores SyncKit gives (a WebDAV server, a folder), seen by the sync
//! code as two more clouds: positions, books and the list of catalogs go to
//! them like to Dropbox. Only this module names SyncKit.

use crate::cloud::{CloudStore, ErrorSlot, TokenCache};
use crate::platform::{Active, Platform};
use crate::store::{Store, WebDavSetup};
use crate::sync_error::{Kind, SyncError};
use std::path::Path;
use std::sync::{Arc, Mutex};
use synckit::{Folder, Precondition, WebDav, WebDavConfig};

/// A store SyncKit gives, once it is set up.
pub struct KitCloud {
    id: &'static str,
    label: &'static str,
    module: &'static str,
    /// Where the store's password is kept (a folder keeps none).
    token_id: &'static str,
    store: Mutex<Option<Arc<dyn synckit::Store>>>,
    errors: ErrorSlot,
    tokens: TokenCache,
}

impl KitCloud {
    const fn new(id: &'static str, label: &'static str, module: &'static str, token_id: &'static str) -> Self {
        KitCloud { id, label, module, token_id, store: Mutex::new(None), errors: ErrorSlot::new(), tokens: TokenCache::new() }
    }

    /// The store, or `NotConnected` while none is set up.
    fn store(&self) -> Result<Arc<dyn synckit::Store>, SyncError> {
        self.store.lock().unwrap().clone().ok_or_else(|| SyncError::new(Kind::NotConnected, format!("{} is not set up.", self.label)))
    }

    /// Puts a store in place, or takes it away.
    fn set(&self, store: Option<Arc<dyn synckit::Store>>) {
        *self.store.lock().unwrap() = store;
        let _ = self.errors.track::<(), SyncError>(Ok(()));
    }
}

/// The WebDAV server (a NAS).
pub static WEBDAV: KitCloud = KitCloud::new("webdav", "WebDAV", crate::modules::id::WEBDAV, WEBDAV_PASSWORD_ID);
/// A folder: a local one, or a network share.
pub static FOLDER: KitCloud = KitCloud::new("folder", "The sync folder", crate::modules::id::FOLDER, "");

/// Where the WebDAV password is kept, like catalog passwords.
pub(crate) const WEBDAV_PASSWORD_ID: &str = "webdav";

/// A SyncKit failure in the sync code's kinds.
fn sync_error(e: synckit::StoreError) -> SyncError {
    let kind = match e.kind {
        synckit::Kind::NotConnected => Kind::NotConnected,
        synckit::Kind::Offline | synckit::Kind::Busy => Kind::Offline,
        synckit::Kind::SignIn => Kind::Rejected,
        synckit::Kind::RateLimited { .. } => Kind::RateLimited,
        synckit::Kind::Full => Kind::NoSpace,
        synckit::Kind::Data => Kind::Data,
        _ => Kind::Http,
    };
    SyncError::new(kind, e.message)
}

impl CloudStore for KitCloud {
    fn id(&self) -> &'static str {
        self.id
    }

    fn module(&self) -> &'static str {
        self.module
    }

    fn token_id(&self) -> &'static str {
        self.token_id
    }

    fn label(&self) -> &'static str {
        self.label
    }

    fn connected(&self) -> bool {
        self.store.lock().unwrap().is_some()
    }

    /// No token: the store carries its own login.
    fn access_token(&self) -> Result<String, SyncError> {
        self.store().map(|_| String::new())
    }

    fn refresh(&self, _refresh_token: &str) -> Result<(String, u64), SyncError> {
        Ok((String::new(), u64::MAX))
    }

    fn get(&self, _access: &str, name: &str) -> Result<Option<Vec<u8>>, SyncError> {
        match self.store()?.get(name) {
            Ok((bytes, _)) => Ok(Some(bytes)),
            Err(e) if e.kind == synckit::Kind::NotFound => Ok(None),
            Err(e) => Err(sync_error(e)),
        }
    }

    fn put(&self, _access: &str, name: &str, bytes: &[u8]) -> Result<(), SyncError> {
        self.store()?.put(name, bytes, Precondition::None).map(|_| ()).map_err(sync_error)
    }

    fn list(&self, _access: &str, prefix: &str) -> Result<Vec<String>, SyncError> {
        let entries = self.store()?.list("").map_err(sync_error)?;
        Ok(entries.into_iter().map(|e| e.name).filter(|n| n.starts_with(prefix)).collect())
    }

    fn delete(&self, _access: &str, name: &str) -> Result<(), SyncError> {
        match self.store()?.delete(name, Precondition::None) {
            Err(e) if e.kind != synckit::Kind::NotFound => Err(sync_error(e)),
            _ => Ok(()),
        }
    }

    fn space(&self, _access: &str) -> Result<Option<(u64, u64)>, SyncError> {
        Ok(self.store()?.quota().map_err(sync_error)?.map(|q| (q.used, q.total)))
    }

    fn errors(&self) -> &ErrorSlot {
        &self.errors
    }

    fn tokens(&self) -> &TokenCache {
        &self.tokens
    }
}

/// The WebDAV store for a setup and its password.
fn webdav(setup: &WebDavSetup, password: String) -> Result<Arc<dyn synckit::Store>, String> {
    let config = WebDavConfig { address: setup.address.clone(), user: setup.user.clone(), password: password.into() };
    Ok(Arc::new(WebDav::new(&config)?))
}

/// The folder store for a path.
fn folder(path: &Path) -> Result<Arc<dyn synckit::Store>, String> {
    Ok(Arc::new(Folder::new(path)?))
}

/// Puts the stores set up earlier in place, at the app's start.
pub fn restore(store: &Store) {
    let stores = store.read(|s| s.sync_stores.clone());
    if let Some(setup) = &stores.webdav {
        WEBDAV.set(webdav(setup, Active::password(WEBDAV_PASSWORD_ID).unwrap_or_default()).ok());
    }
    if let Some(path) = &stores.folder {
        FOLDER.set(folder(path).ok());
    }
}

/// Sets up a WebDAV server: the address and user name are kept in the
/// config, the password in the credential store. Asked once first, so a
/// wrong address or password says so at once instead of in the next sync.
pub fn connect_webdav(store: &Store, address: &str, user: &str, password: &str) -> Result<(), String> {
    let setup = WebDavSetup { address: address.trim().to_string(), user: user.trim().to_string() };
    let kit = webdav(&setup, password.to_string())?;
    kit.list("").map_err(|e| e.message)?;
    Active::save_password(WEBDAV_PASSWORD_ID, password)?;
    store.update(|s| s.sync_stores.webdav = Some(setup)).map_err(|e| e.to_string())?;
    WEBDAV.set(Some(kit));
    Ok(())
}

/// Sets up a folder, which must be reachable now.
pub fn connect_folder(store: &Store, path: &Path) -> Result<(), String> {
    let kit = folder(path)?;
    kit.list("").map_err(|e| e.message)?;
    store.update(|s| s.sync_stores.folder = Some(path.to_path_buf())).map_err(|e| e.to_string())?;
    FOLDER.set(Some(kit));
    Ok(())
}

/// The store SyncKit gives under this id, if it is one.
fn by_id(id: &str) -> Option<&'static KitCloud> {
    [&WEBDAV, &FOLDER].into_iter().find(|kit| kit.id == id)
}

/// Whether the store with this id is one SyncKit gives.
pub fn is_kit_store(id: &str) -> bool {
    by_id(id).is_some()
}

/// Forgets a store: its setup and password here; its files stay where they are.
pub fn disconnect(store: &Store, id: &str) -> Result<(), String> {
    let Some(cloud) = by_id(id) else { return Ok(()) };
    store
        .update(|s| match cloud.id {
            "webdav" => s.sync_stores.webdav = None,
            _ => s.sync_stores.folder = None,
        })
        .map_err(|e| e.to_string())?;
    if !cloud.token_id.is_empty() {
        Active::forget_password(cloud.token_id);
    }
    cloud.set(None);
    Ok(())
}

/// What the settings show under a store's name: its address or its path.
pub fn detail(store: &Store, id: &str) -> Option<String> {
    store.read(|s| match by_id(id)?.id {
        "webdav" => s.sync_stores.webdav.as_ref().map(|w| if w.user.is_empty() { w.address.clone() } else { format!("{} ({})", w.address, w.user) }),
        _ => s.sync_stores.folder.as_ref().map(|p| p.display().to_string()),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_folder_syncs_like_a_cloud() {
        let dir = tempfile::tempdir().unwrap();
        let cloud = KitCloud::new("folder", "The sync folder", crate::modules::id::FOLDER, "");
        assert_eq!(cloud.access_token().unwrap_err().kind, Kind::NotConnected);
        cloud.set(Some(folder(dir.path()).unwrap()));
        assert!(cloud.connected());
        crate::cloud::push(&cloud, &Default::default(), "fp", "epubcfi(/6/2)", 0.5, "PC", "pc").unwrap();
        assert_eq!(cloud.list("", "positions-").unwrap(), ["positions-pc.json"]);
        assert_eq!(crate::cloud::pull(&cloud, "fp").unwrap().progress, "epubcfi(/6/2)");
        assert_eq!(cloud.get("", "missing.json").unwrap(), None);
        cloud.delete("", "missing.json").unwrap();
    }

    #[test]
    fn errors_keep_their_meaning() {
        assert_eq!(sync_error(synckit::StoreError::new(synckit::Kind::SignIn, "no")).kind, Kind::Rejected);
        assert_eq!(sync_error(synckit::StoreError::new(synckit::Kind::Full, "no")).kind, Kind::NoSpace);
        assert_eq!(sync_error(synckit::StoreError::new(synckit::Kind::Busy, "no")).kind, Kind::Offline);
    }
}
