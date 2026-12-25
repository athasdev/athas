//! The Ollama server, for machines Athas's own engine has no build for (Intel Macs): whether it
//! answers, the models it has pulled, and pulls and deletes with progress.

use std::collections::{HashMap, HashSet};
use std::io::{BufRead as _, BufReader};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use anyhow::{Result, anyhow, bail};

use super::{Ollama, capitalize, format_bytes};

pub(super) fn agent(timeout: Option<Duration>) -> ureq::Agent {
    ureq::Agent::config_builder().timeout_global(timeout).http_status_as_error(false).build().into()
}

/// Where Ollama keeps models: `OLLAMA_MODELS`, else `~/.ollama/models`.
pub(super) fn models_dir() -> PathBuf {
    std::env::var_os("OLLAMA_MODELS")
        .map(PathBuf::from)
        .or_else(|| dirs::home_dir().map(|home| home.join(".ollama").join("models")))
        .unwrap_or_else(|| PathBuf::from("/"))
}

pub(super) fn check(url: &str) -> Result<(Ollama, HashSet<String>)> {
    let agent = agent(Some(Duration::from_secs(3)));
    let tags = match agent.get(&format!("{url}/api/tags")).call() {
        Ok(mut response) if response.status().is_success() => response.body_mut().read_to_string()?,
        _ => return Ok((find().map_or(Ollama::Missing, |binary| Ollama::Stopped { binary }), HashSet::new())),
    };
    let value: serde_json::Value = serde_json::from_str(&tags)?;
    let installed = value["models"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|model| model["model"].as_str().or_else(|| model["name"].as_str()).map(str::to_string))
        .collect();
    let version = agent
        .get(&format!("{url}/api/version"))
        .call()
        .ok()
        .and_then(|mut response| response.body_mut().read_to_string().ok())
        .and_then(|body| serde_json::from_str::<serde_json::Value>(&body).ok())
        .and_then(|value| value["version"].as_str().map(str::to_string));
    Ok((Ollama::Running { version }, installed))
}

fn find() -> Option<PathBuf> {
    exec_path::find_executable("ollama").or_else(|| {
        ["/Applications/Ollama.app/Contents/Resources/ollama", "/usr/local/bin/ollama", "/opt/homebrew/bin/ollama"]
            .into_iter()
            .map(PathBuf::from)
            .find(|path| path.is_file())
    })
}

/// Starts `ollama serve` and waits until it answers.
pub(super) fn start(binary: &PathBuf, url: &str) -> Result<(Ollama, HashSet<String>)> {
    std::process::Command::new(binary)
        .arg("serve")
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .map_err(|error| anyhow!("Could not start Ollama: {error}"))?;
    for _ in 0..40 {
        std::thread::sleep(Duration::from_millis(250));
        if let Ok(found @ (Ollama::Running { .. }, _)) = check(url) {
            return Ok(found);
        }
    }
    bail!("Ollama started but did not answer at {url}")
}

pub(super) fn pull(url: &str, tag: &str, cancel: &AtomicBool, progress: &mut dyn FnMut(u64, u64, String)) -> Result<()> {
    let body = serde_json::json!({ "model": tag, "stream": true }).to_string();
    let mut response = agent(None)
        .post(&format!("{url}/api/pull"))
        .header("content-type", "application/json")
        .send(body)
        .map_err(|error| anyhow!("Could not reach Ollama: {error}"))?;
    let ok = response.status().is_success();
    let reader = BufReader::new(response.body_mut().as_reader());
    // A model is several layers, each reported on its own; the weights are most of it.
    let mut layers: HashMap<String, (u64, u64)> = HashMap::new();
    for line in reader.lines() {
        if cancel.load(Ordering::Relaxed) {
            bail!("cancelled");
        }
        let line = line?;
        let Ok(event) = serde_json::from_str::<serde_json::Value>(&line) else { continue };
        if let Some(error) = event["error"].as_str() {
            bail!("{error}");
        }
        let status = event["status"].as_str().unwrap_or_default();
        if status == "success" {
            return Ok(());
        }
        if let (Some(digest), Some(total)) = (event["digest"].as_str(), event["total"].as_u64()) {
            layers.insert(digest.to_string(), (event["completed"].as_u64().unwrap_or(0), total));
        }
        let (completed, total) = layers.values().fold((0, 0), |(c, t), (lc, lt)| (c + lc, t + lt));
        let label = if status.starts_with("pulling ") && total > 0 {
            format!("Downloading {} of {}", format_bytes(completed), format_bytes(total))
        } else {
            capitalize(status)
        };
        progress(completed, total, label);
    }
    if ok { bail!("Ollama stopped before the download finished") } else { bail!("Ollama refused the download") }
}

pub(super) fn delete(url: &str, tag: &str) -> Result<()> {
    let body = serde_json::json!({ "model": tag }).to_string();
    let mut response = agent(Some(Duration::from_secs(30)))
        .delete(&format!("{url}/api/delete"))
        .force_send_body()
        .header("content-type", "application/json")
        .send(body)
        .map_err(|error| anyhow!("Could not reach Ollama: {error}"))?;
    if response.status().is_success() || response.status().as_u16() == 404 {
        return Ok(());
    }
    let body = response.body_mut().read_to_string().unwrap_or_default();
    let message = serde_json::from_str::<serde_json::Value>(&body).ok().and_then(|value| value["error"].as_str().map(str::to_string));
    bail!("{}", message.unwrap_or_else(|| format!("Ollama answered {}", response.status())))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::installer::tests::serve;

    #[test]
    fn talks_to_ollama() {
        let events = [
            r#"{"status":"pulling manifest"}"#,
            r#"{"status":"pulling aaa","digest":"aaa","total":1000000000,"completed":500000000}"#,
            r#"{"status":"pulling bbb","digest":"bbb","total":1000000000,"completed":1000000000}"#,
            r#"{"status":"verifying sha256 digest"}"#,
            r#"{"status":"success"}"#,
        ]
        .join("\n");
        let url = serve(vec![
            ("/api/tags", br#"{"models":[{"name":"qwen3:8b","model":"qwen3:8b"}]}"#.to_vec()),
            ("/api/version", br#"{"version":"0.12.3"}"#.to_vec()),
            ("/api/pull", events.into_bytes()),
            ("/api/delete", Vec::new()),
        ]);
        let (state, installed) = check(&url).unwrap();
        assert_eq!(state, Ollama::Running { version: Some("0.12.3".into()) });
        assert!(installed.contains("qwen3:8b"));

        let mut seen = Vec::new();
        pull(&url, "qwen3:8b", &AtomicBool::new(false), &mut |completed, total, status| seen.push((completed, total, status))).unwrap();
        assert_eq!(seen[0].2, "Pulling manifest");
        assert_eq!((seen[2].0, seen[2].1), (1_500_000_000, 2_000_000_000));
        assert_eq!(seen[2].2, "Downloading 1.5 GB of 2.0 GB");
        assert!(pull(&url, "x", &AtomicBool::new(true), &mut |_, _, _| {}).is_err());
        delete(&url, "qwen3:8b").unwrap();

        let failing = serve(vec![("/api/pull", br#"{"error":"pull model manifest: file does not exist"}"#.to_vec())]);
        let error = pull(&failing, "nope:1b", &AtomicBool::new(false), &mut |_, _, _| {}).unwrap_err();
        assert_eq!(error.to_string(), "pull model manifest: file does not exist");
        assert!(matches!(check(&failing).unwrap().0, Ollama::Missing | Ollama::Stopped { .. }));
    }
}
