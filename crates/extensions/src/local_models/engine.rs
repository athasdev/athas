//! Athas's own model engine: llama.cpp's `llama-server`, downloaded once from llama.cpp's GitHub
//! releases (a pinned build, checked against its SHA-256) and run in router mode over the folder
//! of downloaded models. It loads a model on the first request for it, holds one at a time and
//! lets it go after a while idle; chats reach it through `engine.json`, which says where it
//! listens and with which key.

use std::collections::HashSet;
use std::fs;
use std::io::Read as _;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::AtomicBool;
use std::time::{Duration, Instant};

use anyhow::{Context as _, Result, anyhow, bail};

use super::download;

/// The llama.cpp release Athas runs. Change it together with every asset's checksum below.
pub const BUILD: &str = super::ENGINE_BUILD;

/// Free a loaded model after this long without a request.
const IDLE_SECONDS: u32 = 600;

pub struct Asset {
    pub name: &'static str,
    pub sha256: &'static str,
    pub size: u64,
    /// Built for the GPU (Metal, Vulkan); the CPU build is the fallback.
    pub gpu: bool,
}

const fn asset(name: &'static str, sha256: &'static str, size: u64, gpu: bool) -> Asset {
    Asset { name, sha256, size, gpu }
}

const MACOS_ARM64: &[Asset] = &[asset("llama-b13525-bin-macos-arm64.tar.gz", "350bab8000f30b204214ea9121a5b5c8b380ee8f31f18df555b4807cb5f93f8b", 17_859_146, true)];
const LINUX_X64: &[Asset] = &[
    asset("llama-b13525-bin-ubuntu-vulkan-x64.tar.gz", "22f551ed6467ce81367a712d8af7192eb2ab14531d9922e8f850d10b5ab2c68c", 29_456_679, true),
    asset("llama-b13525-bin-ubuntu-x64.tar.gz", "986a28507e102befd988dea0c351f04ae808a79dad4f491174453bef0e4b647c", 24_794_608, false),
];
const LINUX_ARM64: &[Asset] = &[
    asset("llama-b13525-bin-ubuntu-vulkan-arm64.tar.gz", "25438ca843ea38e73820dd6d2e61435de0f48fcdeeec2022432a81b3fbcc2753", 24_871_818, true),
    asset("llama-b13525-bin-ubuntu-arm64.tar.gz", "f4e4a3d0639ab89f0900d3a1160738810668dc01d5c25df5ceb2cca2a8e8bdf2", 20_202_931, false),
];
const WINDOWS_X64: &[Asset] = &[
    asset("llama-b13525-bin-win-vulkan-x64.zip", "9329b384c20ee3f1ca38d7e7fef63ea0da37105cc6bbf2539d62e9001e9b4750", 31_107_089, true),
    asset("llama-b13525-bin-win-cpu-x64.zip", "efbf88ad0acd55fb7c34109fd4a0cf3b29c7b68aa9da56e6943f53456c8185a2", 27_726_400, false),
];
const WINDOWS_ARM64: &[Asset] = &[
    asset("llama-b13525-bin-win-vulkan-arm64.zip", "7e4d62fa7b849ed8940f2c0f6edd8ddf1bf52f5c6aa5cdc7c25451280216ff71", 19_281_648, true),
    asset("llama-b13525-bin-win-cpu-arm64.zip", "f9f1155d167417eb48e7d6d2622f135e2686166d925cba2acff6cc1792d1600f", 15_551_176, false),
];

/// The builds for this machine, the GPU one first. Empty where llama.cpp publishes none (Intel
/// Macs), which leaves those machines to Ollama.
fn builds() -> &'static [Asset] {
    match (std::env::consts::OS, std::env::consts::ARCH) {
        ("macos", "aarch64") => MACOS_ARM64,
        ("linux", "x86_64") => LINUX_X64,
        ("linux", "aarch64") => LINUX_ARM64,
        ("windows", "x86_64") => WINDOWS_X64,
        ("windows", "aarch64") => WINDOWS_ARM64,
        _ => &[],
    }
}

pub fn supported() -> bool {
    !builds().is_empty() && paths::local_models_dir().is_some()
}

/// The build to run: the GPU one when the machine can run it (Metal always; Vulkan when its
/// driver is there), else the CPU one. `cpu_only` after the GPU build failed to start.
pub fn pick(cpu_only: bool) -> Option<&'static Asset> {
    let builds = builds();
    let gpu = !cpu_only && (cfg!(target_os = "macos") || super::system::has_vulkan());
    builds.iter().find(|asset| asset.gpu == gpu).or_else(|| builds.iter().find(|asset| !asset.gpu))
}

pub fn root() -> PathBuf {
    paths::local_models_dir().unwrap_or_else(|| std::env::temp_dir().join("athas-local-models"))
}

pub fn models_dir() -> PathBuf {
    root().join("models")
}

fn engines_dir() -> PathBuf {
    root().join("engine")
}

fn engine_json() -> PathBuf {
    root().join("engine.json")
}

fn install_dir(asset: &Asset) -> PathBuf {
    engines_dir().join(asset.name.trim_end_matches(".tar.gz").trim_end_matches(".zip"))
}

