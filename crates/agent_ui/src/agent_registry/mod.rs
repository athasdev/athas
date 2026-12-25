//! ACP agents from the Athas extension catalog, installed into
//! `<data dir>/dev.athas.gpui/agents/` with the Node.js package manager the user already has (npm
//! or bun); when neither is there, Athas's managed Node.js (`runtime`, downloaded into
//! `<data dir>/runtimes` as the language tools' is) installs and runs npm agents.
//!
//! Each install is `agents/<id>/` (the package, and `install.json` with what was installed) and a
//! launcher `agents/bin/<id>` that `acp::agents::resolve` runs.
//!
//! Ported from Athas's `crates/ai/src/acp/{agent_catalog,agent_install}.rs` and
//! `crates/ai/src/acp/registry/{schema,catalog,store}.rs`.

#[cfg(not(target_family = "wasm"))]
pub mod binary;
mod external;
#[cfg(not(target_family = "wasm"))]
pub(crate) mod process;
#[cfg(not(target_family = "wasm"))]
pub(crate) mod native;
mod store;

/// The web build installs no agents on this machine.
#[cfg(target_family = "wasm")]
pub mod binary {
    use std::path::{Path, PathBuf};

    pub type Download = fn(&str, &Path) -> Result<(), String>;

    #[derive(Clone, Copy, Debug, Default)]
    pub struct Expected<'a> {
        pub published: Option<&'a str>,
        pub pinned: Option<&'a str>,
    }

    pub struct Build {
        pub dir: String,
        pub executable: PathBuf,
        pub sha256: Option<String>,
    }

    pub fn manifest_platform() -> Option<&'static str> {
        None
    }

    pub fn checked_sha256(sha256: Option<&str>) -> Result<Option<String>, String> {
        Ok(sha256.map(str::to_ascii_lowercase))
    }

    pub fn download_https(_: &str, _: &Path) -> Result<(), String> {
        Err("Agents are not installed in the browser".into())
    }

    pub fn install(_: Download, _: &Path, _: &str, _: &str, _: Expected<'_>, _: &str) -> Result<Build, String> {
        Err("Agents are not installed in the browser".into())
    }

    pub fn remove_stale_versions(_: &Path, _: &[&str]) -> Vec<PathBuf> {
        Vec::new()
    }
}

use std::{
    cmp::Ordering,
    collections::BTreeMap,
    path::{Path, PathBuf},
    process::Command,
};

use serde::{Deserialize, Serialize};
use serde_json::Value;

pub use store::{AgentRegistry, Operation, new_chat_agents};
use binary::manifest_platform;

/// How long to reuse package version checks.
pub const REFRESH_SECS: u64 = 60 * 60;
/// How an agent installs.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Runtime {
    /// An npm package, installed with npm or bun and run with node or bun.
    Node,
    /// A PyPI package the user's `uvx` runs.
    Uvx,
    /// A download for this platform, unpacked into a versioned folder.
    Binary,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct InstallSpec {
    pub runtime: Runtime,
    /// The npm or PyPI package, without its version.
    pub package: String,
    pub version: Option<String>,
    /// For npm agents, the versions the catalog allows beyond `version`: a semver range
    /// (`~0.73`, `^1`), or `*` for whatever npm calls latest. Agent adapters carry the model
    /// list their vendor's SDK was built with, so a catalog pin decides which models a user can
    /// reach; the catalog names the floor and npm names the newest. Binary agents stay pinned to
    /// the checksummed download the catalog gives.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub range: Option<String>,
    /// The package's program, for npm packages.
    pub command: String,
    #[serde(default)]
    pub args: Vec<String>,
    #[serde(default)]
    pub env: BTreeMap<String, String>,
    /// The build to download, for binary installs.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub archive: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sha256: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Source {
    /// Athas's extension catalog.
    Extension,
    Local,
}

/// An agent the catalog offers.
#[derive(Clone, Debug, PartialEq)]
pub struct CatalogAgent {
    pub extension_id: Option<String>,
    pub id: String,
    pub name: String,
    pub description: Option<String>,
    pub source: Source,
    pub install: Option<InstallSpec>,
    /// Why this machine cannot install it, if it cannot.
    pub unavailable: Option<String>,
}

impl CatalogAgent {
    pub fn install_issue(&self, tools: &Tools, settings: &settings::Settings) -> Option<String> {
        if self.extension_id.as_ref().is_some_and(|id| !extensions::allowed_by_policy(id, settings)) {
            return Some("Blocked by your organization's extension allowlist".into());
        }
        if let Some(reason) = &self.unavailable {
            return Some(reason.clone());
        }
        #[cfg(not(target_family = "wasm"))]
        if native::provider(&self.id).is_some() {
            return manifest_platform().is_none().then(|| "No native build for this platform".into());
        }
        let Some(spec) = &self.install else { return Some("No installer for this platform".into()) };
        tools.missing_for(&spec.runtime).map(|missing| format!("{missing} to install"))
    }

    pub fn available_version(&self) -> Option<&str> {
        self.install.as_ref().and_then(|install| install.version.as_deref())
    }

    /// Whether installing it downloads a build nobody publishes a checksum for. Athas pins the
    /// hash of what it downloads and refuses any later build at that address that differs, but
    /// the first download is taken on trust, so it asks before taking it.
    pub fn unverified_download(&self) -> bool {
        self.install.as_ref().is_some_and(|install| install.runtime == Runtime::Binary && install.archive.is_some() && install.sha256.is_none())
    }
}

/// What `install.json` records.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Installed {
    pub spec: InstallSpec,
    /// The runtime the launcher runs the package with.
    pub runner: PathBuf,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum InstallState {
    NotInstalled,
    /// Installed by this app; `update` names a newer version the catalog has.
    Managed { version: Option<String>, update: Option<String> },
    /// Found on `PATH` (or in the Tauri app's installs): runs, but is not managed here.
    External(PathBuf),
}

impl InstallState {
    pub fn is_installed(&self) -> bool {
        !matches!(self, InstallState::NotInstalled)
    }
}

/// Where installs go.
pub fn agents_dir() -> Option<PathBuf> {
    #[cfg(not(target_family = "wasm"))]
    {
        dirs::data_dir().map(|dir| dir.join(paths::APP_ID).join("agents"))
    }
    #[cfg(target_family = "wasm")]
    {
        None
    }
}

pub use extensions::split_npm_spec;

/// npm package names: optional `@scope/`, lowercase URL-safe characters, never starting with
/// `.`, `_` or `-` (so a name cannot pass as a flag).
pub fn is_valid_npm_name(name: &str) -> bool {
    let valid = |part: &str| {
        !part.is_empty()
            && !part.starts_with(['.', '_', '-'])
            && part.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, '-' | '.' | '_'))
    };
    match name.strip_prefix('@') {
        Some(scoped) => scoped.split_once('/').is_some_and(|(scope, rest)| valid(scope) && valid(rest)),
        None => valid(name),
    }
}

/// An exact version (`1.2.3`, `1.2.3-beta.1`): ranges and tags are refused so installs repeat.
pub fn is_exact_version(version: &str) -> bool {
    semver::Version::parse(version).is_ok()
}

/// Agent ids become folder and file names.
pub fn is_valid_agent_id(id: &str) -> bool {
    !id.is_empty() && id.len() <= 64 && !id.starts_with('.') && id.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, '-' | '_' | '.'))
}

