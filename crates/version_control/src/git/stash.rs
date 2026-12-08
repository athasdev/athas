use crate::git::{
   GitDiff, GitStash, IntoStringError, RepositoryHost, diff::parse_diff_to_lines, is_image_file,
};
use anyhow::{Context, Result, bail};
use git2::Repository;

pub fn git_get_stashes(repo_path: String) -> Result<Vec<GitStash>, String> {
   _git_get_stashes(repo_path).into_string_error()
}

fn clean_stash_subject(subject: &str) -> String {
   let trimmed = subject.trim();
   let without_context = if let Some((_, message)) = trimmed.split_once(": ") {
      if trimmed.starts_with("On ")
         || trimmed.starts_with("WIP on ")
         || trimmed.starts_with("index on ")
      {
         message
      } else {
         trimmed
      }
   } else {
      trimmed
   };

   let mut message_parts = without_context.splitn(2, ' ');
   if let Some(first_part) = message_parts.next()
      && first_part.len() >= 7
      && first_part.len() <= 40
      && first_part.chars().all(|c| c.is_ascii_hexdigit())
   {
      return message_parts
         .next()
         .unwrap_or(without_context)
         .trim()
         .to_string();
   }

   without_context.trim().to_string()
}

/// Splits a `%gd|%s|%aI` stash line. The ref name and ISO date never contain
/// `|`, but the subject can, so it is everything between the first and last
/// separator.
fn split_stash_line(line: &str) -> Option<(&str, &str)> {
   let (_, rest) = line.split_once('|')?;
   rest.rsplit_once('|')
}

/// `git stash list --format=%gd|%s|%aI`, read from the `refs/stash` reflog.
fn stashes_with_libgit2(repo: &Repository) -> Vec<GitStash> {
   let Ok(reflog) = repo.reflog("refs/stash") else {
      return Vec::new();
   };
   reflog
      .iter()
      .enumerate()
      .map(|(index, entry)| {
         let commit = repo.find_commit(entry.id_new()).ok();
         let subject = commit
            .as_ref()
            .and_then(|commit| commit.summary().map(str::to_string))
            .or_else(|| entry.message().map(str::to_string))
            .unwrap_or_default();
         let when = commit
            .as_ref()
            .map(|commit| commit.author().when())
            .unwrap_or_else(|| entry.committer().when());
         GitStash {
            index,
            message: clean_stash_subject(&subject),
            date: iso_date(when),
         }
      })
      .collect()
}

/// A git time as `%aI` prints it (strict ISO 8601 with the author's offset).
fn iso_date(time: git2::Time) -> String {
   let Some(utc) = chrono::DateTime::from_timestamp(time.seconds(), 0) else {
      return String::new();
   };
   // git writes UTC as `Z`, other offsets as `+01:00`.
   match chrono::FixedOffset::east_opt(time.offset_minutes() * 60) {
      Some(offset) if time.offset_minutes() != 0 => utc
         .with_timezone(&offset)
         .to_rfc3339_opts(chrono::SecondsFormat::Secs, false),
      _ => utc.to_rfc3339_opts(chrono::SecondsFormat::Secs, true),
   }
}

fn _git_get_stashes(repo_path: String) -> Result<Vec<GitStash>> {
   let host = RepositoryHost::detect(&repo_path);

   if !host.native_path().join(".git").exists() {
      bail!("Not a git repository");
   }

   // Local repositories read the stash reflog in-process (no `git` process per panel refresh).
   if !host.uses_distro_git()
      && let Ok(repo) = Repository::open(host.native_path())
   {
      return Ok(stashes_with_libgit2(&repo));
   }

   let output = host
      .git()
      .args(["stash", "list", "--format=%gd|%s|%aI"])
      .output()
      .context("Failed to execute git stash list")?;

   let mut stashes = Vec::new();
   if output.status.success() {
      let stash_text = String::from_utf8_lossy(&output.stdout);
      for (index, line) in stash_text.lines().enumerate() {
         if let Some((subject, date)) = split_stash_line(line) {
            stashes.push(GitStash {
               index,
               message: clean_stash_subject(subject),
               date: date.to_string(),
            });
         }
      }
   }

   Ok(stashes)
}

pub fn git_create_stash(
   repo_path: String,
   message: Option<String>,
   include_untracked: bool,
   files: Option<Vec<String>>,
) -> Result<(), String> {
   _git_create_stash(repo_path, message, include_untracked, files).into_string_error()
}

