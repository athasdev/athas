//! Drawing the panel, after the web workbench's `stream` source control sidebar.

use ui::TooltipExt as _;
use web_time::{SystemTime, UNIX_EPOCH};

use ui::scale::px;
use gpui::{
    Anchor, AnyElement, ClickEvent, Context, ElementId, Hsla, IntoElement, MouseButton, MouseDownEvent, Render,
    SharedString, Window, div, point, prelude::*,
};
use theme::{ActiveTheme, ThemeColors};
use ui::{Button, ButtonSize, ButtonVariant, EmptyState, Icon, IconName, IconSize, Plane, metrics, typography};

use crate::{
    DraftKind, GitPanel, GitSection, RepoState, Section,
    model::{self, ChangeFile, can_discard, filter_files, matches_query, plural, short_hash, status_letter},
    repository::{Commit, FileStatus, RemoteOp},
};

/// How many rows one repository shows in the multi-repository panel, where it has no scroll of
/// its own: enough to work in, few enough that a tree with thousands of changes does not take
/// the window down with it.
const EMBEDDED_ROWS: usize = 200;

/// A sidebar bar: the identity row and the toolbars.
fn bar_height() -> gpui::Pixels { px(32.) }

pub(crate) fn now_seconds() -> i64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |elapsed| elapsed.as_secs() as i64)
}

fn status_color(status: FileStatus, colors: &ThemeColors) -> Hsla {
    match status {
        FileStatus::Modified => colors.git_modified,
        FileStatus::Added => colors.git_added,
        FileStatus::Deleted => colors.git_deleted,
        FileStatus::Untracked => colors.git_untracked,
        FileStatus::Renamed => colors.git_renamed,
        FileStatus::Conflicted => colors.destructive,
    }
}

/// Where a menu opened from a button hangs: just below and inside the click.
fn below(event: &ClickEvent) -> gpui::Point<gpui::Pixels> {
    let position = event.position();
    point(position.x + px(8.), position.y + px(8.))
}

/// A small icon button inside a row or a section header. It keeps the click from reaching the row.
fn row_button(
    id: impl Into<ElementId>,
    icon: IconName,
    tooltip: &str,
    cx: &mut Context<GitPanel>,
    handler: impl Fn(&mut GitPanel, &ClickEvent, &mut Window, &mut Context<GitPanel>) + 'static,
) -> Button {
    Button::icon(id, icon).size(ButtonSize::XSmall).tooltip(tooltip.to_string()).on_click(cx.listener(
        move |this, event, window, cx| {
            cx.stop_propagation();
            handler(this, event, window, cx);
        },
    ))
}

fn diff_numbers(additions: usize, deletions: usize, colors: &ThemeColors) -> Option<AnyElement> {
    (additions > 0 || deletions > 0).then(|| {
        div()
            .flex()
            .flex_none()
            .gap(px(4.))
            .font_family(typography::MONO_FONT)
            .text_size(typography::text_caption())
            .when(additions > 0, |this| this.child(div().text_color(colors.git_added).child(format!("+{additions}"))))
            .when(deletions > 0, |this| this.child(div().text_color(colors.git_deleted).child(format!("−{deletions}"))))
            .into_any_element()
    })
}

fn caption(text: impl Into<SharedString>, colors: &ThemeColors) -> gpui::Div {
    div().text_size(typography::text_caption()).text_color(colors.subtle_foreground).child(text.into())
}

/// An icon turning once a second, as Tailwind's `animate-spin`.
fn spinning_icon(id: &'static str, icon: IconName, color: Hsla) -> AnyElement {
    use gpui::AnimationExt as _;
    gpui::svg()
        .path(icon.path())
        .size(IconSize::XSmall.pixels())
        .flex_none()
        .text_color(color)
        .with_animation(id, gpui::Animation::new(std::time::Duration::from_secs(1)).repeat(), |svg, delta| {
            svg.with_transformation(gpui::Transformation::rotate(gpui::percentage(delta)))
        })
        .into_any_element()
}

/// One single-line list row: icon, title, a dimmed secondary text, then meta that gives way to the
/// row's actions on hover.
struct Row {
    id: ElementId,
    /// `None` leaves the title at the row's start (tags, where one icon on every row was noise).
    icon: Option<AnyElement>,
    title: SharedString,
    secondary: Option<SharedString>,
    meta: Vec<AnyElement>,
    actions: Vec<AnyElement>,
    selected: bool,
    muted: bool,
    struck: bool,
    /// The row's right-click menu, opened where the pointer is.
    context: Option<RowMenu>,
    /// The title and its detail in full, shown over them while they are cut short.
    text_tooltip: Option<SharedString>,
}

/// One line of the Changes list, flattened out of its sections and folders so the list can be
/// virtualised: every kind of row is one [`metrics::list_row`] tall, so the panel draws the
/// handful on screen instead of all of them.
#[derive(Clone, Debug)]
pub(crate) enum ChangeRow {
    /// A section's caption, there only when more than one section shows.
    Header(Section),
    /// A folder's caption in `gitChangesFolderView`.
    Folder { key: String, dir: String, count: usize },
    File { file: ChangeFile, show_dir: bool, nested: bool },
    /// What the panel is not showing, at the end of an embedded repository's short list.
    More(usize),
}

/// Opens a row's menu at a point of the window.
type RowMenu = std::rc::Rc<dyn Fn(gpui::Point<gpui::Pixels>, &mut Window, &mut gpui::App)>;

impl Row {
    fn new(id: impl Into<ElementId>, icon: impl IntoElement, title: impl Into<SharedString>) -> Self {
        Self {
            id: id.into(),
            icon: Some(icon.into_any_element()),
            title: title.into(),
            secondary: None,
            meta: Vec::new(),
            actions: Vec::new(),
            selected: false,
            muted: false,
            struck: false,
            context: None,
            text_tooltip: None,
        }
    }

