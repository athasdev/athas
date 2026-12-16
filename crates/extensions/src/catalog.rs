//! The published Athas registry and the local fixture for tests and snapshots.

use std::{collections::BTreeMap, sync::Arc};

use anyhow::{Context as _, Result};
use serde::Deserialize;

use crate::manifest::ExtensionManifest;

/// Where Athas publishes extensions (`src/config/services.json`, `extensionsCdnBaseUrl`).
pub const CDN_BASE_URL: &str = "https://athas.dev/extensions";

const MONOCHROME_ICONS: &str = include_str!("../../../assets/extensions/monochrome-icons.txt");

/// What an extension adds, as the extension manager groups it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
/// The order is the order the catalog reads in: the tabs, the sections of the first page and
/// the sort of the entries themselves all follow it (`Ord` is the declaration order). What a
/// person comes to the catalog for is at the top; the long tails -- a language per language, a
/// theme per taste -- are at the end, where they are searched for rather than browsed.
pub enum ExtensionKind {
    Sandbox,
    Agent,
    Mcp,
    Integration,
    Skill,
    Language,
    Theme,
    IconTheme,
}

impl ExtensionKind {
    pub const ALL: [ExtensionKind; 8] = [
        ExtensionKind::Sandbox,
        ExtensionKind::Agent,
        ExtensionKind::Mcp,
        ExtensionKind::Integration,
        ExtensionKind::Skill,
        ExtensionKind::Language,
        ExtensionKind::Theme,
        ExtensionKind::IconTheme,
    ];

    /// The id `extensionsActiveTab` stores.
    pub fn id(self) -> &'static str {
        match self {
            ExtensionKind::Language => "language",
            ExtensionKind::Theme => "theme",
            ExtensionKind::IconTheme => "icon-theme",
            ExtensionKind::Integration => "integration",
            ExtensionKind::Mcp => "mcp",
            ExtensionKind::Skill => "skill",
            ExtensionKind::Agent => "agent",
            ExtensionKind::Sandbox => "sandbox",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            ExtensionKind::Language => "Languages",
            ExtensionKind::Theme => "Themes",
            ExtensionKind::IconTheme => "Icons",
            ExtensionKind::Integration => "Apps",
            ExtensionKind::Mcp => "MCP",
            ExtensionKind::Skill => "Skills",
            ExtensionKind::Agent => "Agents",
            ExtensionKind::Sandbox => "Sandboxes",
        }
    }

    pub fn from_id(id: &str) -> Option<Self> {
        let id = if id == "ai" { "agent" } else { id };
        Self::ALL.into_iter().find(|kind| kind.id() == id)
    }

    /// The kind of an extension, from the first thing it contributes.
    pub fn of(manifest: &ExtensionManifest) -> Self {
        use crate::manifest::Category;
        if manifest.sandbox_providers().next().is_some() {
            ExtensionKind::Sandbox
        } else if manifest.agents().next().is_some() {
            ExtensionKind::Agent
        } else if manifest.languages().next().is_some() {
            ExtensionKind::Language
        } else if manifest.themes().next().is_some() {
            ExtensionKind::Theme
        } else if manifest.icon_themes().next().is_some() {
            ExtensionKind::IconTheme
        } else if manifest.ai_providers().next().is_some() {
            ExtensionKind::Agent
        } else if manifest.mcp_servers().next().is_some() {
            ExtensionKind::Mcp
        } else if manifest.skills().next().is_some() {
            ExtensionKind::Skill
        } else {
            match manifest.categories.first() {
                Some(Category::Theme) => ExtensionKind::Theme,
                Some(Category::IconTheme) => ExtensionKind::IconTheme,
                Some(Category::Language | Category::Linter | Category::Formatter) => ExtensionKind::Language,
                Some(Category::Agent | Category::Ai) => ExtensionKind::Agent,
                Some(Category::Skill) => ExtensionKind::Skill,
                Some(Category::Sandbox) => ExtensionKind::Sandbox,
                _ => ExtensionKind::Integration,
            }
        }
    }
}

/// Where an extension's icon comes from.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ExtensionIcon {
    /// An SVG built into the app (`extensions/icons/<id>.svg`).
    Embedded { path: String, monochrome: bool },
    /// An icon on the CDN, for extensions this build does not know.
    Remote(String),
}

impl ExtensionIcon {
    pub fn artwork(&self) -> (gpui::SharedString, bool) {
        match self {
            Self::Embedded { path, monochrome } => (path.clone().into(), *monochrome),
            Self::Remote(url) => (url.clone().into(), false),
        }
    }

