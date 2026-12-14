use super::{InstallState, Installs, binary, version_cmp};
use anyhow::{Context as _, Result, ensure};
use extensions::catalog::{NATIVE_AGENTS, NativeAgent};
use serde_json::Value;
use sha2::{Digest, Sha256, Sha512};
use std::{
    fs,
    io::{self, Write},
    path::PathBuf,
    time::Duration,
};

const CLAUDE: &str = "https://downloads.claude.ai/claude-code-releases";
const CODEX: &str = "https://releases.openai.com/codex";
const AGY: &str = "https://antigravity-cli-auto-updater-974169037036.us-central1.run.app/manifests";

pub fn provider(id: &str) -> Option<&'static NativeAgent> {
    NATIVE_AGENTS.iter().find(|native| native.id == id)
}

fn version(text: &str) -> Result<&str> {
    ensure!(
        text.len() <= 64
            && text.split('.').count() == 3
            && text.split('.').all(|n| n.parse::<u32>().is_ok() && n.bytes().all(|b| b.is_ascii_digit())),
        "Invalid CLI release version"
    );
    Ok(text)
}

fn metadata(url: &str) -> Result<String> {
    Ok(ureq::get(url)
        .config()
        .timeout_global(Some(Duration::from_secs(20)))
        .build()
        .call()?
        .body_mut()
        .with_config()
        .limit(2 << 20)
        .read_to_string()?)
}

struct Release {
    version: String,
    url: String,
    digest: String,
}

fn release(native: &NativeAgent, platform: &str, get: impl Fn(&str) -> Result<String>) -> Result<Release> {
    let (os, arch) = platform.split_once('-').context("Unsupported platform")?;
    let json = |url: &str| -> Result<Value> { Ok(serde_json::from_str(&get(url)?)?) };
    let (v, url, digest) = match native.binary {
        "codex" => {
            let target = match os {
                "darwin" => "apple-darwin",
                "linux" => "unknown-linux-musl",
                "win32" => "pc-windows-msvc",
                _ => anyhow::bail!("Unsupported Codex platform"),
            };
            let arch = if arch == "arm64" { "aarch64" } else { "x86_64" };
            let name = format!("codex-package-{arch}-{target}.tar.gz");
            let manifest = json(&format!("{CODEX}/channels/latest"))?;
            let v = manifest["tag_name"]
                .as_str()
                .and_then(|v| v.strip_prefix("rust-v"))
                .context("Missing Codex version")?;
            let asset = manifest["assets"]
                .as_array()
                .and_then(|items| items.iter().find(|item| item["name"] == name))
                .context("No Codex package for this platform")?;
            let digest = asset["digest"]
                .as_str()
                .and_then(|s| s.strip_prefix("sha256:"))
                .context("Missing Codex checksum")?;
            (v.to_string(), format!("{CODEX}/releases/{v}/{name}"), digest.to_owned())
        }
        "claude" => {
            let v = version(get(&format!("{CLAUDE}/latest"))?.trim())?.to_owned();
            let manifest = json(&format!("{CLAUDE}/{v}/manifest.json"))?;
            let platform = if os == "linux" && cfg!(target_env = "musl") {
                format!("{platform}-musl")
            } else {
                platform.to_owned()
            };
            let build = &manifest["platforms"][&platform];
            let file = if os == "win32" { "claude.exe" } else { "claude" };
            ensure!(manifest["version"] == v && build["binary"] == file, "No matching Claude Code release");
            let digest = build["checksum"].as_str().context("Missing Claude checksum")?;
            (v.clone(), format!("{CLAUDE}/{v}/{platform}/{file}"), digest.to_owned())
        }
        "agy" => {
            let os = if os == "win32" { "windows" } else { os };
            let arch = if arch == "x64" { "amd64" } else { arch };
            let suffix = if os == "linux" && cfg!(target_env = "musl") { "_musl" } else { "" };
            let build = json(&format!("{AGY}/{os}_{arch}{suffix}.json"))?;
            let url = build["url"].as_str().context("Missing Antigravity URL")?;
            ensure!(
                url.starts_with("https://storage.googleapis.com/antigravity-public/antigravity-cli/"),
                "Unexpected Antigravity download location"
            );
            (
                build["version"].as_str().unwrap_or_default().to_owned(),
                url.to_owned(),
                build["sha512"].as_str().unwrap_or_default().to_owned(),
            )
        }
        _ => anyhow::bail!("Unknown native CLI"),
    };
    version(&v)?;
    let length = if native.binary == "agy" { 128 } else { 64 };
    ensure!(
        digest.len() == length && digest.bytes().all(|b| b.is_ascii_hexdigit()),
        "Invalid {} release checksum",
        native.name
    );
    Ok(Release { version: v, url, digest })
}

fn latest(native: &NativeAgent) -> Result<Release> {
    release(native, binary::manifest_platform().context("Unsupported platform")?, metadata)
}

fn root(installs: &Installs, native: &NativeAgent) -> PathBuf {
    installs.dir.join(".native").join(native.binary)
}

