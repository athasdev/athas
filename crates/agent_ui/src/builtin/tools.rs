//! The workspace tools the built-in agent offers the model, as Athas's `intelligence-agent.ts`
//! defines them.

use ai_providers::{ToolSpec, agent::object_schema};
use serde_json::{Value, json};

pub const READ_FILE: &str = "read_file";
pub const LIST_FILES: &str = "list_files";
pub const SEARCH_FILES: &str = "search_files";
pub const EDIT_FILE: &str = "edit_file";
pub const WRITE_FILE: &str = "write_file";
pub const DELETE_FILE: &str = "delete_file";
pub const RUN_COMMAND: &str = "run_command";
pub const TODO_WRITE: &str = "todo_write";
pub const SHOW_VIEW: &str = "show_view";
pub const RUN_AGENT: &str = "run_agent";

fn string(max: u64) -> Value {
    json!({ "type": "string", "maxLength": max })
}

fn integer(min: u64, max: Option<u64>) -> Value {
    match max {
        Some(max) => json!({ "type": "integer", "minimum": min, "maximum": max }),
        None => json!({ "type": "integer", "minimum": min }),
    }
}

fn spec(name: &str, description: &str, input_schema: Value) -> ToolSpec {
    ToolSpec { name: name.into(), description: description.into(), input_schema }
}

/// How many models one subagent row offers per provider, recommended ones first.
pub const SUBAGENT_MODELS_PER_PROVIDER: usize = 6;

/// `run_agent`, offered when there is more than one model to run it on: the session's own and
/// every other model the user has a key for. `models` is `(provider::model, name)`.
fn run_agent_spec(models: &[(String, String)]) -> ToolSpec {
    let listed = models.iter().map(|(value, name)| format!("{value} ({name})")).collect::<Vec<_>>().join(", ");
    let mut schema = object_schema(&[
        ("prompt", string(8_000), true),
        ("description", string(100), false),
        ("model", json!({ "type": "string", "enum": models.iter().map(|(value, _)| value.as_str()).collect::<Vec<_>>() }), false),
    ]);
    schema["properties"]["prompt"]["description"] = json!("The whole task, standing on its own: the subagent sees none of this conversation and answers once.");
    schema["properties"]["description"]["description"] = json!("Three or four words naming the task, for the user to read.");
    schema["properties"]["model"]["description"] = json!(format!("Which model answers. Leave it out for this session's own. One of: {listed}."));
    spec(
        RUN_AGENT,
        "Hand a self-contained question to a second agent -- on another model, including one from another provider -- and get its report back. It reads and searches the project but changes nothing, and it answers once: give it the whole task, say what you want back, and expect no follow-up. Use it to look into something in parallel with your own work, or when another model is the better one to ask; do not use it for a step you can take yourself in one tool call.",
        schema,
    )
}

