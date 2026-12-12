use super::*;

pub(super) fn path(input: &Value) -> Option<&str> {
    ["file_path", "TargetFile", "AbsolutePath", "path"].iter().find_map(|key| input[*key].as_str().filter(|s| !s.is_empty()))
}

const MAX_BYTES: usize = 4 * 1024 * 1024;

fn replace(text: String, edit: &Value) -> Option<String> {
    let before = edit["old_string"].as_str().or_else(|| edit["TargetContent"].as_str())?;
    let after = edit["new_string"].as_str().or_else(|| edit["ReplacementContent"].as_str())?;
    if before.is_empty() || !text.contains(before) {
        return None;
    }
    let all = edit["replace_all"] == true || edit["AllowMultiple"] == true;
    let count = if all { text.matches(before).count() } else { 1 };
    let growth = after.len().saturating_sub(before.len()).checked_mul(count)?;
    if text.len().checked_add(growth)? > MAX_BYTES {
        return None;
    }
    Some(text.replacen(before, after, count))
}

pub(super) struct Edit {
    path: PathBuf,
    previous: Option<String>,
    content: String,
}

fn read(path: &Path) -> Option<Option<String>> {
    match path.symlink_metadata() {
        Ok(info) if info.is_file() && info.len() <= MAX_BYTES as u64 => Some(Some(std::fs::read_to_string(path).ok()?)),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Some(None),
        _ => None,
    }
}

impl Edit {
    pub fn capture(root: &Path, folders: &[PathBuf], name: &str, input: &Value) -> Option<Self> {
        if kind(name) != "edit" {
            return None;
        }
        let path = root.join(path(input)?);
        let path = path.parent()?.canonicalize().ok()?.join(path.file_name()?);
        if !std::iter::once(root).chain(folders.iter().map(PathBuf::as_path)).any(|r| r.canonicalize().is_ok_and(|r| path.starts_with(r))) {
            return None;
        }
        let previous = read(&path)?;
        let content = match name {
            "Write" | "write_to_file" => input["content"].as_str().or_else(|| input["CodeContent"].as_str())?.to_owned(),
            "Edit" | "replace_file_content" => replace(previous.clone()?, input)?,
            "MultiEdit" | "multi_replace_file_content" => {
                input["edits"].as_array().or_else(|| input["ReplacementChunks"].as_array())?.iter().try_fold(previous.clone()?, replace)?
            }
            _ => return None,
        };
        if content.len() > MAX_BYTES || previous.as_ref() == Some(&content) {
            return None;
        }
        Some(Self { path, previous, content })
    }
    pub fn diff(&self) -> Value {
        json!({"type":"diff","path":self.path,"oldText":self.previous,"newText":self.content})
    }
    pub fn confirmed(self, events: &Events) -> Option<Value> {
        if read(&self.path)?? != self.content {
            return None;
        }
        let diff = self.diff();
        let _ = events.unbounded_send(ClientEvent::FileWritten { path: self.path, previous: self.previous, content: self.content });
        Some(diff)
    }
}

#[test]
fn only_exact_workspace_edits_become_reviewable() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("a");
    std::fs::write(&path, "one two").unwrap();
    let input = json!({"file_path":"a","old_string":"one","new_string":"three"});
    let edit = || Edit::capture(root.path(), &[], "Edit", &input).unwrap();
    let (events, mut rx) = mpsc::unbounded();
    assert!(edit().confirmed(&events).is_none());
    let change = edit();
    std::fs::write(&path, "three two").unwrap();
    assert_eq!(change.confirmed(&events).unwrap()["oldText"], "one two");
    assert!(matches!(rx.try_recv(), Ok(ClientEvent::FileWritten { .. })));
    assert!(Edit::capture(root.path(), &[], "Write", &json!({"file_path":"../outside","content":"x"})).is_none());
}
