//! Which program runs a session's agent: one this app installed (`agent_registry`, under
//! `dev.athas.gpui/agents/`), one the Tauri app installed under its data directory
//! (`tools/acp/<id>`, a launcher script), or the agent's program on `PATH`.
//!
//! Ported from `crates/ai/src/acp/config.rs` and the agent manifests in
//! `extensions/official/*/extension.json`.

use std::collections::HashMap;
#[cfg(not(target_family = "wasm"))]
use std::path::Path;
use std::path::PathBuf;
use std::sync::{OnceLock, PoisonError, RwLock};

use extensions::AgentContribution;

pub fn known_agents() -> &'static [AgentContribution] {
    static AGENTS: OnceLock<Vec<AgentContribution>> = OnceLock::new();
    AGENTS.get_or_init(|| {
        extensions::Catalog::bundled()
            .entries()
            .iter()
            .flat_map(|entry| entry.manifest.agents().cloned())
            .collect()
    })
}

#[cfg(not(target_family = "wasm"))]
fn min_version(agent: &AgentContribution) -> Option<&str> {
    match agent.id.as_str() {
        "gemini-cli" | "github-copilot-cli" => agent.install_version(),
        _ => None,
    }
}

fn install_hint(agent: &AgentContribution) -> String {
    if let Some(install) = &agent.install
        && install["runtime"] == "node"
        && let Some(package) = install["package"].as_str()
    {
        return format!("npm install -g {}", crate::agent_registry::split_npm_spec(package).0);
    }
    format!("Install {} from Integrations", agent.name)
}

pub fn launch_args(agent: &AgentContribution, platform: Option<&str>) -> Vec<String> {
    platform.and_then(|key| agent.args_by_platform.get(key)).unwrap_or(&agent.args).clone()
}

/// The catalog id behind a session's agent id. Sessions made before Athas moved Claude to ACP say
/// `claude-code`, the terminal integration's id; the workbench still starts sessions with it.
pub fn catalog_id(agent: &str) -> &str {
    match agent {
        "claude-code" | "claude" => "claude-acp",
        "gemini" => "gemini-cli",
        "antigravity" => "antigravity-acp",
        "codex-cli" => "codex-acp",
        other => other,
    }
}

pub fn known_agent(agent: &str) -> Option<&'static AgentContribution> {
    let id = catalog_id(agent);
    known_agents().iter().find(|known| known.id == id)
}

/// How an agent reads: the name the agent picker lists it under and its extension's icon.
/// The bundled manifest says how to launch an agent, the catalog says how to show it.
#[derive(serde::Deserialize)]
pub struct CatalogMark {
    pub name: String,
    /// The icon the extension gave it, under `assets/`.
    pub icon: Option<String>,
    /// Whether that icon is a one-colour glyph the UI tints, rather than artwork.
    pub monochrome: bool,
}

fn bundled_marks() -> &'static HashMap<String, CatalogMark> {
    static MARKS: OnceLock<HashMap<String, CatalogMark>> = OnceLock::new();
    MARKS.get_or_init(|| serde_json::from_str(include_str!("../../../../assets/extensions/agent-marks.json")).expect("valid agent artwork"))
}

static REGISTRY_NAMES: RwLock<Option<HashMap<String, String>>> = RwLock::new(None);

/// Tells the labels what the agent registry just loaded, so an agent reads the same in the
/// picker, the composer's chip and the history.
pub fn set_registry_names(names: HashMap<String, String>) {
    *REGISTRY_NAMES.write().unwrap_or_else(PoisonError::into_inner) = Some(names);
}

fn registry_name(id: &str) -> Option<String> {
    REGISTRY_NAMES.read().unwrap_or_else(PoisonError::into_inner).as_ref()?.get(id).cloned()
}

/// What the catalog knows about an agent, by any of its ids.
pub fn catalog_mark(agent: &str) -> Option<&'static CatalogMark> {
    bundled_marks().get(catalog_id(agent))
}

