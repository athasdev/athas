//! The Resource Manager: what Athas and every process it started cost right now -- the language
//! servers, terminals, agents, debug adapters and the rest -- with the means to end one.
//!
//! It reads the process tree under Athas's own process every two seconds while the window is in
//! front; there is no Refresh button. It opens as a tab, from Quick Open only.

use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
    time::Duration,
};

use gpui::{
    AnyElement, App, Context, FocusHandle, Focusable, IntoElement, ParentElement, Render, SharedString, Styled, Task, Window,
    div, prelude::*,
};
use sysinfo::{Pid, ProcessRefreshKind, ProcessesToUpdate, Signal, System, UpdateKind};
use theme::ActiveTheme;
use ui::{
    Button, ButtonSize, ButtonVariant, EmptyState, Icon, IconName, IconSize, Table, TableColumn, TableRow, WithScrollbar, metrics,
    typography,
};

/// The tab's resource kind (`TabItem::Resource { kind }`).
pub const KIND: &str = "resources";
/// The tab's title.
pub const TITLE: &str = "Resource Manager";

/// How often the tree is read while the window is in front.
const POLL: Duration = Duration::from_secs(2);

/// What a process is to Athas, read from its name and command line.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Athas,
    LanguageServer,
    Terminal,
    Agent,
    Debugger,
    Git,
    Runtime,
    Other,
}

impl Kind {
    fn label(self) -> &'static str {
        match self {
            Kind::Athas => "Athas",
            Kind::LanguageServer => "Language server",
            Kind::Terminal => "Terminal",
            Kind::Agent => "Agent",
            Kind::Debugger => "Debugger",
            Kind::Git => "Git",
            Kind::Runtime => "Runtime",
            Kind::Other => "Process",
        }
    }

    fn icon(self) -> IconName {
        match self {
            Kind::Athas => IconName::Activity,
            Kind::LanguageServer => IconName::Code,
            Kind::Terminal => IconName::Terminal,
            Kind::Agent => IconName::Sparkle,
            Kind::Debugger => IconName::Bug,
            Kind::Git => IconName::GitBranch,
            Kind::Runtime => IconName::Package,
            Kind::Other => IconName::Cube,
        }
    }
}

/// Names a process by its executable name and its arguments. The first rule that fits wins, so
/// a `node` running `typescript-language-server` is a language server, not a runtime.
pub fn classify(name: &str, command: &str) -> Kind {
    let name = name.to_ascii_lowercase();
    let command = command.to_ascii_lowercase();
    let has = |needles: &[&str]| needles.iter().any(|needle| name.contains(needle) || command.contains(needle));
    if has(&["language-server", "languageserver", "language_server", "-lsp", "_lsp", "rust-analyzer", "gopls", "clangd", "pyright", "pylsp", "marksman", "omnisharp", "jdtls", "lua-language", "taplo", "sourcekit-lsp", "zls", "tsserver", "vscode-json", "yaml-language", "elixir-ls", "solargraph", "intelephense", "biome lsp", "ruff server"]) {
        return Kind::LanguageServer;
    }
    if has(&["debugpy", "lldb-dap", "codelldb", "dlv dap", "js-debug", "vscode-js-debug", "netcoredbg", "java-debug"]) {
        return Kind::Debugger;
    }
    if has(&["claude", "codex", "gemini", "opencode", "goose", "aider", "acp", "copilot-language", "kiro"]) {
        return Kind::Agent;
    }
    if matches!(name.as_str(), "zsh" | "bash" | "fish" | "sh" | "nu" | "pwsh" | "powershell" | "powershell.exe" | "pwsh.exe" | "cmd.exe" | "dash" | "tcsh" | "ksh" | "xonsh" | "elvish") || name.starts_with("-zsh") || name.starts_with("-bash") {
        return Kind::Terminal;
    }
    if name == "git" || name.starts_with("git-") || name == "gh" {
        return Kind::Git;
    }
    if matches!(name.as_str(), "node" | "bun" | "deno" | "python" | "python3" | "ruby" | "java" | "dotnet") {
        return Kind::Runtime;
    }
    Kind::Other
}