    pub fn render(&self, size: gpui::Pixels, foreground: gpui::Hsla) -> gpui::AnyElement {
        use gpui::{IntoElement, Styled};
        let (source, monochrome) = self.artwork();
        if monochrome {
            gpui::svg().path(source).size(size).text_color(foreground).into_any_element()
        } else {
            gpui::img(source).size(size).into_any_element()
        }
    }
}

#[derive(Clone, Debug)]
pub struct CatalogEntry {
    /// The extension's folder on the CDN (`language/rust`).
    pub path: String,
    pub manifest: Arc<ExtensionManifest>,
    pub icon: Option<ExtensionIcon>,
    pub kind: ExtensionKind,
}

#[derive(Clone, Debug, Default)]
pub struct Catalog {
    entries: Vec<CatalogEntry>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct BundledFile {
    extensions: Vec<BundledEntry>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct BundledEntry {
    path: String,
    manifest: serde_json::Value,
    icon: Option<String>,
    #[serde(default)]
    monochrome_icon: bool,
}

pub struct NativeAgent {
    pub extension: &'static str,
    pub id: &'static str,
    pub name: &'static str,
    pub binary: &'static str,
    pub guide: &'static str,
}

pub const NATIVE_AGENTS: &[NativeAgent] = if cfg!(target_family = "wasm") {
    &[]
} else {
    &[
        NativeAgent {
            extension: "athas.agent.codex-acp",
            id: "codex",
            name: "Codex",
            binary: "codex",
            guide: "https://developers.openai.com/codex/cli/",
        },
        NativeAgent {
            extension: "athas.agent.claude-acp",
            id: "claude-acp",
            name: "Claude Code",
            binary: "claude",
            guide: "https://code.claude.com/docs/en/setup",
        },
        NativeAgent {
            extension: "athas.agent.antigravity",
            id: "antigravity-acp",
            name: "Google Antigravity",
            binary: "agy",
            guide: "https://antigravity.google/docs/getting-started/?tab=cli",
        },
    ]
};

impl CatalogEntry {
    pub fn native_agent(&self) -> Option<&'static NativeAgent> {
        NATIVE_AGENTS.iter().find(|native| {
            self.manifest.id == native.extension && self.manifest.agents().any(|agent| agent.binary_name == native.binary && agent.id == native.id)
        })
    }
}

impl Catalog {
    pub fn with_native_integrations(self) -> Self {
        let mut entries = self.entries;
        let bundled = Self::bundled();
        // Compiled providers must be discoverable in forks and offline, without a CDN update.
        for entry in bundled.entries().iter().filter(|entry| entry.kind == ExtensionKind::Sandbox) {
            if !entries.iter().any(|existing| existing.manifest.id == entry.manifest.id) {
                entries.push(entry.clone());
            }
        }
        for native in NATIVE_AGENTS {
            let mut entry = bundled.get(native.extension).expect("bundled native agent").clone();
            let manifest = Arc::make_mut(&mut entry.manifest);
            manifest.name = native.name.into();
            manifest.display_name = native.name.into();
            manifest.publisher = "Athas".into();
            manifest.repository = None;
            manifest.description = format!(
                "Runs {} directly using the {} CLI installed on this computer. Sign in from your terminal before starting a chat.",
                native.name, native.binary
            );
            let agent = &mut manifest.agents[0];
            agent.name = native.name.into();
            agent.id = native.id.into();
            agent.description = Some(manifest.description.clone());
            agent.binary_name = native.binary.into();
            agent.args.clear();
            agent.args_by_platform.clear();
            agent.env_vars.clear();
            agent.install = None;
            if let Some(existing) = entries.iter_mut().find(|e| e.manifest.id == native.extension) {
                *existing = entry;
            } else {
                entries.push(entry);
            }
        }
        Self::from_entries(entries)
    }

    pub fn bundled() -> Self {
        Self::from_bundled_json(include_str!("../../../extensions/catalog.json")).expect("valid bundled extension catalog")
    }

    #[cfg(any(test, feature = "marketplace-preview"))]
    pub(crate) fn with_marketplace_preview(mut self) -> Self {
        for entry in Self::bundled().entries {
            if matches!(entry.kind, ExtensionKind::Agent | ExtensionKind::Skill) && self.get(&entry.manifest.id).is_none() {
                self.entries.push(entry);
            }
        }
        self
    }

