//! All sessions: Athas's own saved sessions and the ones the project's agents keep for
//! themselves, in one list down the middle, under the band of time each was last touched.
//! Picking one asks the workbench to open it.
//!
//! Drawn after Athas's `components/history` and `session-panel/components/session-browser-view.tsx`.

use std::{path::PathBuf, rc::Rc, sync::Arc, time::Duration};

use chrono::{Local, TimeZone};
use gpui::{
    AnyElement, AppContext as _, ClickEvent, Context, DismissEvent, Entity, EventEmitter, FocusHandle, Focusable, IntoElement, ParentElement, Render,
    SharedString, Styled, Subscription, Task, UniformListScrollHandle, Window, div, prelude::*, uniform_list,
};
use theme::ActiveTheme;
use ui::scale::px;
use ui::{
    AlertDialog, ConfirmOptions, EmptyState, IconName, InputAppearance, SidebarListItem, TextInput, TextInputEvent, metrics, pane_header,
    typography,
};

use crate::{
    history::{self, SearchHit},
    outside_sessions::OutsideSession,
};

/// How wide the list gets before it stops growing. A session's title is one line of prose, and a
/// line that runs the width of a wide window is one nobody reads to the end of.
const COLUMN: f32 = 720.;

/// Every row is this tall, captions included: the list is virtual, and a virtual list measures
/// one row and trusts the rest to match.
const ROW: f32 = 32.;

/// How close to the end the list has to scroll before the agents are asked for another page.
const NEAR_END: usize = 12;

#[derive(Clone, Debug, PartialEq)]
pub enum HistoryEvent {
    /// Open the saved session with this id.
    OpenSession(String),
    /// Import an agent's own session (`session/list`) into a new session of the project.
    ImportSession(crate::outside_sessions::OutsideSession),
}

/// Which filter is picked, and so what the list holds.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
enum Source {
    /// Everything: Athas's saved sessions and every agent's own.
    #[default]
    All,
    /// Athas's own saved sessions, whichever agent ran them.
    Saved,
    /// One agent's own sessions, the ones it keeps outside Athas.
    Agent(String),
}

/// One session as the list draws it, whichever side it came from.
#[derive(Clone)]
struct Listed {
    key: usize,
    title: SharedString,
    icon: IconName,
    /// The agent's name, while the list is showing more than one agent's sessions.
    detail: Option<SharedString>,
    /// What opening it does.
    open: HistoryEvent,
    /// What the hover action reads: an agent's session is imported, or opened in the chat Athas
    /// already holds for it. A saved session has no second way in.
    action: Option<SharedString>,
    /// The agent's own session, when it will let Athas delete it.
    deletable: Option<OutsideSession>,
}

/// A row of the list: a band of time, or a session under it.
#[derive(Clone)]
enum Row {
    Band(SharedString),
    Session(Listed),
}

/// The caption a session's last change falls under, by the calendar rather than by the clock:
/// something touched after midnight is still Today at nine the next morning.
fn time_band(then_ms: u64, now_ms: u64) -> &'static str {
    let day = |ms: u64| Local.timestamp_millis_opt(ms as i64).single().map(|time| time.date_naive());
    let (Some(then), Some(now)) = (day(then_ms), day(now_ms)) else { return "Older" };
    match (now - then).num_days() {
        days if days <= 0 => "Today",
        1 => "Yesterday",
        2..=6 => "Previous 7 days",
        7..=29 => "Previous 30 days",
        _ => "Older",
    }
}

pub struct HistoryView {
    dir: Option<PathBuf>,
    input: Entity<TextInput>,
    query: String,
    hits: Option<Arc<Vec<SearchHit>>>,
    search: Option<Task<()>>,
    /// The project whose agents are asked for their own sessions.
    project: Option<PathBuf>,
    outside: Option<Vec<crate::outside_sessions::OutsideSession>>,
    /// Where each agent with more sessions goes on.
    next: Vec<(String, String)>,
    /// The agents that could not list on the last load.
    errors: Vec<String>,
    /// The filter that is picked; `Source::All` lists everything.
    source: Source,
    /// The list as it is drawn, rebuilt when what it holds changes rather than every frame.
    rows: Rc<Vec<Row>>,
    list_scroll: UniformListScrollHandle,
    /// The Athas session holding an agent session, by its id: those rows read Open chat.
    holders: std::collections::HashMap<String, String>,
    finding: Option<Task<()>>,
    /// The outside session being deleted.
    deleting: Option<(String, Task<()>)>,
    confirm: Option<(Entity<AlertDialog>, Subscription)>,
    _subscription: Subscription,
}