fn _git_create_stash(
   repo_path: String,
   message: Option<String>,
   include_untracked: bool,
   files: Option<Vec<String>>,
) -> Result<()> {
   let host = RepositoryHost::detect(&repo_path);
   let mut args = vec!["stash", "push"];
   if include_untracked {
      args.push("-u");
   }
   if let Some(msg) = &message {
      args.push("-m");
      args.push(msg);
   }

   if let Some(ref file_list) = files
      && !file_list.is_empty()
   {
      args.push("--");
      for file in file_list {
         args.push(file);
      }
   }

   host.git().args(&args).run("stash create")?;

   Ok(())
}

pub fn git_apply_stash(repo_path: String, stash_index: usize) -> Result<(), String> {
   _git_apply_stash(repo_path, stash_index).into_string_error()
}

fn _git_apply_stash(repo_path: String, stash_index: usize) -> Result<()> {
   RepositoryHost::detect(&repo_path)
      .git()
      .args(["stash", "apply", &format!("stash@{{{stash_index}}}")])
      .run("stash apply")?;

   Ok(())
}

pub fn git_pop_stash(repo_path: String, stash_index: Option<usize>) -> Result<(), String> {
   _git_pop_stash(repo_path, stash_index).into_string_error()
}

fn _git_pop_stash(repo_path: String, stash_index: Option<usize>) -> Result<()> {
   let mut args = vec!["stash", "pop"];
   let index_str;
   if let Some(idx) = stash_index {
      index_str = format!("stash@{{{idx}}}");
      args.push(&index_str);
   }

   RepositoryHost::detect(&repo_path)
      .git()
      .args(&args)
      .run("stash pop")?;

   Ok(())
}

pub fn git_drop_stash(repo_path: String, stash_index: usize) -> Result<(), String> {
   _git_drop_stash(repo_path, stash_index).into_string_error()
}

fn _git_drop_stash(repo_path: String, stash_index: usize) -> Result<()> {
   RepositoryHost::detect(&repo_path)
      .git()
      .args(["stash", "drop", &format!("stash@{{{stash_index}}}")])
      .run("stash drop")?;

   Ok(())
}

pub fn git_stash_diff(repo_path: String, stash_index: usize) -> Result<Vec<GitDiff>, String> {
   _git_stash_diff(repo_path, stash_index).map_err(|e| e.to_string())
}

fn _git_stash_diff(repo_path: String, stash_index: usize) -> Result<Vec<GitDiff>> {
   let stash_ref = format!("stash@{{{stash_index}}}");

   // Get the list of files changed in the stash using git stash show
   let output = RepositoryHost::detect(&repo_path)
      .git()
      .args(["stash", "show", "--name-status", &stash_ref])
      .run("stash show")?;

   let file_list = String::from_utf8_lossy(&output.stdout);
   let mut results: Vec<GitDiff> = Vec::new();

   // Open repo with git2 for getting the actual diffs
   let repo = Repository::open(&repo_path).context("Failed to open repository")?;

   // Get stash commit hash
   let stash_commit = repo
      .revparse_single(&stash_ref)
      .context("Failed to find stash")?
      .peel_to_commit()
      .context("Failed to peel stash to commit")?;

   let stash_tree = stash_commit.tree().context("Failed to get stash tree")?;

   // Get parent tree
   let parent_tree = if stash_commit.parent_count() > 0 {
      Some(
         stash_commit
            .parent(0)
            .context("Failed to get parent")?
            .tree()
            .context("Failed to get parent tree")?,
      )
   } else {
      None
   };

   for line in file_list.lines() {
      let parts: Vec<&str> = line.split('\t').collect();
      if parts.len() < 2 {
         continue;
      }

      let status_char = parts[0].chars().next().unwrap_or(' ');
      let file_path = parts.last().unwrap_or(&"").to_string();

      if file_path.is_empty() {
         continue;
      }

      let is_new = status_char == 'A';
      let is_deleted = status_char == 'D';
      let is_renamed = status_char == 'R';
      let is_image = is_image_file(&file_path);

      let old_path = if is_renamed && parts.len() >= 3 {
         Some(parts[1].to_string())
      } else if !is_new {
         Some(file_path.clone())
      } else {
         None
      };

      let new_path = if !is_deleted {
         Some(file_path.clone())
      } else {
         None
      };

      let (lines, is_binary, old_blob_base64, new_blob_base64, is_truncated) = if is_image {
         (Vec::new(), true, None, None, false)
      } else {
         // Get diff for this specific file
         let mut diff_opts = git2::DiffOptions::new();
         diff_opts.pathspec(&file_path);

         let mut diff = repo
            .diff_tree_to_tree(
               parent_tree.as_ref(),
               Some(&stash_tree),
               Some(&mut diff_opts),
            )
            .context("Failed to create diff")?;

         let parsed = parse_diff_to_lines(&mut diff).unwrap_or_default();
         let is_truncated = parsed.is_truncated;
         let lines = parsed.lines;
         (lines, false, None, None, is_truncated)
      };

      results.push(GitDiff {
         file_path,
         old_path,
         new_path,
         is_new,
         is_deleted,
         is_renamed,
         is_binary,
         is_image,
         old_blob_base64,
         new_blob_base64,
         lines,
         raw_patch: None,
         additions: None,
         deletions: None,
         is_truncated: is_truncated.then_some(true),
      });
   }

   Ok(results)
}

