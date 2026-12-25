//! What the Integrations page asks for: look at the machine, download a model, delete it, use it
//! in chat; and the built-in engine's life, started with the app when models are here and
//! stopped when it quits.

use std::collections::HashSet;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use anyhow::{Result, anyhow, bail};
use gpui::{App, AppContext as _};

use super::*;

/// Sets the global up, looks at the machine, and starts the engine when models are waiting for
/// it. Call once at start-up.
pub fn init(cx: &mut App) {
    if cx.has_global::<LocalModels>() {
        return;
    }
    cx.set_global(LocalModels::default());
    cx.on_app_quit(|cx| {
        let running = cx.try_global::<LocalModels>().is_some();
        if running {
            let process = cx.update_global::<LocalModels, _>(|models, _| models.running.take());
            if let Some(process) = process {
                engine::stop(process);
            }
        }
        async {}
    })
    .detach();
    refresh(cx);
    if backend(cx) == Backend::BuiltIn {
        let has_models = cx.background_spawn(async { !engine::downloaded().is_empty() });
        cx.spawn(async move |cx| {
            if has_models.await {
                cx.update(start_engine);
            }
        })
        .detach();
    }
}

/// Looks at the machine and at what is downloaded. Cheap enough for whenever a model page opens.
pub fn refresh(cx: &mut App) {
    if LocalModels::get(cx).is_some_and(|models| models.checking) {
        return;
    }
    update(cx, |models| models.checking = true);
    let backend = backend(cx);
    let url = ollama_url(cx);
    let work = cx.background_spawn(async move {
        match backend {
            Backend::BuiltIn => {
                let installed = engine::downloaded();
                let engine = match engine::pick(false).and_then(engine::server_binary) {
                    Some(_) => Engine::Stopped,
                    None => Engine::NotInstalled,
                };
                (system::probe(engine::models_dir()), Ok((Ollama::Unknown, installed)), Some((engine, engine::library())))
            }
            Backend::Ollama => {
                let ollama = match &url {
                    Some(url) => ollama::check(url),
                    None => Ok((Ollama::Remote, HashSet::new())),
                };
                (system::probe(ollama::models_dir()), ollama, None)
            }
        }
    });
    cx.spawn(async move |cx| {
        let (system, found, engine) = work.await;
        cx.update(|cx| {
            let catalog: Vec<LocalModelContribution> = crate::get(cx).catalog().entries().iter().chain(crate::Catalog::bundled_models()).flat_map(|entry| entry.manifest.local_models().cloned().collect::<Vec<_>>()).collect();
            let mut downloaded_entries = None;
            update(cx, |models| {
                models.checking = false;
                models.system = Some(system);
                let (state, installed) = found.unwrap_or_else(|_| (Ollama::Missing, HashSet::new()));
                models.ollama = state;
                models.installed = installed;
                // A running or starting engine knows better than the files on disk.
                if let Some((engine, mut library)) = engine {
                    // Models downloaded before `models.json` named them take the catalog's name.
                    for entry in library.iter_mut().filter(|entry| entry.name == entry.id) {
                        if let Some(model) = catalog.iter().find(|model| model.engine_name() == entry.id) {
                            entry.name = model.name.clone();
                            entry.repo = model.hugging_face.as_ref().map(|file| file.repo.clone());
                            entry.file = model.hugging_face.as_ref().map(|file| file.file.clone());
                            engine::record(entry.clone());
                        }
                    }
                    models.library = library;
                    downloaded_entries = Some(hub_entries(&models.library, &catalog));
                    if matches!(models.engine, Engine::Unknown | Engine::NotInstalled | Engine::Stopped) {
                        models.engine = engine;
                    }
                }
            });
            if let Some(entries) = downloaded_entries {
                crate::set_local_model_entries(entries, cx);
            }
        });
    })
    .detach();
}

/// The id a model downloaded from Hugging Face is listed under in Integrations.
pub fn hub_entry_id(engine_name: &str) -> String {
    format!("hf.{engine_name}")
}

