use std::path::Path;

use super::{Tools, is_exact_version, version_cmp};

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ExternalUpdate {
    pub installed: String,
    pub latest: String,
    manager: &'static str,
}

pub(super) fn package(id: &str) -> Option<&'static str> {
    Some(match id {
        "codex" => "@openai/codex",
        "claude-acp" => "@anthropic-ai/claude-code",
        "gemini-cli" => "@google/gemini-cli",
        "github-copilot-cli" => "@github/copilot",
        "opencode" => "opencode-ai",
        "grok-build" => "@xai-official/grok",
        "qwen-code" => "@qwen-code/qwen-code",
        _ => return None,
    })
}

fn global_package(binary: &Path, package: &str) -> Option<(String, &'static str)> {
    let target = binary.canonicalize().ok()?;
    let root = target.ancestors().find(|dir| dir.ends_with(Path::new("node_modules").join(package)))?;
    let manifest: serde_json::Value = serde_json::from_slice(&std::fs::read(root.join("package.json")).ok()?).ok()?;
    if manifest["name"].as_str()? != package {
        return None;
    }
    let version = manifest["version"].as_str().filter(|v| is_exact_version(v))?;
    let prefix = binary.parent()?.canonicalize().ok()?;
    let manager = if root.starts_with(prefix.parent()?.join("install/global/node_modules")) && prefix.ends_with(".bun/bin") {
        "bun add -g"
    } else if prefix.ends_with("pnpm") && root.starts_with(prefix.join("global")) {
        "pnpm add -g"
    } else if prefix.ends_with("bin") && root.starts_with(prefix.parent()?.join("lib/node_modules")) {
        "npm install -g"
    } else {
        return None;
    };
    Some((version.to_owned(), manager))
}

#[cfg(not(target_family = "wasm"))]
impl ExternalUpdate {
    pub(super) fn command(&self, binary: &Path, id: &str) -> Option<String> {
        let package = package(id)?;
        let (version, manager) = global_package(binary, package)?;
        (version == self.installed && self.manager == manager && is_exact_version(&self.latest)
            && version_cmp(&self.latest, &version).is_gt())
            .then(|| format!("{manager} {package}@{}", self.latest))
    }
}

#[cfg(not(target_family = "wasm"))]
fn brew_source(binary: &Path) -> Option<(&'static str, String, String)> {
    let target = binary.canonicalize().ok()?;
    let prefix = binary.parent()?.parent()?;
    if !["/opt/homebrew", "/usr/local", "/home/linuxbrew/.linuxbrew"].iter().any(|p| prefix == Path::new(p)) {
        return None;
    }
    let mut parts = target.strip_prefix(prefix).ok()?.iter();
    let kind = match parts.next()?.to_str()? {
        "Cellar" => "--formula",
        "Caskroom" => "--cask",
        _ => return None,
    };
    let name = parts.next()?.to_str()?;
    let version = parts.next()?.to_str()?;
    if !matches!(name, "codex" | "claude-code" | "gemini-cli" | "copilot-cli" | "opencode" | "qwen-code" | "grok" | "antigravity-cli") {
        return None;
    }
    Some((kind, name.into(), version.into()))
}

#[cfg(not(target_family = "wasm"))]
fn brew_update(json: &str, kind: &'static str, name: &str, version: &str) -> Option<ExternalUpdate> {
    let data: serde_json::Value = serde_json::from_str(json).ok()?;
    let key = if kind == "--formula" { "formulae" } else { "casks" };
    let row = data[key].as_array()?.iter().find(|row| row["name"] == name)?;
    let latest = row["current_version"].as_str()?;
    if row["pinned"] == true || !row["installed_versions"].as_array()?.iter().any(|v| v == version) || latest == version {
        return None;
    }
    Some(ExternalUpdate { installed: version.into(), latest: latest.into(), manager: kind })
}

#[cfg(not(target_family = "wasm"))]
impl ExternalUpdate {
    pub(super) fn apply(&self, binary: &Path, id: &str, tools: &Tools) -> Result<(), String> {
        let changed = "This installation changed. Refresh Integrations and try again.";
        let name = binary.file_name().and_then(|v| v.to_str()).ok_or(changed)?;
        let current = crate::acp::agents::find_on_path(name, &crate::acp::agents::search_path());
        if current.as_deref() != Some(binary) {
            return Err(changed.into());
        }
        self.install_at(binary, id, tools)
    }

