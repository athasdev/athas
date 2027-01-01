use ui::CardFill as _;
use gpui::{AnyElement, Context, IntoElement, ParentElement, Styled, Window, div, prelude::*};
#[cfg(any(test, not(target_family = "wasm")))]
use serde_json::Value;
#[cfg(any(test, not(target_family = "wasm")))]
use std::collections::HashMap;
use std::collections::HashSet;
use theme::ActiveTheme;
use ui::{Button, ButtonSize, ButtonVariant, IconName, IconSize, WithScrollbar, metrics::space, typography};

use crate::{
    SessionView,
    changes_panel::SidePane,
    render::render_blocks,
    selection::SpanPath,
    thread::{Entry, ToolContent, ToolStatus},
};

#[derive(Default)]
pub(crate) struct Panel {
    pub completed: HashSet<String>,
    #[cfg(not(target_family = "wasm"))]
    tasks: HashMap<String, gpui::Task<()>>,
    pub checked_len: Option<usize>,
    log: Option<Log>,
    loading: bool,
    expanded: HashSet<usize>,
}

#[cfg(not(target_family = "wasm"))]
impl Panel {
    pub(crate) fn reset_task(&mut self, id: &str) {
        self.tasks.remove(id);
    }
}

#[derive(Default)]
struct Log {
    model: Option<String>,
    items: Vec<Item>,
    #[cfg(any(test, not(target_family = "wasm")))]
    finished: bool,
    truncated: bool,
}

enum Item {
    Text(String),
    #[cfg(any(test, not(target_family = "wasm")))]
    Tool {
        name: String,
        label: String,
        input: String,
        output: Option<String>,
        failed: bool,
    },
}

#[cfg(any(test, not(target_family = "wasm")))]
fn result_text(value: &Value) -> String {
    match value {
        Value::String(text) => text.clone(),
        Value::Array(parts) => parts.iter().filter_map(|part| part["text"].as_str()).collect::<Vec<_>>().join("\n"),
        _ => String::new(),
    }
}

#[cfg(any(test, not(target_family = "wasm")))]
fn parse(text: &str) -> Log {
    let mut log = Log::default();
    let mut tools = HashMap::new();
    for line in text.lines() {
        if !line.contains("\"assistant\"") && !line.contains("\"user\"") {
            continue;
        }
        let Ok(event) = serde_json::from_str::<Value>(line) else { continue };
        let message = &event["message"];
        let role = event["type"].as_str();
        if role == Some("assistant") {
            log.model = message["model"].as_str().map(str::to_owned).or(log.model);
            log.finished |= message["stop_reason"] == "end_turn";
        }
        for block in message["content"].as_array().into_iter().flatten() {
            match (role, block["type"].as_str()) {
                (Some("assistant"), Some("text")) => {
                    if let Some(text) = block["text"].as_str() {
                        log.items.push(Item::Text(text.into()));
                    }
                }
                (Some("assistant"), Some("tool_use")) => {
                    let input = &block["input"];
                    let name = block["name"].as_str().unwrap_or("Tool");
                    if name == "SubagentHandback" {
                        if let Some(text) = input["message"].as_str() {
                            log.items.push(Item::Text(text.into()));
                            log.finished = true;
                        }
                        continue;
                    }
                    if let Some(id) = block["id"].as_str() {
                        tools.insert(id.to_owned(), log.items.len());
                    }
                    let label =
                        ["description", "file_path", "pattern", "command"].iter().find_map(|key| input[*key].as_str()).unwrap_or(name).to_owned();
                    let input = input["command"].as_str().map(str::to_owned).unwrap_or_else(|| input.to_string());
                    log.items.push(Item::Tool { name: name.into(), label, input, output: None, failed: false });
                }
                (Some("user"), Some("tool_result")) => {
                    if let Some(index) = block["tool_use_id"].as_str().and_then(|id| tools.get(id))
                        && let Some(Item::Tool { output, failed, .. }) = log.items.get_mut(*index)
                    {
                        *output = Some(result_text(&block["content"]));
                        *failed = block["is_error"] == true;
                    }
                }
                _ => {}
            }
        }
    }
    log
}

