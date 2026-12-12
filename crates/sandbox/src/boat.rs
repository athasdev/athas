//! Boat (<https://boat.dev>) behind [`Provider`]. One host, one key, and every answer wrapped in
//! the same envelope (`{"ok": true, "type": "...", ...}`), which makes this the plainest of the
//! hosted providers: a command is a POST that returns an exit code and two strings.
//!
//! Two of Boat's own limits are handled here rather than passed on. A command may not ask for
//! more than ten minutes, so a longer one is clamped and reported as timed out by us instead of
//! rejected by Boat before it starts. A file may not be written larger than five megabytes, so a
//! workspace archive over that goes in pieces and is put back together with one `cat`.

use std::time::Duration;

use base64::Engine as _;
use serde_json::{Value, json};

use crate::{Error, Exec, Listed, Output, Provider, Result, Sandbox, Spec};

pub const ID: &str = "boat";
const API_BASE: &str = "https://boat.dev/api/v1";
/// Where Boat lets a file be written, and so where a workspace goes.
const ROOT: &str = "/home/user";
const API_TIMEOUT: Duration = Duration::from_secs(60);
const EXEC_GRACE: Duration = Duration::from_secs(10);
const TRANSFER_TIMEOUT: Duration = Duration::from_secs(5 * 60);
/// The longest Boat will run a command for; longer is rejected outright.
const MAX_COMMAND_SECONDS: u64 = 600;
/// The most Boat takes in one file write, with room under the five megabytes for base64's third.
const MAX_WRITE_BYTES: usize = 3 * 1024 * 1024;
/// What the pieces of a split write are called while they wait to be joined.
const PART_SUFFIX: &str = ".athas-part-";

pub struct Boat {
    api_key: String,
    base: String,
    client: reqwest::blocking::Client,
}

impl Boat {
    pub fn new(api_key: impl Into<String>) -> Self {
        Self { api_key: api_key.into(), base: API_BASE.into(), client: reqwest::blocking::Client::new() }
    }

    /// Points at another base, for a test server.
    pub fn with_base(mut self, base: impl Into<String>) -> Self {
        self.base = base.into().trim_end_matches('/').to_string();
        self
    }

    fn url(&self, path: &str) -> String {
        format!("{}{path}", self.base)
    }

    fn send(&self, request: reqwest::blocking::RequestBuilder, what: &str) -> Result<reqwest::blocking::Response> {
        let response = request.bearer_auth(&self.api_key).send().map_err(|error| {
            if error.is_timeout() {
                Error::unavailable(format!("{what}: Boat did not answer in time."))
            } else {
                Error::unavailable(format!("{what}: Boat could not be reached ({error})."))
            }
        })?;
        let status = response.status().as_u16();
        if (200..300).contains(&status) {
            return Ok(response);
        }
        let body = response.text().unwrap_or_default();
        Err(refused(status, &body, what))
    }

    /// The envelope, unwrapped. Boat can answer 200 with `ok: false`, so the status line is not
    /// the last word on whether the call worked.
    fn json(&self, request: reqwest::blocking::RequestBuilder, what: &str) -> Result<Value> {
        let value: Value = self
            .send(request, what)?
            .json()
            .map_err(|error| Error::protocol(format!("{what}: Boat's answer could not be read ({error}).")))?;
        if value.get("ok").and_then(Value::as_bool) == Some(false) {
            let status = value.get("status").and_then(Value::as_u64).unwrap_or(0) as u16;
            return Err(refused(status, &value.to_string(), what));
        }
        Ok(value)
    }

    /// Writes a file Boat will take whole.
    fn write_one(&self, sandbox: &Sandbox, path: &str, bytes: &[u8], what: &str) -> Result<()> {
        let body = json!({
            "path": path,
            "content": base64::engine::general_purpose::STANDARD.encode(bytes),
            "encoding": "base64",
        });
        self.json(self.client.put(self.url(&files_path(&sandbox.id))).timeout(TRANSFER_TIMEOUT).json(&body), what)?;
        Ok(())
    }

    /// Runs a command without the clamping and the timeout bookkeeping [`Provider::exec`] does:
    /// the file writer uses it to join its own pieces, where neither applies.
    fn plain_exec(&self, sandbox: &Sandbox, command: &str, what: &str) -> Result<Output> {
        let body = json!({ "command": command, "timeoutSeconds": MAX_COMMAND_SECONDS });
        let request = self.client.post(self.url(&commands_path(&sandbox.id))).timeout(Duration::from_secs(MAX_COMMAND_SECONDS) + EXEC_GRACE).json(&body);
        let answer = self.json(request, what)?;
        Ok(output_from(&answer))
    }
}