#[cfg(test)]
mod tests {
   use super::*;

   #[test]
   fn keeps_separators_inside_stash_subjects() {
      assert_eq!(
         split_stash_line("stash@{0}|On main: fix a|b|2026-01-01T10:00:00+00:00"),
         Some(("On main: fix a|b", "2026-01-01T10:00:00+00:00"))
      );
      assert_eq!(
         split_stash_line("stash@{1}|On main: plain|2026-01-01T10:00:00+00:00"),
         Some(("On main: plain", "2026-01-01T10:00:00+00:00"))
      );
      assert_eq!(split_stash_line("stash@{2}|no date"), None);
      assert_eq!(split_stash_line("garbage"), None);
   }

   #[test]
   fn strips_stash_context_prefixes_and_commit_ids() {
      assert_eq!(clean_stash_subject("On main: Save work"), "Save work");
      assert_eq!(
         clean_stash_subject("WIP on feature/x: 1a2b3c4 Last commit subject"),
         "Last commit subject"
      );
      assert_eq!(
         clean_stash_subject("index on main: abcdef0123 Message"),
         "Message"
      );
      assert_eq!(
         clean_stash_subject("Custom: message without context"),
         "Custom: message without context"
      );
      assert_eq!(clean_stash_subject("  deadbeef  "), "deadbeef");
      assert_eq!(clean_stash_subject("cafe Short word"), "cafe Short word");
   }

   /// The libgit2 listing matches `git stash list --format=%gd|%s|%aI` exactly.
   #[test]
   fn libgit2_stash_list_matches_the_git_cli() {
      let dir = tempfile::tempdir().unwrap();
      let path = dir.path();
      let git = |args: &[&str]| {
         let output = std::process::Command::new("git").args(args).current_dir(path).output().unwrap();
         assert!(output.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&output.stderr));
         String::from_utf8_lossy(&output.stdout).into_owned()
      };
      git(&["init", "-q", "-b", "main"]);
      git(&["config", "user.name", "Test"]);
      git(&["config", "user.email", "test@example.com"]);
      std::fs::write(path.join("a.txt"), "one\n").unwrap();
      git(&["add", "."]);
      git(&["commit", "-q", "-m", "init"]);
      assert!(stashes_with_libgit2(&Repository::open(path).unwrap()).is_empty());
      for (index, message) in ["first | with bar", "second"].iter().enumerate() {
         std::fs::write(path.join("a.txt"), format!("change {index}\n")).unwrap();
         git(&["stash", "push", "-q", "-m", message]);
      }
      std::fs::write(path.join("a.txt"), "wip\n").unwrap();
      git(&["stash", "push", "-q"]);

      let cli: Vec<GitStash> = git(&["stash", "list", "--format=%gd|%s|%aI"])
         .lines()
         .enumerate()
         .filter_map(|(index, line)| {
            split_stash_line(line).map(|(subject, date)| GitStash { index, message: clean_stash_subject(subject), date: date.to_string() })
         })
         .collect();
      let ours = stashes_with_libgit2(&Repository::open(path).unwrap());
      assert_eq!(cli.len(), 3);
      assert_eq!(ours.len(), cli.len());
      for (a, b) in ours.iter().zip(&cli) {
         assert_eq!((a.index, &a.message, &a.date), (b.index, &b.message, &b.date));
      }
   }
}
