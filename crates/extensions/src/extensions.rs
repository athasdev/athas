//! Athas extensions: the catalog of official extensions, what is installed and enabled, the
//! installer, and what enabled extensions contribute (themes, icon themes, languages with
//! their tools, MCP servers, agents and skills).
//!
//! Everything lives in the [`Extensions`] global; observe it to redraw when something is
//! installed, removed, enabled or disabled.

pub mod catalog;
mod registry;
mod custom_themes;
pub mod icon_theme;
#[cfg(not(target_family = "wasm"))]
pub mod installer;
pub mod languages;
pub mod local_models;
pub mod manifest;
pub mod sandboxes;
pub mod skills;
pub mod store;
pub mod tools;

use std::{
    collections::{HashMap, HashSet},
    path::{Path, PathBuf},
    sync::Arc,
};

use anyhow::{Result, anyhow};
#[cfg(not(target_family = "wasm"))]
use gpui::AppContext as _;
use gpui::{App, BorrowAppContext as _, Global, ImageSource, SharedString, Task};
use theme::{ActiveTheme, Appearance, GlobalTheme, GlobalThemeRegistry, ThemeRegistry};

pub use custom_themes::*;
pub use catalog::{CDN_BASE_URL, Catalog, CatalogEntry, ExtensionIcon, ExtensionKind};
pub use icon_theme::{DEFAULT_ICON_THEME, IconTheme};
pub use languages::{LanguageDefinition, LanguageTools};
pub use manifest::{
    AgentContribution, ExtensionManifest, McpServerConfig, McpServerContribution,
    SkillContribution, ToolDescriptor, split_npm_spec,
};
use store::InstalledStore;
pub use tools::{ToolKind, ToolState, ToolStatuses};

/// Where the catalog in use came from.
#[derive(Clone, Debug, PartialEq)]
pub enum CatalogSource {
    Fixture,
    Empty,
    Cached,
    Loading,
    Remote,
    Failed(SharedString),
}

/// An install, update or uninstall in progress.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Operation {
    /// The fraction done, 0 to 1.
    Installing(f32),
    Uninstalling,
}

/// An extension's state, as the extension manager shows it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ExtensionStatus {
    pub installed: bool,
    pub enabled: bool,
    pub installed_version: Option<String>,
    pub update_version: Option<String>,
    pub operation: Option<Operation>,
    pub error: Option<SharedString>,
    /// Why the enterprise policy blocks installing it.
    pub blocked: bool,
    /// An agent found on the machine rather than installed here: nothing of it is ours to remove.
    pub external: bool,
    /// An agent whose build has no published checksum ([`AgentInstall::unverified`]).
    pub unverified: bool,
    pub unavailable: Option<SharedString>,
}

impl ExtensionStatus {
    pub fn can_update(&self) -> bool {
        self.update_version.is_some() && !self.blocked && self.unavailable.is_none()
    }

    pub fn can_update_in_batch(&self) -> bool {
        self.can_update() && !self.external && !self.unverified && self.operation.is_none()
    }
}

pub struct Extensions {
    revision: u64,
    catalog: Catalog,
    source: CatalogSource,
    /// Tests and snapshots use the local fixture when no URL is configured.
    cdn_base_url: Option<String>,
    store: InstalledStore,
    /// Manifests of installed extensions, read from their folders.
    installed: HashMap<String, Arc<ExtensionManifest>>,
    operations: HashMap<String, Operation>,
    errors: HashMap<String, SharedString>,
    icon_themes: Vec<Arc<IconTheme>>,
    /// The icon theme a picker is previewing, drawn instead of the chosen one.
    previewed_icon_theme: Option<String>,
    languages: Arc<[LanguageDefinition]>,
    /// Where language tools install (`<data dir>/tools`); `None` installs none (tests, snapshots).
    tool_data_dir: Option<PathBuf>,
    /// The tools of language extensions, by extension id.
    tools: HashMap<String, ToolStatuses>,
    /// Extensions whose missing tools were installed on demand this session.
    #[cfg_attr(target_family = "wasm", allow(dead_code))]
    tool_repairs: HashSet<String>,
    /// Counts tool installs that finished, so language servers can be looked for again.
    tools_generation: u64,
    /// Installed agents without an extension in the current registry.
    local_agents: Vec<CatalogEntry>,
    /// Models downloaded from Hugging Face rather than from the catalog, listed like its own.
    local_models: Vec<CatalogEntry>,
}

impl Global for Extensions {}

/// What the agent host knows of an agent's program.
#[derive(Clone, Debug, Default)]
pub struct AgentInstall {
    pub check_notice: Option<String>,
    pub needs_repair: bool,
    pub rollback_version: Option<String>,
    pub installed: bool,
    /// Found on the machine rather than installed by this app, which does not remove it.
    pub external: bool,
    /// Its build arrives without a published checksum: the first install is taken on trust,
    /// and pinned, so the surface installing it asks before it starts.
    pub unverified: bool,
    pub unavailable: Option<SharedString>,
    pub version: Option<String>,
    pub update_version: Option<String>,
    pub operation: Option<Operation>,
    pub error: Option<SharedString>,
}

#[derive(Clone, Debug)]
pub struct HostedAgent {
    pub id: String,
    pub name: String,
    pub description: Option<String>,
    pub version: Option<String>,
}

impl HostedAgent {
    /// The entry the catalog lists it as. `None` for an id that cannot be an extension id.
    fn entry(self) -> Option<CatalogEntry> {
        let extension_id = format!("{AGENT_ID_PREFIX}{}", self.id);
        let manifest: ExtensionManifest = serde_json::from_value(serde_json::json!({
            "$schema": manifest::SCHEMA_URL,
            "id": extension_id,
            "name": self.id,
            "displayName": self.name,
            "description": self.description.clone().unwrap_or_else(|| "Locally installed coding agent".into()),
            "version": self.version.unwrap_or_else(|| "0.0.0".into()),
            "publisher": "Local",
            "categories": ["Agent"],
            "agents": [{ "id": self.id, "name": self.name, "binaryName": self.id, "description": self.description }],
        }))
        .ok()?;
        Some(CatalogEntry { path: format!("agent/{}", self.id), manifest: Arc::new(manifest), icon: None, kind: ExtensionKind::Agent })
    }
}

/// What a stand-in agent entry's extension id starts with, so it cannot collide with a real one.
pub const AGENT_ID_PREFIX: &str = "acp.";

/// The one place that knows whether an agent is installed: the host that runs agents. An agent
/// extension keeps no install record of its own, so the two cannot disagree; it asks here.
pub struct AgentHost {
    pub rollback: std::rc::Rc<dyn Fn(&str, &str, &mut App)>,
    pub dismiss_error: std::rc::Rc<dyn Fn(&str, &mut App)>,
    pub sign_in: std::rc::Rc<dyn Fn(&str, &mut App)>,
    pub refresh: std::rc::Rc<dyn Fn(&mut App)>,
    pub status: std::rc::Rc<dyn Fn(&str, &App) -> AgentInstall>,
    pub install: std::rc::Rc<dyn Fn(&str, &mut App)>,
    pub uninstall: std::rc::Rc<dyn Fn(&str, &mut App)>,
}

impl Global for AgentHost {}

pub fn set_agent_host(host: AgentHost, cx: &mut App) {
    cx.set_global(host);
}

/// Keep locally installed agents visible even after removal from the registry.
pub fn set_local_agents(agents: Vec<HostedAgent>, cx: &mut App) {
    if cx.has_global::<Extensions>() {
        cx.update_global::<Extensions, _>(|extensions, _| extensions.set_local_agents(agents));
    }
}

/// The models on this machine that no catalog entry lists (downloaded from Hugging Face), so the
/// Integrations page lists them with the rest: installed, with their own page.
pub fn set_local_model_entries(entries: Vec<CatalogEntry>, cx: &mut App) {
    if cx.has_global::<Extensions>() {
        cx.update_global::<Extensions, _>(|extensions, _| extensions.local_models = entries);
    }
}

/// Tells the extension views an agent's install state changed, so they draw it again.
pub fn agent_host_changed(cx: &mut App) {
    if cx.has_global::<Extensions>() {
        cx.update_global::<Extensions, _>(|_, _| {});
    }
}

impl Extensions {
    fn new(dir: Option<PathBuf>, cdn_base_url: Option<String>) -> Self {
        let (catalog, source) = match &cdn_base_url {
            None => (Catalog::fixture(), CatalogSource::Fixture),
            Some(url) => match registry::Registry::new(url.clone(), dir.as_deref()).cached() {
                Some(catalog) => (catalog, CatalogSource::Cached),
                None => (Catalog::default(), CatalogSource::Empty),
            },
        };
        let mut extensions = Self {
            catalog: catalog.with_native_agents(),
            revision: 0,
            source,
            cdn_base_url,
            store: InstalledStore::load(dir),
            installed: HashMap::new(),
            operations: HashMap::new(),
            errors: HashMap::new(),
            icon_themes: Vec::new(),
            previewed_icon_theme: None,
            languages: Arc::from([]),
            tool_data_dir: None,
            tools: HashMap::new(),
            tool_repairs: HashSet::new(),
            tools_generation: 0,
            local_agents: Vec::new(),
            local_models: Vec::new(),
        };
        extensions.read_installed_manifests();
        extensions.rebuild();
        extensions
    }

