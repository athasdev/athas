//! The bodies of the Source Control footer's lists, as the secondary column draws them.
//!
//! History, stashes, remotes and tags used to open the Command surface — a palette over the
//! whole window for a list that belongs beside the sidebar. They are panels in the secondary
//! column now, the shape Usage, Accounts and Archived take, so the workbench builds the shell
//! (title, actions, hairline) and asks here for what goes in it.
//!
//! A row shows the item and, on hover, the one or two actions worth reaching for without
//! thinking. Clicking it opens that item's own surface, which still holds every action it had.

use gpui::{InteractiveElement, StatefulInteractiveElement, AnyElement, Context, IntoElement, ParentElement, SharedString, Styled, div};
use theme::ActiveTheme;
use ui::scale::px;
use ui::{Button, ButtonSize, ButtonVariant, EmptyState, Icon, IconName, IconSize, SidebarListItem};

use crate::{DraftKind, GitPanel, GitSection, StashAction, model, view};

/// What the secondary column needs to draw one of these lists.
pub struct SectionBody {
    /// The buttons beside the page's search.
    pub actions: Vec<AnyElement>,
    /// The form a "New tag" or "Add remote" opened, over the rows.
    pub draft: Option<AnyElement>,
    pub rows: Vec<AnyElement>,
    /// What shows in place of the rows when there are none.
    pub empty: EmptyState,
    /// How many items the list holds before the search narrows it.
    pub count: usize,
}

fn matches(query: &str, fields: &[&str]) -> bool {
    query.is_empty() || fields.iter().any(|field| field.to_lowercase().contains(query))
}

fn no_matches(what: &str, icon: IconName) -> EmptyState {
    EmptyState::new(format!("No matching {what}")).icon(icon).message("Try another search.")
}

impl GitPanel {
    /// One list, narrowed to the rows that contain `query` (any case).
    pub fn section_body(&self, section: GitSection, query: &str, cx: &mut Context<Self>) -> SectionBody {
        let query = query.trim().to_lowercase();
        match section {
            GitSection::History => self.history_body(&query, true, cx),
            GitSection::Stashes => self.stashes_body(&query, cx),
            GitSection::Remotes => self.remotes_body(&query, cx),
            GitSection::Tags => self.tags_body(&query, cx),
        }
    }

    /// How many items each list holds, for the page's tabs.
    pub fn list_count(&self, section: GitSection) -> usize {
        match section {
            GitSection::History => self.commits.len(),
            GitSection::Stashes => self.stashes.len(),
            GitSection::Remotes => self.remotes.len(),
            GitSection::Tags => self.tags.len(),
        }
    }

    /// The open "New tag" or "Add remote" form, when it belongs to `section`.
    fn section_draft(&self, section: GitSection, cx: &mut Context<Self>) -> Option<AnyElement> {
        let kind = self.draft.filter(|kind| match section {
            GitSection::Remotes => *kind == DraftKind::Remote,
            GitSection::Tags => *kind == DraftKind::Tag,
            _ => false,
        })?;
        let colors = cx.theme().colors.clone();
        Some(self.render_draft(kind, &colors, cx).into_any_element())
    }

    /// A hover action on one of these rows, which must not also trigger the row.
    fn action(&self, id: String, icon: IconName, tooltip: &str, cx: &mut Context<Self>, run: impl Fn(&mut Self, &mut Context<Self>) + 'static) -> AnyElement {
        Button::icon(SharedString::from(id), icon)
            .variant(ButtonVariant::Ghost)
            .size(ButtonSize::XSmall)
            .tooltip(tooltip.to_string())
            .on_click(cx.listener(move |panel, _, _, cx| {
                cx.stop_propagation();
                run(panel, cx);
            }))
            .into_any_element()
    }