fn install_from_manifest(agent: &extensions::AgentContribution) -> (Option<InstallSpec>, Option<String>) {
    let Some(install) = &agent.install else { return (None, None) };
    let binary = agent.binary_name.as_str();
    let version = agent.install_version().map(str::to_owned);
    let runtime = install.get("runtime").and_then(Value::as_str).unwrap_or_default();
    let package = install.get("package").and_then(Value::as_str).unwrap_or_default();
    match runtime {
        "node" => {
            let name = split_npm_spec(package).0;
            if !is_valid_npm_name(name) {
                return (None, Some(format!("The package {package:?} is not valid")));
            }
            let command = install.get("command").and_then(Value::as_str).unwrap_or(binary).to_string();
            // A manifest without a range follows npm's latest; one that wants the old behaviour
            // gives its exact version as the range.
            let range = install.get("range").and_then(Value::as_str).unwrap_or("*").to_string();
            let spec = InstallSpec { runtime: Runtime::Node, package: name.to_string(), version, range: Some(range), command, args: Vec::new(), env: BTreeMap::new(), archive: None, sha256: None };
            (Some(spec), None)
        }
        "binary" => {
            let platform = manifest_platform();
            let by_platform = |field: &str| platform.and_then(|platform| install.get(field)?.get(platform)?.as_str().map(str::to_string));
            let archive = by_platform("downloadUrls").or_else(|| install.get("downloadUrl").and_then(Value::as_str).map(str::to_string));
            let command = by_platform("commandsByPlatform")
                .or_else(|| install.get("command").and_then(Value::as_str).map(str::to_string))
                .unwrap_or_else(|| binary.to_string());
            let unavailable = match &archive {
                None => Some(format!("{package} has no download for this platform; install {binary} and put it on PATH")),
                Some(url) if !url.starts_with("https://") => Some("The download is not served over HTTPS".to_string()),
                Some(_) => None,
            };
            let spec = InstallSpec {
                runtime: Runtime::Binary,
                package: package.to_string(),
                version,
                range: None,
                command,
                args: Vec::new(),
                env: BTreeMap::new(),
                archive,
                sha256: None,
            };
            (Some(spec), unavailable)
        }
        "" => (None, None),
        other => (None, Some(format!("Installing {other} agents is not supported"))),
    }
}

/// The catalog's agents from the extension manifests (`extensions::get(cx).catalog_agents()`).
pub fn from_extensions(agents: &[(String, extensions::AgentContribution)]) -> Vec<CatalogAgent> {
    agents
        .iter()
        .filter(|(_, agent)| is_valid_agent_id(&agent.id))
        .map(|(extension_id, agent)| {
            let (install, unavailable) = install_from_manifest(agent);
            let install = install.map(|mut install| {
                install.args = crate::acp::agents::launch_args(agent, manifest_platform());
                install.env = agent.env_vars.clone();
                install
            });
            CatalogAgent {
                extension_id: Some(extension_id.clone()),
                id: agent.id.clone(),
                name: agent.name.clone(),
                description: agent.description.clone(),
                source: Source::Extension,
                install,
                unavailable,
            }
        })
        .collect()
}

/// The installs on this machine.
pub struct Installs {
    pub dir: PathBuf,
    /// Fetches download builds; tests stand in for the network.
    pub download: binary::Download,
}

impl Installs {
    pub fn new(dir: PathBuf) -> Self {
        Self { dir, download: binary::download_https }
    }

    fn lock(&self, id: &str) -> Result<std::fs::File, String> {
        if !is_valid_agent_id(id) {
            return Err("Invalid agent identifier".into());
        }
        let locks = self.dir.join(".locks");
        std::fs::create_dir_all(&locks).map_err(|e| e.to_string())?;
        let file = std::fs::OpenOptions::new().create(true).truncate(false).read(true).write(true)
            .open(locks.join(id)).map_err(|e| e.to_string())?;
        file.try_lock().map_err(|_| "Another window is changing this agent. Try again shortly.".to_string())?;
        Ok(file)
    }

    fn recover(&self, id: &str) -> Result<(), String> {
        let dir = self.package_dir(id);
        let backup = self.dir.join(format!(".{id}-previous"));
        if backup.is_dir() && !dir.exists() {
            std::fs::rename(&backup, &dir).map_err(|e| format!("Could not restore {id}: {e}"))?;
        }
        if backup.is_dir() || !self.launcher(id).is_file() {
            let Ok(bytes) = std::fs::read(dir.join("install.json")) else { return Ok(()) };
            let Ok(installed) = serde_json::from_slice::<Installed>(&bytes) else {
                if backup.is_dir() { return Err("The installation record is incomplete. The previous version was kept.".into()); }
                return Ok(());
            };
            self.write_launcher(id, &installed)?;
            if backup.is_dir() {
                std::fs::remove_dir_all(backup).map_err(|e| e.to_string())?;
            }
        }
        Ok(())
    }

    fn needs_repair(&self, id: &str) -> bool {
        let Some(installed) = self.installed(id) else { return self.package_dir(id).join("install.json").is_file() };
        if !installed.runner.is_file() {
            return true;
        }
        if installed.spec.runtime != Runtime::Node {
            return false;
        }
        let dir = self.package_dir(id);
        let bin = dir.join("node_modules/.bin").join(&installed.spec.command);
        let missing = !bin.is_file() && !(cfg!(windows) && ["cmd", "exe"].iter().any(|extension| bin.with_extension(extension).is_file()));
        missing || installed_npm_version(&dir, &installed.spec.package).is_none()
    }

    fn rollback_dir(&self, id: &str) -> PathBuf {
        self.dir.join(format!(".{id}-rollback"))
    }

    fn rollback_version(&self, id: &str) -> Option<String> {
        let bytes = std::fs::read(self.rollback_dir(id).join("install.json")).ok()?;
        let previous: Installed = serde_json::from_slice(&bytes).ok()?;
        let active = self.installed(id)?;
        if previous.spec.runtime != Runtime::Node || previous.spec.package != active.spec.package {
            return None;
        }
        previous.spec.version.filter(|version| active.spec.version.as_ref().is_some_and(|v| version_cmp(version, v).is_lt()))
    }

    fn rollback(&self, id: &str, expected: &str) -> Result<(), String> {
        let _guard = self.lock(id)?;
        self.recover(id)?;
        if self.rollback_version(id).as_deref() != Some(expected) {
            return Err("The previous version is no longer available.".into());
        }
        let saved = self.rollback_dir(id);
        let active = self.package_dir(id);
        let backup = self.dir.join(format!(".{id}-previous"));
        let bytes = std::fs::read(saved.join("install.json")).map_err(|e| e.to_string())?;
        let installed: Installed = serde_json::from_slice(&bytes).map_err(|e| e.to_string())?;
        if !saved.join("node_modules/.bin").join(&installed.spec.command).is_file() {
            return Err("The previous installation is incomplete.".into());
        }
        std::fs::rename(&active, &backup).map_err(|e| e.to_string())?;
        if let Err(error) = std::fs::rename(&saved, &active).map_err(|e| e.to_string()).and_then(|_| self.write_launcher(id, &installed)) {
            if active.exists() {
                std::fs::rename(&active, saved).map_err(|e| e.to_string())?;
            }
            std::fs::rename(&backup, active).map_err(|e| e.to_string())?;
            return Err(error);
        }
        let _ = std::fs::remove_dir_all(backup);
        Ok(())
    }