    /// Drawn as the sidebar's standard list row (`SidebarListItem`), with the title's detail on
    /// its line, the meta at the end and the actions in its place on hover.
    fn render(self, _colors: &ThemeColors) -> gpui::Stateful<gpui::Div> {
        let mut item = ui::SidebarListItem::new(ElementId::Name(format!("{}-item", self.id).into()), self.title).active(self.selected).struck(self.struck);
        if let Some(icon) = self.icon {
            item = item.leading(icon);
        }
        if let Some(secondary) = self.secondary {
            item = item.detail(secondary);
        }
        if let Some(text) = self.text_tooltip {
            item = item.text_tooltip(text);
        }
        if !self.meta.is_empty() {
            item = item.trailing(div().flex().items_center().gap(px(6.)).text_size(typography::text_caption()).children(self.meta));
        }
        if !self.actions.is_empty() {
            item = item.hover_trailing(div().flex().items_center().gap(px(2.)).children(self.actions));
        }
        if let Some(menu) = self.context {
            item = item.on_secondary_mouse_down(move |event, window, cx| {
                cx.stop_propagation();
                menu(event.position, window, cx);
            });
        }
        div().id(self.id).relative().w_full().flex_none().when(self.muted, |this| this.opacity(0.5)).child(item)
    }
}

impl GitPanel {
    pub(crate) fn render_header_buttons(&self, cx: &mut Context<Self>) -> AnyElement {
        div()
            .flex()
            .items_center()
            .gap(px(2.))
            .child(
                Button::icon("git-refresh", IconName::ArrowClockwise)
                    .size(ButtonSize::Small)
                    .plane(Plane::Page)
                    .tooltip("Refresh")
                    .disabled(self.reloading)
                    .on_click(cx.listener(|this, _, _, cx| this.refresh(cx))),
            )
            .into_any_element()
    }

    /// Git actions, the button that sits against the tool's name.
    pub(crate) fn render_more_button(&self, cx: &mut Context<Self>) -> AnyElement {
        let menu_open = self.menu_is_open("git-actions");
        Button::icon("git-actions", IconName::Dots)
            .size(ButtonSize::Small)
            .plane(Plane::Page)
            .active(menu_open)
            .tooltip("Git actions")
            .on_click(cx.listener(|this, event: &ClickEvent, window, cx| {
                let entries = this.actions_menu(cx);
                this.show_menu("git-actions", entries, below(event), Anchor::TopRight, window, cx);
            }))
            .into_any_element()
    }

    fn render_missing(&self, error: Option<SharedString>, cx: &mut Context<Self>) -> AnyElement {
        div()
            .flex()
            .flex_1()
            .min_h_0()
            .items_center()
            .justify_center()
            .child(
                EmptyState::new(if self.has_root() { "Not a Git repository" } else { "No repository selected" })
                    .icon(IconName::GitBranch)
                    .when_some(error, |state, error| state.message(error))
                    .action(
                        Button::new("git-browse", "Browse")
                            .leading_icon(IconName::FolderStar)
                            .size(ButtonSize::Small)
                            .on_click(cx.listener(|this, _, _, cx| this.select_repository(cx))),
                    )
                    .action(
                        Button::new("git-init", if self.initializing { "Initializing…" } else { "Initialize" })
                            .leading_icon(IconName::GitBranch)
                            .variant(ButtonVariant::Ghost)
                            .size(ButtonSize::Small)
                            .disabled(self.initializing || !self.has_root())
                            .on_click(cx.listener(|this, _, _, cx| this.initialize(cx))),
                    ),
            )
            .into_any_element()
    }

    /// Changes, which is the panel: the composer, the toolbar and the list, with nothing to
    /// unfold. It was a row you clicked open above its own contents -- a heading for a section
    /// that had no sibling to be chosen over, so the click only ever cost a click.
    fn render_changes_section(&mut self, colors: &ThemeColors, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // The composer, the toolbar and the footer hold still; only the files move. Scrolling the
        // commit box off the top to reach a file, and losing the Commit button with it, made the
        // panel feel like a document rather than a tool.
        div()
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .min_w_0()
            .child(self.render_composer(colors, cx))
            .child(self.render_changes_toolbar(cx))
            .child(
                div()
                    .id("git-scroll")
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_h_0()
                    // Without this the longest path sets the width and drags the whole list
                    // sideways, names and all, off the left of the panel.
                    .min_w_0()
                    .overflow_x_hidden()
                    .child(self.render_changes(colors, window, cx)),
            )
    }

