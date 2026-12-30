//! The GitHub page: the repository's pull requests, issues, workflow runs, releases and
//! deployments, one tab each, under one search.
//!
//! The rows, their filters and the requests behind them belong to the GitHub panel, the
//! sidebar's: the page asks it for each tab's rows, so the two never disagree about a list and
//! GitHub is asked once for both.

use gpui::{AnyElement, App, Context, Entity, EntityId, FocusHandle, Focusable, IntoElement, ScrollHandle, SharedString, Subscription, WeakEntity, Window, div};
use github_panel::{GitHubPanel, Section};
use ui::{Button, ButtonSize, ButtonVariant, IconName, TextInput};

use crate::Workbench;

pub(crate) struct GitHubPage {
    workbench: WeakEntity<Workbench>,
    search: Entity<TextInput>,
    focus: FocusHandle,
    scroll: ScrollHandle,
    /// The panel the page last drew and the section it showed, with the subscription that
    /// redraws the page when the panel's lists change. A new panel (another project) or another
    /// section is told the page is showing it.
    shown: Option<(EntityId, Section, Subscription)>,
    _subscriptions: Vec<Subscription>,
}

impl Focusable for GitHubPage {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl GitHubPage {
    pub(crate) fn new(workbench: &Entity<Workbench>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let scroll = ScrollHandle::new();
        let (search, searching) = super::search_input("Search GitHub", scroll.clone(), window, cx);
        Self {
            workbench: workbench.downgrade(),
            search,
            focus: cx.focus_handle(),
            scroll,
            shown: None,
            _subscriptions: vec![searching, cx.observe(workbench, |_, _, cx| cx.notify())],
        }
    }

    fn show(&mut self, section: Section, cx: &mut Context<Self>) {
        self.scroll.set_offset(gpui::Point::default());
        self.workbench
            .update(cx, |workbench, cx| {
                workbench.github_page_section = section;
                cx.notify();
            })
            .ok();
    }

    /// Follows the panel the workbench holds: a new one is observed, and whichever panel it is
    /// learns which list the page shows, so that list is fetched and kept fresh.
    fn follow(&mut self, panel: &Entity<GitHubPanel>, section: Section, cx: &mut Context<Self>) {
        if self.shown.as_ref().is_some_and(|(id, shown, _)| *id == panel.entity_id() && *shown == section) {
            return;
        }
        let subscription = cx.observe(panel, |_, _, cx| cx.notify());
        self.shown = Some((panel.entity_id(), section, subscription));
        let panel = panel.clone();
        cx.defer(move |cx| panel.update(cx, |panel, cx| panel.show_page_section(section, cx)));
    }
}

impl gpui::Render for GitHubPage {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let Some(workbench) = self.workbench.upgrade() else { return div().into_any_element() };
        let (panel, section) = {
            let workbench = workbench.read(cx);
            (workbench.github_panel.as_ref().map(|(panel, _)| panel.clone()), workbench.github_page_section)
        };
        let Some(panel) = panel else { return super::no_project(&self.focus, "github-page", "pull requests and issues", cx) };
        self.follow(&panel, section, cx);

        let query = super::query(&self.search, cx);
        let (body, counts, loading): (github_panel::SectionBody, Vec<(Section, usize)>, bool) = panel.update(cx, |panel, cx| {
            let counts = Section::ALL.into_iter().map(|section| (section, panel.section_count(section))).collect();
            (panel.section_body(section, &query, cx), counts, panel.section_loading(section))
        });

        let tabs = ui::Tabs::new(
            "github-page-tabs",
            counts.into_iter().map(|(section, count)| ui::TabsTrigger::new(section.id(), section.title()).count(count)).collect(),
            section.id(),
        )
        .size(ui::TabsSize::Medium)
        .natural()
        .on_change(cx.listener(|this, value: &SharedString, _, cx| {
            if let Some(section) = Section::ALL.into_iter().find(|section| section.id() == value.as_ref()) {
                this.show(section, cx);
            }
        }));
        let refresh = Button::icon("github-page-refresh", IconName::ArrowsClockwise)
            .variant(ButtonVariant::Ghost)
            .size(ButtonSize::Small)
            .disabled(loading)
            .tooltip(if loading { "Loading…" } else { "Refresh" })
            .on_click({
                let panel = panel.downgrade();
                move |_, _, cx| {
                    panel.update(cx, |panel, cx| panel.reload_section(section, cx)).ok();
                }
            });
        let mut actions: Vec<AnyElement> = vec![refresh.into_any_element()];
        actions.extend(body.actions);
        let toolbar = super::toolbar(tabs.into_any_element(), Some(&self.search), actions);
        let list = super::list("github-page-list", body.rows, body.empty, &self.scroll);
        super::shell(&self.focus, "github-page", toolbar, body.filters, list, cx)
    }
}