#[cfg(not(target_family = "wasm"))]
fn read_log(path: &std::path::Path, agent: &str, previous: Option<u64>, full: bool) -> Option<(u64, Log)> {
    use std::io::{Read, Seek, SeekFrom};
    let path = path.canonicalize().ok()?;
    let projects = dirs::home_dir()?.join(".claude/projects").canonicalize().ok()?;
    if !path.starts_with(projects) || !path.parent()?.ends_with("subagents") || path.file_name()?.to_str()? != format!("agent-{agent}.jsonl") {
        return None;
    }
    let mut file = std::fs::File::open(path).ok()?;
    let size = file.metadata().ok()?.len();
    if Some(size) == previous {
        return None;
    }
    let limit = if full { 16 * 1024 * 1024 } else { 128 * 1024 };
    file.seek(SeekFrom::Start(size.saturating_sub(limit))).ok()?;
    let mut bytes = Vec::new();
    file.take(limit).read_to_end(&mut bytes).ok()?;
    let mut log = parse(&String::from_utf8_lossy(&bytes));
    log.truncated = size > limit;
    Some((size, log))
}

impl SessionView {
    pub(crate) fn toggle_subagent(&mut self, id: &str, cx: &mut Context<Self>) {
        let pane = SidePane::Subagent(id.to_owned());
        if self.side_pane.as_ref() == Some(&pane) {
            self.set_side_pane(None, cx);
            return;
        }
        self.set_side_pane(Some(pane), cx);
        crate::dock_view::reveal_box("subagents", cx);
    }

    #[cfg(not(target_family = "wasm"))]
    pub(crate) fn watch_subagents(&mut self, cx: &mut Context<Self>) {
        if self.subagent_panel.checked_len == Some(self.transcript.entries.len()) {
            return;
        }
        self.subagent_panel.checked_len = Some(self.transcript.entries.len());
        for entry in &self.transcript.entries {
            let Entry::ToolCall(call) = entry else { continue };
            let full = matches!(&self.side_pane, Some(SidePane::Subagent(open)) if open == &call.id);
            if self.subagent_panel.tasks.contains_key(&call.id) || (!full && self.subagent_panel.completed.contains(&call.id)) {
                continue;
            }
            let Some(agent) = call.subagent() else { continue };
            let (Some(path), Some(agent_id)) = (agent.transcript_path, agent.agent_id) else { continue };
            self.subagent_panel.loading |= full;
            let id = call.id.clone();
            let task = cx.spawn(async move |this, cx| {
                let mut previous = None;
                let mut idle = 0;
                loop {
                    let (path, agent_id) = (path.clone(), agent_id.clone());
                    let update = cx.background_spawn(async move { read_log(&path, &agent_id, previous, full) }).await;
                    if let Some((size, log)) = update {
                        previous = Some(size);
                        idle = 0;
                        let finished = log.finished;
                        if (full || finished)
                            && this
                                .update(cx, |this, cx| {
                                    if finished {
                                        this.subagent_panel.completed.insert(id.clone());
                                    }
                                    if full && matches!(&this.side_pane, Some(SidePane::Subagent(open)) if open == &id) {
                                        this.subagent_panel.loading = false;
                                        this.subagent_panel.log = Some(log);
                                    }
                                    cx.notify();
                                })
                                .is_err()
                        {
                            break;
                        }
                        if finished {
                            break;
                        }
                    } else {
                        idle += 1;
                        if previous.is_none() && full && idle == 1 {
                            this.update(cx, |this, cx| {
                                this.subagent_panel.loading = false;
                                cx.notify();
                            })
                            .ok();
                        }
                        if (previous.is_none() && idle >= 3) || (!full && idle >= 30) {
                            break;
                        }
                    }
                    cx.background_executor().timer(std::time::Duration::from_secs(2)).await;
                }
            });
            self.subagent_panel.tasks.insert(call.id.clone(), task);
        }
    }

    pub(crate) fn clear_subagent_panel(&mut self) {
        self.subagent_panel.loading = false;
        self.subagent_panel.log = None;
        self.subagent_panel.expanded.clear();
        self.subagent_panel.checked_len = None;
        #[cfg(not(target_family = "wasm"))]
        if let Some(SidePane::Subagent(id)) = &self.side_pane {
            self.subagent_panel.tasks.remove(id);
        }
        self.forget_drawn_runs(u32::MAX as usize);
    }

