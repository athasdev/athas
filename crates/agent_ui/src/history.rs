//! Saved sessions: listing, searching their transcripts, and a summary of one to hand another
//! session as context (an `@` mention).
//!
//! Ported from Athas's `services/ai-chat-history-service.ts` and `crates/ai/src/chat_history.rs`
//! (search over saved chats).

use std::{
    path::Path,
    time::SystemTime,
};

use crate::{
    persistence,
    thread::{Entry, Transcript},
    title,
};

#[derive(Clone, Debug, PartialEq)]
pub struct SavedSession {
    pub id: String,
    pub title: String,
    pub modified: SystemTime,
    pub agent_session_id: Option<String>,
    /// Messages, tool calls and notices in the transcript.
    pub entries: usize,
}

/// A transcript's title: the agent's, else its first prompt's.
pub fn transcript_title(transcript: &Transcript) -> String {
    transcript
        .agent_title
        .as_deref()
        .and_then(title::clean_chat_title)
        .or_else(|| transcript.first_prompt().and_then(title::title_from_prompt))
        .unwrap_or_else(|| "Untitled session".to_string())
}

fn read(path: &Path) -> Option<(String, Transcript, SystemTime)> {
    let id = path.file_stem()?.to_str()?.to_string();
    let modified = path.metadata().and_then(|metadata| metadata.modified()).unwrap_or(SystemTime::UNIX_EPOCH);
    let transcript: Transcript = serde_json::from_str(&std::fs::read_to_string(path).ok()?).ok()?;
    Some((id, transcript, modified))
}

fn saved(id: String, transcript: &Transcript, modified: SystemTime) -> SavedSession {
    SavedSession { agent_session_id: transcript.agent_session_id.clone(), title: transcript_title(transcript), id, modified, entries: transcript.entries.len() }
}

/// Every saved session, newest first.
pub fn list(dir: &Path) -> Vec<SavedSession> {
    let Ok(paths) = std::fs::read_dir(dir) else { return Vec::new() };
    let mut sessions: Vec<_> = paths.flatten().map(|entry| entry.path())
        .filter(|path| path.extension().is_some_and(|extension| extension == "json"))
        .filter_map(|path| read(&path))
        .filter(|(_, transcript, _)| !transcript.entries.is_empty())
        .map(|(id, transcript, modified)| saved(id, &transcript, modified)).collect();
    sessions.sort_by_key(|session| std::cmp::Reverse(session.modified));
    sessions
}

/// A saved session as context for another: what was asked and answered, and the files it
/// changed, cut to `limit` characters.
pub fn summary(transcript: &Transcript, limit: usize) -> String {
    let title = format!("# {}\n", transcript_title(transcript));
    // From the newest back: what a fork or an edit continues from is the end of the session, so
    // the end is what fits, and the cut is said where the older turns were.
    let mut lines = Vec::new();
    let mut length = title.len();
    let mut cut = false;
    for entry in transcript.entries.iter().rev() {
        let line = match entry {
            Entry::User(message) => format!("\n**User:** {}\n", message.text.trim()),
            Entry::Agent(message) => format!("\n**Agent:** {}\n", crate::follow_ups::visible(&message.text).trim()),
            Entry::ToolCall(call) if call.diffs().next().is_some() => {
                let files: Vec<String> = call.diffs().map(|(path, _, _)| path.display().to_string()).collect();
                format!("\n- Changed {}\n", files.join(", "))
            }
            _ => continue,
        };
        if length + line.len() > limit {
            cut = true;
            break;
        }
        length += line.len();
        lines.push(line);
    }
    let mut out = title;
    if cut {
        out.push_str("\n… (earlier turns cut to fit)\n");
    }
    out.extend(lines.into_iter().rev());
    out
}

/// The saved transcript of session `id`.
pub fn load(id: &str) -> Option<Transcript> {
    persistence::load(&persistence::sessions_dir()?, id)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::thread::{AgentMessage, ToolCall, ToolContent};

    fn save(dir: &Path, id: &str, prompt: &str, answer: &str) {
        let mut transcript = Transcript::default();
        transcript.push_user(prompt.into(), Vec::new());
        transcript.entries.push(Entry::Agent(AgentMessage { message_id: None, text: answer.into(), ..Default::default() }));
        persistence::save(dir, id, &transcript).unwrap();
    }

    #[test]
    fn a_saved_session_is_listed_and_an_empty_transcript_is_not() {
        let dir = tempfile::tempdir().unwrap();
        save(dir.path(), "a", "Fix the login bug", "The token refresh was racing.");
        save(dir.path(), "b", "Add dark mode", "Done; the login page follows the theme too.");
        save(dir.path(), "c", "Unrelated", "Nothing here");
        persistence::save(dir.path(), "empty", &Transcript::default()).unwrap();

        assert_eq!(list(dir.path()).len(), 3);
    }

    #[test]
    fn summaries_name_changed_files_and_fit_the_limit() {
        let mut transcript = Transcript::default();
        transcript.push_user("Rename it".into(), Vec::new());
        transcript.entries.push(Entry::ToolCall(ToolCall {
            content: vec![ToolContent::Diff { path: "/p/a.rs".into(), old_text: None, new_text: "x".into() }],
            ..Default::default()
        }));
        transcript.entries.push(Entry::Agent(AgentMessage { message_id: None, text: "Renamed.".into(), ..Default::default() }));
        let summary = summary(&transcript, 10_000);
        assert!(summary.starts_with("# Rename it"));
        assert!(summary.contains("- Changed /p/a.rs") && summary.contains("**Agent:** Renamed."));
        assert!(super::summary(&transcript, 30).contains("cut to fit"));
    }
}