/// A readable name for an agent id: the catalog's, else the launch table's, else the id itself.
pub fn display_name(agent: &str) -> String {
    let id = catalog_id(agent);
    if !cfg!(target_family = "wasm") {
        if crate::codex::is_codex(agent) {
            return crate::codex::NAME.into();
        }
        if let Some(native) = extensions::catalog::NATIVE_AGENTS.iter().find(|native| native.id == id) {
            return native.name.into();
        }
    }
    if let Some(name) = registry_name(id).or_else(|| catalog_mark(agent).map(|mark| mark.name.clone())) {
        return name;
    }
    match known_agent(agent) {
        Some(known) => known.name.to_string(),
        None => {
            let mut name = String::new();
            for (index, word) in agent.split(['-', '_']).filter(|word| !word.is_empty()).enumerate() {
                if index > 0 {
                    name.push(' ');
                }
                let mut chars = word.chars();
                if let Some(first) = chars.next() {
                    name.extend(first.to_uppercase());
                    name.push_str(chars.as_str());
                }
            }
            name
        }
    }
}

/// How to start an agent.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AgentCommand {
    pub program: PathBuf,
    pub args: Vec<String>,
    pub env: Vec<(String, String)>,
}

/// Where an agent's program was looked for, and what was found.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Resolution {
    Found(AgentCommand),
    NotInstalled { name: String, hint: String },
    /// A copy on `PATH` that is older than the release whose program speaks ACP. Running it
    /// prints usage and exits, so it is caught here rather than reaching the user as a closed
    /// connection and a line of the program's help.
    TooOld { name: String, program: PathBuf, installed: String, needed: String, hint: String },
}

/// A version as a program prints it ("codex-cli 0.163.0", "GitHub Copilot CLI 1.0.125."), as a
/// number alone.
pub fn version_number(printed: &str) -> Option<String> {
    let word = printed.split_whitespace().find(|word| word.starts_with(|first: char| first.is_ascii_digit()) && word.contains('.'))?;
    let number = word.trim_matches(|character: char| !character.is_ascii_alphanumeric());
    (!number.is_empty()).then(|| number.to_string())
}

/// What `program --version` prints, remembered for the copy at that path: a session start should
/// not wait on a program the app has already asked.
#[cfg(not(target_family = "wasm"))]
pub fn program_version(program: &Path) -> Option<String> {
    use std::sync::Mutex;
    static READ: Mutex<Option<HashMap<PathBuf, Option<String>>>> = Mutex::new(None);
    let stamp = std::fs::metadata(program).ok().and_then(|data| data.modified().ok());
    let key = PathBuf::from(format!("{}#{stamp:?}", program.display()));
    if let Some(found) = READ.lock().unwrap_or_else(std::sync::PoisonError::into_inner).as_ref().and_then(|read| read.get(&key)) {
        return found.clone();
    }
    let printed = crate::agent_registry::process::output(crate::background_command(program).arg("--version"), std::time::Duration::from_secs(8))
        .ok()
        .map(|output| format!("{}{}", String::from_utf8_lossy(&output.stdout), String::from_utf8_lossy(&output.stderr)));
    let version = printed.as_deref().and_then(version_number);
    if version.is_some() {
        READ.lock().unwrap_or_else(std::sync::PoisonError::into_inner).get_or_insert_with(HashMap::new).insert(key, version.clone());
    }
    version
}

/// What to say about a copy on `PATH` that is too old to speak ACP.
pub fn too_old_hint(known: &AgentContribution, installed: &str, needed: &str) -> String {
    format!(
        "The {} on your PATH is {installed}, and ACP needs {needed} or newer. Update it with `{}`, or install {} from Integrations and Athas will run its own copy.",
        known.binary_name, install_hint(known), known.name
    )
}