    fn recover_all(&self) {
        let Ok(entries) = std::fs::read_dir(&self.dir) else { return };
        for entry in entries.flatten() {
            let Ok(name) = entry.file_name().into_string() else { continue };
            let id = name.strip_prefix('.').and_then(|s| s.strip_suffix("-previous")).unwrap_or(&name);
            if is_valid_agent_id(id) && (id != name || (!self.launcher(id).is_file() && entry.path().join("install.json").is_file()))
                && let Ok(_guard) = self.lock(id)
            {
                let _ = self.recover(id);
            }
        }
    }

    pub fn launcher(&self, id: &str) -> PathBuf {
        let name = if cfg!(windows) { format!("{id}.cmd") } else { id.to_string() };
        self.dir.join("bin").join(name)
    }

    fn package_dir(&self, id: &str) -> PathBuf {
        self.dir.join(id)
    }

    pub fn installed(&self, id: &str) -> Option<Installed> {
        if !self.launcher(id).is_file() {
            return None;
        }
        let text = std::fs::read_to_string(self.package_dir(id).join("install.json")).ok()?;
        serde_json::from_str(&text).ok()
    }

    /// `latest` is what npm offers for an npm agent within the catalog's range, when it was
    /// asked (see [`AgentRegistry::refresh`]); an update is offered for whichever of it and the
    /// catalog's own version is newer than what is installed.
    pub fn state(&self, agent: &CatalogAgent, search_path: &[PathBuf], latest: Option<&str>) -> InstallState {
        Self::resolve_state(Some(self), agent, search_path, latest)
    }

    fn resolve_state(installs: Option<&Self>, agent: &CatalogAgent, search_path: &[PathBuf], latest: Option<&str>) -> InstallState {
        // Native agents can share an id with a retired adapter still on disk.
        if let Some(native) = extensions::catalog::NATIVE_AGENTS.iter().find(|native| native.id == agent.id) {
            #[cfg(not(target_family = "wasm"))]
            return native::state(installs, native, search_path);
            #[cfg(target_family = "wasm")]
            return crate::acp::agents::find_on_path(native.binary, search_path)
                .map_or(InstallState::NotInstalled, InstallState::External);
        }
        if let Some(installed) = installs.and_then(|installs| installs.installed(&agent.id)) {
            let current = installed.spec.version.clone();
            let update = [agent.available_version(), latest]
                .into_iter()
                .flatten()
                .max_by(|a, b| version_cmp(a, b))
                .filter(|newest| current.as_deref().is_none_or(|current| version_cmp(newest, current) == Ordering::Greater))
                .map(str::to_string);
            return InstallState::Managed { version: installed.spec.version, update };
        }
        #[cfg(not(target_family = "wasm"))]
        {
            use crate::acp::agents::{ExternalProgram, external_program};
            if let Some(ExternalProgram::Launcher(path) | ExternalProgram::Path(path, _)) = external_program(&agent.id, search_path) {
                return InstallState::External(path);
            }
        }
        #[cfg(target_family = "wasm")]
        let _ = search_path;
        InstallState::NotInstalled
    }

    /// Installs (or updates) `agent` with the tools found by `tools`, running commands through
    /// `run`.
    pub fn install(&self, agent: &CatalogAgent, tools: &Tools, run: &dyn Fn(&mut Command) -> Result<(), String>) -> Result<Installed, String> {
        if let Some(reason) = &agent.unavailable {
            return Err(reason.clone());
        }
        if !is_valid_agent_id(&agent.id) {
            return Err(format!("{:?} is not a valid agent id", agent.id));
        }
        let _guard = self.lock(&agent.id)?;
        self.recover(&agent.id)?;
        let mut spec = agent.install.clone().ok_or_else(|| format!("{} does not say how to install it", agent.name))?;
        let package_dir = self.package_dir(&agent.id);
        let mut staged = None;
        let mut binary_dir = None;
        let runner = match spec.runtime {
            Runtime::Node => {
                // Without Node.js or Bun on the machine, Athas's managed Node.js runs npm, as the
                // original installs npm agents with its runtime crate.
                let (manager, runner) = match tools.node_manager() {
                    Some(found) => found,
                    None if tools.managed_node => managed_node()?,
                    None => return Err(format!("{} needs Node.js. Install Node.js (with npm) or Bun, then try again.", agent.name)),
                };
                if !is_valid_npm_name(&spec.package) {
                    return Err(format!("The package {:?} is not valid", spec.package));
                }
                let staging = self.dir.join(format!(".{}-staging", agent.id));
                let _ = std::fs::remove_dir_all(&staging);
                std::fs::create_dir_all(&staging).map_err(|error| format!("Could not create {}: {error}", staging.display()))?;
                std::fs::write(staging.join("package.json"), "{\"private\":true}\n").map_err(|error| error.to_string())?;
                // The catalog's version is the floor; npm says what the newest within the
                // catalog's range is. Without an answer the catalog's own version installs.
                let resolved = spec.range.as_deref().and_then(|range| npm_latest(&manager, &spec.package, range, spec.version.as_deref()));
                let target = match (&resolved, &spec.range, &spec.version) {
                    (Some(version), ..) => format!("{}@{version}", spec.package),
                    // No answer, but a range to hand over: the package manager picks within it.
                    (None, Some(range), _) if range != "*" => format!("{}@{range}", spec.package),
                    (None, _, Some(version)) => format!("{}@{version}", spec.package),
                    (None, ..) => spec.package.clone(),
                };
                let mut command = Command::new(&manager.program);
                if let Some(script) = &manager.script {
                    command.arg(script);
                    // npm's own scripts call `node`: the managed one comes first on PATH.
                    if let Some(dir) = manager.program.parent() {
                        command.env("PATH", dir);
                    }
                }
                match manager.kind {
                    ManagerKind::Npm => command.args(["install", "--no-audit", "--no-fund", "--omit=dev", "--prefix"]).arg(&staging).arg(&target),
                    ManagerKind::Bun => command.args(["add", "--cwd"]).arg(&staging).arg(&target),
                };
                command.current_dir(&staging);
                if let Err(error) = run(&mut command) {
                    let _ = std::fs::remove_dir_all(&staging);
                    return Err(error);
                }
                let bin = staging.join("node_modules").join(".bin");
                if !bin.join(&spec.command).is_file() && !(cfg!(windows) && ["cmd", "exe"].iter().any(|ext| bin.join(&spec.command).with_extension(ext).is_file())) {
                    // A registry package names no program: take the only one it installed.
                    let programs: Vec<String> = std::fs::read_dir(&bin)
                        .map(|entries| entries.flatten().map(|entry| entry.file_name().to_string_lossy().into_owned()).collect())
                        .unwrap_or_default();
                    match programs.as_slice() {
                        [only] => spec.command = only.clone(),
                        _ => {
                            let _ = std::fs::remove_dir_all(&staging);
                            return Err(format!("The package did not provide the program {}", spec.command));
                        }
                    }
                }
                // What landed, not what was asked for: a range leaves `install.json` exact, so
                // the next update compares against the version that actually runs.
                let Some(version) = installed_npm_version(&staging, &spec.package).filter(|v| is_exact_version(v)) else {
                    let _ = std::fs::remove_dir_all(&staging);
                    return Err("Could not verify the installed package version.".into());
                };
                let previous = self.installed(&agent.id).and_then(|installed| installed.spec.version);
                if spec.version.iter().chain(previous.iter()).any(|minimum| version_cmp(&version, minimum).is_lt()) {
                    let _ = std::fs::remove_dir_all(&staging);
                    return Err(format!("Refusing to downgrade {} to {version}.", agent.name));
                }
                spec.version = Some(version);
                staged = Some(staging);
                runner
            }
            Runtime::Uvx => {
                std::fs::create_dir_all(&package_dir).map_err(|error| error.to_string())?;
                tools.uvx.clone().ok_or_else(|| format!("{} runs with uv. Install uv (which provides uvx), then try again.", agent.name))?
            }
            Runtime::Binary => {
                let archive = spec.archive.clone().ok_or_else(|| format!("{} has no download for this platform", agent.name))?;
                let version = spec.version.clone().unwrap_or_else(|| "latest".into());
                // Trust on first use: with no published checksum, what the last install of this
                // same address recorded is what this one must match. A build that changed under
                // a URL Athas already installed from is refused rather than quietly taken.
                let pinned = self
                    .installed(&agent.id)
                    .filter(|installed| installed.spec.archive.as_deref() == Some(archive.as_str()))
                    .and_then(|installed| installed.spec.sha256);
                let expected = binary::Expected { published: spec.sha256.as_deref(), pinned: pinned.as_deref() };
                let build = binary::install(self.download, &package_dir, &version, &archive, expected, &spec.command)?;
                binary_dir = Some(build.dir);
                // `install.json` carries the pin: the hash of the build that is now in place.
                spec.sha256 = build.sha256.or(spec.sha256);
                build.executable
            }
        };
        let installed = Installed { spec, runner };
        let metadata = serde_json::to_vec_pretty(&installed).map_err(|error| error.to_string())?;
        let destination = staged.as_ref().unwrap_or(&package_dir);
        let manifest = destination.join("install.json");
        let previous = std::fs::read(&manifest).ok();
        let temporary = destination.join(".install.json.tmp");
        std::fs::write(&temporary, metadata).and_then(|_| std::fs::rename(&temporary, &manifest)).map_err(|error| error.to_string())?;
        if let Some(staging) = staged {
            let backup = self.dir.join(format!(".{}-previous", agent.id));
            let replacing = package_dir.exists();
            if replacing {
                std::fs::rename(&package_dir, &backup).map_err(|error| format!("Could not back up {}: {error}", agent.name))?;
            }
            let result = std::fs::rename(&staging, &package_dir).map_err(|error| error.to_string())
                .and_then(|_| self.write_launcher(&agent.id, &installed));
            if let Err(error) = result {
                if package_dir.exists() {
                    std::fs::rename(&package_dir, &staging).map_err(|e| format!("{error}. Could not move failed install: {e}"))?;
                }
                if replacing {
                    std::fs::rename(&backup, &package_dir).map_err(|e| format!("{error}. Could not restore {}: {e}", backup.display()))?;
                }
                let _ = std::fs::remove_dir_all(staging);
                return Err(error);
            }
            if replacing {
                let rollback = self.rollback_dir(&agent.id);
                let _ = std::fs::remove_dir_all(&rollback);
                let _ = std::fs::rename(backup, rollback);
            }
        } else if let Err(error) = self.write_launcher(&agent.id, &installed) {
            match previous {
                Some(bytes) => std::fs::write(manifest, bytes),
                None => std::fs::remove_file(manifest),
            }.map_err(|e| format!("{error}. Could not restore the install record: {e}"))?;
            return Err(error);
        }
        if let Some(dir) = binary_dir {
            binary::remove_stale_versions(&package_dir, &[&dir, "install.json"]);
        }
        Ok(installed)
    }