    pub fn fixture() -> Self {
        Self::bundled()
    }

    fn from_bundled_json(json: &str) -> Result<Self> {
        let file: BundledFile = serde_json::from_str(json)?;
        let mut entries = Vec::new();
        for entry in file.extensions {
            let manifest: ExtensionManifest = serde_json::from_value(entry.manifest)
                .with_context(|| format!("extension {}", entry.path))?;
            manifest.validate()?;
            let icon = entry.icon.map(|path| ExtensionIcon::Embedded { path, monochrome: entry.monochrome_icon });
            entries.push(CatalogEntry { path: entry.path, kind: ExtensionKind::of(&manifest), manifest: Arc::new(manifest), icon });
        }
        Ok(Self { entries })
    }

    pub fn from_cdn_json(json: &str, base_url: &str) -> Result<Self> {
        let manifests: BTreeMap<String, serde_json::Value> = serde_json::from_str(json)?;
        let mut entries = Vec::new();
        let mut listed = std::collections::HashSet::new();
        for (path, value) in manifests {
            if value["id"].as_str().is_some_and(|id| id == "athas.ai.v0" || RETIRED.iter().any(|prefix| id.starts_with(prefix))) {
                continue;
            }
            let manifest: ExtensionManifest = serde_json::from_value(value).with_context(|| format!("invalid manifest at {path}"))?;
            manifest.validate()?;
            anyhow::ensure!(listed.insert(manifest.id.clone()), "duplicate extension {}", manifest.id);
            let icon = manifest.icon.as_deref().filter(|icon| !icon.is_empty()).unwrap_or("icon.svg");
            let artwork = format!("extensions/icons/{}.svg", manifest.id);
            let icon = if MONOCHROME_ICONS.lines().any(|asset| asset == artwork) {
                ExtensionIcon::Embedded { path: artwork, monochrome: true }
            } else if icon.contains("://") {
                ExtensionIcon::Remote(icon.to_string())
            } else {
                ExtensionIcon::Remote(format!("{}/{path}/{}", base_url.trim_end_matches('/'), icon.trim_start_matches("./")))
            };
            entries.push(CatalogEntry { path, kind: ExtensionKind::of(&manifest), manifest: Arc::new(manifest), icon: Some(icon) });
        }
        anyhow::ensure!(!entries.is_empty(), "the Athas registry returned no integrations");
        Ok(Self { entries })
    }

    /// Keeps only the extensions that can be installed on `platform`: one that downloads a
    /// package needs a package built for it.
    pub fn for_platform(mut self, platform: &str) -> Self {
        self.entries.retain(|entry| !entry.manifest.has_package() || entry.manifest.package_for(platform).is_some());
        self
    }

    pub fn from_entries(entries: Vec<CatalogEntry>) -> Self {
        Self { entries }
    }

    pub fn entries(&self) -> &[CatalogEntry] {
        &self.entries
    }

    pub fn get(&self, id: &str) -> Option<&CatalogEntry> {
        self.entries.iter().find(|entry| entry.manifest.id == id)
    }
}

/// Kinds of extension this build no longer has a use for, which the registry may still list:
/// the database providers went with the database viewer.
const RETIRED: &[&str] = &["athas.database."];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[cfg(not(target_family = "wasm"))]
    fn native_agents_survive_offline_start_and_replace_cached_adapters() {
        for catalog in [Catalog::default(), Catalog::bundled()] {
            let catalog = catalog.with_native_integrations().with_native_integrations();
            for id in ["athas.sandbox.tuist-linux", "athas.sandbox.tuist-macos"] {
                assert!(catalog.get(id).is_some());
                assert_eq!(catalog.entries().iter().filter(|entry| entry.manifest.id == id).count(), 1);
            }
            for native in NATIVE_AGENTS {
                let entry = catalog.get(native.extension).unwrap();
                let agent = entry.manifest.agents().next().unwrap();
                assert_eq!(agent.id, native.id);
                assert_eq!(agent.binary_name, native.binary);
                assert!(agent.install.is_none() && agent.args_by_platform.is_empty());
                assert_eq!(catalog.entries().iter().filter(|e| e.manifest.id == native.extension).count(), 1);
                assert!(!entry.manifest.description.contains("ACP"));
            }
        }
        assert!(Catalog::bundled().get("athas.agent.codex-acp").unwrap().manifest.agents[0].install.is_some());
    }

