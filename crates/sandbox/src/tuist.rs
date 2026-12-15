//! Tuist Linux and macOS sandboxes. Commands run detached, with reconnectable logs, so an
//! Xcode build is not limited by the API gateway's synchronous request deadline.

use std::{
    io::{BufRead, BufReader},
    time::{Duration, Instant},
};

use serde_json::{Value, json};

use crate::{Error, ErrorKind, Exec, Listed, Output, Provider, Result, Sandbox, Spec};

pub const LINUX_ID: &str = "tuist-linux";
pub const MACOS_ID: &str = "tuist-macos";
pub const IDS: [&str; 2] = [LINUX_ID, MACOS_ID];
const API_TIMEOUT: Duration = Duration::from_secs(90);

/// Both platforms share one connection, kept together in secure storage.
pub struct Connection {
    pub token: String,
    pub account: String,
    pub server_url: String,
}

impl Connection {
    pub fn new(token: &str, account: &str, server_url: &str) -> Result<Self> {
        let token = token.trim();
        let account = account.trim();
        if token.is_empty() || account.is_empty() {
            return Err(Error::auth("Enter a Tuist token and account handle."));
        }
        let server_url = server_url.trim().trim_end_matches('/');
        let server_url = if server_url.is_empty() { "https://tuist.dev" } else { server_url };
        let url = reqwest::Url::parse(server_url)
            .map_err(|_| Error::protocol("Enter a valid Tuist server URL."))?;
        if !matches!(url.scheme(), "http" | "https") || url.host_str().is_none()
            || !url.username().is_empty() || url.password().is_some()
            || url.query().is_some() || url.fragment().is_some()
        {
            return Err(Error::protocol("Use an HTTP or HTTPS server URL without credentials, a query, or a fragment."));
        }
        Ok(Self { token: token.into(), account: account.into(), server_url: server_url.into() })
    }

    pub fn from_secret(secret: &str) -> Result<Self> {
        let value: Value = serde_json::from_str(secret)
            .map_err(|_| Error::auth("Configure the Tuist token and account in Integrations."))?;
        Self::new(
            value["token"].as_str().unwrap_or_default(),
            value["account"].as_str().unwrap_or_default(),
            value["server_url"].as_str().unwrap_or_default(),
        )
    }

    pub fn secret(&self) -> String {
        json!({"token": self.token, "account": self.account, "server_url": self.server_url}).to_string()
    }
}

pub struct Tuist {
    token: String,
    account: String,
    base: String,
    macos: bool,
    client: reqwest::blocking::Client,
}

impl Tuist {
    pub fn new(secret: &str, macos: bool) -> Result<Self> {
        let connection = Connection::from_secret(secret)?;
        Ok(Self::configured(connection.token, connection.account, connection.server_url, macos))
    }

    pub fn configured(
        token: impl Into<String>,
        account: impl Into<String>,
        base: impl Into<String>,
        macos: bool,
    ) -> Self {
        Self {
            token: token.into(),
            account: account.into(),
            base: base.into().trim_end_matches('/').into(),
            macos,
            client: reqwest::blocking::Client::new(),
        }
    }

    fn platform(&self) -> &str {
        if self.macos { "darwin" } else { "linux" }
    }

    fn request(
        &self,
        method: reqwest::Method,
        path: &str,
    ) -> Result<reqwest::blocking::RequestBuilder> {
        if self.account.is_empty() {
            return Err(Error::auth(
                "Set the Tuist account handle in Integrations.",
            ));
        }
        let mut url = reqwest::Url::parse(&self.base)
            .map_err(|_| Error::protocol("The Tuist server URL is not valid. Edit the connection in Integrations."))?;
        url.path_segments_mut()
            .map_err(|_| Error::protocol("The Tuist server URL must be an HTTP or HTTPS URL."))?
            .pop_if_empty()
            .extend(["api", "accounts", &self.account, "sandboxes"]);
        let url = format!("{}{path}", url.as_str());
        Ok(self
            .client
            .request(method, url)
            .bearer_auth(&self.token)
            .timeout(API_TIMEOUT))
    }

    fn send(
        &self,
        request: reqwest::blocking::RequestBuilder,
    ) -> Result<reqwest::blocking::Response> {
        let response = request.send().map_err(|_| {
            Error::unavailable("Tuist could not be reached or did not answer in time.")
        })?;
        let status = response.status().as_u16();
        if (200..300).contains(&status) {
            return Ok(response);
        }
        let body: Value = response.json().unwrap_or_default();
        let detail = body["message"].as_str().unwrap_or("The request failed.");
        let kind = match status {
            401 | 403 => ErrorKind::Auth,
            404 => ErrorKind::Gone,
            400 | 422 => ErrorKind::Protocol,
            _ => ErrorKind::Unavailable,
        };
        Err(Error::new(
            kind,
            format!("Tuist answered {status}: {detail}"),
        ))
    }

