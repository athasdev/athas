//! The bodies of the GitHub footer's lists, as the secondary column draws them.
//!
//! Releases and deployments opened the Command surface -- a palette over the whole window for a
//! list that belongs beside the sidebar that opened it. They are panels in the secondary column
//! now, the shape Source Control's History and the session footer's Usage take: the workbench
//! builds the shell (title, actions, hairline) and asks here for what goes in it.

use chrono::Utc;
use gpui::{AnyElement, ClickEvent, Context, IntoElement, ParentElement, SharedString, Styled, div};
use theme::ActiveTheme;
use ui::{Button, ButtonSize, ButtonVariant, EmptyState, Icon, IconName, IconSize, SidebarListItem};

use crate::gh::{IssueListItem, PullRequest};
use crate::model::{IssueFilter, PrFilter};
use crate::{GitHubPanel, Section, delivery_view, model};

/// What the secondary column needs to draw one of these lists.
pub struct SectionBody {
    /// The buttons beside the page's search: the section's create button.
    pub actions: Vec<AnyElement>,
    /// The chips that narrow the list by state.
    pub filters: Option<AnyElement>,
    pub rows: Vec<AnyElement>,
    /// What shows in place of the rows when there are none.
    pub empty: EmptyState,
}

impl GitHubPanel {
    /// One list, narrowed to the rows that contain `query`.
    pub fn section_body(&mut self, section: Section, query: &str, cx: &mut Context<Self>) -> SectionBody {
        let query = query.trim();
        let mut body = match section {
            Section::PullRequests => self.pulls_body(query, cx),
            Section::Issues => self.issues_body(query, cx),
            Section::Actions => self.runs_body(query, cx),
            Section::Deployments => self.deployments_body(query, cx),
            Section::Releases => self.releases_body(query, cx),
        };
        if !query.is_empty() && body.rows.is_empty() && self.section_count(section) > 0 {
            body.empty = EmptyState::new(format!("No matching {}", section.noun())).icon(IconName::Search).message("Try another search or filter.");
        }
        if self.repository().is_some() {
            body.actions = self.create_button(section, cx).into_iter().collect();
        }
        body
    }

    /// The section's create button, which opens its form in the centre.
    fn create_button(&self, section: Section, cx: &mut Context<Self>) -> Option<AnyElement> {
        let (label, kind, id) = match section {
            Section::PullRequests => ("New pull request", "github-new", "pull-request"),
            Section::Issues => ("New issue", "github-new", "issue"),
            Section::Actions => ("Run workflow", "github-new", "action"),
            Section::Releases => ("New release", "github-release", "new"),
            Section::Deployments => return None,
        };
        Some(
            Button::new(SharedString::from(format!("github-page-create-{}", section.id())), label)
                .leading_icon(IconName::Plus)
                .size(ButtonSize::Small)
                .variant(ButtonVariant::Outline)
                .on_click(cx.listener(move |_, _, _, cx| cx.emit(crate::GitHubEvent::OpenResource { kind: kind.into(), id: id.into(), title: label.into() })))
                .into_any_element(),
        )
    }

    /// "Load more" under a paged list (releases, deployments) that has more to give.
    fn more_row(&self, section: Section, cx: &mut Context<Self>) -> Option<AnyElement> {
        let (list_loading, exhausted, len) = match section {
            Section::Releases => (self.releases.loading, self.releases_exhausted, self.releases.len()),
            Section::Deployments => (self.deployments.loading, self.deployments_exhausted, self.deployments.len()),
            _ => return None,
        };
        if exhausted || len == 0 || len % crate::RELEASE_PAGE != 0 {
            return None;
        }
        Some(
            SidebarListItem::new(SharedString::from(format!("github-page-more-{}", section.id())), if list_loading { "Loading…" } else { "Load more" })
                .in_content()
                .leading(Icon::new(IconName::ArrowDown).size(IconSize::XSmall).color(cx.theme().colors.subtle_foreground))
                .on_click(cx.listener(move |panel, _: &ClickEvent, _, cx| panel.load_more(section, cx)))
                .into_any_element(),
        )
    }

    fn pulls_body(&mut self, query: &str, cx: &mut Context<Self>) -> SectionBody {
        let colors = cx.theme().colors.clone();
        let current = self.pr_filter;
        let filters = self.section_filters(PrFilter::ALL.into_iter().map(|filter| (filter.label(), filter == current)).collect(), cx, |panel, index, cx| {
            if let Some(filter) = PrFilter::ALL.get(index).copied() {
                panel.set_pr_filter(filter, cx);
            }
        });
        let items = self.pulls.items.clone().unwrap_or_default();
        let matching: Vec<&PullRequest> = items.iter().filter(|pr| model::pr_matches(pr, query)).collect();
        let rows = matching.into_iter().map(|pr| self.pr_row(pr, true, &colors, cx)).collect();
        SectionBody { actions: Vec::new(), filters: Some(filters), rows, empty: self.empty_state("pull requests", IconName::GitPullRequest, &self.pulls) }
    }