/// One process of the tree.
#[derive(Clone, Debug)]
pub struct Row {
    pub pid: u32,
    /// How far below Athas: 0 for Athas itself.
    pub depth: usize,
    pub name: String,
    pub command: String,
    pub kind: Kind,
    /// Percent of one core, as Activity Monitor counts it.
    pub cpu: f32,
    /// Resident memory in bytes.
    pub memory: u64,
}

/// One reading of the whole tree.
#[derive(Clone, Debug, Default)]
pub struct Snapshot {
    pub rows: Vec<Row>,
}

impl Snapshot {
    fn total_cpu(&self) -> f32 {
        self.rows.iter().map(|row| row.cpu).sum()
    }

    fn total_memory(&self) -> u64 {
        self.rows.iter().map(|row| row.memory).sum()
    }
}

/// Keeps one `System` between readings: CPU use is the change since the reading before.
struct Sampler {
    system: System,
    root: Pid,
    primed: bool,
}

impl Sampler {
    fn new() -> Self {
        Self { system: System::new(), root: Pid::from_u32(std::process::id()), primed: false }
    }

    fn refresh(&mut self) {
        self.system.refresh_processes_specifics(
            ProcessesToUpdate::All,
            ProcessRefreshKind::new().with_cpu().with_memory().with_cmd(UpdateKind::OnlyIfNotSet),
        );
    }

    fn sample(&mut self) -> Snapshot {
        // A process's first reading only records its times (on macOS the second does too), so
        // the first sample reads twice more over a short gap: the table opens with real CPU.
        if !self.primed {
            self.primed = true;
            self.refresh();
            self.refresh();
            std::thread::sleep(Duration::from_millis(250));
        }
        self.refresh();
        let processes = self.system.processes();
        let mut children: HashMap<Pid, Vec<Pid>> = HashMap::new();
        for (pid, process) in processes {
            // A thread shows up as a process of its own on Linux; only processes count.
            if process.thread_kind().is_some() {
                continue;
            }
            if let Some(parent) = process.parent() {
                children.entry(parent).or_default().push(*pid);
            }
        }
        // Depth first, so a process sits under the one that started it; siblings by memory.
        let mut rows = Vec::new();
        let mut stack = vec![(self.root, 0usize)];
        while let Some((pid, depth)) = stack.pop() {
            let Some(process) = processes.get(&pid) else { continue };
            let name = process.name().to_string_lossy().into_owned();
            let command = process.cmd().iter().map(|part| part.to_string_lossy()).collect::<Vec<_>>().join(" ");
            let kind = if depth == 0 { Kind::Athas } else { classify(&name, &command) };
            rows.push(Row {
                pid: pid.as_u32(),
                depth,
                name: if depth == 0 { "Athas".to_string() } else { name },
                command,
                kind,
                cpu: process.cpu_usage(),
                memory: process.memory(),
            });
            let mut below = children.get(&pid).cloned().unwrap_or_default();
            below.sort_by_key(|child| processes.get(child).map(|process| process.memory()).unwrap_or(0));
            stack.extend(below.into_iter().map(|child| (child, depth + 1)));
        }
        Snapshot { rows }
    }

    /// Asks the process to end, then makes sure of it. Only processes under Athas, never Athas.
    fn end(&mut self, pid: u32) -> bool {
        let pid = Pid::from_u32(pid);
        if pid == self.root {
            return false;
        }
        let Some(process) = self.system.process(pid) else { return false };
        process.kill_with(Signal::Term).unwrap_or_else(|| process.kill())
    }
}

/// Formats bytes the way Activity Monitor does: one decimal from a megabyte up.
pub fn format_memory(bytes: u64) -> String {
    const MB: f64 = 1024. * 1024.;
    const GB: f64 = MB * 1024.;
    let bytes = bytes as f64;
    if bytes >= GB {
        format!("{:.2} GB", bytes / GB)
    } else if bytes >= MB {
        format!("{:.1} MB", bytes / MB)
    } else {
        format!("{:.0} KB", bytes / 1024.)
    }
}

