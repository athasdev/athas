//! Open-weight models from the registry that run on this machine: what this machine has (memory,
//! free disk, chip and GPU), whether each model fits it, and the downloads and deletes that put
//! a model on it or take it off.
//!
//! Two backends. Where llama.cpp publishes a build (Apple silicon, Linux, Windows) Athas runs the
//! models itself: it downloads the GGUF from Hugging Face and serves it with its own engine
//! ([`engine`]), and chats reach it as the `local` provider. Elsewhere (Intel Macs) it falls back
//! to an Ollama server the user installs.
//!
//! Everything lives in the [`LocalModels`] global. A change also nudges [`crate::Extensions`],
//! so the Integrations page, which observes that, redraws without knowing about this one.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;

use gpui::{App, BorrowAppContext as _, Global, SharedString};

#[cfg(not(target_family = "wasm"))]
mod download;
#[cfg(not(target_family = "wasm"))]
pub mod engine;
#[cfg(not(target_family = "wasm"))]
pub mod hub;
#[cfg(not(target_family = "wasm"))]
mod ollama;
#[cfg(not(target_family = "wasm"))]
mod system;

use crate::manifest::{ExtensionManifest, LocalModelContribution, engine_name};
use crate::{ExtensionStatus, Operation};

const GB: u64 = 1_000_000_000;
#[cfg_attr(target_family = "wasm", allow(dead_code))]
const DEFAULT_OLLAMA_URL: &str = "http://localhost:11434";

/// What this machine brings to running a model.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct SystemProfile {
    pub total_memory: u64,
    pub available_memory: u64,
    /// Free bytes on the volume the models go on.
    pub free_disk: Option<u64>,
    pub models_dir: PathBuf,
    /// `Apple M3 Pro`, `AMD Ryzen 9 7950X`.
    pub chip: String,
    pub cores: Option<usize>,
    pub gpu: Option<Gpu>,
    pub os: String,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Gpu {
    pub name: String,
    /// Its own memory; `None` when it shares the system's.
    pub memory: Option<u64>,
    /// Apple silicon: the GPU uses the system memory, so a model the size of most of it still
    /// runs on the GPU.
    pub unified: bool,
}

impl SystemProfile {
    /// The memory a model can sit in and still run on the GPU. Apple silicon lets the GPU wire
    /// about three quarters of the system memory; a discrete card has its own.
    pub fn gpu_budget(&self) -> Option<u64> {
        let gpu = self.gpu.as_ref()?;
        if gpu.unified {
            return Some(self.total_memory / 4 * 3);
        }
        gpu.memory
    }

    pub fn accelerator(&self) -> String {
        match &self.gpu {
            Some(gpu) if gpu.unified => format!("{} GPU, unified memory", gpu.name),
            Some(gpu) => match gpu.memory {
                Some(memory) => format!("{} · {} VRAM", gpu.name, format_memory(memory)),
                None => gpu.name.clone(),
            },
            None => "No supported GPU found; models run on the CPU".into(),
        }
    }
}

/// How a model would run here.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Fit {
    /// Fits on the GPU with room to spare.
    Good,
    /// Fits, but leaves little memory for anything else.
    Tight,
    /// Runs, but on the CPU (or split with it), so slowly.
    Slow,
    /// Needs more memory than this machine has.
    TooLarge,
    /// Not enough free disk to download it.
    NoDisk,
}

impl Fit {
    pub fn label(self) -> &'static str {
        match self {
            Fit::Good => "Runs well",
            Fit::Tight => "Tight fit",
            Fit::Slow => "Runs slowly",
            Fit::TooLarge => "Too large",
            Fit::NoDisk => "Not enough disk",
        }
    }

    pub fn runs(self) -> bool {
        matches!(self, Fit::Good | Fit::Tight | Fit::Slow)
    }
}