const SERVER: &str = if cfg!(windows) { "llama-server.exe" } else { "llama-server" };

/// `llama-server` of an installed build, wherever in the archive it sat.
pub fn server_binary(asset: &Asset) -> Option<PathBuf> {
    find_file(&install_dir(asset), SERVER, 3)
}

fn find_file(dir: &Path, name: &str, depth: usize) -> Option<PathBuf> {
    let direct = dir.join(name);
    if direct.is_file() {
        return Some(direct);
    }
    if depth == 0 {
        return None;
    }
    fs::read_dir(dir).ok()?.flatten().filter(|entry| entry.path().is_dir()).find_map(|entry| find_file(&entry.path(), name, depth - 1))
}

/// Downloads and unpacks `asset` unless it is already here; the path of its `llama-server`.
pub fn install(asset: &Asset, cancel: &AtomicBool, progress: &mut dyn FnMut(u64)) -> Result<PathBuf> {
    if let Some(binary) = server_binary(asset) {
        return Ok(binary);
    }
    let url = format!("https://github.com/ggml-org/llama.cpp/releases/download/{BUILD}/{}", asset.name);
    let archive = engines_dir().join(asset.name);
    download::fetch(&url, asset.size, asset.sha256, &archive, cancel, progress).context("downloading the model engine")?;
    let target = install_dir(asset);
    let staging = target.with_extension("unpacking");
    let _ = fs::remove_dir_all(&staging);
    fs::create_dir_all(&staging)?;
    let unpacked = if asset.name.ends_with(".zip") {
        zip::ZipArchive::new(fs::File::open(&archive)?).and_then(|mut zip| zip.extract(&staging)).map_err(|error| anyhow!("{error}"))
    } else {
        tar::Archive::new(flate2::read::GzDecoder::new(fs::File::open(&archive)?)).unpack(&staging).map_err(|error| anyhow!("{error}"))
    };
    let _ = fs::remove_file(&archive);
    unpacked.context("unpacking the model engine")?;
    let _ = fs::remove_dir_all(&target);
    fs::rename(&staging, &target)?;
    // Builds of other versions are dead weight once this one is in.
    for entry in fs::read_dir(engines_dir())?.flatten() {
        let name = entry.file_name().to_string_lossy().to_string();
        if entry.path().is_dir() && !name.contains(BUILD) {
            let _ = fs::remove_dir_all(entry.path());
        }
    }
    server_binary(asset).ok_or_else(|| anyhow!("the engine archive has no {SERVER}"))
}

/// The names of the models on disk: each `<name>.gguf` in the models folder.
pub fn downloaded() -> HashSet<String> {
    fs::read_dir(models_dir())
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|entry| entry.file_name().to_str()?.strip_suffix(".gguf").map(str::to_string))
        .collect()
}

/// A downloaded model as `models.json` keeps it: what to call it and where it came from. The
/// chat side (`ai_providers::local`) reads the names from there.
#[derive(Clone, Debug, PartialEq, serde::Deserialize, serde::Serialize)]
pub struct Recorded {
    /// The name the engine serves it under, its file name without `.gguf`.
    pub id: String,
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub repo: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub file: Option<String>,
    #[serde(default)]
    pub size: u64,
}

fn library_path() -> PathBuf {
    models_dir().join("models.json")
}

fn read_records() -> Vec<Recorded> {
    fs::read(library_path()).ok().and_then(|bytes| serde_json::from_slice(&bytes).ok()).unwrap_or_default()
}

fn write_records(records: &[Recorded]) {
    if fs::create_dir_all(models_dir()).is_ok()
        && let Ok(bytes) = serde_json::to_vec_pretty(records)
    {
        let _ = fs::write(library_path(), bytes);
    }
}

pub fn record(entry: Recorded) {
    let mut records = read_records();
    records.retain(|record| record.id != entry.id);
    records.push(entry);
    write_records(&records);
}

pub fn forget(id: &str) {
    let mut records = read_records();
    records.retain(|record| record.id != id);
    write_records(&records);
}

/// Every model on disk, with what `models.json` says about it; a GGUF dropped in by hand goes by
/// its file name.
pub fn library() -> Vec<Recorded> {
    let records = read_records();
    let mut models: Vec<Recorded> = downloaded()
        .into_iter()
        .map(|id| {
            records.iter().find(|record| record.id == id).cloned().unwrap_or_else(|| {
                let size = fs::metadata(model_path(&id)).map_or(0, |meta| meta.len());
                Recorded { name: id.clone(), id, repo: None, file: None, size }
            })
        })
        .collect();
    models.sort_by_key(|model| model.name.to_lowercase());
    models
}

pub fn model_path(name: &str) -> PathBuf {
    models_dir().join(format!("{name}.gguf"))
}

/// A running engine.
pub struct Running {
    child: Child,
    pub url: String,
}

impl Running {
    pub fn pid(&self) -> u32 {
        self.child.id()
    }
}