fn command(native: &NativeAgent) -> String {
    let name = if native.binary == "codex" { "bin/codex" } else { native.binary };
    format!("{name}{}", std::env::consts::EXE_SUFFIX)
}

fn installed(installs: &Installs, native: &NativeAgent) -> Option<(String, PathBuf)> {
    let dir = root(installs, native);
    let v = fs::read_to_string(dir.join("current")).ok()?;
    let relative = format!("{}/{}", version(&v).ok()?, command(native));
    Some((v, binary::resolve_command(&dir, &relative).ok()?))
}

pub fn managed(binary: &str) -> Option<PathBuf> {
    let native = NATIVE_AGENTS.iter().find(|n| n.binary == binary)?;
    installed(&Installs::new(super::agents_dir()?), native).map(|(_, path)| path)
}

pub fn resolve(binary: &str) -> Option<PathBuf> {
    managed(binary).or_else(|| crate::acp::agents::find_on_path(binary, &crate::acp::agents::search_path()))
}

pub fn state(installs: Option<&Installs>, native: &NativeAgent, paths: &[PathBuf]) -> InstallState {
    if let Some((version, _)) = installs.and_then(|installs| installed(installs, native)) {
        return InstallState::Managed {
            version: Some(version),
            update: None,
        };
    }
    crate::acp::agents::find_on_path(native.binary, paths).map_or(InstallState::NotInstalled, InstallState::External)
}

pub fn updates(installs: &Installs) -> std::collections::HashMap<String, String> {
    NATIVE_AGENTS
        .iter()
        .filter_map(|native| {
            let (current, _) = installed(installs, native)?;
            let candidate = latest(native).ok()?.version;
            version_cmp(&candidate, &current).is_gt().then(|| (native.id.into(), candidate))
        })
        .collect()
}

pub fn install(installs: &Installs, native: &NativeAgent) -> Result<()> {
    let release = latest(native)?;
    deploy(installs, native, &release)
}

fn deploy(installs: &Installs, native: &NativeAgent, release: &Release) -> Result<()> {
    let dir = root(installs, native);
    fs::create_dir_all(&dir)?;
    if let Some((current, _)) = installed(installs, native) {
        ensure!(!version_cmp(&release.version, &current).is_lt(), "Refusing to downgrade {}", native.name);
        if current == release.version {
            return Ok(());
        }
    }
    let staging = tempfile::tempdir_in(&dir)?;
    let archive = staging.path().join("download");
    (installs.download)(&release.url, &archive).map_err(anyhow::Error::msg)?;
    let mut file = fs::File::open(&archive)?;
    let digest = if native.binary == "agy" {
        let mut hash = Sha512::new();
        io::copy(&mut file, &mut hash)?;
        format!("{:x}", hash.finalize())
    } else {
        let mut hash = Sha256::new();
        io::copy(&mut file, &mut hash)?;
        format!("{:x}", hash.finalize())
    };
    ensure!(digest.eq_ignore_ascii_case(&release.digest), "{} download checksum mismatch", native.name);
    let tree = staging.path().join("release");
    fs::create_dir(&tree)?;
    let cmd = command(native);
    binary::extract(&archive, binary::archive_kind(&release.url), &tree, &cmd)?;
    if native.binary == "agy" && tree.join("antigravity").is_file() {
        fs::rename(tree.join("antigravity"), tree.join(&cmd))?;
    }
    let executable = binary::resolve_command(&tree, &cmd).map_err(anyhow::Error::msg)?;
    binary::make_executable(&executable)?;
    let dest = dir.join(version(&release.version)?);
    if dest.exists() {
        fs::remove_dir_all(&dest)?;
    }
    fs::rename(&tree, &dest)?;
    let mut pointer = tempfile::NamedTempFile::new_in(&dir)?;
    pointer.write_all(release.version.as_bytes())?;
    pointer.as_file().sync_all()?;
    pointer.persist(dir.join("current"))?;
    drop(file);
    drop(staging);
    for entry in fs::read_dir(&dir)?.flatten() {
        let name = entry.file_name();
        if name != release.version.as_str() && version(&name.to_string_lossy()).is_ok() {
            let _ = fs::remove_dir_all(entry.path());
        }
    }
    Ok(())
}

pub fn uninstall(installs: &Installs, native: &NativeAgent) -> Result<()> {
    let dir = root(installs, native);
    ensure!(installed(installs, native).is_some(), "Only Athas-managed installations can be removed");
    fs::remove_dir_all(dir)?;
    Ok(())
}

