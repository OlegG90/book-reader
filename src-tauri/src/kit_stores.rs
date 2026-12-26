//! The stores SyncKit gives (a WebDAV server, a folder, Dropbox, OneDrive and
//! Google Drive), seen by the sync code as clouds: positions, corrections, books and the
//! list of catalogs go to each. SyncKit's stores and logins are made here
//! only; the rest of the app uses SyncKit directly where it builds on it:
//! the engine and its jobs (`sync_cmds::engine`), the cloud files' formats
//! and merges (`cloud`), the age after which devices and removals count as
//! old (`KEEP_MS`) and the errors (`sync_error`).

use crate::cloud::{CloudStore, ErrorSlot};
use crate::modules::id;
use crate::platform::{Active, Platform};
use crate::store::{Store, WebDavSetup};
use crate::sync_error::{Kind, SyncError};
use std::path::Path;
use std::sync::{Arc, LazyLock, Mutex, OnceLock};
use synckit::{Cloud, CloudSetup, Folder, Login, Precondition, Redirect, Secret, WebDav, WebDavConfig};
use synckit::Platform as _;
use tauri::{AppHandle, Manager};
use tauri_plugin_opener::OpenerExt;

/// Where a store comes from.
enum Source {
    /// Set up in the settings: a server's address, a folder's path.
    SetUp(Mutex<Option<Arc<dyn synckit::Store>>>),
    /// A cloud: always there, connected once signed in.
    Cloud(LazyLock<Box<dyn Cloud>>),
}

/// A store SyncKit gives.
pub struct KitCloud {
    id: &'static str,
    label: &'static str,
    module: &'static str,
    /// Where the store's password or refresh token is kept (a folder keeps none).
    token_id: &'static str,
    source: Source,
    errors: ErrorSlot,
}

impl KitCloud {
    /// A store the settings set up.
    const fn set_up(id: &'static str, label: &'static str, module: &'static str, token_id: &'static str) -> Self {
        let source = Source::SetUp(Mutex::new(None));
        KitCloud { id, label, module, token_id, source, errors: ErrorSlot::new() }
    }

    /// A cloud, made the first time it is used.
    const fn cloud(id: &'static str, label: &'static str, module: &'static str, token_id: &'static str, make: fn() -> Box<dyn Cloud>) -> Self {
        let source = Source::Cloud(LazyLock::new(make));
        KitCloud { id, label, module, token_id, source, errors: ErrorSlot::new() }
    }

    /// Runs a call on the store; `NotConnected` while none is set up.
    fn with<T>(&self, call: impl FnOnce(&dyn synckit::Store) -> Result<T, synckit::StoreError>) -> Result<T, SyncError> {
        match &self.source {
            Source::SetUp(slot) => {
                let store = slot.lock().unwrap().clone().ok_or_else(|| SyncError::new(Kind::NotConnected, format!("{} is not set up.", self.label)))?;
                call(store.as_ref()).map_err(SyncError::from)
            }
            Source::Cloud(cloud) => call(&***cloud).map_err(SyncError::from),
        }
    }

    /// Puts a set-up store in place, or takes it away.
    fn set(&self, store: Option<Arc<dyn synckit::Store>>) {
        if let Source::SetUp(slot) = &self.source {
            *slot.lock().unwrap() = store;
        }
        self.forget_failure();
    }

    /// The cloud's login, if the store is a cloud.
    fn login(&self) -> Option<&Login> {
        match &self.source {
            Source::Cloud(cloud) => Some(cloud.login()),
            Source::SetUp(_) => None,
        }
    }

    /// Clears the failure the settings showed for the store.
    fn forget_failure(&self) {
        self.errors.clear();
    }
}

/// The WebDAV server (a NAS).
pub static WEBDAV: KitCloud = KitCloud::set_up("webdav", "WebDAV", id::WEBDAV, WEBDAV_PASSWORD_ID);
/// A folder: a local one, or a network share.
pub static FOLDER: KitCloud = KitCloud::set_up("folder", "The sync folder", id::FOLDER, "");
/// The app's Dropbox folder.
pub static DROPBOX: KitCloud = KitCloud::cloud("dropbox", "Dropbox", id::DROPBOX, "dropbox", dropbox);
/// The app's OneDrive folder.
pub static ONEDRIVE: KitCloud = KitCloud::cloud("onedrive", "OneDrive", id::ONEDRIVE, "onedrive", onedrive);
/// The app's hidden Google Drive folder.
pub static GOOGLE: KitCloud = KitCloud::cloud("google", "Google Drive", id::GOOGLE_DRIVE, "google", google);