#[cfg(not(target_family = "wasm"))]
pub(crate) enum ExternalProgram {
    Launcher(PathBuf),
    Path(PathBuf, &'static AgentContribution),
}

#[cfg(not(target_family = "wasm"))]
pub(crate) fn external_program(id: &str, search_path: &[PathBuf]) -> Option<ExternalProgram> {
    if let Some(launcher) = athas_data_dirs().iter().find_map(|dir| managed_launcher(dir, id)) {
        return Some(ExternalProgram::Launcher(launcher));
    }
    let known = known_agent(id)?;
    find_on_path(&known.binary_name, search_path).map(|path| ExternalProgram::Path(path, known))
}

#[cfg(not(target_family = "wasm"))]
/// Finds the program for `agent`: `ATHAS_AGENT_COMMAND` (a whole command line, for development),
/// then this app's install, then the Tauri app's, then the agent's program on `PATH`.
pub fn resolve(agent: &str) -> Resolution {
    if let Ok(command) = std::env::var("ATHAS_AGENT_COMMAND") {
        let mut parts = command.split_whitespace().map(str::to_string);
        if let Some(program) = parts.next() {
            return Resolution::Found(AgentCommand { program: program.into(), args: parts.collect(), env: Vec::new() });
        }
    }
    let id = catalog_id(agent);
    if id == "antigravity-acp" {
        return antigravity_command(crate::native_cli::Provider::Antigravity.resolve());
    }
    if let Some(command) = crate::agent_registry::managed_command(id) {
        return Resolution::Found(command);
    }
    let program = match external_program(id, &search_path()) {
        None => return Resolution::NotInstalled {
            name: display_name(agent),
            hint: known_agent(id).map(install_hint).unwrap_or_else(|| format!("Install {} from Integrations.", display_name(agent))),
        },
        Some(ExternalProgram::Launcher(path)) => path,
        Some(ExternalProgram::Path(program, known)) => {
            // Only a copy the user installed is checked: what Athas installs is current by
            // definition, and the check costs a process.
            if let Some(needed) = min_version(known) {
                let installed = program_version(&program);
                if let Some(installed) = installed.filter(|installed| crate::agent_registry::version_cmp(installed, needed) == std::cmp::Ordering::Less) {
                    let hint = too_old_hint(known, &installed, needed);
                    return Resolution::TooOld { name: display_name(agent), program, installed, needed: needed.to_string(), hint };
                }
            }
            program
        }
    };
    let known = known_agent(id);
    let args = known.map(|agent| launch_args(agent, crate::agent_registry::binary::manifest_platform())).unwrap_or_default();
    let env = known.map(|agent| agent.env_vars.clone().into_iter().collect()).unwrap_or_default();
    Resolution::Found(AgentCommand { program, args, env })
}

#[cfg(not(target_family = "wasm"))]
fn antigravity_command(program: Option<PathBuf>) -> Resolution {
    match program {
        Some(program) => Resolution::Found(AgentCommand { program, args: vec!["acp".into()], env: Vec::new() }),
        None => Resolution::NotInstalled {
            name: display_name("antigravity-acp"),
            hint: crate::native_cli::Provider::Antigravity.hint(),
        },
    }
}

#[cfg(not(target_family = "wasm"))]
/// Athas's data directories, the release build's first.
pub(crate) fn athas_data_dirs() -> Vec<PathBuf> {
    let Some(base) = dirs::data_dir() else { return Vec::new() };
    let mut dirs: Vec<PathBuf> = ["com.code.athas", "com.code.athas.preview", "com.code.athas.alpha", "com.code.athas.dev"]
        .iter()
        .map(|name| base.join(name))
        .collect();
    if let Ok(entries) = std::fs::read_dir(&base) {
        let mut others: Vec<PathBuf> = entries
            .flatten()
            .map(|entry| entry.path())
            .filter(|path| {
                path.file_name()
                    .and_then(|name| name.to_str())
                    .is_some_and(|name| name.starts_with("com.code.athas.") && !dirs.contains(path))
            })
            .collect();
        others.sort();
        dirs.extend(others);
    }
    dirs
}

#[cfg(not(target_family = "wasm"))]
/// The launcher Athas wrote for `id` under `data_dir`, when it and what it runs still exist.
pub fn managed_launcher(data_dir: &Path, id: &str) -> Option<PathBuf> {
    let name = if cfg!(windows) { format!("{id}.cmd") } else { id.to_string() };
    let path = data_dir.join("tools").join("acp").join(name);
    if !path.is_file() {
        return None;
    }
    let script = std::fs::read_to_string(&path).ok()?;
    launcher_targets_exist(&script).then_some(path)
}

#[cfg(not(target_family = "wasm"))]
/// Whether every absolute path a launcher script quotes exists. Launchers are one `exec` line
/// naming a runtime and an entry point, which an uninstall or a cleared cache can remove.
fn launcher_targets_exist(script: &str) -> bool {
    let mut quoted = Vec::new();
    for quote in ['\'', '"'] {
        let mut parts = script.split(quote);
        parts.next();
        while let Some(inside) = parts.next() {
            quoted.push(inside.to_string());
            parts.next();
        }
    }
    quoted.iter().map(Path::new).filter(|path| path.is_absolute()).all(Path::exists)
}

#[cfg(not(target_family = "wasm"))]
/// `PATH` with the places a GUI launch leaves out: Homebrew, `/usr/local`, user bins. Those are
/// Unix places; on Windows a rooted path with no drive is not one, so only the user's own
/// folders are added there.
pub fn search_path() -> Vec<PathBuf> {
    let mut dirs: Vec<PathBuf> = std::env::var_os("PATH").map(|path| std::env::split_paths(&path).collect()).unwrap_or_default();
    let mut extra: Vec<PathBuf> = Vec::new();
    for key in ["PNPM_HOME", "NVM_SYMLINK"] {
        extra.extend(std::env::var_os(key).map(PathBuf::from).filter(|path| path.is_absolute()));
    }
    #[cfg(windows)]
    for (key, folder) in [("APPDATA", "npm"), ("LOCALAPPDATA", "pnpm"), ("ProgramFiles", "nodejs")] {
        if let Some(root) = std::env::var_os(key).map(PathBuf::from).filter(|path| path.is_absolute()) {
            extra.push(root.join(folder));
        }
    }
    #[cfg(not(windows))]
    extra.extend([PathBuf::from("/opt/homebrew/bin"), PathBuf::from("/usr/local/bin")]);
    if let Some(home) = dirs::home_dir() {
        #[cfg(windows)]
        extra.extend(["scoop/shims", "AppData/Local/Microsoft/WinGet/Links"].map(|dir| home.join(dir)));
        #[cfg(not(windows))]
        extra.extend([".asdf/shims", ".local/share/pnpm", "Library/pnpm", ".nvm/current/bin"].map(|dir| home.join(dir)));
        extra.extend([".local/bin", ".local/share/mise/shims", ".bun/bin", ".npm-global/bin", ".volta/bin", ".cargo/bin"].map(|dir| home.join(dir)));
    }
    for dir in extra {
        if !dirs.contains(&dir) {
            dirs.push(dir);
        }
    }
    dirs
}

/// Only direct executables and command wrappers can be launched by the process host.
#[cfg(windows)]
fn executable_endings() -> Vec<String> {
    let listed = std::env::var("PATHEXT").unwrap_or_default();
    let mut endings: Vec<String> = listed.split(';').map(|ending| ending.trim().to_lowercase()).filter(|ending| matches!(ending.as_str(), ".com" | ".exe" | ".bat" | ".cmd")).collect();
    for suffix in [".exe", ".cmd", ".bat", ".com"] {
        if !endings.iter().any(|ext| ext == suffix) {
            endings.push(suffix.into());
        }
    }
    endings
}

/// The program named `binary` in one of `dirs`.
///
/// On Windows a program is its name and an ending: a Node.js install has `node.exe` and
/// `npm.cmd`, and the bare `npm` beside them is the shell script for MSYS, which Windows cannot
/// run. Looking for the bare name alone found that script and never found `node` at all, so
/// every machine looked like it had no Node.js (#850).
#[cfg(not(target_family = "wasm"))]
pub fn find_on_path(binary: &str, dirs: &[PathBuf]) -> Option<PathBuf> {
    #[cfg(windows)]
    {
        let endings = executable_endings();
        return dirs.iter().find_map(|dir| {
            let base = dir.join(binary);
            // A name that already ends in one of them is taken as it is.
            if endings.iter().any(|ending| binary.to_lowercase().ends_with(ending)) {
                return is_executable(&base).then_some(base);
            }
            endings.iter().map(|ending| dir.join(format!("{binary}{ending}"))).find(|candidate| is_executable(candidate))
        });
    }
    #[cfg(not(windows))]
    dirs.iter().map(|dir| dir.join(binary)).find(|candidate| is_executable(candidate))
}

/// The browser runs no local programs; agents run on the workspace server.
#[cfg(target_family = "wasm")]
pub fn search_path() -> Vec<PathBuf> {
    Vec::new()
}

#[cfg(target_family = "wasm")]
pub fn find_on_path(_: &str, _: &[PathBuf]) -> Option<PathBuf> {
    None
}

#[cfg(not(target_family = "wasm"))]
fn is_executable(path: &Path) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        path.metadata().is_ok_and(|meta| meta.is_file() && meta.permissions().mode() & 0o111 != 0)
    }
    #[cfg(not(unix))]
    {
        path.is_file()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(not(target_family = "wasm"))]
    #[test]
    fn antigravity_uses_acp_for_interactive_permissions() {
        let program = PathBuf::from("Agent Tools/agy");
        let Resolution::Found(command) = antigravity_command(Some(program.clone())) else { panic!("missing agy") };
        assert_eq!(command.program, program);
        assert_eq!(command.args, ["acp"]);
        assert!(matches!(antigravity_command(None), Resolution::NotInstalled { .. }));
    }

    /// The search path is for places a GUI launch misses; a rooted Unix path is not one of them
    /// on Windows, where it would read against whichever drive happens to be current.
    #[test]
    fn the_search_path_only_adds_unix_places_on_unix() {
        let dirs = search_path();
        let unix_only = [Path::new("/opt/homebrew/bin"), Path::new("/usr/local/bin")];
        let present = dirs.iter().any(|dir| unix_only.contains(&dir.as_path()));
        assert_eq!(present, cfg!(not(windows)), "{dirs:?}");
        // The machine's own PATH is kept whichever platform this is.
        for dir in std::env::var_os("PATH").map(|path| std::env::split_paths(&path).collect::<Vec<_>>()).unwrap_or_default() {
            assert!(dirs.contains(&dir), "{dir:?} left the search path");
        }
    }

    /// A program is its name plus an ending on Windows, and the bare name everywhere else.
    #[test]
    fn a_program_is_found_by_the_name_the_platform_runs_it_by() {
        let dir = tempfile::tempdir().unwrap();
        let bare = dir.path().join("npm");
        std::fs::write(&bare, "#!/bin/sh\n").unwrap();
        let dirs = vec![dir.path().to_path_buf()];

        if cfg!(windows) {
            // The MSYS shell script beside npm.cmd is not something Windows can run.
            assert_eq!(find_on_path("npm", &dirs), None);
            let cmd = dir.path().join("npm.cmd");
            std::fs::write(&cmd, "@echo off\n").unwrap();
            assert_eq!(find_on_path("npm", &dirs), Some(cmd.clone()));
            // A name that already carries its ending is taken as it is.
            assert_eq!(find_on_path("npm.cmd", &dirs), Some(cmd));
            // And a Node.js install has node.exe, never a bare `node`.
            assert_eq!(find_on_path("node", &dirs), None);
            let exe = dir.path().join("node.exe");
            std::fs::write(&exe, "MZ").unwrap();
            assert_eq!(find_on_path("node", &dirs), Some(exe));
        } else {
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                std::fs::set_permissions(&bare, std::fs::Permissions::from_mode(0o755)).unwrap();
            }
            assert_eq!(find_on_path("npm", &dirs), Some(bare));
            assert_eq!(find_on_path("node", &dirs), None);
        }
    }

    #[test]
    fn native_cli_names_resolve_in_paths_with_spaces_and_unicode() {
        let temp = tempfile::tempdir().unwrap();
        let bin = temp.path().join("Örnek Kullanıcı");
        std::fs::create_dir(&bin).unwrap();
        for native in extensions::catalog::NATIVE_AGENTS {
            let program = bin.join(native.binary).with_extension(if cfg!(windows) { "exe" } else { "" });
            let paths = std::slice::from_ref(&bin);
            assert!(find_on_path(native.binary, paths).is_none());
            std::fs::write(&program, b"test").unwrap();
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                assert!(find_on_path(native.binary, paths).is_none());
                std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).unwrap();
            }
            assert_eq!(find_on_path(native.binary, paths), Some(program));
        }
    }

    #[test]
    fn legacy_claude_ids_keep_their_catalog_metadata() {
        assert_eq!(catalog_id("claude-code"), "claude-acp");
        assert_eq!(known_agent("claude-code").unwrap().binary_name, "claude-agent-acp");
        assert_eq!(display_name("claude-code"), "Claude Code");
        assert_eq!(display_name("antigravity"), "Google Antigravity");
        assert_eq!(display_name("my-agent"), "My Agent");
    }

    #[test]
    fn legacy_codex_sessions_show_the_native_name_and_keep_remote_metadata() {
        assert_eq!(display_name("codex"), "Codex");
        assert_eq!(display_name("codex-acp"), "Codex");
        assert!(known_agent("codex").is_none());
        assert_eq!(known_agent("codex-acp").unwrap().binary_name, "codex-acp");
    }

    #[test]
    fn the_catalog_names_every_agent_it_ships() {
        // The picker lists the catalog's name; so must the composer's chip and the history.
        assert_eq!(display_name("antigravity-acp"), "Google Antigravity");
        for known in known_agents() {
            let mark = bundled_marks().get(&known.id).unwrap_or_else(|| panic!("the catalog ships {}", known.id));
            assert_eq!(mark.name, known.name, "{}", known.id);
        }
        for (id, mark) in bundled_marks() {
            let icon = mark.icon.as_ref().unwrap_or_else(|| panic!("{id} has no icon"));
            assert!(std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets").join(icon).exists(), "{icon}");
        }
    }

    #[test]
    fn a_program_too_old_for_acp_is_told_apart_from_one_that_is_missing() {
        // What the programs actually print.
        assert_eq!(version_number("codex-cli 0.163.0"), Some("0.163.0".into()));
        assert_eq!(version_number("GitHub Copilot CLI 1.0.125.\nRun 'copilot update'"), Some("1.0.125".into()));
        assert_eq!(version_number("0.6.1"), Some("0.6.1".into()));
        assert_eq!(version_number("no version here"), None);
        let gemini = known_agent("gemini-cli").unwrap();
        let hint = too_old_hint(gemini, "0.6.1", "0.58.0");
        assert!(hint.contains("The gemini on your PATH is 0.6.1"), "{hint}");
        assert!(hint.contains("npm install -g @google/gemini-cli"), "{hint}");
    }

    #[test]
    fn platform_arguments_are_shared_by_installs_and_path_launches() {
        let agent = known_agent("antigravity-acp").unwrap();
        assert_eq!(agent.binary_name, "agy_acp_server");
        assert_eq!(launch_args(agent, Some("linux-x64")), ["--uid="]);
        assert_eq!(launch_args(agent, None), agent.args);
        assert!(min_version(known_agent("gemini").unwrap()).is_some());
        assert_eq!(launch_args(known_agent("qwen-code").unwrap(), None), ["--acp", "--experimental-skills"]);
    }

    #[test]
    fn launchers_whose_targets_are_gone_are_skipped() {
        let dir = tempfile::tempdir().unwrap();
        let acp = dir.path().join("tools").join("acp");
        std::fs::create_dir_all(&acp).unwrap();
        let target = dir.path().join("agent-binary");
        std::fs::write(&target, "").unwrap();
        let launcher = |id: &str| acp.join(if cfg!(windows) { format!("{id}.cmd") } else { id.to_owned() });
        let script = |path: &Path| {
            if cfg!(windows) {
                format!("@echo off\r\n\"{}\" %*\r\n", path.display())
            } else {
                format!("#!/bin/sh\nexec '{}' \"$@\"\n", path.display())
            }
        };
        std::fs::write(launcher("good"), script(&target)).unwrap();
        std::fs::write(launcher("stale"), script(&dir.path().join("missing binary"))).unwrap();
        assert_eq!(managed_launcher(dir.path(), "good"), Some(launcher("good")));
        assert_eq!(managed_launcher(dir.path(), "stale"), None);
        assert_eq!(managed_launcher(dir.path(), "missing"), None);
    }

    #[cfg(unix)]
    #[test]
    fn finds_executables_on_the_search_path() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let program = dir.path().join("agent");
        std::fs::write(&program, "#!/bin/sh\n").unwrap();
        assert_eq!(find_on_path("agent", &[dir.path().to_path_buf()]), None);
        std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).unwrap();
        assert_eq!(find_on_path("agent", &[dir.path().to_path_buf()]), Some(program));
    }
}
