//! Hugging Face, the registry of open models: search its GGUF models and list a repository's
//! files, so any model there can be downloaded and run, not only the ones the catalog lists.

use std::time::Duration;

use anyhow::{Context as _, Result, bail};
use serde_json::Value;

use crate::manifest::{HuggingFaceFile, LocalModelContribution};

const API: &str = "https://huggingface.co/api";

/// A repository from a search.
#[derive(Clone, Debug, PartialEq)]
pub struct HubModel {
    /// `unsloth/Qwen3-8B-GGUF`.
    pub id: String,
    pub downloads: u64,
    pub likes: u64,
    /// Downloading needs a sign-in and an accepted licence.
    pub gated: bool,
    /// `text-generation`, `image-text-to-text`.
    pub task: Option<String>,
    pub license: Option<String>,
}

impl HubModel {
    pub fn author(&self) -> &str {
        self.id.split('/').next().unwrap_or_default()
    }

    pub fn name(&self) -> &str {
        self.id.split('/').nth(1).unwrap_or(&self.id)
    }
}

/// A GGUF file of a repository that runs on its own (no split parts, no image projector).
#[derive(Clone, Debug, PartialEq)]
pub struct HubFile {
    pub path: String,
    pub size: u64,
    pub sha256: String,
    /// `Q4_K_M`, `IQ4_XS`, `BF16`; empty when the name does not say.
    pub quantization: String,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct HubRepo {
    pub gated: bool,
    pub files: Vec<HubFile>,
    /// Split GGUFs left out, which the engine cannot download yet.
    pub skipped_split: usize,
}

fn agent() -> ureq::Agent {
    ureq::Agent::config_builder().timeout_global(Some(Duration::from_secs(20))).http_status_as_error(false).build().into()
}

fn get_json(url: &str) -> Result<Value> {
    let mut response = agent().get(url).call().context("could not reach Hugging Face")?;
    let status = response.status().as_u16();
    let body = response.body_mut().with_config().limit(16 * 1024 * 1024).read_to_string()?;
    if status != 200 {
        bail!("Hugging Face answered HTTP {status}");
    }
    Ok(serde_json::from_str(&body)?)
}

fn encode(text: &str) -> String {
    text.bytes()
        .map(|byte| match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => (byte as char).to_string(),
            b' ' => "+".to_string(),
            _ => format!("%{byte:02X}"),
        })
        .collect()
}

/// GGUF models matching `query` (the most downloaded when it is empty), most downloaded first.
pub fn search(query: &str, limit: usize) -> Result<Vec<HubModel>> {
    let mut url = format!("{API}/models?filter=gguf&sort=downloads&direction=-1&limit={limit}");
    for field in ["gated", "downloads", "likes", "pipeline_tag", "tags"] {
        url.push_str(&format!("&expand%5B%5D={field}"));
    }
    if !query.trim().is_empty() {
        url.push_str(&format!("&search={}", encode(query.trim())));
    }
    Ok(parse_search(&get_json(&url)?))
}

fn parse_search(value: &Value) -> Vec<HubModel> {
    value
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|model| {
            let id = model["id"].as_str()?.to_string();
            // Chat runs language models; speech, embedding and image models are no use to it.
            if model["pipeline_tag"].as_str().is_some_and(|task| !matches!(task, "text-generation" | "image-text-to-text" | "text2text-generation")) {
                return None;
            }
            let license = model["tags"].as_array().into_iter().flatten().filter_map(Value::as_str).find_map(|tag| tag.strip_prefix("license:").map(str::to_string));
            Some(HubModel {
                id,
                downloads: model["downloads"].as_u64().unwrap_or(0),
                likes: model["likes"].as_u64().unwrap_or(0),
                gated: is_gated(&model["gated"]),
                task: model["pipeline_tag"].as_str().map(str::to_string),
                license,
            })
        })
        .collect()
}