    /// The bar over the list: the file count, the filter behind its button, then Compare.
    fn render_changes_toolbar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let open = self.filter_is_open(cx);
        let filter = Button::icon("git-filter", IconName::Filter)
            .size(ButtonSize::Small)
            .plane(Plane::Page)
            .active(open)
            .tooltip(if open { "Hide filter" } else { "Filter changes" })
            .on_click(cx.listener(|this, _: &ClickEvent, window, cx| this.toggle_filter(window, cx)))
            .into_any_element();
        let trailing = div().flex().flex_none().items_center().gap(px(2.)).child(filter).child(self.render_compare_button(cx));
        match open {
            true => self.render_toolbar(self.filter_input.clone(), Some(trailing.into_any_element())).into_any_element(),
            false => div()
                .flex()
                .flex_none()
                .items_center()
                .gap(px(2.))
                .h(bar_height())
                .pl(px(12.))
                .pr(px(8.))
                .child(div().flex_1().min_w_0().text_size(typography::text_caption()).text_color(cx.theme().colors.subtle_foreground).child(plural(self.file_count(), "change")))
                .child(trailing)
                .into_any_element(),
        }
    }

    /// The row under the list. History alone: stashes, remotes and tags were three more rows for
    /// lists you open now and then, and the remote control's menu already holds them.
    fn render_footer(&self, colors: &ThemeColors, cx: &mut Context<Self>) -> impl IntoElement {
        let mut rows: Vec<AnyElement> = Vec::new();
        if self.is_visible("history") {
            let item = ui::SidebarListItem::new(GitSection::History.row_id(), GitSection::History.title())
                .leading(Icon::new(IconName::History).size(IconSize::XSmall).color(colors.subtle_foreground))
                .active(self.open_section == Some(GitSection::History))
                .on_click(cx.listener(move |panel, _: &ClickEvent, _, cx| panel.toggle_git_section(GitSection::History, cx)));
            rows.push(div().flex_none().px(px(8.)).child(item).into_any_element());
        }
        div().flex().flex_col().flex_none().gap(px(2.)).py(px(4.)).children(rows)
    }

    /// The header before there are sections (no repository yet, still loading): the tool's
    /// name, so the sidebar's tools all start the same way.
    fn render_title_only(&mut self, cx: &mut Context<Self>) -> impl IntoElement {
        let actions = self.render_header_buttons(cx);
        let more = self.render_more_button(cx);
        ui::PanelHeader::new("Source Control").more(more).trailing(actions)
    }

    fn render_identity(&self, colors: &ThemeColors, cx: &mut Context<Self>) -> impl IntoElement {
        let repo_name = self
            .repo_root()
            .and_then(|root| root.file_name().map(|name| name.to_string_lossy().into_owned()))
            .unwrap_or_default();
        let branch = self.branch();
        let accent = colors.accent;
        let context = div()
            .id("git-branch-button")
            .flex()
            .min_w_0()
            .items_center()
            .gap(px(6.))
            .h(metrics::chrome_control())
            .px(px(6.))
            .rounded(metrics::radius_md())
            .text_size(typography::text_sm())
            .hover(move |style| style.bg(accent))
            .child(
                Icon::new(if self.is_linked_worktree() { IconName::Nodes } else { IconName::GitBranch })
                    .size(IconSize::XSmall)
                    .color(colors.subtle_foreground),
            )
            .child(
                div()
                    .flex()
                    .min_w_0()
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .when(self.width.get() - px(16.) > px(240.), |this| {
                        this.child(div().flex_none().text_color(colors.subtle_foreground).child(format!("{repo_name} / ")))
                    })
                    .child(
                        div()
                            .min_w_0()
                            .truncate()
                            .font_weight(typography::MEDIUM)
                            .text_color(colors.foreground)
                            .child(if branch.is_empty() { "detached".to_string() } else { branch.to_string() }),
                    ),
            )
            .child(Icon::new(IconName::ChevronDown).size(IconSize::XSmall).color(colors.subtle_foreground))
            .anchored_tooltip({
                let repo = self.repo_root().map(|root| root.display().to_string()).unwrap_or_default();
                let text = format!("{repo}\n{branch} — switch branch");
                move || ui::Tooltip::new(text.clone())
            })
            .on_click(cx.listener(|this, event: &ClickEvent, window, cx| this.show_branches_menu(below(event), Anchor::TopLeft, window, cx)));

        div()
            .flex()
            .flex_none()
            .items_center()
            .gap(px(2.))
            .h(bar_height())
            .px(px(8.))
            .child(context)
            .child(div().flex_1())
            .child(self.render_sync_button(cx))
    }

    /// The remote control at the right of the branch bar: the one action the state calls for,
    /// named and counted, with the rest a chevron away. "2 Push" says what pressing it does and
    /// how much it carries; three icons said only which directions exist.
    fn render_sync_button(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let (ahead, behind) = self.ahead_behind();
        let busy = self.remote_action.is_some();
        let spin = cx.theme().colors.subtle_foreground;
        // Behind first: pulling before pushing is the order that avoids a rejected push.
        let (op, count) = match (behind, ahead) {
            (0, 0) => (RemoteOp::Fetch, 0),
            (0, ahead) => (RemoteOp::Push, ahead),
            (behind, _) => (RemoteOp::Pull, behind),
        };
        let (icon, verb, tone) = match op {
            RemoteOp::Pull => (IconName::ArrowDown, "Pull", ui::ButtonTone::Warning),
            RemoteOp::Push => (IconName::ArrowUp, "Push", ui::ButtonTone::Accent),
            RemoteOp::Fetch => (IconName::ArrowsClockwise, "Fetch", ui::ButtonTone::Default),
        };
        let label = match count {
            0 => verb.to_string(),
            count => format!("{count} {verb}"),
        };
        let tooltip = match op {
            RemoteOp::Fetch => "Fetch from remote".to_string(),
            _ => format!("{verb} {}", plural(count, "commit")),
        };
        ui::ButtonGroup::new()
            .child(
                Button::new("git-sync", label)
                    .map(|button| match busy {
                        true => button.leading(spinning_icon("git-sync-spin", IconName::ArrowsClockwise, spin)),
                        false => button.leading_icon(icon),
                    })
                    .variant(ButtonVariant::Ghost)
                    .size(ButtonSize::Small)
                    .tone(tone)
                    .disabled(busy)
                    .tooltip(tooltip)
                    .on_click(cx.listener(move |this, _, _, cx| this.run_remote(op, cx))),
            )
            .child(ui::ButtonGroupSeparator::new())
            .child(
                Button::icon("git-remote-menu", IconName::ChevronDown)
                    .variant(ButtonVariant::Ghost)
                    .size(ButtonSize::Small)
                    .active(self.menu_is_open("git-remote"))
                    .tooltip("More")
                    .on_click(cx.listener(|this, event: &ClickEvent, window, cx| {
                        let entries = this.remote_menu(cx);
                        this.show_menu("git-remote", entries, below(event), Anchor::TopRight, window, cx);
                    })),
            )
    }

    /// The commit box: message, what the commit takes, and the Commit button with its options.
    fn render_composer(&self, colors: &ThemeColors, cx: &mut Context<Self>) -> impl IntoElement {
        let scope = self.commit_scope();
        let (additions, deletions) = if scope.stages_all() {
            model::totals(&self.groups.unstaged)
        } else {
            model::totals(&self.groups.staged)
        };
        let can_commit = self.can_commit(cx);
        let theme = cx.theme().clone();
        div().flex_none().px(px(8.)).pt(px(4.)).pb(px(8.)).child(
            div()
                .flex()
                .flex_col()
                .relative()
                .rounded(metrics::radius_md())
                .bg(colors.raised)
                .shadow(theme.shadows.raised_inset.clone())
                .child({
                    let width = self.composer_width.clone();
                    let panel = cx.entity().downgrade();
                    gpui::canvas(
                        move |bounds, _, cx| {
                            let new = f32::from(bounds.size.width);
                            let old = width.replace(new);
                            if (old >= 230.) != (new >= 230.) {
                                panel.update(cx, |_, cx| cx.notify()).ok();
                            }
                        },
                        |_, _, _, _| {},
                    )
                    .absolute()
                    .size_full()
                })
                .child(
                    div()
                        .px(px(10.))
                        .pt(px(8.))
                        .pb(px(4.))
                        .capture_key_down(cx.listener(|this, event: &gpui::KeyDownEvent, _, cx| {
                            let keys = &event.keystroke;
                            if keys.key == "enter" && keys.modifiers.shift && (keys.modifiers.platform || keys.modifiers.control) {
                                cx.stop_propagation();
                                this.commit(true, false, cx);
                            }
                        }))
                        .child(self.commit_input.clone()),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(6.))
                        .pl(px(10.))
                        .pr(px(4.))
                        .pb(px(4.))
                        .child(
                            Button::icon("git-generate-message", IconName::Sparkle)
                                .size(ButtonSize::XSmall)
                                .tooltip("Generate message with AI")
                                .disabled(self.groups.staged.is_empty() || self.generating)
                                .active(self.generating)
                                .on_click(cx.listener(|this, _, _, cx| this.generate_message(cx))),
                        )
                        .child(
                            div()
                                .flex()
                                .flex_1()
                                .min_w_0()
                                .items_center()
                                .gap(px(6.))
                                .overflow_hidden()
                                .child(caption(scope.label(), colors).flex_none())
                                .when(self.composer_width.get() >= 230., |this| this.children(diff_numbers(additions, deletions, colors))),
                        )
                        // One 24px primary block with square inner edges (`h-6 overflow-hidden
                        // rounded-md`): Commit, then the menu chevron behind a faint divider.
                        // GPUI clips to a rectangle, so a rounded parent does not round a filled
                        // child: each half rounds its own outer corners instead.
                        .child({
                            let (hover, divider) = (colors.primary_hover, colors.primary_foreground.opacity(0.2));
                            // Commit can be unavailable while the menu is not: with a message
                            // typed and nothing staged, Stage All & Commit still works. So the
                            // label dims on its own; dimming the half would leave the chevron
                            // bright beside it and split the block in two.
                            let label = if can_commit { colors.primary_foreground } else { colors.primary_foreground.opacity(0.5) };
                            div()
                                .flex()
                                .flex_none()
                                .h(px(24.))
                                .text_color(colors.primary_foreground)
                                .child(
                                    div()
                                        .id("git-commit")
                                        .flex()
                                        .items_center()
                                        .px(px(10.))
                                        .rounded_l(metrics::radius_md())
                                        .bg(colors.primary)
                                        .text_size(typography::text_sm())
                                        .font_weight(typography::MEDIUM)
                                        .whitespace_nowrap()
                                        .text_color(label)
                                        .child(if self.committing { "Committing…" } else { "Commit" })
                                        .anchored_tooltip(|| ui::Tooltip::new("Commit (⌘↵)"))
                                        .when(can_commit, |this| {
                                            this.hover(move |style| style.bg(hover)).on_click(cx.listener(|this, _, _, cx| this.commit(false, false, cx)))
                                        }),
                                )
                                .child(
                                    div()
                                        .id("git-commit-menu")
                                        .flex()
                                        .items_center()
                                        .px(px(4.))
                                        .rounded_r(metrics::radius_md())
                                        .border_l_1()
                                        .border_color(divider)
                                        .bg(colors.primary)
                                        .hover(move |style| style.bg(hover))
                                        .anchored_tooltip(move || ui::Tooltip::new("More commit options"))
                                        .child(Icon::new(IconName::ChevronDown).size(IconSize::XSmall).color(colors.primary_foreground))
                                        .on_click(cx.listener(|this, event: &ClickEvent, window, cx| {
                                            let entries = this.commit_menu(cx);
                                            this.show_menu("git-commit", entries, below(event), Anchor::TopRight, window, cx);
                                        })),
                                )
                        }),
                ),
        )
    }

    fn render_toolbar(&self, input: gpui::Entity<ui::TextInput>, trailing: Option<AnyElement>) -> impl IntoElement {
        div()
            .flex()
            .flex_none()
            .items_center()
            .gap(px(2.))
            .h(bar_height())
            .pl(px(12.))
            .pr(px(8.))
            .child(div().flex_1().min_w_0().child(input))
            .children(trailing)
    }

    /// The buttons a section header shows on hover.
    fn section_actions(&self, section: Section, cx: &mut Context<Self>) -> Vec<AnyElement> {
        match section {
            Section::Conflicts => {
                let all = self.groups.conflicts().to_vec();
                vec![
                    row_button("git-resolve-all", IconName::Plus, "Mark all resolved", cx, move |this, _, _, cx| this.stage_checked(all.clone(), cx))
                        .into_any_element(),
                ]
            }
            Section::Staged => {
                let all = self.groups.staged.clone();
                vec![
                    row_button("git-review-staged", IconName::GitDiff, "Review staged", cx, |this, _, _, cx| this.view_all(git_diff::Scope::Staged, cx))
                        .into_any_element(),
                    row_button("git-unstage-all", IconName::Minus, "Unstage all", cx, move |this, _, _, cx| this.set_staged(all.clone(), false, cx))
                        .into_any_element(),
                ]
            }
            Section::Changes => {
                let all = self.groups.split_unstaged().0.to_vec();
                let discardable: Vec<ChangeFile> = all.iter().filter(|file| can_discard(file)).cloned().collect();
                vec![
                    row_button("git-stash-all", IconName::Stack, "Stash all", cx, |this, _, _, cx| this.stash("WIP from sidebar".into(), None, cx))
                        .into_any_element(),
                    row_button("git-discard-all", IconName::ArrowCounterClockwise, "Discard all", cx, move |this, event, window, cx| {
                        this.confirm_discard(discardable.clone(), below(event), window, cx)
                    })
                    .into_any_element(),
                    row_button("git-stage-all", IconName::Plus, "Stage all", cx, move |this, _, _, cx| this.stage_checked(all.clone(), cx))
                        .into_any_element(),
                ]
            }
            Section::Untracked => {
                let all = self.groups.split_unstaged().1.to_vec();
                vec![
                    row_button("git-stage-untracked", IconName::Plus, "Stage all", cx, move |this, _, _, cx| this.stage_checked(all.clone(), cx))
                        .into_any_element(),
                ]
            }
            Section::History => Vec::new(),
        }
    }

    fn section_title(section: Section) -> &'static str {
        match section {
            Section::Conflicts => "Conflicts",
            Section::Staged => "Staged",
            Section::Changes => "Changes",
            Section::Untracked => "Untracked",
            Section::History => "History",
        }
    }

    fn section_count(&self, section: Section) -> usize {
        match section {
            Section::Conflicts => self.groups.conflicts().len(),
            Section::Staged => self.groups.staged.len(),
            Section::Changes => self.groups.split_unstaged().0.len(),
            Section::Untracked => self.groups.split_unstaged().1.len(),
            Section::History => self.commits.len(),
        }
    }

    /// The History search field shows in the section's sticky area once there are more than five
    /// commits.
    fn section_has_toolbar(&self, section: Section) -> bool {
        section == Section::History && self.commits.len() > 5
    }

    /// A section's caption, there only when the panel has more than one group. It tells the
    /// groups apart, carries the section's actions on hover, and folds its group on a click so a
    /// long list can be put aside to reach the one under it.
    fn render_section_header(&self, section: Section, collapsed: bool, cx: &mut Context<Self>) -> AnyElement {
        let title = Self::section_title(section);
        let actions = self.section_actions(section, cx);
        let mut header = ui::SectionHeader::new(SharedString::from(format!("git-section-{title}")), title, !collapsed)
            .count(self.section_count(section))
            .on_toggle(cx.listener(move |this, _, _, cx| this.toggle_section(section, cx)));
        if !actions.is_empty() {
            header = header.trailing(div().flex().items_center().gap(px(2.)).children(actions));
        }
        header.into_any_element()
    }

    /// The History search bar under its header.
    fn render_history_toolbar(&self) -> gpui::Div {
        div().h(bar_height()).pl(px(16.)).pr(px(8.)).flex().items_center().child(self.history_filter_input.clone())
    }

    /// The Changes list, flattened into rows: the sections that have files, each with its
    /// folder captions when `gitChangesFolderView` is on. The panel keeps the result and
    /// rebuilds it only when the files, the folds or a setting behind them change
    /// ([`GitPanel::changes_rows`]).
    pub(crate) fn change_rows(&self, query: &str) -> Vec<ChangeRow> {
        let mut rows: Vec<ChangeRow> = Vec::new();
        if !self.is_visible("changes") {
            return rows;
        }
        let (all_changed, all_untracked) = self.groups.split_unstaged();
        let mut sections: Vec<Section> = Vec::new();
        if !all_changed.is_empty() {
            sections.push(Section::Changes);
        }
        if !all_untracked.is_empty() {
            sections.push(Section::Untracked);
        }
        if !self.groups.staged.is_empty() {
            sections.insert(if self.settings.staged_first { 0 } else { sections.len() }, Section::Staged);
        }
        if !self.groups.conflicts().is_empty() {
            sections.insert(0, Section::Conflicts);
        }

        // One group on its own needs no caption: the panel is Changes, and a heading over the
        // only list there is a label for the obvious.
        let captioned = sections.len() > 1;
        for section in sections {
            let collapsed = captioned && self.collapsed_sections.contains(&section);
            if captioned {
                rows.push(ChangeRow::Header(section));
            }
            if collapsed {
                continue;
            }
            let files = match section {
                Section::Conflicts => filter_files(self.groups.conflicts(), query),
                Section::Staged => filter_files(&self.groups.staged, query),
                Section::Changes => filter_files(all_changed, query),
                Section::Untracked => filter_files(all_untracked, query),
                Section::History => Vec::new(),
            };
            self.push_file_rows(&mut rows, section, &files);
        }
        rows
    }

    /// A section's rows: flat with each file's folder beside it, or under folder captions with
    /// `gitChangesFolderView`.
    fn push_file_rows(&self, rows: &mut Vec<ChangeRow>, section: Section, files: &[&ChangeFile]) {
        if !self.settings.folder_view {
            rows.extend(files.iter().map(|file| ChangeRow::File { file: (*file).clone(), show_dir: true, nested: false }));
            return;
        }
        let prefix = match section {
            Section::Conflicts => "conflicts",
            Section::Staged => "staged",
            Section::Untracked => "untracked",
            Section::Changes | Section::History => "changes",
        };
        for (dir, files) in model::folder_groups(files) {
            let nested = !dir.is_empty();
            let key = format!("{prefix}:{dir}");
            let collapsed = nested && self.collapsed_folders.contains(&key);
            if nested {
                rows.push(ChangeRow::Folder { key: key.clone(), dir, count: files.len() });
            }
            if collapsed {
                continue;
            }
            rows.extend(files.into_iter().map(|file| ChangeRow::File { file: file.clone(), show_dir: false, nested }));
        }
    }

    /// The rows the virtualised list asks for, by their place in [`GitPanel::rows`].
    fn render_change_rows(&mut self, range: std::ops::Range<usize>, _: &mut Window, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let colors = cx.theme().colors.clone();
        range.filter_map(|index| self.rows.get(index).cloned()).map(|row| self.render_change_row(&row, &colors, cx)).collect()
    }

    fn render_change_row(&self, row: &ChangeRow, colors: &ThemeColors, cx: &mut Context<Self>) -> AnyElement {
        // The inset every other row in this panel sits on -- the toolbar, the footer, the
        // folder captions. Without it the files ran into the panel's left edge and read as
        // overflowing. A section's caption brings its own.
        let inset = |element: gpui::Div| element.flex().flex_none().w_full().min_w_0().px(metrics::sidebar_inset());
        match row {
            ChangeRow::Header(section) => {
                let collapsed = self.collapsed_sections.contains(section);
                self.render_section_header(*section, collapsed, cx)
            }
            ChangeRow::Folder { key, dir, count } => {
                let toggle = key.clone();
                inset(div())
                    .child(
                        ui::FolderRow::new(SharedString::from(format!("git-folder-{key}")), dir.clone(), !self.collapsed_folders.contains(key))
                            .count(*count)
                            .on_toggle(cx.listener(move |this, _, _, cx| this.toggle_folder(toggle.clone(), cx))),
                    )
                    .into_any_element()
            }
            ChangeRow::File { file, show_dir, nested } => inset(div())
                .when(*nested, |this| this.pl(metrics::sidebar_inset() + px(12.)))
                .child(self.render_file_row(file, *show_dir, colors, cx))
                .into_any_element(),
            ChangeRow::More(count) => inset(div())
                .items_center()
                .h(metrics::list_row())
                .px(metrics::sidebar_inset() + px(6.))
                .text_size(typography::text_caption())
                .text_color(colors.subtle_foreground)
                .child(format!("{} more — open this repository to see {}", count, if *count == 1 { "it" } else { "them" }))
                .into_any_element(),
        }
    }

    fn render_file_row(&self, file: &ChangeFile, show_dir: bool, colors: &ThemeColors, cx: &mut Context<Self>) -> AnyElement {
        let (letter, label) = status_letter(file.status);
        let key = file.key.clone();
        let mut actions = Vec::new();
        if can_discard(file) {
            let target = file.clone();
            actions.push(
                row_button(format!("discard-{key}"), IconName::ArrowCounterClockwise, "Discard", cx, move |this, event, window, cx| {
                    this.confirm_discard(vec![target.clone()], below(event), window, cx)
                })
                .into_any_element(),
            );
        }
        let target = file.clone();
        let staged = file.staged;
        actions.push(
            row_button(
                format!("stage-{key}"),
                if staged { IconName::Minus } else { IconName::Plus },
                if staged { "Unstage" } else { "Stage" },
                cx,
                move |this, _, _, cx| {
                    if staged {
                        this.set_staged(vec![target.clone()], false, cx)
                    } else {
                        this.stage_checked(vec![target.clone()], cx)
                    }
                },
            )
            .into_any_element(),
        );

        let mut meta: Vec<AnyElement> = Vec::new();
        if !self.settings.compact_badges {
            meta.extend(diff_numbers(file.additions, file.deletions, colors));
        }
        meta.push(
            div()
                .id(SharedString::from(format!("status-{key}")))
                .flex()
                .flex_none()
                .size(px(16.))
                .items_center()
                .justify_center()
                .font_family(typography::MONO_FONT)
                .font_weight(typography::MEDIUM)
                .text_color(status_color(file.status, colors))
                .child(letter)
                .anchored_tooltip(move || ui::Tooltip::new(label))
                .into_any_element(),
        );

        let icon = extensions::file_icon(&file.name, px(14.), cx)
            .unwrap_or_else(|| Icon::new(IconName::File).size(IconSize::XSmall).color(colors.subtle_foreground).into_any_element());
        let mut row = Row::new(format!("file-{key}"), icon, file.name.clone());
        row.secondary = (show_dir && !file.dir.is_empty()).then(|| file.dir.clone().into());
        row.meta = meta;
        row.actions = actions;
        row.muted = self.busy_keys.contains(&file.key);
        row.text_tooltip = Some(file.path.clone().into());
        row.struck = file.status == FileStatus::Deleted;

        let open = file.clone();
        let menu_file = file.clone();
        let dragged = self.diff_drag(file);
        row.render(colors)
            .when_some(dragged, |row, dragged| row.on_drag(dragged, |dragged, _, _, cx| dragged.preview(cx)))
            .on_click(cx.listener(move |this, _, _, cx| this.open_change(&open, cx)))
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |this, event: &MouseDownEvent, window, cx| {
                    let entries = this.file_menu(&menu_file, cx);
                    this.show_menu(&format!("file:{}", menu_file.key), entries, event.position, Anchor::TopLeft, window, cx);
                }),
            )
            .into_any_element()
    }

    /// The list itself: every row on screen and no more. A working tree with thousands of
    /// changes drew every row of every section on every frame before this, which is what made
    /// the panel unusable on one.
    fn render_changes(&mut self, colors: &ThemeColors, _: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        self.changes_rows(cx);
        if self.is_visible("changes") && self.file_count() == 0 {
            return div()
                .flex()
                .flex_col()
                .items_center()
                .gap(px(2.))
                .px(px(12.))
                .py(px(24.))
                .text_size(typography::text_sm())
                .child(div().text_color(colors.muted_foreground).child("Working tree clean"))
                .child(div().text_color(colors.subtle_foreground).child("Edit something and it will show up here."))
                .into_any_element();
        }
        // A repository's section of the multi-repository panel has no height of its own to
        // scroll in -- the workspace panel scrolls every section together -- so it shows the
        // first rows and says how many it is holding back.
        if self.embedded {
            let shown = self.rows.len().min(EMBEDDED_ROWS);
            let mut rows: Vec<ChangeRow> = self.rows[..shown].to_vec();
            let held = self.rows[shown..].iter().filter(|row| matches!(row, ChangeRow::File { .. })).count();
            if held > 0 {
                rows.push(ChangeRow::More(held));
            }
            return div()
                .flex()
                .flex_col()
                .w_full()
                .min_w_0()
                .pb(metrics::sidebar_inset())
                .children(rows.iter().map(|row| self.render_change_row(row, colors, cx)))
                .into_any_element();
        }
        ui::with_scrollbar_on(
            gpui::uniform_list("git-changes", self.rows.len(), cx.processor(Self::render_change_rows))
                .track_scroll(&self.changes_scroll)
                .flex_1()
                .pb(metrics::sidebar_inset()),
            ui::Scrollbar::uniform("git-changes-scrollbar", &self.changes_scroll).flush(),
            ui::Plane::Page,
        )
        .into_any_element()
    }

    /// The Changes toolbar's Compare button.
    fn render_compare_button(&self, cx: &mut Context<Self>) -> AnyElement {
        Button::icon("git-compare", IconName::GitDiff)
            .size(ButtonSize::Small)
            .tooltip("Compare")
            .on_click(cx.listener(|this, event: &ClickEvent, window, cx| {
                let entries = this.compare_menu(cx);
                this.show_menu("git-compare", entries, below(event), Anchor::TopRight, window, cx);
            }))
            .into_any_element()
    }

    fn render_history(&self, now: i64, colors: &ThemeColors, cx: &mut Context<Self>) -> impl IntoElement {
        let (ahead, _) = self.ahead_behind();
        let query = self.history_filter_input.read(cx).text().trim().to_lowercase();
        let commits: Vec<&Commit> = self
            .commits
            .iter()
            .filter(|commit| {
                query.is_empty()
                    || matches_query(
                        &query,
                        [commit.summary.as_str(), commit.description.as_deref().unwrap_or(""), commit.author.as_str(), commit.email.as_str(), commit.hash.as_str()],
                    )
            })
            .collect();
        let count = commits.len();
        let rows = commits.into_iter().enumerate().map(|(index, commit)| {
            let unpushed = query.is_empty() && index < ahead;
            let selected = self.open_commit.as_deref() == Some(commit.hash.as_str());
            let hash = commit.hash.clone();
            let base = commit.hash.clone();
            let open = commit.clone();
            let expanded = selected.then(|| {
                let totals = self.open_commit_totals;
                div()
                    .mt(px(8.))
                    .flex()
                    .flex_col()
                    .children(commit.description.as_deref().map(str::trim).filter(|text| !text.is_empty()).map(|description| {
                        div()
                            .mb(px(8.))
                            .text_size(typography::text_sm())
                            .line_height(px(16.))
                            .text_color(colors.muted_foreground)
                            .line_clamp(6)
                            .child(description.to_string())
                    }))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(6.))
                            .text_size(typography::text_caption())
                            .text_color(colors.subtle_foreground)
                            .children(totals.map(|totals| {
                                div().flex_none().child(format!("{} file{}", totals.files, if totals.files == 1 { "" } else { "s" }))
                            }))
                            .children(totals.and_then(|totals| diff_numbers(totals.additions, totals.deletions, colors)))
                            .child(
                                div()
                                    .ml_auto()
                                    .flex()
                                    .flex_none()
                                    .items_center()
                                    .gap(px(2.))
                                    .child(div().font_family(typography::MONO_FONT).child(short_hash(&commit.hash).to_string()))
                                    .child(row_button(format!("copy-{hash}"), IconName::Copy, "Copy commit hash", cx, move |this, _, _, cx| {
                                        this.copy(hash.clone(), cx)
                                    }))
                                    .child(row_button(
                                        format!("branch-{base}"),
                                        IconName::GitBranch,
                                        "New branch from this commit",
                                        cx,
                                        move |this, _, window, cx| this.start_branch_draft(Some(base.clone()), window, cx),
                                    )),
                            ),
                    )
            });
            let dot = div().flex_none().size(px(6.)).rounded_full().bg(colors.primary);
            let copy_hash = commit.hash.clone();
            let branch_base = commit.hash.clone();
            let actions = div()
                .flex()
                .items_center()
                .gap(px(2.))
                .child(row_button(format!("hover-copy-{}", commit.hash), IconName::Copy, "Copy commit hash", cx, move |this, _, _, cx| this.copy(copy_hash.clone(), cx)))
                .child(row_button(format!("hover-branch-{}", commit.hash), IconName::GitBranch, "New branch from this commit", cx, move |this, _, window, cx| {
                    this.start_branch_draft(Some(branch_base.clone()), window, cx)
                }));
            let item = ui::SidebarListItem::new(SharedString::from(format!("commit-{}-item", commit.hash)), commit.summary.clone())
                .leading(ui::Avatar::new(&commit.author).size(px(16.)).image(git_diff::avatar::author_avatar(&commit.email, cx)))
                .indicator(unpushed.then_some(dot))
                .detail(commit.author.clone())
                .trailing(model::relative_date(&commit.date, now))
                .hover_trailing(actions)
                .active(selected);
            div()
                .id(SharedString::from(format!("commit-{}", commit.hash)))
                .flex()
                .flex_col()
                .w_full()
                .flex_none()
                .on_drag(self.commit_drag(&commit), |dragged, _, _, cx| dragged.preview(cx))
                .on_click(cx.listener(move |this, _, _, cx| this.open_commit(&open, cx)))
                .child(item)
                .children(expanded.map(|expanded| div().pl(px(22.)).pr(px(6.)).pb(px(6.)).child(expanded)))
                .into_any_element()
        });
        let accent = colors.accent;
        let hover = colors.foreground;
        let searching = !query.is_empty();
        div()
            .flex()
            .flex_col()
            .children(rows)
            .when(count == 0, |this| {
                this.child(
                    caption(if searching { "No matching commits" } else { "No commits yet" }, colors)
                        .py(px(16.))
                        .text_center()
                        .text_size(typography::text_sm()),
                )
            })
            .when(self.has_more_commits && !searching, |this| {
                this.child(
                    div()
                        .id("git-load-more")
                        .mt(px(4.))
                        .py(px(6.))
                        .rounded(metrics::radius_md())
                        .text_center()
                        .text_size(typography::text_sm())
                        .text_color(colors.subtle_foreground)
                        .hover(move |style| style.bg(accent).text_color(hover))
                        .child("Load older commits")
                        .on_click(cx.listener(|this, _, _, cx| this.load_more_commits(cx))),
                )
            })
    }

    fn render_branch_draft(&self, colors: &ThemeColors, cx: &mut Context<Self>) -> Option<AnyElement> {
        let draft = self.branch_draft.as_ref()?;
        let current = self.branch();
        let from = draft.base.as_deref().map(|base| if base.len() == 40 { short_hash(base) } else { base }).unwrap_or(current);
        Some(
            div()
                .flex()
                .flex_col()
                .gap(px(6.))
                .px(px(12.))
                .py(px(6.))
                .child(caption(format!("New branch from {from}"), colors))
                .child(self.branch_name_input.clone())
                .child(
                    div()
                        .flex()
                        .justify_end()
                        .gap(px(4.))
                        .child(Button::new("git-branch-cancel", "Cancel").variant(ButtonVariant::Ghost).size(ButtonSize::Small).on_click(cx.listener(|this, _, _, cx| {
                            this.branch_draft = None;
                            cx.notify();
                        })))
                        .child(
                            Button::new("git-branch-create", "Create")
                                .variant(ButtonVariant::Accent)
                                .size(ButtonSize::Small)
                                .disabled(self.branch_name_input.read(cx).text().trim().is_empty())
                                .on_click(cx.listener(|this, _, _, cx| this.create_branch_from_draft(cx))),
                        ),
                )
                .into_any_element(),
        )
    }

    fn render_draft(&self, kind: DraftKind, colors: &ThemeColors, cx: &mut Context<Self>) -> impl IntoElement {
        let title = match kind {
            DraftKind::Worktree => "New worktree".to_string(),
            DraftKind::Remote => "Add remote".to_string(),
            DraftKind::Tag => format!("Tag the current commit on {}", if self.branch().is_empty() { "HEAD" } else { self.branch() }),
        };
        let first_empty = self.draft_first.read(cx).text().trim().is_empty();
        let second_empty = self.draft_second.read(cx).text().trim().is_empty();
        let ready = !first_empty && (kind != DraftKind::Remote || !second_empty);
        div()
            .flex()
            .flex_col()
            .gap(px(6.))
            .px(px(4.))
            .pt(px(4.))
            .pb(px(10.))
            .child(caption(title, colors).px(px(4.)))
            .child(self.draft_first.clone())
            .child(self.draft_second.clone())
            .child(
                div()
                    .flex()
                    .justify_end()
                    .gap(px(4.))
                    .child(
                        Button::new("git-draft-cancel", "Cancel")
                            .variant(ButtonVariant::Ghost)
                            .size(ButtonSize::Small)
                            .on_click(cx.listener(|this, _, _, cx| this.cancel_draft(cx))),
                    )
                    .child(
                        Button::new("git-draft-create", if kind == DraftKind::Remote { "Add" } else { "Create" })
                            .variant(ButtonVariant::Accent)
                            .size(ButtonSize::Small)
                            .disabled(!ready)
                            .on_click(cx.listener(|this, _, _, cx| this.submit_draft(cx))),
                    ),
            )
    }
}