    fn write_launcher(&self, id: &str, installed: &Installed) -> Result<(), String> {
        let launcher = self.launcher(id);
        if let Some(parent) = launcher.parent() {
            std::fs::create_dir_all(parent).map_err(|error| error.to_string())?;
        }
        let quote = |path: &Path| format!("\"{}\"", path.display());
        #[cfg(not(windows))]
        let script = match installed.spec.runtime {
            Runtime::Node => {
                let program = self.package_dir(id).join("node_modules").join(".bin").join(&installed.spec.command);
                // npm can replace a JS shim with a native executable during postinstall.
                if cfg!(unix) && installed.runner.file_name().is_some_and(|name| name == "node") {
                    let bin = installed.runner.parent().unwrap();
                    format!("#!/bin/sh\nexport PATH={}:\"$PATH\"\nexec {} \"$@\"\n", quote(bin), quote(&program))
                } else {
                    let entry = std::fs::canonicalize(&program).unwrap_or(program);
                    format!("#!/bin/sh\nexec {} {} \"$@\"\n", quote(&installed.runner), quote(&entry))
                }
            }
            Runtime::Uvx => {
                let package = match &installed.spec.version {
                    Some(version) if !installed.spec.package.contains(['=', '@', '<', '>']) => format!("{}=={version}", installed.spec.package),
                    _ => installed.spec.package.clone(),
                };
                format!("#!/bin/sh\nexec {} '{package}' \"$@\"\n", quote(&installed.runner))
            }
            Runtime::Binary => format!("#!/bin/sh\nexec {} \"$@\"\n", quote(&installed.runner)),
        };
        #[cfg(windows)]
        let script = match installed.spec.runtime {
            Runtime::Node => {
                let bin = self.package_dir(id).join("node_modules/.bin").join(&installed.spec.command);
                let cmd = bin.with_extension("cmd");
                let exe = bin.with_extension("exe");
                let program = if cmd.is_file() { cmd } else if exe.is_file() { exe } else { bin };
                format!("@echo off\r\n{} %*\r\n", quote(&program))
            }
            Runtime::Binary => format!("@echo off\r\n{} %*\r\n", quote(&installed.runner)),
            Runtime::Uvx => {
                let mut package = installed.spec.package.clone();
                if let Some(version) = &installed.spec.version && !package.contains(['=', '@', '<', '>']) {
                    package.push_str(&format!("=={version}"));
                }
                format!("@echo off\r\n{} \"{package}\" %*\r\n", quote(&installed.runner))
            }
        };
        let temporary = launcher.with_file_name(format!(".{id}.tmp"));
        std::fs::write(&temporary, script).map_err(|error| error.to_string())?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            std::fs::set_permissions(&temporary, std::fs::Permissions::from_mode(0o755)).map_err(|error| error.to_string())?;
        }
        std::fs::rename(&temporary, &launcher).map_err(|error| error.to_string())
    }

    pub fn uninstall(&self, id: &str) -> Result<(), String> {
        #[cfg(not(target_family = "wasm"))]
        if let Some(provider) = native::provider(id) {
            let _guard = self.lock(id)?;
            return native::uninstall(self, provider).map_err(|error| format!("{error:#}"));
        }
        if !is_valid_agent_id(id) {
            return Err(format!("{id:?} is not a valid agent id"));
        }
        let _guard = self.lock(id)?;
        self.recover(id)?;
        let launcher = self.launcher(id);
        if launcher.exists() {
            std::fs::remove_file(&launcher).map_err(|error| format!("Could not remove the launcher: {error}"))?;
        }
        let rollback = self.rollback_dir(id);
        if rollback.exists() {
            std::fs::remove_dir_all(rollback).map_err(|error| error.to_string())?;
        }
        let dir = self.package_dir(id);
        if dir.exists() {
            std::fs::remove_dir_all(&dir).map_err(|error| format!("Could not remove {}: {error}", dir.display()))?;
        }
        Ok(())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ManagerKind {
    Npm,
    Bun,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Manager {
    pub kind: ManagerKind,
    pub program: PathBuf,
    /// The script `program` runs first: the managed runtime's `npm-cli.js`.
    pub script: Option<PathBuf>,
}

/// The runtimes already on this machine.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Tools {
    pub node: Option<PathBuf>,
    pub npm: Option<PathBuf>,
    pub bun: Option<PathBuf>,
    pub uvx: Option<PathBuf>,
    /// Whether Athas can download its own Node.js when the machine has none (the desktop app).
    pub managed_node: bool,
}

impl Tools {
    pub fn find(search_path: &[PathBuf]) -> Self {
        let find = |name: &str| crate::acp::agents::find_on_path(name, search_path);
        Self { node: find("node"), npm: find("npm"), bun: find("bun"), uvx: find("uvx"), managed_node: cfg!(not(target_family = "wasm")) }
    }

    /// The package manager to install npm packages with, and the runtime to run them with: npm
    /// and node when both are there, else bun for both.
    pub fn node_manager(&self) -> Option<(Manager, PathBuf)> {
        if let (Some(npm), Some(node)) = (&self.npm, &self.node) {
            return Some((Manager { kind: ManagerKind::Npm, program: npm.clone(), script: None }, node.clone()));
        }
        self.bun.as_ref().map(|bun| (Manager { kind: ManagerKind::Bun, program: bun.clone(), script: None }, bun.clone()))
    }

    /// What a runtime-less machine is missing, for the agents list.
    pub fn missing_for(&self, runtime: &Runtime) -> Option<&'static str> {
        match runtime {
            Runtime::Node if self.node_manager().is_none() && !self.managed_node => Some("Needs Node.js or Bun"),
            Runtime::Uvx if self.uvx.is_none() => Some("Needs uv"),
            _ => None,
        }
    }
}