    fn read_installed_manifests(&mut self) {
        self.installed.clear();
        let ids: Vec<String> = self.store.records().map(|(id, _)| id.clone()).collect();
        for id in ids {
            if let Some(manifest) = self.read_installed_manifest(&id) {
                self.installed.insert(id, Arc::new(manifest));
            }
        }
    }

    #[cfg(not(target_family = "wasm"))]
    fn read_installed_manifest(&self, id: &str) -> Option<ExtensionManifest> {
        let dir = self.store.dir()?;
        match installer::read_installed_manifest(dir, id) {
            Ok(manifest) => Some(manifest),
            Err(error) => {
                eprintln!("extensions: {id}: {error:#}");
                None
            }
        }
    }

    #[cfg(target_family = "wasm")]
    fn read_installed_manifest(&self, _: &str) -> Option<ExtensionManifest> {
        None
    }

    /// The manifest that applies: the installed one, otherwise the catalog's.
    fn manifest(&self, id: &str) -> Option<Arc<ExtensionManifest>> {
        self.installed.get(id).cloned().or_else(|| self.catalog.get(id).map(|entry| entry.manifest.clone()))
    }

    /// The extensions whose contributions are on: installed and enabled.
    fn active_manifests(&self) -> impl Iterator<Item = (&str, Arc<ExtensionManifest>)> {
        self.store
            .records()
            .filter(|(_, record)| record.enabled)
            .filter_map(|(id, _)| Some((id.as_str(), self.manifest(id)?)))
    }

    /// Recomputes what the extensions contribute after a change.
    fn rebuild(&mut self) {
        let mut icon_themes: Vec<Arc<IconTheme>> = IconTheme::bundled().into_iter().map(Arc::new).collect();
        for (id, manifest) in self.active_manifests() {
            let folder = self.store.dir().map(|dir| dir.join(id));
            for contribution in manifest.icon_themes() {
                let root = match &folder {
                    Some(folder) => icon_theme::IconRoot::Folder(folder),
                    None => icon_theme::IconRoot::Embedded,
                };
                icon_themes.push(Arc::new(IconTheme::from_contribution(id, contribution, root, false)));
            }
        }
        self.icon_themes = icon_themes;

        // Languages are known before their tools are installed, so every catalog language maps
        // files unless the user turned its extension off.
        let mut languages = Vec::new();
        for entry in self.catalog.entries() {
            let id = &entry.manifest.id;
            if self.store.is_installed(id) && !self.store.is_enabled(id) {
                continue;
            }
            let manifest = self.manifest(id).unwrap_or_else(|| entry.manifest.clone());
            languages.extend(LanguageDefinition::from_manifest(&manifest));
        }
        for (id, manifest) in self.active_manifests() {
            if self.catalog.get(id).is_none() {
                languages.extend(LanguageDefinition::from_manifest(&manifest));
            }
        }
        self.languages = languages.into();
    }

    pub fn catalog(&self) -> &Catalog {
        &self.catalog
    }

    pub fn catalog_revision(&self) -> u64 {
        self.revision
    }

    pub fn catalog_source(&self) -> &CatalogSource {
        &self.source
    }

    /// Where the catalog and extension assets are read from, when online.
    pub fn cdn_base_url(&self) -> Option<&str> {
        self.cdn_base_url.as_deref()
    }

    /// Whether the catalog can be loaded from the CDN.
    pub fn is_online(&self) -> bool {
        self.cdn_base_url.is_some()
    }

    /// Catalog entries and installed extensions the catalog no longer lists.
    pub fn entries(&self) -> Vec<CatalogEntry> {
        let mut entries = self.catalog.entries().to_vec();
        for (id, manifest) in &self.installed {
            if self.catalog.get(id).is_none() {
                entries.push(CatalogEntry {
                    path: id.clone(),
                    kind: ExtensionKind::of(manifest),
                    manifest: manifest.clone(),
                    icon: None,
                });
            }
        }
        // The local models ship with the app, so they list offline and before the registry
        // carries them; a registry entry with the same id replaces the bundled one.
        for entry in Catalog::bundled_models() {
            if !entries.iter().any(|listed| listed.manifest.id == entry.manifest.id) {
                entries.push(entry.clone());
            }
        }
        entries.extend(self.local_models.iter().filter(|model| !entries.iter().any(|entry| entry.manifest.id == model.manifest.id)).cloned().collect::<Vec<_>>());
        // Local agents, minus any an extension already contributes under the same id:
        // that extension's own entry is the richer one, and it installs the same agent.
        entries.extend(
            self.local_agents
                .iter()
                .filter(|entry| entry.manifest.agents().next().is_some_and(|agent| self.contributed_agent(&agent.id).is_none()))
                .cloned(),
        );
        entries
    }

    pub fn entry(&self, id: &str) -> Option<CatalogEntry> {
        self.entries().into_iter().find(|entry| entry.manifest.id == id)
    }

    /// The language extension a file needs that is not installed yet, as its id and display
    /// name (`getExtensionForFile` without `isInstalled`).
    pub fn extension_needing_install(&self, path: &Path) -> Option<(String, String)> {
        let language = languages::language_for_path(&self.languages, path)?;
        let entry = self.catalog.get(&language.extension_id)?;
        if entry.kind != ExtensionKind::Language || self.store.is_installed(&entry.manifest.id) {
            return None;
        }
        Some((entry.manifest.id.clone(), entry.manifest.display_name.clone()))
    }

    /// The agent an extension contributes, when a host answers for its install state. A
    /// registry agent that no extension contributes answers here too, through the entry
    /// [`set_local_agents`] made for it.
    fn hosted_agent(&self, id: &str, cx: &App) -> Option<String> {
        cx.try_global::<AgentHost>()?;
        let manifest = self
            .catalog
            .get(id)
            .map(|entry| &entry.manifest)
            .or_else(|| self.local_agents.iter().find(|entry| entry.manifest.id == id).map(|entry| &entry.manifest))?;
        manifest.agents().next().map(|agent| agent.id.clone())
    }

    /// The extension contributing the agent `agent_id`, if one does.
    fn contributed_agent(&self, agent_id: &str) -> Option<&CatalogEntry> {
        self.catalog.entries().iter().find(|entry| entry.manifest.agents().any(|agent| agent.id == agent_id))
    }

    /// Replaces the agents the host offers beyond the extension catalog. The entries stand in
    /// for extensions that do not exist, so the catalog page lists and installs them as it does
    /// the rest; everything about their install still goes through [`AgentHost`].
    pub fn set_local_agents(&mut self, agents: Vec<HostedAgent>) {
        self.local_agents = agents.into_iter().filter_map(|agent| agent.entry()).collect();
    }

    pub fn status(&self, id: &str, settings: &settings::Settings, cx: &App) -> ExtensionStatus {
        if let Some(agent) = self.hosted_agent(id, cx) {
            let install = (cx.global::<AgentHost>().status)(&agent, cx);
            return ExtensionStatus {
                installed: install.installed,
                enabled: install.installed,
                installed_version: install.version,
                update_version: install.update_version,
                operation: install.operation,
                error: install.error,
                blocked: !allowed_by_policy(id, settings),
                external: install.external,
                unverified: install.unverified,
                unavailable: install.unavailable,
            };
        }
        if let Some(entry) = self
            .catalog
            .get(id)
            .or_else(|| Catalog::bundled_models().iter().find(|entry| entry.manifest.id == id))
            .or_else(|| self.local_models.iter().find(|entry| entry.manifest.id == id))
            && entry.kind == ExtensionKind::Model
        {
            let mut status = local_models::LocalModels::get(cx).map(|models| models.status(&entry.manifest)).unwrap_or_else(|| local_models::LocalModels::default().status(&entry.manifest));
            status.blocked = !allowed_by_policy(id, settings);
            return status;
        }
        let record = self.store.get(id);
        let available = self.catalog.get(id).map(|entry| entry.manifest.version.as_str());
        ExtensionStatus {
            installed: record.is_some(),
            enabled: record.is_some_and(|record| record.enabled),
            installed_version: record.map(|record| record.version.clone()),
            update_version: record
                .zip(available)
                .filter(|(record, available)| manifest::is_newer(available, &record.version))
                .map(|(_, available)| available.to_owned()),
            operation: self.operations.get(id).copied(),
            error: self.errors.get(id).cloned(),
            blocked: !allowed_by_policy(id, settings),
            external: false,
            unverified: false,
            unavailable: None,
        }
    }

    pub fn installed_count(&self, cx: &App) -> usize {
        let hosted = cx.try_global::<AgentHost>();
        // Over everything the page lists, local agents included.
        let listed = self.entries();
        let agents = listed
            .iter()
            .filter_map(|entry| entry.manifest.agents().next())
            .filter(|agent| hosted.is_some_and(|host| (host.status)(&agent.id, cx).installed))
            .count();
        let models = local_models::LocalModels::get(cx).map_or(0, |models| {
            listed.iter().filter(|entry| entry.kind == ExtensionKind::Model && models.status(&entry.manifest).installed).count()
        });
        self.store.records().filter(|(id, _)| self.hosted_agent(id, cx).is_none()).count() + agents + models
    }

