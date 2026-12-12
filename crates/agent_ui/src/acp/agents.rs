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

/// An agent Athas knows how to launch.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct KnownAgent {
    /// The id Athas's agent catalog uses, and the launcher's file name.
    pub id: &'static str,
    pub name: &'static str,
    /// The program's name on `PATH`.
    pub binary: &'static str,
    /// Arguments that put the program into ACP mode.
    pub args: &'static [&'static str],
    /// How to install it, for the "not installed" state.
    pub install_hint: &'static str,
    /// The oldest release whose program understands `args`. A copy on `PATH` older than this
    /// prints its usage and exits, which reaches the user as "the agent closed the connection";
    /// it is the version the shipped extension manifest asks for.
    pub min_version: Option<&'static str>,
}

pub const KNOWN_AGENTS: &[KnownAgent] = &[
    KnownAgent {
        id: "claude-acp",
        name: "Claude Agent",
        binary: "claude-agent-acp",
        args: &[],
        install_hint: "npm install -g @agentclientprotocol/claude-agent-acp",
        min_version: None,
    },
    KnownAgent {
        id: "gemini-cli",
        name: "Gemini CLI",
        binary: "gemini",
        args: &["--acp"],
        install_hint: "npm install -g @google/gemini-cli",
        min_version: Some("0.58.0"),
    },
    KnownAgent {
        id: "github-copilot-cli",
        name: "GitHub Copilot",
        binary: "copilot",
        args: &["--acp"],
        install_hint: "npm install -g @github/copilot",
        min_version: Some("1.0.82"),
    },
    KnownAgent {
        id: "opencode",
        name: "OpenCode",
        binary: "opencode",
        args: &["acp"],
        install_hint: "npm install -g opencode-ai",
        min_version: None,
    },
    KnownAgent {
        id: "kimi-cli",
        name: "Kimi CLI",
        binary: "kimi",
        args: &["acp"],
        install_hint: "Install the Kimi CLI from github.com/MoonshotAI/kimi-cli",
        min_version: None,
    },
    KnownAgent {
        id: "qwen-code",
        name: "Qwen Code",
        binary: "qwen",
        args: &["--acp", "--experimental-skills"],
        install_hint: "npm install -g @qwen-code/qwen-code",
        min_version: None,
    },
    KnownAgent {
        id: "cursor",
        name: "Cursor",
        binary: "agent",
        args: &["acp"],
        install_hint: "curl https://cursor.com/install -fsS | bash",
        min_version: None,
    },
];

/// The catalog id behind a session's agent id. Sessions made before Athas moved Claude to ACP say
/// `claude-code`, the terminal integration's id; the workbench still starts sessions with it.
pub fn catalog_id(agent: &str) -> &str {
    match agent {
        "claude-code" | "claude" => "claude-acp",
        "gemini" => "gemini-cli",
        "codex" | "codex-cli" => "codex-acp",
        other => other,
    }
}

pub fn known_agent(agent: &str) -> Option<&'static KnownAgent> {
    let id = catalog_id(agent);
    KNOWN_AGENTS.iter().find(|known| known.id == id)
}

/// How an agent reads: the name the agent picker lists it under and its extension's icon.
/// `KNOWN_AGENTS` says how to launch an agent, the catalog says how to show it.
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
    let printed = crate::background_command(program)
        .arg("--version")
        .output()
        .ok()
        .map(|output| format!("{}{}", String::from_utf8_lossy(&output.stdout), String::from_utf8_lossy(&output.stderr)));
    let version = printed.as_deref().and_then(version_number);
    READ.lock().unwrap_or_else(std::sync::PoisonError::into_inner).get_or_insert_with(HashMap::new).insert(key, version.clone());
    version
}