/// `false`, or `"auto"` / `"manual"` for a repository behind a licence.
fn is_gated(value: &Value) -> bool {
    match value {
        Value::Bool(gated) => *gated,
        Value::String(kind) => !kind.is_empty() && kind != "false",
        _ => false,
    }
}

/// The GGUF files of `repo` that can be downloaded and run, smallest first.
pub fn repo(repo: &str) -> Result<HubRepo> {
    let info = get_json(&format!("{API}/models/{repo}?expand%5B%5D=gated"))?;
    let tree = get_json(&format!("{API}/models/{repo}/tree/main?recursive=true"))?;
    let mut parsed = parse_tree(&tree);
    parsed.gated = is_gated(&info["gated"]);
    Ok(parsed)
}

fn parse_tree(tree: &Value) -> HubRepo {
    let mut repo = HubRepo::default();
    for entry in tree.as_array().into_iter().flatten() {
        let Some(path) = entry["path"].as_str() else { continue };
        let name = path.rsplit('/').next().unwrap_or(path);
        if !name.ends_with(".gguf") || name.to_lowercase().contains("mmproj") || name.starts_with("imatrix") {
            continue;
        }
        if is_split(name) {
            repo.skipped_split += 1;
            continue;
        }
        let Some(sha256) = entry["lfs"]["oid"].as_str().or_else(|| entry["lfs"]["sha256"].as_str()) else { continue };
        repo.files.push(HubFile {
            path: path.to_string(),
            size: entry["size"].as_u64().or_else(|| entry["lfs"]["size"].as_u64()).unwrap_or(0),
            sha256: sha256.to_string(),
            quantization: quantization(name),
        });
    }
    repo.files.sort_by_key(|file| file.size);
    repo
}

/// `model-00001-of-00003.gguf`.
fn is_split(name: &str) -> bool {
    let stem = name.trim_end_matches(".gguf");
    let mut parts = stem.rsplit('-');
    let (Some(total), Some(of), Some(index)) = (parts.next(), parts.next(), parts.next()) else { return false };
    of == "of" && total.chars().all(|c| c.is_ascii_digit()) && index.chars().all(|c| c.is_ascii_digit())
}

/// The quantization a file name carries: `Qwen3-8B-Q4_K_M.gguf` → `Q4_K_M`.
pub fn quantization(name: &str) -> String {
    let stem = name.trim_end_matches(".gguf");
    stem.split(['-', '.'])
        .rev()
        .map(|part| part.to_uppercase())
        .find(|part| {
            let starts = ["Q", "IQ", "TQ", "F16", "F32", "BF16", "MXFP"].iter().any(|prefix| part.starts_with(prefix));
            starts && part.len() <= 9 && part.chars().any(|c| c.is_ascii_digit()) && part.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
        })
        .unwrap_or_default()
}

