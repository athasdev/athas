//! History, a tab of its own: every session, the ones you are working in and the ones you
//! archived, on two shelves of one page, with a search and filters for agent, project and age.
//!
//! The Sessions list shows what you are working in now. Everything else -- last month's chats,
//! the ones you archived -- used to be split between quick open's Agents section and an Archived
//! panel beside the sidebar. Both shelves are here now, under the same filters, with checkboxes
//! and one bar of actions for whatever is ticked.

use ui::CardFill as _;
use std::collections::HashSet;

use gpui::{
    AnyElement, App, Context, Entity, FocusHandle, Focusable, IntoElement, ParentElement, ScrollHandle, SharedString, Styled, Subscription, WeakEntity,
    Window, div, prelude::*,
};
use theme::ActiveTheme;
use ui::scale::px;
use ui::{
    Button, ButtonSize, ButtonTone, ButtonVariant, Checkbox, EmptyState, Icon, IconName, IconSize, InputAppearance, Select, SelectEvent, SelectOption,
    SidebarListItem, TextInput, TextInputEvent, WithScrollbar, metrics, typography,
};
use workspace::{Session, SessionId, WorkspaceState, now_ms, relative_time};

use crate::Workbench;

/// The resource kind of the History tab. Its id is the shelf it opens on: empty for History,
/// `archived` for Archived.
pub(crate) const RESOURCE_KIND: &str = "session-history";

/// The project filter's value for a chat that belongs to no project.
const NO_PROJECT: &str = "\u{1f}none";

const DAY_MS: u64 = 24 * 60 * 60 * 1000;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Shelf {
    History,
    Archived,
}

impl Shelf {
    fn key(self) -> &'static str {
        match self {
            Shelf::History => "history",
            Shelf::Archived => "archived",
        }
    }

    fn holds(self, session: &Session) -> bool {
        match self {
            Shelf::History => session.archived_at.is_none() && !session.is_unused(),
            Shelf::Archived => session.archived_at.is_some(),
        }
    }

    /// What the shelf orders by: archiving is the last thing that happened to an archived one.
    fn when(self, session: &Session) -> u64 {
        match self {
            Shelf::History => session.last_activity_at,
            Shelf::Archived => session.archived_at.unwrap_or(session.last_activity_at),
        }
    }
}

/// How far back the list reaches, and the headings it is cut into.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Age {
    Any,
    Day,
    Week,
    Month,
}

impl Age {
    const ALL: [Age; 4] = [Age::Any, Age::Day, Age::Week, Age::Month];

    fn key(self) -> &'static str {
        match self {
            Age::Any => "",
            Age::Day => "day",
            Age::Week => "week",
            Age::Month => "month",
        }
    }

    fn label(self) -> &'static str {
        match self {
            Age::Any => "Any time",
            Age::Day => "Last 24 hours",
            Age::Week => "Past week",
            Age::Month => "Past month",
        }
    }

    fn span(self) -> Option<u64> {
        match self {
            Age::Any => None,
            Age::Day => Some(DAY_MS),
            Age::Week => Some(7 * DAY_MS),
            Age::Month => Some(30 * DAY_MS),
        }
    }

    fn from_key(key: &str) -> Age {
        Age::ALL.into_iter().find(|age| age.key() == key).unwrap_or(Age::Any)
    }
}

/// The heading a session falls under, by how long ago it was last touched.
fn bucket(age_ms: u64) -> &'static str {
    match age_ms {
        age if age < DAY_MS => "Last 24 hours",
        age if age < 7 * DAY_MS => "Past week",
        age if age < 30 * DAY_MS => "Past month",
        _ => "Older",
    }
}

/// The filters' choices: the agents and projects the sessions use, so a filter never offers a
/// choice that would empty the list.
fn agent_options(state: &WorkspaceState) -> Vec<SelectOption> {
    let mut agents: Vec<&str> = state.sessions.iter().map(|session| session.agent.as_str()).collect();
    agents.sort_unstable();
    agents.dedup();
    let mut options = vec![SelectOption::new("", "All agents").icon(IconName::Sparkle)];
    options.extend(agents.into_iter().map(|agent| SelectOption::new(agent.to_string(), agent_ui::acp::agents::display_name(agent)).icon(agent_ui::model_vendor::provider_icon(agent))));
    options
}