/// Every store, in merge order: the clouds, then the stores the settings set up.
static ALL: [&KitCloud; 5] = [&DROPBOX, &ONEDRIVE, &GOOGLE, &WEBDAV, &FOLDER];

/// Every store, in merge order.
pub fn stores() -> Vec<&'static dyn CloudStore> {
    ALL.iter().map(|&kit| kit as &dyn CloudStore).collect()
}

/// Where the WebDAV password is kept, like catalog passwords.
pub(crate) const WEBDAV_PASSWORD_ID: &str = "webdav";

/// The Dropbox app key: the "BookReader Sync" scoped app in the App Console,
/// with app-folder access. A public identifier, not a secret.
const DROPBOX_APP_KEY: &str = "hq54wf951whc1jv";

/// The "Book Reader" registration in Microsoft Entra: personal accounts only,
/// a public client with no secret.
const ONEDRIVE_CLIENT_ID: &str = "49f35fef-3df6-4d60-a932-cd6865fd6788";

/// The Google Cloud OAuth client. Desktop: a Desktop client with its secret
/// (sent even with PKCE). Phone: an Android client for the app's package and
/// release key, with no secret. Baked in at build time from the environment
/// (CI reads them from repository secrets); empty in a plain checkout.
#[cfg(not(mobile))]
const GOOGLE_CLIENT_ID: &str = match option_env!("GOOGLE_CLIENT_ID") {
    Some(id) => id,
    None => "",
};
#[cfg(mobile)]
const GOOGLE_CLIENT_ID: &str = match option_env!("GOOGLE_ANDROID_CLIENT_ID") {
    Some(id) => id,
    None => "",
};
#[cfg(not(mobile))]
const GOOGLE_CLIENT_SECRET: &str = match option_env!("GOOGLE_CLIENT_SECRET") {
    Some(secret) => secret,
    None => "",
};
#[cfg(mobile)]
const GOOGLE_CLIENT_SECRET: &str = "";

/// The app's side of SyncKit: logins in the credential store catalog
/// passwords use, under the ids Book Reader always kept them under, so nobody
/// signs in again.
struct AppPlatform;

/// The running app, for opening the browser.
static APP: OnceLock<AppHandle> = OnceLock::new();

impl synckit::Platform for AppPlatform {
    /// A login SyncKit kept, from the system's password store.
    fn credential_get(&self, key: &str) -> Option<Secret> {
        Active::password(key).map(Secret::from)
    }

    /// Keeps a login in the system's password store.
    fn credential_set(&self, key: &str, value: &Secret) -> Result<(), String> {
        Active::save_password(key, value.expose())
    }

    /// Forgets a login.
    fn credential_delete(&self, key: &str) {
        Active::forget_password(key);
    }

    /// Whether the network is metered now (never on the desktop).
    fn network(&self) -> synckit::Network {
        if Active::network_metered() { synckit::Network::Metered } else { synckit::Network::Unmetered }
    }

    /// Opens a sign-in page in the system browser.
    fn open_browser(&self, url: &str) -> Result<(), String> {
        let app = APP.get().ok_or("The app is still starting.")?;
        app.opener().open_url(url, None::<&str>).map_err(|e| e.to_string())
    }
}

/// A cloud's setup: the app's client, and its login kept under `token_id`.
fn setup(client_id: &str, client_secret: &str, redirect: Redirect, token_id: &str) -> CloudSetup {
    let client_secret = Some(client_secret.to_string()).filter(|s| !s.is_empty());
    CloudSetup { client_id: client_id.into(), client_secret, redirect, credential_key: token_id.into() }
}

/// Dropbox. Its loopback callback is registered in the App Console, and
/// works in the desktop browser and on the phone alike.
fn dropbox() -> Box<dyn Cloud> {
    let redirect = Redirect::Loopback { port: 51943, path: "/dropbox" };
    Box::new(synckit::Dropbox::new(Arc::new(AppPlatform), setup(DROPBOX_APP_KEY, "", redirect, "dropbox")))
}

/// OneDrive, with its callback registered under "Mobile and desktop
/// applications".
fn onedrive() -> Box<dyn Cloud> {
    let redirect = Redirect::Loopback { port: 51945, path: "/onedrive" };
    Box::new(synckit::OneDrive::new(Arc::new(AppPlatform), setup(ONEDRIVE_CLIENT_ID, "", redirect, "onedrive")))
}

/// Google Drive. Desktop: a loopback address (Desktop clients take any
/// port). Phone: the app's own scheme, caught by an intent filter (see
/// AndroidManifest.xml).
fn google() -> Box<dyn Cloud> {
    #[cfg(not(mobile))]
    let redirect = Redirect::Loopback { port: 51944, path: "/googledrive" };
    #[cfg(mobile)]
    let redirect = Redirect::Scheme { uri: "com.olegg90.bookreader:/oauth2redirect".into(), pending_key: "google-login".into() };
    Box::new(synckit::GoogleDrive::new(Arc::new(AppPlatform), setup(GOOGLE_CLIENT_ID, GOOGLE_CLIENT_SECRET, redirect, "google")))
}