    pub(crate) fn render_subagent_panel(&self, id: &str, _window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let colors = cx.theme().colors.clone();
        let header =
            self.changes_header(&colors).child(crate::model_vendor::agent_mark(&self.info.agent, IconSize::Small.pixels(), colors.foreground));
        let Some((index, call, agent)) = self.transcript.entries.iter().enumerate().find_map(|(index, entry)| {
            let Entry::ToolCall(call) = entry else { return None };
            if call.id != id {
                return None;
            }
            Some((index, call, call.subagent()?))
        }) else {
            return header.child("Task unavailable").child(self.changes_close_button(cx)).into_any_element();
        };
        let log = self.subagent_panel.log.as_ref();
        let title = agent.description.clone().unwrap_or_else(|| call.title.clone());
        let header = header
            .child(div().flex_1().min_w_0().truncate().text_size(typography::text_sm()).font_weight(typography::MEDIUM).child(title))
            .child(self.changes_close_button(cx));
        let mut meta = agent.kind.clone();
        if let Some(model) = log.and_then(|log| log.model.as_ref()) {
            meta.push_str(&format!(" · {model}"));
        }
        if !agent.background
            && let Some(duration) = crate::tool_groups::format_duration(call.duration_ms)
        {
            meta.push_str(&format!(" · {duration}"));
        }
        let complete = self.subagent_panel.completed.contains(id) || (!agent.background && call.status == ToolStatus::Completed);
        let status = match call.status {
            ToolStatus::Failed => "Failed",
            ToolStatus::Canceled => "Cancelled",
            ToolStatus::WaitingForPermission => "Waiting",
            _ if complete => "Done",
            _ if agent.background => "Launched",
            _ if !self.is_running() => "Interrupted",
            _ => "Running",
        };
        let label = |text: &str| div().text_size(typography::text_caption()).text_color(colors.subtle_foreground).child(text.to_owned());
        let mut body = div()
            .flex()
            .flex_col()
            .min_w_0()
            .p(space::group())
            .gap(space::section())
            .text_size(typography::text_sm())
            .line_height(ui::metrics::control_xs())
            .text_color(colors.foreground)
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(space::base())
                    .child(label(&meta).flex_1().min_w_0().truncate())
                    .child(ui::Badge::new(status).tone(if complete { ui::Tone::Success } else { ui::Tone::Neutral })),
            );
        let root = SpanPath::entry(u32::MAX as usize).child(index);
        self.forget_drawn_runs(u32::MAX as usize);
        let sel = self.selecting(cx);
        if !agent.prompt.trim().is_empty() {
            body = body.child(label("Task")).child(crate::render::selectable_text(&agent.prompt, root.child(0), &sel, cx));
        }
        let mut fallback = if !agent.background || call.status == ToolStatus::Failed {
            call.content
                .iter()
                .filter_map(|part| match part {
                    ToolContent::Text { text } => Some(Item::Text(text.clone())),
                    _ => None,
                })
                .collect::<Vec<_>>()
        } else {
            Vec::new()
        };
        if fallback.is_empty()
            && !agent.background
            && let Some(output) = &call.raw_output
        {
            fallback.push(Item::Text(crate::tool_summary::raw_output_text(output)));
        }
        if log.is_some_and(|log| log.truncated) {
            body = body.child(label("Showing the most recent 16 MB of this transcript."));
        }
        let items = log.map(|log| log.items.as_slice()).filter(|items| !items.is_empty()).unwrap_or(&fallback);
        if items.is_empty() {
            body = body.child(label(if self.subagent_panel.loading {
                "Loading transcript…"
            } else if call.status.is_running() {
                "Waiting for the first update…"
            } else {
                "No transcript available for this task."
            }));
        }
        for (i, item) in items.iter().enumerate() {
            let path = root.child(i + 1);
            match item {
                Item::Text(text) => {
                    let copy = text.clone();
                    let heading = if i + 1 == items.len() && complete { "Result" } else { "Message" };
                    body = body
                        .child(
                            div().flex().items_center().child(label(heading).flex_1()).child(
                                Button::icon(("subagent-copy", i), IconName::Copy)
                                    .variant(ButtonVariant::Ghost)
                                    .size(ButtonSize::XSmall)
                                    .tooltip("Copy message")
                                    .on_click(move |_, _, cx| cx.write_to_clipboard(gpui::ClipboardItem::new_string(copy.clone()))),
                            ),
                        )
                        .children(render_blocks(&crate::markdown::parse(text), &path, &sel, cx));
                }
                #[cfg(any(test, not(target_family = "wasm")))]
                Item::Tool { name, label: title, input, output, failed } => {
                    let open = self.subagent_panel.expanded.contains(&i);
                    let key = gpui::SharedString::from(format!("subagent-step-{index}-{i}"));
                    let amount = ui::disclosure_frame(key.clone(), open, _window, cx);
                    let row = ui::SidebarListItem::new(("subagent-action", i), title.clone())
                        .in_content()
                        .leading_icon(if open { IconName::ChevronDown } else { IconName::ChevronRight })
                        .trailing(label(if *failed { "Failed" } else { name }))
                        .text_tooltip(title.clone())
                        .on_click(cx.listener(move |this, _: &gpui::ClickEvent, _, cx| {
                            if !this.subagent_panel.expanded.remove(&i) {
                                this.subagent_panel.expanded.insert(i);
                            }
                            cx.notify();
                        }));
                    let mut step = div().min_w_0().flex().flex_col().child(row);
                    if amount > 0. {
                        let mut content =
                            div().min_w_0().flex().flex_col().gap(space::snug()).child(crate::render::code_box(input, path.child(0), &sel, cx));
                        if let Some(text) = output.as_ref().filter(|text| !text.is_empty()) {
                            content = content.child(crate::render::code_box(text, path.child(1), &sel, cx));
                        }
                        step = step.children(ui::disclosure_body(key, amount, content, _window, cx));
                    }
                    body = body.child(step);
                }
            }
        }
        div()
            .size_full()
            .min_w_0()
            .min_h_0()
            .flex()
            .flex_col()
            .card_fill(cx)
            .child(header)
            .child(div().id("subagent-transcript").flex_1().min_h_0().min_w_0().overflow_y_scroll().child(body).scrollbar_with(&self.changes_scroll))
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn transcript_pairs_results_by_id_and_ignores_adapter_records() {
        let log = parse(
            r#"
{"type":"api-request-blob","message":{"content":[{"type":"text","text":"request"}]}}
{"type":"assistant","message":{"model":"claude-haiku","content":[{"type":"thinking","thinking":"hidden"},{"type":"tool_use","name":"Bash","id":"a","input":{"command":"pwd"}},{"type":"tool_use","name":"Read","id":"b","input":{"file_path":"lib.rs"}}]}}
{"type":"user","message":{"content":[{"type":"tool_result","tool_use_id":"b","content":[{"type":"text","text":"missing"}],"is_error":true},{"type":"tool_result","tool_use_id":"a","content":"project"}]}}
{"type":"assistant","message":{"content":[{"type":"tool_use","name":"SubagentHandback","input":{"message":"Report"}}]}}
{"type":"user","message":{"content":[{"type":"tool_result","tool_use_id":"c","content":"internal"}]}}
"#,
        );
        assert!(log.finished);
        assert_eq!(log.model.as_deref(), Some("claude-haiku"));
        assert_eq!(log.items.len(), 3);
        assert!(matches!(&log.items[0], Item::Tool { output: Some(out), failed: false, .. } if out == "project"));
        assert!(matches!(&log.items[1], Item::Tool { output: Some(out), failed: true, .. } if out == "missing"));
        assert!(matches!(&log.items[2], Item::Text(text) if text == "Report"));
    }

    #[test]
    fn partial_log_keeps_messages_without_claiming_completion() {
        let log = parse("{\"type\":\"assistant\",\"message\":{\"content\":[{\"type\":\"text\",\"text\":\"Checking\"}]}}\n{\"type\":\"assistant\"");
        assert!(!log.finished);
        assert_eq!(log.items.len(), 1);
    }
}
