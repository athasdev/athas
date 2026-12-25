//! Each session's transcript is saved as JSON in `<data dir>/dev.athas.gpui/sessions/<id>.json`
//! and read back when the session's view opens again.

use std::path::{Path, PathBuf};

use anyhow::{Context as _, Result};

use crate::thread::Transcript;

/// The folder session transcripts live in.
pub fn sessions_dir() -> Option<PathBuf> {
    #[cfg(not(target_family = "wasm"))]
    {
        dirs::data_dir().map(|dir| dir.join(paths::APP_ID).join("sessions"))
    }
    #[cfg(target_family = "wasm")]
    {
        None
    }
}

/// A session id as a file name: only characters that are safe in one.
pub(crate) fn file_name(session_id: &str) -> String {
    let safe: String = session_id.chars().map(|ch| if ch.is_ascii_alphanumeric() || ch == '-' || ch == '_' { ch } else { '_' }).collect();
    format!("{safe}.json")
}

pub(crate) fn remove(dir: &Path, session_id: &str) {
    let _ = std::fs::remove_file(dir.join(file_name(session_id)));
}

pub fn load(dir: &Path, session_id: &str) -> Option<Transcript> {
    read_transcript(dir, session_id).ok().flatten()
}

pub(crate) fn read_transcript(dir: &Path, session_id: &str) -> Result<Option<Transcript>, String> {
    let text = match std::fs::read_to_string(dir.join(file_name(session_id))) {
        Ok(text) => text,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(format!("Could not read the saved conversation. {error}")),
    };
    serde_json::from_str(&text).map(Some).map_err(|error| format!("The saved conversation could not be decoded. {error}"))
}

/// Orders saves of the same session: each takes a number when it is asked for, and a write
/// that finishes after a newer one (a background save overtaken by a save on close) is dropped.
static SAVE_SEQUENCE: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
#[derive(Default)]
struct Writes {
    latest: std::collections::HashMap<PathBuf, u64>,
    deleted: std::collections::HashMap<PathBuf, u64>,
}

fn writes() -> std::sync::MutexGuard<'static, Writes> {
    static STATE: std::sync::LazyLock<std::sync::Mutex<Writes>> = std::sync::LazyLock::new(Default::default);
    STATE.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// A number for a save about to be made; pass it to [`save_numbered`].
pub fn next_save() -> u64 {
    SAVE_SEQUENCE.fetch_add(1, std::sync::atomic::Ordering::SeqCst) + 1
}

/// [`save`] unless a newer save of the session was already written. Writes of one session
/// may prepare concurrently but only commit newer versions.
pub fn save_numbered(dir: &Path, session_id: &str, transcript: &Transcript, opened: u64, number: u64) -> Result<()> {
    let path = dir.join(file_name(session_id));
    let bytes = serde_json::to_vec(transcript)?;
    std::fs::create_dir_all(dir)?;
    let temp = path.with_extension(format!("{number}.json.tmp"));
    let result = (|| -> Result<()> {
        std::fs::write(&temp, bytes)?;
        let mut state = writes();
        if state.latest.get(&path).is_some_and(|&last| last >= number)
            || [dir, path.as_path()].iter().any(|key| state.deleted.get(*key).is_some_and(|&last| last > opened)) {
            return Ok(());
        }
        std::fs::rename(&temp, &path)?;
        state.latest.insert(path, number);
        Ok(())
    })();
    let _ = std::fs::remove_file(temp);
    result
}

/// Writes the transcript, replacing the file in one step so a crash never leaves half of it.
pub fn save(dir: &Path, session_id: &str, transcript: &Transcript) -> Result<()> {
    std::fs::create_dir_all(dir).with_context(|| format!("creating {}", dir.display()))?;
    let path = dir.join(file_name(session_id));
    let temp = path.with_extension("json.tmp");
    std::fs::write(&temp, serde_json::to_vec(transcript)?).with_context(|| format!("writing {}", temp.display()))?;
    std::fs::rename(&temp, &path).with_context(|| format!("replacing {}", path.display()))?;
    Ok(())
}

/// Deletes every `.json` file in `dir` (and half-written `.json.tmp` ones); how many went.
pub(crate) fn remove_json_files(dir: &Path) -> usize {
    let Ok(entries) = std::fs::read_dir(dir) else { return 0 };
    entries
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| {
            let name = path.to_string_lossy();
            path.is_file() && (name.ends_with(".json") || name.ends_with(".json.tmp"))
        })
        .filter(|path| std::fs::remove_file(path).is_ok())
        .count()
}