fn project_options(state: &WorkspaceState) -> Vec<SelectOption> {
    let used: HashSet<Option<&workspace::ProjectId>> = state.sessions.iter().map(|session| session.project.as_ref()).collect();
    let mut options = vec![SelectOption::new("", "All projects").icon(IconName::Folder)];
    options.extend(
        state
            .projects
            .iter()
            .filter(|project| used.contains(&Some(&project.id)))
            .map(|project| SelectOption::new(project.id.0.clone(), project.name.clone()).icon(IconName::Folder)),
    );
    if used.contains(&None) {
        options.push(SelectOption::new(NO_PROJECT, "No project").icon(IconName::ChatBubbleText));
    }
    options
}

pub(crate) struct SessionHistoryView {
    workbench: WeakEntity<Workbench>,
    shelf: Shelf,
    search: Entity<TextInput>,
    agent: Entity<Select>,
    project: Entity<Select>,
    age: Entity<Select>,
    /// Ticked sessions, on whichever shelf is in front; switching shelves forgets them.
    selected: HashSet<SessionId>,
    scroll: ScrollHandle,
    /// The filters' choices as last given, so they are only replaced when they change.
    options: (Vec<SelectOption>, Vec<SelectOption>),
    _subscriptions: Vec<Subscription>,
}

impl Focusable for SessionHistoryView {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.search.focus_handle(cx)
    }
}

impl SessionHistoryView {
    /// `state` is the workbench's, handed in because the workbench is mid-update while it builds
    /// its tabs and cannot be read from here.
    pub(crate) fn new(workbench: &Entity<Workbench>, state: &WorkspaceState, archived: bool, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let search = cx.new(|cx| TextInput::new(window, cx).placeholder("Search sessions").appearance(InputAppearance::Search).leading_icon(IconName::Search).clearable());
        let options = (agent_options(state), project_options(state));
        let agent = cx.new(|cx| Select::new(options.0.clone(), "", cx).tooltip("Agent"));
        let project = cx.new(|cx| Select::new(options.1.clone(), "", cx).tooltip("Project"));
        let age = cx.new(|cx| Select::new(Age::ALL.into_iter().map(|age| SelectOption::new(age.key(), age.label())).collect(), "", cx).leading_icon(IconName::Clock).tooltip("Last active"));
        let changed = |this: &mut Self, _: Entity<Select>, event: &SelectEvent, cx: &mut Context<Self>| {
            if let SelectEvent::Changed(_) = event {
                this.scroll.set_offset(gpui::Point::default());
                cx.notify();
            }
        };
        let subscriptions = vec![
            cx.observe(workbench, |this, workbench, cx| this.refresh(&workbench, cx)),
            cx.subscribe(&search, |this, input, event: &TextInputEvent, cx| match event {
                TextInputEvent::Changed(_) => {
                    this.scroll.set_offset(gpui::Point::default());
                    cx.notify();
                }
                TextInputEvent::Cancelled => input.update(cx, |input, cx| input.set_text("", cx)),
                _ => {}
            }),
            cx.subscribe(&agent, changed),
            cx.subscribe(&project, changed),
            cx.subscribe(&age, changed),
        ];
        Self {
            workbench: workbench.downgrade(),
            shelf: if archived { Shelf::Archived } else { Shelf::History },
            search,
            agent,
            project,
            age,
            selected: HashSet::new(),
            scroll: ScrollHandle::new(),
            options,
            _subscriptions: subscriptions,
        }
    }

    /// The workbench changed: the filters' choices follow the sessions, and a tick on a session
    /// that left the shelf (deleted, archived, restored) is dropped.
    fn refresh(&mut self, workbench: &Entity<Workbench>, cx: &mut Context<Self>) {
        let state = &workbench.read(cx).state;
        let options = (agent_options(state), project_options(state));
        let shelf = self.shelf;
        let held: HashSet<SessionId> = state.sessions.iter().filter(|session| shelf.holds(session)).map(|session| session.id.clone()).collect();
        self.selected.retain(|id| held.contains(id));
        if options.0 != self.options.0 {
            self.agent.update(cx, |select, cx| select.set_options(options.0.clone(), cx));
        }
        if options.1 != self.options.1 {
            self.project.update(cx, |select, cx| select.set_options(options.1.clone(), cx));
        }
        self.options = options;
        cx.notify();
    }

    fn filtered(&self, cx: &App) -> bool {
        !self.search.read(cx).text().is_empty() || [&self.agent, &self.project, &self.age].iter().any(|select| !select.read(cx).value().is_empty())
    }

