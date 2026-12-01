use crate::git::{GitWorktree, IntoStringError, RepositoryHost};
use anyhow::{Context, Result, bail};
use std::{fs, path::Path};

pub fn git_get_worktrees(repo_path: String) -> Result<Vec<GitWorktree>, String> {
   _git_get_worktrees(repo_path).into_string_error()
}

fn _git_get_worktrees(repo_path: String) -> Result<Vec<GitWorktree>> {
   let host = RepositoryHost::detect(&repo_path);
   // Local repositories are read in-process: the git panel lists worktrees on every full refresh,
   // and a `git` process per refresh is what made Windows flash console windows in a loop.
   if !host.uses_distro_git()
      && let Some(worktrees) = worktrees_with_libgit2(host.native_path())
   {
      return Ok(worktrees);
   }
   let git = host.git();
   let in_distro = git.runs_in_distro();
   let output = git
      .args(["worktree", "list", "--porcelain"])
      .run("worktree list")?;

   let current_path = match host.linux_path() {
      Some(linux_path) if in_distro => linux_path.to_string(),
      _ => normalize_path(host.native_path()),
   };
   let stdout = String::from_utf8(output.stdout).context("Invalid git worktree output")?;
   let mut worktrees = Vec::new();
   let mut current: Option<GitWorktree> = None;

   for line in stdout.lines() {
      if line.is_empty() {
         if let Some(worktree) = current.take() {
            worktrees.push(worktree);
         }
         continue;
      }

      if let Some(path) = line.strip_prefix("worktree ") {
         if let Some(worktree) = current.take() {
            worktrees.push(worktree);
         }

         let normalized_worktree_path = if in_distro {
            path.to_string()
         } else {
            normalize_path(Path::new(path))
         };
         current = Some(GitWorktree {
            is_current: normalized_worktree_path == current_path,
            path: normalized_worktree_path,
            branch: None,
            head: String::new(),
            is_bare: false,
            is_detached: false,
            locked_reason: None,
            prunable_reason: None,
         });
         continue;
      }

      let Some(worktree) = current.as_mut() else {
         continue;
      };

      if let Some(head) = line.strip_prefix("HEAD ") {
         worktree.head = head.to_string();
      } else if let Some(branch) = line.strip_prefix("branch ") {
         worktree.branch = Some(
            branch
               .strip_prefix("refs/heads/")
               .unwrap_or(branch)
               .to_string(),
         );
      } else if line == "bare" {
         worktree.is_bare = true;
      } else if line == "detached" {
         worktree.is_detached = true;
      } else if let Some(reason) = line.strip_prefix("locked") {
         worktree.locked_reason = parse_optional_reason(reason);
      } else if let Some(reason) = line.strip_prefix("prunable") {
         worktree.prunable_reason = parse_optional_reason(reason);
      }
   }

   if let Some(worktree) = current {
      worktrees.push(worktree);
   }

   Ok(worktrees)
}

pub fn git_add_worktree(
   repo_path: String,
   path: String,
   branch: Option<String>,
   create_branch: bool,
) -> Result<(), String> {
   _git_add_worktree(repo_path, path, branch, create_branch).into_string_error()
}

fn _git_add_worktree(
   repo_path: String,
   path: String,
   branch: Option<String>,
   create_branch: bool,
) -> Result<()> {
   let git = RepositoryHost::detect(&repo_path).git();
   let target_path = git.argument_path(path.trim());

   if target_path.is_empty() {
      bail!("Worktree path is required");
   }

   let branch = branch
      .map(|value| value.trim().to_string())
      .filter(|value| !value.is_empty());
   let mut args: Vec<String> = vec!["worktree".into(), "add".into()];

   if create_branch {
      let Some(branch_name) = branch.as_ref() else {
         bail!("Branch name is required when creating a new worktree branch");
      };
      args.push("-b".into());
      args.push(branch_name.clone());
   }

   args.push(target_path);

   if let Some(branch_name) = branch
      && !create_branch
   {
      args.push(branch_name);
   }

   git.args(&args).run("worktree add")?;

   Ok(())
}

pub fn git_remove_worktree(repo_path: String, path: String, force: bool) -> Result<(), String> {
   _git_remove_worktree(repo_path, path, force).into_string_error()
}

fn _git_remove_worktree(repo_path: String, path: String, force: bool) -> Result<()> {
   let git = RepositoryHost::detect(&repo_path).git();
   let mut args: Vec<String> = vec!["worktree".into(), "remove".into()];
   if force {
      args.push("--force".into());
   }
   args.push(git.argument_path(&path));

   git.args(&args).run("worktree remove")?;

   Ok(())
}

pub fn git_prune_worktrees(repo_path: String) -> Result<(), String> {
   _git_prune_worktrees(repo_path).into_string_error()
}

fn _git_prune_worktrees(repo_path: String) -> Result<()> {
   RepositoryHost::detect(&repo_path)
      .git()
      .args(["worktree", "prune"])
      .run("worktree prune")?;

   Ok(())
}