/// Whether `model` fits `system`, and the sentence that says why.
pub fn fit(model: &LocalModelContribution, system: &SystemProfile, installed: bool) -> (Fit, String) {
    let need = model.memory_required();
    let total = system.total_memory;
    if !installed && let Some(free) = system.free_disk {
        let want = model.size + model.size / 10;
        if free < want {
            return (Fit::NoDisk, format!("Needs {} free to download; {} is free", format_bytes(want), format_bytes(free)));
        }
    }
    let memory = format!("Needs about {} of memory", format_memory(need));
    match system.gpu_budget() {
        Some(budget) if need <= budget * 4 / 5 => (Fit::Good, format!("{memory}; fits on the GPU with room to spare")),
        Some(budget) if need <= budget => (Fit::Tight, format!("{memory}; fits on the GPU, close other apps for best speed")),
        Some(_) if system.gpu.as_ref().is_some_and(|gpu| gpu.unified) && need <= total / 10 * 9 => {
            (Fit::Tight, format!("{memory}; uses almost all of this Mac's {}", format_memory(total)))
        }
        _ if need <= total / 10 * 7 => (Fit::Slow, format!("{memory}; more than the GPU holds, so part of it runs on the CPU")),
        _ => (Fit::TooLarge, format!("{memory}; this machine has {}", format_memory(total))),
    }
}

/// Memory the way machines are sold: 16 GiB reads `16 GB`.
pub fn format_memory(bytes: u64) -> String {
    const GIB: f64 = (1u64 << 30) as f64;
    let gib = bytes as f64 / GIB;
    if gib >= 10. { format!("{gib:.0} GB") } else if gib >= 1. { format!("{gib:.1} GB") } else { format!("{} MB", (bytes >> 20).max(1)) }
}

/// Download and disk sizes as Ollama lists them: `4.7 GB`, `986 MB`.
pub fn format_bytes(bytes: u64) -> String {
    if bytes >= GB {
        let gb = bytes as f64 / GB as f64;
        if gb >= 10. { format!("{gb:.0} GB") } else { format!("{gb:.1} GB") }
    } else {
        format!("{} MB", (bytes / 1_000_000).max(1))
    }
}

/// What runs the models on this machine.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Backend {
    /// Athas's own llama.cpp engine.
    BuiltIn,
    /// An Ollama server, where the engine has no build.
    Ollama,
}

impl Default for Backend {
    fn default() -> Self {
        #[cfg(not(target_family = "wasm"))]
        if engine::supported() {
            return Backend::BuiltIn;
        }
        Backend::Ollama
    }
}

/// The llama.cpp release the built-in engine runs.
pub const ENGINE_BUILD: &str = "b13525";

/// The provider id chats use for the built-in engine (`ai_providers::catalog::LOCAL`).
pub const LOCAL_PROVIDER: &str = "local";

/// The built-in engine.
#[derive(Clone, Debug, Default, PartialEq)]
pub enum Engine {
    #[default]
    Unknown,
    /// Not downloaded yet; the first model download brings it.
    NotInstalled,
    /// Installed, not running: no model downloaded, or not started yet.
    Stopped,
    Starting,
    Running { gpu: bool },
    Failed(SharedString),
}

/// Whether Ollama answers, and if not, whether it is here to be started.
#[derive(Clone, Debug, Default, PartialEq)]
pub enum Ollama {
    #[default]
    Unknown,
    Running { version: Option<String> },
    /// Installed, not running.
    Stopped { binary: PathBuf },
    Missing,
    /// The server in use is not this machine, so models cannot be pulled onto it from here.
    Remote,
}

/// A download in progress.
#[derive(Clone, Debug, Default)]
pub struct Pull {
    pub completed: u64,
    pub total: u64,
    pub status: String,
    #[cfg_attr(target_family = "wasm", allow(dead_code))]
    cancel: std::sync::Arc<std::sync::atomic::AtomicBool>,
}

impl Pull {
    pub fn fraction(&self) -> f32 {
        if self.total == 0 { 0. } else { (self.completed as f64 / self.total as f64).min(1.) as f32 }
    }
}

#[derive(Default)]
pub struct LocalModels {
    pub backend: Backend,
    pub system: Option<SystemProfile>,
    pub engine: Engine,
    pub ollama: Ollama,
    /// What is on this machine: engine names (`qwen3-8b`) for the built-in engine, tags
    /// (`qwen3:8b`) for Ollama.
    installed: HashSet<String>,
    /// Downloads in progress and their errors, by model id.
    pub pulls: HashMap<String, Pull>,
    pub deleting: HashSet<String>,
    pub errors: HashMap<String, SharedString>,
    pub checking: bool,
    pub starting: bool,
    /// Every model the built-in engine has on disk, curated or from Hugging Face.
    #[cfg(not(target_family = "wasm"))]
    pub library: Vec<engine::Recorded>,
    #[cfg(not(target_family = "wasm"))]
    running: Option<engine::Running>,
}

