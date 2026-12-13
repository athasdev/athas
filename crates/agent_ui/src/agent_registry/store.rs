//! The app's agent catalog with each agent's install state, and the installs and uninstalls in
//! progress. Views observe [`AgentRegistry::global`].

use std::{
    collections::HashMap,
    path::PathBuf,
    sync::Arc,
    time::Duration,
};

use gpui::{App, AppContext as _, Context, Entity, Global, Task};

use super::{CatalogAgent, InstallState, Installs, Tools};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Operation {
    Installing,
    Uninstalling,
}

pub struct AgentRegistry {
    agents: Vec<CatalogAgent>,
    states: HashMap<String, InstallState>,
    tools: Tools,
    operations: HashMap<String, Operation>,
    errors: HashMap<String, String>,
    installs: Option<Arc<Installs>>,
    check_versions: bool,
    loading: Option<Task<()>>,
    version_check: Option<Task<()>>,
}

struct GlobalRegistry(Entity<AgentRegistry>);

impl Global for GlobalRegistry {}

/// Agents a new chat can start with (`useAgentDisplayNames`, installed and set up): Athas Agent,
/// then each installed agent, as (id, name, description).
pub fn new_chat_agents(cx: &mut App) -> Vec<(String, String, String)> {
    let mut agents = vec![(crate::builtin::AGENT_ID.to_string(), crate::builtin::NAME.to_string(), "Runs on your models, with Athas tools".to_string())];
    if crate::codex::is_installed() {
        agents.push((crate::codex::AGENT_ID.into(), crate::codex::NAME.into(), "Uses your local Codex app-server".into()));
    }
    let registry = AgentRegistry::global(cx);
    let registry = registry.read(cx);
    for agent in registry.agents() {
        if registry.state(&agent.id).is_installed() && !agents.iter().any(|(id, ..)| *id == agent.id) {
            agents.push((agent.id.clone(), agent.name.clone(), agent.description.clone().unwrap_or_default()));
        }
    }
    agents
}

impl AgentRegistry {
    /// The app's registry; made (and its catalog loaded) on first use.
    pub fn global(cx: &mut App) -> Entity<Self> {
        if let Some(registry) = cx.try_global::<GlobalRegistry>() {
            return registry.0.clone();
        }
        let offline = std::env::var_os("ATHAS_AGENT_FIXTURE").is_some();
        let registry = cx.new(|cx| Self::new(super::agents_dir(), !offline, cx));
        cx.set_global(GlobalRegistry(registry.clone()));
        Self::host_extensions(&registry, cx);
        registry
    }