    pub fn icon_themes(&self) -> &[Arc<IconTheme>] {
        &self.icon_themes
    }

    pub fn icon_theme(&self, id: &str) -> Option<&Arc<IconTheme>> {
        self.icon_themes.iter().find(|theme| theme.id == id)
    }

    pub fn languages(&self) -> Arc<[LanguageDefinition]> {
        self.languages.clone()
    }

    /// The theme files of enabled theme extensions, for `ThemeRegistry::load_json`.
    pub fn theme_files(&self) -> Vec<String> {
        self.active_manifests().filter_map(|(_, manifest)| manifest.theme_file_json()).collect()
    }

    /// Every colour theme the catalog offers that is not installed yet, each with the extension
    /// that carries it. A theme extension keeps its colours in its manifest, so Settings can
    /// show the theme as itself -- a swatch of its own colours -- before anything is downloaded,
    /// and install it when it is picked.
    pub fn catalog_themes(&self, settings: &settings::Settings, cx: &App) -> Vec<(String, std::sync::Arc<theme::Theme>)> {
        let options = theme::options(None, cx);
        self.catalog
            .entries()
            .iter()
            .filter(|entry| entry.kind == ExtensionKind::Theme)
            .filter(|entry| !self.status(&entry.manifest.id, settings, cx).installed)
            .flat_map(|entry| {
                let mut registry = theme::ThemeRegistry::default();
                let file = entry.manifest.theme_file_json()?;
                registry.load_json(&file, options).ok()?;
                let id = entry.manifest.id.clone();
                Some(registry.themes().iter().map(move |theme| (id.clone(), theme.clone())).collect::<Vec<_>>())
            })
            .flatten()
            .collect()
    }

    /// Every file icon theme the catalog offers that is not installed yet, each with the
    /// extension that carries it. As with the colour themes, the icons are in the manifest --
    /// inline SVG -- so the picker can draw the theme's own icons before anything is downloaded.
    pub fn catalog_icon_themes(&self, settings: &settings::Settings, cx: &App) -> Vec<(String, Arc<IconTheme>)> {
        self.catalog
            .entries()
            .iter()
            .filter(|entry| entry.kind == ExtensionKind::IconTheme)
            .filter(|entry| !self.status(&entry.manifest.id, settings, cx).installed)
            .flat_map(|entry| {
                let id = entry.manifest.id.clone();
                entry
                    .manifest
                    .icon_themes()
                    .map(|contribution| {
                        (id.clone(), Arc::new(IconTheme::from_contribution(&id, contribution, icon_theme::IconRoot::Embedded, false)))
                    })
                    .collect::<Vec<_>>()
            })
            .collect()
    }

    /// The MCP servers of enabled extensions, with the extension each comes from.
    pub fn mcp_servers(&self) -> Vec<(String, McpServerContribution)> {
        self.active_manifests()
            .flat_map(|(id, manifest)| manifest.mcp_servers().map(|server| (id.to_string(), server.clone())).collect::<Vec<_>>())
            .collect()
    }

    /// Every MCP server the catalog offers, installed or not.
    pub fn catalog_mcp_servers(&self) -> Vec<(String, McpServerContribution)> {
        self.catalog
            .entries()
            .iter()
            .flat_map(|entry| entry.manifest.mcp_servers().map(|server| (entry.manifest.id.clone(), server.clone())).collect::<Vec<_>>())
            .collect()
    }

    /// The sandbox providers of enabled extensions, with the extension each comes from.
    pub fn sandbox_providers(&self) -> Vec<(String, manifest::SandboxProviderContribution)> {
        self.active_manifests()
            .flat_map(|(id, manifest)| manifest.sandbox_providers().map(|provider| (id.to_string(), provider.clone())).collect::<Vec<_>>())
            .collect()
    }

    pub fn agents(&self) -> Vec<(String, AgentContribution)> {
        self.active_manifests()
            .flat_map(|(id, manifest)| manifest.agents().map(|agent| (id.to_string(), agent.clone())).collect::<Vec<_>>())
            .collect()
    }

    /// Every agent the catalog offers; the agent host decides which it can run.
    pub fn catalog_agents(&self) -> Vec<(String, AgentContribution)> {
        self.catalog
            .entries()
            .iter()
            .flat_map(|entry| entry.manifest.agents().map(|agent| (entry.manifest.id.clone(), agent.clone())).collect::<Vec<_>>())
            .collect()
    }

    /// Enabled skills, with the folder their Markdown is in when the extension has one.
    pub fn skills(&self) -> Vec<(String, SkillContribution, Option<PathBuf>)> {
        self.active_manifests()
            .flat_map(|(id, manifest)| {
                let folder = self.store.dir().map(|dir| dir.join(id));
                manifest.skills().map(|skill| (id.to_string(), skill.clone(), folder.clone())).collect::<Vec<_>>()
            })
            .collect()
    }

    /// The state of each tool a language extension declares; `None` when it declares none.
    pub fn tool_statuses(&self, id: &str) -> Option<ToolStatuses> {
        let manifest = self.manifest(id)?;
        if ToolKind::ALL.iter().all(|kind| kind.descriptor(&manifest).is_none()) {
            return None;
        }
        Some(self.tools.get(id).cloned().unwrap_or_else(|| ToolStatuses::declared(&manifest, ToolState::Unknown)))
    }

    /// Language extensions whose tools were checked or installed, with their states.
    pub fn tracked_tools(&self) -> impl Iterator<Item = (&str, &ToolStatuses)> {
        self.tools.iter().map(|(id, statuses)| (id.as_str(), statuses))
    }

    /// Goes up each time tools finish installing.
    pub fn tools_generation(&self) -> u64 {
        self.tools_generation
    }

    pub fn tool_data_dir(&self) -> Option<&Path> {
        self.tool_data_dir.as_deref()
    }

    /// The enabled extension whose language server is `server` (a name in `servers.json`).
    pub fn extension_for_server(&self, server: &str) -> Option<String> {
        self.active_manifests()
            .find(|(_, manifest)| manifest.capabilities.lsp.as_ref().is_some_and(|lsp| lsp.name == server))
            .map(|(id, _)| id.to_string())
    }

    /// Enabled installed extensions with a `main` script, with their folders: the UI extension
    /// host starts these.
    pub fn ui_entrypoints(&self) -> Vec<(Arc<ExtensionManifest>, PathBuf)> {
        let Some(dir) = self.store.dir() else { return Vec::new() };
        self.active_manifests()
            .filter(|(id, manifest)| manifest.main.is_some() && self.installed.contains_key(*id))
            .map(|(id, manifest)| (manifest, dir.join(id)))
            .collect()
    }

    /// The folder of an installed extension.
    pub fn extension_dir(&self, id: &str) -> Option<PathBuf> {
        self.store.is_installed(id).then(|| self.store.dir().map(|dir| dir.join(id))).flatten()
    }
}

/// The folder extensions install into: `<data dir>/dev.athas.gpui/extensions`.
#[cfg(not(target_family = "wasm"))]
pub fn default_dir() -> Option<PathBuf> {
    dirs::data_dir().map(|dir| dir.join(paths::APP_ID).join("extensions"))
}

/// Sets up extensions with the default folder and CDN.
pub fn init(cx: &mut App) {
    #[cfg(not(target_family = "wasm"))]
    let dir = default_dir();
    #[cfg(target_family = "wasm")]
    let dir = None;
    init_with(cx, dir, Some(CDN_BASE_URL));
    #[cfg(not(target_family = "wasm"))]
    {
        set_tool_data_dir(tooling::default_data_dir(), cx);
        set_custom_themes_path(default_custom_themes_path(), cx);
    }
}

/// Sets up extensions installed in `dir` (in memory without one), from the CDN at
/// `cdn_base_url` (tests and snapshots use a fixture without one).
pub fn init_with(cx: &mut App, dir: Option<PathBuf>, cdn_base_url: Option<&str>) {
    cx.set_global(Extensions::new(dir, cdn_base_url.map(str::to_string)));
    refresh_themes(cx);
    let installed = installed_versions(get(cx));
    telemetry::record_extension_registry_sync(cx, &installed);
}

/// Sets the folder language tools install into: `tools/` and `runtimes/` inside it. `init`
/// uses the app's data folder.
pub fn set_tool_data_dir(dir: Option<PathBuf>, cx: &mut App) {
    cx.update_global::<Extensions, _>(|extensions, _| {
        extensions.tool_data_dir = dir;
        extensions.tools.clear();
    });
}

pub fn get(cx: &App) -> &Extensions {
    cx.global::<Extensions>()
}

/// Whether the enterprise policy lets the user install `id`: a managed install that requires
/// the allowlist only allows the ids on it.
pub fn allowed_by_policy(id: &str, settings: &settings::Settings) -> bool {
    if !(settings.enterprise_managed_mode && settings.enterprise_require_extension_allowlist) {
        return true;
    }
    let id = id.trim().to_lowercase();
    settings.enterprise_allowed_extension_ids.iter().any(|allowed| allowed.trim().to_lowercase() == id)
}