    #[test]
    fn legacy_ai_tab_opens_agents() {
        assert_eq!(ExtensionKind::from_id("ai"), Some(ExtensionKind::Agent));
    }

    #[test]
    fn preview_adds_unpublished_agents_and_skills_without_replacing_live_versions() {
        let mut live = Catalog::fixture().get("athas.agent.codex-acp").unwrap().clone();
        Arc::make_mut(&mut live.manifest).version = "9.0.0".into();
        let preview = Catalog::from_entries(vec![live]).with_marketplace_preview();
        assert_eq!(preview.get("athas.agent.codex-acp").unwrap().manifest.version, "9.0.0");
        assert!(preview.get("athas.skill.test-plan").is_some());
        assert!(preview.get("athas.agent.cline").is_some());
        assert!(preview.get("athas.rust").is_none());
    }

    #[test]
    fn every_official_manifest_parses() {
        let catalog = Catalog::fixture();
        let count = |kind| catalog.entries().iter().filter(|entry| entry.kind == kind).count();
        assert_eq!(count(ExtensionKind::Language), 47);
        assert_eq!(count(ExtensionKind::Mcp), 21);
        assert!(count(ExtensionKind::Agent) >= 25);
        assert!(count(ExtensionKind::Skill) >= 30);
        assert_eq!(count(ExtensionKind::IconTheme), 2);
        assert_eq!(count(ExtensionKind::Theme), 7);
        assert_eq!(count(ExtensionKind::Integration), 2);
        assert_eq!(count(ExtensionKind::Sandbox), 6);
        assert!(catalog.entries().iter().all(|entry| entry.icon.is_some()));
        let theme = catalog.get("athas.theme.vercel").unwrap();
        assert_eq!(theme.path, "theme/vercel");
        assert!(theme.manifest.package_for("darwin-arm64").is_some());
    }

    /// Every theme a theme extension carries loads: the registry reads the same file the
    /// extension hands it on install. The source folders are what is checked, so a theme that
    /// has not been through the catalog generator yet is caught too.
    #[test]
    fn every_official_theme_loads() {
        let official = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../extensions/official");
        let Ok(folders) = std::fs::read_dir(&official) else { return };
        let mut themes = 0;
        for folder in folders.flatten() {
            let path = folder.path().join("extension.json");
            let Ok(json) = std::fs::read_to_string(&path) else { continue };
            let manifest = ExtensionManifest::from_json(&json).unwrap_or_else(|error| panic!("{}: {error:#}", path.display()));
            let Some(file) = manifest.theme_file_json() else { continue };
            let mut registry = theme::ThemeRegistry::default();
            registry
                .load_json(&file, theme::ThemeOptions::default())
                .unwrap_or_else(|error| panic!("{}: {error:#}", path.display()));
            themes += registry.themes().len();
        }
        assert_eq!(themes, 14, "the themes of the official theme extensions");
    }

    /// The source manifests, not the generated copy.
    #[test]
    fn every_official_manifest_matches_the_schema_on_disk() {
        let official = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../extensions/official");
        let Ok(folders) = std::fs::read_dir(&official) else { return };
        let mut count = 0;
        for folder in folders.flatten() {
            let path = folder.path().join("extension.json");
            let Ok(json) = std::fs::read_to_string(&path) else { continue };
            ExtensionManifest::from_json(&json).unwrap_or_else(|error| panic!("{}: {error:#}", path.display()));
            count += 1;
        }
        assert_eq!(count, Catalog::fixture().entries().len());
    }

    /// `extensions/catalog.json` is generated from `extensions/official/`; nothing stops
    /// a hand edit, and nothing used to notice when the generator was not run. It went six
    /// extensions and one manifest change stale that way. Run
    /// `python3 scripts/generate_extensions_catalog.py` when this fails.
    #[test]
    fn the_bundled_catalog_matches_the_manifests() {
        let official = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../extensions/official");
        let Ok(folders) = std::fs::read_dir(&official) else { return };
        let catalog = Catalog::fixture();
        let mut seen = 0;
        for folder in folders.flatten() {
            let path = folder.path().join("extension.json");
            let Ok(json) = std::fs::read_to_string(&path) else { continue };
            let mut source = ExtensionManifest::from_json(&json).unwrap_or_else(|error| panic!("{}: {error:#}", path.display()));
            for skill in source.skills.iter_mut().chain(&mut source.contributes.skills) {
                skill.content = Some(std::fs::read_to_string(folder.path().join(&skill.path)).unwrap());
            }
            let entry = catalog.get(&source.id).unwrap_or_else(|| panic!("{} is not in extensions/catalog.json", source.id));
            // Both sides through the same parse, so a field one of them leaves to its default
            // does not read as a difference.
            let mut bundled = serde_json::to_value(entry.manifest.as_ref()).expect("the manifest serialises");
            let mut source = serde_json::to_value(&source).expect("the manifest serialises");
            for side in [&mut bundled, &mut source] {
                let object = side.as_object_mut().expect("an object");
                // The generator adds where the package comes from, and drops the icon themes'
                // tables: those arrive with the installed package.
                object.remove("installation");
                object.remove("icons");
            }
            assert_eq!(bundled, source, "{} is stale in the bundled catalog", entry.manifest.id);
            seen += 1;
        }
        assert_eq!(seen, catalog.entries().len(), "the catalog holds extensions no manifest does");
    }