    /// Integrations shows and changes an agent's install through this registry, which is the
    /// only place that state is kept.
    fn host_extensions(registry: &Entity<Self>, cx: &mut App) {
        let (status, install, uninstall) = (registry.downgrade(), registry.downgrade(), registry.downgrade());
        let dismiss = registry.downgrade();
        let refresh = registry.downgrade();
        #[cfg(not(target_family = "wasm"))]
        let login = registry.downgrade();
        extensions::set_agent_host(
            extensions::AgentHost {
                dismiss_error: std::rc::Rc::new(move |id, cx| {
                    dismiss.update(cx, |registry, cx| {
                        registry.errors.remove(id);
                        cx.notify();
                    }).ok();
                }),
                sign_in: std::rc::Rc::new(move |id, cx| {
                    #[cfg(not(target_family = "wasm"))]
                    if let Some(native) = super::native::provider(id)
                        && let Err(error) = super::native::login(native, cx)
                    {
                        login.update(cx, |registry, cx| {
                            registry.errors.insert(id.to_owned(), error.to_string());
                            cx.notify();
                        }).ok();
                    }
                    #[cfg(target_family = "wasm")]
                    let _ = (id, cx);
                }),
                refresh: std::rc::Rc::new(move |cx| {
                    refresh.update(cx, |registry, cx| registry.refresh(cx)).ok();
                }),
                status: std::rc::Rc::new(move |id, cx| {
                    let Some(registry) = status.upgrade() else { return extensions::AgentInstall::default() };
                    let registry = registry.read(cx);
                    let state = registry.state(id);
                    let unavailable = match registry.agent(id) {
                        Some(agent) => agent.install_issue(registry.tools(), settings::get(cx)),
                        None => Some("Agent catalog unavailable".into()),
                    };
                    extensions::AgentInstall {
                        unavailable: unavailable.map(Into::into),
                        installed: state.is_installed(),
                        external: matches!(state, InstallState::External(_)),
                        unverified: registry.agent(id).is_some_and(CatalogAgent::unverified_download),
                        update_version: match &state {
                            InstallState::Managed { update, .. } => update.clone(),
                            _ => None,
                        },
                        version: match state {
                            InstallState::Managed { version, .. } => version,
                            _ => None,
                        },
                        operation: registry.operation(id).map(|operation| match operation {
                            Operation::Installing => extensions::Operation::Installing(0.),
                            Operation::Uninstalling => extensions::Operation::Uninstalling,
                        }),
                        error: registry.error(id).map(|error| error.to_string().into()),
                    }
                }),
                install: std::rc::Rc::new(move |id, cx| {
                    install.update(cx, |registry, cx| registry.install(id, cx)).ok();
                }),
                uninstall: std::rc::Rc::new(move |id, cx| {
                    uninstall.update(cx, |registry, cx| registry.uninstall(id, cx)).ok();
                }),
            },
            cx,
        );
        cx.observe(registry, |_, cx| extensions::agent_host_changed(cx)).detach();
    }

    /// Makes `registry` the app's, for headless renders and tests.
    pub fn set_global(registry: Entity<Self>, cx: &mut App) {
        cx.set_global(GlobalRegistry(registry));
    }

    /// Check installed packages for version updates when online.
    pub fn new(dir: Option<PathBuf>, check_versions: bool, cx: &mut Context<Self>) -> Self {
        let mut this = Self {
            agents: Vec::new(),
            states: HashMap::new(),
            tools: Tools::default(),
            operations: HashMap::new(),
            errors: HashMap::new(),
            installs: dir.map(|dir| Arc::new(Installs::new(dir))),
            check_versions,
            loading: None,
            version_check: None,
        };
        if let Some(extensions) = cx.try_global::<extensions::Extensions>() {
            let mut revision = extensions.catalog_revision();
            cx.observe_global::<extensions::Extensions>(move |this: &mut Self, cx| {
                let next = extensions::get(cx).catalog_revision();
                if next != revision {
                    revision = next;
                    this.refresh(cx);
                }
            }).detach();
        }
        this.refresh(cx);
        this
    }

    pub fn agents(&self) -> &[CatalogAgent] {
        &self.agents
    }

    pub fn agent(&self, id: &str) -> Option<&CatalogAgent> {
        self.agents.iter().find(|agent| agent.id == id)
    }

    pub fn state(&self, id: &str) -> InstallState {
        self.states.get(id).cloned().unwrap_or(InstallState::NotInstalled)
    }

    pub fn operation(&self, id: &str) -> Option<Operation> {
        self.operations.get(id).copied()
    }

    pub fn error(&self, id: &str) -> Option<&str> {
        self.errors.get(id).map(String::as_str)
    }

    pub fn tools(&self) -> &Tools {
        &self.tools
    }

    pub fn is_loading(&self) -> bool {
        self.loading.is_some()
    }

    fn extension_agents(cx: &App) -> Vec<CatalogAgent> {
        cx.try_global::<extensions::Extensions>().map(|store| super::from_extensions(&store.catalog_agents())).unwrap_or_default()
    }