/// Athas's own Node.js and its npm, downloaded into `<data dir>/runtimes` the first time
/// (`NodeRuntime::get_or_install_with_npm`). Blocks; call it off the main thread.
#[cfg(not(target_family = "wasm"))]
fn managed_node() -> Result<(Manager, PathBuf), String> {
    let root = tooling::default_data_dir().ok_or_else(|| "There is no data folder for the Node.js runtime".to_string())?.join("runtimes");
    let node = futures::executor::block_on(tooling::spawn(async move { runtime::NodeRuntime::get_or_install_with_npm(Some(&root)).await.map_err(|error| format!("Could not set up Node.js: {error}")) }))?;
    let script = node.npm_cli_path().ok_or_else(|| "The Node.js runtime is missing npm".to_string())?;
    let program = node.binary_path().clone();
    Ok((Manager { kind: ManagerKind::Npm, program: program.clone(), script: Some(script) }, program))
}

#[cfg(target_family = "wasm")]
fn managed_node() -> Result<(Manager, PathBuf), String> {
    Err("Agents run in the desktop app".into())
}

/// Puts the folders the caller gave on PATH (the managed Node.js) in front of the search path.
#[cfg(not(target_family = "wasm"))]
fn with_search_path(command: &mut Command) {
    let first: Vec<PathBuf> = command
        .get_envs()
        .find(|(key, _)| *key == "PATH")
        .and_then(|(_, value)| value)
        .map(|value| std::env::split_paths(value).collect())
        .unwrap_or_default();
    if let Ok(path) = std::env::join_paths(first.into_iter().chain(crate::acp::agents::search_path())) {
        command.env("PATH", path);
    }
    // An install or a version probe runs for us, not for the user to watch: on Windows `npm` and
    // `node` are console programs, and each would flash or keep a console window of its own (#828).
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt as _;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        command.creation_flags(CREATE_NO_WINDOW);
    }
}

/// Runs an install command, failing with the end of its output when it fails.
pub fn run_command(command: &mut Command) -> Result<(), String> {
    #[cfg(not(target_family = "wasm"))]
    let output = process::output(command, std::time::Duration::from_secs(300))?;
    #[cfg(target_family = "wasm")]
    let output = command.output().map_err(|error| error.to_string())?;
    if output.status.success() {
        return Ok(());
    }
    let stderr = String::from_utf8_lossy(&output.stderr);
    Err(format!("The install failed ({}): {}", output.status, install_failure(&stderr)))
}

/// What to show of a failed install's output. npm says what went wrong on its own `npm error`
/// lines and then dumps the Node error object; the last lines of that dump are a fragment of
/// JavaScript ("path: 'c:' }"), which is what a reader used to be given (#850). Its own lines
/// are taken where there are any, the last few otherwise.
fn install_failure(stderr: &str) -> String {
    let is_npm_error = |line: &str| {
        let line = line.trim_start();
        line.starts_with("npm error") || line.starts_with("npm ERR!") || line.starts_with("error:")
    };
    let strip = |line: &str| line.trim_start().trim_start_matches("npm error").trim_start_matches("npm ERR!").trim().to_string();
    let lines: Vec<&str> = stderr.lines().filter(|line| !line.trim().is_empty()).collect();
    let mut said: Vec<String> = lines
        .iter()
        .filter(|line| is_npm_error(line))
        .map(|line| strip(line))
        .filter(|line| !line.is_empty() && !line.starts_with("A complete log of this run"))
        .collect();
    said.dedup();
    if said.is_empty() {
        return lines.iter().rev().take(3).rev().map(|line| line.trim()).collect::<Vec<_>>().join(" ");
    }
    // The first few say what happened; the rest is where the log went and how to report it.
    said.truncate(3);
    said.join(" ")
}

/// The version of `package` an install left in `dir`, read from its own `package.json`.
fn installed_npm_version(dir: &Path, package: &str) -> Option<String> {
    let manifest = dir.join("node_modules").join(package).join("package.json");
    let text = std::fs::read_to_string(manifest).ok()?;
    let value: Value = serde_json::from_str(&text).ok()?;
    value.get("version")?.as_str().map(str::to_string)
}

/// Runs a command for what it prints; `None` when it cannot run or ends badly.
fn command_output(command: &mut Command) -> Option<String> {
    #[cfg(not(target_family = "wasm"))]
    let output = process::output(command, std::time::Duration::from_secs(25)).ok()?;
    #[cfg(target_family = "wasm")]
    let output = command.output().ok()?;
    output.status.success().then(|| String::from_utf8_lossy(&output.stdout).into_owned())
}

pub fn version_cmp(a: &str, b: &str) -> Ordering {
    fn parse(version: &str) -> Option<semver::Version> {
        let split = version.find(['-', '+']).unwrap_or(version.len());
        let (core, suffix) = version.split_at(split);
        let mut parts = core.split('.').map(|part| part.parse::<u64>().ok());
        let major = parts.next()??;
        let minor = parts.next().unwrap_or(Some(0))?;
        let patch = parts.next().unwrap_or(Some(0))?;
        if parts.next().is_some() {
            return None;
        }
        let normalized = format!("{major}.{minor}.{patch}{suffix}");
        let mut parsed = semver::Version::parse(&normalized).ok()?;
        parsed.build = semver::BuildMetadata::EMPTY;
        Some(parsed)
    }
    parse(a).cmp(&parse(b))
}