pub struct ResourceManager {
    focus_handle: FocusHandle,
    sampler: Arc<Mutex<Sampler>>,
    snapshot: Option<Snapshot>,
    selected: Option<u32>,
    reading: Option<Task<()>>,
    _poll: Task<()>,
}

impl ResourceManager {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let poll = cx.spawn_in(window, async move |this, cx| {
            loop {
                cx.background_executor().timer(POLL).await;
                let alive = this.update_in(cx, |this, window, cx| {
                    if window.is_window_active() {
                        this.read(cx);
                    }
                });
                if alive.is_err() {
                    break;
                }
            }
        });
        let mut view = Self {
            focus_handle: cx.focus_handle(),
            sampler: Arc::new(Mutex::new(Sampler::new())),
            snapshot: None,
            selected: None,
            reading: None,
            _poll: poll,
        };
        view.read(cx);
        view
    }

    fn read(&mut self, cx: &mut Context<Self>) {
        if self.reading.is_some() {
            return;
        }
        let sampler = self.sampler.clone();
        let task = cx.background_spawn(async move { sampler.lock().map(|mut sampler| sampler.sample()).unwrap_or_default() });
        self.reading = Some(cx.spawn(async move |this, cx| {
            let snapshot = task.await;
            this.update(cx, |this, cx| {
                this.reading = None;
                if this.selected.is_some_and(|pid| !snapshot.rows.iter().any(|row| row.pid == pid)) {
                    this.selected = None;
                }
                this.snapshot = Some(snapshot);
                cx.notify();
            })
            .ok();
        }));
    }

    fn end_selected(&mut self, cx: &mut Context<Self>) {
        let Some(pid) = self.selected.take() else { return };
        let sampler = self.sampler.clone();
        cx.spawn(async move |this, cx| {
            cx.background_spawn(async move {
                if let Ok(mut sampler) = sampler.lock() {
                    sampler.end(pid);
                }
            })
            .await;
            // Give it a moment to go before the list is read again.
            cx.background_executor().timer(Duration::from_millis(300)).await;
            this.update(cx, |this, cx| this.read(cx)).ok();
        })
        .detach();
        cx.notify();
    }

    fn name_cell(row: &Row, cx: &App) -> AnyElement {
        let colors = &cx.theme().colors;
        div()
            .flex()
            .items_center()
            .gap(metrics::space_sm())
            .min_w_0()
            .pl(metrics::space_lg() * row.depth.min(6) as f32)
            .child(Icon::new(row.kind.icon()).size(IconSize::XSmall).color(colors.subtle_foreground))
            .child(div().flex_none().max_w_full().truncate().text_color(colors.foreground).child(row.name.clone()))
            .when(row.depth > 0 && !row.command.is_empty(), |this| {
                this.child(div().min_w_0().truncate().text_size(typography::text_caption()).text_color(colors.subtle_foreground).child(row.command.clone()))
            })
            .into_any_element()
    }

    fn number_cell(text: String, cx: &App) -> AnyElement {
        div().w_full().flex().justify_end().text_color(cx.theme().colors.muted_foreground).child(text).into_any_element()
    }
}

impl Focusable for ResourceManager {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl Render for ResourceManager {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let colors = cx.theme().colors.clone();
        let Some(snapshot) = self.snapshot.clone() else {
            return div()
                .track_focus(&self.focus_handle)
                .flex()
                .flex_1()
                .items_center()
                .justify_center()
                .child(EmptyState::new("Reading processes…").icon(IconName::Activity))
                .into_any_element();
        };
        let selected = self.selected;
        let can_end = selected.is_some_and(|pid| snapshot.rows.iter().any(|row| row.pid == pid && row.depth > 0));
        let started = snapshot.rows.len().saturating_sub(1);
        let summary: SharedString = format!(
            "{} {} · CPU {:.1}% · Memory {}",
            started,
            if started == 1 { "process" } else { "processes" },
            snapshot.total_cpu(),
            format_memory(snapshot.total_memory()),
        )
        .into();