pub fn delete_saved_session(session_id: &str, _: &mut gpui::App) {
    let Some(dir) = sessions_dir() else { return };
    let mut state = writes();
    state.deleted.insert(dir.join(file_name(session_id)), next_save());
    remove(&dir, session_id);
}

fn clear_dir(dir: &Path) {
    let mut state = writes();
    state.deleted.insert(dir.to_owned(), next_save());
    remove_json_files(dir);
}

pub fn clear_chat_history(cx: &mut gpui::App) {
    workbench_api::clear_chat_history(cx);
    if let Some(dir) = sessions_dir() { clear_dir(&dir); }
    crate::review::Store::global().forget_all();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clearing_rejects_late_writes_from_old_views_only() {
        let dir = tempfile::tempdir().unwrap();
        let old = next_save();
        clear_dir(dir.path());
        let mut transcript = Transcript::default();
        transcript.push_user("fresh".into(), vec![]);
        save_numbered(dir.path(), "chat", &transcript, next_save(), next_save()).unwrap();
        save_numbered(dir.path(), "chat", &Transcript::default(), old, next_save()).unwrap();
        assert_eq!(load(dir.path(), "chat").unwrap(), transcript);
    }

    #[test]
    fn newer_saves_win_and_failed_writes_are_retryable() {
        let root = tempfile::tempdir().unwrap();
        let dir = root.path().join("sessions");
        std::fs::write(&dir, "blocked").unwrap();
        let mut transcript = Transcript::default();
        transcript.push_user("latest".into(), vec![]);
        let (opened, old, new) = (next_save(), next_save(), next_save());
        assert!(save_numbered(&dir, "chat", &transcript, opened, new).is_err());
        std::fs::remove_file(&dir).unwrap();
        save_numbered(&dir, "chat", &transcript, opened, new).unwrap();
        save_numbered(&dir, "chat", &Transcript::default(), opened, old).unwrap();
        assert_eq!(load(&dir, "chat"), Some(transcript));
    }

    #[test]
    fn removes_only_json_files() {
        let dir = tempfile::tempdir().unwrap();
        for name in ["a.json", "b.json", "c.json.tmp", "notes.txt"] {
            std::fs::write(dir.path().join(name), "{}").unwrap();
        }
        assert_eq!(remove_json_files(dir.path()), 3);
        assert!(dir.path().join("notes.txt").exists());
        assert_eq!(remove_json_files(&dir.path().join("missing")), 0);
    }
    use crate::thread::{Entry, NoticeKind, ToolCall, ToolContent, ToolKind, ToolStatus};

    #[test]
    fn unreadable_history_stays_in_place_for_recovery() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(file_name("broken"));
        assert!(read_transcript(dir.path(), "broken").unwrap().is_none());
        std::fs::write(&path, "{").unwrap();
        assert!(read_transcript(dir.path(), "broken").is_err());
        assert!(load(dir.path(), "broken").is_none());
        assert_eq!(std::fs::read_to_string(path).unwrap(), "{");
    }

    #[test]
    fn transcripts_round_trip_through_disk() {
        let dir = tempfile::tempdir().unwrap();
        let mut transcript = Transcript { agent_session_id: Some("acp-1".into()), browser_auto_opened: true, ..Default::default() };
        transcript.push_user("Add a test".into(), vec!["/p/src/lib.rs".into()]);
        transcript.entries.push(Entry::ToolCall(ToolCall {
            id: "t1".into(),
            title: "Edit lib.rs".into(),
            kind: ToolKind::Edit,
            status: ToolStatus::Completed,
            content: vec![ToolContent::Diff { path: "/p/src/lib.rs".into(), old_text: None, new_text: "fn a() {}".into() }],
            ..Default::default()
        }));
        transcript.push_notice(NoticeKind::Stopped, "Stopped");
        save(dir.path(), "s/1", &transcript).unwrap();
        assert!(dir.path().join("s_1.json").exists());
        assert_eq!(load(dir.path(), "s/1"), Some(transcript));
        assert_eq!(load(dir.path(), "missing"), None);
    }

    #[test]
    fn reads_transcripts_missing_newer_fields() {
        let transcript: Transcript = serde_json::from_str(r#"{"entries":[{"type":"user","text":"hi"}]}"#).unwrap();
        assert_eq!(transcript.first_prompt(), Some("hi"));
    }
}
