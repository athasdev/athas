//! The Source Control page: the repository's history, stashes, remotes and tags, one tab each,
//! under one search.
//!
//! The rows and what they do belong to the Git panel, the sidebar's, which owns the repository:
//! the page asks it for each tab's rows. Changes stays in the sidebar, where you commit.

use gpui::{AnyElement, App, Context, Entity, EntityId, FocusHandle, Focusable, IntoElement, ParentElement, ScrollHandle, SharedString, Styled, Subscription, WeakEntity, Window, div};
use git_panel::{GitPanel, GitSection};
use ui::TextInput;

use crate::Workbench;

pub(crate) struct SourceControlPage {
    workbench: WeakEntity<Workbench>,
    search: Entity<TextInput>,
    focus: FocusHandle,
    scroll: ScrollHandle,
    /// The panel the page last drew, with the subscription that redraws the page when the
    /// repository changes.
    shown: Option<(EntityId, Subscription)>,
    _subscriptions: Vec<Subscription>,
}

impl Focusable for SourceControlPage {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl SourceControlPage {
    pub(crate) fn new(workbench: &Entity<Workbench>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let scroll = ScrollHandle::new();
        let (search, searching) = super::search_input("Search", scroll.clone(), window, cx);
        Self {
            workbench: workbench.downgrade(),
            search,
            focus: cx.focus_handle(),
            scroll,
            shown: None,
            _subscriptions: vec![searching, cx.observe(workbench, |_, _, cx| cx.notify())],
        }
    }

    fn show(&mut self, section: GitSection, cx: &mut Context<Self>) {
        self.scroll.set_offset(gpui::Point::default());
        self.workbench
            .update(cx, |workbench, cx| {
                workbench.git_page_section = section;
                cx.notify();
            })
            .ok();
    }
}

impl gpui::Render for SourceControlPage {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let Some(workbench) = self.workbench.upgrade() else { return div().into_any_element() };
        let (panel, section) = {
            let workbench = workbench.read(cx);
            (workbench.git_panel.as_ref().map(|(panel, _)| panel.clone()), workbench.git_page_section)
        };
        let Some(panel) = panel else { return super::no_project(&self.focus, "source-control-page", "history, stashes, remotes and tags", cx) };
        if self.shown.as_ref().is_none_or(|(id, _)| *id != panel.entity_id()) {
            self.shown = Some((panel.entity_id(), cx.observe(&panel, |_, _, cx| cx.notify())));
        }
        let follow: &Entity<GitPanel> = &panel;

        let query = super::query(&self.search, cx);
        let (body, counts) = follow.update(cx, |panel, cx| {
            let counts: Vec<(GitSection, usize)> = GitSection::ALL.into_iter().map(|section| (section, panel.list_count(section))).collect();
            (panel.section_body(section, &query, cx), counts)
        });

        let tabs = ui::Tabs::new(
            "source-control-page-tabs",
            counts.into_iter().map(|(section, count)| ui::TabsTrigger::new(section.key(), section.title()).count(count)).collect(),
            section.key(),
        )
        .size(ui::TabsSize::Medium)
        .natural()
        .on_change(cx.listener(|this, value: &SharedString, _, cx| {
            if let Some(section) = GitSection::from_key(value) {
                this.show(section, cx);
            }
        }));
        let toolbar = super::toolbar(tabs.into_any_element(), Some(&self.search), body.actions);
        let list = super::list("source-control-page-list", body.rows, body.empty, &self.scroll);
        let list: AnyElement = match body.draft {
            Some(draft) => div().flex().flex_col().flex_1().min_h_0().child(div().flex_none().max_w(ui::scale::px(420.)).child(draft)).child(list).into_any_element(),
            None => list,
        };
        super::shell(&self.focus, "source-control-page", toolbar, None, list, cx)
    }
}