/// Starts `binary` over the models folder and waits until it answers.
pub fn start(binary: &Path) -> Result<Running> {
    stop_strays();
    let port = std::net::TcpListener::bind("127.0.0.1:0")?.local_addr()?.port();
    let key = random_key();
    let log = fs::File::create(root().join("engine.log"))?;
    let mut command = Command::new(binary);
    command
        .args(["--models-dir"])
        .arg(models_dir())
        .args(["--host", "127.0.0.1", "--port", &port.to_string(), "--api-key", &key, "--no-webui", "--models-max", "1"])
        .args(["--sleep-idle-seconds", &IDLE_SECONDS.to_string()])
        .stdin(Stdio::null())
        .stdout(log.try_clone()?)
        .stderr(log);
    if let Some(dir) = binary.parent() {
        // The shared libraries sit beside the binary.
        command.current_dir(dir);
        #[cfg(target_os = "linux")]
        command.env("LD_LIBRARY_PATH", dir);
    }
    let mut child = command.spawn().with_context(|| format!("starting {}", binary.display()))?;
    let url = format!("http://127.0.0.1:{port}");
    let agent: ureq::Agent = ureq::Agent::config_builder().timeout_global(Some(Duration::from_secs(1))).http_status_as_error(false).build().into();
    let started = Instant::now();
    loop {
        if let Some(status) = child.try_wait()? {
            bail!("the model engine stopped ({status}): {}", log_tail());
        }
        if agent.get(&format!("{url}/health")).call().is_ok_and(|response| response.status().is_success()) {
            break;
        }
        if started.elapsed() > Duration::from_secs(60) {
            let _ = child.kill();
            bail!("the model engine did not answer within a minute: {}", log_tail());
        }
        std::thread::sleep(Duration::from_millis(200));
    }
    let engine = serde_json::json!({ "url": url, "key": key, "pid": child.id(), "build": BUILD });
    fs::write(engine_json(), serde_json::to_vec_pretty(&engine)?)?;
    Ok(Running { child, url })
}

/// Stops the engine and the model process it started.
pub fn stop(mut running: Running) {
    let _ = fs::remove_file(engine_json());
    terminate(running.child.id());
    let deadline = Instant::now() + Duration::from_secs(3);
    while Instant::now() < deadline {
        if running.child.try_wait().ok().flatten().is_some() {
            break;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    let _ = running.child.kill();
    let _ = running.child.wait();
    stop_strays();
}

/// Engines left running by an Athas that did not get to stop them (a crash, a forced quit), and
/// the model processes they started: anything running from the engine folder.
pub fn stop_strays() {
    use sysinfo::{ProcessRefreshKind, ProcessesToUpdate, System, UpdateKind};
    let Ok(dir) = engines_dir().canonicalize() else { return };
    let mut system = System::new();
    system.refresh_processes_specifics(ProcessesToUpdate::All, ProcessRefreshKind::new().with_exe(UpdateKind::Always));
    for process in system.processes().values() {
        if process.exe().is_some_and(|exe| exe.starts_with(&dir)) {
            if process.kill_with(sysinfo::Signal::Term) != Some(true) {
                process.kill();
            }
        }
    }
    let _ = fs::remove_file(engine_json());
}

fn terminate(pid: u32) {
    use sysinfo::{Pid, ProcessRefreshKind, ProcessesToUpdate, System};
    let pid = Pid::from_u32(pid);
    let mut system = System::new();
    system.refresh_processes_specifics(ProcessesToUpdate::Some(&[pid]), ProcessRefreshKind::new());
    if let Some(process) = system.process(pid)
        && process.kill_with(sysinfo::Signal::Term) != Some(true)
    {
        process.kill();
    }
}

fn log_tail() -> String {
    let mut text = String::new();
    if let Ok(mut file) = fs::File::open(root().join("engine.log")) {
        let _ = file.read_to_string(&mut text);
    }
    let lines: Vec<&str> = text.lines().filter(|line| !line.trim().is_empty()).collect();
    lines[lines.len().saturating_sub(3)..].join(" · ")
}

/// A key no other program on the machine can guess, so a web page cannot use the engine.
fn random_key() -> String {
    use std::hash::{BuildHasher, Hasher};
    (0..4)
        .map(|index| {
            let mut hasher = std::collections::hash_map::RandomState::new().build_hasher();
            hasher.write_u64(index);
            hasher.write_u128(std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|time| time.as_nanos()).unwrap_or_default());
            hasher.write_u32(std::process::id());
            format!("{:016x}", hasher.finish())
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_build_names_its_checksum_and_build() {
        for asset in [MACOS_ARM64, LINUX_X64, LINUX_ARM64, WINDOWS_X64, WINDOWS_ARM64].into_iter().flatten() {
            assert!(asset.name.contains(BUILD), "{}", asset.name);
            assert_eq!(asset.sha256.len(), 64);
            assert!(asset.size > 1_000_000);
        }
        if cfg!(all(target_os = "macos", target_arch = "aarch64")) {
            assert!(pick(false).unwrap().gpu);
        }
        assert_ne!(random_key(), random_key());
        assert_eq!(random_key().len(), 64);
    }
}
