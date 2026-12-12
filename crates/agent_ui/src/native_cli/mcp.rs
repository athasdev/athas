use super::{AgentCommand, Provider};
use ai_mcp::{McpServerConfig, McpTransportKind};
use serde_json::{Value, json};
use std::{fs, io, path::Path};

pub(super) fn supported(provider: Provider, server: &McpServerConfig) -> bool {
    provider == Provider::Claude || server.setting.transport != McpTransportKind::Sse
}

fn config(provider: Provider, servers: &[McpServerConfig], mut base: Value) -> io::Result<Value> {
    let entries = base
        .as_object_mut()
        .ok_or_else(|| io::Error::other("Invalid MCP configuration"))?
        .entry("mcpServers")
        .or_insert_with(|| json!({}))
        .as_object_mut()
        .ok_or_else(|| io::Error::other("Invalid MCP server list"))?;
    for server in servers.iter().filter(|s| supported(provider, s)) {
        let setting = &server.setting;
        let pairs = |values: &[ai_mcp::McpNameValue]| {
            values.iter().filter(|v| !v.name.trim().is_empty()).map(|v| (v.name.trim().to_owned(), json!(v.value))).collect::<serde_json::Map<_, _>>()
        };
        let mut entry = match setting.transport {
            McpTransportKind::Stdio => json!({"command":setting.command,"args":setting.args,"env":pairs(&server.secrets.env)}),
            McpTransportKind::Http if provider == Provider::Antigravity => json!({"serverUrl":setting.url,"headers":pairs(&server.secrets.headers)}),
            _ => json!({"url":setting.url,"headers":pairs(&server.secrets.headers)}),
        };
        if provider == Provider::Claude {
            entry["type"] = json!(match setting.transport {
                McpTransportKind::Stdio => "stdio",
                McpTransportKind::Http => "http",
                McpTransportKind::Sse => "sse",
            });
        }
        let name = setting.name.trim();
        if entries.contains_key(name) {
            if entries[name] == entry {
                continue;
            }
            return Err(io::Error::other(format!("MCP server {name} already exists in Antigravity or Athas. Rename one of the servers.")));
        }
        entries.insert(name.to_owned(), entry);
    }
    Ok(base)
}

fn overlay(home: &Path, session: &Path) -> io::Result<Value> {
    let source = home.join(".gemini");
    let target = session.join(".gemini");
    fs::create_dir_all(target.join("config"))?;
    let cli = source.join("antigravity-cli");
    if cli.is_dir() {
        #[cfg(unix)]
        std::os::unix::fs::symlink(cli, target.join("antigravity-cli"))?;
        #[cfg(windows)]
        std::os::windows::fs::symlink_dir(cli, target.join("antigravity-cli")).map_err(|error| {
            io::Error::new(error.kind(), format!("Cannot link Antigravity's CLI state for MCP. Windows needs permission to create symbolic links. Disable Athas MCP servers to continue without them. {error}"))
        })?;
    }
    match fs::read(source.join("config/mcp_config.json")) {
        Ok(bytes) => Ok(serde_json::from_slice(&bytes)?),
        Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(json!({})),
        Err(err) => Err(err),
    }
}

pub(super) fn prepare(provider: Provider, command: &mut AgentCommand, servers: &[McpServerConfig]) -> io::Result<Option<tempfile::TempDir>> {
    if !servers.iter().any(|s| supported(provider, s)) {
        return Ok(None);
    }
    let dir = tempfile::Builder::new().prefix("athas-mcp-").tempdir()?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(dir.path(), fs::Permissions::from_mode(0o700))?;
    }
    let (file, base) = match provider {
        Provider::Claude => {
            let file = dir.path().join("mcp.json");
            command.args.extend(["--mcp-config".into(), file.to_string_lossy().into_owned()]);
            (file, json!({}))
        }
        Provider::Antigravity => {
            let home = dirs::home_dir().ok_or_else(|| io::Error::other("No home directory for Antigravity"))?;
            let base = overlay(&home, dir.path())?;
            command.env.push(("HOME".into(), dir.path().to_string_lossy().into_owned()));
            #[cfg(windows)]
            command.env.push(("USERPROFILE".into(), dir.path().to_string_lossy().into_owned()));
            (dir.path().join(".gemini/config/mcp_config.json"), base)
        }
    };
    let data = config(provider, servers, base)?;
    let mut options = fs::OpenOptions::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    serde_json::to_writer(options.create_new(true).write(true).open(file)?, &data)?;
    Ok(Some(dir))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn isolated_home_preserves_existing_servers_and_leaves_no_secrets_in_arguments() {
        let home = tempfile::tempdir().unwrap();
        let dir = tempfile::tempdir().unwrap();
        fs::create_dir_all(home.path().join(".gemini/config")).unwrap();
        let path = home.path().join(".gemini/config/mcp_config.json");
        let original = r#"{"mcpServers":{"original":{"command":"test"}}}"#;
        fs::write(&path, original).unwrap();
        fs::create_dir_all(home.path().join(".gemini/config/projects")).unwrap();
        fs::write(home.path().join(".gemini/config/config.json"), "{}").unwrap();
        let base = overlay(home.path(), dir.path()).unwrap();
        assert!(!dir.path().join(".gemini/config/config.json").exists());
        assert!(!dir.path().join(".gemini/config/projects").exists());
        let servers = ai_mcp::configured_servers(
            &[
                json!({"id":"web","name":"web","transport":"http","url":"https://example.org/mcp"}),
                json!({"id":"local","name":"local","transport":"stdio","command":"node"}),
                json!({"id":"old","name":"old","transport":"sse","url":"https://example.org/sse"}),
            ],
            |_| Some(r#"{"headers":[{"name":"Authorization","value":"private-token"}]}"#.into()),
        );
        let agy = config(Provider::Antigravity, &servers, base).unwrap();
        assert_eq!(agy["mcpServers"]["original"]["command"], "test");
        assert_eq!(agy["mcpServers"]["web"]["serverUrl"], "https://example.org/mcp");
        assert_eq!(agy["mcpServers"]["web"]["headers"]["Authorization"], "private-token");
        assert!(agy["mcpServers"]["old"].is_null());
        assert_eq!(agy["mcpServers"]["local"]["command"], "node");
        assert_eq!(fs::read_to_string(path).unwrap(), original);
        let mut command = AgentCommand { program: "claude".into(), args: vec![], env: vec![] };
        let temp = prepare(Provider::Claude, &mut command, &servers).unwrap();
        assert!(!command.args.join(" ").contains("private-token"));
        let file = Path::new(&command.args[1]);
        let config: Value = serde_json::from_slice(&fs::read(file).unwrap()).unwrap();
        assert_eq!(config["mcpServers"]["old"]["type"], "sse");
        drop(temp);
        assert!(!file.exists());
    }
}
