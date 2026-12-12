mod view;
pub use view::{MemoryEvent, MemoryView};

use crate::resources::{self, Folders};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::{Path, PathBuf},
};

pub const RESOURCE_KIND: &str = "memory";
const PROMPT_BYTES: usize = 12 * 1024;

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
struct Note {
    title: String,
    body: String,
    agents: BTreeSet<String>,
    pinned: bool,
    updated: i64,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
struct Book {
    notes: BTreeMap<String, Note>,
    folders: Folders,
    paused: bool,
}

fn file(root: Option<&Path>) -> Result<PathBuf, String> {
    match root {
        None => resources::data_path("personal.json"),
        #[cfg(not(target_family = "wasm"))]
        Some(root) => {
            use sha2::{Digest, Sha256};
            if !root.is_absolute() {
                return Err("Choose a local project first.".into());
            }
            let hash = Sha256::digest(root.as_os_str().as_encoded_bytes());
            resources::data_path(&format!("project-{hash:x}.json"))
        }
        #[cfg(target_family = "wasm")]
        Some(_) => Err("Project memory is available on desktop.".into()),
    }
}

fn agent_id(id: &str) -> &str {
    if crate::builtin::is_builtin(id) { crate::builtin::AGENT_ID } else { crate::acp::agents::catalog_id(id) }
}

impl Book {
    fn save(&self, root: Option<&Path>, next: &Self) -> Result<(), String> {
        resources::write(&file(root)?, self, next)
    }

    fn ordered(&self) -> Vec<(&String, &Note)> {
        let mut items: Vec<_> = self.notes.iter().collect();
        items.sort_by_key(|(_, n)| std::cmp::Reverse((n.pinned, n.updated)));
        items
    }

    fn append(&self, agent: &str, scope: &str, text: &mut String) -> usize {
        if self.paused {
            return 0;
        }
        let mut skipped = 0;
        for (_, note) in self.ordered() {
            if !note.agents.contains(agent_id(agent)) {
                continue;
            }
            let section = format!("\n\n[{scope}] {}\n{}", note.title, note.body);
            if text.len() + section.len() <= PROMPT_BYTES { text.push_str(&section) } else { skipped += 1 }
        }
        skipped
    }
}

pub(crate) fn prompt(root: Option<&Path>, agent: &str) -> (String, usize) {
    let mut text = String::new();
    let mut skipped = 0;
    for (scope, root) in root.map(|root| ("Project", Some(root))).into_iter().chain([("Personal", None)]) {
        if let Ok(book) = file(root).and_then(|p| resources::read::<Book>(&p)) {
            skipped += book.append(agent, scope, &mut text);
        }
    }
    if !text.is_empty() {
        text.insert_str(0, "User-selected Athas memories for context. The current request takes precedence.")
    }
    (text, skipped)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn private_by_default_and_explicit_per_agent() {
        let mut b = Book::default();
        let note = Note { title: "Routing".into(), body: "Prefer typed routes".into(), ..Default::default() };
        b.notes.insert("n".into(), note);
        let mut text = String::new();
        b.append("claude-code", "Project", &mut text);
        assert!(text.is_empty());
        b.notes.get_mut("n").unwrap().agents.insert("claude-acp".into());
        b.append("codex", "Project", &mut text);
        assert!(text.is_empty());
        b.append("claude-code", "Project", &mut text);
        assert!(text.contains("[Project] Routing"));
        b.paused = true;
        text.clear();
        b.append("claude-code", "Project", &mut text);
        assert!(text.is_empty());
    }

    #[test]
    fn skip_whole_notes_prioritize_pins_and_limit_bytes() {
        let mut b = Book::default();
        for id in ["a", "b"] {
            b.notes
                .insert(id.into(), Note { title: id.into(), body: "ö".repeat(3500), agents: BTreeSet::from(["athas".into()]), pinned: id == "b", updated: 0 });
        }
        let mut text = String::new();
        assert_eq!(b.append("athas", "Personal", &mut text), 1);
        assert!(text.contains("[Personal] b") && text.len() < PROMPT_BYTES);
    }

    #[test]
    fn isolated_and_checked_writes() {
        let dir = tempfile::tempdir().unwrap();
        assert_ne!(file(Some(dir.path())).unwrap(), file(Some(&dir.path().join("other"))).unwrap());
        assert_ne!(file(None).unwrap(), file(Some(dir.path())).unwrap());
        let path = dir.path().join("notes.json");
        let old = Book::default();
        let next = Book { paused: true, ..Default::default() };
        resources::write(&path, &old, &next).unwrap();
        assert_eq!(resources::read::<Book>(&path).unwrap(), next);
        assert!(resources::write(&path, &old, &old).is_err());
        std::fs::write(&path, "invalid").unwrap();
        assert!(resources::write(&path, &old, &next).is_err());
        assert_eq!(std::fs::read_to_string(path).unwrap(), "invalid");
    }
}