    /// Every commit loaded, newest first, with the unpushed ones marked as the sidebar marked
    /// them. One row apiece: the author is already the avatar, and spelling it out underneath
    /// cost every commit a second line to say what the picture says. "Load older commits" sits
    /// at the end rather than a "View more" that opened a palette.
    /// `in_page` for the Source Control page; the sidebar's History tab draws the same rows on
    /// its own plane.
    pub(crate) fn history_body(&self, query: &str, in_page: bool, cx: &mut Context<Self>) -> SectionBody {
        let colors = cx.theme().colors.clone();
        let now = view::now_seconds();
        let (ahead, _) = self.ahead_behind();
        let matching: Vec<(usize, &crate::repository::Commit)> = self
            .commits
            .iter()
            .enumerate()
            .filter(|(_, commit)| matches(query, &[&commit.summary, &commit.author, &commit.hash]))
            .collect();
        let mut rows: Vec<AnyElement> = matching
            .into_iter()
            .map(|(index, commit)| {
                let open = commit.clone();
                let hash = commit.hash.clone();
                let dot = div().flex_none().size(px(6.)).rounded_full().bg(colors.primary);
                let title = format!("{} {}", model::short_hash(&hash), commit.summary);
                let id = git_diff::commit_id(self.repo_root().as_deref(), &hash);
                let drag = ui::DraggedResource::new(git_diff::COMMIT_KIND, id, title.clone(), title, IconName::GitCommit);
                let row = SidebarListItem::new(SharedString::from(format!("git-history-{}", commit.hash)), commit.summary.clone());
                // The page is wide enough for who wrote it and its short hash; the sidebar is not.
                let row = if in_page { row.in_content().detail(format!("{} · {}", model::short_hash(&hash), commit.author)) } else { row };
                let row = row
                    .leading(ui::Avatar::new(&commit.author).size(px(16.)).image(git_diff::avatar::author_avatar(&commit.email, cx)))
                    .indicator((index < ahead).then_some(dot))
                    .trailing(model::relative_date(&commit.date, now))
                    .active(self.open_commit.as_deref() == Some(commit.hash.as_str()))
                    .hover_trailing(self.action(format!("git-history-copy-{hash}"), IconName::Copy, "Copy commit SHA", cx, {
                        let hash = hash.clone();
                        move |panel, cx| panel.copy(hash.clone(), cx)
                    }))
                    .on_click(cx.listener(move |panel, _, _, cx| panel.open_commit(&open, cx)));
                div().id(("commit-drag", index)).on_drag(drag, |drag, _, _, cx| drag.preview(cx)).child(row).into_any_element()
            })
            .collect();
        if self.has_more_commits && query.is_empty() {
            rows.push(
                {
                    let more = SidebarListItem::new("git-history-more", "Load older commits");
                    if in_page { more.in_content() } else { more }
                }
                .leading(Icon::new(IconName::ArrowDown).size(IconSize::XSmall).color(colors.subtle_foreground))
                .on_click(cx.listener(|panel, _, _, cx| panel.load_more_commits(cx)))
                .into_any_element(),
            );
        }
        let empty = match query.is_empty() {
            true => EmptyState::new("No commits yet").icon(IconName::History),
            false => no_matches("commits", IconName::History),
        };
        SectionBody { actions: Vec::new(), draft: None, rows, empty, count: self.commits.len() }
    }

    fn stashes_body(&self, query: &str, cx: &mut Context<Self>) -> SectionBody {
        let colors = cx.theme().colors.clone();
        let now = view::now_seconds();
        let actions = vec![self.action("git-stash-new".into(), IconName::Plus, "Stash changes", cx, |panel, cx| {
            panel.stash(String::new(), None, cx)
        })];
        let rows: Vec<AnyElement> = self
            .stashes
            .iter()
            .filter(|stash| matches(query, &[&stash.message]))
            .map(|stash| {
                let index = stash.index;
                let surface = self.stash_surface(stash, cx);
                SidebarListItem::new(SharedString::from(format!("git-stash-{index}")), model::stash_title(&stash.message))
                    .in_content()
                    .leading(Icon::new(IconName::Stack).size(IconSize::XSmall).color(colors.subtle_foreground))
                    .trailing(model::relative_date(&stash.date, now))
                    .hover_trailing(
                        div()
                            .flex()
                            .items_center()
                            .gap(ui::metrics::space_xs())
                            .child(self.action(format!("git-stash-apply-{index}"), IconName::Archive, "Apply", cx, move |panel, cx| {
                                panel.stash_action(StashAction::Apply, index, cx)
                            }))
                            .child(self.action(format!("git-stash-drop-{index}"), IconName::Trash, "Drop", cx, move |panel, cx| {
                                panel.stash_action(StashAction::Drop, index, cx)
                            })),
                    )
                    .on_click(move |_, _, cx| palette::show_command_list(cx, surface.clone()))
                    .into_any_element()
            })
            .collect();
        let empty = match query.is_empty() {
            true => EmptyState::new("No stashes").icon(IconName::Stack).message("Stash what you are not ready to commit."),
            false => no_matches("stashes", IconName::Stack),
        };
        SectionBody { actions, draft: None, rows, empty, count: self.stashes.len() }
    }