    fn issues_body(&mut self, query: &str, cx: &mut Context<Self>) -> SectionBody {
        let colors = cx.theme().colors.clone();
        let current = self.issue_filter;
        let filters = self.section_filters(IssueFilter::ALL.into_iter().map(|filter| (filter.label(), filter == current)).collect(), cx, |panel, index, cx| {
            if let Some(filter) = IssueFilter::ALL.get(index).copied() {
                panel.set_issue_filter(filter, cx);
            }
        });
        let items = self.issues.items.clone().unwrap_or_default();
        let matching: Vec<&IssueListItem> = items.iter().filter(|issue| model::issue_matches(issue, query)).collect();
        let rows = matching.into_iter().map(|issue| self.issue_row(issue, true, &colors, cx)).collect();
        SectionBody { actions: Vec::new(), filters: Some(filters), rows, empty: self.empty_state("issues", IconName::ChatBubbleText, &self.issues) }
    }

    /// Why a list is empty, in the words the reader needs: not a repository, not signed in, still
    /// loading, GitHub's own error, or genuinely nothing.
    fn empty_state<T: Clone>(&self, what: &str, icon: IconName, list: &crate::List<T>) -> EmptyState {
        let (title, detail): (String, Option<String>) = match (self.repo_path(), self.auth.token()) {
            (None, _) => ("No GitHub repository".into(), Some("This folder is not a GitHub repository.".into())),
            (_, None) => ("Not signed in".into(), Some(format!("Sign in to GitHub to see its {what}."))),
            _ => match (&list.items, &list.error, list.loading) {
                (_, Some(error), _) => (format!("Could not load the {what}"), Some(error.to_string())),
                (_, _, true) => (format!("Loading {what}…"), None),
                (None, ..) => (format!("No {what} loaded yet"), None),
                _ => (format!("No {what}"), Some(format!("This repository has no {what}."))),
            },
        };
        let state = EmptyState::new(title).icon(if list.error.is_some() { IconName::WarningCircle } else { icon });
        match detail {
            Some(detail) => state.message(detail),
            None => state,
        }
    }