    #[test]
    fn invalid_snapshots_are_rejected() {
        for json in ["{}", "not json", r#"{"broken":{"id":"x"}}"#] {
            assert!(Catalog::from_cdn_json(json, CDN_BASE_URL).is_err());
        }
    }

    #[test]
    fn published_monochrome_icons_follow_the_theme() {
        let fixture = Catalog::fixture();
        let entry = fixture.get("athas.agent.claude-acp").unwrap();
        let body = serde_json::json!({ (entry.path.clone()): entry.manifest.as_ref() });
        let catalog = Catalog::from_cdn_json(&body.to_string(), CDN_BASE_URL).unwrap();
        assert_eq!(catalog.entries()[0].icon, entry.icon);
        assert!(matches!(entry.icon, Some(ExtensionIcon::Embedded { monochrome: true, .. })));
    }

    #[test]
    fn reads_the_cdn_catalog() {
        let bundled = Catalog::fixture();
        let rust = &bundled.get("athas.rust").unwrap().manifest;
        let mut new = serde_json::to_value(rust.as_ref()).unwrap();
        new["id"] = "athas.newlang".into();
        let json = serde_json::json!({
            "rust": rust.as_ref(),
            "newlang": new,
            "ai/v0": {"id":"athas.ai.v0"},
        });
        let catalog = Catalog::from_cdn_json(&json.to_string(), "https://cdn.test/ext/").unwrap();
        assert_eq!(catalog.entries().len(), 2);
        assert!(matches!(catalog.get("athas.rust").unwrap().icon, Some(ExtensionIcon::Remote(_))));
        assert_eq!(
            catalog.get("athas.newlang").unwrap().icon,
            Some(ExtensionIcon::Remote("https://cdn.test/ext/newlang/icon.svg".into()))
        );
    }

    #[test]
    fn leaves_out_retired_and_uninstallable_extensions() {
        let bundled = Catalog::fixture();
        let rust = &bundled.get("athas.rust").unwrap().manifest;
        let mut sqlite = serde_json::to_value(rust.as_ref()).unwrap();
        sqlite["id"] = "athas.database.sqlite".into();
        let mut mac_only = serde_json::to_value(rust.as_ref()).unwrap();
        mac_only["id"] = "athas.mac-only".into();
        mac_only["installation"] = serde_json::json!({"platformArch": {"darwin-arm64": {"downloadUrl": "https://cdn.test/a.tar.gz", "size": 1, "checksum": "0".repeat(64)}}});
        let json = serde_json::json!({ "rust": rust.as_ref(), "database/sqlite": sqlite, "mac-only": mac_only });
        let catalog = Catalog::from_cdn_json(&json.to_string(), "https://cdn.test/ext/").unwrap();
        assert!(catalog.get("athas.database.sqlite").is_none());
        assert!(catalog.clone().for_platform("darwin-arm64").get("athas.mac-only").is_some());
        let linux = catalog.for_platform("linux-x64");
        assert!(linux.get("athas.mac-only").is_none());
        assert!(linux.get("athas.rust").is_some());
    }

    #[test]
    fn omitted_entries_stay_unlisted() {
        let fixture = Catalog::fixture();
        let rust = &fixture.get("athas.rust").unwrap().manifest;
        let catalog = Catalog::from_cdn_json(&serde_json::json!({ "rust": rust.as_ref() }).to_string(), CDN_BASE_URL).unwrap();
        assert_eq!(catalog.entries().len(), 1);
        assert!(catalog.get("athas.mcp.github").is_none());
    }
}