    fn json(&self, method: reqwest::Method, path: &str, body: Option<Value>) -> Result<Value> {
        let request = self.request(method, path)?;
        let request = if let Some(body) = body {
            request.json(&body)
        } else {
            request
        };
        self.send(request)?
            .json()
            .map_err(|_| Error::protocol("Tuist returned an unreadable response."))
    }

    fn handle(&self, entry: &Value) -> Result<Sandbox> {
        let id = entry["id"]
            .as_str()
            .ok_or_else(|| Error::protocol("Tuist did not return a sandbox id."))?;
        if entry["platform"].as_str() != Some(self.platform()) {
            return Err(Error::protocol(
                "This sandbox belongs to the other Tuist platform. Select its matching provider.",
            ));
        }
        let mut handle = Sandbox {
            provider: self.id().into(),
            id: id.into(),
            host: self.base.clone(),
            access_token: None,
            root: String::new(),
        };
        let probe = self.exec(&handle, &Exec::new("pwd"))?;
        let root = probe.stdout.trim();
        if !probe.succeeded() || !root.starts_with('/') || root.contains('\n') {
            return Err(Error::protocol(
                "Tuist could not determine the sandbox's working directory.",
            ));
        }
        handle.root = root.into();
        Ok(handle)
    }
}

impl Provider for Tuist {
    fn id(&self) -> &str {
        if self.macos { MACOS_ID } else { LINUX_ID }
    }

    fn list(&self) -> Result<Vec<Listed>> {
        let mut result = Vec::new();
        let mut page = 1;
        loop {
            let value = self.json(reqwest::Method::GET, &format!("?page={page}"), None)?;
            let entries = value["sandboxes"]
                .as_array()
                .ok_or_else(|| Error::protocol("Tuist did not return a sandbox list."))?;
            for entry in entries
                .iter()
                .filter(|entry| entry["platform"].as_str() == Some(self.platform()))
            {
                result.push(Listed {
                    id: entry["id"]
                        .as_str()
                        .ok_or_else(|| Error::protocol("Tuist listed a sandbox without an id."))?
                        .into(),
                    template: entry["template"].as_str().unwrap_or_default().into(),
                    state: entry["state"].as_str().unwrap_or("unknown").into(),
                    started_at: entry["inserted_at"].as_str().map(str::to_string),
                    ends_at: entry["expires_at"].as_str().map(str::to_string),
                    cpus: entry["vcpus"].as_u64().unwrap_or_default() as u32,
                    memory_mb: entry["memory_mb"].as_u64().unwrap_or_default() as u32,
                });
            }
            if value["pagination_metadata"]["has_next_page"] != true {
                break;
            }
            page += 1;
        }
        Ok(result)
    }

    fn create(&self, spec: &Spec) -> Result<Sandbox> {
        if !spec.env.is_empty() {
            return Err(Error::protocol(
                "Tuist accepts environment variables per command, not per sandbox. Use Exec.env.",
            ));
        }
        let mut body =
            json!({"platform": self.platform(), "lifetime_seconds": spec.timeout_seconds()});
        if let Some(template) = &spec.template {
            body["template"] = json!(template);
        }
        let entry = self.json(reqwest::Method::POST, "", Some(body))?;
        // Do not leave a billable guest behind when its initial probe fails.
        match self.handle(&entry) {
            Ok(handle) => Ok(handle),
            Err(error) => {
                if let Some(id) = entry["id"].as_str() {
                    let _ = self.json(
                        reqwest::Method::POST,
                        &format!("/{id}/pause"),
                        Some(json!({})),
                    );
                }
                Err(error)
            }
        }
    }

    fn attach(&self, id: &str) -> Result<Sandbox> {
        let mut entry = self.json(reqwest::Method::GET, &format!("/{id}"), None)?;
        if entry["platform"].as_str() != Some(self.platform()) {
            return Err(Error::protocol(
                "Select the matching Tuist platform for this sandbox.",
            ));
        }
        if entry["state"] != "running" {
            entry = self.json(
                reqwest::Method::POST,
                &format!("/{id}/resume"),
                Some(json!({})),
            )?;
        }
        self.handle(&entry)
    }