/// The tools for a session: none without a project, the read-only ones in Ask and Plan.
/// `subagent_models` are the models `run_agent` may run on; with fewer than two there is no
/// choice to make and the tool is left out.
pub fn workspace_tools(has_root: bool, read_only: bool, subagent_models: &[(String, String)]) -> Vec<ToolSpec> {
    let mut tools = vec![spec(
        TODO_WRITE,
        "Keep a checklist for multi-step work. Send the whole list every time, with at most one item in_progress; the user sees it update live. Skip it for one-step requests.",
        object_schema(&[(
            "todos",
            json!({
                "type": "array",
                "maxItems": 50,
                "items": object_schema(&[
                    ("content", string(500), true),
                    ("status", json!({ "type": "string", "enum": ["pending", "in_progress", "completed"] }), true),
                    ("priority", json!({ "type": "string", "enum": ["high", "medium", "low"] }), false),
                ]),
            }),
            true,
        )]),
    )];
    if !has_root {
        return tools;
    }
    tools.extend([
        spec(
            LIST_FILES,
            "List workspace files in path order, respecting .gitignore, root .athasignore/.aiignore/.cursorignore, and leaving out credentials. Returns one page: pass nextOffset back as offset for the next. Narrow with path (a folder) or glob (like *.ts or src/**/*.rs).",
            object_schema(&[
                ("path", string(1024), false),
                ("glob", string(200), false),
                ("offset", integer(0, None), false),
                ("limit", integer(1, Some(2000)), false),
            ]),
        ),
        spec(
            SEARCH_FILES,
            "Search file contents across the whole workspace, like ripgrep: .gitignore and root .athasignore/.aiignore/.cursorignore are respected; credentials and binary files are skipped. Literal text by default; set regex for a regular expression. Case-insensitive unless the query has an uppercase letter or caseSensitive is set. Narrow with path or glob, and ask for contextLines around each match.",
            object_schema(&[
                ("query", string(500), true),
                ("regex", json!({ "type": "boolean" }), false),
                ("caseSensitive", json!({ "type": "boolean" }), false),
                ("path", string(1024), false),
                ("glob", string(200), false),
                ("contextLines", integer(0, Some(5)), false),
                ("maxResults", integer(1, Some(500)), false),
            ]),
        ),
        spec(
            READ_FILE,
            &format!(
                "Read a workspace text file, {} lines at a time from startLine. Paths are relative to the workspace. Read a file before editing, overwriting or deleting it.",
                ai_tools::READ_LINES
            ),
            object_schema(&[("path", string(1024), true), ("startLine", integer(1, None), false)]),
        ),
        spec(
            SHOW_VIEW,
            "Show structured UI in the user's agent side panel instead of long prose: a comparison table, a checklist, a file tree, key metrics, a callout or a code block. Pass an Athas view node such as { type: 'table', columns: [{ key, label }], rows: [{ key: value }] }, { type: 'list', items: [{ title, description }] }, { type: 'metric', label, value }, { type: 'callout', tone: 'info' | 'warning', title, body }, { type: 'text', value } or { type: 'stack', children: [...] }. Keep it small and specific to what the user asked.",
            object_schema(&[("view", json!({ "type": "object" }), true)]),
        ),
    ]);
    if subagent_models.len() > 1 {
        tools.push(run_agent_spec(subagent_models));
    }
    if read_only {
        return tools;
    }
    tools.extend([
        spec(
            RUN_COMMAND,
            "Run a shell command in the workspace directory. Read-only commands and ones the user always allowed run at once; others wait for approval. Runs with the user's permissions, not in a sandbox. Maximum 60 seconds; output is capped. Do not start background services.",
            object_schema(&[("command", string(8000), true)]),
        ),
        spec(
            EDIT_FILE,
            "Edit a file you have read by replacing exact text. Send every change to one file in a single call as edits; they apply in order, all or none. Each oldText must match exactly one location (include surrounding lines to make it unique) unless replaceAll is set. The change lands at once and the user can keep or reject it afterwards.",
            object_schema(&[
                ("path", string(1024), true),
                (
                    "edits",
                    json!({
                        "type": "array",
                        "minItems": 1,
                        "maxItems": 64,
                        "items": object_schema(&[
                            ("oldText", string(24_000), true),
                            ("newText", string(48_000), true),
                            ("replaceAll", json!({ "type": "boolean" }), false),
                        ]),
                    }),
                    true,
                ),
            ]),
        ),
        spec(
            WRITE_FILE,
            "Create a file, or replace all of a file you have read. Prefer edit_file for changes to existing files. Missing folders are created. The change lands at once and the user can keep or reject it afterwards.",
            object_schema(&[("path", string(1024), true), ("content", string(256 * 1024), true)]),
        ),
        spec(
            DELETE_FILE,
            "Delete a file you have read. The user approves every deletion.",
            object_schema(&[("path", string(1024), true)]),
        ),
    ]);
    tools
}

/// What a subagent may do: read and search the project, and nothing else -- no edits, no
/// commands, no checklist of its own and no subagent of its own. It answers once.
pub fn subagent_tools(has_root: bool) -> Vec<ToolSpec> {
    workspace_tools(has_root, true, &[]).into_iter().filter(|tool| [READ_FILE, LIST_FILES, SEARCH_FILES].contains(&tool.name.as_str())).collect()
}