/// How often a detached command is asked about.
const DETACHED_POLL: Duration = Duration::from_secs(2);

/// The account's key, for a caller that wants Boat itself rather than a [`Provider`].
pub fn from_keychain() -> Result<Boat> {
    crate::keys::read(ID)?.map(Boat::new).ok_or_else(|| Error::auth("Boat is not signed in. Sign in on Boat's page in Integrations."))
}

impl Boat {
    /// Runs a command with no time limit of Boat's, reading its output as it comes, and stops
    /// it when `exec.timeout` runs out.
    fn exec_detached(&self, sandbox: &Sandbox, exec: &Exec) -> Result<Output> {
        let what = "Running a command";
        let mut body = json!({ "command": exec.command, "detached": true });
        if let Some(cwd) = &exec.cwd {
            body["cwd"] = json!(cwd);
        }
        let started = self.json(self.client.post(self.url(&commands_path(&sandbox.id))).timeout(API_TIMEOUT).json(&body), what)?;
        let process = started
            .get("processId")
            .and_then(Value::as_u64)
            .ok_or_else(|| Error::protocol("Boat started the command without saying which process it is."))?;
        let status_path = format!("{}/{process}", commands_path(&sandbox.id));
        let began = std::time::Instant::now();
        let (mut stdout, mut stderr) = (String::new(), String::new());
        let (mut stdout_at, mut stderr_at) = (0u64, 0u64);
        loop {
            let offsets = [("stdoutOffset", stdout_at.to_string()), ("stderrOffset", stderr_at.to_string())];
            let status = self.json(self.client.get(self.url(&status_path)).query(&offsets).timeout(API_TIMEOUT), what)?;
            stdout.push_str(status.get("stdout").and_then(Value::as_str).unwrap_or_default());
            stderr.push_str(status.get("stderr").and_then(Value::as_str).unwrap_or_default());
            stdout_at = status.get("stdoutNextOffset").and_then(Value::as_u64).unwrap_or(stdout_at);
            stderr_at = status.get("stderrNextOffset").and_then(Value::as_u64).unwrap_or(stderr_at);
            let more = status.get("more").and_then(Value::as_bool).unwrap_or(false);
            match status.get("status").and_then(Value::as_str) {
                // Ended, and every byte read: done. Output still waiting is read first.
                Some("exited") if !more => {
                    let exit_code = status.get("exitCode").and_then(Value::as_i64).map(|code| code as i32);
                    return Ok(Output { exit_code, stdout, stderr, timed_out: false });
                }
                Some("lost") => {
                    return Err(Error::unavailable(format!("{what}: Boat lost track of the command (the machine restarted).")));
                }
                _ => {}
            }
            if more {
                continue;
            }
            if began.elapsed() >= exec.timeout {
                let _ = self.send(self.client.delete(self.url(&status_path)).timeout(API_TIMEOUT), "Stopping the command");
                return Ok(Output { exit_code: None, stdout, stderr, timed_out: true });
            }
            std::thread::sleep(DETACHED_POLL);
        }
    }

    fn sandbox_path(id: &str, rest: &str) -> String {
        format!("/sandboxes/{id}{rest}")
    }

    /// Everything needed to open a shell in the sandbox with the system's own `ssh`: Athas's
    /// key is authorized on it, and its host key -- which Boat sends over the API, so there is no
    /// first-connection question to answer -- is pinned in a file of its own. Asked again on
    /// every open, because a resume or a fork moves the sandbox to a new machine and key.
    pub fn ssh(&self, id: &str) -> Result<SshAccess> {
        let what = "Opening a shell";
        let key = ssh_key()?;
        let public = std::fs::read_to_string(key.with_extension("pub"))
            .map_err(|error| Error::unavailable(format!("{what}: the key Athas made could not be read ({error}).")))?;
        let answer = self.json(
            self.client.post(self.url(&Self::sandbox_path(id, "/sshkey"))).timeout(API_TIMEOUT).json(&json!({ "key": public.trim() })),
            what,
        )?;
        let host_key = answer.get("hostKey").and_then(Value::as_str).ok_or_else(|| Error::protocol(format!("{what}: Boat sent no host key.")))?;
        let user = answer.get("sshUser").and_then(Value::as_str).filter(|user| !user.is_empty()).unwrap_or("user").to_string();
        let (host, port) = match answer.get("sshEndpoint").and_then(Value::as_str).filter(|endpoint| !endpoint.is_empty()) {
            Some(endpoint) => match endpoint.rsplit_once(':') {
                Some((host, port)) => (host.to_string(), port.parse().unwrap_or(22)),
                None => (endpoint.to_string(), 22),
            },
            None => {
                let ip = answer.get("machineIp").and_then(Value::as_str).filter(|ip| !ip.is_empty());
                (ip.ok_or_else(|| Error::unavailable(format!("{what}: the sandbox has no address yet. Wait for it to start.")))?.to_string(), 22)
            }
        };
        let known_hosts = key.with_file_name(format!("known_hosts_{id}"));
        std::fs::write(&known_hosts, format!("{id} {}\n", host_key.trim()))
            .map_err(|error| Error::unavailable(format!("{what}: the host key could not be kept ({error}).")))?;
        Ok(SshAccess { alias: id.to_string(), user, host, port, key, known_hosts })
    }