    pub fn refresh(&mut self, cx: &mut Context<Self>) {
        let catalog = Self::extension_agents(cx);
        let installs = self.installs.clone();
        self.version_check = None;
        self.loading = Some(cx.spawn(async move |this, cx| {
            let (agents, states, tools) = cx
                .background_spawn(async move {
                    let mut agents = catalog;
                    if let Some(installs) = &installs {
                        add_local_agents(&mut agents, installs);
                    }
                    #[cfg(not(target_family = "wasm"))]
                    agents.retain(|agent| !crate::codex::is_codex(&agent.id) || agent.id == crate::codex::AGENT_ID);
                    let search_path = crate::acp::agents::search_path();
                    let tools = Tools::find(&search_path);
                    let states = agents
                        .iter()
                        .map(|agent| {
                            #[cfg(not(target_family = "wasm"))]
                            if let Some(native) = super::native::provider(&agent.id) {
                                let state = super::native::state(installs.as_deref(), native, &search_path);
                                return (agent.id.clone(), state);
                            }
                            let state = installs
                                .as_ref()
                                .map_or(InstallState::NotInstalled, |installs| installs.state(agent, &search_path, None));
                            (agent.id.clone(), state)
                        })
                        .collect::<HashMap<_, _>>();
                    agents.retain(|agent| agent.source != super::Source::Local || states[&agent.id].is_installed());
                    (agents, states, tools)
                })
                .await;
            this.update(cx, |this, cx| {
                // The labels read agents by id, without the registry: tell them what it loaded.
                crate::acp::agents::set_registry_names(agents.iter().map(|agent| (agent.id.clone(), agent.name.clone())).collect());
                extensions::set_local_agents(
                    agents
                        .iter()
                        .filter(|agent| agent.source == super::Source::Local)
                        .map(|agent| extensions::HostedAgent {
                            id: agent.id.clone(),
                            name: agent.name.clone(),
                            description: agent.description.clone(),
                            version: agent.available_version().map(str::to_string),
                        })
                        .collect(),
                    cx,
                );
                this.agents = agents;
                this.states = states;
                this.tools = tools;
                this.loading = None;
                if this.check_versions {
                    let agents = this.agents.clone();
                    let tools = this.tools.clone();
                    let installs = this.installs.clone();
                    this.version_check = Some(cx.spawn(async move |this, cx| {
                        let latest = cx.background_spawn(async move {
                            let latest = latest_versions(installs.as_deref(), &agents, &tools);
                            #[cfg(not(target_family = "wasm"))]
                            if let Some(installs) = &installs {
                                let mut latest = latest;
                                latest.extend(super::native::updates(installs));
                                return latest;
                            }
                            latest
                        }).await;
                        this.update(cx, |this, cx| {
                            for (id, candidate) in latest {
                                let Some(InstallState::Managed { version, update }) = this.states.get_mut(&id) else { continue };
                                if version.iter().chain(update.iter()).all(|current| super::version_cmp(&candidate, current).is_gt()) {
                                    *update = Some(candidate);
                                }
                            }
                            cx.notify();
                        }).ok();
                    }));
                }
                cx.notify();
            })
            .ok();
        }));
    }

    /// Installs the provider CLI or the extension's declared agent package.
    pub fn install(&mut self, id: &str, cx: &mut Context<Self>) {
        let (Some(agent), Some(installs)) = (self.agent(id).cloned(), self.installs.clone()) else { return };
        if self.operations.contains_key(id) {
            return;
        }
        if let Some(reason) = agent.install_issue(&self.tools, settings::get(cx)) {
            self.errors.insert(id.to_string(), reason);
            cx.notify();
            return;
        }
        #[cfg(not(target_family = "wasm"))]
        if let Some(native) = super::native::provider(id) {
            if matches!(self.state(id), InstallState::External(_)) {
                return;
            }
            self.run(id, Operation::Installing, cx, move || super::native::install(&installs, native).map_err(|error| format!("{error:#}")));
            return;
        }
        let tools = self.tools.clone();
        self.run(id, Operation::Installing, cx, move || installs.install(&agent, &tools, &super::run_command).map(|_| ()));
    }

