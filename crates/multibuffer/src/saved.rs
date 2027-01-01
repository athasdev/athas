//! The navigator as the user left it, per multibuffer id, kept between runs.

use std::{collections::BTreeMap, path::PathBuf};

use serde::{Deserialize, Serialize};

use crate::model::NavigatorMode;

#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct SavedNavigator {
    pub open: Option<bool>,
    pub tree: Option<bool>,
    pub width: Option<f32>,
}

impl SavedNavigator {
    pub fn mode(&self) -> Option<NavigatorMode> {
        self.tree.map(|tree| if tree { NavigatorMode::Tree } else { NavigatorMode::Flat })
    }
}

#[cfg(not(any(test, target_family = "wasm")))]
fn path() -> Option<PathBuf> {
    dirs::data_dir().map(|dir| dir.join(paths::APP_ID).join("file-navigators.json"))
}

#[cfg(any(test, target_family = "wasm"))]
fn path() -> Option<PathBuf> {
    None
}

fn read_all(path: &std::path::Path) -> BTreeMap<String, SavedNavigator> {
    std::fs::read_to_string(path).ok().and_then(|text| serde_json::from_str(&text).ok()).unwrap_or_default()
}

pub fn load(id: &str) -> SavedNavigator {
    path().map(|path| read_all(&path).get(id).copied().unwrap_or_default()).unwrap_or_default()
}

pub fn save(id: &str, navigator: SavedNavigator) {
    let Some(path) = path() else { return };
    // A file that is there but does not parse is left alone: writing over it would lose every
    // other saved layout.
    if path.exists() && std::fs::read_to_string(&path).ok().and_then(|text| serde_json::from_str::<serde_json::Value>(&text).ok()).is_none() {
        return;
    }
    let mut all = read_all(&path);
    all.insert(id.to_string(), navigator);
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    if let Ok(text) = serde_json::to_string_pretty(&all) {
        // Through a temporary file, so a write cut short never leaves half a file behind.
        let temporary = path.with_extension("json.tmp");
        if std::fs::write(&temporary, text).is_ok() {
            let _ = std::fs::rename(&temporary, &path);
        }
    }
}
