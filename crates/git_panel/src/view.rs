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
    DraftKind, GitPanel, PanelTab, RepoState, Section,
    model::{self, ChangeFile, can_discard, filter_files, plural, short_hash, status_letter},
    repository::{FileStatus, RemoteOp},
};

/// The rows a section shows before its changes scroll in place, until its edge is dragged. An
/// ordinary set of changes is all there to read; only a long one is cut, so the repositories
/// below it stay within reach.
const SECTION_AUTO_ROWS: usize = 20;

/// How tall the first one or two file changes of a section are: shrinking a dragged section stops
/// there. Scaled; divide
/// by the zoom before mixing with the unscaled stored heights.
pub(crate) fn section_changes_height(rows: &[ChangeRow]) -> gpui::Pixels {
    // With a single change the row fits, and an empty repository keeps a small strip for its
    // message.
    let mut files = 0;
    let mut shown = 0;
    for row in rows {
        shown += 1;
        if matches!(row, ChangeRow::File { .. }) {
            files += 1;
            if files == 2 {
                break;
            }
        }
    }
    if files == 0 {
        return px(72.);
    }
    metrics::list_row() * shown + metrics::sidebar_inset()
}

/// How the changes list is laid out inside its panel.
#[derive(Clone, Copy, PartialEq, Eq)]
enum ChangesLayout {
    /// The single repository panel: the list is the whole remaining pane and virtualised.
    Panel,
    /// A multi-repository section that has not been dragged: its rows cap their own height and
    /// scroll, so a short repository hugs its content and a long one stops growing.
    SectionAuto,
    /// A multi-repository section with a dragged height: the rows take the room the chrome
    /// above them leaves and scroll it.
    SectionBounded,
}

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
            .gap(metrics::space_sm())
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
            item = item.trailing(div().flex().items_center().gap(metrics::space()).text_size(typography::text_caption()).children(self.meta));
        }
        if !self.actions.is_empty() {
            item = item.hover_trailing(div().flex().items_center().gap(metrics::space_xs()).children(self.actions));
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
            .map(|this| match self.tab {
                PanelTab::Changes => this
                    .child(self.render_tab_strip(Some(self.render_changes_actions(cx)), cx))
                    .children(self.render_changes_filter(cx))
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
                            .child(self.render_changes(colors, window, cx, ChangesLayout::Panel)),
                    ),
                PanelTab::History => {
                    let query = self.history_filter_input.read(cx).text().trim().to_lowercase();
                    let body = self.history_body(&query, false, cx);
                    let open = self.history_filter_is_open(cx);
                    let search = Button::icon("git-history-filter", IconName::Filter)
                        .size(ButtonSize::XSmall)
                        .active(open)
                        .tooltip(if open { "Hide search" } else { "Search commits" })
                        .on_click(cx.listener(|panel, _, window, cx| panel.toggle_history_filter(window, cx)));
                    let filter = open.then(|| {
                        div()
                            .flex()
                            .flex_none()
                            .items_center()
                            .h(px(28.))
                            .px(metrics::sidebar_inset() + px(6.))
                            .child(self.history_filter_input.clone())
                    });
                    this.child(self.render_tab_strip(Some(search.into_any_element()), cx))
                        .children(filter)
                        .child(self.render_history(body.rows, body.empty, cx))
                }
            })
    }

    /// The strip under the commit box: the panel's two lists, and the buttons belonging to
    /// whichever is in front.
    fn render_tab_strip(&self, trailing: Option<AnyElement>, cx: &mut Context<Self>) -> impl IntoElement {
        let mut triggers = vec![ui::TabsTrigger::new(PanelTab::Changes.key(), "Changes").count(self.file_count())];
        if self.is_visible("history") {
            triggers.push(ui::TabsTrigger::new(PanelTab::History.key(), "History"));
        }
        let tabs = ui::Tabs::new("git-tabs", triggers, self.tab.key())
            .size(ui::TabsSize::Small)
            .natural()
            .on_change(cx.listener(|this, value: &SharedString, _, cx| {
                let tab = if value.as_ref() == PanelTab::History.key() { PanelTab::History } else { PanelTab::Changes };
                this.show_tab(tab, cx);
            }));
        div()
            .flex()
            .flex_none()
            .items_center()
            .gap(metrics::space_xs())
            .h(bar_height())
            .pl(metrics::space_md())
            .pr(metrics::space_md())
            .child(tabs)
            .child(div().flex_1().min_w_0())
            .children(trailing)
    }

    /// The History tab's commits, scrolling under the strip.
    fn render_history(&self, rows: Vec<AnyElement>, empty: EmptyState, cx: &mut Context<Self>) -> AnyElement {
        if rows.is_empty() {
            return div().flex().flex_1().items_center().justify_center().p(metrics::space_xl()).child(empty).into_any_element();
        }
        let list = div()
            .id("git-history-list")
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .min_w_0()
            .overflow_y_scroll()
            .track_scroll(&self.history_scroll)
            .px(metrics::sidebar_inset())
            .pb(metrics::space_md())
            .gap(metrics::space_xs())
            .children(rows);
        ui::faded_scroll(list, &self.history_scroll, ui::plane_color(ui::Plane::Page, cx), cx).flex_1().into_any_element()
    }

    /// The Changes buttons: the filter behind its button, then Compare.
    fn render_changes_actions(&self, cx: &mut Context<Self>) -> AnyElement {
        let open = self.filter_is_open(cx);
        let filter = Button::icon("git-filter", IconName::Filter)
            .size(ButtonSize::Small)
            .plane(Plane::Page)
            .active(open)
            .tooltip(if open { "Hide filter" } else { "Filter changes" })
            .on_click(cx.listener(|this, _: &ClickEvent, window, cx| this.toggle_filter(window, cx)))
            .into_any_element();
        div().flex().flex_none().items_center().gap(metrics::space_xs()).child(filter).child(self.render_compare_button(cx)).into_any_element()
    }

    /// The Changes filter field, under the strip while it is open.
    fn render_changes_filter(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        self.filter_is_open(cx).then(|| self.render_toolbar(self.filter_input.clone(), None).into_any_element())
    }

    /// The bar over the list in a multi-repository section: the file count, the filter behind
    /// its button, then Compare.
    fn render_changes_toolbar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let open = self.filter_is_open(cx);
        let filter = Button::icon("git-filter", IconName::Filter)
            .size(ButtonSize::Small)
            .plane(Plane::Page)
            .active(open)
            .tooltip(if open { "Hide filter" } else { "Filter changes" })
            .on_click(cx.listener(|this, _: &ClickEvent, window, cx| this.toggle_filter(window, cx)))
            .into_any_element();
        let trailing = div().flex().flex_none().items_center().gap(metrics::space_xs()).child(filter).child(self.render_compare_button(cx));
        match open {
            true => self.render_toolbar(self.filter_input.clone(), Some(trailing.into_any_element())).into_any_element(),
            false => div()
                .flex()
                .flex_none()
                .items_center()
                .gap(metrics::space_xs())
                .h(bar_height())
                .pl(metrics::space_lg())
                .pr(metrics::space_md())
                .child(div().flex_1().min_w_0().text_size(typography::text_caption()).text_color(cx.theme().colors.subtle_foreground).child(plural(self.file_count(), "change")))
                .child(trailing)
                .into_any_element(),
        }
    }

    /// The header before there are sections (no repository yet, still loading): the tool's
    /// name, so the sidebar's tools all start the same way.
    fn render_title_only(&mut self, cx: &mut Context<Self>) -> impl IntoElement {
        let more = self.render_more_button(cx);
        ui::PanelHeader::new("Source Control").more(more)
    }

    /// The header of a single repository: the branch is the tool's name here, so the row carries
    /// the branch selector, the remote control and the actions, and the panel spends no second
    /// row on a title that only repeats the rail.
    fn render_single_repo_header(&self, colors: &ThemeColors, cx: &mut Context<Self>) -> impl IntoElement {
        let more = self.render_more_button(cx);
        ui::PanelHeader::new("Source Control")
            .title(self.render_branch_chip(colors, cx))
            .trailing(self.render_sync_button(cx))
            .more(more)
    }

    /// The branch selector: the repository, the branch it is on, and the menu that switches it.
    fn render_branch_chip(&self, colors: &ThemeColors, cx: &mut Context<Self>) -> impl IntoElement {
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
            .gap(metrics::space())
            .h(metrics::chrome_control())
            .px(metrics::space())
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
        context
    }

    /// A repository's own bar, for a section of a multi-repository panel: the branch selector
    /// and the remote control, where the single-repository panel puts both in its header.
    fn render_identity(&self, colors: &ThemeColors, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .flex()
            .flex_none()
            .items_center()
            .gap(metrics::space_xs())
            .h(bar_height())
            .px(metrics::space_md())
            .child(self.render_branch_chip(colors, cx))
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
        div().flex_none().px(metrics::space_md()).pt(metrics::space_sm()).pb(metrics::space_md()).child(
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
                        .pt(metrics::space_md())
                        .pb(metrics::space_sm())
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
                        .gap(metrics::space())
                        .pl(px(10.))
                        .pr(metrics::space_sm())
                        .pb(metrics::space_sm())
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
                                .gap(metrics::space())
                                .overflow_hidden()
                                .child(caption(scope.label(), colors).flex_none())
                                .when(self.composer_width.get() >= 230., |this| this.children(diff_numbers(additions, deletions, colors))),
                        )
                        // Commit and the menu chevron as one split button. Commit can be unavailable
                        // while the menu is not (with a message typed and nothing staged, Stage All &
                        // Commit still works), which the split half allows for.
                        .child(
                            Button::new("git-commit", if self.committing { "Committing…" } else { "Commit" })
                                .variant(ButtonVariant::Accent)
                                .size(ButtonSize::Small)
                                .tooltip("Commit")
                                .shortcut("⌘↵")
                                .disabled(!can_commit)
                                .on_click(cx.listener(|this, _, _, cx| this.commit(false, false, cx)))
                                .split("git-commit-menu", "More commit options", cx.listener(|this, event: &ClickEvent, window, cx| {
                                    let entries = this.commit_menu(cx);
                                    this.show_menu("git-commit", entries, below(event), Anchor::TopRight, window, cx);
                                })),
                        ),
                ),
        )
    }

    fn render_toolbar(&self, input: gpui::Entity<ui::TextInput>, trailing: Option<AnyElement>) -> impl IntoElement {
        div()
            .flex()
            .flex_none()
            .items_center()
            .gap(metrics::space_xs())
            .h(bar_height())
            .pl(metrics::space_lg())
            .pr(metrics::space_md())
            .child(div().flex_1().min_w_0().child(input))
            .children(trailing)
    }

    /// The buttons a section header shows on hover.
    ///
    /// Each one looks its files up when it is pressed rather than carrying a copy of them: the
    /// header is drawn every frame, and a copy of a section meant copying every changed file in
    /// it, three times over, sixty times a second.
    fn section_actions(&self, section: Section, cx: &mut Context<Self>) -> Vec<AnyElement> {
        match section {
            Section::Conflicts => {
                vec![
                    row_button("git-resolve-all", IconName::Plus, "Mark all resolved", cx, move |this, _, _, cx| {
                        let all = this.groups.conflicts().to_vec();
                        this.stage_checked(all, cx)
                    })
                    .into_any_element(),
                ]
            }
            Section::Staged => {
                vec![
                    row_button("git-review-staged", IconName::GitDiff, "Review staged", cx, |this, _, _, cx| this.view_all(git_diff::Scope::Staged, cx))
                        .into_any_element(),
                    row_button("git-unstage-all", IconName::Minus, "Unstage all", cx, move |this, _, _, cx| {
                        let all = this.groups.staged.clone();
                        this.set_staged(all, false, cx)
                    })
                    .into_any_element(),
                ]
            }
            Section::Changes => {
                vec![
                    row_button("git-stash-all", IconName::Stack, "Stash all", cx, |this, _, _, cx| this.stash("WIP from sidebar".into(), None, cx))
                        .into_any_element(),
                    row_button("git-discard-all", IconName::ArrowCounterClockwise, "Discard all", cx, move |this, event, window, cx| {
                        let discardable: Vec<ChangeFile> = this.groups.split_unstaged().0.iter().filter(|file| can_discard(file)).cloned().collect();
                        this.confirm_discard(discardable, (below(event), Anchor::TopRight), window, cx)
                    })
                    .into_any_element(),
                    row_button("git-stage-all", IconName::Plus, "Stage all", cx, move |this, _, _, cx| {
                        let all = this.groups.split_unstaged().0.to_vec();
                        this.stage_checked(all, cx)
                    })
                    .into_any_element(),
                ]
            }
            Section::Untracked => {
                vec![
                    row_button("git-stage-untracked", IconName::Plus, "Stage all", cx, move |this, _, _, cx| {
                        let all = this.groups.split_unstaged().1.to_vec();
                        this.stage_checked(all, cx)
                    })
                    .into_any_element(),
                ]
            }
        }
    }

    pub(crate) fn section_title(section: Section) -> &'static str {
        match section {
            Section::Conflicts => "Conflicts",
            Section::Staged => "Staged",
            Section::Changes => "Changes",
            Section::Untracked => "Untracked",
        }
    }

    fn section_count(&self, section: Section) -> usize {
        match section {
            Section::Conflicts => self.groups.conflicts().len(),
            Section::Staged => self.groups.staged.len(),
            Section::Changes => self.groups.split_unstaged().0.len(),
            Section::Untracked => self.groups.split_unstaged().1.len(),
        }
    }

    /// A section's caption, there only when the panel has more than one group. It tells the
    /// groups apart, carries the section's actions on hover, and folds its group on a click so a
    /// long list can be put aside to reach the one under it.
    fn stage_drop(&self, staged: bool, content: AnyElement, cx: &mut Context<Self>) -> AnyElement {
        let Some((target, eligible)) = &self.stage_drag else { return content };
        if *target != staged || !cx.has_active_drag() { return content; }
        let eligible = eligible.clone();
        div().id(if staged { "git-drop-stage" } else { "git-drop-unstage" })
            .rounded(metrics::radius_md())
            .drag_over::<ui::DraggedResource>(move |style, drag, _, cx| {
                if drag == &eligible { style.bg(cx.theme().colors.primary_soft) } else { style }
            })
            .on_drop(cx.listener(move |this, drag: &ui::DraggedResource, _, cx| {
                this.stage_drag = None;
                let files = if staged { &this.groups.unstaged } else { &this.groups.staged };
                let Some(file) = files.iter().find(|file| file.status != FileStatus::Conflicted && !this.busy_keys.contains(&file.key)
                    && this.diff_drag(file).as_ref() == Some(drag)).cloned() else { return };
                if staged { this.stage_checked(vec![file], cx); } else { this.set_staged(vec![file], false, cx); }
            }))
            .child(content).into_any_element()
    }

    fn render_section_header(&self, section: Section, collapsed: bool, cx: &mut Context<Self>) -> AnyElement {
        let title = Self::section_title(section);
        let actions = self.section_actions(section, cx);
        let mut header = ui::SectionHeader::new(SharedString::from(format!("git-section-{title}")), title, !collapsed)
            .count(self.section_count(section))
            .on_toggle(cx.listener(move |this, _, _, cx| this.toggle_section(section, cx)));
        if !actions.is_empty() {
            header = header.trailing(div().flex().items_center().gap(metrics::space_xs()).children(actions));
        }
        let header = header.into_any_element();
        match section {
            Section::Staged => self.stage_drop(true, header, cx),
            Section::Changes => self.stage_drop(false, header, cx),
            _ => header,
        }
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
            Section::Changes => "changes",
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
        let panel = &*self;
        range.filter_map(|index| panel.rows.get(index)).map(|row| panel.render_change_row(row, &colors, cx)).collect()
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
                    this.confirm_discard(vec![target.clone()], (below(event), Anchor::TopRight), window, cx)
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
            .when_some(dragged, |row, dragged| {
                let panel = cx.weak_entity();
                let eligible = file.status != FileStatus::Conflicted && !self.busy_keys.contains(&file.key);
                row.on_drag(dragged, move |dragged, _, _, cx| {
                    panel.update(cx, |panel, cx| {
                        panel.stage_drag = eligible.then(|| (!staged, dragged.clone()));
                        cx.notify();
                    }).ok();
                    dragged.preview(cx)
                })
            })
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
    fn render_changes(&mut self, _colors: &ThemeColors, _: &mut Window, cx: &mut Context<Self>, layout: ChangesLayout) -> AnyElement {
        self.changes_rows(cx);
        let missing = [Section::Staged, Section::Changes].into_iter()
            .filter(|section| self.stage_drag.as_ref().is_some_and(|(staged, _)| *staged == (*section == Section::Staged)) && !self.rows.iter().any(|row| matches!(row, ChangeRow::Header(current) if current == section)))
            .filter(|section| if *section == Section::Staged { !self.groups.unstaged.is_empty() } else { !self.groups.staged.is_empty() })
            .collect::<Vec<_>>();
        let targets = missing.into_iter().map(|section| {
            let label = if section == Section::Staged { "Drop to stage" } else { "Drop to unstage" };
            let content = div().px(metrics::space_md()).h(metrics::control_md()).flex().items_center().text_size(typography::text_sm()).child(label);
            self.stage_drop(section == Section::Staged, content.into_any_element(), cx)
        }).collect::<Vec<_>>();
        if self.is_visible("changes") && self.file_count() == 0 {
            return EmptyState::new("Working tree clean")
                .icon(IconName::GitBranch)
                .message("Edit something and it will show up here.")
                .into_any_element();
        }
        // A repository's section of the multi-repository panel scrolls its own changes, under a
        // height that fits the content up to `SECTION_AUTO_ROWS` until the user drags the
        // section's edge. The list is virtualised either way: a section that has been dragged
        // tall must reach every row of a tree with thousands of changes.
        if layout != ChangesLayout::Panel {
            let list_id = SharedString::from(format!("git-changes-{}", self.root.display()));
            let auto = metrics::list_row() * self.rows.len().min(SECTION_AUTO_ROWS) + metrics::sidebar_inset();
            let list = ui::with_scrollbar_on(
                gpui::uniform_list(list_id.clone(), self.rows.len(), cx.processor(Self::render_change_rows))
                    .track_scroll(&self.section_scroll)
                    .flex_1()
                    .pb(metrics::sidebar_inset()),
                ui::Scrollbar::uniform(SharedString::from(format!("{list_id}-scrollbar")), &self.section_scroll).flush(),
                ui::Plane::Page,
            );
            return div()
                .relative()
                .flex()
                .flex_col()
                .w_full()
                .min_w_0()
                .min_h_0()
                // A file dragged toward an edge scrolls the section's own list, so a stage or
                // unstage header below the rows on screen can be reached.
                .child(ui::drag_scroll(&self.section_scroll.0.borrow().base_handle, false))
                .children(targets)
                .child(list)
                .when(layout == ChangesLayout::SectionAuto, |this| this.h(auto))
                .when(layout == ChangesLayout::SectionBounded, |this| this.flex_1())
                .into_any_element();
        }
        div().flex().flex_col().min_h_0().flex_1().relative()
            .child(ui::drag_scroll(&self.changes_scroll.0.borrow().base_handle, false))
            .children(targets).child(ui::with_scrollbar_on(
            gpui::uniform_list("git-changes", self.rows.len(), cx.processor(Self::render_change_rows))
                .track_scroll(&self.changes_scroll)
                .flex_1()
                .pb(metrics::sidebar_inset()),
            ui::Scrollbar::uniform("git-changes-scrollbar", &self.changes_scroll).flush(),
            ui::Plane::Page,
        ).flex_1())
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

    fn render_branch_draft(&self, colors: &ThemeColors, cx: &mut Context<Self>) -> Option<AnyElement> {
        let draft = self.branch_draft.as_ref()?;
        let current = self.branch();
        let from = draft.base.as_deref().map(|base| if base.len() == 40 { short_hash(base) } else { base }).unwrap_or(current);
        Some(
            div()
                .flex()
                .flex_none()
                .flex_col()
                .gap(metrics::space())
                .px(metrics::space_lg())
                .py(metrics::space())
                .child(caption(format!("New branch from {from}"), colors))
                .child(self.branch_name_input.clone())
                .child(
                    div()
                        .flex()
                        .justify_end()
                        .gap(metrics::space_sm())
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

    pub(crate) fn render_draft(&self, kind: DraftKind, colors: &ThemeColors, cx: &mut Context<Self>) -> impl IntoElement {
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
            .gap(metrics::space())
            .px(metrics::space_sm())
            .pt(metrics::space_sm())
            .pb(px(10.))
            .child(caption(title, colors).px(metrics::space_sm()))
            .child(self.draft_first.clone())
            .child(self.draft_second.clone())
            .child(
                div()
                    .flex()
                    .justify_end()
                    .gap(metrics::space_sm())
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
    pub(crate) fn render_embedded_body(&mut self, window: &mut Window, cx: &mut Context<Self>, section_height: Option<f32>) -> AnyElement {
        let colors = cx.theme().colors.clone();
        let bounded = section_height.is_some();
        let layout = if bounded { ChangesLayout::SectionBounded } else { ChangesLayout::SectionAuto };
        match &self.repo {
            RepoState::Ready(_) if self.tree.is_some() => {
                let identity = self.render_identity(&colors, cx).into_any_element();
                let branch_draft = self.render_branch_draft(&colors, cx);
                let composer = self.render_composer(&colors, cx).into_any_element();
                let toolbar = self.render_changes_toolbar(cx).into_any_element();
                let changes = self.render_changes(&colors, window, cx, layout).into_any_element();
                let draft = self.draft.filter(|kind| *kind == DraftKind::Worktree).map(|kind| self.render_draft(kind, &colors, cx).into_any_element());
                let min_height = self.section_min.clone();
                // The worktree form is part of the chrome: measured with it, so the section's
                // minimum reserves its room and the changes list keeps its one or two rows
                // while the form is open. Below the toolbar, above the files.
                let chrome = div()
                    .relative()
                    .flex()
                    .flex_none()
                    .flex_col()
                    .w_full()
                    .min_w_0()
                    .child(identity)
                    .children(branch_draft)
                    .child(composer)
                    .child(toolbar)
                    .children(draft.map(|draft| div().flex_none().px(metrics::space_md()).child(draft)))
                    .child(
                        gpui::canvas(
                            move |bounds, window, _| {
                                // Unscaled: bounds arrive at the zoom on screen, the stored
                                // section heights and this cell are kept at 100%.
                                let min = f32::from(bounds.size.height) / ui::scale::zoom()
                                    + crate::multi_repo::SECTION_RESIZE_HANDLE;
                                if (min_height.get() - min).abs() > 0.25 {
                                    min_height.set(min);
                                    // The height this frame was decided before the chrome was
                                    // measured; redraw so the clamp follows what it just grew
                                    // by (the branch draft opening, a taller commit box). It
                                    // converges: the chrome's height does not depend on the
                                    // section's, so the next frame measures the same.
                                    window.refresh();
                                }
                            },
                            |_, _, _, _| {},
                        )
                        .absolute()
                        .size_full(),
                    );
                div()
                    .flex()
                    .flex_col()
                    .w_full()
                    .min_w_0()
                    .min_h_0()
                    .when(bounded, |this| this.flex_1())
                    .pb(metrics::space_sm())
                    .child(chrome)
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .w_full()
                            .min_w_0()
                            .min_h_0()
                            .overflow_x_hidden()
                            .when(bounded, |this| this.flex_1())
                            .child(changes),
                    )
                    .into_any_element()
            }
            RepoState::Missing { error } => div()
                .px(metrics::space_lg())
                .py(metrics::space())
                .text_size(typography::text_caption())
                .text_color(colors.subtle_foreground)
                .child(error.clone().unwrap_or_else(|| "Not a Git repository".into()))
                .into_any_element(),
            _ => div()
                .px(metrics::space_lg())
                .py(metrics::space())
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
        if !cx.has_active_drag() { self.stage_drag = None; }
        // A section of the workspace's Source Control draws only its body; the workspace
        // panel draws every repository's section when there is more than one.
        if self.embedded {
            // Fresh rows before the height is clamped: the minimum reads the first one or two
            // file changes, and a change that landed since the last paint has to count now.
            self.changes_rows(cx);
            let height = self.effective_section_height();
            let body = self.render_embedded_body(window, cx, height);
            return div()
                .id("git-panel-section")
                .track_focus(&self.focus_handle)
                .flex()
                .flex_col()
                .w_full()
                .min_w_0()
                .min_h_0()
                .when(height.is_some(), |this| this.flex_1())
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
                let header = self.render_single_repo_header(&colors, cx).into_any_element();
                let branch_draft = self.render_branch_draft(&colors, cx);
                let changes = self.render_changes_section(&colors, window, cx).into_any_element();
                let draft = self.draft.filter(|kind| *kind == DraftKind::Worktree).map(|kind| self.render_draft(kind, &colors, cx).into_any_element());
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_h_0()
                    .child(header)
                    .children(branch_draft)
                    .child(changes)
                    .children(draft.map(|draft| div().flex_none().px(metrics::space_md()).child(draft)))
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