    pub fn uninstall(&mut self, id: &str, cx: &mut Context<Self>) {
        let Some(installs) = self.installs.clone() else { return };
        if self.operations.contains_key(id) {
            return;
        }
        let owned = id.to_string();
        self.run(id, Operation::Uninstalling, cx, move || installs.uninstall(&owned));
    }

    fn run(&mut self, id: &str, operation: Operation, cx: &mut Context<Self>, work: impl FnOnce() -> Result<(), String> + Send + 'static) {
        self.operations.insert(id.to_string(), operation);
        self.errors.remove(id);
        let id = id.to_string();
        cx.spawn(async move |this, cx| {
            let result = cx.background_spawn(async move { work() }).await;
            this.update(cx, |this, cx| {
                this.operations.remove(&id);
                if let Err(error) = result {
                    this.errors.insert(id.clone(), error);
                    cx.notify();
                    return;
                }
                if let (Some(agent), Some(installs)) = (this.agent(&id).cloned(), this.installs.clone()) {
                    // The next registry refresh checks for updates again.
                    let state = installs.state(&agent, &crate::acp::agents::search_path(), None);
                    if agent.source == super::Source::Local && !state.is_installed() {
                        this.refresh(cx);
                    }
                    this.states.insert(id, state);
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
        cx.notify();
    }
}

/// What npm offers for each installed npm agent, within the range its catalog entry allows:
/// the answers saved within the hour, else a fresh look, saved for next time. Only installed
/// agents are asked about — an agent that is not there yet resolves its version as it installs.
/// Blocking; this runs on a background thread.
fn latest_versions(installs: Option<&Installs>, agents: &[CatalogAgent], tools: &Tools) -> HashMap<String, String> {
    let Some(installs) = installs else { return HashMap::new() };
    let cache = installs.dir.join("latest.json");
    let fresh = std::fs::metadata(&cache)
        .and_then(|metadata| metadata.modified())
        .is_ok_and(|modified| modified.elapsed().unwrap_or(Duration::MAX) < Duration::from_secs(super::REFRESH_SECS));
    if fresh
        && let Ok(text) = std::fs::read_to_string(&cache)
        && let Ok(saved) = serde_json::from_str::<HashMap<String, String>>(&text)
    {
        return saved;
    }
    let Some((manager, _)) = tools.node_manager() else { return HashMap::new() };
    let mut latest = HashMap::new();
    for agent in agents {
        let Some(install) = agent.install.as_ref() else { continue };
        let Some(range) = install.range.as_deref() else { continue };
        if installs.installed(&agent.id).is_none() {
            continue;
        }
        if let Some(version) = super::npm_latest(&manager, &install.package, range, install.version.as_deref()) {
            latest.insert(agent.id.clone(), version);
        }
    }
    if let Ok(text) = serde_json::to_string(&latest) {
        let _ = std::fs::create_dir_all(&installs.dir);
        let _ = std::fs::write(&cache, text);
    }
    latest
}

fn add_local_agents(agents: &mut Vec<CatalogAgent>, installs: &Installs) {
    let known = crate::acp::agents::known_agents().iter().map(|agent| agent.id.to_string());
    let managed = std::fs::read_dir(&installs.dir).into_iter().flatten().flatten()
        .filter_map(|entry| entry.file_name().into_string().ok())
        .filter(|id| super::is_valid_agent_id(id) && installs.installed(id).is_some());
    for id in known.chain(managed) {
        if agents.iter().any(|agent| agent.id == id) {
            continue;
        }
        agents.push(CatalogAgent {
            extension_id: None,
            name: crate::acp::agents::display_name(&id),
            source: super::Source::Local,
            description: None,
            install: None,
            unavailable: None,
            id,
        });
    }
}