    fn clear_filters(&mut self, cx: &mut Context<Self>) {
        self.search.update(cx, |input, cx| input.set_text("", cx));
        for select in [&self.agent, &self.project, &self.age] {
            select.update(cx, |select, cx| select.set_value("", cx));
        }
        cx.notify();
    }

    fn show(&mut self, shelf: Shelf, cx: &mut Context<Self>) {
        if self.shelf != shelf {
            self.shelf = shelf;
            self.selected.clear();
            self.scroll.set_offset(gpui::Point::default());
            cx.notify();
        }
    }

    /// Opens a session from the list. An archived one is put back first: a session you are
    /// reading is not archived.
    fn open(&self, id: SessionId, window: &mut Window, cx: &mut App) {
        let restore = self.shelf == Shelf::Archived;
        self.workbench
            .update(cx, |this, cx| {
                if restore {
                    this.update_state(cx, |state| state.archive_session(&id, false));
                }
                this.open_session(id, window, cx);
            })
            .ok();
    }

    fn set_archived(&mut self, ids: Vec<SessionId>, archived: bool, cx: &mut Context<Self>) {
        if ids.is_empty() {
            return;
        }
        self.workbench
            .update(cx, |this, cx| {
                this.update_state(cx, |state| {
                    for id in &ids {
                        state.archive_session(id, archived);
                    }
                });
                if ids.len() > 1 {
                    notifications::info(cx, format!("{} {} sessions", if archived { "Archived" } else { "Restored" }, ids.len()));
                }
            })
            .ok();
        self.selected.clear();
        cx.notify();
    }

    /// Asks before throwing sessions away: deleting cannot be undone.
    fn confirm_delete(&mut self, ids: Vec<SessionId>, window: &mut Window, cx: &mut Context<Self>) {
        let Some(first) = ids.first().cloned() else { return };
        let message = match ids.len() {
            1 => {
                let title = self.workbench.upgrade().and_then(|workbench| workbench.read(cx).state.session(&first).map(|session| session.title.clone())).unwrap_or_default();
                format!("Delete \u{201c}{title}\u{201d}? This cannot be undone.")
            }
            count => format!("Delete {count} sessions? This cannot be undone."),
        };
        let title = if ids.len() == 1 { "Delete Session" } else { "Delete Sessions" };
        let workbench = self.workbench.clone();
        let view = cx.weak_entity();
        self.workbench
            .update(cx, move |this, cx| {
                let dialog = ui::AlertDialog::confirm(
                    title,
                    message,
                    ui::ConfirmOptions { confirm_label: "Delete".into(), destructive: true, ..Default::default() },
                    move |_, cx| {
                        workbench.update(cx, |this, cx| this.delete_sessions(&ids, cx)).ok();
                        view.update(cx, |view, cx| {
                            view.selected.clear();
                            cx.notify();
                        })
                        .ok();
                    },
                    cx,
                );
                this.open_modal(dialog, window, cx);
            })
            .ok();
    }

    fn render_toolbar(&self, counts: (usize, usize), cx: &mut Context<Self>) -> impl IntoElement {
        let tabs = ui::Tabs::new(
            "session-history-shelf",
            vec![ui::TabsTrigger::new(Shelf::History.key(), "History").count(counts.0), ui::TabsTrigger::new(Shelf::Archived.key(), "Archived").count(counts.1)],
            self.shelf.key(),
        )
        .size(ui::TabsSize::Medium)
        .natural()
        .on_change(cx.listener(|this, value: &SharedString, _, cx| {
            this.show(if value.as_ref() == Shelf::Archived.key() { Shelf::Archived } else { Shelf::History }, cx);
        }));
        div()
            .flex()
            .flex_none()
            .flex_wrap()
            .items_center()
            .gap(metrics::space_sm())
            .child(tabs)
            .child(div().flex_1())
            .child(div().w(px(220.)).child(self.search.clone()))
            .child(self.agent.clone())
            .child(self.project.clone())
            .child(self.age.clone())
    }