/// Installed extensions with their versions, for telemetry.
fn installed_versions(extensions: &Extensions) -> Vec<(String, Option<String>)> {
    let mut installed: Vec<(String, Option<String>)> =
        extensions.installed.iter().map(|(id, manifest)| (id.clone(), Some(manifest.version.clone()))).collect();
    installed.sort();
    installed
}

pub fn refresh_catalog(cx: &mut App) -> Task<()> {
    let extensions = get(cx);
    let Some(base_url) = extensions.cdn_base_url.clone() else { return Task::ready(()) };
    if extensions.source == CatalogSource::Loading {
        return Task::ready(());
    }
    let registry = registry::Registry::new(base_url, extensions.store.dir());
    cx.update_global::<Extensions, _>(|extensions, _| extensions.source = CatalogSource::Loading);
    #[cfg(not(target_family = "wasm"))]
    let fetch = cx.background_spawn(async move { registry.fetch() });
    cx.spawn(async move |cx| {
        #[cfg(not(target_family = "wasm"))]
        let result = fetch.await;
        #[cfg(target_family = "wasm")]
        let result = registry.fetch().await;
        let loaded = result.is_ok();
        cx.update_global::<Extensions, _>(|extensions, _| match result {
            Ok(catalog) => {
                extensions.catalog = catalog.with_native_agents();
                extensions.revision += 1;
                extensions.source = CatalogSource::Remote;
                extensions.rebuild();
            }
            Err(error) => extensions.source = CatalogSource::Failed(format!("{error:#}").into()),
        });
        if loaded {
            cx.update(|cx| {
                if !cx.has_global::<settings::SettingsStore>() {
                    return;
                }
                let extensions = get(cx);
                let settings = settings::get(cx);
                let installed = installed_versions(extensions);
                let updates: Vec<String> = installed.iter().map(|(id, _)| id.clone()).filter(|id| extensions.status(id, settings, cx).can_update_in_batch()).collect();
                telemetry::record_extension_update_check(cx, &installed, &updates);
            });
        }
    })
}

/// Installs `id`, or updates it to the catalog's version. Packages download with progress;
/// data-only extensions install at once.
#[cfg(not(target_family = "wasm"))]
pub fn install(id: &str, cx: &mut App) -> Task<Result<()>> {
    let id = id.to_string();
    let extensions = get(cx);
    if !allowed_by_policy(&id, settings::get(cx)) {
        let error = anyhow!("Installing {id} is blocked: it is not on your organization's extension allowlist.");
        cx.update_global::<Extensions, _>(|extensions, _| {
            extensions.errors.insert(id.clone(), error.to_string().into());
        });
        return Task::ready(Err(error));
    }
    if let Some(agent) = extensions.hosted_agent(&id, cx) {
        let install = cx.global::<AgentHost>().install.clone();
        install(&agent, cx);
        return Task::ready(Ok(()));
    }
    if extensions.operations.contains_key(&id) {
        return Task::ready(Ok(()));
    }
    let Some(entry) = extensions.catalog.get(&id).cloned() else {
        return Task::ready(Err(anyhow!("{id} is not in the extension catalog")));
    };
    let dir = extensions.store.dir().map(Path::to_path_buf);
    let was_installed = extensions.store.is_installed(&id);
    cx.update_global::<Extensions, _>(|extensions, _| {
        extensions.operations.insert(id.clone(), Operation::Installing(0.));
        extensions.errors.remove(&id);
    });

    let (progress_tx, mut progress_rx) = futures::channel::mpsc::unbounded::<f32>();
    let base_url = get(cx).cdn_base_url.clone();
    let manifest = entry.manifest.clone();
    let task_id = id.clone();
    let work = cx.background_spawn(async move {
        let package = if manifest.has_package() {
            Some(manifest.package_for(&installer::platform()).ok_or_else(|| {
                anyhow!("{} has no package for {}", manifest.display_name, installer::platform())
            })?)
        } else {
            None
        };
        match (&dir, package) {
            (Some(dir), Some(package)) => installer::install_package(dir, &task_id, &package, &mut |stage| {
                let _ = progress_tx.unbounded_send(stage.fraction());
            }),
            (Some(dir), None) => {
                let mut manifest = manifest.as_ref().clone();
                installer::resolve_skill_files(&mut manifest, base_url.as_deref(), &entry.path)?;
                installer::install_manifest(dir, &manifest)?;
                Ok(manifest)
            }
            // Without a folder (tests, the web build) the catalog's manifest is all there is.
            (None, _) => Ok(manifest.as_ref().clone()),
        }
    });
    cx.spawn(async move |cx| {
        use futures::StreamExt as _;
        while let Some(fraction) = progress_rx.next().await {
            let id = id.clone();
            cx.update_global::<Extensions, _>(move |extensions, _| {
                extensions.operations.insert(id, Operation::Installing(fraction));
            });
        }
        let mut result = work.await;
        // A language extension installs its tools; without its language server it is not installed.
        if let Ok(manifest) = &result
            && tools::config_set(manifest).is_some()
            && cx.update(|cx| get(cx).tool_data_dir.is_some())
        {
            let manifest = Arc::new(manifest.clone());
            let task = cx.update(|cx| install_tools_for(&id, manifest, cx));
            if let Some(ToolState::Failed(message)) = task.await.lsp {
                result = Err(anyhow!("{message}"));
            }
        }
        let outcome = cx.update(|cx| {
            let outcome = cx.update_global::<Extensions, _>(|extensions, _| {
                extensions.operations.remove(&id);
                let manifest = result?;
                extensions.store.insert(&id, &manifest.version)?;
                let version = manifest.version.clone();
                extensions.installed.insert(id.clone(), Arc::new(manifest));
                extensions.rebuild();
                Ok(version)
            });
            if let Ok(version) = &outcome {
                let lifecycle = if was_installed { telemetry::ExtensionLifecycle::Update } else { telemetry::ExtensionLifecycle::Install };
                telemetry::record_extension_lifecycle(cx, lifecycle, &id, Some(version));
            }
            let outcome = outcome.map(|_| ());
            if let Err(error) = &outcome {
                let message: SharedString = format!("{error:#}").into();
                cx.update_global::<Extensions, _>(|extensions, _| {
                    extensions.errors.insert(id.clone(), message);
                });
            }
            refresh_themes(cx);
            outcome
        });
        outcome
    })
}

/// Removes `id` and its files; a theme or icon theme in use falls back to the default.
#[cfg(not(target_family = "wasm"))]
pub fn uninstall(id: &str, cx: &mut App) -> Task<Result<()>> {
    let id = id.to_string();
    if let Some(agent) = get(cx).hosted_agent(&id, cx) {
        let uninstall = cx.global::<AgentHost>().uninstall.clone();
        uninstall(&agent, cx);
    }
    let extensions = get(cx);
    // An agent extension has a record only from a version that kept one; it goes with the agent.
    if !extensions.store.is_installed(&id) || extensions.operations.contains_key(&id) {
        return Task::ready(Ok(()));
    }
    let dir = extensions.store.dir().map(Path::to_path_buf);
    let manifest = extensions.manifest(&id);
    cx.update_global::<Extensions, _>(|extensions, _| {
        extensions.operations.insert(id.clone(), Operation::Uninstalling);
        extensions.errors.remove(&id);
    });
    let task_id = id.clone();
    let work = cx.background_spawn(async move {
        match dir {
            Some(dir) => installer::uninstall(&dir, &task_id),
            None => Ok(()),
        }
    });
    cx.spawn(async move |cx| {
        let result = work.await;
        cx.update(|cx| {
            let outcome = cx.update_global::<Extensions, _>(|extensions, _| {
                extensions.operations.remove(&id);
                result?;
                extensions.store.remove(&id)?;
                extensions.installed.remove(&id);
                extensions.rebuild();
                Ok(())
            });
            match &outcome {
                Ok(()) => {
                    telemetry::record_extension_lifecycle(cx, telemetry::ExtensionLifecycle::Uninstall, &id, manifest.as_ref().map(|manifest| manifest.version.as_str()));
                    if let Some(manifest) = manifest {
                        fall_back_from(&manifest, cx);
                    }
                }
                Err(error) => {
                    let message: SharedString = format!("{error:#}").into();
                    cx.update_global::<Extensions, _>(|extensions, _| {
                        extensions.errors.insert(id.clone(), message);
                    });
                }
            }
            refresh_themes(cx);
            outcome
        })
    })
}

/// Turns an installed extension's contributions on or off.
pub fn set_enabled(id: &str, enabled: bool, cx: &mut App) -> Result<()> {
    let manifest = get(cx).manifest(id);
    cx.update_global::<Extensions, _>(|extensions, _| -> Result<()> {
        extensions.store.set_enabled(id, enabled)?;
        extensions.rebuild();
        Ok(())
    })?;
    if !enabled && let Some(manifest) = manifest {
        fall_back_from(&manifest, cx);
    }
    refresh_themes(cx);
    Ok(())
}