impl EventEmitter<HistoryEvent> for HistoryView {}

impl Focusable for HistoryView {
    fn focus_handle(&self, cx: &gpui::App) -> FocusHandle {
        self.input.focus_handle(cx)
    }
}

impl HistoryView {
    /// History of the sessions saved under `dev.athas.gpui/sessions/`.
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        Self::with_dir(crate::persistence::sessions_dir(), window, cx)
    }

    pub fn with_dir(dir: Option<PathBuf>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let input = cx.new(|cx| TextInput::new(window, cx).placeholder("Search sessions").appearance(InputAppearance::Search).leading_icon(IconName::Search));
        let subscription = cx.subscribe(&input, |this, _, event: &TextInputEvent, cx| {
            if let TextInputEvent::Changed(query) = event {
                this.query = query.to_string();
                this.run_search(Duration::from_millis(120), cx);
            }
        });
        let mut this = Self {
            dir,
            input,
            query: String::new(),
            hits: None,
            search: None,
            project: None,
            outside: None,
            next: Vec::new(),
            errors: Vec::new(),
            source: Source::All,
            rows: Rc::new(Vec::new()),
            list_scroll: UniformListScrollHandle::new(),
            holders: Default::default(),
            finding: None,
            deleting: None,
            confirm: None,
            _subscription: subscription,
        };
        this.run_search(Duration::ZERO, cx);
        this
    }

    /// Searches in the background, after typing pauses for `delay`.
    fn run_search(&mut self, delay: Duration, cx: &mut Context<Self>) {
        let Some(dir) = self.dir.clone() else {
            self.hits = Some(Arc::new(Vec::new()));
            self.rebuild();
            return;
        };
        let query = self.query.clone();
        self.search = Some(cx.spawn(async move |this, cx| {
            if !delay.is_zero() {
                cx.background_executor().timer(delay).await;
            }
            let hits = cx.background_spawn(async move { history::search(&dir, &query) }).await;
            this.update(cx, |this, cx| {
                this.hits = Some(Arc::new(hits));
                this.search = None;
                this.rebuild();
                cx.notify();
            })
            .ok();
        }));
    }

    /// The project whose agents' own sessions can be imported.
    pub fn set_project(&mut self, project: Option<PathBuf>, cx: &mut Context<Self>) {
        self.project = project;
        cx.notify();
    }

    /// Shows one agent's sessions, as picking its filter does (`openAgentSessions(agentId)`);
    /// `None` goes back to every session.
    pub fn set_agent(&mut self, agent: Option<String>, cx: &mut Context<Self>) {
        self.source = agent.map_or(Source::All, Source::Agent);
        self.rebuild();
        self.find_outside_sessions(cx);
        cx.notify();
    }

    /// The one agent the list is held to, if an agent's filter is picked.
    fn agent_filter(&self) -> Option<&str> {
        match &self.source {
            Source::Agent(agent) => Some(agent.as_str()),
            _ => None,
        }
    }

    /// Asks the project's agents for the first page of the sessions they keep; those Athas
    /// already holds are listed with Open chat (`AgentSessionsBrowser`).
    fn find_outside_sessions(&mut self, cx: &mut Context<Self>) {
        self.load_page(false, cx);
    }

    /// Shows `page` as the agents' sessions, as a first listing would, with `holders` marking
    /// those Athas holds (headless renders and tests, which start no agent).
    pub fn show_agent_sessions(&mut self, page: crate::outside_sessions::SessionPage, holders: std::collections::HashMap<String, String>, cx: &mut Context<Self>) {
        self.outside = Some(page.sessions);
        self.next = page.next;
        self.errors = page.errors;
        self.holders = holders;
        self.rebuild();
        cx.notify();
    }

    /// The next page of each agent that has more. The list asks for it as it nears its end, so
    /// scrolling is what turns the page.
    fn load_more(&mut self, cx: &mut Context<Self>) {
        self.load_page(true, cx);
    }

    fn load_page(&mut self, more: bool, cx: &mut Context<Self>) {
        let Some(project) = self.project.clone() else { return };
        let next: Vec<(String, String)> = self.next.iter().filter(|(agent, _)| self.agent_filter().is_none_or(|only| only == agent)).cloned().collect();
        if self.finding.is_some() || (more && next.is_empty()) {
            return;
        }
        let list = crate::outside_sessions::list_page(project, more.then_some(next), cx);
        self.finding = Some(cx.spawn(async move |this, cx| {
            let page = list.await;
            let holders = cx.background_spawn(async { crate::outside_sessions::holders() }).await;
            this.update(cx, |this, cx| {
                this.holders = holders;
                if more {
                    let asked: Vec<String> = page.next.iter().map(|(agent, _)| agent.clone()).collect();
                    let only = this.agent_filter().map(str::to_string);
                    this.next.retain(|(agent, _)| only.as_ref().is_some_and(|only| only != agent) && !asked.contains(agent));
                    this.next.extend(page.next);
                } else {
                    this.next = page.next;
                }
                this.errors = page.errors;
                match (&mut this.outside, more) {
                    (Some(outside), true) => outside.extend(page.sessions),
                    _ => this.outside = Some(page.sessions),
                }
                this.finding = None;
                this.rebuild();
                cx.notify();
            })
            .ok();
        }));
        cx.notify();
    }

    /// Picks a filter. Asking for an agent before anything has been looked for asks the agents
    /// there and then, so the filter opens into its sessions rather than into nothing.
    fn pick_source(&mut self, source: Source, cx: &mut Context<Self>) {
        if self.source == source {
            return;
        }
        let ask = self.outside.is_none() && !matches!(source, Source::Saved);
        self.source = source;
        self.rebuild();
        self.list_scroll.scroll_to_item(0, gpui::ScrollStrategy::Top);
        if ask {
            self.find_outside_sessions(cx);
        }
        cx.notify();
    }

    /// Builds the list: both sides of it, newest first, under a caption a band of time each.
    fn rebuild(&mut self) {
        let query = self.query.trim().to_lowercase();
        let every_agent = matches!(self.source, Source::All);
        let mut items: Vec<(u64, Listed)> = Vec::new();
        if !matches!(self.source, Source::Agent(_)) {
            for (index, hit) in self.hits.iter().flat_map(|hits| hits.iter()).enumerate() {
                let ms = hit.session.modified.duration_since(std::time::UNIX_EPOCH).map_or(0, |since| since.as_millis() as u64);
                items.push((ms, Listed {
                    key: index,
                    title: hit.session.title.clone().into(),
                    icon: IconName::ChatBubbleText,
                    // No name on Athas's own: in a mixed list the named rows are the agents',
                    // and a column of "Athas" against every other line says nothing.
                    detail: None,
                    open: HistoryEvent::OpenSession(hit.session.id.clone()),
                    action: None,
                    deletable: None,
                }));
            }
        }
        if !matches!(self.source, Source::Saved) {
            let offset = items.len();
            for (index, session) in self.outside.iter().flatten().enumerate() {
                if self.agent_filter().is_some_and(|only| only != session.agent) {
                    continue;
                }
                if !query.is_empty() && !session.title.to_lowercase().contains(&query) && !session.session_id.to_lowercase().contains(&query) {
                    continue;
                }
                let holder = self.holders.get(&session.session_id).cloned();
                // A session Athas already holds is the same conversation as the saved one above
                // it: listed twice, side by side, it reads as a duplicate. The agent's own
                // filter still shows it -- that list is the agent's, and Open chat belongs there.
                if every_agent && holder.is_some() {
                    continue;
                }
                let title = if session.title.is_empty() { "Untitled session".to_string() } else { session.title.clone() };
                items.push((session.updated_ms(), Listed {
                    key: offset + index,
                    title: title.into(),
                    icon: if holder.is_some() { IconName::ChatBubbleText } else { IconName::Download },
                    detail: every_agent.then(|| crate::acp::agents::display_name(&session.agent).into()),
                    open: match &holder {
                        Some(id) => HistoryEvent::OpenSession(id.clone()),
                        None => HistoryEvent::ImportSession(session.clone()),
                    },
                    action: Some(if holder.is_some() { "Open chat".into() } else { "Import".into() }),
                    deletable: (session.deletable && holder.is_none()).then(|| session.clone()),
                }));
            }
        }
        items.sort_by(|a, b| b.0.cmp(&a.0));
        let now = workspace::now_ms();
        let mut rows: Vec<Row> = Vec::with_capacity(items.len() + 5);
        let mut band = "";
        for (ms, listed) in items {
            let next = time_band(ms, now);
            if next != band {
                band = next;
                rows.push(Row::Band(next.into()));
            }
            rows.push(Row::Session(listed));
        }
        self.rows = Rc::new(rows);
    }

    fn sessions(&self) -> usize {
        self.rows.iter().filter(|row| matches!(row, Row::Session(_))).count()
    }

    /// Asks before deleting an agent's session from the agent; it cannot be undone.
    fn confirm_delete(&mut self, session: crate::outside_sessions::OutsideSession, window: &mut Window, cx: &mut Context<Self>) {
        let view = cx.weak_entity();
        let title = if session.title.is_empty() { session.session_id.clone() } else { session.title.clone() };
        let dialog = AlertDialog::confirm(
            "Delete agent session",
            format!("Delete \u{201c}{title}\u{201d} from the agent? This cannot be undone."),
            ConfirmOptions { confirm_label: "Delete".into(), cancel_label: "Cancel".into(), destructive: true },
            move |_, cx| {
                view.update(cx, |this, cx| this.delete_outside(session.clone(), cx)).ok();
            },
            cx,
        );
        let subscription = cx.subscribe_in(&dialog, window, |this, _, _: &DismissEvent, window, cx| {
            this.confirm = None;
            window.focus(&this.input.focus_handle(cx), cx);
            cx.notify();
        });
        window.focus(&dialog.focus_handle(cx), cx);
        self.confirm = Some((dialog, subscription));
        cx.notify();
    }

    fn delete_outside(&mut self, session: crate::outside_sessions::OutsideSession, cx: &mut Context<Self>) {
        let Some(project) = self.project.clone() else { return };
        let delete = crate::outside_sessions::delete(&session, project, cx);
        let id = session.session_id.clone();
        let task = cx.spawn(async move |this, cx| {
            let result = delete.await;
            this.update(cx, |this, cx| {
                this.deleting = None;
                match result {
                    Ok(()) => {
                        if let Some(outside) = &mut this.outside {
                            outside.retain(|candidate| candidate.session_id != session.session_id);
                        }
                        this.rebuild();
                    }
                    Err(error) => {
                        notifications::error(cx, "Couldn't delete the session", Some(error.into()));
                    }
                }
                cx.notify();
            })
            .ok();
        });
        self.deleting = Some((id, task));
        cx.notify();
    }

    /// The filters over the list: everything, Athas's own, then an agent that keeps its own.
    fn render_filters(&self, cx: &mut Context<Self>) -> AnyElement {
        let mut agents: Vec<String> = crate::outside_sessions::LISTING_AGENTS.iter().map(|agent| agent.to_string()).collect();
        for session in self.outside.iter().flatten() {
            if !agents.contains(&session.agent) {
                agents.push(session.agent.clone());
            }
        }
        let mut chips: Vec<AnyElement> = vec![self.chip(0, Source::All, "All", cx), self.chip(1, Source::Saved, "Athas", cx)];
        if self.project.is_some() {
            for (index, agent) in agents.iter().enumerate() {
                let name = crate::acp::agents::display_name(agent);
                chips.push(self.chip(2 + index, Source::Agent(agent.clone()), name, cx));
            }
        }
        div()
            .flex()
            .items_center()
            .gap(metrics::space_sm())
            .py(metrics::space_md())
            .children(chips)
            .child(div().flex_1())
            .children(self.project.is_some().then(|| {
                ui::Button::icon("find-outside-sessions", IconName::ArrowClockwise)
                    .variant(ui::ButtonVariant::Ghost)
                    .size(ui::ButtonSize::XSmall)
                    .disabled(self.finding.is_some())
                    .tooltip("Ask the agents for the sessions they keep for this project")
                    .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.find_outside_sessions(cx)))
            }))
            .into_any_element()
    }

    fn chip(&self, index: usize, source: Source, label: impl Into<SharedString>, cx: &mut Context<Self>) -> AnyElement {
        let picked = self.source == source;
        ui::Button::new(("history-filter", index), label)
            .variant(ui::ButtonVariant::Tab)
            .active(picked)
            .size(ui::ButtonSize::XSmall)
            .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| this.pick_source(source.clone(), cx)))
            .into_any_element()
    }

    fn render_rows(&mut self, range: std::ops::Range<usize>, _window: &mut Window, cx: &mut Context<Self>) -> Vec<AnyElement> {
        // Near the end, ask the agents for another page; the ask is dropped while one is in
        // flight or nothing is left, and it waits for the frame rather than reaching into the
        // list from inside its own layout.
        if range.end + NEAR_END >= self.rows.len() {
            let weak = cx.weak_entity();
            cx.defer(move |cx| {
                weak.update(cx, |this, cx| this.load_more(cx)).ok();
            });
        }
        let colors = cx.theme().colors.clone();
        let rows = self.rows.clone();
        range
            .filter_map(|index| {
                let row = rows.get(index)?;
                Some(match row {
                    Row::Band(label) => div()
                        .h(px(ROW))
                        .flex()
                        .items_center()
                        .px(metrics::space())
                        .text_size(typography::text_caption())
                        .font_weight(typography::MEDIUM)
                        .text_color(colors.subtle_foreground)
                        .child(label.clone())
                        .into_any_element(),
                    Row::Session(item) => div().h(px(ROW)).flex().items_center().child(self.session_row(item, cx)).into_any_element(),
                })
            })
            .collect()
    }

    fn session_row(&self, item: &Listed, cx: &mut Context<Self>) -> AnyElement {
        let key = item.key;
        let open = item.open.clone();
        let busy = self.deleting.is_some();
        let actions = div()
            .flex()
            .items_center()
            .gap(metrics::space_sm())
            .children(item.action.clone().map(|label| {
                let event = item.open.clone();
                ui::Button::new(("session-open", key), label)
                    .variant(ui::ButtonVariant::Outline)
                    .size(ui::ButtonSize::XSmall)
                    .on_click(cx.listener(move |_, _: &ClickEvent, _, cx| {
                        cx.stop_propagation();
                        cx.emit(event.clone());
                    }))
            }))
            .children(item.deletable.clone().map(|session| {
                ui::Button::icon(("session-delete", key), IconName::Trash)
                    .variant(ui::ButtonVariant::Ghost)
                    .tone(ui::ButtonTone::Danger)
                    .size(ui::ButtonSize::XSmall)
                    .disabled(busy)
                    .tooltip("Delete from the agent")
                    .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                        cx.stop_propagation();
                        this.confirm_delete(session.clone(), window, cx);
                    }))
            }));
        let mut row = SidebarListItem::new(("session", key), item.title.clone()).leading_icon(item.icon).in_content().hover_trailing(actions);
        if let Some(detail) = &item.detail {
            row = row.detail(detail.clone());
        }
        if self.deleting.as_ref().is_some_and(|(id, _)| item.deletable.as_ref().is_some_and(|session| session.session_id == *id)) {
            row = row.trailing(ui::Spinner::new(("session-deleting", key)));
        }
        row.on_click(cx.listener(move |_, _: &ClickEvent, _, cx| cx.emit(open.clone()))).into_any_element()
    }

    fn empty_state(&self, cx: &mut Context<Self>) -> AnyElement {
        if self.hits.is_none() {
            return ui::quiet_note("Loading sessions…", cx).into_any_element();
        }
        if !self.query.trim().is_empty() {
            return EmptyState::new("No matches").message("No session mentions that.").icon(IconName::Search).into_any_element();
        }
        match &self.source {
            Source::Agent(agent) if self.outside.is_none() => {
                let name = crate::acp::agents::display_name(agent);
                EmptyState::new(format!("{name}'s own sessions"))
                    .message("Ask it for the sessions it keeps for this project.")
                    .icon(IconName::Download)
                    .action(
                        ui::Button::new("find-outside-empty", "Look")
                            .variant(ui::ButtonVariant::Outline)
                            .size(ui::ButtonSize::Small)
                            .disabled(self.finding.is_some())
                            .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.find_outside_sessions(cx))),
                    )
                    .into_any_element()
            }
            Source::Agent(agent) => {
                EmptyState::new("No sessions").message(format!("{} keeps none for this project.", crate::acp::agents::display_name(agent))).icon(IconName::History).into_any_element()
            }
            _ => EmptyState::new("No sessions yet").message("Sessions you start are saved here.").icon(IconName::History).into_any_element(),
        }
    }
}