    fn install_at(&self, binary: &Path, id: &str, tools: &Tools) -> Result<(), String> {
        let changed = "This installation changed. Refresh Integrations and try again.";
        let bin = binary.parent().ok_or(changed)?;
        let mut command = if let Some((kind, name, installed)) = brew_source(binary) {
            if self.manager != kind || installed != self.installed {
                return Err(changed.into());
            }
            let mut command = std::process::Command::new(bin.join("brew"));
            command.args(["upgrade", kind, &name]);
            command
        } else {
            let package = package(id).ok_or(changed)?;
            self.command(binary, id).ok_or(changed)?;
            let mut command = match self.manager {
                "npm install -g" => {
                    let mut command = std::process::Command::new(tools.npm.as_ref().ok_or(changed)?);
                    command.args(["install", "-g", "--prefix"]).arg(bin.parent().ok_or(changed)?).env("PATH", bin);
                    command
                }
                "bun add -g" => {
                    let mut command = std::process::Command::new(tools.bun.as_ref().ok_or(changed)?);
                    command.args(["add", "-g"]).env("BUN_INSTALL", bin.parent().ok_or(changed)?);
                    command
                }
                "pnpm add -g" => {
                    let mut command = std::process::Command::new(crate::acp::agents::find_on_path("pnpm", &crate::acp::agents::search_path()).ok_or(changed)?);
                    command.args(["add", "-g"]).env("PNPM_HOME", bin);
                    command
                }
                _ => return Err(changed.into()),
            };
            command.arg(format!("{package}@{}", self.latest));
            command
        };
        command.current_dir(dirs::home_dir().ok_or("Home directory unavailable")?);
        super::run_command(&mut command)?;
        let version = brew_source(binary).map(|(_, _, v)| v)
            .or_else(|| global_package(binary, package(id)?).map(|(v, _)| v));
        if !binary.is_file() || version.as_ref().is_none_or(|v| v != &self.latest && !version_cmp(v, &self.latest).is_gt()) {
            return Err("The installer finished but the selected agent did not update. Check its installation in Integrations.".into());
        }
        Ok(())
    }
}

pub(super) fn check(binary: &Path, id: &str, tools: &Tools) -> Result<Option<ExternalUpdate>, ()> {
    #[cfg(not(target_family = "wasm"))]
    if let Some((kind, name, version)) = brew_source(binary) {
        let mut command = std::process::Command::new(binary.parent().ok_or(())?.join("brew"));
        command.args(["outdated", "--json=v2", kind, &name]).env("HOMEBREW_NO_AUTO_UPDATE", "1");
        let output = super::process::output(&mut command, std::time::Duration::from_secs(30)).map_err(|_| ())?;
        let json = String::from_utf8_lossy(&output.stdout);
        serde_json::from_str::<serde_json::Value>(&json).map_err(|_| ())?;
        return Ok(brew_update(&json, kind, &name, &version));
    }
    let Some(package) = package(id) else { return Ok(None) };
    let Some((installed, manager)) = global_package(binary, package) else { return Ok(None) };
    let available = match manager {
        "bun add -g" => tools.bun.is_some(),
        "npm install -g" => tools.npm.is_some(),
        "pnpm add -g" => crate::acp::agents::find_on_path("pnpm", &crate::acp::agents::search_path()).is_some(),
        _ => false,
    };
    if !available {
        return Ok(None);
    }
    let latest = match tools.node_manager() {
        Some((manager, _)) if manager.kind == super::ManagerKind::Npm => super::npm_latest(&manager, package, "*", None),
        _ => published_version(package),
    }.ok_or(())?;
    Ok(version_cmp(&latest, &installed).is_gt().then(|| ExternalUpdate {
        installed,
        manager,
        latest,
    }))
}

#[cfg(not(target_family = "wasm"))]
pub(super) fn published_version(package: &str) -> Option<String> {
    let client: ureq::Agent = ureq::Agent::config_builder().timeout_global(Some(std::time::Duration::from_secs(12))).build().into();
    let mut response = client.get(format!("https://registry.npmjs.org/{package}/latest")).call().ok()?;
    let text = response.body_mut().with_config().limit(1 << 20).read_to_string().ok()?;
    let value: serde_json::Value = serde_json::from_str(&text).ok()?;
    value["version"].as_str().filter(|v| is_exact_version(v)).map(str::to_owned)
}