/// The newest version npm offers for `package` within `range` (`*` is npm's own latest), never
/// below `floor`. `None` when npm cannot answer — the caller keeps the version the catalog gave,
/// so a machine without a network, or behind a proxy npm cannot reach, installs as before.
///
/// Only npm resolves: bun has no `view` this can rely on, so a bun-only machine installs the
/// range and lets bun pick, and sees no update offered.
pub fn npm_latest(manager: &Manager, package: &str, range: &str, floor: Option<&str>) -> Option<String> {
    if manager.kind != ManagerKind::Npm || !is_valid_npm_name(package) {
        return None;
    }
    // The range reaches a shell-free `Command`, but it still names a package to fetch: anything
    // but a semver range is refused rather than passed on.
    if range.is_empty() || !range.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '+' | '*' | '^' | '~' | '<' | '>' | '=' | '|' | ' ')) {
        return None;
    }
    let target = if range == "*" { package.to_string() } else { format!("{package}@{range}") };
    let mut command = Command::new(&manager.program);
    if let Some(script) = &manager.script {
        command.arg(script);
        // npm's own scripts call `node`: the managed one comes first on PATH.
        if let Some(dir) = manager.program.parent() {
            command.env("PATH", dir);
        }
    }
    command.args(["view", &target, "version", "--json", "--fetch-timeout", "10000", "--fetch-retries", "1", "--fetch-retry-mintimeout", "1000"]);
    let printed = command_output(&mut command)?;
    // One matching version prints as a string, several as an array.
    let newest = match serde_json::from_str::<Value>(printed.trim()).ok()? {
        Value::String(version) if is_exact_version(&version) => Some(version),
        Value::Array(versions) => versions.iter().filter_map(Value::as_str).filter(|v| is_exact_version(v)).max_by(|a, b| version_cmp(a, b)).map(str::to_string),
        _ => None,
    }?;
    match floor {
        // The catalog's version is a floor, never a ceiling: a yanked newest does not downgrade.
        Some(floor) if version_cmp(&newest, floor) == Ordering::Less => None,
        _ => Some(newest),
    }
}