/// The same list as `git worktree list --porcelain`, read with libgit2: the main worktree first,
/// then the linked ones. `None` when libgit2 cannot read the repository; the CLI then decides.
fn worktrees_with_libgit2(repo_path: &Path) -> Option<Vec<GitWorktree>> {
   let opened = git2::Repository::open(repo_path).ok()?;
   let current_path = normalize_path(repo_path);
   // A linked worktree's repository lists nothing of its own; read the main one.
   let main = if opened.is_worktree() {
      let common = opened.commondir().to_path_buf();
      git2::Repository::open(&common).ok()?
   } else {
      opened
   };

   let mut worktrees = Vec::new();
   let (main_path, is_bare) = match main.workdir() {
      Some(workdir) => (normalize_path(workdir), false),
      None => (normalize_path(main.path()), true),
   };
   let mut main_entry = worktree_entry(&main, main_path, &current_path);
   main_entry.is_bare = is_bare;
   if is_bare {
      main_entry.branch = None;
      main_entry.is_detached = false;
   }
   worktrees.push(main_entry);

   for name in main.worktrees().ok()?.iter().flatten() {
      let Ok(worktree) = main.find_worktree(name) else {
         continue;
      };
      let path = normalize_path(worktree.path());
      let mut entry = match git2::Repository::open_from_worktree(&worktree) {
         Ok(repo) => worktree_entry(&repo, path, &current_path),
         Err(_) => GitWorktree {
            is_current: path == current_path,
            path,
            branch: None,
            head: String::new(),
            is_bare: false,
            is_detached: false,
            locked_reason: None,
            prunable_reason: None,
         },
      };
      if let Ok(git2::WorktreeLockStatus::Locked(reason)) = worktree.is_locked() {
         // As the porcelain parser: a lock without a reason reads as `None`.
         entry.locked_reason = reason.map(|reason| reason.trim().to_string()).filter(|reason| !reason.is_empty());
      }
      if worktree.validate().is_err() {
         entry.prunable_reason = Some("gitdir file points to non-existent location".to_string());
      }
      worktrees.push(entry);
   }
   Some(worktrees)
}

fn worktree_entry(repo: &git2::Repository, path: String, current_path: &str) -> GitWorktree {
   let head = repo.head().ok();
   let branch = head
      .as_ref()
      .filter(|head| head.is_branch())
      .and_then(|head| head.shorthand().map(str::to_string))
      .or_else(|| {
         // An unborn branch has no HEAD commit yet but is still on a branch.
         let head_file = fs::read_to_string(repo.path().join("HEAD")).ok()?;
         head_file
            .trim()
            .strip_prefix("ref: refs/heads/")
            .map(str::to_string)
      });
   let oid = head
      .as_ref()
      .and_then(|head| head.target())
      .map(|oid| oid.to_string())
      .unwrap_or_default();
   GitWorktree {
      is_current: path == current_path,
      is_detached: branch.is_none(),
      path,
      branch,
      head: oid,
      is_bare: false,
      locked_reason: None,
      prunable_reason: None,
   }
}

fn normalize_path(path: &Path) -> String {
   fs::canonicalize(path)
      .unwrap_or_else(|_| path.to_path_buf())
      .to_string_lossy()
      .to_string()
}

fn parse_optional_reason(value: &str) -> Option<String> {
   let reason = value.trim();
   if reason.is_empty() {
      None
   } else {
      Some(reason.to_string())
   }
}

#[cfg(test)]
mod tests {
   use super::*;

   /// The libgit2 listing matches `git worktree list --porcelain`.
   #[test]
   fn libgit2_worktree_list_matches_the_git_cli() {
      let dir = tempfile::tempdir().unwrap();
      let main = dir.path().join("main");
      std::fs::create_dir_all(&main).unwrap();
      let git = |cwd: &Path, args: &[&str]| {
         let output = std::process::Command::new("git").args(args).current_dir(cwd).output().unwrap();
         assert!(output.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&output.stderr));
      };
      git(&main, &["init", "-q", "-b", "main"]);
      git(&main, &["config", "user.name", "Test"]);
      git(&main, &["config", "user.email", "test@example.com"]);
      std::fs::write(main.join("a.txt"), "one\n").unwrap();
      git(&main, &["add", "."]);
      git(&main, &["commit", "-q", "-m", "init"]);
      let linked = dir.path().join("linked");
      git(&main, &["worktree", "add", "-q", "-b", "feature", linked.to_str().unwrap()]);
      let detached = dir.path().join("detached");
      git(&main, &["worktree", "add", "-q", "--detach", detached.to_str().unwrap()]);
      git(&main, &["worktree", "lock", "--reason", "on a usb disk", detached.to_str().unwrap()]);

      for from in [&main, &linked] {
         let ours = worktrees_with_libgit2(from).expect("libgit2 reads the worktrees");
         // The CLI path, as it ran before this change.
         let host = RepositoryHost::detect(&from.to_string_lossy());
         let output = host.git().args(["worktree", "list", "--porcelain"]).run("worktree list").unwrap();
         let cli_paths: Vec<String> = String::from_utf8_lossy(&output.stdout)
            .lines()
            .filter_map(|line| line.strip_prefix("worktree "))
            .map(|path| normalize_path(Path::new(path)))
            .collect();
         let our_paths: Vec<String> = ours.iter().map(|worktree| worktree.path.clone()).collect();
         let mut sorted_cli = cli_paths.clone();
         sorted_cli.sort();
         let mut sorted_ours = our_paths.clone();
         sorted_ours.sort();
         assert_eq!(sorted_ours, sorted_cli);
         assert_eq!(ours[0].path, cli_paths[0], "the main worktree comes first");

         let by_path = |path: &Path| ours.iter().find(|worktree| worktree.path == normalize_path(path)).unwrap();
         assert_eq!(by_path(&main).branch.as_deref(), Some("main"));
         assert_eq!(by_path(&linked).branch.as_deref(), Some("feature"));
         assert!(by_path(&detached).is_detached);
         assert_eq!(by_path(&detached).locked_reason.as_deref(), Some("on a usb disk"));
         assert_eq!(ours.iter().filter(|worktree| worktree.is_current).count(), 1);
         assert!(by_path(from).is_current);
      }
   }
}
