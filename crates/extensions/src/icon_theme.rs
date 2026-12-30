//! The file icons Athas draws: the bundled Pierre theme.

use std::collections::HashMap;

use gpui::{ImageSource, Resource};

use crate::manifest::{ExtensionManifest, IconThemeContribution};

const PIERRE_MANIFEST: &str = include_str!("../../../assets/extensions/pierre/extension.json");

/// The one of the manifest's themes Athas draws with.
const ICON_THEME: &str = "pierre-icons-complete";

pub struct IconTheme {
    dark: HashMap<String, ImageSource>,
    light: HashMap<String, ImageSource>,
    file_extensions: HashMap<String, String>,
    filenames: HashMap<String, String>,
    folders: HashMap<String, String>,
    expanded_folders: HashMap<String, String>,
    default_file: Option<String>,
    default_folder: Option<String>,
    default_folder_open: Option<String>,
}

fn lowercase_keys(map: &std::collections::BTreeMap<String, String>, with_dot: bool) -> HashMap<String, String> {
    map.iter()
        .map(|(key, value)| {
            let key = if with_dot && !key.starts_with('.') { format!(".{key}") } else { key.clone() };
            (key.to_lowercase(), value.clone())
        })
        .collect()
}

/// `a.test.ts` tries `.a.test.ts`, `.test.ts`, then `.ts`; a dotfile has no extension.
fn extension_candidates(name: &str) -> Vec<String> {
    if name.starts_with('.') || !name.contains('.') {
        return Vec::new();
    }
    std::iter::once(format!(".{name}"))
        .chain(name.match_indices('.').map(|(index, _)| name[index..].to_string()))
        .collect()
}

impl IconTheme {
    /// Pierre Icons (Complete), built into Athas.
    pub fn bundled() -> Self {
        let manifest: ExtensionManifest = serde_json::from_str(PIERRE_MANIFEST).expect("the Pierre icon themes parse");
        let theme = manifest.icon_themes().find(|theme| theme.id == ICON_THEME).expect("the Pierre manifest has the Complete theme");
        Self::from_contribution(theme)
    }

    fn from_contribution(contribution: &IconThemeContribution) -> Self {
        let definitions = |map: &std::collections::BTreeMap<String, String>| {
            map.iter().map(|(key, path)| (key.clone(), ImageSource::Resource(Resource::Embedded(path.clone().into())))).collect()
        };
        Self {
            dark: definitions(&contribution.icon_definitions),
            light: definitions(&contribution.light_icon_definitions),
            file_extensions: lowercase_keys(&contribution.file_extensions, true),
            filenames: lowercase_keys(&contribution.filenames, false),
            folders: lowercase_keys(&contribution.folders, false),
            expanded_folders: lowercase_keys(&contribution.expanded_folders, false),
            default_file: contribution.default_file.clone(),
            default_folder: contribution.default_folder.clone(),
            default_folder_open: contribution.default_folder_open.clone(),
        }
    }

    /// The theme's key for an entry: a folder or file name match, the longest extension, then
    /// the defaults.
    pub fn icon_key(&self, name: &str, is_dir: bool, expanded: bool) -> Option<&str> {
        let name = name.rsplit(['/', '\\']).next().unwrap_or(name).to_lowercase();
        if is_dir {
            return expanded
                .then(|| self.expanded_folders.get(&name))
                .flatten()
                .or_else(|| self.folders.get(&name))
                .or(if expanded { self.default_folder_open.as_ref() } else { None })
                .or(self.default_folder.as_ref())
                .map(String::as_str);
        }
        if let Some(key) = self.filenames.get(&name) {
            return Some(key);
        }
        extension_candidates(&name)
            .iter()
            .find_map(|candidate| self.file_extensions.get(candidate))
            .or(self.default_file.as_ref())
            .map(String::as_str)
    }

    /// The icon for an entry, with the light-theme variant on light themes when there is one.
    pub fn icon(&self, name: &str, is_dir: bool, expanded: bool, dark: bool) -> Option<ImageSource> {
        let key = self.icon_key(name, is_dir, expanded)?;
        let light = (!dark).then(|| self.light.get(key)).flatten();
        light.or_else(|| self.dark.get(key)).cloned()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn embedded(source: Option<ImageSource>) -> String {
        match source {
            Some(ImageSource::Resource(Resource::Embedded(path))) => path.to_string(),
            _ => String::new(),
        }
    }

    #[test]
    fn pierre_complete_matches_the_file_tree() {
        let complete = IconTheme::bundled();
        assert_eq!(complete.icon_key("main.rs", false, false), Some("lang-rust"));
        assert_eq!(complete.icon_key("App.TSX", false, false), Some("react"));
        assert_eq!(complete.icon_key("package.json", false, false), Some("npm"));
        assert_eq!(complete.icon_key("archive.tar.gz", false, false), Some("file-zip-duo"));
        assert_eq!(complete.icon_key(".envrc", false, false), Some("file-duo"));
        assert_eq!(complete.icon_key("src", true, true), Some("folder-open-duo"));
        assert_eq!(embedded(complete.icon("main.rs", false, false, true)), "file-icons/lang-rust-color.svg");
        assert_eq!(embedded(complete.icon("main.rs", false, false, false)), "file-icons/lang-rust-color-light.svg");
    }

    #[test]
    fn every_pierre_icon_has_an_asset() {
        let assets = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets");
        let theme = IconTheme::bundled();
        for source in theme.dark.values().chain(theme.light.values()) {
            let ImageSource::Resource(Resource::Embedded(path)) = source else { panic!("an icon that is not built in") };
            assert!(assets.join(path.as_ref()).is_file(), "{path}");
        }
    }
}