/// The command an install of `id` runs with: its launcher and the arguments that put it into ACP
/// mode. `None` when this app has not installed it.
pub fn managed_command(id: &str) -> Option<crate::acp::agents::AgentCommand> {
    let installs = Installs::new(agents_dir()?);
    let installed = installs.installed(id)?;
    Some(crate::acp::agents::AgentCommand {
        program: installs.launcher(id),
        args: installed.spec.args.clone(),
        env: installed.spec.env.clone().into_iter().collect(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn official_agents_have_unique_ids_and_runnable_install_specs() {
        let mut ids = std::collections::HashSet::new();
        for agent in crate::acp::agents::known_agents() {
            assert!(is_valid_agent_id(&agent.id) && ids.insert(&agent.id), "{}", agent.id);
            let spec = install_from_manifest(agent).0.unwrap_or_else(|| panic!("missing install for {}", agent.id));
            assert!(!spec.command.is_empty());
            assert_eq!(spec.version.as_deref(), agent.install_version());
            if spec.runtime == Runtime::Node {
                assert!(spec.version.as_deref().is_some_and(is_exact_version), "{}", agent.id);
            }
        }
    }

    fn node_agent(id: &str, version: &str) -> CatalogAgent {
        CatalogAgent {
            extension_id: None,
            id: id.into(),
            name: "Test Agent".into(),
            description: None,
            source: Source::Extension,
            install: Some(InstallSpec {
                runtime: Runtime::Node,
                package: "@test/agent".into(),
                version: Some(version.into()),
                // Pinned, so these tests never reach for npm.
                range: None,
                command: "test-agent".into(),
                args: vec!["--acp".into()],
                env: BTreeMap::new(),
                archive: None,
                sha256: None,
            }),
            unavailable: None,
        }
    }

    #[test]
    fn npm_specs_and_ids_are_checked() {
        assert_eq!(split_npm_spec("@scope/name@1.2.3"), ("@scope/name", Some("1.2.3")));
        assert_eq!(split_npm_spec("plain"), ("plain", None));
        assert!(is_valid_npm_name("@agentclientprotocol/claude-agent-acp") && is_valid_npm_name("opencode-ai"));
        assert!(!is_valid_npm_name("--global") && !is_valid_npm_name("git+https://x/y") && !is_valid_npm_name("@scope"));
        assert!(is_exact_version("1.2.3") && is_exact_version("0.1.0-beta.2") && !is_exact_version("^1.0.0") && !is_exact_version("latest"));
        assert!(!is_valid_agent_id("../x") && is_valid_agent_id("gemini-cli"));
    }

    #[test]
    fn install_checks_the_owning_extension_and_runtime() {
        let mut agent = node_agent("sample", "1.0.0");
        agent.extension_id = Some("athas.agent.sample".into());
        let mut settings = settings::Settings::default();
        settings.enterprise_managed_mode = true;
        settings.enterprise_require_extension_allowlist = true;
        settings.enterprise_allowed_extension_ids = vec![agent.id.clone()];
        let mut tools = Tools::default();
        assert!(agent.install_issue(&tools, &settings).unwrap().contains("allowlist"));
        settings.enterprise_allowed_extension_ids.push("athas.agent.sample".into());
        tools.managed_node = false;
        assert!(agent.install_issue(&tools, &settings).unwrap().contains("Node"));
        tools.managed_node = true;
        assert_eq!(agent.install_issue(&tools, &settings), None);
    }

    #[test]
    fn manifest_installs_are_read() {
        let manifest: extensions::AgentContribution = serde_json::from_value(serde_json::json!({
            "id": "qwen-code", "name": "Qwen Code", "binaryName": "qwen", "args": ["--acp"],
            "install": { "runtime": "node", "package": "@qwen-code/qwen-code@0.22.3", "version": "0.22.3", "command": "qwen" }
        }))
        .unwrap();
        let agents = from_extensions(&[("athas.agent.qwen-code".into(), manifest)]);
        let install = agents[0].install.as_ref().unwrap();
        assert_eq!((install.package.as_str(), install.version.as_deref(), install.args.as_slice()), ("@qwen-code/qwen-code", Some("0.22.3"), ["--acp".to_string()].as_slice()));
        // The catalog's version is the floor, and without a range npm's latest is the ceiling.
        assert_eq!(install.range.as_deref(), Some("*"));
    }

    #[test]
    fn a_manifest_range_narrows_what_npm_may_offer() {
        let manifest: extensions::AgentContribution = serde_json::from_value(serde_json::json!({
            "id": "qwen-code", "name": "Qwen Code", "binaryName": "qwen",
            "install": { "runtime": "node", "package": "@qwen-code/qwen-code", "version": "0.22.3", "range": "~0.22", "command": "qwen" }
        }))
        .unwrap();
        let agents = from_extensions(&[("athas.agent.qwen-code".into(), manifest)]);
        assert_eq!(agents[0].install.as_ref().unwrap().range.as_deref(), Some("~0.22"));
    }

    #[test]
    fn versions_order_as_npm_orders_them() {
        let newer = |a: &str, b: &str| version_cmp(a, b) == Ordering::Greater;
        assert!(newer("2026.12.10-5c6ebdc", "2026.12.02-abc"));
        assert!(newer("0.107.0", "0.73.0"), "0.107 is not 0.1 followed by 07");
        assert!(newer("1.0.0", "0.99.9") && newer("1.2.10", "1.2.9"));
        assert!(newer("1.2.3", "1.2.3-beta.1"), "a release outranks its prerelease");
        assert!(newer("1.2.3-beta.10", "1.2.3-beta.2") && newer("1.2.3-beta.2", "1.2.3-alpha.9"));
        assert!(newer("1.2.3-rc.1", "1.2.3-1"), "text outranks a number in a prerelease");
        assert_eq!(version_cmp("1.2.3+build-1", "1.2.3"), Ordering::Equal);
        assert!(!is_exact_version("1.2.3-") && !is_exact_version("1.2.3+bad tag"));
        assert!(!newer("99.99.invalid", "1.0.0"));
        assert_eq!(version_cmp("1.2", "1.2.0"), Ordering::Equal, "a missing part is zero");
    }

    #[test]
    fn npm_is_only_asked_for_something_that_looks_like_a_range() {
        let manager = Manager { kind: ManagerKind::Npm, program: "/nonexistent/npm".into(), script: None };
        // A name or range this did not vet would reach `npm view` as a package to fetch.
        assert_eq!(npm_latest(&manager, "@test/agent", "; rm -rf /", None), None);
        assert_eq!(npm_latest(&manager, "--global", "*", None), None);
        // bun has no `view` to rely on, so it resolves as it installs instead.
        let bun = Manager { kind: ManagerKind::Bun, program: "/nonexistent/bun".into(), script: None };
        assert_eq!(npm_latest(&bun, "@test/agent", "*", None), None);
    }

    #[test]
    #[cfg(unix)]
    fn npm_launcher_runs_native_entry_points_and_preserves_arguments() {
        let dir = tempfile::tempdir().unwrap();
        let installs = Installs::new(dir.path().to_path_buf());
        let bin = dir.path().join("test-agent/node_modules/.bin");
        std::fs::create_dir_all(&bin).unwrap();
        std::os::unix::fs::symlink("/bin/echo", bin.join("test-agent")).unwrap();
        let spec = node_agent("test-agent", "1.0.0").install.unwrap();
        installs.write_launcher("test-agent", &Installed { spec, runner: "/missing/node".into() }).unwrap();
        let output = Command::new(installs.launcher("test-agent")).args(["--acp", "one two"]).output().unwrap();
        assert!(output.status.success());
        assert_eq!(output.stdout, b"--acp one two\n");
    }

    #[cfg(unix)]
    #[test]
    fn native_updates_ignore_retired_adapters_but_require_the_active_binary() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let external = tempfile::tempdir().unwrap();
        let installs = Installs::new(dir.path().to_owned());
        std::fs::create_dir(dir.path().join("bin")).unwrap();
        for native in extensions::catalog::NATIVE_AGENTS {
            let agent = node_agent(native.id, "1.0.0");
            let installed = Installed { spec: agent.install.clone().unwrap(), runner: "node".into() };
            std::fs::write(installs.launcher(native.id), "").unwrap();
            std::fs::create_dir(installs.package_dir(native.id)).unwrap();
            std::fs::write(installs.package_dir(native.id).join("install.json"), serde_json::to_vec(&installed).unwrap()).unwrap();
            assert!(installs.installed(native.id).is_some());
            assert_eq!(installs.state(&agent, &[], None), InstallState::NotInstalled);
            let binary = external.path().join(native.binary);
            std::fs::write(&binary, "").unwrap();
            std::fs::set_permissions(&binary, std::fs::Permissions::from_mode(0o755)).unwrap();
            let path = [external.path().to_owned()];
            assert_eq!(installs.state(&agent, &path, None), InstallState::External(binary));
        }
    }

    #[test]
    fn cached_updates_are_scoped_to_package_and_range_and_can_be_refreshed() {
        let dir = tempfile::tempdir().unwrap();
        let installs = Installs::new(dir.path().to_owned());
        let mut agent = node_agent("test-agent", "1.0.0");
        agent.install.as_mut().unwrap().range = Some("^1".into());
        let installed = Installed { spec: agent.install.clone().unwrap(), runner: "node".into() };
        std::fs::create_dir(dir.path().join("bin")).unwrap();
        std::fs::write(installs.launcher(&agent.id), "").unwrap();
        std::fs::create_dir(installs.package_dir(&agent.id)).unwrap();
        std::fs::write(installs.package_dir(&agent.id).join("install.json"), serde_json::to_vec(&installed).unwrap()).unwrap();
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs();
        let cache = dir.path().join("latest.json");
        let check = |agent: &CatalogAgent, force| {
            let entries = serde_json::json!({"test-agent:@test/agent:^1:1.0.0": [now, "1.2.3"]});
            std::fs::write(&cache, entries.to_string()).unwrap();
            store::latest_versions(Some(&installs), std::slice::from_ref(agent), &Tools::default(), force).0
        };
        assert_eq!(check(&agent, false)["test-agent"].1, "1.2.3");
        assert!(check(&agent, true).is_empty());
        agent.install.as_mut().unwrap().range = Some("~1.0".into());
        assert!(check(&agent, false).is_empty());
        agent.install.as_mut().unwrap().range = Some("^1".into());
        agent.install.as_mut().unwrap().package = "other".into();
        assert!(check(&agent, false).is_empty());
    }

    #[test]
    fn installs_with_the_users_package_manager_and_uninstalls() {
        let dir = tempfile::tempdir().unwrap();
        let installs = Installs::new(dir.path().to_path_buf());
        let agent = node_agent("test-agent", "1.0.0");
        assert!(installs.install(&agent, &Tools::default(), &|_| Ok(())).unwrap_err().contains("needs Node.js"));

        let tools = Tools { node: Some("/usr/bin/node".into()), npm: Some("/usr/bin/npm".into()), ..Default::default() };
        let commands = std::sync::Mutex::new(Vec::new());
        // Stands in for npm: records the command and lays out what npm would.
        let fake_npm = |command: &mut Command| -> Result<(), String> {
            let args: Vec<String> = command.get_args().map(|arg| arg.to_string_lossy().into_owned()).collect();
            let prefix = PathBuf::from(&args[args.iter().position(|arg| arg == "--prefix").unwrap() + 1]);
            let bin = prefix.join("node_modules").join(".bin");
            std::fs::create_dir_all(&bin).unwrap();
            std::fs::write(bin.join("test-agent"), "#!/usr/bin/env node\n").unwrap();
            let package = prefix.join("node_modules/@test/agent");
            std::fs::create_dir_all(&package).unwrap();
            std::fs::write(package.join("package.json"), r#"{"version":"1.0.0"}"#).unwrap();
            commands.lock().unwrap().push(args);
            Ok(())
        };
        let installed = installs.install(&agent, &tools, &fake_npm).unwrap();
        assert_eq!(installed.runner, PathBuf::from("/usr/bin/node"));
        assert!(commands.lock().unwrap()[0].contains(&"@test/agent@1.0.0".to_string()));
        let launcher = std::fs::read_to_string(installs.launcher("test-agent")).unwrap();
        assert!(launcher.contains("/usr/bin") && launcher.contains("test-agent"));
        assert_eq!(installs.state(&agent, &[], None), InstallState::Managed { version: Some("1.0.0".into()), update: None });
        assert_eq!(installs.state(&node_agent("test-agent", "1.1.0"), &[], None), InstallState::Managed { version: Some("1.0.0".into()), update: Some("1.1.0".into()) });
        // What npm offers counts too, and only when it is newer than what is installed.
        assert_eq!(installs.state(&agent, &[], Some("1.4.0")), InstallState::Managed { version: Some("1.0.0".into()), update: Some("1.4.0".into()) });
        assert_eq!(installs.state(&agent, &[], Some("0.9.0")), InstallState::Managed { version: Some("1.0.0".into()), update: None });

        let guard = installs.lock("test-agent").unwrap();
        assert!(installs.uninstall("test-agent").is_err());
        assert!(installs.install(&agent, &tools, &fake_npm).is_err());
        drop(guard);
        std::fs::rename(dir.path().join("test-agent"), dir.path().join(".test-agent-previous")).unwrap();
        std::fs::remove_file(installs.launcher("test-agent")).unwrap();
        installs.recover_all();
        assert_eq!(std::fs::read_to_string(installs.launcher("test-agent")).unwrap(), launcher);
        let newer = node_agent("test-agent", "1.1.0");
        assert!(installs.install(&newer, &tools, &fake_npm).unwrap_err().contains("downgrade"));
        let fake_new = |command: &mut Command| -> Result<(), String> {
            fake_npm(command)?;
            let package = command.get_current_dir().unwrap().join("node_modules/@test/agent/package.json");
            std::fs::write(package, r#"{"version":"1.1.0"}"#).unwrap();
            Ok(())
        };
        installs.install(&newer, &tools, &fake_new).unwrap();
        assert_eq!(installs.rollback_version("test-agent").as_deref(), Some("1.0.0"));
        assert!(installs.rollback("test-agent", "0.9.0").is_err());
        installs.rollback("test-agent", "1.0.0").unwrap();
        assert_eq!(installs.installed("test-agent").unwrap().spec.version.as_deref(), Some("1.0.0"));
        std::fs::create_dir(dir.path().join("bin/.test-agent.tmp")).unwrap();
        assert!(installs.install(&agent, &tools, &fake_npm).is_err());
        assert_eq!(installs.installed("test-agent").unwrap().spec.version.as_deref(), Some("1.0.0"));
        assert_eq!(std::fs::read_to_string(installs.launcher("test-agent")).unwrap(), launcher);
        installs.uninstall("test-agent").unwrap();
        assert_eq!(installs.state(&agent, &[], None), InstallState::NotInstalled);
        assert!(!dir.path().join("test-agent").exists());
    }

    #[test]
    fn a_build_with_no_published_checksum_is_pinned_by_the_first_install() {
        thread_local!(static BUILD: std::cell::RefCell<Vec<u8>> = const { std::cell::RefCell::new(Vec::new()) });
        BUILD.with(|build| *build.borrow_mut() = b"#!/bin/sh\necho devin\n".to_vec());
        fn fake(_: &str, destination: &Path) -> Result<(), String> {
            BUILD.with(|build| std::fs::write(destination, &*build.borrow())).map_err(|error| error.to_string())
        }
        let spec = InstallSpec {
            runtime: Runtime::Binary,
            package: "devin".into(),
            version: Some("1.0.0".into()),
            range: None,
            command: "devin".into(),
            args: Vec::new(),
            env: BTreeMap::new(),
            archive: Some("https://x/devin".into()),
            sha256: None,
        };
        let agent = CatalogAgent {
            extension_id: None,
            id: "devin".into(),
            name: "Devin".into(),
            description: None,
            source: Source::Extension,
            install: Some(spec.clone()),
            unavailable: None,
        };
        // Nothing to check it against, so the user is asked before it is downloaded.
        assert!(agent.unverified_download());

        let dir = tempfile::tempdir().unwrap();
        let mut installs = Installs::new(dir.path().to_path_buf());
        installs.download = fake;
        let installed = installs.install(&agent, &Tools::default(), &|_| Ok(())).unwrap();
        let pinned = installed.spec.sha256.expect("the first install records the hash of what it downloaded");
        assert_eq!(installs.installed("devin").unwrap().spec.sha256.as_deref(), Some(pinned.as_str()), "install.json carries the pin");

        // A newer version downloads again from the same address. The build served there is not
        // the one that was installed, so it is refused and the pin stands.
        BUILD.with(|build| *build.borrow_mut() = b"#!/bin/sh\necho someone-else\n".to_vec());
        let newer = CatalogAgent { install: Some(InstallSpec { version: Some("1.1.0".into()), ..spec }), ..agent.clone() };
        let error = installs.install(&newer, &Tools::default(), &|_| Ok(())).unwrap_err();
        assert!(error.contains("no longer matches"), "{error}");
        assert_eq!(installs.installed("devin").unwrap().spec.sha256.as_deref(), Some(pinned.as_str()));
    }

    #[test]
    fn a_failed_install_leaves_nothing_behind() {
        let dir = tempfile::tempdir().unwrap();
        let installs = Installs::new(dir.path().to_path_buf());
        let tools = Tools { bun: Some("/opt/bun".into()), ..Default::default() };
        let error = installs.install(&node_agent("test-agent", "1.0.0"), &tools, &|_| Err("network down".into())).unwrap_err();
        assert_eq!(error, "network down");
        assert!(installs.installed("test-agent").is_none());
        assert!(!dir.path().join(".test-agent-staging").exists());
        assert!(!dir.path().join("test-agent").exists());
    }
}

#[cfg(test)]
mod install_failure_tests {
    use super::install_failure;

    /// What #850 was given to go on, and what it should have been given.
    #[test]
    fn npms_own_words_are_shown_not_the_tail_of_its_error_dump() {
        let stderr = "npm error code ENOENT\n\
npm error syscall spawn c:\n\
npm error path c:\n\
npm error errno -4058\n\
npm error enoent spawn c: ENOENT\n\
npm error enoent This is related to npm not being able to find a file.\n\
npm error A complete log of this run can be found in: C:\\Users\\x\\AppData\\Local\\npm-cache\\_logs\\x.log\n\
{\n\
  errno: -4058,\n\
  code: 'ENOENT',\n\
  syscall: 'spawn c:',\n\
  path: 'c:'\n\
}\n\
nodejs v24.15.0\n";
        let shown = install_failure(stderr);
        assert!(shown.starts_with("code ENOENT"), "{shown}");
        assert!(shown.contains("spawn c:"), "{shown}");
        // Not the fragment of JavaScript the reader used to be left with.
        assert!(!shown.contains("path: 'c:'"), "{shown}");
        assert!(!shown.contains('}'), "{shown}");
        assert!(!shown.contains("A complete log"), "{shown}");
    }

    /// A failure that says nothing in npm's voice still shows its last words.
    #[test]
    fn output_without_npms_prefix_falls_back_to_its_last_lines() {
        assert_eq!(install_failure("bun install failed\nno such package\n"), "bun install failed no such package");
        assert_eq!(install_failure(""), "");
    }
}