    /// The bar over the list while something is ticked: how many, and what to do with them.
    fn render_selection_bar(&self, picked: Vec<SessionId>, all: Vec<SessionId>, cx: &mut Context<Self>) -> impl IntoElement {
        let colors = cx.theme().colors.clone();
        let count = picked.len();
        let every = count > 0 && count == all.len();
        let shelf = self.shelf;
        let (archive_ids, delete_ids) = (picked.clone(), picked);
        div()
            .flex()
            .flex_none()
            .items_center()
            .gap(metrics::space_sm())
            .h(metrics::control_md())
            .px(metrics::space_sm())
            .child(Checkbox::new("session-history-all", every).on_change({
                let view = cx.weak_entity();
                move |checked, _, cx| {
                    let all = all.clone();
                    view.update(cx, |view, cx| {
                        view.selected = if checked { all.into_iter().collect() } else { HashSet::new() };
                        cx.notify();
                    })
                    .ok();
                }
            }))
            .child(div().text_size(typography::text_sm()).text_color(colors.muted_foreground).child(format!("{count} selected")))
            .child(div().flex_1())
            .child(
                Button::new("session-history-archive", if shelf == Shelf::Archived { "Restore" } else { "Archive" })
                    .leading_icon(if shelf == Shelf::Archived { IconName::ArrowCounterClockwise } else { IconName::Archive })
                    .variant(ButtonVariant::Ghost)
                    .size(ButtonSize::Small)
                    .on_click(cx.listener(move |this, _, _, cx| this.set_archived(archive_ids.clone(), shelf == Shelf::History, cx))),
            )
            .child(
                Button::new("session-history-delete", "Delete")
                    .leading_icon(IconName::Trash)
                    .variant(ButtonVariant::Ghost)
                    .tone(ButtonTone::Danger)
                    .size(ButtonSize::Small)
                    .on_click(cx.listener(move |this, _, window, cx| this.confirm_delete(delete_ids.clone(), window, cx))),
            )
            .child(
                Button::icon("session-history-unselect", IconName::X)
                    .variant(ButtonVariant::Ghost)
                    .size(ButtonSize::Small)
                    .tooltip("Clear selection")
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.selected.clear();
                        cx.notify();
                    })),
            )
    }

    fn render_row(&self, session: &Session, project: Option<String>, now: u64, cx: &mut Context<Self>) -> AnyElement {
        let colors = cx.theme().colors.clone();
        let id = session.id.clone();
        let key = id.0.clone();
        let ticked = self.selected.contains(&id);
        let shelf = self.shelf;
        let group = SharedString::from(format!("session-history-{key}"));
        let toggle = {
            let view = cx.weak_entity();
            let id = id.clone();
            move |cx: &mut App| {
                let id = id.clone();
                view.update(cx, |view, cx| {
                    if !view.selected.remove(&id) {
                        view.selected.insert(id);
                    }
                    cx.notify();
                })
                .ok();
            }
        };
        // The tick takes the agent's mark's place rather than sitting beside it: under the
        // pointer, or once the row is ticked, or while anything is. A press on it picks the row
        // instead of opening it.
        let picking = !self.selected.is_empty();
        let leading = div()
            .id(SharedString::from(format!("session-history-tick-{key}")))
            .relative()
            .flex()
            .flex_none()
            .items_center()
            .justify_center()
            .size(px(16.))
            .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_click(move |_, _, cx| toggle(cx))
            .map(|this| match ticked || picking {
                true => this.child(Checkbox::new(SharedString::from(format!("session-history-pick-{key}")), ticked)),
                false => this
                    .child(
                        div()
                            .group_hover(group.clone(), |style| style.invisible())
                            .child(Icon::new(agent_ui::model_vendor::provider_icon(&session.agent)).size(IconSize::XSmall).color(colors.subtle_foreground)),
                    )
                    .child(
                        div()
                            .absolute()
                            .invisible()
                            .group_hover(group.clone(), |style| style.visible())
                            .child(Checkbox::new(SharedString::from(format!("session-history-pick-{key}")), false)),
                    ),
            });
        let actions = {
            let (archive, delete) = (id.clone(), id.clone());
            div()
                .flex()
                .items_center()
                .gap(metrics::space_xs())
                .child(
                    Button::icon(SharedString::from(format!("session-history-archive-{key}")), if shelf == Shelf::Archived { IconName::ArrowCounterClockwise } else { IconName::Archive })
                        .variant(ButtonVariant::Ghost)
                        .size(ButtonSize::XSmall)
                        .tooltip(if shelf == Shelf::Archived { "Restore" } else { "Archive" })
                        .on_click(cx.listener(move |this, _, _, cx| this.set_archived(vec![archive.clone()], shelf == Shelf::History, cx))),
                )
                .child(
                    Button::icon(SharedString::from(format!("session-history-delete-{key}")), IconName::Trash)
                        .variant(ButtonVariant::Ghost)
                        .size(ButtonSize::XSmall)
                        .tooltip("Delete")
                        .on_click(cx.listener(move |this, _, window, cx| this.confirm_delete(vec![delete.clone()], window, cx))),
                )
        };
        let (open_id, menu_id) = (id.clone(), id);
        let view = cx.weak_entity();
        let workbench = self.workbench.clone();
        let mut row = SidebarListItem::new(SharedString::from(format!("session-history-row-{key}")), session.title.clone())
            .in_content()
            .leading(leading)
            .trailing(relative_time(shelf.when(session), now))
            .hover_trailing(actions)
            .active(ticked)
            .on_click(move |_, window, cx| {
                let id = open_id.clone();
                view.update(cx, |view, cx| view.open(id, window, cx)).ok();
            })
            .on_secondary_mouse_down(move |event, window, cx| {
                let id = menu_id.clone();
                let position = event.position;
                workbench
                    .update(cx, |this, cx| {
                        let entries = this.session_menu_entries(&id, true, cx);
                        this.show_menu("session-history-row", entries, position, gpui::Anchor::TopLeft, window, cx);
                    })
                    .ok();
            });
        if let Some(project) = project {
            row = row.detail(project);
        }
        div().group(group).child(row).into_any_element()
    }
}