/// Checks which of a language extension's tools are installed (on PATH, in known toolchain
/// folders, or under the tools folder).
#[cfg(not(target_family = "wasm"))]
pub fn refresh_tool_status(id: &str, cx: &mut App) -> Task<()> {
    let extensions = get(cx);
    let Some(manifest) = extensions.manifest(id) else { return Task::ready(()) };
    let Some(set) = tools::config_set(&manifest) else { return Task::ready(()) };
    if extensions.tools.get(id).is_some_and(ToolStatuses::is_installing) {
        return Task::ready(());
    }
    let data_dir = extensions.tool_data_dir.clone();
    let language = primary_language(&manifest);
    let check = cx.background_spawn(async move {
        match data_dir {
            Some(dir) => tools::statuses_of(&tooling::language_tool_status(&dir, &language, Some(set))),
            None => ToolStatuses::declared(&manifest, ToolState::NotInstalled),
        }
    });
    let id = id.to_string();
    cx.spawn(async move |cx| {
        let statuses = check.await;
        cx.update_global::<Extensions, _>(|extensions, _| {
            if !extensions.tools.get(&id).is_some_and(ToolStatuses::is_installing) {
                extensions.tools.insert(id, statuses);
            }
        });
    })
}

/// Installs (or reinstalls) every tool a language extension declares, one after another, with
/// download progress. Each failure is kept in the tool's state instead of stopping the rest.
#[cfg(not(target_family = "wasm"))]
pub fn install_tools(id: &str, cx: &mut App) -> Task<ToolStatuses> {
    let Some(manifest) = get(cx).manifest(id) else { return Task::ready(ToolStatuses::default()) };
    install_tools_for(id, manifest, cx)
}

/// Installs a language extension's tools once a session, when its language server turned out
/// to be missing (the old app's language server repair).
#[cfg(not(target_family = "wasm"))]
pub fn repair_tools(id: &str, cx: &mut App) -> Option<Task<ToolStatuses>> {
    let extensions = get(cx);
    if extensions.tool_data_dir.is_none() || extensions.tool_repairs.contains(id) || !extensions.store.is_enabled(id) {
        return None;
    }
    cx.update_global::<Extensions, _>(|extensions, _| extensions.tool_repairs.insert(id.to_string()));
    Some(install_tools(id, cx))
}

#[cfg(not(target_family = "wasm"))]
fn install_tools_for(id: &str, manifest: Arc<ExtensionManifest>, cx: &mut App) -> Task<ToolStatuses> {
    let extensions = get(cx);
    let Some(set) = tools::config_set(&manifest) else { return Task::ready(ToolStatuses::default()) };
    if extensions.tools.get(id).is_some_and(ToolStatuses::is_installing) {
        return Task::ready(extensions.tools[id].clone());
    }
    let Some(data_dir) = extensions.tool_data_dir.clone() else {
        return Task::ready(ToolStatuses::declared(&manifest, ToolState::Failed("No folder to install tools into".into())));
    };
    let language = primary_language(&manifest);
    let id = id.to_string();
    let mut statuses = extensions.tools.get(&id).cloned().unwrap_or_else(|| ToolStatuses::declared(&manifest, ToolState::Unknown));
    for kind in ToolKind::ALL {
        if kind.descriptor(&manifest).is_some() {
            statuses.set(kind, ToolState::Installing(0.));
        }
    }
    cx.update_global::<Extensions, _>(|extensions, _| extensions.tools.insert(id.clone(), statuses.clone()));
    cx.spawn(async move |cx| {
        use futures::StreamExt as _;
        let set_state = |kind: ToolKind, state: ToolState, cx: &mut gpui::AsyncApp| {
            let id = id.clone();
            cx.update_global::<Extensions, _>(move |extensions, _| {
                if let Some(statuses) = extensions.tools.get_mut(&id) {
                    statuses.set(kind, state);
                }
            });
        };
        let mut installed_any = false;
        for kind in ToolKind::ALL {
            if kind.descriptor(&manifest).is_none() {
                continue;
            }
            let (progress_tx, mut progress_rx) = futures::channel::mpsc::unbounded::<f32>();
            let install = tooling::spawn({
                let (data_dir, language, set) = (data_dir.clone(), language.clone(), set.clone());
                async move {
                    let sink = move |fraction| {
                        let _ = progress_tx.unbounded_send(fraction);
                    };
                    tooling::with_progress(sink, tooling::install_tool(&data_dir, &language, kind.id(), Some(set))).await
                }
            });
            while let Some(fraction) = progress_rx.next().await {
                set_state(kind, ToolState::Installing(fraction), cx);
            }
            let state = match install.await {
                Ok(status) => tools::state_of(&status),
                Err(error) => ToolState::Failed(error.into()),
            };
            installed_any |= state == ToolState::Installed;
            statuses.set(kind, state.clone());
            set_state(kind, state, cx);
        }
        if installed_any {
            cx.update_global::<Extensions, _>(|extensions, _| extensions.tools_generation += 1);
        }
        statuses
    })
}

#[cfg(not(target_family = "wasm"))]
fn primary_language(manifest: &ExtensionManifest) -> String {
    manifest.languages().next().map_or_else(|| manifest.id.clone(), |language| language.id.clone())
}

pub fn schedule_update_checks(cx: &mut App) {
    refresh_catalog(cx).detach();
    cx.spawn(async move |cx| {
        loop {
            cx.background_executor().timer(std::time::Duration::from_secs(6 * 60 * 60)).await;
            cx.update(refresh_catalog).await;
        }
    })
    .detach();
}

pub fn dismiss_error(id: &str, cx: &mut App) {
    if let Some(agent) = get(cx).hosted_agent(id, cx) {
        let dismiss = cx.global::<AgentHost>().dismiss_error.clone();
        dismiss(&agent, cx);
    }
    cx.update_global::<Extensions, _>(|extensions, _| {
        extensions.errors.remove(id);
    });
}

/// When the theme or icon theme in use goes away, the defaults take over.
fn fall_back_from(manifest: &ExtensionManifest, cx: &mut App) {
    let current = settings::get(cx);
    let defaults = settings::Settings::default();
    let theme_gone = manifest.themes().any(|theme| theme.id == current.theme);
    let icon_theme_gone = manifest.icon_themes().any(|theme| theme.id == current.icon_theme);
    if theme_gone || icon_theme_gone {
        settings::update(cx, |settings| {
            if theme_gone {
                settings.theme = defaults.theme.clone();
            }
            if icon_theme_gone {
                settings.icon_theme = defaults.icon_theme.clone();
            }
        });
    }
}

/// Builds the theme registry with the built-in themes and those of enabled extensions, and
/// picks `id` (or the Athas theme of `appearance`). Use it in place of `theme::init`.
pub fn init_theme(cx: &mut App, id: Option<&str>, appearance: Appearance, system_accent: bool) {
    let accent = system_accent.then(|| theme::macos_default_accent(appearance));
    let options = theme::options(accent, cx);
    let mut registry = ThemeRegistry::builtin(options);
    if let Some(extensions) = cx.try_global::<Extensions>() {
        for file in extensions.theme_files() {
            if let Err(error) = registry.load_json(&file, options) {
                eprintln!("extensions: a theme did not load: {error:#}");
            }
        }
    }
    registry.load_custom(custom_themes(cx), options);
    let fallback = match appearance {
        Appearance::Dark => "athas-dark",
        Appearance::Light => "athas-light",
    };
    let theme = id
        .and_then(|id| registry.get(id))
        .or_else(|| registry.get(fallback))
        .expect("the Athas theme is built in");
    theme::activate(theme, cx);
    cx.set_global(GlobalThemeRegistry(Arc::new(registry)));
}

/// Rebuilds the theme registry after extensions change, keeping the theme in use (or the
/// theme the settings name, once its extension is installed).
fn refresh_themes(cx: &mut App) {
    if !cx.has_global::<GlobalTheme>() {
        return;
    }
    let current = cx.theme().clone();
    let settings = settings::get(cx);
    let wanted = if settings.sync_system_theme {
        match current.appearance {
            Appearance::Dark => settings.auto_theme_dark.clone(),
            Appearance::Light => settings.auto_theme_light.clone(),
        }
    } else {
        settings.theme.clone()
    };
    let accent = settings.system_accent_color && cfg!(target_os = "macos");
    init_theme(cx, Some(&wanted), current.appearance, accent);
    cx.refresh_windows();
}

/// Picks the icon theme the file tree draws with.
pub fn set_icon_theme(id: &str, cx: &mut App) {
    let id = id.to_string();
    settings::update(cx, |settings| settings.icon_theme = id);
    cx.refresh_windows();
}

/// Draws with icon theme `id` until the preview ends (`None`), without saving it.
pub fn preview_icon_theme(id: Option<&str>, cx: &mut App) {
    cx.update_global::<Extensions, _>(|extensions, _| extensions.previewed_icon_theme = id.map(str::to_string));
    cx.refresh_windows();
}

/// The id of the icon theme in use (or being previewed).
pub fn active_icon_theme_id(cx: &App) -> String {
    cx.try_global::<Extensions>()
        .and_then(|extensions| extensions.previewed_icon_theme.clone())
        .or_else(|| cx.try_global::<settings::SettingsStore>().map(|_| settings::get(cx).icon_theme.clone()))
        .unwrap_or_else(|| DEFAULT_ICON_THEME.to_string())
}