#[cfg(target_family = "wasm")]
pub(super) fn published_version(_: &str) -> Option<String> {
    None
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    #[test]
    fn verifies_the_result_even_when_the_installer_exits_successfully() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let prefix = dir.path().canonicalize().unwrap();
        let root = prefix.join("lib/node_modules/@openai/codex");
        std::fs::create_dir_all(&root).unwrap();
        std::fs::create_dir_all(prefix.join("bin")).unwrap();
        let binary = prefix.join("bin/codex");
        std::fs::write(root.join("package.json"), r#"{"name":"@openai/codex","version":"1.0.0"}"#).unwrap();
        std::fs::write(root.join("cli.js"), "").unwrap();
        std::os::unix::fs::symlink(root.join("cli.js"), &binary).unwrap();
        let npm = prefix.join("bin/npm");
        let tools = Tools { npm: Some(npm.clone()), ..Default::default() };
        let update = ExternalUpdate { installed: "1.0.0".into(), latest: "1.2.0".into(), manager: "npm install -g" };
        for (script, success) in [
            ("exit 0", false),
            ("echo failed >&2; exit 1", false),
            (r#"test "$5" = "@openai/codex@1.2.0" || exit 1
echo '{"name":"@openai/codex","version":"1.2.0"}' > "$4/lib/node_modules/@openai/codex/package.json""#, true),
        ] {
            std::fs::write(&npm, format!("#!/bin/sh\n{script}\n")).unwrap();
            std::fs::set_permissions(&npm, std::fs::Permissions::from_mode(0o700)).unwrap();
            assert_eq!(update.install_at(&binary, "codex", &tools).is_ok(), success);
        }
        assert!(update.install_at(&binary, "codex", &tools).is_err());
    }

    #[test]
    fn brew_respects_pins_and_checks_the_active_version() {
        let data = r#"{"casks":[{"name":"codex","installed_versions":["1.2.0"],"current_version":"1.3.0","pinned":false}]}"#;
        assert_eq!(brew_update(data, "--cask", "codex", "1.2.0").unwrap().latest, "1.3.0");
        assert!(brew_update(data, "--cask", "codex", "1.1.0").is_none());
        assert!(brew_update(&data.replace("false", "true"), "--cask", "codex", "1.2.0").is_none());
    }

    #[test]
    fn only_matches_the_expected_global_package() {
        for (bin, modules, manager) in [
            (".bun/bin", ".bun/install/global/node_modules", "bun add -g"),
            ("bin", "lib/node_modules", "npm install -g"),
            ("pnpm", "pnpm/global/5/node_modules", "pnpm add -g"),
            ("bin", "project/node_modules", ""),
        ] {
            let dir = tempfile::tempdir().unwrap();
            let prefix = dir.path().canonicalize().unwrap();
            let root = prefix.join(modules).join("@openai/codex");
            std::fs::create_dir_all(&root).unwrap();
            std::fs::create_dir_all(prefix.join(bin)).unwrap();
            std::fs::write(root.join("package.json"), r#"{"name":"@openai/codex","version":"1.2.3"}"#).unwrap();
            std::fs::write(root.join("cli.js"), "").unwrap();
            let binary = prefix.join(bin).join("codex");
            std::os::unix::fs::symlink(root.join("cli.js"), &binary).unwrap();
            assert_eq!(global_package(&binary, "@openai/codex"), (!manager.is_empty()).then(|| ("1.2.3".into(), manager)));
            assert_eq!(global_package(&binary, "another"), None);
            let update = ExternalUpdate { manager, installed: "1.2.3".into(), latest: "1.3.0".into() };
            let command = update.command(&binary, "codex");
            assert_eq!(command, (!manager.is_empty()).then(|| format!("{manager} @openai/codex@1.3.0")));
            std::fs::write(root.join("package.json"), r#"{"name":"@openai/codex","version":"1.4.0"}"#).unwrap();
            assert_eq!(update.command(&binary, "codex"), None);
            std::fs::write(root.join("package.json"), r#"{"name":"another","version":"1.2.3"}"#).unwrap();
            assert_eq!(global_package(&binary, "@openai/codex"), None);
        }
    }
}