    /// The chips that narrow a list by state.
    fn section_filters(&self, labels: Vec<(&'static str, bool)>, cx: &mut Context<Self>, set: fn(&mut GitHubPanel, usize, &mut Context<GitHubPanel>)) -> AnyElement {
        let colors = cx.theme().colors.clone();
        div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap(ui::metrics::space_xs())
            .text_color(colors.subtle_foreground)
            .children(labels.into_iter().enumerate().map(|(index, (label, current))| {
                Button::new(SharedString::from(format!("github-filter-{label}")), label)
                    .size(ButtonSize::Small)
                    .variant(ButtonVariant::Ghost)
                    .active(current)
                    .filled_when_active()
                    .on_click(cx.listener(move |panel, _: &ClickEvent, _, cx| set(panel, index, cx)))
                    .into_any_element()
            }))
            .into_any_element()
    }

    /// The workflow runs, newest first, with the run's state for a leading icon and its branch
    /// beside its title.
    fn runs_body(&mut self, query: &str, cx: &mut Context<Self>) -> SectionBody {
        let now = Utc::now();
        let colors = cx.theme().colors.clone();
        let current = self.run_filter;
        let filters = self.section_filters(
            model::RunFilter::ALL.into_iter().map(|filter| (filter.label(), filter == current)).collect(),
            cx,
            |panel, index, cx| {
                if let Some(filter) = model::RunFilter::ALL.get(index).copied() {
                    panel.set_run_filter(filter, cx);
                }
            },
        );
        let runs = self.runs.items.clone().unwrap_or_default();
        let mut matching: Vec<_> = runs.iter().filter(|run| current.matches(run) && model::run_matches(run, query)).collect();
        matching.sort_by_key(|run| std::cmp::Reverse(run.created_at.as_deref().or(run.updated_at.as_deref()).and_then(model::parse_time)));
        let rows = matching
            .into_iter()
            .map(|run| {
                let id = run.database_id;
                let title = model::list_run_title(run);
                let state = model::run_state(run.status.as_deref(), run.conclusion.as_deref());
                let when = run.updated_at.clone().or_else(|| run.created_at.clone()).unwrap_or_default();
                let branch = run.head_branch.clone().unwrap_or_default();
                let open = title.clone();
                let busy = self.busy_runs.contains(&id);
                let leading = if busy {
                    Icon::new(IconName::ArrowsClockwise).size(IconSize::XSmall).color(colors.primary)
                } else {
                    crate::widgets::run_status_icon(&state, IconSize::XSmall, &colors)
                };
                SidebarListItem::new(SharedString::from(format!("github-run-{id}")), title)
                    .in_content()
                    .leading(leading)
                    .detail(if branch.is_empty() { state.label.to_string() } else { format!("{branch} · {}", state.label) })
                    .trailing(if when.is_empty() { String::new() } else { model::sidebar_time(&when, now) })
                    .on_click(cx.listener(move |panel, _: &ClickEvent, _, cx| panel.open(Section::Actions, "github-run", id, open.clone(), cx)))
                    .into_any_element()
            })
            .collect();
        SectionBody {
            actions: Vec::new(),
            filters: Some(filters),
            rows,
            empty: self.empty_state("workflow runs", IconName::Bolt, &self.runs),
        }
    }

    fn releases_body(&mut self, query: &str, cx: &mut Context<Self>) -> SectionBody {
        let now = Utc::now();
        let colors = cx.theme().colors.clone();
        let current = self.release_filter;
        let filters = self.section_filters(
            model::ReleaseFilter::ALL.into_iter().map(|filter| (filter.label(), filter == current)).collect(),
            cx,
            |panel, index, cx| {
                if let Some(filter) = model::ReleaseFilter::ALL.get(index).copied() {
                    panel.set_release_filter(filter, cx);
                }
            },
        );
        let releases = self.releases.items.clone().unwrap_or_default();
        let mut rows: Vec<AnyElement> = releases
            .iter()
            .filter(|release| model::release_matches(release, current, query))
            .map(|release| {
                let (id, title) = (release.id, delivery_view::release_title(release));
                let (label, _) = delivery_view::release_status(release);
                let when = release.published_at.clone().unwrap_or_else(|| release.created_at.clone());
                let open = title.clone();
                SidebarListItem::new(SharedString::from(format!("github-release-{id}")), title)
                    .in_content()
                    .leading(
                        Icon::new(if release.draft { IconName::PencilLine } else { IconName::Tag })
                            .size(IconSize::XSmall)
                            .color(colors.subtle_foreground),
                    )
                    .detail(format!("{} · {label}", release.tag_name))
                    .trailing(model::sidebar_time(&when, now))
                    .on_click(cx.listener(move |panel, _: &ClickEvent, _, cx| {
                        panel.open(Section::Releases, "github-release", id, open.clone(), cx)
                    }))
                    .into_any_element()
            })
            .collect();
        rows.extend(self.more_row(Section::Releases, cx));
        SectionBody {
            actions: Vec::new(),
            filters: Some(filters),
            rows,
            empty: self.empty_state("releases", IconName::Tag, &self.releases),
        }
    }

    fn deployments_body(&mut self, query: &str, cx: &mut Context<Self>) -> SectionBody {
        let now = Utc::now();
        let colors = cx.theme().colors.clone();
        let current = self.deployment_filter;
        let filters = self.section_filters(
            model::DeploymentFilter::ALL.into_iter().map(|filter| (filter.label(), filter == current)).collect(),
            cx,
            |panel, index, cx| {
                if let Some(filter) = model::DeploymentFilter::ALL.get(index).copied() {
                    panel.set_deployment_filter(filter, cx);
                }
            },
        );
        let deployments = self.deployments.items.clone().unwrap_or_default();
        let mut rows: Vec<AnyElement> = deployments
            .iter()
            .filter(|deployment| {
                let (_, _, state) = delivery_view::deployment_state(deployment);
                model::deployment_matches(deployment, current, state, query)
            })
            .map(|deployment| {
                let (label, _, _) = delivery_view::deployment_state(deployment);
                let id = deployment.id;
                let title = deployment.git_ref.clone();
                let open = format!("{} · {}", deployment.environment, deployment.git_ref);
                SidebarListItem::new(SharedString::from(format!("github-deployment-{id}")), title)
                    .in_content()
                    .leading(Icon::new(IconName::Rocket).size(IconSize::XSmall).color(colors.subtle_foreground))
                    .detail(format!("{} · {label}", deployment.environment))
                    .trailing(model::sidebar_time(&deployment.created_at, now))
                    .on_click(cx.listener(move |panel, _: &ClickEvent, _, cx| {
                        panel.open(Section::Deployments, "github-deployment", id, open.clone(), cx)
                    }))
                    .into_any_element()
            })
            .collect();
        rows.extend(self.more_row(Section::Deployments, cx));
        SectionBody {
            actions: Vec::new(),
            filters: Some(filters),
            rows,
            empty: self.empty_state("deployments", IconName::Rocket, &self.deployments),
        }
    }
}
