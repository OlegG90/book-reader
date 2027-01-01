//! The optional in-tree modules: everything Settings › System › Modules can turn off.
//!
//! Layer 0 (the core) is never modular: book identity and fingerprints,
//! positions and bookmarks, the library scan and cache, the naming template,
//! the network policy, the settings merge across windows. Layer 1 is listed
//! below; a module turned off disappears from the interface and refuses its
//! actions with a sentence, and the settings remember it in `disabledModules`.

use crate::store::{self, Store};
use serde::Serialize;
use serde_json::Value;
use std::collections::BTreeSet;
use tauri::State;

/// Which layer-1 group a module belongs to.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum ModuleKind {
    Format,
    Capability,
}

/// One layer-1 module as Settings › System › Modules shows it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Module {
    pub id: &'static str,
    pub kind: ModuleKind,
    pub label: &'static str,
    pub hint: &'static str,
    pub extensions: &'static [&'static str],
    pub needs_network: bool,
    pub optional: bool,
    pub enabled: bool,
}

/// The modules' ids, written once: a typo is a compile error instead of a
/// module that silently counts as on. The frontend mirrors them in
/// `src/modules.ts`.
pub mod id {
    pub const EPUB: &str = "format:epub";
    pub const FB2: &str = "format:fb2";
    pub const PDF: &str = "format:pdf";
    pub const CATALOGS: &str = "capability:catalogs";
    pub const PROGRESS_SYNC: &str = "capability:progress-sync";
    pub const ORGANIZE: &str = "capability:organize";
    #[cfg_attr(mobile, allow(dead_code))]
    pub const TOOLS: &str = "capability:tools";
    pub const FILE_TYPES: &str = "capability:file-types";
    pub const UPDATE_CHECK: &str = "capability:update-check";
    pub const DROPBOX: &str = "capability:dropbox";
    pub const ONEDRIVE: &str = "capability:onedrive";
    pub const GOOGLE_DRIVE: &str = "capability:googledrive";
    pub const WEBDAV: &str = "capability:webdav";
    pub const FOLDER: &str = "capability:folder";
}

/// One layer-1 module and everything about it that never changes at runtime.
struct Def {
    id: &'static str,
    kind: ModuleKind,
    label: &'static str,
    hint: &'static str,
    extensions: &'static [&'static str],
    needs_network: bool,
    optional: bool,
}