/// What to say about a copy on `PATH` that is too old to speak ACP.
pub fn too_old_hint(known: &KnownAgent, installed: &str, needed: &str) -> String {
    format!(
        "The {} on your PATH is {installed}, and ACP needs {needed} or newer. Update it with `{}`, or install {} from Integrations and Athas will run its own copy.",
        known.binary, known.install_hint, known.name
    )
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
    if let Some(command) = crate::agent_registry::managed_command(id) {
        return Resolution::Found(command);
    }
    let known = known_agent(agent);
    let args: Vec<String> = known.map(|known| known.args.iter().map(|arg| arg.to_string()).collect()).unwrap_or_default();
    if let Some(launcher) = athas_data_dirs().iter().find_map(|dir| managed_launcher(dir, id)) {
        return Resolution::Found(AgentCommand { program: launcher, args, env: Vec::new() });
    }
    if let Some((known, program)) = known.and_then(|known| Some((known, find_on_path(known.binary, &search_path())?))) {
        // Only a copy the user installed is checked: what Athas installs is current by
        // definition, and the check costs a process.
        if let Some(needed) = known.min_version {
            let installed = program_version(&program);
            if let Some(installed) = installed.filter(|installed| crate::agent_registry::version_cmp(installed, needed) == std::cmp::Ordering::Less) {
                let hint = too_old_hint(known, &installed, needed);
                return Resolution::TooOld { name: display_name(agent), program, installed, needed: needed.to_string(), hint };
            }
        }
        return Resolution::Found(AgentCommand { program, args, env: Vec::new() });
    }
    Resolution::NotInstalled {
        name: display_name(agent),
        hint: known.map(|known| known.install_hint.to_string()).unwrap_or_else(|| {
            format!("Install the {} agent from Athas's agent settings, or put it on PATH.", display_name(agent))
        }),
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
    quoted.iter().filter(|text| text.starts_with('/')).all(|path| Path::new(path).exists())
}

#[cfg(not(target_family = "wasm"))]
/// `PATH` with the places a GUI launch leaves out: Homebrew, `/usr/local`, user bins. Those are
/// Unix places; on Windows a rooted path with no drive is not one, so only the user's own
/// folders are added there.
pub fn search_path() -> Vec<PathBuf> {
    let mut dirs: Vec<PathBuf> = std::env::var_os("PATH").map(|path| std::env::split_paths(&path).collect()).unwrap_or_default();
    let mut extra: Vec<PathBuf> = Vec::new();
    #[cfg(not(windows))]
    extra.extend([PathBuf::from("/opt/homebrew/bin"), PathBuf::from("/usr/local/bin")]);
    if let Some(home) = dirs::home_dir() {
        extra.extend([".local/bin", ".bun/bin", ".npm-global/bin", ".volta/bin", ".cargo/bin"].map(|dir| home.join(dir)));
    }
    for dir in extra {
        if !dirs.contains(&dir) {
            dirs.push(dir);
        }
    }
    dirs
}

/// The endings Windows runs a program by, newest `PATHEXT` first. A bare name is tried first so
/// an extensionless program still wins where there is one.
#[cfg(windows)]
fn executable_endings() -> Vec<String> {
    let listed = std::env::var("PATHEXT").unwrap_or_default();
    let mut endings: Vec<String> = listed.split(';').map(|ending| ending.trim().to_lowercase()).filter(|ending| ending.starts_with('.')).collect();
    if endings.is_empty() {
        endings = [".com", ".exe", ".bat", ".cmd"].map(str::to_string).to_vec();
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
    fn claude_code_sessions_run_the_claude_acp_agent() {
        assert_eq!(catalog_id("claude-code"), "claude-acp");
        assert_eq!(known_agent("claude-code").unwrap().binary, "claude-agent-acp");
        assert_eq!(display_name("claude-code"), "Claude Agent");
        assert_eq!(display_name("my-agent"), "My Agent");
    }

    #[test]
    fn the_catalog_names_every_agent_it_ships() {
        // The picker lists the catalog's name; so must the composer's chip and the history.
        assert_eq!(display_name("antigravity-acp"), "Google Antigravity");
        for known in KNOWN_AGENTS {
            let mark = bundled_marks().get(known.id).unwrap_or_else(|| panic!("the catalog ships {}", known.id));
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
    fn the_shipped_manifests_and_the_launch_table_agree() {
        // Two places say how an agent starts; they have to say the same thing, and the version
        // the table refuses to run below must be one the catalog would install.
        let catalog: HashMap<String, extensions::AgentContribution> = extensions::Catalog::fixture()
            .entries()
            .iter()
            .flat_map(|entry| entry.manifest.agents().map(|agent| (agent.id.clone(), agent.clone())).collect::<Vec<_>>())
            .collect();
        for known in KNOWN_AGENTS {
            let agent = catalog.get(known.id).unwrap_or_else(|| panic!("the catalog ships {}", known.id));
            assert_eq!(agent.args, known.args, "{} args", known.id);
            assert_eq!(agent.binary_name, known.binary, "{} binary", known.id);
            let Some(needed) = known.min_version else { continue };
            let pinned = agent.install.as_ref().and_then(|install| install.get("version")).and_then(|version| version.as_str());
            let pinned = pinned.unwrap_or_else(|| panic!("{} asks for {needed} but installs nothing", known.id));
            assert_ne!(crate::agent_registry::version_cmp(needed, pinned), std::cmp::Ordering::Greater, "{} asks for {needed} but installs {pinned}", known.id);
        }
    }

    #[test]
    fn launchers_whose_targets_are_gone_are_skipped() {
        let dir = tempfile::tempdir().unwrap();
        let acp = dir.path().join("tools").join("acp");
        std::fs::create_dir_all(&acp).unwrap();
        let target = dir.path().join("agent-binary");
        std::fs::write(&target, "").unwrap();
        std::fs::write(acp.join("good"), format!("#!/bin/sh\nexec '{}' \"$@\"\n", target.display())).unwrap();
        std::fs::write(acp.join("stale"), "#!/bin/sh\nexec '/nowhere/agent' \"$@\"\n").unwrap();
        assert_eq!(managed_launcher(dir.path(), "good"), Some(acp.join("good")));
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