pub fn login(native: &NativeAgent, cx: &mut gpui::App) -> Result<()> {
    let path = resolve(native.binary).context("CLI not found. Check installation and try again.")?;
    let args = if native.binary == "claude" { "auth login" } else { "login" };
    let program = path.to_str().context("Unsupported CLI path")?;
    ensure!(!program.chars().any(char::is_control), "Invalid CLI path");
    #[cfg(unix)]
    let (line, cwd) = (format!("'{}' {args}", program.replace('\'', "'\\''")), dirs::home_dir());
    #[cfg(windows)]
    let (line, cwd) = (
        format!(r".\{} {args}", path.file_name().unwrap().to_string_lossy()),
        path.parent().map(std::path::Path::to_path_buf),
    );
    workbench_api::run_in_terminal(cx, line, cwd);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn native_install_update_and_remove_are_isolated() {
        let temp = tempfile::tempdir().unwrap();
        let installs = Installs {
            dir: temp.path().join("Test Agent"),
            download: |_, path| fs::write(path, b"payload").map_err(|e| e.to_string()),
        };
        let native = provider("claude-acp").unwrap();
        let external = temp.path().join(command(native));
        fs::write(&external, "external").unwrap();
        binary::make_executable(&external).unwrap();
        let paths = [temp.path().to_path_buf()];
        assert_eq!(state(Some(&installs), native, &paths), InstallState::External(external.clone()));
        assert!(uninstall(&installs, native).is_err());
        let mut build = Release {
            version: "1.0.0".into(),
            url: "https://example.org/claude".into(),
            digest: format!("{:x}", Sha256::digest(b"payload")),
        };
        deploy(&installs, native, &build).unwrap();
        let old = installed(&installs, native).unwrap();
        build.version = "1.1.0".into();
        let good = std::mem::take(&mut build.digest);
        assert!(deploy(&installs, native, &build).is_err());
        assert_eq!(installed(&installs, native).unwrap(), old);
        build.digest = good;
        deploy(&installs, native, &build).unwrap();
        assert_eq!(installed(&installs, native).unwrap().0, "1.1.0");
        assert!(!old.1.exists());
        uninstall(&installs, native).unwrap();
        assert_eq!(state(Some(&installs), native, &paths), InstallState::External(external.clone()));
        assert_eq!(fs::read_to_string(external).unwrap(), "external");
    }

    #[test]
    fn native_platforms_select_verified_releases() {
        for (platform, target, agy) in [
            ("win32-x64", "x86_64-pc-windows-msvc", "windows_amd64"),
            ("win32-arm64", "aarch64-pc-windows-msvc", "windows_arm64"),
            ("darwin-x64", "x86_64-apple-darwin", "darwin_amd64"),
            ("darwin-arm64", "aarch64-apple-darwin", "darwin_arm64"),
            ("linux-x64", "x86_64-unknown-linux-musl", "linux_amd64"),
            ("linux-arm64", "aarch64-unknown-linux-musl", "linux_arm64"),
        ] {
            let name = format!("codex-package-{target}.tar.gz");
            let codex = release(provider("codex").unwrap(), platform, |_| {
                Ok(serde_json::json!({
                    "tag_name":"rust-v1.0.1", "assets":[{"name":name,"digest":format!("sha256:{}", "a".repeat(64))}]
                })
                .to_string())
            })
            .unwrap();
            assert_eq!(codex.url, format!("{CODEX}/releases/1.0.1/{name}"));
            let file = if platform.starts_with("win32") { "claude.exe" } else { "claude" };
            let key = if cfg!(target_env = "musl") && platform.starts_with("linux") {
                format!("{platform}-musl")
            } else {
                platform.to_owned()
            };
            let claude = release(provider("claude-acp").unwrap(), platform, |url| {
                if url.ends_with("/latest") {
                    return Ok("1.0.1".into());
                }
                Ok(serde_json::json!({"version":"1.0.1","platforms":{(key.clone()):{"binary":file,"checksum":"b".repeat(64)}}}).to_string())
            })
            .unwrap();
            assert!(claude.url.ends_with(&format!("{key}/{file}")));
            release(provider("antigravity-acp").unwrap(), platform, |url| {
                assert!(url.contains(agy));
                Ok(serde_json::json!({"version":"1.0.0","url":"https://storage.googleapis.com/antigravity-public/antigravity-cli/agy","sha512":"a".repeat(128)}).to_string())
            }).unwrap();
        }
        assert!(version("../2.3.4").is_err());
        assert!(release(provider("antigravity-acp").unwrap(), "win32-x64", |_| Ok("{}".into())).is_err());
    }

    #[test]
    #[ignore = "downloads real vendor binaries into a temporary directory"]
    fn native_live_install() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let installs = Installs::new(temp.path().join("Athas Test"));
        let mut failed = Vec::new();
        for native in NATIVE_AGENTS {
            let result = (|| -> Result<()> {
                install(&installs, native)?;
                let (version, path) = installed(&installs, native).context("Missing CLI")?;
                let output = std::process::Command::new(path)
                    .arg("--version")
                    .current_dir(temp.path())
                    .env_clear()
                    .env("HOME", temp.path())
                    .env("USERPROFILE", temp.path())
                    .output()?;
                let printed = format!("{}{}", String::from_utf8_lossy(&output.stdout), String::from_utf8_lossy(&output.stderr));
                ensure!(
                    output.status.success() && printed.contains(&version),
                    "Unexpected version output {printed}"
                );
                uninstall(&installs, native)?;
                ensure!(installed(&installs, native).is_none(), "Still installed");
                println!("{} {version} verified and removed", native.name);
                Ok(())
            })();
            if let Err(err) = result {
                failed.push(format!("{}: {err:#}", native.name));
            }
        }
        ensure!(failed.is_empty(), "{failed:?}");
        Ok(())
    }
}