    /// A URL for a port the sandbox listens on. Private unless `public`: Boat puts a token on it
    /// and only someone with the whole URL gets in.
    pub fn expose_port(&self, id: &str, port: u16, public: bool) -> Result<String> {
        let what = format!("Opening port {port}");
        let answer = self.json(
            self.client.post(self.url(&Self::sandbox_path(id, "/host"))).timeout(API_TIMEOUT).json(&json!({ "port": port, "public": public })),
            &what,
        )?;
        answer.get("url").and_then(Value::as_str).map(str::to_string).ok_or_else(|| Error::protocol(format!("{what}: Boat sent no URL.")))
    }

    /// The sandbox's desktop in a browser. The first ask starts it, which takes a moment.
    pub fn desktop(&self, id: &str) -> Result<Desktop> {
        let what = "Opening the desktop";
        let answer = self.json(self.client.post(self.url(&Self::sandbox_path(id, "/desktop"))).timeout(API_TIMEOUT).json(&json!({})), what)?;
        Ok(match answer.get("desktopUrl").and_then(Value::as_str).filter(|url| !url.is_empty()) {
            Some(url) => Desktop::Ready(url.to_string()),
            None => Desktop::Starting(
                answer.get("message").and_then(Value::as_str).unwrap_or("The desktop is starting. Try again in a moment.").to_string(),
            ),
        })
    }

    /// A copy of the sandbox from its newest snapshot, running on its own machine. Its id.
    pub fn fork(&self, id: &str) -> Result<String> {
        let answer = self.json(self.client.post(self.url(&Self::sandbox_path(id, "/fork"))).timeout(API_TIMEOUT).json(&json!({})), "Forking the sandbox")?;
        answer
            .get("id")
            .or_else(|| answer.get("sandbox").and_then(|sandbox| sandbox.get("id")))
            .and_then(Value::as_str)
            .map(str::to_string)
            .ok_or_else(|| Error::protocol("Boat forked the sandbox without saying the copy's id."))
    }

    pub fn resume(&self, id: &str) -> Result<()> {
        self.json(self.client.post(self.url(&Self::sandbox_path(id, "/resume"))).timeout(API_TIMEOUT).json(&json!({})), "Resuming the sandbox")?;
        Ok(())
    }

    /// Deletes the sandbox and its disk for good. Boat asks for the id a second time, in a
    /// header, so a delete cannot hit the wrong sandbox.
    pub fn delete(&self, id: &str) -> Result<()> {
        let request = self.client.delete(self.url(&Self::sandbox_path(id, ""))).header("X-Ascii-Confirm-Delete", id).timeout(API_TIMEOUT);
        match self.json(request, "Deleting the sandbox") {
            Err(error) if error.kind == crate::ErrorKind::Gone => Ok(()),
            Err(error) => Err(error),
            Ok(_) => Ok(()),
        }
    }

    /// The account's saved snapshots, which a new sandbox can start from by name.
    pub fn saved_snapshots(&self) -> Result<Vec<SavedSnapshot>> {
        let answer = self.json(self.client.get(self.url("/saved-snapshots")).timeout(API_TIMEOUT), "Listing the saved snapshots")?;
        Ok(answer.get("snapshots").and_then(Value::as_array).map(|list| list.iter().filter_map(saved_snapshot_from).collect()).unwrap_or_default())
    }

    /// Keeps the sandbox's disk under `name`, past the fourteen days an ordinary stop keeps it.
    pub fn save_snapshot(&self, id: &str, name: &str) -> Result<()> {
        let name = snapshot_name(name).ok_or_else(|| {
            Error::unavailable("A snapshot's name is lowercase letters, digits and dashes, starting with a letter or digit.")
        })?;
        self.json(
            self.client.post(self.url("/saved-snapshots")).timeout(API_TIMEOUT).json(&json!({ "sandboxId": id, "name": name })),
            "Saving the snapshot",
        )?;
        Ok(())
    }