impl Global for LocalModels {}

impl LocalModels {
    pub fn get(cx: &App) -> Option<&LocalModels> {
        cx.try_global::<LocalModels>()
    }

    pub fn is_installed(&self, id: &str) -> bool {
        match self.backend {
            Backend::BuiltIn => self.installed.contains(&engine_name(id)),
            Backend::Ollama => self.installed.contains(id) || (!id.contains(':') && self.installed.contains(&format!("{id}:latest"))),
        }
    }

    /// Whether downloads can start now: the engine needs nothing first, Ollama must answer.
    pub fn ready(&self) -> bool {
        match self.backend {
            Backend::BuiltIn => true,
            Backend::Ollama => matches!(self.ollama, Ollama::Running { .. }),
        }
    }

    /// What the Integrations page shows for a model family: installed when any size is, busy
    /// while one downloads.
    pub fn status(&self, manifest: &ExtensionManifest) -> ExtensionStatus {
        let ids: Vec<&str> = manifest.local_models().map(|model| model.id.as_str()).collect();
        let installed = ids.iter().any(|id| self.is_installed(id));
        let operation = ids
            .iter()
            .find_map(|id| self.pulls.get(*id).map(|pull| Operation::Installing(pull.fraction())))
            .or_else(|| ids.iter().any(|id| self.deleting.contains(*id)).then_some(Operation::Uninstalling));
        ExtensionStatus {
            installed,
            enabled: installed,
            installed_version: None,
            update_version: None,
            operation,
            error: ids.iter().find_map(|id| self.errors.get(*id).cloned()),
            blocked: false,
            external: false,
            unverified: false,
            unavailable: cfg!(target_family = "wasm").then(|| "Local models run in the desktop app".into()),
        }
    }

    /// The size worth downloading first: the largest that runs well here, else the smallest
    /// that runs at all.
    pub fn recommended<'a>(&self, manifest: &'a ExtensionManifest) -> Option<&'a LocalModelContribution> {
        let Some(system) = &self.system else { return manifest.local_models().next() };
        let fits = |model: &&LocalModelContribution| fit(model, system, self.is_installed(&model.id)).0;
        manifest
            .local_models()
            .filter(|model| fits(model) == Fit::Good)
            .max_by_key(|model| model.size)
            .or_else(|| manifest.local_models().filter(|model| fits(model).runs()).min_by_key(|model| model.size))
    }
}

#[cfg_attr(target_family = "wasm", allow(dead_code))]
fn update(cx: &mut App, f: impl FnOnce(&mut LocalModels)) {
    if !cx.has_global::<LocalModels>() {
        cx.set_global(LocalModels::default());
    }
    cx.update_global::<LocalModels, _>(|models, _| f(models));
    crate::agent_host_changed(cx);
}

#[cfg_attr(target_family = "wasm", allow(dead_code))]
/// Ollama's address from the `ollamaBaseUrl` setting, or `None` when it is Ollama Cloud.
fn ollama_url(cx: &App) -> Option<String> {
    let value = cx.try_global::<settings::SettingsStore>().map(|_| settings::get(cx).ollama_base_url.clone()).unwrap_or_default();
    let mut url = value.trim().trim_end_matches('/').trim_end_matches("/v1").trim_end_matches('/').to_string();
    if url.is_empty() {
        return Some(DEFAULT_OLLAMA_URL.into());
    }
    if !url.contains("://") {
        url = format!("http://{url}");
    }
    let host = url.split("://").nth(1).unwrap_or_default().split(['/', ':']).next().unwrap_or_default();
    (host != "ollama.com" && !host.ends_with(".ollama.com")).then_some(url)
}

fn backend(cx: &App) -> Backend {
    LocalModels::get(cx).map_or_else(Backend::default, |models| models.backend)
}

/// The provider and model id chats use for the model with id `id`.
fn chat_model(id: &str, cx: &App) -> (&'static str, String) {
    match backend(cx) {
        Backend::BuiltIn => (LOCAL_PROVIDER, engine_name(id)),
        Backend::Ollama => ("ollama", id.to_string()),
    }
}