/// Every layer-1 module. File associations do nothing on Android (no desktop
/// to register with), so there the module cannot be turned off.
fn definitions() -> Vec<Def> {
    vec![
        Def {
            id: id::EPUB,
            kind: ModuleKind::Format,
            label: "EPUB",
            hint: "Books in the EPUB format.",
            extensions: &["epub"],
            needs_network: false,
            optional: true,
        },
        Def {
            id: id::FB2,
            kind: ModuleKind::Format,
            label: "FB2",
            hint: "Books as FB2, including .fb2.zip and .fbz archives.",
            extensions: &["fb2.zip", "fbz", "fb2"],
            needs_network: false,
            optional: true,
        },
        Def {
            id: id::PDF,
            kind: ModuleKind::Format,
            label: "PDF",
            hint: "Books as PDF. Their pages keep their own layout and colors.",
            extensions: &["pdf"],
            needs_network: false,
            optional: true,
        },
        Def {
            id: id::CATALOGS,
            kind: ModuleKind::Capability,
            label: "Catalogs",
            hint: "Browse OPDS catalogs and download books from them. Turned off, the list stays saved on this device, and the other devices keep theirs.",
            extensions: &[],
            needs_network: true,
            optional: true,
        },
        Def {
            id: id::PROGRESS_SYNC,
            kind: ModuleKind::Capability,
            label: "Progress sync",
            hint: "Sync reading positions between your devices, through the catalog server or a cloud store.",
            extensions: &[],
            needs_network: true,
            optional: true,
        },
        Def {
            id: id::ORGANIZE,
            kind: ModuleKind::Capability,
            label: "Organize",
            hint: "Rename the library's books to follow the naming pattern, with a preview.",
            extensions: &[],
            needs_network: false,
            optional: true,
        },
        #[cfg(desktop)]
        Def {
            id: id::TOOLS,
            kind: ModuleKind::Capability,
            label: "Tools",
            hint: "Write your corrections into a copy of a book. Repair an EPUB whose paragraphs are broken in the middle of a sentence (needs Python).",
            extensions: &[],
            needs_network: false,
            optional: true,
        },
        Def {
            id: id::FILE_TYPES,
            kind: ModuleKind::Capability,
            label: "File types",
            hint: "Open book files in Book Reader from the file manager.",
            extensions: &[],
            needs_network: false,
            #[cfg(mobile)]
            optional: false,
            #[cfg(not(mobile))]
            optional: true,
        },
        Def {
            id: id::UPDATE_CHECK,
            kind: ModuleKind::Capability,
            label: "Update check",
            hint: "Ask GitHub for the latest release from Settings > About.",
            extensions: &[],
            needs_network: true,
            optional: true,
        },
        Def {
            id: id::DROPBOX,
            kind: ModuleKind::Capability,
            label: "Dropbox",
            hint: "Sync reading positions through your Dropbox, without catalogs.",
            extensions: &[],
            needs_network: true,
            optional: true,
        },
        Def {
            id: id::ONEDRIVE,
            kind: ModuleKind::Capability,
            label: "OneDrive",
            hint: "Sync reading positions through your OneDrive, without catalogs.",
            extensions: &[],
            needs_network: true,
            optional: true,
        },
        Def {
            id: id::GOOGLE_DRIVE,
            kind: ModuleKind::Capability,
            label: "Google Drive",
            hint: "Sync reading positions through your Google Drive, without catalogs.",
            extensions: &[],
            needs_network: true,
            optional: true,
        },
        #[cfg(feature = "sync")]
        Def {
            id: id::WEBDAV,
            kind: ModuleKind::Capability,
            label: "WebDAV",
            hint: "Sync reading positions, corrections, books and catalogs through a WebDAV server, such as a NAS at home.",
            extensions: &[],
            needs_network: true,
            optional: true,
        },
        #[cfg(feature = "sync")]
        Def {
            id: id::FOLDER,
            kind: ModuleKind::Capability,
            label: "Sync folder",
            hint: "Sync reading positions, corrections, books and catalogs through a folder, such as a share on a NAS.",
            extensions: &[],
            needs_network: false,
            optional: true,
        },
    ]
}

/// The ids in the settings' `disabledModules`. A missing, corrupt or partial
/// entry is tolerated on load, like every other setting: only strings count.
pub fn disabled_ids(state: &store::State) -> BTreeSet<String> {
    match state.settings.get("disabledModules") {
        Some(Value::Array(items)) => items.iter().filter_map(|v| v.as_str().map(str::to_owned)).collect(),
        _ => BTreeSet::new(),
    }
}

/// Whether the module is turned off.
pub fn is_off(state: &store::State, id: &str) -> bool {
    disabled_ids(state).contains(id)
}

/// Every layer-1 module with its current switch position.
pub fn list(state: &store::State) -> Vec<Module> {
    let disabled = disabled_ids(state);
    definitions()
        .into_iter()
        .map(|def| {
            let enabled = !disabled.contains(def.id);
            Module {
                id: def.id,
                kind: def.kind,
                label: def.label,
                hint: def.hint,
                extensions: def.extensions,
                needs_network: def.needs_network,
                optional: def.optional,
                enabled,
            }
        })
        .collect()
}

/// Refuses a `disabledModules` value that turns off an unknown or mandatory
/// module, with a sentence for the reader. Nothing a module keeps stands in
/// the way: it waits until the module is on again.
pub fn check_turning_off(next: &BTreeSet<String>) -> Result<(), String> {
    let defs = definitions();
    for id in next {
        let Some(def) = defs.iter().find(|d| d.id == id) else {
            return Err(format!("Unknown module: \"{id}\"."));
        };
        if !def.optional {
            return Err(format!("{} cannot be turned off.", def.label));
        }
    }
    Ok(())
}

/// The sentence a refused action reports when its module is turned off.
pub fn off_message(label: &str) -> String {
    format!("{label} is turned off in Settings > System > Modules")
}

/// Refuses with the Modules sentence when the module is turned off.
pub fn require(state: &store::State, id: &str) -> Result<(), String> {
    if is_off(state, id) {
        let label = definitions().into_iter().find(|d| d.id == id).map(|d| d.label).unwrap_or(id);
        return Err(off_message(label));
    }
    Ok(())
}