/// Catalog entries for the downloaded models no catalog size is: each its own, installed.
fn hub_entries(library: &[engine::Recorded], catalog: &[LocalModelContribution]) -> Vec<crate::CatalogEntry> {
    library
        .iter()
        .filter(|record| !catalog.iter().any(|model| model.engine_name() == record.id))
        .filter_map(|record| {
            let author = record.repo.as_deref().and_then(|repo| repo.split('/').next()).unwrap_or("Added by hand");
            let source = match (&record.repo, &record.file) {
                (Some(repo), Some(file)) => format!("Downloaded from Hugging Face: {repo}, {file}."),
                _ => "A GGUF model added to the models folder by hand.".to_string(),
            };
            let manifest: crate::ExtensionManifest = serde_json::from_value(serde_json::json!({
                "$schema": crate::manifest::SCHEMA_URL,
                "id": hub_entry_id(&record.id),
                "name": record.id,
                "displayName": record.name,
                "description": source,
                "version": "1.0.0",
                "publisher": author,
                "categories": ["AI"],
                "contributes": { "localModels": [{
                    "id": record.id,
                    "name": record.name,
                    "parameters": "",
                    "quantization": hub::quantization(record.file.as_deref().unwrap_or(&record.id)),
                    "size": record.size.max(1),
                }] },
            }))
            .ok()?;
            let icon = super::brand_icon(&record.name, author).map(|path| crate::ExtensionIcon::Embedded { path: path.into(), monochrome: true });
            Some(crate::CatalogEntry { path: format!("models/{}", record.id), kind: crate::ExtensionKind::Model, manifest: std::sync::Arc::new(manifest), icon })
        })
        .collect()
}

/// Downloads the catalog's model with id `id`: its GGUF (and the engine, the first time) for the
/// built-in engine, or an Ollama pull.
pub fn pull(id: &str, cx: &mut App) {
    match (backend(cx), find_model(id, cx)) {
        (Backend::BuiltIn, Some(model)) => pull_model(model, cx),
        (Backend::BuiltIn, None) => update(cx, |models| {
            models.errors.insert(id.to_string(), format!("{id} is not in the catalog").into());
        }),
        (Backend::Ollama, model) => start_pull(id.to_string(), model, cx),
    }
}

/// Downloads `model` (a catalog size, or a file from Hugging Face) for the built-in engine.
pub fn pull_model(model: LocalModelContribution, cx: &mut App) {
    start_pull(model.id.clone(), Some(model), cx);
}

fn start_pull(id: String, model: Option<LocalModelContribution>, cx: &mut App) {
    if LocalModels::get(cx).is_some_and(|models| models.pulls.contains_key(&id)) {
        return;
    }
    let cancel = Arc::new(AtomicBool::new(false));
    update(cx, |models| {
        models.errors.remove(&id);
        models.pulls.insert(id.clone(), Pull { status: "Starting download".into(), cancel: cancel.clone(), ..Default::default() });
    });
    let (sender, mut receiver) = futures::channel::mpsc::unbounded::<(u64, u64, String)>();
    let mut report = move |completed: u64, total: u64, status: String| {
        sender.unbounded_send((completed, total, status)).ok();
    };
    let backend = backend(cx);
    let url = ollama_url(cx);
    let work = cx.background_spawn({
        let (id, cancel) = (id.clone(), cancel.clone());
        async move {
            match backend {
                Backend::BuiltIn => download_model(model.ok_or_else(|| anyhow!("{id} is not in the catalog"))?, &cancel, &mut report),
                Backend::Ollama => ollama::pull(&url.ok_or_else(|| anyhow!("Ollama Cloud cannot download models"))?, &id, &cancel, &mut report),
            }
        }
    });
    let progress_id = id.clone();
    cx.spawn(async move |cx| {
        use futures::StreamExt as _;
        while let Some((completed, total, status)) = receiver.next().await {
            cx.update(|cx| {
                update(cx, |models| {
                    if let Some(pull) = models.pulls.get_mut(&progress_id) {
                        pull.completed = completed;
                        pull.total = total;
                        pull.status = status;
                    }
                });
            });
        }
    })
    .detach();
    cx.spawn(async move |cx| {
        let result = work.await;
        cx.update(|cx| {
            let mut finished = false;
            update(cx, |models| {
                let cancelled = models.pulls.remove(&id).is_some_and(|pull| pull.cancel.load(Ordering::Relaxed));
                match result {
                    Ok(()) => {
                        finished = true;
                        let key = if models.backend == Backend::BuiltIn { engine_name(&id) } else { id.clone() };
                        models.installed.insert(key);
                    }
                    Err(_) if cancelled => {}
                    Err(error) => {
                        models.errors.insert(id.clone(), format!("{error:#}").into());
                    }
                }
            });
            if finished && backend == Backend::BuiltIn {
                // The engine reads the models folder when it starts.
                restart_engine(cx);
            }
            refresh(cx);
        });
    })
    .detach();
}

fn download_model(model: LocalModelContribution, cancel: &AtomicBool, report: &mut dyn FnMut(u64, u64, String)) -> Result<()> {
    fetch_model(&model, cancel, report)?;
    let file = model.hugging_face.as_ref();
    engine::record(engine::Recorded {
        id: model.engine_name(),
        name: model.name.clone(),
        repo: file.map(|file| file.repo.clone()),
        file: file.map(|file| file.file.clone()),
        size: model.size,
    });
    Ok(())
}