/// Whether chats are using the model with id `id` right now.
pub fn in_use(id: &str, cx: &App) -> bool {
    let (provider, model) = chat_model(id, cx);
    cx.try_global::<settings::SettingsStore>().is_some_and(|_| {
        let settings = settings::get(cx);
        settings.ai_provider_id == provider && settings.ai_model_id == model
    })
}

/// The model with id `id`, from whichever catalog entry lists it.
#[cfg_attr(target_family = "wasm", allow(dead_code))]
fn find_model(id: &str, cx: &App) -> Option<LocalModelContribution> {
    crate::get(cx).entries().iter().find_map(|entry| entry.manifest.local_models().find(|model| model.id == id).cloned())
}

/// The mark of the lab that made a model, from its name or its author on Hugging Face: one of
/// the catalog's own icons, or `None`.
pub fn brand_icon(name: &str, author: &str) -> Option<&'static str> {
    let text = format!("{} {}", name.to_lowercase(), author.to_lowercase());
    let has = |words: &[&str]| words.iter().any(|word| text.contains(word));
    let id = if has(&["qwen", "qwq"]) {
        "qwen3"
    } else if has(&["gemma", "google"]) {
        "gemma3"
    } else if has(&["llama", "meta-llama"]) {
        "llama"
    } else if has(&["mistral", "devstral", "ministral", "magistral", "codestral"]) {
        "devstral"
    } else if has(&["deepseek"]) {
        "deepseek-r1"
    } else if has(&["phi-", "phi4", "phi3", "microsoft"]) {
        "phi4"
    } else if has(&["gpt-oss", "openai"]) {
        "gpt-oss"
    } else {
        return None;
    };
    Some(match id {
        "qwen3" => "extensions/icons/athas.model.qwen3.svg",
        "gemma3" => "extensions/icons/athas.model.gemma3.svg",
        "llama" => "extensions/icons/athas.model.llama.svg",
        "devstral" => "extensions/icons/athas.model.devstral.svg",
        "deepseek-r1" => "extensions/icons/athas.model.deepseek-r1.svg",
        "phi4" => "extensions/icons/athas.model.phi4.svg",
        _ => "extensions/icons/athas.model.gpt-oss.svg",
    })
}

/// The parameters a model's name gives, in billions: `Qwen3-8B` → 8, `Qwen4-35B-A3B` → 35.
pub fn parameters_from_name(name: &str) -> Option<f64> {
    let lower = name.to_lowercase();
    lower.split(['-', '_', ' ', '/']).find_map(|part| {
        let number = part.strip_suffix('b')?;
        let value: f64 = number.parse().ok()?;
        (value > 0.0 && value < 2000.0 && !part.starts_with('a')).then_some(value)
    })
    .or_else(|| {
        // `Qwen2.5-1.5B` splits the number at its dot.
        let bytes = lower.as_bytes();
        let end = lower.find('b').filter(|&index| index > 0 && bytes[index - 1].is_ascii_digit())?;
        let start = lower[..end].rfind(|c: char| !(c.is_ascii_digit() || c == '.')).map_or(0, |index| index + 1);
        lower[start..end].parse().ok().filter(|value: &f64| *value > 0.0)
    })
}

/// About what a 4-bit download of a model with `billions` parameters weighs.
pub fn estimated_size(billions: f64) -> u64 {
    (billions * 0.6e9) as u64
}

#[cfg_attr(target_family = "wasm", allow(dead_code))]
fn capitalize(text: &str) -> String {
    let mut chars = text.chars();
    chars.next().map(|first| first.to_uppercase().chain(chars).collect()).unwrap_or_default()
}

#[cfg(target_family = "wasm")]
mod web {
    use gpui::App;
    pub fn init(_: &mut App) {}
    pub fn refresh(_: &mut App) {}
    pub fn pull(_: &str, _: &mut App) {}
    pub fn pull_model(_: crate::manifest::LocalModelContribution, _: &mut App) {}
    pub fn cancel_pull(_: &str, _: &mut App) {}
    pub fn delete(_: &str, _: &mut App) {}
    pub fn start_ollama(_: &mut App) {}
    pub fn use_model(_: &str, _: &mut App) {}
    pub fn restart_engine(_: &mut App) {}
}
#[cfg(target_family = "wasm")]
pub use web::*;

#[cfg(not(target_family = "wasm"))]
mod actions;
#[cfg(not(target_family = "wasm"))]
pub use actions::*;