/// The name a file of a repository is kept and served under: its file name, lowercased and
/// file-safe. `unsloth/Qwen3-8B-GGUF` `Qwen3-8B-Q4_K_M.gguf` → `qwen3-8b-q4_k_m`.
pub fn engine_name(file: &HubFile) -> String {
    let name = file.path.rsplit('/').next().unwrap_or(&file.path).trim_end_matches(".gguf").to_lowercase();
    name.chars().map(|c| if c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.') { c } else { '-' }).collect()
}

/// A downloadable model for `file` of `repo`, as the downloads and the fit check take it.
pub fn model(repo: &HubModel, file: &HubFile) -> LocalModelContribution {
    let base = repo.name().trim_end_matches("-GGUF").trim_end_matches("-gguf").trim_end_matches("_GGUF");
    let name = if file.quantization.is_empty() { base.to_string() } else { format!("{base} {}", file.quantization) };
    LocalModelContribution {
        id: engine_name(file),
        name,
        parameters: String::new(),
        quantization: file.quantization.clone(),
        size: file.size,
        memory: None,
        context_length: 0,
        capabilities: Vec::new(),
        hugging_face: Some(HuggingFaceFile { repo: repo.id.clone(), file: file.path.clone(), sha256: file.sha256.clone() }),
    }
}

/// The file to offer first: Q4_K_M when there is one (the usual balance of size and quality),
/// else the largest that fits `budget` bytes, else the smallest.
pub fn preferred(files: &[HubFile], fits: impl Fn(&HubFile) -> bool) -> Option<&HubFile> {
    files
        .iter()
        .find(|file| file.quantization == "Q4_K_M" && fits(file))
        .or_else(|| files.iter().filter(|file| fits(file)).max_by_key(|file| file.size))
        .or_else(|| files.first())
}

/// `1.2M`, `38K`.
pub fn format_count(count: u64) -> String {
    match count {
        0..1_000 => count.to_string(),
        1_000..1_000_000 => format!("{:.0}K", count as f64 / 1_000.),
        _ => format!("{:.1}M", count as f64 / 1_000_000.),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_search_results_and_repositories() {
        let search = serde_json::json!([
            {"id": "unsloth/Qwen3-8B-GGUF", "downloads": 1234567, "likes": 89, "gated": false, "pipeline_tag": "text-generation", "tags": ["gguf", "license:apache-2.0"]},
            {"id": "google/gemma-x-GGUF", "downloads": 5, "likes": 1, "gated": "manual"},
            {"id": "someone/whisper-GGUF", "pipeline_tag": "automatic-speech-recognition"}
        ]);
        let models = parse_search(&search);
        assert_eq!(models.len(), 2);
        assert_eq!(models[0].author(), "unsloth");
        assert_eq!(models[0].license.as_deref(), Some("apache-2.0"));
        assert!(!models[0].gated && models[1].gated);

        let tree = serde_json::json!([
            {"path": "README.md", "size": 10},
            {"path": "Qwen3-8B-Q4_K_M.gguf", "size": 5_000_000_000u64, "lfs": {"oid": "a".repeat(64), "size": 5_000_000_000u64}},
            {"path": "Qwen3-8B-Q8_0.gguf", "size": 8_700_000_000u64, "lfs": {"oid": "b".repeat(64)}},
            {"path": "BF16/Qwen3-8B-BF16-00001-of-00002.gguf", "size": 9, "lfs": {"oid": "c".repeat(64)}},
            {"path": "mmproj-F16.gguf", "size": 9, "lfs": {"oid": "d".repeat(64)}}
        ]);
        let repo = parse_tree(&tree);
        assert_eq!(repo.files.len(), 2);
        assert_eq!(repo.skipped_split, 1);
        assert_eq!(repo.files[0].quantization, "Q4_K_M");
        assert_eq!(engine_name(&repo.files[0]), "qwen3-8b-q4_k_m");
        let model = model(&models[0], &repo.files[0]);
        assert_eq!(model.name, "Qwen3-8B Q4_K_M");
        assert_eq!(model.hugging_face.unwrap().url(), "https://huggingface.co/unsloth/Qwen3-8B-GGUF/resolve/main/Qwen3-8B-Q4_K_M.gguf");
        assert_eq!(preferred(&repo.files, |_| true).unwrap().quantization, "Q4_K_M");
        assert_eq!(preferred(&repo.files, |file| file.size > 6_000_000_000).unwrap().quantization, "Q8_0");
    }

    #[test]
    fn names_quantizations() {
        assert_eq!(quantization("Qwen3-Coder-30B-A3B-Instruct-UD-Q4_K_XL.gguf"), "Q4_K_XL");
        assert_eq!(quantization("gpt-oss-20b-MXFP4.gguf"), "MXFP4");
        assert_eq!(quantization("model.IQ4_XS.gguf"), "IQ4_XS");
        assert_eq!(quantization("phi-4-F16.gguf"), "F16");
        assert_eq!(quantization("tinyllama.gguf"), "");
        assert!(is_split("x-00001-of-00003.gguf") && !is_split("qwen3-8b.gguf"));
        assert_eq!(format_count(1_234_567), "1.2M");
    }
}
