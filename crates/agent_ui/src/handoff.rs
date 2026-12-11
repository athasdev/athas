//! Handing a conversation to another agent.
//!
//! An agent cannot be swapped under a thread that is already running: the one that answered
//! keeps its own history, and the next one has none of it. What can be done honestly is the
//! handover -- a new session on the agent the user picks, opened with a brief of what came
//! before already written in its composer. Nothing is sent until the user sends it, and the
//! conversation it came from is left exactly as it was.

use std::path::Path;

use crate::thread::{Entry, Transcript};

/// How much of the first prompt the brief repeats.
const MAX_REQUEST_CHARS: usize = 1_200;
/// How much of the conversation's own summary it carries.
const MAX_STORY_CHARS: usize = 2_500;
/// How many files it names before saying how many more there are.
const MAX_FILES: usize = 10;

fn clip(text: &str, max: usize) -> String {
    let text = text.trim();
    let count = text.chars().count();
    if count <= max {
        return text.to_string();
    }
    let kept: String = text.chars().take(max).collect();
    format!("{}…", kept.trim_end())
}

/// What the conversation was started for: its first prompt.
fn request(transcript: &Transcript) -> Option<String> {
    transcript.entries.iter().find_map(|entry| match entry {
        Entry::User(message) if !message.text.trim().is_empty() => Some(clip(&message.text, MAX_REQUEST_CHARS)),
        _ => None,
    })
}

/// What happened since, in the words of the conversation itself (`/compact`'s summary).
fn story(transcript: &Transcript) -> Option<String> {
    let messages: Vec<(bool, &str)> = transcript
        .entries
        .iter()
        .skip(1)
        .filter_map(|entry| match entry {
            Entry::User(message) if !message.text.trim().is_empty() => Some((true, message.text.as_str())),
            Entry::Agent(message) if !message.text.trim().is_empty() => Some((false, message.text.as_str())),
            _ => None,
        })
        .collect();
    (!messages.is_empty()).then(|| clip(&crate::compaction::summarize(&messages), MAX_STORY_CHARS))
}

/// A file as the brief names it: relative to the project when it is inside it.
fn name_of(path: &Path, cwd: Option<&Path>) -> String {
    cwd.and_then(|cwd| path.strip_prefix(cwd).ok()).unwrap_or(path).display().to_string()
}

fn file_list(names: Vec<String>) -> Option<String> {
    if names.is_empty() {
        return None;
    }
    let more = names.len().saturating_sub(MAX_FILES);
    let mut list: Vec<String> = names.into_iter().take(MAX_FILES).map(|name| format!("- {name}")).collect();
    if more > 0 {
        list.push(format!("- …and {more} more"));
    }
    Some(list.join("\n"))
}

/// The brief a handover opens with: who it is picking up from, what was asked, what has
/// happened, and which files the other agent changed and read. Markdown, because the composer
/// and every agent reads it.
pub fn brief(transcript: &Transcript, from_agent: &str, cwd: Option<&Path>) -> String {
    let mut parts = vec![format!(
        "Picking up a conversation from {from_agent}. You have none of its history, so here is where it stands.{}",
        cwd.map(|cwd| format!(" The project is {}.", cwd.display())).unwrap_or_default()
    )];
    if let Some(request) = request(transcript) {
        parts.push(format!("## What was asked\n\n{request}"));
    }
    if let Some(story) = story(transcript) {
        parts.push(format!("## What has happened\n\n{story}"));
    }
    let changes = crate::summary::changes(transcript);
    let changed = file_list(
        changes
            .files
            .iter()
            .map(|file| {
                let name = name_of(&file.path, cwd);
                match (file.created, file.additions + file.deletions) {
                    (true, _) => format!("{name} (new)"),
                    (_, 0) => name,
                    _ => format!("{name} (+{} −{})", file.additions, file.deletions),
                }
            })
            .collect(),
    );
    if let Some(changed) = changed {
        parts.push(format!("## Files it changed\n\n{changed}"));
    }
    let read: Vec<String> = crate::summary::files_read(transcript)
        .iter()
        .filter(|path| !changes.files.iter().any(|file| file.path == **path))
        .map(|path| name_of(path, cwd))
        .collect();
    if let Some(read) = file_list(read) {
        parts.push(format!("## Files it read\n\n{read}"));
    }
    parts.push("Read what you need yourself before you trust any of this, then carry on.".to_string());
    parts.join("\n\n")
}

/// What a handover is called: the conversation's own title, so the two read as the same work
/// on two agents.
pub fn title(title: &str, agent: &str) -> String {
    let base = title.trim();
    if base.is_empty() { format!("Handed to {agent}") } else { format!("{base} → {agent}") }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::thread::{AgentMessage, ToolCall, ToolContent, ToolKind, ToolStatus, UserMessage};

    fn transcript() -> Transcript {
        let mut edit = ToolCall {
            id: "e".into(),
            title: "Edit".into(),
            kind: ToolKind::Edit,
            status: ToolStatus::Completed,
            ..Default::default()
        };
        edit.content = vec![ToolContent::Diff { path: "/p/src/billing.rs".into(), old_text: Some("a\n".into()), new_text: "b\nc\n".into() }];
        let read = ToolCall {
            id: "r".into(),
            title: "Read".into(),
            kind: ToolKind::Read,
            status: ToolStatus::Completed,
            locations: vec![crate::thread::Location { path: "/p/src/webhook.rs".into(), line: None }],
            ..Default::default()
        };
        Transcript {
            entries: vec![
                Entry::User(UserMessage { text: "Polar faturalandırmasını bitir.".into(), ..Default::default() }),
                Entry::Agent(AgentMessage { text: "Checkout oturumunu ekledim.".into(), ..Default::default() }),
                Entry::ToolCall(edit),
                Entry::ToolCall(read),
                Entry::User(UserMessage { text: "Webhook imzasını da doğrula.".into(), ..Default::default() }),
            ],
            ..Default::default()
        }
    }

    #[test]
    fn the_brief_says_where_the_work_stands() {
        let brief = brief(&transcript(), "Athas Agent", Some(Path::new("/p")));
        assert!(brief.starts_with("Picking up a conversation from Athas Agent."), "{brief}");
        assert!(brief.contains("The project is /p."));
        // The first prompt is the request; the later ones are the story, not the request.
        assert!(brief.contains("## What was asked\n\nPolar faturalandırmasını bitir."));
        assert!(brief.contains("Webhook imzasını da doğrula"));
        // Paths are relative to the project, and a changed file is not listed as read as well.
        assert!(brief.contains("- src/billing.rs (+2 −1)"), "{brief}");
        assert!(brief.contains("- src/webhook.rs"));
        assert_eq!(brief.matches("src/billing.rs").count(), 1);
        assert!(brief.ends_with("then carry on."));
    }

    #[test]
    fn a_conversation_with_nothing_in_it_still_briefs() {
        let brief = brief(&Transcript::default(), "Claude Agent", None);
        assert!(brief.starts_with("Picking up a conversation from Claude Agent."));
        assert!(!brief.contains("The project is"));
        assert!(!brief.contains("## What was asked"));
    }

    #[test]
    fn a_handover_is_titled_after_the_conversation() {
        assert_eq!(title("Polar billing", "Claude Agent"), "Polar billing → Claude Agent");
        assert_eq!(title("  ", "Codex"), "Handed to Codex");
    }
}