/// The icon for a file tree entry from the icon theme in use, on the active theme's
/// appearance. `None` when the theme is not available (its extension was removed); draw the
/// built-in icon then.
pub fn icon_for(name: &str, is_dir: bool, expanded: bool, cx: &App) -> Option<ImageSource> {
    let extensions = cx.try_global::<Extensions>()?;
    let id = active_icon_theme_id(cx);
    let theme = extensions.icon_theme(&id).or_else(|| extensions.icon_theme(DEFAULT_ICON_THEME))?;
    let dark = cx.try_global::<GlobalTheme>().is_none_or(|theme| theme.0.appearance.is_dark());
    theme.icon(name, is_dir, expanded, dark)
}

/// The icon theme's picture for a file or folder, sized for a row. `None` when the theme has
/// none and the caller draws the built-in icon instead.
pub fn entry_icon(name: &str, is_dir: bool, expanded: bool, size: gpui::Pixels, cx: &App) -> Option<gpui::AnyElement> {
    use gpui::{IntoElement as _, Styled as _};
    icon_for(name, is_dir, expanded, cx).map(|source| gpui::img(source).flex_none().size(size).into_any_element())
}

/// [`entry_icon`] for a file.
pub fn file_icon(name: &str, size: gpui::Pixels, cx: &App) -> Option<gpui::AnyElement> {
    entry_icon(name, false, false, size, cx)
}

/// The language a file is in, from the languages extensions define.
pub fn language_for_path(path: &Path, cx: &App) -> Option<LanguageDefinition> {
    let languages = cx.try_global::<Extensions>()?.languages();
    languages::language_for_path(&languages, path).cloned()
}

/// How to run the linter a file's language extension declares (`getLinterForFile`).
#[cfg(not(target_family = "wasm"))]
pub fn linter_for_path(path: &Path, cx: &App) -> Option<LinterPlan> {
    let extensions = cx.try_global::<Extensions>()?;
    let languages = extensions.languages();
    let language = languages::language_for_path(&languages, path)?;
    let descriptor = language.tools.linter.clone()?;
    let manifest = extensions.manifest(&language.extension_id)?;
    Some(LinterPlan {
        language: language.id.clone(),
        data_dir: extensions.tool_data_dir.clone(),
        tools: tools::config_set(&manifest),
        descriptor,
    })
}

#[cfg(not(target_family = "wasm"))]
#[derive(Clone, Debug)]
pub struct LinterPlan {
    language: String,
    data_dir: Option<PathBuf>,
    tools: Option<tooling::LanguageToolConfigSet>,
    descriptor: ToolDescriptor,
}

#[cfg(not(target_family = "wasm"))]
impl LinterPlan {
    /// Lints `content` with the installed linter, or the one on PATH. Blocks: run it in the
    /// background.
    pub fn run(&self, path: &Path, content: &str, workspace: Option<&Path>) -> tooling::LintResponse {
        let installed = self
            .data_dir
            .as_deref()
            .and_then(|dir| tooling::tool_path(dir, &self.language, "linter", self.tools.clone()).ok().flatten());
        let config = tooling::LinterConfig {
            command: installed.unwrap_or_else(|| self.descriptor.name.trim().to_string()),
            args: Some(self.descriptor.args.clone()),
            env: Some(self.descriptor.env.iter().map(|(key, value)| (key.clone(), value.clone())).collect()),
            input_method: None,
            diagnostic_format: None,
            diagnostic_pattern: None,
        };
        tooling::lint_code(&tooling::LintRequest {
            content: content.to_string(),
            language: self.language.clone(),
            linter: "generic".into(),
            linter_config: Some(config),
            file_path: Some(path.to_string_lossy().into_owned()),
            workspace_folder: workspace.map(|folder| folder.to_string_lossy().into_owned()),
        })
    }
}

/// How to run the formatter a file's language extension declares (`getFormatterForFile`).
#[cfg(not(target_family = "wasm"))]
pub fn formatter_for_path(path: &Path, cx: &App) -> Option<FormatterPlan> {
    let extensions = cx.try_global::<Extensions>()?;
    let languages = extensions.languages();
    let language = languages::language_for_path(&languages, path)?;
    let descriptor = language.tools.formatter.clone()?;
    let manifest = extensions.manifest(&language.extension_id)?;
    Some(FormatterPlan {
        language: language.id.clone(),
        data_dir: extensions.tool_data_dir.clone(),
        tools: tools::config_set(&manifest),
        descriptor,
    })
}

#[cfg(not(target_family = "wasm"))]
#[derive(Clone, Debug)]
pub struct FormatterPlan {
    language: String,
    data_dir: Option<PathBuf>,
    tools: Option<tooling::LanguageToolConfigSet>,
    descriptor: ToolDescriptor,
}

#[cfg(not(target_family = "wasm"))]
impl FormatterPlan {
    /// Formats `content` through stdin and stdout with the installed formatter, or the one on
    /// PATH. Blocks: run it in the background.
    pub fn run(&self, path: &Path, content: &str, workspace: Option<&Path>) -> tooling::FormatResponse {
        let installed = self
            .data_dir
            .as_deref()
            .and_then(|dir| tooling::tool_path(dir, &self.language, "formatter", self.tools.clone()).ok().flatten());
        let config = tooling::FormatterConfig {
            command: installed.unwrap_or_else(|| self.descriptor.name.trim().to_string()),
            args: Some(self.descriptor.args.clone()),
            env: Some(self.descriptor.env.iter().map(|(key, value)| (key.clone(), value.clone())).collect()),
            input_method: Some("stdin".into()),
            output_method: Some("stdout".into()),
        };
        let request = tooling::FormatRequest {
            content: content.to_string(),
            language: self.language.clone(),
            formatter: self.descriptor.name.clone(),
            formatter_config: Some(config),
            file_path: Some(path.to_string_lossy().into_owned()),
            workspace_folder: workspace.map(|folder| folder.to_string_lossy().into_owned()),
        };
        tooling::format_code(&request).unwrap_or_else(|error| tooling::FormatResponse {
            formatted_content: content.to_string(),
            success: false,
            error: Some(error),
        })
    }
}

/// The language server, formatter and linter a language's extension declares.
pub fn language_tools(language_id: &str, cx: &App) -> Option<LanguageTools> {
    let languages = cx.try_global::<Extensions>()?.languages();
    languages.iter().find(|language| language.id == language_id).map(|language| language.tools.clone())
}

/// The web build has no disk of its own to install extensions or tools into: the catalog and
/// what ships in the binary are all it shows.
#[cfg(target_family = "wasm")]
mod web {
    use super::*;

    const UNSUPPORTED: &str = "Extensions are installed from the desktop app";

    pub fn install(_: &str, _: &mut App) -> Task<Result<()>> {
        Task::ready(Err(anyhow!(UNSUPPORTED)))
    }

    pub fn uninstall(_: &str, _: &mut App) -> Task<Result<()>> {
        Task::ready(Err(anyhow!(UNSUPPORTED)))
    }

    pub fn refresh_tool_status(_: &str, _: &mut App) -> Task<()> {
        Task::ready(())
    }

    pub fn install_tools(_: &str, _: &mut App) -> Task<ToolStatuses> {
        Task::ready(ToolStatuses::default())
    }

    pub fn repair_tools(_: &str, _: &mut App) -> Option<Task<ToolStatuses>> {
        None
    }
}