    pub fn delete_snapshot(&self, name: &str) -> Result<()> {
        match self.json(self.client.delete(self.url(&format!("/saved-snapshots/{name}"))).timeout(API_TIMEOUT), "Deleting the snapshot") {
            Err(error) if error.kind == crate::ErrorKind::Gone => Ok(()),
            Err(error) => Err(error),
            Ok(_) => Ok(()),
        }
    }

    /// A new sandbox from a saved snapshot, under its name.
    pub fn start_from_snapshot(&self, name: &str) -> Result<String> {
        let spec = Spec { template: Some(name.to_string()), ..Spec::default() };
        Ok(self.create(&spec)?.id)
    }
}

/// `name` as Boat takes it (`^[a-z0-9][a-z0-9-]{0,62}$`), lowercased and with spaces made
/// dashes, or `None` when nothing usable is left.
pub fn snapshot_name(name: &str) -> Option<String> {
    let name: String = name.trim().to_lowercase().chars().map(|c| if c.is_whitespace() || c == '_' { '-' } else { c }).collect();
    let valid = !name.is_empty()
        && name.len() <= 63
        && name.chars().next().is_some_and(|c| c.is_ascii_lowercase() || c.is_ascii_digit())
        && name.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-');
    valid.then_some(name)
}

fn saved_snapshot_from(entry: &Value) -> Option<SavedSnapshot> {
    let text = |key: &str| entry.get(key).and_then(Value::as_str).map(str::to_string);
    Some(SavedSnapshot {
        name: text("name")?,
        status: text("status").unwrap_or_default(),
        source: text("sourceSandboxId").unwrap_or_default(),
        size_bytes: entry.get("sizeBytes").and_then(Value::as_u64),
        created_at: text("createdAt"),
    })
}

/// Athas's own key for Boat's sandboxes, made the first time it is needed. Its own, not the
/// user's `~/.ssh/id_*`: authorizing a key on a machine is a grant, and this one is only ever
/// granted to sandboxes.
fn ssh_key() -> Result<std::path::PathBuf> {
    let what = "Opening a shell";
    let dir = paths::data_dir().ok_or_else(|| Error::unavailable(format!("{what}: this computer has no data folder.")))?.join("boat");
    let key = dir.join("id_ed25519");
    if key.exists() && key.with_extension("pub").exists() {
        return Ok(key);
    }
    std::fs::create_dir_all(&dir).map_err(|error| Error::unavailable(format!("{what}: {error}.")))?;
    let made = std::process::Command::new("ssh-keygen")
        .args(["-q", "-t", "ed25519", "-N", "", "-C", "athas-boat", "-f"])
        .arg(&key)
        .output()
        .map_err(|_| Error::unavailable(format!("{what}: `ssh-keygen` was not found. Install OpenSSH.")))?;
    if !made.status.success() {
        return Err(Error::unavailable(format!("{what}: `ssh-keygen` failed. {}", String::from_utf8_lossy(&made.stderr).trim())));
    }
    Ok(key)
}

/// How to reach one sandbox with `ssh`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SshAccess {
    /// The sandbox id, which the pinned host key is filed under.
    pub alias: String,
    pub user: String,
    pub host: String,
    pub port: u16,
    pub key: std::path::PathBuf,
    pub known_hosts: std::path::PathBuf,
}

impl SshAccess {
    /// The command line for a terminal. The host key is checked strictly against the pinned
    /// one: it came over the API, so a mismatch is a real warning, not a new machine.
    pub fn command(&self) -> String {
        // OpenSSH parses UserKnownHostsFile as a list after the shell removes its quotes.
        let mut known_hosts = String::new();
        for ch in self.known_hosts.to_string_lossy().chars() {
            if matches!(ch, ' ' | '\t' | '\\' | '"' | '\'') {
                known_hosts.push('\\');
            }
            known_hosts.push(ch);
        }
        format!(
            "ssh -i {} -p {} -o IdentitiesOnly=yes -o StrictHostKeyChecking=yes -o UserKnownHostsFile={} -o HostKeyAlias={} {}@{}",
            quote_arg(&self.key.to_string_lossy()),
            self.port,
            quote_arg(&known_hosts),
            quote_arg(&self.alias),
            self.user,
            self.host
        )
    }
}

