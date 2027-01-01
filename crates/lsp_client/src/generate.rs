//! Builds `assets/lsp/servers.json` from the `capabilities.lsp` sections of the extension
//! manifests in the Athas checkout next to this repository:
//! `cargo test -p lsp_client -- --ignored regenerate_servers_json`.

use std::{collections::BTreeMap, path::PathBuf};

use serde_json::Value;

use crate::registry::{LanguageEntry, ServerEntry, ServerTable};

/// The executable when it is not the server's name (`crates/tooling/src/registry.rs` and the
/// packages' `bin` entries).
const COMMANDS: &[(&str, &str)] = &[("pyright", "pyright-langserver"), ("elixir-ls", "language_server.sh")];

fn root_markers(server: &str) -> Vec<String> {
    let markers: &[&str] = match server {
        "rust-analyzer" => &["Cargo.toml", "rust-project.json"],
        "typescript-language-server" | "vue-language-server" | "svelte-language-server" | "astro-ls" => {
            &["package.json", "tsconfig.json", "jsconfig.json"]
        }
        "pyright" => &["pyproject.toml", "setup.py", "setup.cfg", "requirements.txt", "pyrightconfig.json"],
        "gopls" => &["go.work", "go.mod"],
        "clangd" => &["compile_commands.json", "compile_flags.txt", "CMakeLists.txt", ".clangd"],
        "zls" => &["build.zig"],
        "blood" => &["workspace.blood", "package.blood"],
        "elp" => &[".elp.toml", "rebar.config"],
        "lua-language-server" => &[".luarc.json"],
        _ => &["package.json"],
    };
    markers.iter().map(|marker| marker.to_string()).collect()
}

/// The table the manifests describe, or `None` when the checkout has no `extensions/official`.
fn table_from_manifests() -> Option<ServerTable> {
    let manifest_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let extensions = manifest_dir.join("../../extensions/official");
    if !extensions.exists() {
        return None;
    }
    let mut folders: Vec<PathBuf> = std::fs::read_dir(&extensions).expect("extensions/official exists").flatten().map(|entry| entry.path()).collect();
    folders.sort();
    let mut table = ServerTable { languages: Vec::new(), servers: BTreeMap::new() };
    for folder in folders {
        let Ok(text) = std::fs::read_to_string(folder.join("extension.json")) else { continue };
        let manifest: Value = serde_json::from_str(&text).expect("a valid manifest");
        let Some(lsp) = manifest.pointer("/capabilities/lsp") else { continue };
        let Some(name) = lsp.get("name").and_then(Value::as_str) else { continue };
        let strings = |value: Option<&Value>| -> Vec<String> {
            value.and_then(Value::as_array).map(|items| items.iter().filter_map(Value::as_str).map(str::to_string).collect()).unwrap_or_default()
        };
        let command = COMMANDS.iter().find(|(server, _)| *server == name).map(|(_, command)| command.to_string()).unwrap_or_else(|| name.to_string());
        table.servers.entry(name.to_string()).or_insert_with(|| ServerEntry {
            runtime: lsp.get("runtime").and_then(Value::as_str).unwrap_or("binary").to_string(),
            command,
            package: lsp.get("package").and_then(Value::as_str).map(str::to_string),
            args: strings(lsp.get("args")),
            initialization_options: lsp.get("initializationOptions").cloned(),
            root_markers: root_markers(name),
        });
        for language in manifest.get("languages").and_then(Value::as_array).into_iter().flatten() {
            let Some(id) = language.get("id").and_then(Value::as_str) else { continue };
            if table.languages.iter().any(|entry| entry.id == id) {
                continue;
            }
            table.languages.push(LanguageEntry {
                id: id.to_string(),
                extensions: strings(language.get("extensions")).iter().map(|extension| extension.trim_start_matches('.').to_ascii_lowercase()).collect(),
                filenames: strings(language.get("filenames")),
                server: name.to_string(),
            });
        }
    }
    Some(table)
}

#[test]
#[ignore = "rewrites assets/lsp/servers.json from the Athas checkout"]
fn regenerate_servers_json() {
    let Some(table) = table_from_manifests() else { return };
    let json = serde_json::to_string_pretty(&table).unwrap();
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../assets/lsp/servers.json");
    std::fs::write(path, json + "\n").unwrap();
}

/// `assets/lsp/servers.json` is generated from the manifests, and the generator is an ignored
/// test — so nothing ran when a manifest changed. This does, on every `cargo test`: run
/// `cargo test -p lsp_client -- --ignored regenerate_servers_json` when it fails.
#[test]
fn servers_json_matches_the_manifests() {
    let Some(table) = table_from_manifests() else { return };
    let current = crate::registry::table();
    let names = |table: &ServerTable| table.languages.iter().map(|entry| entry.id.clone()).collect::<Vec<_>>();
    assert_eq!(names(current), names(&table), "the languages in assets/lsp/servers.json are stale");
    assert_eq!(current.servers.keys().collect::<Vec<_>>(), table.servers.keys().collect::<Vec<_>>(), "the servers in assets/lsp/servers.json are stale");
    for (language, expected) in current.languages.iter().zip(&table.languages) {
        assert_eq!((&language.extensions, &language.filenames, &language.server), (&expected.extensions, &expected.filenames, &expected.server), "{} is stale", language.id);
    }
    for (name, expected) in &table.servers {
        let server = &current.servers[name];
        assert_eq!(
            (&server.runtime, &server.command, &server.package, &server.args, &server.initialization_options, &server.root_markers),
            (&expected.runtime, &expected.command, &expected.package, &expected.args, &expected.initialization_options, &expected.root_markers),
            "{name} is stale"
        );
    }
}