#[cfg(target_family = "wasm")]
pub use web::*;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::installer::tests::{package_for, serve, tarball, theme_manifest};
    use gpui::TestAppContext;

    #[test]
    fn batch_updates_only_include_available_builds_that_need_no_confirmation() {
        let mut status = ExtensionStatus { update_version: Some("2.0.0".into()), ..Default::default() };
        assert!(status.can_update_in_batch());
        status.operation = Some(Operation::Installing(0.5));
        assert!(!status.can_update_in_batch());
        status.operation = None;
        status.unverified = true;
        assert!(status.can_update());
        assert!(!status.can_update_in_batch());
        status.unverified = false;
        status.external = true;
        assert!(status.can_update());
        assert!(!status.can_update_in_batch());
        status.external = false;
        status.unavailable = Some("Unsupported".into());
        assert!(!status.can_update_in_batch());
        status.unavailable = None;
        status.blocked = true;
        assert!(!status.can_update());
    }

    fn setup(cx: &mut TestAppContext, dir: Option<PathBuf>) {
        cx.update(|cx| {
            settings::init(cx, settings::Settings::default(), None);
            theme::init(cx, None, Appearance::Dark, false);
            init_with(cx, dir, None);
        });
    }

    #[gpui::test]
    async fn native_published_and_installed_entries_survive_restart(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        setup(cx, Some(dir.path().into()));
        cx.executor().allow_parking();
        let installed = "athas.skill.debugging";
        cx.update(|cx| install(installed, cx)).await.unwrap();
        let fixture = Catalog::fixture();
        let published = fixture.get("athas.skill.code-review").unwrap();
        let body = serde_json::json!({"skills/code-review": published.manifest.as_ref()});
        let base = serve(vec![("/manifests.json", serde_json::to_vec(&body).unwrap())]);
        let restart = |cx: &mut App| init_with(cx, Some(dir.path().into()), Some(&base));
        cx.update(restart);
        cx.update(|cx| {
            assert_eq!(get(cx).catalog_source(), &CatalogSource::Empty);
            assert_eq!(get(cx).entries().len(), 1 + catalog::NATIVE_AGENTS.len() + Catalog::bundled_models().len());
            for native in catalog::NATIVE_AGENTS {
                let entry = get(cx).entry(native.extension).unwrap();
                assert_eq!(entry.manifest.agents[0].binary_name, native.binary);
            }
        });
        cx.update(refresh_catalog).await;
        cx.update(|cx| assert_eq!(get(cx).catalog_source(), &CatalogSource::Remote));
        cx.update(restart);
        cx.update(|cx| {
            let store = get(cx);
            assert_eq!(store.catalog_source(), &CatalogSource::Cached);
            assert_eq!(store.entries().len(), 2 + catalog::NATIVE_AGENTS.len() + Catalog::bundled_models().len());
            for native in catalog::NATIVE_AGENTS {
                let entry = store.catalog.get(native.extension).unwrap();
                assert!(entry.manifest.agents[0].install.is_none());
            }
            assert!(store.catalog.get(&published.manifest.id).is_some());
            assert!(store.catalog.get(installed).is_none());
            assert!(store.installed.contains_key(installed));
        });
    }

    #[gpui::test]
    async fn local_agents_join_the_catalog(cx: &mut TestAppContext) {
        setup(cx, None);
        let contributed = cx.update(|cx| {
            get(cx).entries().iter().filter_map(|entry| entry.manifest.agents().next().map(|agent| agent.id.clone())).collect::<Vec<_>>()
        });
        let known = contributed.first().cloned().expect("the bundled catalog contributes an agent");
        let before = cx.update(|cx| get(cx).entries().len());
        cx.update(|cx| {
            set_local_agents(
                vec![
                    HostedAgent { id: "devin".into(), name: "Devin".into(), description: Some("Devin CLI coding agent".into()), version: Some("1.2.3".into()) },
                    // Already contributed by an extension: that entry stays the only one.
                    HostedAgent { id: known.clone(), name: "Duplicate".into(), description: None, version: None },
                ],
                cx,
            );
        });
        let entries = cx.update(|cx| get(cx).entries());
        assert_eq!(entries.len(), before + 1, "one new entry: the agent no extension contributes");
        let devin = entries.iter().find(|entry| entry.manifest.display_name == "Devin").expect("Devin is in the catalog");
        assert_eq!(devin.kind, ExtensionKind::Agent);
        assert_eq!(devin.manifest.id, format!("{AGENT_ID_PREFIX}devin"));
        assert_eq!(devin.manifest.agents().next().map(|agent| agent.id.as_str()), Some("devin"));
        assert_eq!(entries.iter().filter(|entry| entry.manifest.display_name == "Duplicate").count(), 0);
    }

    /// Puts a theme extension served by a local server into the catalog.
    fn add_theme_package(cx: &mut TestAppContext) {
        let archive = tarball(&[("extension.json", theme_manifest("athas.theme.test").as_bytes())]);
        let base = serve(vec![("/theme.tar.gz", archive.clone())]);
        let mut manifest = ExtensionManifest::from_json(&theme_manifest("athas.theme.test")).unwrap();
        let package = package_for(&base, "/theme.tar.gz", &archive);
        manifest.installation = Some(manifest::Installation {
            download_url: Some(package.download_url),
            size: Some(package.size),
            checksum: Some(package.checksum),
            ..Default::default()
        });
        cx.update(|cx| {
            cx.update_global::<Extensions, _>(|extensions, _| {
                let mut catalog = extensions.catalog.entries().to_vec();
                catalog.push(CatalogEntry { path: "theme/test".into(), kind: ExtensionKind::Theme, manifest: Arc::new(manifest), icon: None });
                extensions.catalog = Catalog::from_entries(catalog);
            })
        });
    }

    #[gpui::test]
    async fn installs_a_theme_and_registers_it(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        setup(cx, Some(dir.path().to_path_buf()));
        add_theme_package(cx);
        assert!(cx.update(|cx| theme::registry(cx).get("test-dark").is_none()));

        cx.executor().allow_parking();
        let task = cx.update(|cx| install("athas.theme.test", cx));
        task.await.unwrap();
        cx.update(|cx| {
            assert!(theme::registry(cx).get("test-dark").is_some());
            assert!(theme::registry(cx).get("athas-dark").is_some());
            let status = get(cx).status("athas.theme.test", settings::get(cx), cx);
            assert!(status.installed && status.enabled && status.operation.is_none());

            settings::update(cx, |settings| {
                settings.theme = "test-dark".into();
                settings.sync_system_theme = false;
            });
            set_enabled("athas.theme.test", false, cx).unwrap();
            assert!(theme::registry(cx).get("test-dark").is_none());
            assert_eq!(settings::get(cx).theme, "athas-dark");

            set_enabled("athas.theme.test", true, cx).unwrap();
            assert!(theme::registry(cx).get("test-dark").is_some());
        });

        // The install survives a restart.
        setup(cx, Some(dir.path().to_path_buf()));
        add_theme_package(cx);
        assert!(cx.update(|cx| theme::registry(cx).get("test-dark").is_some()));

        let task = cx.update(|cx| uninstall("athas.theme.test", cx));
        task.await.unwrap();
        cx.update(|cx| {
            assert!(theme::registry(cx).get("test-dark").is_none());
            assert!(!get(cx).status("athas.theme.test", settings::get(cx), cx).installed);
        });
        assert!(!dir.path().join("athas.theme.test").exists());
    }

    /// A sandbox provider ships no files -- the provider is built into Athas -- so installing it
    /// downloads nothing and writes its manifest straight into the extensions folder. Nothing
    /// has to exist on the CDN for it to install.
    #[gpui::test]
    async fn remote_skill_survives_restart_and_failed_update(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        setup(cx, Some(dir.path().into()));
        cx.executor().allow_parking();
        let id = "test.skill.review";
        let base = serve(vec![("/skills/review/SKILL.md", b"Review this change.".to_vec())]);
        cx.update(|cx| cx.update_global::<Extensions, _>(|extensions, _| {
            let mut entry = extensions.catalog.get("athas.skill.code-review").unwrap().clone();
            let manifest = Arc::make_mut(&mut entry.manifest);
            manifest.id = id.into();
            manifest.contributes.skills[0].content = None;
            entry.path = "skills/review".into();
            extensions.catalog = Catalog::from_entries(vec![entry]);
            extensions.cdn_base_url = Some(base);
        }));
        cx.update(|cx| install(id, cx)).await.unwrap();
        cx.update(|cx| cx.update_global::<Extensions, _>(|extensions, _| {
            let mut entry = extensions.catalog.get(id).unwrap().clone();
            entry.path = "skills/missing".into();
            extensions.catalog = Catalog::from_entries(vec![entry]);
        }));
        assert!(cx.update(|cx| install(id, cx)).await.is_err());
        setup(cx, Some(dir.path().into()));
        cx.update(|cx| {
            assert_eq!(get(cx).skills()[0].1.content.as_deref(), Some("Review this change."));
            set_enabled(id, false, cx).unwrap();
            assert!(get(cx).skills().is_empty());
        });
    }

    #[gpui::test]
    async fn installs_a_provider_that_has_no_package(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        setup(cx, Some(dir.path().to_path_buf()));
        let id = "athas.sandbox.e2b";
        cx.update(|cx| {
            let entry = get(cx).catalog.get(id).expect("the bundled catalog offers it");
            assert_eq!(entry.kind, ExtensionKind::Sandbox);
            assert!(!entry.manifest.has_package());
            assert!(!get(cx).status(id, settings::get(cx), cx).installed);
        });

        cx.executor().allow_parking();
        cx.update(|cx| install(id, cx)).await.unwrap();

        cx.update(|cx| {
            let status = get(cx).status(id, settings::get(cx), cx);
            assert!(status.installed && status.enabled && status.operation.is_none());
            assert_eq!(get(cx).manifest(id).map(|manifest| manifest.sandbox_providers().count()), Some(1));
        });
        assert!(dir.path().join(id).join("extension.json").exists(), "the manifest is kept where the app reads it");

        // It survives a restart, as every other install does.
        setup(cx, Some(dir.path().to_path_buf()));
        assert!(cx.update(|cx| get(cx).status(id, settings::get(cx), cx).installed));
    }

    #[gpui::test]
    async fn an_agent_extension_is_installed_when_its_host_says_so(cx: &mut TestAppContext) {
        use std::{cell::RefCell, rc::Rc};
        let dir = tempfile::tempdir().unwrap();
        setup(cx, Some(dir.path().to_path_buf()));
        let id = "athas.agent.gemini-cli";
        let programs: Rc<RefCell<Vec<String>>> = Rc::default();
        cx.update(|cx| {
            let (status, install, uninstall) = (programs.clone(), programs.clone(), programs.clone());
            set_agent_host(
                AgentHost {
                    dismiss_error: Rc::new(|_, _| {}),
                    sign_in: Rc::new(|_, _| {}),
                    refresh: Rc::new(|_| {}),
                    rollback: Rc::new(|_, _, _| {}),
                    status: Rc::new(move |agent, _| AgentInstall { installed: status.borrow().iter().any(|id| id == agent), ..AgentInstall::default() }),
                    install: Rc::new(move |agent, _| install.borrow_mut().push(agent.to_string())),
                    uninstall: Rc::new(move |agent, _| uninstall.borrow_mut().retain(|id| id != agent)),
                },
                cx,
            );
            assert!(!get(cx).status(id, settings::get(cx), cx).installed);
            assert_eq!(get(cx).installed_count(cx), 0);
        });

        cx.update(|cx| install(id, cx)).await.unwrap();
        cx.update(|cx| {
            assert_eq!(*programs.borrow(), ["gemini-cli"]);
            assert!(get(cx).status(id, settings::get(cx), cx).installed);
            assert_eq!(get(cx).installed_count(cx), 1);
            assert!(!get(cx).store.is_installed(id), "the host keeps the install; the extension keeps no record of it");
        });

        cx.update(|cx| uninstall(id, cx)).await.unwrap();
        cx.update(|cx| {
            assert!(programs.borrow().is_empty());
            assert!(!get(cx).status(id, settings::get(cx), cx).installed);
        });
    }

    #[gpui::test]
    async fn a_bad_checksum_leaves_an_error(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        setup(cx, Some(dir.path().to_path_buf()));
        add_theme_package(cx);
        cx.update(|cx| {
            cx.update_global::<Extensions, _>(|extensions, _| {
                let mut entries = extensions.catalog.entries().to_vec();
                let entry = entries.iter_mut().find(|entry| entry.manifest.id == "athas.theme.test").unwrap();
                let mut manifest = entry.manifest.as_ref().clone();
                manifest.installation.as_mut().unwrap().checksum = Some("0".repeat(64));
                entry.manifest = Arc::new(manifest);
                extensions.catalog = Catalog::from_entries(entries);
            })
        });
        cx.executor().allow_parking();
        let task = cx.update(|cx| install("athas.theme.test", cx));
        assert!(task.await.is_err());
        cx.update(|cx| {
            let status = get(cx).status("athas.theme.test", settings::get(cx), cx);
            assert!(!status.installed);
            assert!(status.error.unwrap().contains("checksum mismatch"));
        });
    }

    #[gpui::test]
    async fn data_only_extensions_and_contributions(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        setup(cx, Some(dir.path().to_path_buf()));
        cx.executor().allow_parking();
        for id in ["athas.mcp.github", "athas.skill.debugging", "athas.agent.claude-acp"] {
            let task = cx.update(|cx| install(id, cx));
            task.await.unwrap();
        }
        cx.update(|cx| {
            let extensions = get(cx);
            assert_eq!(extensions.mcp_servers().len(), 1);
            assert_eq!(extensions.mcp_servers()[0].1.id, "github");
            assert_eq!(extensions.agents()[0].1.id, "claude-acp");
            assert_eq!(extensions.skills()[0].1.path, "SKILL.md");
            let saved = installer::read_installed_manifest(dir.path(), "athas.skill.debugging").unwrap();
            assert_eq!(saved.skills().next().unwrap().content.as_deref(), Some(include_str!("../../../extensions/official/skill-debugging/SKILL.md")));
            assert_eq!(extensions.catalog_mcp_servers().len(), 21);
            assert!(dir.path().join("athas.mcp.github/extension.json").is_file());

            set_enabled("athas.mcp.github", false, cx).unwrap();
            assert!(get(cx).mcp_servers().is_empty());
            assert!(get(cx).status("athas.mcp.github", settings::get(cx), cx).installed);
        });
    }

    /// A language extension whose language server downloads from a local server.
    fn add_language(cx: &mut TestAppContext, lsp_url: &str) {
        let json = format!(
            r##"{{"$schema": "https://athas.dev/schemas/extension.json", "id": "athas.fixture", "name": "fixture",
            "displayName": "Fixture", "description": "A test language", "version": "1.0.0", "publisher": "Athas",
            "categories": ["Language"], "languages": [{{"id": "fixture", "extensions": [".fixture"]}}],
            "capabilities": {{"lsp": {{"name": "athas-fixture-ls", "runtime": "binary", "downloadUrl": "{lsp_url}"}},
            "formatter": {{"name": "athas-fixture-fmt", "runtime": "binary", "downloadUrl": "{lsp_url}.missing"}}}}}}"##
        );
        let manifest = ExtensionManifest::from_json(&json).unwrap();
        cx.update(|cx| {
            cx.update_global::<Extensions, _>(|extensions, _| {
                let mut catalog = extensions.catalog.entries().to_vec();
                catalog.push(CatalogEntry { path: "fixture".into(), kind: ExtensionKind::Language, manifest: Arc::new(manifest), icon: None });
                extensions.catalog = Catalog::from_entries(catalog);
            })
        });
    }

    #[gpui::test]
    async fn installs_language_tools_with_the_extension(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let data = tempfile::tempdir().unwrap();
        setup(cx, Some(dir.path().to_path_buf()));
        cx.update(|cx| set_tool_data_dir(Some(data.path().to_path_buf()), cx));
        let archive = tarball(&[("fixture-ls/bin/athas-fixture-ls", b"#!/bin/sh\n")]);
        let base = serve(vec![("/fixture-ls.tar.gz", archive)]);
        add_language(cx, &format!("{base}/fixture-ls.tar.gz"));
        cx.update(|cx| {
            let statuses = get(cx).tool_statuses("athas.fixture").unwrap();
            assert_eq!(statuses.lsp, Some(ToolState::Unknown));
            assert_eq!(statuses.linter, None);
        });

        cx.executor().allow_parking();
        let task = cx.update(|cx| install("athas.fixture", cx));
        task.await.unwrap();
        cx.update(|cx| {
            let extensions = get(cx);
            assert!(extensions.status("athas.fixture", settings::get(cx), cx).installed);
            let statuses = extensions.tool_statuses("athas.fixture").unwrap();
            assert_eq!(statuses.lsp, Some(ToolState::Installed));
            assert!(matches!(statuses.formatter, Some(ToolState::Failed(_))), "a formatter that fails leaves an issue");
            assert_eq!(statuses.issue().unwrap().0, ToolKind::Formatter);
            assert_eq!(extensions.tools_generation(), 1);
            assert_eq!(extensions.extension_for_server("athas-fixture-ls").as_deref(), Some("athas.fixture"));
        });
        assert!(data.path().join("tools/binary/athas-fixture-ls/fixture-ls/bin/athas-fixture-ls").is_file());

        let task = cx.update(|cx| refresh_tool_status("athas.fixture", cx));
        task.await;
        cx.update(|cx| {
            let statuses = get(cx).tool_statuses("athas.fixture").unwrap();
            assert_eq!(statuses.lsp, Some(ToolState::Installed));
            assert_eq!(statuses.formatter, Some(ToolState::NotInstalled));
            // A repair runs once a session.
            assert!(repair_tools("athas.fixture", cx).is_some());
            assert!(repair_tools("athas.fixture", cx).is_none());
        });
    }

    #[gpui::test]
    async fn a_language_server_that_cannot_install_fails_the_extension(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let data = tempfile::tempdir().unwrap();
        setup(cx, Some(dir.path().to_path_buf()));
        cx.update(|cx| set_tool_data_dir(Some(data.path().to_path_buf()), cx));
        let base = serve(vec![]);
        add_language(cx, &format!("{base}/gone.tar.gz"));
        cx.executor().allow_parking();
        let task = cx.update(|cx| install("athas.fixture", cx));
        assert!(task.await.is_err());
        cx.update(|cx| {
            let status = get(cx).status("athas.fixture", settings::get(cx), cx);
            assert!(!status.installed);
            assert!(status.error.unwrap().contains("404"));
        });
    }

    #[gpui::test]
    fn languages_and_icons(cx: &mut TestAppContext) {
        setup(cx, None);
        cx.update(|cx| {
            assert_eq!(language_for_path(Path::new("main.rs"), cx).unwrap().id, "rust");
            assert_eq!(language_tools("rust", cx).unwrap().lsp.unwrap().name, "rust-analyzer");
            assert!(matches!(
                icon_for("main.rs", false, false, cx),
                Some(ImageSource::Resource(gpui::Resource::Embedded(path))) if path.as_ref() == "file-icons/lang-rust-color.svg"
            ));
            set_icon_theme("pierre-icons-minimal", cx);
            assert!(matches!(
                icon_for("main.rs", false, false, cx),
                Some(ImageSource::Resource(gpui::Resource::Embedded(path))) if path.as_ref() == "file-icons/file-duo.svg"
            ));
            // An icon theme that is gone falls back to the default.
            set_icon_theme("material", cx);
            assert!(icon_for("main.rs", false, false, cx).is_some());
        });
    }

    #[gpui::test]
    fn enterprise_allowlist_blocks_installs(cx: &mut TestAppContext) {
        setup(cx, None);
        let error = cx.update(|cx| {
            settings::update(cx, |settings| {
                settings.enterprise_managed_mode = true;
                settings.enterprise_require_extension_allowlist = true;
                settings.enterprise_allowed_extension_ids = vec!["athas.rust".into()];
            });
            assert!(get(cx).status("athas.mcp.github", settings::get(cx), cx).blocked);
            assert!(!get(cx).status("athas.rust", settings::get(cx), cx).blocked);
            install("athas.mcp.github", cx)
        });
        assert!(futures::FutureExt::now_or_never(error).unwrap().is_err());
    }
}