impl GitPanel {
    /// One repository's section of a multi-repository Source Control: its branch bar and
    /// sync button, commit box, toolbar and changes, at their natural height (the workspace
    /// panel scrolls all sections together).
    pub(crate) fn render_embedded_body(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let colors = cx.theme().colors.clone();
        match &self.repo {
            RepoState::Ready(_) if self.tree.is_some() => {
                let identity = self.render_identity(&colors, cx).into_any_element();
                let branch_draft = self.render_branch_draft(&colors, cx);
                let composer = self.render_composer(&colors, cx).into_any_element();
                let toolbar = self.render_changes_toolbar(cx).into_any_element();
                let changes = self.render_changes(&colors, window, cx).into_any_element();
                let draft = self.draft.map(|kind| self.render_draft(kind, &colors, cx).into_any_element());
                div()
                    .flex()
                    .flex_col()
                    .w_full()
                    .min_w_0()
                    .pb(px(4.))
                    .child(identity)
                    .children(branch_draft)
                    .child(composer)
                    .child(toolbar)
                    .child(div().flex().flex_col().w_full().min_w_0().overflow_x_hidden().child(changes))
                    .children(draft.map(|draft| div().flex_none().px(px(8.)).child(draft)))
                    .into_any_element()
            }
            RepoState::Missing { error } => div()
                .px(px(12.))
                .py(px(6.))
                .text_size(typography::text_caption())
                .text_color(colors.subtle_foreground)
                .child(error.clone().unwrap_or_else(|| "Not a Git repository".into()))
                .into_any_element(),
            _ => div()
                .px(px(12.))
                .py(px(6.))
                .text_size(typography::text_caption())
                .text_color(colors.subtle_foreground)
                .child("Loading Git status…")
                .into_any_element(),
        }
    }
}

