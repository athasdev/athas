//! The pages the sidebars open in the centre: GitHub, Source Control, Devices and Accounts.
//!
//! Each used to be a list in a second column beside the sidebar. A column beside a column
//! squeezed both, needed its own width, resize edge, narrow-window overlay and focus rules, and
//! still showed a list a few hundred pixels wide. A page is a tab like any other: it takes the
//! centre, can be split or moved, and closes with the tab. The sidebars stay as they were; a row
//! that opened the column opens the page instead.
//!
//! Every page is the same shell -- a toolbar (tabs, then search and buttons), an optional row
//! of filters, then the list -- so the four read as one family, and as the History page does.

mod accounts;
mod devices;
mod github;
mod source_control;

use ui::CardFill as _;
use gpui::{AnyElement, App, Context, Entity, FocusHandle, IntoElement, ParentElement, ScrollHandle, Styled, Window, div, prelude::*};
use theme::ActiveTheme;
use ui::scale::px;
use ui::{EmptyState, IconName, InputAppearance, TextInput, TextInputEvent, WithScrollbar, metrics, typography};

pub(crate) use accounts::AccountsPage;
#[cfg(not(target_family = "wasm"))]
pub(crate) use devices::DevicesPage;
pub(crate) use github::GitHubPage;
pub(crate) use source_control::SourceControlPage;

use crate::Workbench;

/// The resource kinds of the pages. Each page is one tab per project: its id is empty.
pub(crate) const GITHUB_KIND: &str = "github";
pub(crate) const SOURCE_CONTROL_KIND: &str = "source-control";
pub(crate) const DEVICES_KIND: &str = "devices";
pub(crate) const ACCOUNTS_KIND: &str = "accounts";

/// A page's search field. Typing narrows the list and puts it back at the top.
fn search_input<T: 'static>(placeholder: &'static str, scroll: ScrollHandle, window: &mut Window, cx: &mut Context<T>) -> (Entity<TextInput>, gpui::Subscription) {
    let input = cx.new(|cx| TextInput::new(window, cx).placeholder(placeholder).appearance(InputAppearance::Search).leading_icon(IconName::Search).clearable());
    let subscription = cx.subscribe(&input, move |_, input, event: &TextInputEvent, cx| match event {
        TextInputEvent::Changed(_) => {
            scroll.set_offset(gpui::Point::default());
            cx.notify();
        }
        TextInputEvent::Cancelled => input.update(cx, |input, cx| input.set_text("", cx)),
        _ => {}
    });
    (input, subscription)
}

/// What a search field holds, trimmed.
fn query(input: &Entity<TextInput>, cx: &App) -> String {
    input.read(cx).text().trim().to_string()
}

/// The page's title where a page has no tabs to lead its toolbar with.
fn title(label: &'static str, detail: Option<String>, cx: &App) -> AnyElement {
    let colors = &cx.theme().colors;
    div()
        .flex()
        .items_baseline()
        .gap(metrics::space_sm())
        .child(div().text_size(typography::text_lg()).font_weight(gpui::FontWeight::SEMIBOLD).text_color(colors.foreground).child(label))
        .children(detail.map(|detail| div().text_size(typography::text_sm()).text_color(colors.subtle_foreground).child(detail)))
        .into_any_element()
}

/// The toolbar: what leads it (tabs or a title), then the search and the page's buttons.
fn toolbar(leading: AnyElement, search: Option<&Entity<TextInput>>, actions: Vec<AnyElement>) -> AnyElement {
    div()
        .flex()
        .flex_none()
        .flex_wrap()
        .items_center()
        .gap(metrics::space_sm())
        .child(leading)
        .child(div().flex_1())
        .children(search.map(|search| div().w(px(240.)).child(search.clone())))
        .children(actions)
        .into_any_element()
}

/// The list under the toolbar, or what to say when it has no rows.
fn list(id: &'static str, rows: Vec<AnyElement>, empty: EmptyState, scroll: &ScrollHandle) -> AnyElement {
    if rows.is_empty() {
        return div().flex().flex_1().items_center().justify_center().p(metrics::space_xl()).child(empty).into_any_element();
    }
    div()
        .id(id)
        .flex()
        .flex_col()
        .flex_1()
        .min_h_0()
        .overflow_y_scroll()
        .track_scroll(scroll)
        .pb(metrics::space_xl())
        .gap(metrics::space_xs())
        .children(rows)
        .scrollbar_with(scroll)
        .into_any_element()
}

/// A caption over a group of rows.
fn heading(label: impl Into<gpui::SharedString>, first: bool, cx: &App) -> AnyElement {
    div()
        .flex_none()
        .px(metrics::space_sm())
        .pt(if first { metrics::space_xs() } else { metrics::space_lg() })
        .pb(metrics::space_xs())
        .text_size(typography::text_caption())
        .text_color(cx.theme().colors.subtle_foreground)
        .child(label.into())
        .into_any_element()
}

/// The page itself: a column as wide as reads well, centred in the tab. It holds the page's
/// focus, so the tab keeps the keyboard (Cmd-W, the tab keys) whatever the page is showing.
fn shell(focus: &FocusHandle, id: &'static str, toolbar: AnyElement, filters: Option<AnyElement>, body: AnyElement, cx: &App) -> AnyElement {
    div()
        .id(id)
        .track_focus(focus)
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
                .child(toolbar)
                .children(filters)
                .child(body),
        )
        .into_any_element()
}

/// The word a page shows when there is no project for it to be about.
fn no_project(focus: &FocusHandle, id: &'static str, what: &'static str, cx: &App) -> AnyElement {
    let empty = EmptyState::new("No project open").icon(IconName::FolderOpen).message(format!("Open a project to see its {what}."));
    shell(focus, id, div().into_any_element(), None, div().flex().flex_1().items_center().justify_center().child(empty).into_any_element(), cx)
}

impl Workbench {
    /// Opens one of the pages, or brings its tab to the front.
    pub(crate) fn open_page(&mut self, kind: &'static str, title: &'static str, cx: &mut Context<Self>) {
        self.update_state(cx, |state| state.open_resource(kind, "", title));
    }

    /// Whether a page of `kind` is open in any layout, so the panel it reads stays alive.
    pub(crate) fn page_is_open(&self, kind: &str) -> bool {
        self.state.all_group_tabs().any(|(_, item)| matches!(item, workspace::TabItem::Resource { kind: open, .. } if open == kind))
    }

    /// Opens the GitHub page on `section`.
    pub(crate) fn open_github_page(&mut self, section: github_panel::Section, cx: &mut Context<Self>) {
        self.github_page_section = section;
        self.open_page(GITHUB_KIND, "GitHub", cx);
        cx.notify();
    }

    /// Opens the Source Control page on `section`.
    pub(crate) fn open_source_control_page(&mut self, section: git_panel::GitSection, cx: &mut Context<Self>) {
        self.git_page_section = section;
        self.open_page(SOURCE_CONTROL_KIND, "Source Control", cx);
        cx.notify();
    }

    /// Opens the Accounts page. Opening it looks at the linked GitHub account and the saved keys
    /// again, as the account menu does.
    pub(crate) fn open_accounts_page(&mut self, cx: &mut Context<Self>) {
        account::linked_accounts::refresh_github(cx);
        crate::sidebar::refresh_provider_keys(cx);
        self.open_page(ACCOUNTS_KIND, "Accounts", cx);
    }
}