fn fetch_model(model: &LocalModelContribution, cancel: &AtomicBool, report: &mut dyn FnMut(u64, u64, String)) -> Result<()> {
    let Some(file) = model.hugging_face.clone() else { bail!("{} has no download for Athas's engine", model.name) };
    let asset = engine::pick(false).ok_or_else(|| anyhow!("Athas's engine has no build for this machine"))?;
    if engine::server_binary(asset).is_none() {
        report(0, asset.size, "Downloading the model engine".into());
        engine::install(asset, cancel, &mut |have| report(have, asset.size, "Downloading the model engine".into()))?;
    }
    let dest = engine::model_path(&model.engine_name());
    if let Some(free) = system::free_disk(&engine::models_dir()) {
        let partial = std::fs::metadata(download::part_path(&dest)).map_or(0, |meta| meta.len());
        if free + partial < model.size {
            bail!("Needs {} free on disk; {} is free", format_bytes(model.size - partial), format_bytes(free));
        }
    }
    let total = model.size;
    download::fetch(&file.url(), total, &file.sha256, &dest, cancel, &mut |have| {
        report(have, total, format!("Downloading {} of {}", format_bytes(have), format_bytes(total)));
    })
}

pub fn cancel_pull(id: &str, cx: &mut App) {
    if let Some(pull) = LocalModels::get(cx).and_then(|models| models.pulls.get(id)) {
        pull.cancel.store(true, Ordering::Relaxed);
    }
}

/// Deletes the model with id `id` from this machine.
pub fn delete(id: &str, cx: &mut App) {
    let id = id.to_string();
    update(cx, |models| {
        models.errors.remove(&id);
        models.deleting.insert(id.clone());
    });
    let backend = backend(cx);
    let url = ollama_url(cx);
    let work = cx.background_spawn({
        let id = id.clone();
        async move {
            match backend {
                Backend::BuiltIn => {
                    let path = engine::model_path(&engine_name(&id));
                    let _ = std::fs::remove_file(download::part_path(&path));
                    engine::forget(&engine_name(&id));
                    match std::fs::remove_file(&path) {
                        Err(error) if error.kind() != std::io::ErrorKind::NotFound => Err(anyhow!("Could not delete {}: {error}", path.display())),
                        _ => Ok(()),
                    }
                }
                Backend::Ollama => ollama::delete(&url.ok_or_else(|| anyhow!("Ollama Cloud models cannot be deleted from here"))?, &id),
            }
        }
    });
    cx.spawn(async move |cx| {
        let result = work.await;
        cx.update(|cx| {
            let deleted = result.is_ok();
            update(cx, |models| {
                models.deleting.remove(&id);
                match result {
                    Ok(()) => {
                        let key = if models.backend == Backend::BuiltIn { engine_name(&id) } else { id.clone() };
                        models.installed.remove(&key);
                    }
                    Err(error) => {
                        models.errors.insert(id.clone(), format!("{error:#}").into());
                    }
                }
            });
            if deleted && in_use(&id, cx) {
                settings::update(cx, |settings| settings.ai_model_id.clear());
            }
            if deleted && backend == Backend::BuiltIn {
                restart_engine(cx);
                refresh(cx);
            }
        });
    })
    .detach();
}

/// Makes the model with id `id` the one chats use.
pub fn use_model(id: &str, cx: &mut App) {
    let (provider, model) = chat_model(id, cx);
    settings::update(cx, |settings| {
        settings.ai_provider_id = provider.into();
        settings.ai_model_id = model;
    });
    if backend(cx) == Backend::BuiltIn && !matches!(LocalModels::get(cx).map(|models| &models.engine), Some(Engine::Running { .. } | Engine::Starting)) {
        start_engine(cx);
    }
}

/// Starts `ollama serve` when Ollama is installed but not running, then checks again.
pub fn start_ollama(cx: &mut App) {
    let Some(Ollama::Stopped { binary }) = LocalModels::get(cx).map(|models| models.ollama.clone()) else { return };
    update(cx, |models| models.starting = true);
    let url = ollama_url(cx).unwrap_or_else(|| DEFAULT_OLLAMA_URL.into());
    let work = cx.background_spawn(async move { ollama::start(&binary, &url) });
    cx.spawn(async move |cx| {
        let result = work.await;
        cx.update(|cx| {
            update(cx, |models| {
                models.starting = false;
                match result {
                    Ok((state, installed)) => {
                        models.ollama = state;
                        models.installed = installed;
                        models.errors.remove("ollama");
                    }
                    Err(error) => {
                        models.errors.insert("ollama".into(), format!("{error:#}").into());
                    }
                }
            });
        });
    })
    .detach();
}