impl Render for SessionHistoryView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let colors = cx.theme().colors.clone();
        let now = now_ms();
        let Some(workbench) = self.workbench.upgrade() else { return div().into_any_element() };

        let query = self.search.read(cx).text().to_lowercase();
        let agent = self.agent.read(cx).value().clone();
        let project = self.project.read(cx).value().clone();
        let age = Age::from_key(self.age.read(cx).value());
        let shelf = self.shelf;

        // Everything the rows want from the workbench, copied out so it is not borrowed while
        // they are built.
        let (counts, sessions): ((usize, usize), Vec<(Session, Option<String>)>) = {
            let state = &workbench.read(cx).state;
            let counts = (
                state.sessions.iter().filter(|session| Shelf::History.holds(session)).count(),
                state.sessions.iter().filter(|session| Shelf::Archived.holds(session)).count(),
            );
            let project_name = |session: &Session| session.project.as_ref().and_then(|id| state.project(id)).map(|project| project.name.clone());
            let mut found: Vec<(Session, Option<String>)> = state
                .sessions
                .iter()
                .filter(|session| shelf.holds(session))
                .filter(|session| agent.is_empty() || session.agent == agent.as_ref())
                .filter(|session| match project.as_ref() {
                    "" => true,
                    NO_PROJECT => session.project.is_none(),
                    id => session.project.as_ref().is_some_and(|project| project.0 == id),
                })
                .filter(|session| age.span().is_none_or(|span| now.saturating_sub(shelf.when(session)) <= span))
                .map(|session| (session.clone(), project_name(session)))
                .filter(|(session, project)| {
                    query.is_empty()
                        || session.title.to_lowercase().contains(&query)
                        || session.agent.to_lowercase().contains(&query)
                        || project.as_ref().is_some_and(|project| project.to_lowercase().contains(&query))
                        || session.branch.as_ref().is_some_and(|branch| branch.to_lowercase().contains(&query))
                })
                .collect();
            found.sort_by_key(|(session, _)| std::cmp::Reverse(shelf.when(session)));
            (counts, found)
        };

        let all: Vec<SessionId> = sessions.iter().map(|(session, _)| session.id.clone()).collect();
        let picked: Vec<SessionId> = all.iter().filter(|id| self.selected.contains(id)).cloned().collect();

        let body = if sessions.is_empty() {
            let empty = if self.filtered(cx) {
                EmptyState::new("No matching sessions").icon(IconName::Search).message("Try another search or filter.").action(
                    Button::new("session-history-clear", "Clear filters").variant(ButtonVariant::Outline).size(ButtonSize::Small).on_click(cx.listener(|this, _, _, cx| this.clear_filters(cx))),
                )
            } else if shelf == Shelf::Archived {
                EmptyState::new("Nothing archived").icon(IconName::Archive).message("Sessions you archive are kept here.")
            } else {
                EmptyState::new("No sessions yet").icon(IconName::History).message("Sessions you start are listed here.")
            };
            div().flex().flex_1().items_center().justify_center().p(metrics::space_xl()).child(empty).into_any_element()
        } else {
            let mut rows: Vec<AnyElement> = Vec::new();
            let mut heading: Option<&'static str> = None;
            for (session, project) in &sessions {
                let label = bucket(now.saturating_sub(shelf.when(session)));
                if heading != Some(label) {
                    heading = Some(label);
                    rows.push(
                        div()
                            .flex_none()
                            .px(metrics::space_sm())
                            .pt(if rows.is_empty() { metrics::space_xs() } else { metrics::space_lg() })
                            .pb(metrics::space_xs())
                            .text_size(typography::text_caption())
                            .text_color(colors.subtle_foreground)
                            .child(label)
                            .into_any_element(),
                    );
                }
                rows.push(self.render_row(session, project.clone(), now, cx));
            }
            div()
                .id("session-history-list")
                .flex()
                .flex_col()
                .flex_1()
                .min_h_0()
                .overflow_y_scroll()
                .pb(metrics::space_xl())
                .gap(metrics::space_xs())
                .children(rows)
                .scrollbar_with(&self.scroll)
                .into_any_element()
        };

        div()
            .id("session-history")
            .size_full()
            .flex()
            .justify_center()
            .card_fill(cx)
            .child(
                div()
                    .flex()
                    .flex_col()
                    .size_full()
                    .max_w(px(920.))
                    .min_h_0()
                    .px(metrics::space_xl())
                    .pt(metrics::space_lg())
                    .gap(metrics::space_sm())
                    .child(self.render_toolbar(counts, cx))
                    .children((!picked.is_empty()).then(|| self.render_selection_bar(picked, all, cx)))
                    .child(body),
            )
            .into_any_element()
    }
}

