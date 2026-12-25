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
    pub(crate) scan: u64,
    check_versions: bool,
    loading: Option<Task<()>>,
    version_check: Option<Task<()>>,
    probe_gate: Arc<futures::lock::Mutex<()>>,
    revisions: HashMap<String, u64>,
    last_checked: HashMap<String, u64>,
    failed_checks: std::collections::HashSet<String>,
    rollback_versions: HashMap<String, String>,
    repairs: std::collections::HashSet<String>,
    external_checks: HashMap<String, Task<()>>,
    external_updates: HashMap<String, super::external::ExternalUpdate>,
}

struct GlobalRegistry(Entity<AgentRegistry>);

impl Global for GlobalRegistry {}

/// Agents a new chat can start with (`useAgentDisplayNames`, installed and set up): Athas Agent,
/// then each installed agent, as (id, name).
pub fn new_chat_agents(cx: &mut App) -> Vec<(String, String)> {
    let mut agents = Vec::new();
    // Athas Agent on the local models is offered as Local, which the agent menu adds itself.
    let on_local = cx.try_global::<settings::SettingsStore>().is_some_and(|_| crate::intelligence::task_provider(settings::get(cx), "agent").provider_id == ai_providers::catalog::LOCAL);
    if !on_local && crate::builtin::available_provider(cx).is_some() {
        agents.push((crate::builtin::AGENT_ID.to_owned(), crate::builtin::NAME.to_owned()));
    }
    let registry = AgentRegistry::global(cx);
    let registry = registry.read(cx);
    let path = crate::acp::agents::search_path();
    for native in extensions::catalog::NATIVE_AGENTS {
        if registry.state(native.id).is_installed() || crate::acp::agents::find_on_path(native.binary, &path).is_some() {
            agents.push((native.id.into(), native.name.into()));
        }
    }
    for agent in registry.agents() {
        let id = crate::canonical_agent(&agent.id);
        if crate::builtin::is_builtin(id) || extensions::catalog::NATIVE_AGENTS.iter().any(|native| native.id == id)
            || agents.iter().any(|(other, ..)| crate::canonical_agent(other) == id)
        {
            continue;
        }
        if registry.state(&agent.id).is_installed() {
            agents.push((agent.id.clone(), agent.name.clone()));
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
        let rollback = registry.downgrade();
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
                    refresh.update(cx, |registry, cx| registry.refresh_versions(cx)).ok();
                }),
                rollback: std::rc::Rc::new(move |id, version, cx| {
                    rollback.update(cx, |registry, cx| registry.rollback(id, version, cx)).ok();
                }),
                status: std::rc::Rc::new(move |id, cx| {
                    let Some(registry) = status.upgrade() else { return extensions::AgentInstall::default() };
                    let registry = registry.read(cx);
                    let state = registry.state(id);
                    let external = registry.external_update(id);
                    let unavailable = match registry.agent(id) {
                        _ if external.is_some() => None,
                        _ if matches!(state, InstallState::External(_)) => None,
                        Some(agent) => agent.install_issue(registry.tools(), settings::get(cx)),
                        None => Some("Agent catalog unavailable".into()),
                    };
                    extensions::AgentInstall {
                        rollback_version: registry.rollback_versions.get(id).cloned(),
                        check_notice: registry.failed_checks.contains(id).then(|| {
                            match registry.last_checked.get(id) {
                                Some(at) => format!("Update check failed. Last checked {} min ago.", now_secs().saturating_sub(*at) / 60),
                                None => "Couldn’t check for updates. Will retry automatically.".into(),
                            }
                        }),
                        needs_repair: registry.needs_repair(id),
                        unavailable: unavailable.map(Into::into),
                        installed: state.is_installed(),
                        external: matches!(state, InstallState::External(_)),
                        unverified: registry.agent(id).is_some_and(CatalogAgent::unverified_download),
                        update_version: match &state {
                            InstallState::Managed { update, .. } => update.clone(),
                            _ => external.map(|update| update.latest.clone()),
                        },
                        version: match state {
                            InstallState::Managed { version, .. } => version,
                            _ => external.map(|update| update.installed.clone()),
                        },
                        operation: registry.operation(id).map(|operation| match operation {
                            Operation::Installing => extensions::Operation::Installing(0.),
                            Operation::Uninstalling => extensions::Operation::Uninstalling,
                        }),
                        error: registry.error(id).map(|error| error.to_string().into()),
                    }
                }),
                install: std::rc::Rc::new(move |id, cx| {
                    install.update(cx, |registry, cx| {
                        if matches!(registry.state(id), InstallState::External(_)) {
                            registry.update_external(id, cx);
                        } else {
                            registry.install(id, cx);
                        }
                    }).ok();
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
            scan: 0,
            check_versions,
            loading: None,
            version_check: None,
            probe_gate: Arc::default(),
            revisions: HashMap::new(),
            last_checked: HashMap::new(),
            failed_checks: Default::default(),
            rollback_versions: HashMap::new(),
            repairs: Default::default(),
            external_checks: HashMap::new(),
            external_updates: HashMap::new(),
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

    pub(crate) fn revision(&self, id: &str) -> u64 {
        self.revisions.get(id).copied().unwrap_or_default()
    }

    pub(crate) fn needs_repair(&self, id: &str) -> bool { self.repairs.contains(id) }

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
        self.load(false, cx);
    }

    pub(crate) fn refresh_versions(&mut self, cx: &mut Context<Self>) {
        self.external_checks.clear();
        self.load(true, cx);
    }

    fn load(&mut self, force: bool, cx: &mut Context<Self>) {
        let catalog = Self::extension_agents(cx);
        let installs = self.installs.clone();
        self.version_check = None;
        self.loading = Some(cx.spawn(async move |this, cx| {
            let (agents, mut states, tools, rollbacks, repairs) = cx
                .background_spawn(async move {
                    let mut agents = catalog;
                    if let Some(installs) = &installs {
                        installs.recover_all();
                        add_local_agents(&mut agents, installs);
                    }
                    #[cfg(not(target_family = "wasm"))]
                    agents.retain(|agent| !crate::codex::is_codex(&agent.id) || agent.id == crate::codex::AGENT_ID);
                    let search_path = crate::acp::agents::search_path();
                    let tools = Tools::find(&search_path);
                    let states = agents
                        .iter()
                        .map(|agent| {
                            let state = Installs::resolve_state(installs.as_deref(), agent, &search_path, None);
                            (agent.id.clone(), state)
                        })
                        .collect::<HashMap<_, _>>();
                    agents.retain(|agent| agent.source != super::Source::Local || states[&agent.id].is_installed());
                    let packages = states.iter().filter(|(id, state)| matches!(state, InstallState::Managed { .. })
                        && !extensions::catalog::NATIVE_AGENTS.iter().any(|native| native.id == id.as_str()));
                    let rollbacks = packages.clone()
                        .filter_map(|(id, _)| Some((id.clone(), installs.as_ref()?.rollback_version(id)?))).collect();
                    let repairs = packages.filter(|(id, _)| installs.as_ref().is_some_and(|i| i.needs_repair(id))).map(|(id, _)| id.clone()).collect();
                    (agents, states, tools, rollbacks, repairs)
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
                let mut pending = Vec::new();
                for agent in &agents {
                    let id = &agent.id;
                    let Some(InstallState::Managed { version, update }) = states.get_mut(id) else { continue };
                    let Some(InstallState::Managed { version: old, update: Some(previous) }) = this.states.get(id) else { continue };
                    if old == version && update.is_none() && this.agent(id).is_some_and(|old| old.install == agent.install) {
                        *update = Some(previous.clone());
                        pending.push((id.clone(), version.clone()));
                    }
                }
                this.repairs = repairs;
                this.rollback_versions = rollbacks;
                this.agents = agents;
                if this.tools != tools {
                    this.external_checks.clear();
                    this.external_updates.clear();
                }
                this.external_checks.retain(|id, _| states.get(id) == this.states.get(id));
                this.external_updates.retain(|id, _| states.get(id) == this.states.get(id));
                this.states = states;
                this.tools = tools;
                this.scan = this.scan.wrapping_add(1);
                this.loading = None;
                if this.check_versions {
                    for id in this.states.keys().cloned().collect::<Vec<_>>() {
                        if !this.external_checks.contains_key(&id) {
                            this.watch_external(&id, Duration::ZERO, cx);
                        }
                    }
                    let agents = this.agents.clone();
                    let tools = this.tools.clone();
                    let installs = this.installs.clone();
                    this.version_check = Some(cx.spawn(async move |this, cx| {
                        let (latest, failed) = cx.background_spawn(async move { latest_versions(installs.as_deref(), &agents, &tools, force) }).await;
                        let retry = !failed.is_empty();
                        this.update(cx, |this, cx| {
                            for (id, old) in pending {
                                if failed.contains(&id) { continue; }
                                if let Some(InstallState::Managed { version, update }) = this.states.get_mut(&id)
                                    && *version == old
                                {
                                    *update = None;
                                }
                            }
                            for (id, (checked, candidate)) in latest {
                                this.last_checked.insert(id.clone(), checked);
                                this.failed_checks.remove(&id);
                                let Some(InstallState::Managed { version, update }) = this.states.get_mut(&id) else { continue };
                                if version.iter().chain(update.iter()).all(|current| super::version_cmp(&candidate, current).is_gt()) {
                                    *update = Some(candidate);
                                }
                            }
                            this.failed_checks.extend(failed);
                            cx.notify();
                        }).ok();
                        cx.background_executor().timer(Duration::from_secs(if retry { 300 } else { super::REFRESH_SECS })).await;
                        this.update(cx, |this, cx| this.refresh(cx)).ok();
                    }));
                }
                cx.notify();
            })
            .ok();
        }));
    }

    pub(crate) fn external_update(&self, id: &str) -> Option<&super::external::ExternalUpdate> {
        self.external_updates.get(id)
    }

    fn watch_external(&mut self, id: &str, delay: Duration, cx: &mut Context<Self>) {
        if self.operations.contains_key(id) || (super::external::package(id).is_none() && id != "antigravity-acp") {
            return;
        }
        let gate = self.probe_gate.clone();
        let InstallState::External(binary) = self.state(id) else { return };
        let tools = self.tools.clone();
        let id = id.to_owned();
        self.external_checks.insert(id.clone(), cx.spawn(async move |this, cx| {
            let mut wait = delay;
            loop {
                cx.background_executor().timer(wait).await;
                let path = binary.clone();
                let tools = tools.clone();
                let agent = id.clone();
                let _permit = gate.lock().await;
                let result = cx.background_spawn(async move {
                    if !crate::connectivity::is_online() { return Err(()); }
                    super::external::check(&path, &agent, &tools)
                }).await;
                wait = Duration::from_secs(if result.is_err() { 300 } else { super::REFRESH_SECS });
                if this.update(cx, |this, cx| {
                    if result.is_err() {
                        if this.failed_checks.insert(id.clone()) { cx.notify(); }
                        return;
                    }
                    this.last_checked.insert(id.clone(), now_secs());
                    if this.failed_checks.remove(&id) { cx.notify(); }
                    if let Ok(update) = result && this.external_updates.get(&id) != update.as_ref() {
                        match update {
                            Some(update) => { this.external_updates.insert(id.clone(), update); }
                            None => { this.external_updates.remove(&id); }
                        }
                        cx.notify();
                    }
                }).is_err() {
                    break;
                }
            }
        }));
    }

    pub(crate) fn update_external(&mut self, id: &str, cx: &mut Context<Self>) {
        if self.agent(id).and_then(|agent| agent.extension_id.as_deref()).is_some_and(|extension| !extensions::allowed_by_policy(extension, settings::get(cx))) {
            return;
        }
        let InstallState::External(binary) = self.state(id) else { return };
        if self.operations.contains_key(id) {
            return;
        }
        #[cfg(not(target_family = "wasm"))]
        {
            let Some(installs) = self.installs.clone() else { return };
            let Some(update) = self.external_updates.get(id).cloned() else { return };
            let tools = self.tools.clone();
            let Some(agent) = self.agent(id).cloned() else { return };
            self.external_checks.remove(id);
            self.run(id, Operation::Installing, cx, move || {
                let _guard = installs.lock(&agent.id)?;
                let active = installs.state(&agent, &crate::acp::agents::search_path(), None);
                if !matches!(active, InstallState::External(path) if path == binary) {
                    return Err("The active installation changed. Review it in Integrations and try again.".into());
                }
                update.apply(&binary, &agent.id, &tools)
            });
        }
        #[cfg(target_family = "wasm")]
        let _ = binary;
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
            self.run(id, Operation::Installing, cx, move || {
                let _guard = installs.lock(native.id)?;
                super::native::install(&installs, native).map_err(|error| format!("{error:#}"))
            });
            return;
        }
        let mut agent = agent;
        if let InstallState::Managed { update, version } = self.state(id)
            && let Some(version) = update.or_else(|| self.needs_repair(id).then_some(version).flatten())
            && let Some(spec) = &mut agent.install
            && spec.runtime == super::Runtime::Node && super::is_exact_version(&version)
        {
            spec.version = Some(version);
            spec.range = None;
        }
        let tools = self.tools.clone();
        self.run(id, Operation::Installing, cx, move || installs.install(&agent, &tools, &super::run_command).map(|_| ()));
    }

    fn rollback(&mut self, id: &str, version: &str, cx: &mut Context<Self>) {
        let (Some(agent), Some(installs)) = (self.agent(id), self.installs.clone()) else { return };
        if self.operation(id).is_some() || agent.install_issue(&self.tools, settings::get(cx)).is_some()
            || self.rollback_versions.get(id).is_none_or(|v| v != version) {
            return;
        }
        let owned = id.to_owned();
        let version = version.to_owned();
        self.run(id, Operation::Installing, cx, move || installs.rollback(&owned, &version));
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
        let updating = operation == Operation::Installing && self.state(id).is_installed();
        self.operations.insert(id.to_string(), operation);
        self.errors.remove(id);
        let id = id.to_string();
        cx.spawn(async move |this, cx| {
            let result = cx.background_spawn(async move { work() }).await;
            this.update(cx, |this, cx| {
                this.operations.remove(&id);
                if let Err(error) = result {
                    notifications::error(cx, "Could not change agent installation", Some(error.clone().into()));
                    this.errors.insert(id.clone(), error);
                    if matches!(this.state(&id), InstallState::External(_)) {
                        this.external_updates.remove(&id);
                        this.refresh(cx);
                    } else if this.check_versions && !this.external_checks.contains_key(&id) {
                        this.watch_external(&id, Duration::ZERO, cx);
                    }
                    cx.notify();
                    return;
                }
                if updating {
                    *this.revisions.entry(id.clone()).or_default() += 1;
                    let name = crate::acp::agents::display_name(&id);
                    notifications::info(cx, format!("{name} updated"));
                    this.external_updates.remove(&id);
                }
                if let (Some(agent), Some(installs)) = (this.agent(&id).cloned(), this.installs.clone()) {
                    // The next registry refresh checks for updates again.
                    let state = installs.state(&agent, &crate::acp::agents::search_path(), None);
                    if this.loading.is_some() || (agent.source == super::Source::Local && !state.is_installed()) {
                        this.refresh(cx);
                    }
                    this.external_updates.remove(&id);
                    this.external_checks.remove(&id);
                    this.failed_checks.remove(&id);
                    this.scan = this.scan.wrapping_add(1);
                    this.repairs.remove(&id);
                    this.rollback_versions.remove(&id);
                    if matches!(state, InstallState::Managed { .. })
                        && !extensions::catalog::NATIVE_AGENTS.iter().any(|native| native.id == id)
                        && let Some(version) = installs.rollback_version(&id)
                    {
                        this.rollback_versions.insert(id.clone(), version);
                    }
                    this.states.insert(id.clone(), state);
                    if this.check_versions {
                        this.watch_external(&id, Duration::ZERO, cx);
                    }
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
        cx.notify();
    }
}

fn now_secs() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_secs()
}

/// What npm offers for each installed npm agent, within the range its catalog entry allows:
/// the answers saved within the hour, else a fresh look, saved for next time. Only installed
/// agents are asked about — an agent that is not there yet resolves its version as it installs.
/// Blocking; this runs on a background thread.
pub(super) fn latest_versions(installs: Option<&Installs>, agents: &[CatalogAgent], tools: &Tools, force: bool) -> (HashMap<String, (u64, String)>, std::collections::HashSet<String>) {
    let Some(installs) = installs else { return Default::default() };
    let cache = installs.dir.join("latest.json");
    let saved = std::fs::read(&cache).ok()
        .and_then(|bytes| serde_json::from_slice::<HashMap<String, (u64, String)>>(&bytes).ok())
        .unwrap_or_default();
    let now = now_secs();
    let manager = tools.node_manager().map(|(manager, _)| manager);
    let mut latest = HashMap::new();
    let mut entries = HashMap::new();
    let mut failed = std::collections::HashSet::new();
    let online = crate::connectivity::is_online();
    #[cfg(not(target_family = "wasm"))]
    if online {
        latest.extend(super::native::updates(installs).into_iter().map(|(id, version)| (id, (now, version))));
    }
    for agent in agents {
        let Some(install) = agent.install.as_ref() else { continue };
        let Some(range) = install.range.as_deref() else { continue };
        if installs.installed(&agent.id).is_none() {
            continue;
        }
        let key = format!("{}:{}:{}:{}", agent.id, install.package, range, install.version.as_deref().unwrap_or_default());
        let cached = saved.get(&key).filter(|(at, version)| {
            !force && now.checked_sub(*at).is_some_and(|age| age < super::REFRESH_SECS) && super::is_exact_version(version)
        });
        if let Some(entry) = cached {
            latest.insert(agent.id.clone(), entry.clone());
            entries.insert(key, entry.clone());
            continue;
        }
        let version = match &manager {
            _ if !online => None,
            Some(manager) if manager.kind == super::ManagerKind::Npm => super::npm_latest(manager, &install.package, range, install.version.as_deref()),
            _ if range == "*" && super::external::package(&agent.id) == Some(&install.package) => super::external::published_version(&install.package),
            _ => continue,
        };
        if let Some(version) = version {
            entries.insert(key, (now, version.clone()));
            latest.insert(agent.id.clone(), (now, version));
        } else {
            if let Some(entry) = saved.get(&key).filter(|(at, version)| *at <= now && super::is_exact_version(version)) {
                entries.insert(key, entry.clone());
                latest.insert(agent.id.clone(), entry.clone());
            }
            failed.insert(agent.id.clone());
        }
    }
    if entries != saved && let Ok(bytes) = serde_json::to_vec(&entries) {
        let _ = std::fs::write(&cache, bytes);
    }
    (latest, failed)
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