/// An argument as this computer's shell reads it whole.
fn quote_arg(value: &str) -> String {
    if value.chars().all(|c| c.is_ascii_alphanumeric() || "-_./:@".contains(c)) {
        return value.to_string();
    }
    if cfg!(windows) { format!("\"{value}\"") } else { shell_quote(value) }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Desktop {
    Ready(String),
    /// Not yet; Boat's words for why.
    Starting(String),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SavedSnapshot {
    pub name: String,
    /// `saving`, `ready` or `failed`.
    pub status: String,
    /// The sandbox it was saved from.
    pub source: String,
    pub size_bytes: Option<u64>,
    pub created_at: Option<String>,
}

fn files_path(id: &str) -> String {
    format!("/sandboxes/{id}/files")
}

fn commands_path(id: &str) -> String {
    format!("/sandboxes/{id}/commands")
}

/// Boat's own words for a failure, when it sent any.
fn detail_of(body: &str) -> Option<String> {
    let value: Value = serde_json::from_str(body).ok()?;
    let message = value.get("message").or_else(|| value.get("error"))?.as_str()?.trim().to_string();
    (!message.is_empty()).then_some(message)
}

fn refused(status: u16, body: &str, what: &str) -> Error {
    let message = |reason: &str| format!("{what}: {reason}");
    match status {
        401 | 403 => Error::auth(message("Boat refused the API key. Check it in Settings and reconnect.")),
        404 | 410 => Error::gone(message("the sandbox is gone. It was deleted or its time ran out.")),
        429 => Error::unavailable(message("Boat is rate limiting this account. Try again in a moment.")),
        _ => Error::unavailable(message(&detail_of(body).unwrap_or_else(|| format!("Boat answered {status}.")))),
    }
}

/// Boat's words for a sandbox's state, in the few the rest of Athas acts on: `running` is
/// what is asked about, and a stopped sandbox (Boat says `archived`) is `stopped`, which is the
/// word its own CLI and dashboard use.
fn state_of(entry: &Value) -> String {
    let state = entry.get("state").and_then(Value::as_str).unwrap_or("unknown").to_ascii_lowercase();
    match state.as_str() {
        "started" | "ready" | "running" | "idle" => "running".into(),
        "archived" => "stopped".into(),
        "archiving" => "stopping".into(),
        "init" | "provisioning" | "provisioned" | "cloning" => "starting".into(),
        _ => state,
    }
}

fn listed_from(entry: &Value) -> Option<Listed> {
    let text = |key: &str| entry.get(key).and_then(Value::as_str).filter(|text| !text.is_empty()).map(str::to_string);
    let number = |key: &str| entry.get(key).and_then(Value::as_u64);
    Some(Listed {
        id: entry.get("id")?.as_str()?.to_string(),
        // What it was made from, else its size: Boat answers `default`, `large` and so on.
        template: text("from").or_else(|| text("environment")).or_else(|| text("type")).unwrap_or_default(),
        state: state_of(entry),
        started_at: text("createdAt"),
        // The auto-stop deadline; a sandbox with auto-stop off has none.
        ends_at: text("archiveAfter").or_else(|| text("expiresAt")),
        cpus: number("vcpu").or_else(|| number("vcpus")).unwrap_or(0) as u32,
        memory_mb: number("memoryGB").map(|gb| gb * 1024).or_else(|| number("memoryMb")).unwrap_or(0) as u32,
    })
}

/// A finished command, as Boat reports it. A command Boat stopped itself says so in `timedOut`,
/// which is better than inferring it from a missing exit code.
fn output_from(answer: &Value) -> Output {
    let timed_out = answer.get("timedOut").and_then(Value::as_bool).unwrap_or(false);
    let exit_code = answer.get("exitCode").and_then(Value::as_i64).map(|code| code as i32);
    Output {
        exit_code: if timed_out { None } else { exit_code },
        stdout: answer.get("stdout").and_then(Value::as_str).unwrap_or_default().to_string(),
        stderr: answer.get("stderr").and_then(Value::as_str).unwrap_or_default().to_string(),
        timed_out,
    }
}

/// What a file's bytes are, however Boat chose to send them.
fn decode(answer: &Value) -> Result<Vec<u8>> {
    let content = answer.get("content").and_then(Value::as_str).ok_or_else(|| Error::protocol("Boat sent a file with no content in it."))?;
    match answer.get("encoding").and_then(Value::as_str) {
        Some("base64") => base64::engine::general_purpose::STANDARD
            .decode(content)
            .map_err(|error| Error::protocol(format!("Boat sent a file that is not the base64 it says it is ({error})."))),
        _ => Ok(content.as_bytes().to_vec()),
    }
}

impl Provider for Boat {
    fn id(&self) -> &str {
        ID
    }

    fn list(&self) -> Result<Vec<Listed>> {
        let listed = self.json(self.client.get(self.url("/sandboxes")).query(&[("limit", "200")]).timeout(API_TIMEOUT), "Listing the sandboxes")?;
        let Some(entries) = listed.get("sandboxes").and_then(Value::as_array) else {
            return Err(Error::protocol("Boat answered the sandbox list with something that is not a list."));
        };
        Ok(entries.iter().filter_map(listed_from).collect())
    }

    fn create(&self, spec: &Spec) -> Result<Sandbox> {
        let mut body = json!({ "ttlSeconds": spec.timeout_seconds() });
        if let Some(template) = &spec.template {
            body["from"] = json!(template);
        }
        if !spec.metadata.is_empty() {
            body["labels"] = json!(spec.metadata);
        }
        let created = self.json(self.client.post(self.url("/sandboxes")).timeout(API_TIMEOUT).json(&body), "Creating a sandbox")?;
        let id = created
            .get("sandbox")
            .and_then(|sandbox| sandbox.get("id"))
            .and_then(Value::as_str)
            .ok_or_else(|| Error::protocol("Boat created a sandbox without telling us its id."))?
            .to_string();
        let sandbox = Sandbox { provider: ID.into(), id, host: self.base.clone(), access_token: None, root: ROOT.into() };
        // Boat has no way to put environment on a sandbox, so it goes on the shell that every
        // command runs through. Exported once here instead of repeated on every exec.
        if !spec.env.is_empty() {
            let exports = spec.env.iter().map(|(name, value)| format!("export {name}={}", shell_quote(value))).collect::<Vec<_>>().join("\n");
            let command = format!("printf '%s\\n' {} >> {ROOT}/.profile", shell_quote(&exports));
            let _ = self.plain_exec(&sandbox, &command, "Setting the sandbox's environment");
        }
        Ok(sandbox)
    }

    fn attach(&self, id: &str) -> Result<Sandbox> {
        let detail = self.json(self.client.get(self.url(&format!("/sandboxes/{id}"))).timeout(API_TIMEOUT), "Opening the sandbox")?;
        let sandbox = detail.get("sandbox").cloned().unwrap_or(detail);
        // A stopped sandbox is resumed rather than called gone: Boat keeps its disk, which is
        // the reason someone picks an old one out of the list.
        if matches!(state_of(&sandbox).as_str(), "stopped" | "stopping") {
            self.send(self.client.post(self.url(&format!("/sandboxes/{id}/resume"))).timeout(API_TIMEOUT), "Resuming the sandbox")?;
        }
        Ok(Sandbox { provider: ID.into(), id: id.to_string(), host: self.base.clone(), access_token: None, root: ROOT.into() })
    }

    fn exec(&self, sandbox: &Sandbox, exec: &Exec) -> Result<Output> {
        // Longer than Boat lets one call wait: started detached, which has no limit, and asked
        // after until it ends or the caller's time is up.
        if exec.timeout.as_secs() > MAX_COMMAND_SECONDS {
            return self.exec_detached(sandbox, exec);
        }
        let seconds = exec.timeout.as_secs().clamp(1, MAX_COMMAND_SECONDS);
        let mut body = json!({ "command": exec.command, "timeoutSeconds": seconds });
        if let Some(cwd) = &exec.cwd {
            body["cwd"] = json!(cwd);
        }
        let request = self.client.post(self.url(&commands_path(&sandbox.id))).timeout(Duration::from_secs(seconds) + EXEC_GRACE).json(&body);
        let answer = match self.json(request, "Running a command") {
            Ok(answer) => answer,
            Err(error) if error.message.contains("did not answer in time") => {
                return Ok(Output { exit_code: None, stdout: String::new(), stderr: String::new(), timed_out: true });
            }
            Err(error) => return Err(error),
        };
        Ok(output_from(&answer))
    }

    fn write_file(&self, sandbox: &Sandbox, path: &str, bytes: &[u8]) -> Result<()> {
        let what = format!("Writing {path}");
        if bytes.len() <= MAX_WRITE_BYTES {
            return self.write_one(sandbox, path, bytes, &what);
        }
        // Too big for one write: the pieces go over with names of their own and are joined in
        // the sandbox, where moving three megabytes costs nothing.
        let mut parts = Vec::new();
        for (index, chunk) in bytes.chunks(MAX_WRITE_BYTES).enumerate() {
            let part = format!("{path}{PART_SUFFIX}{index:04}");
            self.write_one(sandbox, &part, chunk, &what)?;
            parts.push(part);
        }
        let joined = parts.iter().map(|part| shell_quote(part)).collect::<Vec<_>>().join(" ");
        let command = format!("cat {joined} > {} && rm -f {joined}", shell_quote(path));
        let result = self.plain_exec(sandbox, &command, &what)?;
        if !result.succeeded() {
            return Err(Error::unavailable(format!("{what}: the pieces could not be put back together. {}", result.stderr.trim())));
        }
        Ok(())
    }

    fn read_file(&self, sandbox: &Sandbox, path: &str) -> Result<Vec<u8>> {
        let request = self
            .client
            .get(self.url(&files_path(&sandbox.id)))
            .query(&[("path", path), ("encoding", "base64")])
            .timeout(TRANSFER_TIMEOUT);
        let answer = self.json(request, &format!("Reading {path}"))?;
        decode(&answer)
    }

    fn keep_alive(&self, sandbox: &Sandbox, seconds: u32) -> Result<()> {
        let path = format!("/sandboxes/{}", sandbox.id);
        self.json(self.client.patch(self.url(&path)).timeout(API_TIMEOUT).json(&json!({ "ttlSeconds": seconds })), "Keeping the sandbox alive")?;
        Ok(())
    }

    fn dispose(&self, sandbox: &Sandbox) -> Result<()> {
        // Stopped, not deleted. Boat keeps a stopped sandbox's disk, and deleting one is a thing
        // the user asks for on its own page, not something a closing session does for them.
        let path = format!("/sandboxes/{}/stop", sandbox.id);
        match self.send(self.client.post(self.url(&path)).timeout(API_TIMEOUT), "Stopping the sandbox") {
            Err(error) if error.kind == crate::ErrorKind::Gone => Ok(()),
            Err(error) => Err(error),
            Ok(_) => Ok(()),
        }
    }
}

/// Where Boat's own CLI signs in: one call opens a sign-in, a second is asked until the person
/// has finished it in the browser and answers with a key. No client of ours to register, and
/// the key that comes back is the same `boat_…` key a person would otherwise paste.
const SIGN_IN_BASE: &str = "https://boat.dev/api/boat/cli/login";

/// Opens a sign-in. The page at [`SignIn::url`] takes the person through GitHub, Google or email.
pub fn start_sign_in() -> Result<SignIn> {
    start_sign_in_at(SIGN_IN_BASE)
}

pub(crate) fn start_sign_in_at(base: &str) -> Result<SignIn> {
    let what = "Signing in to Boat";
    let response = reqwest::blocking::Client::new()
        .post(format!("{base}/start"))
        .timeout(API_TIMEOUT)
        .json(&json!({}))
        .send()
        .map_err(|error| Error::unavailable(format!("{what}: Boat could not be reached ({error}).")))?;
    let status = response.status().as_u16();
    let body = response.text().unwrap_or_default();
    if !(200..300).contains(&status) {
        return Err(Error::unavailable(format!("{what}: {}", detail_of(&body).unwrap_or_else(|| format!("Boat answered {status}.")))));
    }
    sign_in_from(&body).ok_or_else(|| Error::protocol(format!("{what}: Boat's answer had no sign-in page in it.")))
}

fn sign_in_from(body: &str) -> Option<SignIn> {
    let value: Value = serde_json::from_str(body).ok()?;
    let text = |key: &str| value.get(key).and_then(Value::as_str).map(str::to_string).filter(|text| !text.is_empty());
    Some(SignIn { url: text("login_url")?, poll_token: text("poll_token")?, code: text("user_code") })
}

/// Asks once whether the sign-in is finished. The caller waits between asks.
pub fn poll_sign_in(sign_in: &SignIn) -> Result<SignInState> {
    poll_sign_in_at(SIGN_IN_BASE, sign_in)
}

pub(crate) fn poll_sign_in_at(base: &str, sign_in: &SignIn) -> Result<SignInState> {
    let what = "Signing in to Boat";
    let response = reqwest::blocking::Client::new()
        .get(format!("{base}/poll/{}", sign_in.poll_token))
        .timeout(API_TIMEOUT)
        .send()
        .map_err(|error| Error::unavailable(format!("{what}: Boat could not be reached ({error}).")))?;
    let status = response.status().as_u16();
    let body = response.text().unwrap_or_default();
    match status {
        200..=299 => Ok(sign_in_state(&body)),
        // The sign-in ran out or was thrown away: a new one has to be started.
        404 | 410 => Ok(SignInState::Expired),
        _ => Err(Error::unavailable(format!("{what}: {}", detail_of(&body).unwrap_or_else(|| format!("Boat answered {status}."))))),
    }
}

/// A key wins whatever the status says next to it; a status that is neither waiting nor done
/// ends the sign-in, so a refusal is not asked about until it expires.
fn sign_in_state(body: &str) -> SignInState {
    let Ok(value) = serde_json::from_str::<Value>(body) else { return SignInState::Pending };
    if let Some(key) = ["token", "apiKey", "api_key"].iter().find_map(|name| value.get(*name).and_then(Value::as_str)).filter(|key| !key.trim().is_empty()) {
        return SignInState::Done(key.trim().to_string());
    }
    match value.get("status").and_then(Value::as_str).unwrap_or("pending") {
        "pending" | "waiting" | "authorization_pending" => SignInState::Pending,
        "expired" | "expired_token" => SignInState::Expired,
        other => SignInState::Refused(other.to_string()),
    }
}

/// A sign-in that is open in the browser.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SignIn {
    /// The page the person finishes it on.
    pub url: String,
    poll_token: String,
    /// What the page shows, so the person can tell it is the sign-in Athas started.
    pub code: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SignInState {
    Pending,
    /// Finished: the account's key.
    Done(String),
    Expired,
    /// Ended without a key, in Boat's words.
    Refused(String),
}

/// A value the remote shell reads as one word, however it is spelled.
fn shell_quote(value: &str) -> String {
    format!("'{}'", value.replace('\'', r"'\''"))
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    #[test]
    fn a_command_boat_stopped_itself_is_reported_as_timed_out_and_not_as_an_exit_code() {
        let answer = json!({ "exitCode": null, "stdout": "half", "stderr": "", "timedOut": true });
        let output = super::output_from(&answer);
        assert!(output.timed_out);
        assert_eq!(output.exit_code, None);
        assert_eq!(output.stdout, "half");
    }

    #[test]
    fn a_command_that_finished_keeps_its_exit_code() {
        let output = super::output_from(&json!({ "exitCode": 2, "stdout": "", "stderr": "nope", "timedOut": false }));
        assert_eq!(output.exit_code, Some(2));
        assert!(!output.succeeded());
        assert!(!output.timed_out);
    }

    #[test]
    fn a_file_is_decoded_the_way_boat_says_it_encoded_it() {
        let encoded = json!({ "content": "aGVsbG8=", "encoding": "base64" });
        assert_eq!(super::decode(&encoded).unwrap(), b"hello");
        // Without an encoding it is text, which is what Boat's default is.
        let plain = json!({ "content": "hello" });
        assert_eq!(super::decode(&plain).unwrap(), b"hello");
    }

    #[test]
    fn a_sign_in_is_read_from_what_boat_answers_the_start_with() {
        let body = r#"{"login_url":"https://boat.dev/api/boat/auth/github?state=s","poll_token":"p","user_code":"CHCG-QKBQ","expires_at":"2026-12-11T11:48:45.531Z","auth_method":"github","email":null}"#;
        let sign_in = super::sign_in_from(body).unwrap();
        assert_eq!(sign_in.url, "https://boat.dev/api/boat/auth/github?state=s");
        assert_eq!(sign_in.code.as_deref(), Some("CHCG-QKBQ"));
        // No page to send the person to is no sign-in at all.
        assert!(super::sign_in_from(r#"{"poll_token":"p"}"#).is_none());
    }

    #[test]
    fn a_sign_in_waits_until_boat_hands_over_a_key() {
        use super::SignInState;
        assert_eq!(super::sign_in_state(r#"{"status":"pending","token":null}"#), SignInState::Pending);
        assert_eq!(super::sign_in_state(r#"{"status":"complete","token":"boat_abc"}"#), SignInState::Done("boat_abc".into()));
        assert_eq!(super::sign_in_state(r#"{"status":"expired","token":null}"#), SignInState::Expired);
        assert_eq!(super::sign_in_state(r#"{"status":"denied","token":null}"#), SignInState::Refused("denied".into()));
    }

    #[test]
    fn a_sandbox_that_is_ready_is_a_running_one() {
        assert_eq!(super::state_of(&json!({ "state": "ready" })), "running");
        assert_eq!(super::state_of(&json!({ "state": "idle" })), "running");
        assert_eq!(super::state_of(&json!({ "state": "archived" })), "stopped");
        assert_eq!(super::state_of(&json!({ "state": "archiving" })), "stopping");
    }
}
