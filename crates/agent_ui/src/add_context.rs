//! The composer's attachments and editor selections sent to the chat.

use std::path::PathBuf;

use gpui::{AppContext as _, ClickEvent, Context, PathPromptOptions, Window};
use ui::{IconName, MenuEntry, MenuItem};

use crate::{
    SessionView,
    session_view::AgentState,
    skills::Skill,
    codex::CodexSkill,
    context_refs::{self, ContextRef},
    mentions::Attachment,
};

#[derive(Clone)]
pub struct DraggedTab {
    pub owner: gpui::EntityId,
    pub group: u64,
    pub index: usize,
    pub item: workspace::TabItem,
    pub url: Option<String>,
}

impl DraggedTab {
    pub fn attachable(&self) -> bool {
        matches!(&self.item, workspace::TabItem::File { .. } | workspace::TabItem::Resource { .. })
    }
}

const ADD_CONTEXT_MENU: &str = "add-context";
const PULL_REQUESTS: &str = "Pull requests";
const ISSUES: &str = "Issues";

enum SkillChoice<'a> {
    Local(&'a Skill),
    Codex(&'a CodexSkill),
}

fn skill_choices<'a>(local: &'a [Skill], codex: &'a [CodexSkill]) -> Vec<SkillChoice<'a>> {
    let native_files: std::collections::HashSet<_> = codex.iter().map(|skill| std::path::Path::new(&skill.path)).collect();
    let mut choices = std::collections::BTreeMap::new();
    for skill in local {
        if skill.source.file().is_some_and(|file| native_files.contains(file)) {
            continue;
        }
        choices.insert(skill.command(), SkillChoice::Local(skill));
    }
    for skill in codex {
        let choice = choices.entry(crate::skills::command_name(&skill.name)).or_insert(SkillChoice::Codex(skill));
        if matches!(choice, SkillChoice::Codex(previous) if !previous.enabled && skill.enabled) {
            *choice = SkillChoice::Codex(skill);
        }
    }
    choices.into_values().collect()
}

impl SessionView {
    /// Attaches `reference`, read into text off the UI thread; attaching it again removes it.
    pub fn toggle_context(&mut self, reference: ContextRef, cx: &mut Context<Self>) {
        if let Some(index) = self.pending_context.iter().position(|pending| *pending == reference) {
            self.pending_context.remove(index);
            cx.notify();
            return;
        }
        let existing = self.attachments.iter().position(|attachment| matches!(attachment, Attachment::Context { reference: other, .. } if *other == reference));
        if let Some(index) = existing {
            self.remove_attachment(index, cx);
            return;
        }
        self.attach_context(reference, cx);
    }

    pub fn attach_context(&mut self, reference: ContextRef, cx: &mut Context<Self>) {
        let root = self.info.cwd.clone();
        let label = reference.label(root.as_deref());
        let content = match &reference {
            ContextRef::Problems if root.is_none() => Some(context_refs::format_problems(&context_refs::current_problems(&[], cx), None)),
            ContextRef::Selection { path, text, .. } => Some(context_refs::format_selection(path, text)),
            ContextRef::Quote { text, reply } => Some(context_refs::format_quote(text, reply)),
            ContextRef::Tab { path: None, .. } => Some(context_refs::resolve_tab(&reference, root.as_deref())),
            ContextRef::Problems | ContextRef::Folder(_) | ContextRef::GitDiff { .. } | ContextRef::Tab { .. } => None,
        };
        // Problems in files the project keeps from the AI stay out (`allowsPath`).
        let problems = if matches!(reference, ContextRef::Problems) && root.is_some() { context_refs::current_problems(root.as_slice(), cx) } else { Vec::new() };
        if let Some(content) = content {
            self.add_attachment(Attachment::Context { reference, label, content });
            self.watch_tab_attachments(cx);
            cx.notify();
            return;
        }
        let Some(repo) = root.clone().or_else(|| match &reference {
            ContextRef::Folder(path) | ContextRef::Tab { path: Some(path), .. } => Some(path.clone()),
            _ => None,
        }) else {
            self.input_notice = Some("Open a project to attach its Git changes".into());
            cx.notify();
            return;
        };
        let work = reference.clone();
        self.pending_context.push(reference.clone());
        cx.spawn(async move |this, cx| {
            let content = cx
                .background_spawn(async move {
                    let policy = ai_tools::context_policy(Some(&repo));
                    match (&work, policy) {
                        (ContextRef::Folder(_) | ContextRef::GitDiff { .. } | ContextRef::Problems, Err(error)) => error,
                        (ContextRef::Folder(path), Ok(policy)) => context_refs::resolve_folder_within(path, Some(&policy)),
                        (ContextRef::GitDiff { staged }, Ok(policy)) => context_refs::resolve_git_diff_within(&repo, *staged, Some(&policy)),
                        (ContextRef::Problems, Ok(policy)) => context_refs::format_problems_within(&problems, Some(&repo), Some(&policy)),
                        (ContextRef::Tab { .. }, _) => context_refs::resolve_tab(&work, Some(&repo)),
                        _ => String::new(),
                    }
                })
                .await;
            this.update(cx, |this, cx| {
                // Taken off again while it was read.
                let Some(index) = this.pending_context.iter().position(|pending| *pending == reference) else { return };
                this.pending_context.remove(index);
                this.add_attachment(Attachment::Context { reference, label, content });
                this.refresh_tab_attachments(cx);
                this.watch_tab_attachments(cx);
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    pub fn attach_tab_drop(&mut self, drag: &DraggedTab, cx: &mut Context<Self>) {
        let reference = match &drag.item {
            workspace::TabItem::File { path } => {
                let path = PathBuf::from(path);
                if crate::mentions::image_media_type(&path).is_some() {
                    self.attach_paths(vec![path], cx);
                    return;
                }
                let title = path.file_name().unwrap_or_default().to_string_lossy().into_owned();
                ContextRef::Tab { title, path: Some(path), kind: None, id: None }
            }
            workspace::TabItem::Resource { title, kind, id } => ContextRef::Tab {
                title: drag.url.clone().unwrap_or_else(|| title.clone()), path: None, kind: Some(kind.clone()), id: Some(id.clone()),
            },
            _ => return,
        };
        if !self.has_context(&reference) {
            self.attach_context(reference, cx);
        }
    }

    pub fn attach_dragged_resource(&mut self, resource: &ui::DraggedResource, cx: &mut Context<Self>) {
        if resource.kind == ui::WORKTREE_KIND {
            let reference = ContextRef::Folder(PathBuf::from(&resource.id));
            if !self.has_context(&reference) {
                self.attach_context(reference, cx);
            }
            return;
        }
        workbench_api::open_resource(cx, &resource.kind, &resource.id, &resource.title);
        let reference = ContextRef::Tab { title: resource.title.clone(), path: None, kind: Some(resource.kind.clone()), id: Some(resource.id.clone()) };
        if !self.attachments.iter().any(|attachment| matches!(attachment, Attachment::Context { reference: other, .. } if *other == reference)) {
            self.attach_context(reference, cx);
        }
    }

    /// Files and folders dragged from the file tree: images attach as images, files as files and
    /// folders as their tree with the small files in it.
    pub fn attach_dragged_entry(&mut self, entry: &file_tree::DraggedEntry, cx: &mut Context<Self>) {
        let (folders, files): (Vec<_>, Vec<_>) = entry.sources().map(|(path, is_dir)| (path.to_path_buf(), is_dir)).partition(|(_, is_dir)| *is_dir);
        for (path, _) in folders {
            let reference = ContextRef::Folder(path);
            if !self.has_context(&reference) {
                self.attach_context(reference, cx);
            }
        }
        self.attach_paths(files.into_iter().map(|(path, _)| path).collect(), cx);
    }

    /// `editor.addSelectionToChat`: lines of a file the editor selected go along with the next
    /// prompt.
    pub fn add_selection(&mut self, path: PathBuf, start_line: usize, end_line: usize, text: String, window: &mut Window, cx: &mut Context<Self>) {
        if text.trim().is_empty() {
            return;
        }
        self.attach_context(ContextRef::Selection { path, start_line, end_line, text }, cx);
        self.composer.update(cx, |composer, cx| composer.focus(window, cx));
    }

    fn has_context(&self, reference: &ContextRef) -> bool {
        self.pending_context.contains(reference) || self.attachments.iter().any(|attachment| matches!(attachment, Attachment::Context { reference: other, .. } if other == reference))
    }

    pub(crate) fn open_add_context_menu(&mut self, event: &ClickEvent, window: &mut Window, cx: &mut Context<Self>) {
        self.load_github_lists(cx);
        self.skills = None;
        self.load_skills(cx);
        self.load_codex_skills(false, cx);
        let entries = self.add_context_entries(cx);
        self.show_menu(ADD_CONTEXT_MENU, entries, event, window, cx);
    }

    pub(crate) fn refresh_open_context_menu(&self, cx: &mut Context<Self>) {
        let Some(open) = self.open_menu.as_ref().filter(|open| open.key.as_ref() == ADD_CONTEXT_MENU) else { return };
        let entries = self.add_context_entries(cx);
        open.menu.update(cx, |menu, cx| menu.refresh_entries(entries, cx));
    }

    /// Asks Codex for its own skills (`skills/list`), once a session, or again when `force`.
    /// Codex starts first when it has not (`startCodexComposer`); start and read get 15 s.
    fn load_codex_skills(&mut self, force: bool, cx: &mut Context<Self>) {
        if !crate::codex::is_codex(&self.info.agent) || self.loading_codex_skills.is_some() {
            return;
        }
        self.forget_stale_codex_catalog();
        if (self.codex_skills.is_some() && !force) || matches!(self.agent, AgentState::NotInstalled { .. }) {
            return;
        }
        let timeout = cx.background_executor().timer(crate::codex::CATALOG_TIMEOUT);
        self.loading_codex_skills = Some(cx.spawn(async move |this, cx| {
            use futures::FutureExt as _;
            let answer = {
                let read = async {
                    let (connection, _) = Self::agent_connection(&this, cx).await?;
                    connection.ext_request(crate::codex::SKILLS_METHOD, serde_json::json!({ "force": force })).await.map_err(|error| error.message)
                }
                .fuse();
                let timeout = timeout.fuse();
                futures::pin_mut!(read, timeout);
                futures::select! {
                    answer = read => answer,
                    _ = timeout => Err(crate::codex::CATALOG_TIMEOUT_MESSAGE.to_string()),
                }
            };
            this.update(cx, |this, cx| {
                this.loading_codex_skills = None;
                this.codex_skills = Some(answer.map(|value| crate::codex::normalize_skills(&value)));
                this.refresh_open_context_menu(cx);
                cx.notify();
            })
            .ok();
        }));
    }

    /// Puts `$name` at the composer's cursor, as Codex reads a skill.
    fn insert_codex_skill(&mut self, name: &str, cx: &mut Context<Self>) {
        self.composer.update(cx, |composer, cx| {
            let cursor = composer.cursor();
            let before = &composer.text()[..cursor];
            let space = if before.is_empty() || before.ends_with(char::is_whitespace) { "" } else { " " };
            composer.replace_range(cursor..cursor, &format!("{space}${name} "), cx);
        });
    }

    fn skills_item(&self, cx: &Context<Self>) -> MenuItem {
        let codex = self.codex_skills.as_ref().filter(|_| crate::codex::is_codex(&self.info.agent));
        let native = codex.and_then(|result| result.as_ref().ok()).map_or(&[][..], |(skills, _)| skills.as_slice());
        let local = self.skills.as_deref().map_or(&[][..], Vec::as_slice);
        let choices = skill_choices(local, native);
        let count = choices.len();
        let mut rows = Vec::new();
        for choice in choices {
            let view = cx.entity();
            let item = match choice {
                SkillChoice::Local(skill) => {
                    let source = skill.source.label();
                    let skill = skill.clone();
                    MenuItem::new(skill.title.clone())
                        .trailing_text(source)
                        .keywords(format!("{source} {}", skill.description))
                        .on_select(move |_, cx| view.update(cx, |this, cx| this.attach_skill(&skill, cx)))
                }
                SkillChoice::Codex(skill) => {
                    let source = if skill.scope.is_empty() { "Codex".into() } else { format!("Codex · {}", skill.scope) };
                    let name = skill.name.clone();
                    MenuItem::new(name.clone())
                        .keywords(format!("{source} {}", skill.description))
                        .trailing_text(source)
                        .disabled(!skill.enabled)
                        .on_select(move |_, cx| view.update(cx, |this, cx| this.insert_codex_skill(&name, cx)))
                }
            };
            rows.push(MenuEntry::Item(item));
        }
        let error = match codex {
            Some(Err(error)) => Some(error.clone()),
            Some(Ok((_, errors))) if !errors.is_empty() => Some(errors.join("\n")),
            _ => None,
        };
        if self.loading_skills.is_some() || self.loading_codex_skills.is_some() {
            rows.push(MenuItem::new("Loading skills…").disabled(true).into());
        } else if let Some(error) = error {
            let view = cx.entity();
            rows.push(MenuItem::new("Retry loading Codex skills").icon(IconName::ArrowClockwise).tooltip(error)
                .on_select(move |_, cx| view.update(cx, |this, cx| this.load_codex_skills(true, cx))).into());
        } else {
            if rows.is_empty() {
                rows.push(MenuItem::new("No skills available").disabled(true).into());
            }
            if codex.is_some() {
                let view = cx.entity();
                rows.push(MenuEntry::Separator);
                rows.push(MenuItem::new("Refresh skills").icon(IconName::ArrowClockwise).hidden_while_searching()
                    .on_select(move |_, cx| view.update(cx, |this, cx| {
                        this.skills = None;
                        this.load_skills(cx);
                        this.load_codex_skills(true, cx);
                    })).into());
            }
        }
        let mut item = MenuItem::new("Skills").icon(IconName::BookOpen).searchable_submenu("Search skills…", "No matching skills").submenu(rows);
        if count > 0 {
            item = item.trailing_text(count.to_string());
        }
        item
    }

    fn add_context_entries(&self, cx: &Context<Self>) -> Vec<MenuEntry> {
        let view = cx.entity();
        let pick_paths = |directories: bool, prompt: Option<&'static str>, view: gpui::Entity<Self>| {
            move |_: &mut Window, cx: &mut gpui::App| {
                let paths = cx.prompt_for_paths(PathPromptOptions {
                    files: !directories,
                    directories,
                    multiple: !directories,
                    prompt: prompt.map(Into::into),
                });
                let view = view.clone();
                cx.spawn(async move |cx| {
                    let Ok(Ok(Some(paths))) = paths.await else { return };
                    view.update(cx, |view, cx| {
                        if directories {
                            // A folder goes in as context, not as a file: `attach_paths` keeps
                            // only files, so a folder picked here would have gone in silently.
                            for path in paths {
                                view.toggle_context(ContextRef::Folder(path), cx);
                            }
                        } else {
                            view.attach_paths(paths, cx);
                        }
                    });
                })
                .detach();
            }
        };
        let mut entries = vec![
            MenuEntry::Item(MenuItem::new("Attach files…").icon(IconName::Paperclip).on_select(pick_paths(false, None, view.clone()))),
            MenuEntry::Item(MenuItem::new("Add folder…").icon(IconName::FolderPlus).on_select(pick_paths(true, Some("Add"), view.clone()))),
        ];

        entries.push(self.skills_item(cx).into());
        entries.push(MenuEntry::Separator);
        let mut section = |label: &'static str, icon: IconName, placeholder: &'static str, empty: &'static str, rows: Vec<MenuEntry>| {
            let mut item = MenuItem::new(label).icon(icon).disabled(rows.is_empty());
            if !rows.is_empty() {
                item = item.trailing_text(rows.len().to_string()).searchable_submenu(placeholder, empty).submenu(rows);
            }
            entries.push(MenuEntry::Item(item));
        };

        let github_item = |kind: &str, number: u64, title: &str| ContextRef::Tab { title: title.to_string(), path: None, kind: Some(kind.to_string()), id: Some(number.to_string()) };
        let pull_rows: Vec<MenuEntry> = self
            .github_prs
            .iter()
            .flatten()
            .map(|pr| {
                let number = pr.number.max(0) as u64;
                let reference = github_item("github-pr", number, &pr.title);
                match self.reference_item(format!("#{number} {}", pr.title), IconName::GitPullRequest, reference, &view) {
                    MenuEntry::Item(item) => MenuEntry::Item(item.keywords(format!("{} {}", pr.author, pr.head))),
                    other => other,
                }
            })
            .collect();
        section(PULL_REQUESTS, IconName::GitPullRequest, "Search pull requests...", "No matching pull requests", pull_rows);

        let issue_rows: Vec<MenuEntry> = self
            .github_issues
            .iter()
            .flatten()
            .map(|(number, title, _, _)| {
                let reference = github_item("github-issue", *number, title);
                self.reference_item(format!("#{number} {title}"), IconName::CircleDot, reference, &view)
            })
            .collect();
        section(ISSUES, IconName::CircleDot, "Search issues...", "No matching issues", issue_rows);

        entries
    }

    /// The project's open issues and pull requests, read once per session when GitHub is
    /// signed in; the open Add context menu shows them when they arrive.
    fn load_github_lists(&mut self, cx: &mut Context<Self>) {
        if self.loading_github.is_some() || self.github_prs.is_some() || self.github_issues.is_some() {
            return;
        }
        let Some(root) = self.info.cwd.clone() else { return };
        let issues = github_panel::quick_open::open_issues(root.clone(), cx);
        let prs = github_panel::quick_open::open_pull_requests(root, cx);
        if issues.is_none() && prs.is_none() {
            return;
        }
        self.loading_github = Some(cx.spawn(async move |this, cx| {
            let issues = match issues {
                Some(task) => Some(task.await),
                None => None,
            };
            let prs = match prs {
                Some(task) => task.await,
                None => None,
            };
            this.update(cx, |this, cx| {
                this.github_issues = Some(issues.unwrap_or_default());
                this.github_prs = Some(prs.unwrap_or_default());
                this.refresh_open_context_menu(cx);
            })
            .ok();
        }));
    }

    fn reference_item(&self, label: String, icon: IconName, reference: ContextRef, view: &gpui::Entity<Self>) -> MenuEntry {
        let checked = self.has_context(&reference);
        let view = view.clone();
        MenuEntry::Item(MenuItem::new(label).icon(icon).checked(checked).keep_open().on_select(move |_, cx| {
            view.update(cx, |view, cx| view.toggle_context(reference.clone(), cx));
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::skills::SkillSource;

    #[test]
    fn shared_files_use_codex_and_saved_commands_keep_their_priority() {
        let file = "/skills/shared/SKILL.md";
        let local = [
            Skill { id: "a".into(), title: "Local title".into(), description: String::new(), content: "a".into(), source: SkillSource::User(file.into()) },
            Skill { id: "b".into(), title: "My skill".into(), description: String::new(), content: "b".into(), source: SkillSource::Settings },
        ];
        let native = |name: &str, path: &str, enabled| CodexSkill {
            name: name.into(), path: path.into(), enabled, scope: "user".into(), description: String::new(),
        };
        let codex = [native("shared", file, true), native("my-skill", "", true), native("review", "", false), native("review", "", true)];
        let choices = skill_choices(&local, &codex);
        assert!(matches!(choices.as_slice(), [SkillChoice::Local(saved), SkillChoice::Codex(review), SkillChoice::Codex(shared)]
            if saved.id == "b" && review.enabled && shared.path == file));
        assert_eq!(skill_choices(&local, &[]).len(), 2);
    }
}