        let header = div()
            .flex()
            .flex_none()
            .items_center()
            .gap(metrics::space_md())
            .h(metrics::pane_header())
            .px(metrics::pane_inset())
            .border_b_1()
            .border_color(colors.divider)
            .child(div().flex_none().font_weight(typography::MEDIUM).text_color(colors.foreground).child(TITLE))
            .child(div().flex_1().min_w_0().truncate().text_size(typography::text_sm()).text_color(colors.subtle_foreground).child(summary))
            .child(
                Button::new("resource-end", "End Process")
                    .variant(ButtonVariant::Ghost)
                    .size(ButtonSize::Small)
                    .disabled(!can_end)
                    .tooltip("End the selected process")
                    .on_click(cx.listener(|this, _, _, cx| this.end_selected(cx))),
            );

        let rows = snapshot.rows.iter().map(|row| {
            let pid = row.pid;
            TableRow::new(SharedString::from(format!("resource-row-{pid}")))
                .selected(selected == Some(pid))
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.selected = if this.selected == Some(pid) { None } else { Some(pid) };
                    cx.notify();
                }))
                .cell(Self::name_cell(row, cx))
                .cell(div().truncate().text_color(colors.subtle_foreground).child(row.kind.label()))
                .cell(Self::number_cell(format!("{:.1}%", row.cpu), cx))
                .cell(Self::number_cell(format_memory(row.memory), cx))
                .cell(Self::number_cell(pid.to_string(), cx))
        });
        let table = Table::new(vec![
            TableColumn::Flex(1.),
            TableColumn::Fixed(gpui::px(128.)),
            TableColumn::Fixed(gpui::px(72.)),
            TableColumn::Fixed(gpui::px(92.)),
            TableColumn::Fixed(gpui::px(72.)),
        ])
        .header(["Name", "Kind", "CPU", "Memory", "PID"])
        .rows(rows);

        div()
            .track_focus(&self.focus_handle)
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .text_size(typography::text_sm())
            .child(header)
            .child(
                div()
                    .id("resource-manager-list")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .px(metrics::space_md())
                    .pb(metrics::space_md())
                    .child(table)
                    .scrollbar(window, cx),
            )
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classifies_what_athas_starts() {
        assert_eq!(classify("rust-analyzer", "/x/rust-analyzer"), Kind::LanguageServer);
        assert_eq!(classify("node", "node /x/typescript-language-server --stdio"), Kind::LanguageServer);
        assert_eq!(classify("node", "node /x/server.js"), Kind::Runtime);
        assert_eq!(classify("zsh", "-zsh"), Kind::Terminal);
        assert_eq!(classify("claude", "claude --output-format stream-json"), Kind::Agent);
        assert_eq!(classify("codex", "codex app-server"), Kind::Agent);
        assert_eq!(classify("python3", "python3 -m debugpy.adapter"), Kind::Debugger);
        assert_eq!(classify("git", "git status --porcelain"), Kind::Git);
        assert_eq!(classify("ollama", "ollama serve"), Kind::Other);
    }

    #[test]
    fn formats_memory_like_activity_monitor() {
        assert_eq!(format_memory(512 * 1024), "512 KB");
        assert_eq!(format_memory(150 * 1024 * 1024), "150.0 MB");
        assert_eq!(format_memory(3 * 1024 * 1024 * 1024), "3.00 GB");
    }

    #[test]
    fn reads_its_own_process_first() {
        let snapshot = Sampler::new().sample();
        let first = snapshot.rows.first().expect("the test's own process");
        assert_eq!(first.pid, std::process::id());
        assert_eq!(first.depth, 0);
        assert_eq!(first.kind, Kind::Athas);
    }

    #[test]
    fn a_second_reading_shows_cpu_use() {
        let mut sampler = Sampler::new();
        sampler.sample();
        let start = std::time::Instant::now();
        let mut spin = 0u64;
        while start.elapsed() < Duration::from_millis(400) {
            spin = std::hint::black_box(spin.wrapping_add(1));
        }
        let snapshot = sampler.sample();
        assert!(snapshot.rows[0].cpu > 1., "busy for 400 ms, read {}%", snapshot.rows[0].cpu);
    }
}