/// Why Google Drive can't sign in in this build, if it can't.
fn google_setup_help() -> Option<&'static str> {
    if !GOOGLE_CLIENT_ID.is_empty() && (cfg!(mobile) || !GOOGLE_CLIENT_SECRET.is_empty()) {
        return None;
    }
    Some(if cfg!(mobile) {
        "Google Drive is not set up yet: build with GOOGLE_ANDROID_CLIENT_ID in the environment (an Android OAuth client in the Google Cloud Console)."
    } else {
        "Google Drive is not set up yet: build with GOOGLE_CLIENT_ID and GOOGLE_CLIENT_SECRET in the environment (a Desktop OAuth client in the Google Cloud Console, drive.appdata scope)."
    })
}

impl CloudStore for KitCloud {
    /// The store's id.
    fn id(&self) -> &'static str {
        self.id
    }

    /// The module that turns the store on and off.
    fn module(&self) -> &'static str {
        self.module
    }

    /// Where its login is kept.
    fn token_id(&self) -> &'static str {
        self.token_id
    }

    /// The store's name, for the settings and messages.
    fn label(&self) -> &'static str {
        self.label
    }

    /// Whether it is signed in to, or set up.
    fn connected(&self) -> bool {
        match &self.source {
            Source::SetUp(slot) => slot.lock().unwrap().is_some(),
            Source::Cloud(cloud) => cloud.login().connected(),
        }
    }

    /// SyncKit keeps the store's login; this only says whether there is one.
    fn ready(&self) -> Result<(), SyncError> {
        match self.connected() {
            true => Ok(()),
            false => Err(SyncError::new(Kind::NotConnected, format!("{} is not connected.", self.label))),
        }
    }

    /// A file's bytes, or nothing when the store lacks it.
    fn get(&self, name: &str) -> Result<Option<Vec<u8>>, SyncError> {
        self.with(|store| match store.get(name) {
            Ok((bytes, _)) => Ok(Some(bytes)),
            Err(e) if e.kind == synckit::Kind::NotFound => Ok(None),
            Err(e) => Err(e),
        })
    }

    /// Writes a file whole.
    fn put(&self, name: &str, bytes: &[u8]) -> Result<(), SyncError> {
        self.with(|store| store.put(name, bytes, Precondition::None).map(|_| ()))
    }

    /// The names of its files that start with `prefix`.
    fn list(&self, prefix: &str) -> Result<Vec<String>, SyncError> {
        let entries = self.with(|store| store.list(""))?;
        Ok(entries.into_iter().map(|e| e.name).filter(|n| n.starts_with(prefix)).collect())
    }

    /// Deletes a file; one already gone is fine.
    fn delete(&self, name: &str) -> Result<(), SyncError> {
        self.with(|store| match store.delete(name, Precondition::None) {
            Err(e) if e.kind != synckit::Kind::NotFound => Err(e),
            _ => Ok(()),
        })
    }

    /// Used and total space, when the store tells.
    fn space(&self) -> Result<Option<(u64, u64)>, SyncError> {
        Ok(self.with(|store| store.quota())?.map(|q| (q.used, q.total)))
    }

    /// Its recent failures, for the settings.
    fn errors(&self) -> &ErrorSlot {
        &self.errors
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
pub fn restore(app: &AppHandle) {
    let _ = APP.set(app.clone());
    let stores = app.state::<Store>().read(|s| s.sync_stores.clone());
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
    // The password is kept only for a server the config names: a config
    // that can't be written leaves the last server and its password as they were.
    let before = store.read(|s| s.sync_stores.webdav.clone());
    store.update(|s| s.sync_stores.webdav = Some(setup)).map_err(|e| e.to_string())?;
    if let Err(e) = Active::save_password(WEBDAV_PASSWORD_ID, password) {
        let _ = store.update(|s| s.sync_stores.webdav = before);
        return Err(e);
    }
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
    ALL.into_iter().find(|kit| kit.id == id)
}

/// The cloud with this id and its login, ready to sign in.
fn signing_in(id: &str) -> Result<(&'static KitCloud, &'static Login), String> {
    let (cloud, login) = by_id(id).and_then(|kit| Some((kit, kit.login()?))).ok_or_else(|| format!("{id} has no login."))?;
    match google_setup_help() {
        Some(help) if cloud.id == GOOGLE.id => Err(help.into()),
        _ => Ok((cloud, login)),
    }
}

/// Signs in to a cloud: opens its page in the browser, waits for the answer
/// on the loopback address and keeps the login.
pub fn sign_in(id: &str) -> Result<(), String> {
    let (cloud, login) = signing_in(id)?;
    let pending = login.begin()?;
    AppPlatform.open_browser(&pending.url)?;
    login.finish(pending)?;
    cloud.forget_failure();
    Ok(())
}

/// Starts a sign-in whose answer comes back on the app's scheme (Google on
/// the phone); returns the address opened in the browser.
pub fn begin_sign_in(id: &str) -> Result<String, String> {
    let pending = signing_in(id)?.1.begin()?;
    AppPlatform.open_browser(&pending.url)?;
    Ok(pending.url.clone())
}

/// Finishes a sign-in on the app's scheme with the address the browser came
/// back to.
pub fn finish_sign_in(id: &str, answer: &str) -> Result<(), String> {
    let (cloud, login) = signing_in(id)?;
    login.finish_answer(answer)?;
    cloud.forget_failure();
    Ok(())
}

/// Forgets a store: its setup and password, or a cloud's login (and a sign-in
/// still waiting for the browser). Its files stay where they are.
pub fn disconnect(store: &Store, id: &str) -> Result<(), String> {
    let Some(kit) = by_id(id) else { return Ok(()) };
    match kit.login() {
        Some(login) => login.disconnect(),
        None => {
            store
                .update(|s| match std::ptr::eq(kit, &WEBDAV) {
                    true => s.sync_stores.webdav = None,
                    false => s.sync_stores.folder = None,
                })
                .map_err(|e| e.to_string())?;
            if !kit.token_id.is_empty() {
                Active::forget_password(kit.token_id);
            }
            kit.set(None);
        }
    }
    kit.forget_failure();
    Ok(())
}

/// What the settings show under a store's name: its address or its path.
pub fn detail(store: &Store, id: &str) -> Option<String> {
    store.read(|s| match by_id(id)?.id {
        "webdav" => s.sync_stores.webdav.as_ref().map(|w| if w.user.is_empty() { w.address.clone() } else { format!("{} ({})", w.address, w.user) }),
        "folder" => s.sync_stores.folder.as_ref().map(|p| p.display().to_string()),
        _ => None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_folder_syncs_like_a_cloud() {
        let dir = tempfile::tempdir().unwrap();
        let cloud = KitCloud::set_up("folder", "The sync folder", id::FOLDER, "");
        assert_eq!(cloud.ready().unwrap_err().kind, Kind::NotConnected);
        cloud.set(Some(folder(dir.path()).unwrap()));
        assert!(cloud.connected());
        crate::cloud::push(&cloud, std::collections::HashMap::new, "fp", "epubcfi(/6/2)", 0.5, "PC", "pc").unwrap();
        assert_eq!(cloud.list("positions-").unwrap(), ["positions-pc.json"]);
        assert_eq!(crate::cloud::pull(&cloud, "fp").unwrap().progress, "epubcfi(/6/2)");
        assert_eq!(cloud.get("missing.json").unwrap(), None);
        cloud.delete("missing.json").unwrap();
    }

    #[test]
    fn errors_keep_their_meaning() {
        assert_eq!(SyncError::from(synckit::StoreError::new(synckit::Kind::SignIn, "no")).kind, Kind::Rejected);
        assert_eq!(SyncError::from(synckit::StoreError::new(synckit::Kind::Full, "no")).kind, Kind::NoSpace);
        assert_eq!(SyncError::from(synckit::StoreError::new(synckit::Kind::Busy, "no")).kind, Kind::Offline);
        // A refused permission is about a path: the login and its token stay.
        assert_eq!(SyncError::from(synckit::StoreError::new(synckit::Kind::Forbidden, "no")).kind, Kind::Http);
    }

    #[test]
    fn logins_stay_under_the_ids_book_reader_always_used() {
        // Nobody signs in again: the refresh tokens kept before SyncKit are found.
        let ids: Vec<_> = stores().iter().map(|s| (s.id(), s.token_id())).collect();
        assert_eq!(ids, [("dropbox", "dropbox"), ("onedrive", "onedrive"), ("google", "google"), ("webdav", "webdav"), ("folder", "")]);
        for store in stores() {
            assert!(store.token_id().is_empty() || crate::cloud::is_token_id(store.token_id()), "{}", store.id());
        }
    }

    #[test]
    fn only_clouds_sign_in() {
        assert!(signing_in("webdav").is_err());
        assert!(signing_in("dropbox").is_ok());
        assert_eq!(GOOGLE.id, "google");
    }
}