#[cfg_attr(target_family = "wasm", allow(dead_code))]
fn parse_vm_stat(text: &str) -> Option<u64> {
    let page: u64 = text.split("page size of ").nth(1)?.split_whitespace().next()?.parse().ok()?;
    let pages = |name: &str| -> u64 {
        text.lines()
            .find(|line| line.starts_with(name))
            .and_then(|line| line.rsplit(':').next())
            .and_then(|value| value.trim().trim_end_matches('.').parse().ok())
            .unwrap_or(0)
    };
    let free = ["Pages free", "Pages inactive", "Pages speculative", "Pages purgeable"].into_iter().map(pages).sum::<u64>();
    (free > 0).then_some(free * page)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn model(size: f64) -> LocalModelContribution {
        LocalModelContribution {
            id: "m:1b".into(),
            name: "M".into(),
            parameters: "1B".into(),
            quantization: "Q4_K_M".into(),
            size: (size * GB as f64) as u64,
            memory: None,
            context_length: 0,
            capabilities: vec![],
            hugging_face: None,
        }
    }

    fn mac(memory_gb: u64) -> SystemProfile {
        SystemProfile {
            total_memory: memory_gb * GB,
            free_disk: Some(500 * GB),
            gpu: Some(Gpu { name: "M3".into(), memory: None, unified: true }),
            ..Default::default()
        }
    }

    #[test]
    fn fit_follows_memory_and_disk() {
        assert_eq!(fit(&model(4.7), &mac(16), false).0, Fit::Good);
        assert_eq!(fit(&model(9.0), &mac(16), false).0, Fit::Tight);
        assert_eq!(fit(&model(19.), &mac(16), false).0, Fit::TooLarge);
        assert_eq!(fit(&model(19.), &mac(48), false).0, Fit::Good);
        let full = SystemProfile { free_disk: Some(3 * GB), ..mac(64) };
        assert_eq!(fit(&model(4.7), &full, false).0, Fit::NoDisk);
        assert_eq!(fit(&model(4.7), &full, true).0, Fit::Good);
        let cpu = SystemProfile { total_memory: 32 * GB, gpu: None, free_disk: None, ..Default::default() };
        assert_eq!(fit(&model(9.0), &cpu, false).0, Fit::Slow);
        let card = SystemProfile { gpu: Some(Gpu { name: "RTX 4090".into(), memory: Some(24 * GB), unified: false }), ..cpu };
        assert_eq!(fit(&model(9.0), &card, false).0, Fit::Good);
        assert_eq!(fit(&model(43.), &card, false).0, Fit::TooLarge);
    }

    #[test]
    fn sizes_read_as_people_write_them() {
        assert_eq!(format_bytes(4_700_000_000), "4.7 GB");
        assert_eq!(format_bytes(19_000_000_000), "19 GB");
        assert_eq!(format_bytes(986_000_000), "986 MB");
        assert_eq!(format_memory(17_179_869_184), "16 GB");
        assert_eq!(format_memory(7 << 29), "3.5 GB");
    }

    #[test]
    fn reads_brands_and_sizes_from_names() {
        assert_eq!(brand_icon("Qwen3-8B-GGUF", "unsloth"), Some("extensions/icons/athas.model.qwen3.svg"));
        assert_eq!(brand_icon("whatever", "google"), Some("extensions/icons/athas.model.gemma3.svg"));
        assert_eq!(brand_icon("Ornith-1.5-9B-GGUF", "ornith-ai"), None);
        assert_eq!(parameters_from_name("Qwen3-8B-GGUF"), Some(8.0));
        assert_eq!(parameters_from_name("Qwen4-35B-A3B-GGUF"), Some(35.0));
        assert_eq!(parameters_from_name("Qwen2.5-Coder-1.5B-Instruct-GGUF"), Some(1.5));
        assert_eq!(parameters_from_name("Ornith-1.5-9B-GGUF"), Some(9.0));
        assert_eq!(parameters_from_name("tinyllama-GGUF"), None);
    }

    #[test]
    fn vm_stat_counts_reclaimable_pages() {
        let text = "Mach Virtual Memory Statistics: (page size of 16384 bytes)\nPages free:      10.\nPages active:    99.\nPages inactive:  20.\nPages speculative: 3.\nPages purgeable: 7.\n";
        assert_eq!(parse_vm_stat(text), Some(40 * 16384));
    }
}
