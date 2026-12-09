//! A project's home (`project-dashboard-view.tsx`), the project's tab: its name, branch and
//! uncommitted lines, what is worth starting a session on, the sessions in progress right now,
//! and -- beside them -- the pull requests and worktrees the project has open. Not every session
//! it has ever had: that list is the sidebar's, and the home is for what changed while you were
//! away.

use ui::TooltipExt as _;
use ui::WithScrollbar;
use std::{collections::HashMap, path::PathBuf};

use agent_ui::project_suggestions::{self, ProjectState};
use ui::scale::px;
use gpui::{AnyElement, Context, Global, IntoElement, ParentElement, Styled, Window, div, prelude::*,};
use theme::ActiveTheme;
use ui::{Button, ButtonVariant, EmptyState, IconName, SidebarListItem, typography};
use workspace::{ProjectId, SessionStatus, now_ms};

use crate::Workbench;

/// How long a project's Git state is shown before it is read again, in milliseconds.
const STATE_TTL_MS: u64 = 10_000;

/// Each project's Git state as last read, by folder, and whether a read is under way.
#[derive(Default)]
struct DashboardStates(HashMap<String, (Option<u64>, Option<ProjectState>)>);

impl Global for DashboardStates {}

/// How long a project's open issues are shown before they are asked for again, in milliseconds.
const ISSUES_TTL_MS: u64 = 60_000;

/// Each project's open issues as last fetched, by folder, with when they were asked for.
#[derive(Default)]
struct DashboardIssues(HashMap<String, (u64, Vec<(u64, String, String, String)>)>);

impl Global for DashboardIssues {}

/// Sessions in progress listed before the rest are left out.
const DASHBOARD_SESSIONS: usize = 8;

/// Pull requests listed before the rest are left out. The heading counts every one that is
/// open, not the rows under it: a heading that counted its own rows said "5" to a project with
/// seven pull requests open, which is the one thing a count must never do.
const SHOWN_PULL_REQUESTS: usize = 8;

/// Each project's open pull requests as last fetched (`None` when the request failed), by folder,
/// with when they were asked for.
#[derive(Default)]
struct DashboardPullRequests(HashMap<String, (u64, Option<Vec<github_panel::quick_open::ProjectPullRequest>>)>);

impl Global for DashboardPullRequests {}

/// Commits listed under Recent, and how long they are kept before being read again.
const SHOWN_COMMITS: usize = 6;
const COMMITS_TTL_MS: u64 = 30_000;

/// Each project's newest commits as last read, by folder, with when they were read.
#[derive(Default)]
struct DashboardCommits(HashMap<String, (u64, Vec<DashboardCommit>)>);

impl Global for DashboardCommits {}

/// One commit on the project's branch, as the home lists it.
#[derive(Clone, Debug, PartialEq)]
struct DashboardCommit {
    hash: String,
    summary: String,
    author: String,
    date: String,
}

/// The newest commits of `path`, for [`DashboardCommits`].
fn read_commits(path: PathBuf) -> Vec<DashboardCommit> {
    let Some(repository) = git_panel::discover_repository(&path) else { return Vec::new() };
    repository
        .log(0, SHOWN_COMMITS)
        .unwrap_or_default()
        .into_iter()
        .map(|commit| DashboardCommit { hash: commit.hash, summary: commit.summary, author: commit.author, date: commit.date })
        .collect()
}

/// One of the project's other worktrees: its folder, branch and size on disk once measured.
#[derive(Clone, Debug, PartialEq)]
struct DashboardWorktree {
    path: String,
    branch: Option<String>,
    size: Option<u64>,
}

/// Each project's other worktrees as last read, by folder, with when they were read.
#[derive(Default)]
struct DashboardWorktrees(HashMap<String, (u64, Vec<DashboardWorktree>)>);

impl Global for DashboardWorktrees {}

/// The worktrees of `path` other than its own that still exist on disk, with their sizes.
fn read_worktrees(path: PathBuf) -> Vec<DashboardWorktree> {
    let Some(repository) = git_panel::discover_repository(&path) else { return Vec::new() };
    let Ok(worktrees) = repository.worktrees() else { return Vec::new() };
    worktrees
        .into_iter()
        // A prunable worktree's folder is gone; git only keeps its record, so it cannot be opened.
        .filter(|worktree| !worktree.is_current && !worktree.is_bare && !worktree.prunable)
        .map(|worktree| {
            let size = file_tree::local_fs().directory_size(std::path::Path::new(&worktree.path)).ok();
            DashboardWorktree { path: worktree.path, branch: worktree.branch, size }
        })
        .collect()
}