impl Workbench {
    /// Opens the History tab, or brings it to the front.
    pub(crate) fn open_session_history(&mut self, archived: bool, cx: &mut Context<Self>) {
        self.update_state(cx, |state| state.open_resource(RESOURCE_KIND, if archived { "archived" } else { "" }, "History"));
    }

    /// Deletes sessions outright: stops their agents, forgets their reviews and removes what was
    /// saved of them.
    pub(crate) fn delete_sessions(&mut self, ids: &[SessionId], cx: &mut Context<Self>) {
        for id in ids {
            let key = crate::centre_views::tab_key(&workspace::TabItem::Session { id: id.clone() });
            if let Some(session) = self.centre_views.get(&key).and_then(|view| view.session.clone()) {
                session.update(cx, |session, cx| session.close_agent_session(cx));
            }
            agent_ui::review::Store::global().forget(&id.0);
        }
        self.update_state(cx, |state| {
            for id in ids {
                state.delete_session(id);
            }
        });
        for id in ids {
            agent_ui::persistence::delete_saved_session(&id.0, cx);
        }
        if ids.len() > 1 {
            notifications::info(cx, format!("Deleted {} sessions", ids.len()));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sessions_fall_under_the_heading_of_their_age() {
        assert_eq!(bucket(0), "Last 24 hours");
        assert_eq!(bucket(DAY_MS), "Past week");
        assert_eq!(bucket(8 * DAY_MS), "Past month");
        assert_eq!(bucket(31 * DAY_MS), "Older");
    }

    #[test]
    fn shelves_split_archived_from_the_rest() {
        let mut state = WorkspaceState::default();
        let kept = state.new_session(None, "claude-code");
        state.rename_session(&kept, "Kept");
        state.touch_session(&kept, now_ms());
        let gone = state.new_session(None, "codex");
        state.rename_session(&gone, "Gone");
        state.archive_session(&gone, true);
        let on = |shelf: Shelf| state.sessions.iter().filter(|session| shelf.holds(session)).map(|session| session.id.clone()).collect::<Vec<_>>();
        assert_eq!(on(Shelf::History), vec![kept]);
        assert_eq!(on(Shelf::Archived), vec![gone]);
    }

    #[test]
    fn the_filters_offer_only_what_the_sessions_use() {
        let mut state = WorkspaceState::default();
        state.new_session(None, "codex");
        let agents: Vec<String> = agent_options(&state).iter().map(|option| option.value.to_string()).collect();
        assert_eq!(agents, vec!["".to_string(), "codex".to_string()]);
        let projects: Vec<String> = project_options(&state).iter().map(|option| option.value.to_string()).collect();
        assert_eq!(projects, vec!["".to_string(), NO_PROJECT.to_string()]);
    }
}