/// The transcript's title and kind for a call, before it runs.
pub fn describe(name: &str, input: &Value) -> (String, &'static str) {
    let text = |key: &str| input.get(key).and_then(Value::as_str).unwrap_or_default().to_string();
    match name {
        READ_FILE => (format!("Read {}", text("path")), "read"),
        LIST_FILES => {
            let target = [text("glob"), text("path")].into_iter().find(|value| !value.is_empty()).unwrap_or_else(|| "files".into());
            (format!("List {target}"), "search")
        }
        SEARCH_FILES => (format!("Search for “{}”", text("query")), "search"),
        EDIT_FILE => (format!("Edit {}", text("path")), "edit"),
        WRITE_FILE => (format!("Write {}", text("path")), "edit"),
        DELETE_FILE => (format!("Delete {}", text("path")), "delete"),
        RUN_COMMAND => (text("command"), "execute"),
        TODO_WRITE => ("Update the plan".into(), "think"),
        RUN_AGENT => {
            let description = text("description");
            (if description.is_empty() { "Ask another agent".into() } else { description }, "think")
        }
        other => match ai_mcp::parse_model_tool_name(other) {
            Some((server, tool)) => (format!("{server}: {tool}"), "other"),
            None => (other.to_string(), "other"),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn names(tools: &[ToolSpec]) -> Vec<&str> {
        tools.iter().map(|tool| tool.name.as_str()).collect()
    }

    fn models() -> Vec<(String, String)> {
        vec![("anthropic::claude".into(), "Claude".into()), ("openai::gpt".into(), "GPT".into())]
    }

    #[test]
    fn read_only_modes_and_chats_get_fewer_tools() {
        assert_eq!(names(&workspace_tools(false, false, &models())), [TODO_WRITE]);
        let ask = workspace_tools(true, true, &models());
        assert!(names(&ask).contains(&READ_FILE) && !names(&ask).contains(&EDIT_FILE) && !names(&ask).contains(&RUN_COMMAND));
        assert_eq!(workspace_tools(true, false, &models()).len(), 10);
        assert!(names(&ask).contains(&SHOW_VIEW));
        assert_eq!(describe(EDIT_FILE, &json!({ "path": "src/a.rs" })), ("Edit src/a.rs".into(), "edit"));
        assert_eq!(describe(LIST_FILES, &json!({})).0, "List files");
    }

    #[test]
    fn a_subagent_is_offered_only_where_there_is_a_choice_of_model() {
        // One model is the session's own: there is no second agent to be had.
        assert!(!names(&workspace_tools(true, true, &models()[..1])).contains(&RUN_AGENT));
        let ask = workspace_tools(true, true, &models());
        assert!(names(&ask).contains(&RUN_AGENT));
        let spec = ask.iter().find(|tool| tool.name == RUN_AGENT).unwrap();
        assert_eq!(spec.input_schema["properties"]["model"]["enum"], json!(["anthropic::claude", "openai::gpt"]));
        assert_eq!(spec.input_schema["required"], json!(["prompt"]));
        assert!(spec.input_schema["properties"]["model"]["description"].as_str().unwrap().contains("openai::gpt (GPT)"));
        assert_eq!(describe(RUN_AGENT, &json!({ "description": "Audit the parser" })).0, "Audit the parser");
        assert_eq!(describe(RUN_AGENT, &json!({})).0, "Ask another agent");
        let sub = subagent_tools(true);
        assert_eq!(sub.len(), 3);
        assert!(names(&sub).contains(&READ_FILE) && names(&sub).contains(&SEARCH_FILES) && names(&sub).contains(&LIST_FILES));
        // A subagent has no subagent of its own, and no checklist to keep.
        assert!(!names(&sub).contains(&RUN_AGENT) && !names(&sub).contains(&TODO_WRITE));
        assert!(subagent_tools(false).is_empty());
    }
}