    fn remotes_body(&self, query: &str, cx: &mut Context<Self>) -> SectionBody {
        let colors = cx.theme().colors.clone();
        let actions = vec![
            self.action("git-remote-fetch-all".into(), IconName::ArrowsClockwise, "Fetch all", cx, |panel, cx| panel.fetch_remote(None, cx)),
            Button::icon("git-remote-add", IconName::Plus)
                .variant(ButtonVariant::Ghost)
                .size(ButtonSize::XSmall)
                .tooltip("Add remote…")
                .on_click(cx.listener(|panel, _, window, cx| panel.start_draft(crate::DraftKind::Remote, window, cx)))
                .into_any_element(),
        ];
        let rows: Vec<AnyElement> = self
            .remotes
            .iter()
            .filter(|remote| matches(query, &[&remote.name, &remote.url]))
            .map(|remote| {
                let name = remote.name.clone();
                let surface = self.remote_surface(remote, cx);
                SidebarListItem::new(SharedString::from(format!("git-remote-{name}")), remote.name.clone())
                    .in_content()
                    .leading(Icon::new(IconName::Globe).size(IconSize::XSmall).color(colors.subtle_foreground))
                    // The URL beside the name, not under it: a remote is a name and where it
                    // points, and the second line doubled every row's height to say so.
                    .detail(remote.url.clone())
                    .hover_trailing(self.action(format!("git-remote-fetch-{name}"), IconName::ArrowsClockwise, "Fetch", cx, {
                        let name = name.clone();
                        move |panel, cx| panel.fetch_remote(Some(name.clone()), cx)
                    }))
                    .on_click(move |_, _, cx| palette::show_command_list(cx, surface.clone()))
                    .into_any_element()
            })
            .collect();
        let empty = match query.is_empty() {
            true => EmptyState::new("No remotes").icon(IconName::Globe).message("Add one to push and pull."),
            false => no_matches("remotes", IconName::Globe),
        };
        SectionBody { actions, draft: self.section_draft(GitSection::Remotes, cx), rows, empty, count: self.remotes.len() }
    }

    fn tags_body(&self, query: &str, cx: &mut Context<Self>) -> SectionBody {
        let colors = cx.theme().colors.clone();
        let now = view::now_seconds();
        let actions = vec![
            Button::icon("git-tag-new", IconName::Plus)
                .variant(ButtonVariant::Ghost)
                .size(ButtonSize::XSmall)
                .tooltip("New tag…")
                .on_click(cx.listener(|panel, _, window, cx| panel.start_draft(crate::DraftKind::Tag, window, cx)))
                .into_any_element(),
        ];
        let rows: Vec<AnyElement> = self
            .tags
            .iter()
            .enumerate()
            .filter(|(_, tag)| matches(query, &[&tag.name, tag.message.as_deref().unwrap_or_default()]))
            .map(|(index, tag)| {
                let name = tag.name.clone();
                let surface = self.tag_surface(tag, self.tags.get(index + 1), cx);
                let mut item = SidebarListItem::new(SharedString::from(format!("git-tag-{name}")), tag.name.clone())
                    .in_content()
                    .leading(Icon::new(IconName::Tag).size(IconSize::XSmall).color(colors.subtle_foreground))
                    .hover_trailing(self.action(format!("git-tag-copy-{name}"), IconName::Copy, "Copy name", cx, {
                        let name = name.clone();
                        move |panel, cx| panel.copy(name.clone(), cx)
                    }))
                    .on_click(move |_, _, cx| palette::show_command_list(cx, surface.clone()));
                if !tag.date.is_empty() {
                    item = item.trailing(model::relative_date(&tag.date, now));
                }
                if let Some(message) = tag.message.clone().filter(|message| !message.trim().is_empty()) {
                    item = item.detail(message);
                }
                item.into_any_element()
            })
            .collect();
        let empty = match query.is_empty() {
            true => EmptyState::new("No tags").icon(IconName::Tag).message("Tag a commit to mark a release."),
            false => no_matches("tags", IconName::Tag),
        };
        SectionBody { actions, draft: self.section_draft(GitSection::Tags, cx), rows, empty, count: self.tags.len() }
    }
}