/// The branch, its distance from upstream and the uncommitted files and lines of `path`.
fn read_state(path: PathBuf) -> Option<ProjectState> {
    Some(state_of(&git_panel::discover_repository(&path)?.status().ok()?))
}

fn state_of(status: &git_panel::WorkingTree) -> ProjectState {
    let (additions, deletions) = status.stats.iter().fold((0, 0), |(additions, deletions), stat| (additions + stat.additions, deletions + stat.deletions));
    ProjectState { branch: status.branch.clone(), ahead: status.ahead, behind: status.behind, changed_files: status.files.len(), additions, deletions, issues: Vec::new() }
}


impl Workbench {
    pub(crate) fn render_project_dashboard(&self, id: &ProjectId, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let colors = cx.theme().colors.clone();
        let Some(project) = self.state.project(id).cloned() else {
            return div().flex().flex_1().justify_center().pt(px(72.)).child(EmptyState::new("Project").message("This project is not open.")).into_any_element();
        };
        let ai_enabled = cx.try_global::<settings::SettingsStore>().is_none_or(|_| settings::get(cx).core_features.ai_chat);
        let mut sessions: Vec<_> = self.state.sessions.iter().filter(|session| session.project.as_ref() == Some(id) && session.archived_at.is_none()).cloned().collect();
        sessions.sort_by(|a, b| b.last_activity_at.cmp(&a.last_activity_at));
        let working = sessions.iter().filter(|session| session.status == SessionStatus::Running).count();
        let attention = sessions.iter().filter(|session| session.status == SessionStatus::NeedsInput).count();
        let summary = [
            (working > 0).then(|| format!("{working} working")),
            (attention > 0).then(|| format!("{attention} need{} you", if attention == 1 { "s" } else { "" })),
        ]
        .into_iter()
        .flatten()
        .collect::<Vec<_>>()
        .join(" · ");
        let issues = self.project_issues(&project.path, cx);
        let state = self.project_state(&project.path, cx).map(|state| ProjectState { issues, ..state });
        let now = now_ms();
        // Only the sessions that are doing something. The whole list lives two inches to the
        // left, in the sidebar, where it is browsed and searched; repeating it here (with its
        // own "Show all (275)") made the project's home a second, worse copy of it. What the
        // home is for is what changed while you were away: an agent still running, and one
        // waiting on an answer.
        let row_context = self.session_row_context(now, cx);
        let in_progress: Vec<&workspace::Session> =
            sessions.iter().filter(|session| matches!(session.status, SessionStatus::Running | SessionStatus::NeedsInput)).collect();
        let active_count = in_progress.len();
        let active: Vec<AnyElement> = in_progress
            .into_iter()
            .take(DASHBOARD_SESSIONS)
            .map(|session| self.render_session_row_in(session, false, false, false, &row_context, cx))
            .collect();

        let suggestions: Vec<AnyElement> = state
            .as_ref()
            .map(project_suggestions::suggestions)
            .unwrap_or_default()
            .into_iter()
            .map(|suggestion| {
                let (project, prompt) = (project.id.clone(), suggestion.prompt.clone());
                let mut row = SidebarListItem::new(gpui::ElementId::Name(format!("suggestion-{}", suggestion.id).into()), suggestion.title).leading(ui::Icon::new(suggestion.icon).size(ui::IconSize::XSmall).when(suggestion.id.starts_with("issue-"), |icon| icon.color(colors.success)));
                if let Some(meta) = suggestion.meta {
                    row = row.trailing(div().text_size(typography::text_sm()).text_color(colors.subtle_foreground).child(meta));
                }
                row.on_click(cx.listener(move |this, _, window, cx| this.start_session_with_prompt(project.clone(), prompt.clone(), window, cx)))
                    .into_any_element()
            })
            .collect();
        let project_id = project.id.clone();
        let header = div()
            .flex()
            .items_center()
            .gap(px(12.))
            .child(
                div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .justify_center()
                    .size(px(36.))
                    .rounded(ui::metrics::radius_lg())
                    .bg(colors.accent)
                    .child(crate::project_icon::project_glyph(Some(&project.path), project.custom_icon.as_deref(), typography::text_lg(), colors.foreground)),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_w_0()
                    .gap(px(2.))
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .items_center()
                            .gap(px(8.))
                            .min_w_0()
                            .child(div().min_w_0().text_size(px(f32::from(typography::text_lg()) + 3.)).font_weight(typography::MEDIUM).truncate().child(project.name.clone()))
                            .when_some(state.clone().filter(|state| !state.branch.is_empty()), |row, state| {
                        let changes = (state.changed_files > 0).then(|| {
                            let files = format!("{} changed file{}", state.changed_files, if state.changed_files == 1 { "" } else { "s" });
                            let label: AnyElement = if state.additions > 0 || state.deletions > 0 {
                                div()
                                    .flex()
                                    .gap(px(4.))
                                    .child(div().text_color(colors.git_added).child(format!("+{}", state.additions)))
                                    .child(div().text_color(colors.git_deleted).child(format!("−{}", state.deletions)))
                                    .into_any_element()
                            } else {
                                div().child(files.clone()).into_any_element()
                            };
                            div()
                                .id("dashboard-changes")
                                .px(px(6.))
                                .rounded(ui::metrics::radius())
                                .hover(|style| style.bg(colors.accent))
                                .anchored_tooltip({ let text: gpui::SharedString = (format!("{files}, review the diff")).into(); move || ui::Tooltip::new(text.clone()) })
                                .on_click({
                                    let repo = PathBuf::from(&project.path);
                                    move |_, _, cx| git_diff::open_diff(cx, Some(&repo), &git_diff::DiffTarget::WorkingTree { scope: git_diff::Scope::All })
                                })
                                .child(label)
                        });
                        row.child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(4.))
                                .text_size(typography::text_sm())
                                .child(ui::Badge::new(project_suggestions::branch_label(&state)).icon(IconName::GitBranch))
                                .children(changes),
                        )
                    }),
                    )
                    .when(!summary.is_empty(), |column| {
                        column.child(div().text_size(typography::text_sm()).text_color(colors.subtle_foreground).truncate().child(summary))
                    }),
            )
            .when(ai_enabled, |header| {
                header.child(
                    Button::new("dashboard-new-session", "New Session")
                        .variant(ButtonVariant::Accent)
                        .leading_icon(IconName::Plus)
                        .on_click(cx.listener(move |this, _, _, cx| this.start_session(Some(project_id.clone()), cx))),
                )
            });
        let section = |title: &'static str, count: usize, rows: Vec<AnyElement>, colors: &theme::ThemeColors| {
            (!rows.is_empty()).then(|| {
                div()
                    .flex()
                    .flex_col()
                    .gap(px(2.))
                    .min_w_0()
                    .child(section_title(title, count, colors))
                    .child(div().flex().flex_col().gap(px(1.)).children(rows))
                    .into_any_element()
            })
        };
        let suggestions_count = suggestions.len();
        let suggestions_section = section("Start with", suggestions_count, suggestions, &colors);
        let sessions_section = section("In progress", active_count, active, &colors);
        let open_pull_requests = self.project_pull_requests(&project.path, cx);
        let pull_request_total = open_pull_requests.len();
        let pull_requests: Vec<AnyElement> = open_pull_requests
            .into_iter()
            .take(SHOWN_PULL_REQUESTS)
            .map(|pr| {
                let (number, title) = (pr.number, pr.title.clone());
                let trailing = format!("{}#{} · {}", if pr.draft { "Draft · " } else { "" }, pr.number, project_suggestions::compact_relative_date(&pr.updated_at, now));
                div()
                    .id(gpui::ElementId::Name(format!("dashboard-pr-tip-{}", pr.number).into()))
                    .anchored_tooltip({ let text: gpui::SharedString = (format!("{} — {} · {}", pr.title, pr.author, pr.head)).into(); move || ui::Tooltip::new(text.clone()) })
                    .child(
                        SidebarListItem::new(gpui::ElementId::Name(format!("dashboard-pr-{}", pr.number).into()), pr.title.clone())
                            .leading(ui::Icon::new(IconName::GitPullRequest).size(ui::IconSize::XSmall).color(if pr.draft { colors.muted_foreground } else { colors.success }))
                            .trailing(div().text_size(typography::text_sm()).text_color(colors.subtle_foreground).child(trailing))
                            .on_click(cx.listener(move |this, _, _, cx| this.update_state(cx, |state| state.open_resource("github-pr", &number.to_string(), &title)))),
                    )
                    .into_any_element()
            })
            .collect();
        let worktrees: Vec<AnyElement> = self
            .project_worktrees(&project.path, cx)
            .into_iter()
            .map(|worktree| {
                let name = std::path::Path::new(&worktree.path).file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_else(|| worktree.path.clone());
                let tooltip = match &worktree.branch {
                    Some(branch) => format!("{branch} · {}", worktree.path),
                    None => worktree.path.clone(),
                };
                let path = PathBuf::from(&worktree.path);
                div()
                    .id(gpui::ElementId::Name(format!("dashboard-worktree-tip-{}", worktree.path).into()))
                    .anchored_tooltip({ let text: gpui::SharedString = (tooltip).into(); move || ui::Tooltip::new(text.clone()) })
                    .child(
                        SidebarListItem::new(gpui::ElementId::Name(format!("dashboard-worktree-{}", worktree.path).into()), name)
                            .leading(ui::Icon::new(IconName::GitBranch).size(ui::IconSize::XSmall))
                            .when_some(worktree.size.filter(|size| *size > 0), |row, size| {
                                row.trailing(div().text_size(typography::text_sm()).text_color(colors.subtle_foreground).child(project_suggestions::format_file_size(size)))
                            })
                            .on_click(cx.listener(move |this, _, _, cx| this.open_project_path(path.clone(), cx))),
                    )
                    .into_any_element()
            })
            .collect();
        let commits: Vec<AnyElement> = self
            .project_commits(&project.path, cx)
            .into_iter()
            .map(|commit| {
                let repo = PathBuf::from(&project.path);
                let (hash, summary) = (commit.hash.clone(), commit.summary.clone());
                let short = commit.hash.chars().take(7).collect::<String>();
                div()
                    .id(gpui::ElementId::Name(format!("dashboard-commit-tip-{}", commit.hash).into()))
                    .anchored_tooltip({
                        let text: gpui::SharedString = format!("{} · {} · {}", commit.summary, commit.author, commit.date).into();
                        move || ui::Tooltip::new(text.clone())
                    })
                    .child(
                        SidebarListItem::new(gpui::ElementId::Name(format!("dashboard-commit-{}", commit.hash).into()), commit.summary.clone())
                            .leading(ui::Icon::new(IconName::GitCommit).size(ui::IconSize::XSmall))
                            .trailing(
                                div()
                                    .font_family(typography::MONO_FONT)
                                    .text_size(typography::text_sm())
                                    .text_color(colors.subtle_foreground)
                                    .child(short),
                            )
                            .on_click(move |_, _, cx| git_diff::open_commit(cx, Some(&repo), &hash, Some(&summary))),
                    )
                    .into_any_element()
            })
            .collect();
        let (worktree_count, commit_count) = (worktrees.len(), commits.len());
        // Two columns only when there is something to put in the second one; one column is read
        // at the width of one column, not stretched across the page with its times at the far
        // edge.
        let two_columns = pull_request_total + worktree_count + commit_count > 0;
        let pull_requests_section = section("Pull requests", pull_request_total, pull_requests, &colors);
        let worktrees_section = section("Worktrees", worktree_count, worktrees, &colors);
        let commits_section = section("Recent", commit_count, commits, &colors);
        div()
            .id("project-dashboard")
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .scrollbar(window, cx)
            .font_family(typography::ui_font())
            .text_size(typography::text_base())
            .text_color(colors.foreground)
            .child(
                div().w_full().flex().justify_center().px(px(24.)).py(px(20.)).child(
                    div()
                        .w_full()
                        .max_w(px(if two_columns { 1040. } else { 520. }))
                        .flex()
                        .flex_col()
                        .gap(px(18.))
                        .child(header)
                        .child(div().h(px(1.)).w_full().flex_none().bg(colors.divider))
                        // What to do next on one side, what the project has open on the other.
                        // Stacked, the four lists were one column of forty rows that all looked
                        // alike; side by side each is short enough to be read whole, and the
                        // page ends where the longer of the two does. Narrow (a sidebar and the
                        // secondary column open) they fall back into one column.
                        .child(
                            div()
                                .flex()
                                .flex_wrap()
                                .items_start()
                                .gap_x(px(32.))
                                .gap_y(px(24.))
                                .child(
                                    div()
                                        .flex()
                                        .flex_col()
                                        .flex_1()
                                        .min_w(px(360.))
                                        .max_w(px(520.))
                                        .gap(px(24.))
                                        .when(ai_enabled, |column| column.children(suggestions_section).children(sessions_section)),
                                )
                                .when(two_columns, |row| {
                                    row.child(
                                        div()
                                            .flex()
                                            .flex_col()
                                            .flex_1()
                                            .min_w(px(360.))
                                            .max_w(px(520.))
                                            .gap(px(24.))
                                            .children(pull_requests_section)
                                            .children(commits_section)
                                            .children(worktrees_section),
                                    )
                                }),
                        ),
                ),
            )
            .scrollbar(window, cx)
            .into_any_element()
    }

    /// The project's Git state, read again in the background once it is older than a few seconds.
    /// The project in front reads its hub's git store, which follows every change; others are
    /// read again after a while.
    fn project_state(&self, path: &str, cx: &mut Context<Self>) -> Option<ProjectState> {
        if let Some(store) = self.project_hub.as_ref().filter(|hub| hub.root == std::path::Path::new(path)).and_then(|hub| hub.git_store())
            && let Some(Ok(status)) = store.read(cx).status()
        {
            return Some(state_of(status));
        }
        let (loading, state) = cx.default_global::<DashboardStates>().0.get(path).cloned().unwrap_or_default();
        if loading.is_none_or(|at| now_ms().saturating_sub(at) > STATE_TTL_MS) {
            let key = path.to_string();
            cx.default_global::<DashboardStates>().0.insert(key.clone(), (Some(now_ms()), state.clone()));
            let folder = PathBuf::from(path);
            cx.spawn(async move |this, cx| {
                let read = cx.background_spawn(async move { read_state(folder) }).await;
                this.update(cx, |_, cx| {
                    let states = &mut cx.default_global::<DashboardStates>().0;
                    let at = states.get(&key).and_then(|(at, _)| *at);
                    let changed = states.get(&key).is_none_or(|(_, previous)| *previous != read);
                    states.insert(key, (at, read));
                    if changed {
                        cx.notify();
                    }
                })
                .ok();
            })
            .detach();
        }
        state
    }

    /// The project's open issues once GitHub is signed in, asked for again after a minute.
    fn project_issues(&self, path: &str, cx: &mut Context<Self>) -> Vec<(u64, String, String, String)> {
        let (at, issues) = cx.default_global::<DashboardIssues>().0.get(path).cloned().unwrap_or_default();
        if (at == 0 || now_ms().saturating_sub(at) > ISSUES_TTL_MS)
            && let Some(fetch) = github_panel::quick_open::open_issues(PathBuf::from(path), cx)
        {
            let key = path.to_string();
            cx.default_global::<DashboardIssues>().0.insert(key.clone(), (now_ms(), issues.clone()));
            cx.spawn(async move |this, cx| {
                let fetched = fetch.await;
                this.update(cx, |_, cx| {
                    let states = &mut cx.default_global::<DashboardIssues>().0;
                    let at = states.get(&key).map_or(0, |(at, _)| *at);
                    if states.get(&key).is_none_or(|(_, previous)| *previous != fetched) {
                        states.insert(key, (at, fetched));
                        cx.notify();
                    }
                })
                .ok();
            })
            .detach();
        }
        issues
    }

    /// The project's open pull requests, newest activity first, once GitHub is signed in; asked
    /// for again after a minute, none while the last request failed.
    fn project_pull_requests(&self, path: &str, cx: &mut Context<Self>) -> Vec<github_panel::quick_open::ProjectPullRequest> {
        let (at, list) = cx.default_global::<DashboardPullRequests>().0.get(path).cloned().unwrap_or_default();
        if (at == 0 || now_ms().saturating_sub(at) > ISSUES_TTL_MS)
            && let Some(fetch) = github_panel::quick_open::open_pull_requests(PathBuf::from(path), cx)
        {
            let key = path.to_string();
            cx.default_global::<DashboardPullRequests>().0.insert(key.clone(), (now_ms(), list.clone()));
            cx.spawn(async move |this, cx| {
                let fetched = fetch.await;
                this.update(cx, |_, cx| {
                    let lists = &mut cx.default_global::<DashboardPullRequests>().0;
                    let at = lists.get(&key).map_or(0, |(at, _)| *at);
                    if lists.get(&key).is_none_or(|(_, previous)| *previous != fetched) {
                        lists.insert(key, (at, fetched));
                        cx.notify();
                    }
                })
                .ok();
            })
            .detach();
        }
        let mut list = list.unwrap_or_default();
        list.sort_by(|left, right| right.updated_at.cmp(&left.updated_at));
        list
    }

    /// The project's other worktrees, read again in the background after a minute.
    fn project_worktrees(&self, path: &str, cx: &mut Context<Self>) -> Vec<DashboardWorktree> {
        let (at, list) = cx.default_global::<DashboardWorktrees>().0.get(path).cloned().unwrap_or_default();
        if at == 0 || now_ms().saturating_sub(at) > ISSUES_TTL_MS {
            let key = path.to_string();
            cx.default_global::<DashboardWorktrees>().0.insert(key.clone(), (now_ms(), list.clone()));
            let folder = PathBuf::from(path);
            cx.spawn(async move |this, cx| {
                let read = cx.background_spawn(async move { read_worktrees(folder) }).await;
                this.update(cx, |_, cx| {
                    let lists = &mut cx.default_global::<DashboardWorktrees>().0;
                    let at = lists.get(&key).map_or(0, |(at, _)| *at);
                    if lists.get(&key).is_none_or(|(_, previous)| *previous != read) {
                        lists.insert(key, (at, read));
                        cx.notify();
                    }
                })
                .ok();
            })
            .detach();
        }
        list
    }

    /// The project's newest commits, read again in the background every half minute. The home
    /// says what has happened in the project, and what has happened is mostly what was committed.
    fn project_commits(&self, path: &str, cx: &mut Context<Self>) -> Vec<DashboardCommit> {
        let (at, list) = cx.default_global::<DashboardCommits>().0.get(path).cloned().unwrap_or_default();
        if at == 0 || now_ms().saturating_sub(at) > COMMITS_TTL_MS {
            let key = path.to_string();
            cx.default_global::<DashboardCommits>().0.insert(key.clone(), (now_ms(), list.clone()));
            let folder = PathBuf::from(path);
            cx.spawn(async move |this, cx| {
                let read = cx.background_spawn(async move { read_commits(folder) }).await;
                this.update(cx, |_, cx| {
                    let lists = &mut cx.default_global::<DashboardCommits>().0;
                    let at = lists.get(&key).map_or(0, |(at, _)| *at);
                    if lists.get(&key).is_none_or(|(_, previous)| *previous != read) {
                        lists.insert(key, (at, read));
                        cx.notify();
                    }
                })
                .ok();
            })
            .detach();
        }
        list
    }

    /// Starts a session in the project with `prompt` (`startAgentWithPrompt`).
    fn start_session_with_prompt(&mut self, project: ProjectId, prompt: String, window: &mut Window, cx: &mut Context<Self>) {
        self.start_session(Some(project), cx);
        let Some(id) = self.state.focused_session().map(|session| session.id.clone()) else { return };
        if let Some(view) = self.ensure_session_view(&id, window, cx) {
            view.update(cx, |session, cx| session.send(prompt, cx));
        }
    }
}

/// A dashboard section's heading: the name, then how many rows are under it. Quiet and small --
/// four headings at the weight of the page title was most of why the page read as a wall.
fn section_title(title: &'static str, count: usize, colors: &theme::ThemeColors) -> impl IntoElement {
    div()
        .flex()
        .items_center()
        .gap(px(6.))
        .h(px(24.))
        .px(px(8.))
        .text_size(typography::text_caption())
        .child(div().font_weight(typography::MEDIUM).text_color(colors.subtle_foreground).child(title))
        .child(div().text_color(colors.muted_foreground).child(count.to_string()))
}