    fn exec(&self, sandbox: &Sandbox, exec: &Exec) -> Result<Output> {
        let path = format!("/{}/commands", sandbox.id);
        let mut body = json!({"command": exec.command, "env": exec.env, "timeout_ms": exec.timeout.as_millis().clamp(1, 21_600_000) as u64});
        if let Some(cwd) = &exec.cwd {
            body["cwd"] = json!(cwd);
        }
        let command = self.json(reqwest::Method::POST, &path, Some(body))?;
        let id = command["id"]
            .as_str()
            .ok_or_else(|| Error::protocol("Tuist did not return a command id."))?;
        let mut output = Output::default();
        let (mut stdout_offset, mut stderr_offset) = (0_u64, 0_u64);
        let deadline = Instant::now() + exec.timeout + API_TIMEOUT;
        loop {
            let logs = format!(
                "{path}/{id}/logs?stdout_offset={stdout_offset}&stderr_offset={stderr_offset}"
            );
            let response = self.send(
                self.request(reqwest::Method::GET, &logs)?
                    .timeout(Duration::from_secs(60)),
            );
            match response {
                Ok(response) => {
                    for line in BufReader::new(response).lines() {
                        let line = match line {
                            Ok(line) => line,
                            Err(_) => break,
                        };
                        if line.trim().is_empty() {
                            continue;
                        }
                        let event: Value = serde_json::from_str(&line).map_err(|_| {
                            Error::protocol("Tuist returned an unreadable command log.")
                        })?;
                        match event["type"].as_str() {
                            Some("stdout" | "stderr") => {
                                let data = event["data"]
                                    .as_str()
                                    .ok_or_else(|| Error::protocol("Tuist log data is missing."))?;
                                let offset = event["offset"].as_u64().ok_or_else(|| {
                                    Error::protocol("Tuist log offset is missing.")
                                })?;
                                if event["type"] == "stdout" {
                                    output.stdout.push_str(data);
                                    stdout_offset = offset;
                                } else {
                                    output.stderr.push_str(data);
                                    stderr_offset = offset;
                                }
                            }
                            Some("exit") => {
                                output.exit_code =
                                    event["exit_code"].as_i64().map(|code| code as i32);
                                output.timed_out = event["status"] == "timed_out";
                                if event["status"] == "lost" || event["status"] == "cancelled" {
                                    return Err(Error::unavailable(format!(
                                        "Tuist command {}.",
                                        event["status"].as_str().unwrap_or_default()
                                    )));
                                }
                                return Ok(output);
                            }
                            Some("error") => {
                                return Err(Error::unavailable(
                                    event["message"]
                                        .as_str()
                                        .unwrap_or("Tuist command logs failed."),
                                ));
                            }
                            _ => {
                                return Err(Error::protocol(
                                    "Tuist returned an unknown command log event.",
                                ));
                            }
                        }
                    }
                }
                Err(error) if error.is_retryable() => {}
                Err(error) => return Err(error),
            }
            // Quiet commands also reconnect when a healthy log window ends. Only the command
            // deadline bounds recovery, not the number of windows with no output.
            if Instant::now() >= deadline {
                let _ = self.json(
                    reqwest::Method::POST,
                    &format!("{path}/{id}/cancel"),
                    Some(json!({})),
                );
                return Err(Error::unavailable(
                    "Tuist command output could not be recovered. The command was asked to stop.",
                ));
            }
            std::thread::sleep(Duration::from_secs(1));
        }
    }

    fn write_file(&self, sandbox: &Sandbox, path: &str, bytes: &[u8]) -> Result<()> {
        let request = self
            .request(reqwest::Method::PUT, &format!("/{}/files", sandbox.id))?
            .query(&[("path", path)])
            .header("Content-Type", "application/octet-stream")
            .timeout(Duration::from_secs(300))
            .body(bytes.to_vec());
        self.send(request)?;
        Ok(())
    }

    fn read_file(&self, sandbox: &Sandbox, path: &str) -> Result<Vec<u8>> {
        let request = self
            .request(reqwest::Method::GET, &format!("/{}/files", sandbox.id))?
            .query(&[("path", path)])
            .timeout(Duration::from_secs(300));
        self.send(request)?
            .bytes()
            .map(|bytes| bytes.to_vec())
            .map_err(|_| Error::unavailable("Tuist file download was interrupted."))
    }

    fn keep_alive(&self, sandbox: &Sandbox, seconds: u32) -> Result<()> {
        self.json(
            reqwest::Method::POST,
            &format!("/{}/extend", sandbox.id),
            Some(json!({"lifetime_seconds": seconds})),
        )?;
        Ok(())
    }

    fn dispose(&self, sandbox: &Sandbox) -> Result<()> {
        // Pausing preserves files for reattachment. Explicit deletion remains a dashboard action.
        match self.json(
            reqwest::Method::POST,
            &format!("/{}/pause", sandbox.id),
            Some(json!({})),
        ) {
            Err(error) if error.kind == ErrorKind::Gone => Ok(()),
            result => result.map(|_| ()),
        }
    }
}