/// Every layer-1 module with its current switch position.
#[tauri::command]
pub fn list_modules(store: State<Store>) -> Vec<Module> {
    store.read(list)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Map, json};

    fn state_with(settings: Map<String, Value>) -> store::State {
        store::State { settings, ..store::State::default() }
    }

    fn disabled(names: &[&str]) -> Map<String, Value> {
        Map::from_iter([("disabledModules".into(), json!(names))])
    }

    /// How many modules this build has: the sync stores come with SyncKit.
    const MODULES: usize = if cfg!(feature = "sync") { 14 } else { 12 };

    #[test]
    fn list_reflects_settings() {
        let all = list(&state_with(Map::new()));
        assert_eq!(all.len(), MODULES);
        assert!(all.iter().all(|m| m.enabled));
        let some = list(&state_with(disabled(&[id::FB2])));
        assert!(!some.iter().find(|m| m.id == id::FB2).unwrap().enabled);
        assert!(some.iter().find(|m| m.id == id::EPUB).unwrap().enabled);
    }

    #[test]
    fn unknown_and_corrupt_entries_are_tolerated_on_load() {
        let state = state_with(disabled(&[id::FB2]));
        assert!(is_off(&state, id::FB2));
        assert!(!is_off(&state, id::EPUB));
        // Unknown ids change nothing; corrupt shapes mean nothing is off.
        let state = state_with(disabled(&[id::FB2, "wizardry:fireball"]));
        assert!(is_off(&state, id::FB2));
        assert_eq!(list(&state).len(), MODULES);
        let state = state_with(Map::from_iter([("disabledModules".into(), json!("fb2"))]));
        assert!(!is_off(&state, id::FB2));
        let state = state_with(Map::from_iter([("disabledModules".into(), json!([42]))]));
        assert!(!is_off(&state, id::FB2));
    }

    #[test]
    fn list_serializes_camel_case_for_the_settings() {
        // The settings read these keys; renaming one breaks the modules in System.
        let json = serde_json::to_value(list(&state_with(Map::new()))).unwrap();
        for key in ["id", "kind", "label", "hint", "extensions", "needsNetwork", "optional", "enabled"] {
            assert!(json[0].get(key).is_some(), "missing {key}");
        }
        assert_eq!(json[0]["kind"], "format");
    }

    #[test]
    fn format_modules_match_the_registry() {
        // The modules in System and the readers stay one list: same ids,
        // labels and endings in the same order.
        let defs = definitions();
        let formats: Vec<_> = defs.iter().filter(|d| d.kind == ModuleKind::Format).collect();
        let readers = crate::formats::registry();
        assert_eq!(formats.len(), readers.len());
        for (def, reader) in formats.iter().zip(readers.iter()) {
            assert_eq!(def.id, reader.module());
            assert_eq!(def.label, reader.label());
            let endings: Vec<String> = reader.suffixes().iter().map(|s| s[1..].to_string()).collect();
            assert_eq!(def.extensions, endings.iter().map(String::as_str).collect::<Vec<_>>());
        }
    }

    #[test]
    fn require_refuses_an_off_module_with_its_sentence() {
        let on = state_with(Map::new());
        assert_eq!(require(&on, id::CATALOGS), Ok(()));
        let off = state_with(disabled(&[id::CATALOGS]));
        assert_eq!(require(&off, id::CATALOGS), Err("Catalogs is turned off in Settings > System > Modules".into()));
    }

    #[test]
    fn require_names_each_system_capability() {
        for (id, label) in [
            (id::ORGANIZE, "Organize"),
            (id::TOOLS, "Tools"),
            (id::FILE_TYPES, "File types"),
            (id::UPDATE_CHECK, "Update check"),
            (id::DROPBOX, "Dropbox"),
            (id::ONEDRIVE, "OneDrive"),
            (id::GOOGLE_DRIVE, "Google Drive"),
        ] {
            let off = state_with(disabled(&[id]));
            assert_eq!(require(&off, id), Err(format!("{label} is turned off in Settings > System > Modules")));
        }
    }

    #[test]
    fn unknown_ids_are_refused_on_write() {
        let next = BTreeSet::from(["wizardry:fireball".into()]);
        assert_eq!(check_turning_off(&next), Err("Unknown module: \"wizardry:fireball\".".into()));
    }

    #[test]
    fn optional_modules_turn_off_freely() {
        let next = BTreeSet::from([id::FB2.into(), id::CATALOGS.into(), id::UPDATE_CHECK.into()]);
        assert_eq!(check_turning_off(&next), Ok(()));
    }

}