impl Render for HistoryView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let colors = cx.theme().colors.clone();
        let count = self.sessions();
        let body = if self.rows.is_empty() {
            div().flex_1().flex().items_center().justify_center().child(self.empty_state(cx)).into_any_element()
        } else {
            ui::with_scrollbar(
                uniform_list("history-rows", self.rows.len(), cx.processor(Self::render_rows)).track_scroll(&self.list_scroll).flex_1().min_h_0(),
                ui::Scrollbar::uniform("history-rows-scrollbar", &self.list_scroll),
            )
            .into_any_element()
        };
        div()
            .id("session-history")
            .key_context("SessionHistory")
            .size_full()
            .flex()
            .flex_col()
            .bg(colors.background)
            .font_family(typography::ui_font())
            .text_size(typography::text_base())
            .text_color(colors.foreground)
            .child(
                pane_header(cx)
                    .gap(metrics::space_md())
                    .child(div().font_weight(typography::MEDIUM).child("All sessions"))
                    .child(div().flex_1())
                    .child(div().text_size(typography::text_sm()).text_color(colors.subtle_foreground).child(format!("{count} {}", if count == 1 { "session" } else { "sessions" }))),
            )
            .child(
                // One column down the middle: a title is a line of prose, and a line as wide as
                // the window is one nobody reads to the end of.
                div().flex().flex_1().min_h_0().justify_center().px(metrics::pane_inset()).child(
                    div()
                        .flex()
                        .flex_col()
                        .h_full()
                        .min_h_0()
                        .w_full()
                        .max_w(px(COLUMN))
                        .child(div().pt(metrics::space_md()).child(self.input.clone()))
                        .child(self.render_filters(cx))
                        .children((!self.errors.is_empty()).then(|| {
                            div()
                                .flex()
                                .flex_none()
                                .pb(metrics::space_sm())
                                .px(metrics::space())
                                .min_w_0()
                                .truncate()
                                .text_size(typography::text_caption())
                                .text_color(colors.destructive)
                                .child(self.errors.join(" · "))
                        }))
                        .child(body)
                        .children(self.finding.is_some().then(|| {
                            div().flex().flex_none().items_center().h(px(ROW)).child(ui::Spinner::new("loading-outside").label("Looking for sessions").show_label())
                        })),
                ),
            )
            .children(self.confirm.as_ref().map(|(dialog, _)| {
                gpui::deferred(div().id("history-confirm-layer").absolute().inset_0().bg(colors.scrim).flex().items_center().justify_center().occlude().child(dialog.clone()))
                    .with_priority(2)
            }))
    }
}

#[cfg(test)]
mod tests {
    use super::time_band;

    const DAY: u64 = 24 * 60 * 60 * 1000;

    #[test]
    fn a_session_falls_under_the_band_of_its_calendar_day() {
        // Midday, so a day either way stays inside its own calendar day in any timezone.
        let now = 1_765_000_000_000;
        assert_eq!(time_band(now, now), "Today");
        assert_eq!(time_band(now - DAY, now), "Yesterday");
        assert_eq!(time_band(now - 3 * DAY, now), "Previous 7 days");
        assert_eq!(time_band(now - 20 * DAY, now), "Previous 30 days");
        assert_eq!(time_band(now - 400 * DAY, now), "Older");
        // An agent that gave no time at all sorts and reads as the oldest thing there is.
        assert_eq!(time_band(0, now), "Older");
    }
}