/// Starts the engine unless it runs or is starting.
fn start_engine(cx: &mut App) {
    if matches!(LocalModels::get(cx).map(|models| &models.engine), Some(Engine::Running { .. } | Engine::Starting)) {
        return;
    }
    restart_engine(cx);
}

/// Stops the engine if it runs and starts it again over the models folder; leaves it stopped
/// when no model is downloaded.
pub fn restart_engine(cx: &mut App) {
    if backend(cx) != Backend::BuiltIn {
        return;
    }
    let mut old = None;
    update(cx, |models| {
        old = models.running.take();
        models.engine = Engine::Starting;
    });
    let work = cx.background_spawn(async move {
        if let Some(old) = old {
            engine::stop(old);
        }
        if engine::downloaded().is_empty() {
            return Ok(None);
        }
        launch().map(Some)
    });
    cx.spawn(async move |cx| {
        let result = work.await;
        cx.update(|cx| {
            update(cx, |models| match result {
                Ok(Some((running, gpu))) => {
                    models.running = Some(running);
                    models.engine = Engine::Running { gpu };
                }
                Ok(None) => models.engine = Engine::Stopped,
                Err(error) => models.engine = Engine::Failed(format!("{error:#}").into()),
            });
            // Chats ask which models the engine serves when they open their model menu; the
            // AI settings drop what they learned while it was down.
            cx.refresh_windows();
        });
    })
    .detach();
}

/// Starts the GPU build, or the CPU build when the GPU one will not start (a Vulkan driver that
/// is there but broken). Installs the CPU build for that if it has to.
fn launch() -> Result<(engine::Running, bool)> {
    let never = AtomicBool::new(false);
    let asset = engine::pick(false).ok_or_else(|| anyhow!("Athas's engine has no build for this machine"))?;
    let binary = engine::install(asset, &never, &mut |_| {})?;
    match engine::start(&binary) {
        Ok(running) => Ok((running, asset.gpu)),
        Err(error) if asset.gpu => {
            let Some(cpu) = engine::pick(true).filter(|cpu| !cpu.gpu) else { return Err(error) };
            log::warn!("local models: the GPU engine did not start ({error:#}); trying the CPU build");
            let binary = engine::install(cpu, &never, &mut |_| {})?;
            Ok((engine::start(&binary)?, false))
        }
        Err(error) => Err(error),
    }
}

#[cfg(test)]
mod live {
    use super::*;

    /// Downloads the engine and Gemma 3 1B (about 830 MB) into the dev data folder, chats with
    /// it and stops the engine. Run by hand: `cargo test -p extensions --lib live -- --ignored`.
    #[test]
    #[ignore]
    fn downloads_runs_and_answers() {
        let catalog = crate::Catalog::bundled();
        let model = catalog.entries().iter().find_map(|entry| entry.manifest.local_models().find(|model| model.id == "gemma3:1b").cloned()).unwrap();
        let mut last = String::new();
        download_model(model.clone(), &AtomicBool::new(false), &mut |_, _, status| last = status).unwrap();
        println!("downloaded: {last}");
        assert!(engine::downloaded().contains("gemma3-1b"));
        let (running, gpu) = launch().unwrap();
        println!("engine at {} (gpu {gpu})", running.url);
        let engine: serde_json::Value = serde_json::from_slice(&std::fs::read(engine::root().join("engine.json")).unwrap()).unwrap();
        let key = engine["key"].as_str().unwrap();
        let agent: ureq::Agent = ureq::Agent::config_builder().http_status_as_error(false).build().into();
        let models = agent.get(&format!("{}/v1/models", running.url)).header("authorization", format!("Bearer {key}")).call().unwrap().body_mut().read_to_string().unwrap();
        println!("models: {}", &models[..models.len().min(120)]);
        assert!(models.contains("gemma3-1b"));
        let unauthorized = agent.get(&format!("{}/v1/models", running.url)).call().unwrap().status().as_u16();
        assert_eq!(unauthorized, 401);
        let body = serde_json::json!({"model": "gemma3-1b", "messages": [{"role": "user", "content": "Reply with the single word: ready"}], "max_tokens": 8}).to_string();
        let answer = agent.post(&format!("{}/v1/chat/completions", running.url)).header("authorization", format!("Bearer {key}")).header("content-type", "application/json").send(body).unwrap().body_mut().read_to_string().unwrap();
        println!("answer: {}", &answer[..answer.len().min(200)]);
        assert!(answer.contains("\"choices\""));
        engine::stop(running);
        assert!(!engine::root().join("engine.json").exists());
    }
}