impl Render for GitPanel {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let colors = cx.theme().colors.clone();
        // A section of the workspace's Source Control draws only its body; the workspace
        // panel draws every repository's section when there is more than one.
        if self.embedded {
            let body = self.render_embedded_body(window, cx);
            return div()
                .id("git-panel-section")
                .track_focus(&self.focus_handle)
                .flex()
                .flex_col()
                .w_full()
                .min_w_0()
                .child(body)
                .children(self.open_menu.as_ref().map(|menu| menu.render()));
        }
        let body = if self.is_multi() {
            self.render_multi(window, cx)
        } else { match &self.repo {
            RepoState::Missing { error } => {
                let missing = self.render_missing(error.clone(), cx);
                div().flex().flex_col().flex_1().min_h_0().child(self.render_title_only(cx)).child(missing).into_any_element()
            }
            RepoState::Ready(_) if self.tree.is_some() => {
                let title = self.render_title_only(cx).into_any_element();
                let identity = self.render_identity(&colors, cx).into_any_element();
                let branch_draft = self.render_branch_draft(&colors, cx);
                let changes = self.render_changes_section(&colors, window, cx).into_any_element();
                let draft = self.draft.map(|kind| self.render_draft(kind, &colors, cx).into_any_element());
                let footer = self.render_footer(&colors, cx).into_any_element();
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_h_0()
                    .child(title)
                    .child(identity)
                    .children(branch_draft)
                    .child(changes)
                    .children(draft.map(|draft| div().flex_none().px(px(8.)).child(draft)))
                    .child(footer)
                    .into_any_element()
            }
            _ => div()
                .flex()
                .flex_col()
                .flex_1()
                .min_h_0()
                .child(self.render_title_only(cx))
                .child(
                    div()
                        .flex()
                        .flex_1()
                        .items_center()
                        .justify_center()
                        .text_size(typography::text_sm())
                        .text_color(colors.subtle_foreground)
                        .child("Loading Git status…"),
                )
                .into_any_element(),
        } };
        div()
            .id("git-panel")
            .track_focus(&self.focus_handle)
            // No fill of its own: it sits on the sidebar like the other tools. A surface fill
            // made it a darker box than Files with glass on, where surface is the more opaque.
            .flex()
            .flex_col()
            .flex_1()
            .size_full()
            .min_h_0()
            .min_w_0()
            .child(body)
            .children(self.open_menu.as_ref().map(|menu| menu.render()))
    }
}
