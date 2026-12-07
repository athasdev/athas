//! The secondary column beside the sidebar, and the lists that open in it.
//!
//! The Inbox had this column to itself; Usage and Accounts were menus, and Archived was a section
//! the sidebar unfolded. A menu is the wrong shape for a list you read, compare and act on, and
//! three different shapes for three rows of the same footer is three things to learn. They are
//! one shape now: [`panel`] builds every one of them from the same parts, in the same order —
//! an island, a `pane_header` with a `PaneTitle` and `pane_actions`, an optional row of filters,
//! a hairline, then the body. The Inbox is still the exemplar; these follow it.

use gpui::{AnyElement, Context, IntoElement, ParentElement, Styled, Window, div, prelude::*};
use theme::ActiveTheme;
use ui::scale::px;
use ui::OpenOutbound;
use ui::{Button, ButtonSize, ButtonVariant, EmptyState, Icon, IconName, IconSize, SidebarListItem, pane_actions, typography};

use crate::Workbench;

/// What the one secondary column is showing.
pub(crate) enum Secondary {
    Usage,
    Accounts,
    Archived,
    /// One of the Source Control footer's lists: History, stashes, remotes or tags. They opened
    /// the Command surface -- a palette over the whole window for a list that belongs beside the
    /// sidebar that opened it.
    Git(git_panel::GitSection),
    /// One of the GitHub footer's lists: releases or deployments. They opened the Command
    /// surface too, for the same wrong reason.
    GitHub(github_panel::Section),
    /// Your other machines and every session they sync. It was a section the session list
    /// unfolded, five sessions a machine; it is a footer row now, and the whole list opens here.
    #[cfg(not(target_family = "wasm"))]
    Devices,
}

impl Secondary {
    /// The footer row that opens it, for the row to light up while it is open.
    pub(crate) fn row_id(&self) -> &'static str {
        match self {
            Secondary::Usage => "sessions-usage",
            Secondary::Accounts => "sessions-accounts",
            Secondary::Archived => "sessions-archived",
            Secondary::Git(section) => section.row_id(),
            Secondary::GitHub(section) => section.row_id(),
            #[cfg(not(target_family = "wasm"))]
            Secondary::Devices => "sessions-devices",
        }
    }
}

/// The shell every panel in this column is built from: the title and its actions, whatever row of
/// filters the panel has, then its body under a hairline.
pub(crate) fn panel(
    id: &'static str,
    title: &'static str,
    detail: Option<String>,
    actions: Vec<AnyElement>,
    filters: Option<AnyElement>,
    body: AnyElement,
    cx: &mut Context<Workbench>,
) -> AnyElement {
    let header = ui::PanelHeader::new(title).when_some(detail, |this, detail| this.detail(detail)).trailing(
        pane_actions().children(actions).child(
            Button::icon("secondary-close", IconName::X)
                .variant(ButtonVariant::Ghost)
                .size(ButtonSize::Small)
                .tooltip(format!("Close {title}"))
                .on_click(cx.listener(|this, _, window, cx| this.close_secondary(window, cx))),
        ),
    );
    // Flat, like the sidebar beside it: this column sits inside the shell, it does not float
    // over it, so it takes no rounding and no shadow of its own.
    div()
        .id(id)
        .flex()
        .flex_col()
        .size_full()
        .min_h_0()
        .min_w_0()
        .overflow_hidden()
        .pt(ui::metrics::workbench_gap())
        .child(header)
        .children(filters)
        .child(div().flex().flex_col().flex_1().min_h_0().child(body))
        .into_any_element()
}

/// A list in one of these panels: its rows, or a word when it has none.
pub(crate) fn list(id: &'static str, rows: Vec<AnyElement>, empty: EmptyState, scroll: &gpui::ScrollHandle, cx: &Context<Workbench>) -> AnyElement {
    if rows.is_empty() {
        return div().flex().flex_1().items_center().justify_center().p(px(16.)).child(empty).into_any_element();
    }
    let body = div()
        .id(id)
        .flex()
        .flex_col()
        .flex_1()
        .min_h_0()
        .min_w_0()
        .overflow_y_scroll()
        .track_scroll(scroll)
        .px(ui::metrics::sidebar_inset())
        .pb(px(8.))
        .gap(px(2.))
        .children(rows);
    ui::faded_scroll(body, scroll, ui::sidebar_fade_plane(cx)).flex_1().into_any_element()
}

/// A heading between groups of rows, as the Inbox's categories read.
pub(crate) fn group(label: impl Into<gpui::SharedString>, cx: &Context<Workbench>) -> AnyElement {
    heading(label, cx.theme().colors.subtle_foreground)
}

fn heading(label: impl Into<gpui::SharedString>, colour: gpui::Hsla) -> AnyElement {
    div()
        .flex_none()
        .px(ui::metrics::sidebar_inset() + px(6.))
        .pt(px(8.))
        .pb(px(2.))
        .text_size(typography::text_caption())
        .text_color(colour)
        .child(label.into())
        .into_any_element()
}

impl Workbench {
    /// Opens one of the footer's lists in the secondary column, or closes it if it is the one
    /// already there.
    pub(crate) fn toggle_secondary(&mut self, which: Secondary, window: &mut Window, cx: &mut Context<Self>) {
        if self.secondary.as_ref().is_some_and(|open| open.row_id() == which.row_id()) {
            self.close_secondary(window, cx);
            return;
        }
        if matches!(which, Secondary::Accounts) {
            // Opening it looks at the linked GitHub account and the saved keys again, as the
            // account menu does.
            account::linked_accounts::refresh_github(cx);
            crate::sidebar::refresh_provider_keys(cx);
        }
        self.secondary = Some(which);
        self.clear_git_section(cx);
        cx.notify();
    }

    /// Whether a footer row's panel is the one open, so the row reads as pressed.
    pub(crate) fn secondary_is(&self, row_id: &str) -> bool {
        self.secondary.as_ref().is_some_and(|open| open.row_id() == row_id)
    }

    /// The panel the column draws, whichever list is open.
    pub(crate) fn render_secondary_panel(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        match self.secondary.as_ref()? {
            Secondary::Usage => Some(self.render_usage_panel(cx)),
            Secondary::Accounts => Some(self.render_accounts_panel(cx)),
            Secondary::Archived => Some(self.render_archived_panel(cx)),
            Secondary::Git(section) => self.render_git_panel_section(*section, cx),
            Secondary::GitHub(section) => self.render_github_panel_section(*section, cx),
            #[cfg(not(target_family = "wasm"))]
            Secondary::Devices => Some(self.render_devices_panel(cx)),
        }
    }

    /// Devices: every machine of this account's, each with all the sessions it syncs here. The
    /// sidebar's footer opens it, as Usage, Accounts and Archived open theirs; the whole list is
    /// here, already unfolded, because the column has the room the sidebar's section did not.
    #[cfg(not(target_family = "wasm"))]
    fn render_devices_panel(&self, cx: &mut Context<Self>) -> AnyElement {
        use collaboration::device_list;

        let colors = cx.theme().colors.clone();
        let now = workspace::now_ms() as i64;
        let sync_on = device_list::sync_on(cx);
        // Signed out there is no account to have machines: the panel says so and opens the page
        // that signs in, rather than a list that is empty for a reason it does not give.
        if !account::AccountStore::global(cx).is_some_and(|store| store.read(cx).is_signed_in()) {
            let empty = EmptyState::new("Not signed in")
                .icon(IconName::Laptop)
                .message("Sign in to Athas to see your machines and the sessions they sync.")
                .action(
                    Button::new("devices-sign-in", "Sign in")
                        .size(ButtonSize::Small)
                        .on_click(cx.listener(|this, _, window, cx| this.open_settings_page(Some("account"), window, cx))),
                );
            return panel("devices-panel", "Devices", None, Vec::new(), None, list("devices-list", Vec::new(), empty, &self.secondary_scroll, cx), cx);
        }
        let mut devices = device_list::devices(cx).to_vec();
        if !devices.iter().any(|device| device.here) {
            devices.push(device_list::this_device(now));
        }
        let elsewhere = devices.iter().filter(|device| !device.here).count();
        let mut rows: Vec<AnyElement> = Vec::new();
        for device in &devices {
            let presence = device_list::presence_of(device, now);
            let dot = match presence {
                device_list::Presence::Active => colors.success,
                device_list::Presence::Idle => colors.warning,
                device_list::Presence::Away => colors.subtle_foreground,
            };
            let synced = Some(device.last_seen).filter(|at| *at > 0).map(|at| workspace::relative_time(at as u64, now as u64));
            let detail = match (device.here, synced) {
                (true, _) => device.platform.label().to_string(),
                (false, Some(synced)) => format!("{} · {synced}", device.platform.label()),
                (false, None) => device.platform.label().to_string(),
            };
            // Rename turns the row into a field here too, where the menu that starts it is.
            if let Some((_, input, _, _)) = self.device_rename.as_ref().filter(|(key, ..)| *key == device.key) {
                rows.push(
                    div()
                        .flex()
                        .w_full()
                        .items_center()
                        .gap(ui::metrics::chrome_gap())
                        .min_h(ui::metrics::list_row())
                        .px(px(6.))
                        .py(px(2.))
                        .rounded(ui::metrics::radius_md())
                        .bg(colors.selected)
                        .child(Icon::new(device.platform.icon()).size(IconSize::XSmall).color(colors.subtle_foreground))
                        .child(div().flex_1().min_w_0().py(px(4.)).border_b_1().border_color(colors.primary).child(input.clone()))
                        .into_any_element(),
                );
                continue;
            }
            let (menu_key, menu_name) = (device.key.clone(), device.name.clone());
            rows.push(
                SidebarListItem::new(gpui::SharedString::from(format!("devices-panel-{}", device.id)), device.name.clone())
                    .leading(Icon::new(device.platform.icon()).size(IconSize::XSmall).color(colors.muted_foreground))
                    .description(detail)
                    .indicator(Some(div().flex_none().size(px(6.)).rounded_full().bg(dot)))
                    .trailing(if device.here { "This device".to_string() } else { presence.label().to_string() })
                    // The same menu the sidebar's row opens: a machine is named in one way
                    // wherever it is listed.
                    .on_secondary_mouse_down(cx.listener(move |this, event: &gpui::MouseDownEvent, window, cx| {
                        cx.stop_propagation();
                        let entries = this.device_menu_entries(&menu_key, &menu_name, cx);
                        this.show_menu("device-context", entries, event.position, gpui::Anchor::TopLeft, window, cx);
                    }))
                    .into_any_element(),
            );
            if device.sessions.is_empty() {
                rows.push(
                    div()
                        .pl(px(14.))
                        .child(ui::quiet_note(if sync_on { "No sessions synced yet" } else { "Session sync is off" }, cx).px(px(6.)).py(px(2.)))
                        .into_any_element(),
                );
                continue;
            }
            let here = device.here;
            rows.extend(device.sessions.iter().map(|session| {
                let age = Some(session.updated_at).filter(|at| *at > 0).map(|at| workspace::relative_time(at as u64, now as u64));
                let label = if session.title.trim().is_empty() { "Untitled session".to_string() } else { session.title.clone() };
                let (share_id, title, source) = (session.share_id.clone(), session.title.clone(), session.source_id.clone());
                div()
                    .pl(px(14.))
                    .child(
                        SidebarListItem::new(gpui::SharedString::from(format!("devices-panel-session-{}", session.share_id)), label)
                            .leading(Icon::new(IconName::ChatBubbleText).size(IconSize::XSmall).color(colors.subtle_foreground))
                            .trailing(div().text_size(typography::text_caption()).text_color(colors.subtle_foreground).children(age))
                            .on_click(cx.listener(move |this, _, window, cx| match (here, source.clone()) {
                                (true, Some(id)) => this.open_session(workspace::SessionId(id), window, cx),
                                (true, None) => {}
                                (false, _) => {
                                    let (share_id, title) = (share_id.clone(), title.clone());
                                    this.update_state(cx, |state| state.open_resource(collaboration::DEVICE_SESSION_KIND, &share_id, &title));
                                }
                            })),
                    )
                    .into_any_element()
            }));
        }
        // Sync off, the list is only ever this machine: the row that turns it on sits under it.
        if !sync_on {
            rows.push(
                SidebarListItem::new("devices-sync-off", "Turn on session sync")
                    .leading(Icon::new(IconName::CloudSlash).size(IconSize::XSmall).color(colors.subtle_foreground))
                    .on_click(cx.listener(|this, _, window, cx| this.open_settings_page(Some("account"), window, cx)))
                    .into_any_element(),
            );
        }
        let actions = vec![
            Button::icon("devices-sharing-settings", IconName::Settings)
                .variant(ButtonVariant::Ghost)
                .size(ButtonSize::Small)
                .tooltip("Sharing settings")
                .on_click(cx.listener(|this, _, window, cx| this.open_settings_page(Some("account"), window, cx)))
                .into_any_element(),
        ];
        let empty = EmptyState::new("No devices yet")
            .icon(IconName::Laptop)
            .message("Sign in to Athas on another machine with session sync on, and its sessions show up here.");
        let detail = match elsewhere {
            0 => "only this one".to_string(),
            1 => "1 other".to_string(),
            count => format!("{count} others"),
        };
        panel("devices-panel", "Devices", Some(detail), actions, None, list("devices-list", rows, empty, &self.secondary_scroll, cx), cx)
    }

    /// One of the Source Control footer's lists. The panel is the same shell as the rest; the
    /// rows and their actions come from the Git panel, which owns the repository.
    fn render_git_panel_section(&self, section: git_panel::GitSection, cx: &mut Context<Self>) -> Option<AnyElement> {
        let git = self.git_panel.as_ref()?.0.clone();
        let body = git.update(cx, |panel, cx| panel.section_body(section, cx));
        let id = match section {
            git_panel::GitSection::History => "git-history-panel",
            git_panel::GitSection::Stashes => "git-stashes-panel",
            git_panel::GitSection::Remotes => "git-remotes-panel",
            git_panel::GitSection::Tags => "git-tags-panel",
        };
        Some(panel(id, section.title(), None, body.actions, body.filters, list(id, body.rows, body.empty, &self.secondary_scroll, cx), cx))
    }

    /// One of the GitHub footer's lists, in the same shell as the rest. The rows and their
    /// actions come from the GitHub panel, which owns the repository and its token.
    fn render_github_panel_section(&self, section: github_panel::Section, cx: &mut Context<Self>) -> Option<AnyElement> {
        let github = self.github_panel.as_ref()?.0.clone();
        let body = github.update(cx, |panel, cx| panel.section_body(section, cx));
        let id = match section {
            github_panel::Section::Actions => "github-actions-panel",
            github_panel::Section::Deployments => "github-deployments-panel",
            _ => "github-releases-panel",
        };
        Some(panel(id, section.title(), None, body.actions, body.filters, list(id, body.rows, body.empty, &self.secondary_scroll, cx), cx))
    }

    /// Usage: what each account has left this period, then what the sessions open now have spent.
    fn render_usage_panel(&self, cx: &mut Context<Self>) -> AnyElement {
        let colors = cx.theme().colors.clone();
        let allowances = crate::agent_usage::rows(cx);
        let spend = self.session_spend(cx);
        let mut rows: Vec<AnyElement> = Vec::new();
        if !allowances.is_empty() {
            rows.push(group("Left this period", cx));
            for row in &allowances {
                let url = row.url.clone();
                let mut item = SidebarListItem::new(gpui::SharedString::from(format!("usage-{}", row.label)), row.label)
                    .leading(Icon::new(row.icon).size(IconSize::XSmall).color(colors.subtle_foreground))
                    .trailing(row.value.clone());
                if !row.detail.is_empty() {
                    item = item.description(row.detail.clone());
                }
                rows.push(match url.is_empty() {
                    true => item.into_any_element(),
                    false => item.on_click(move |_, _, cx| cx.open_outbound(&url)).into_any_element(),
                });
            }
        }
        if !spend.is_empty() {
            rows.push(group("Spent by the sessions open now", cx));
            for agent in &spend {
                rows.push(
                    SidebarListItem::new(gpui::SharedString::from(format!("spend-{}", agent.id)), agent.name.clone())
                        .leading(agent_ui::model_vendor::agent_mark(&agent.id, px(12.), colors.subtle_foreground))
                        .description(agent.detail())
                        .trailing(agent.value())
                        .into_any_element(),
                );
            }
        }
        let billing = account::urls(cx).billing();
        let actions = vec![
            Button::icon("usage-billing", IconName::CreditCard)
                .variant(ButtonVariant::Ghost)
                .size(ButtonSize::Small)
                .tooltip("Plan & Billing")
                .on_click(move |_, _, cx| cx.open_outbound(&billing))
                .into_any_element(),
            Button::icon("usage-ai-settings", IconName::Sparkle)
                .variant(ButtonVariant::Ghost)
                .size(ButtonSize::Small)
                .tooltip("AI settings")
                .on_click(cx.listener(|this, _, window, cx| this.open_settings_page(Some("ai"), window, cx)))
                .into_any_element(),
        ];
        let empty = EmptyState::new("Nothing to show")
            .icon(IconName::Activity)
            .message("No account here publishes an allowance, and no session open now has said what it spent.");
        panel(
            "usage-panel",
            "Usage",
            None, actions, None, list("usage-list", rows, empty, &self.secondary_scroll, cx), cx)
    }

    /// Accounts: the Athas account, GitHub, the agents installed here and the providers with a
    /// key. Each row goes where it is managed; the submenus the menu needed are gone.
    fn render_accounts_panel(&self, cx: &mut Context<Self>) -> AnyElement {
        let colors = cx.theme().colors.clone();
        let urls = account::urls(cx);
        let mut rows: Vec<AnyElement> = Vec::new();
        let row = |id: String, label: String, icon: IconName, trailing: Option<String>| {
            SidebarListItem::new(gpui::SharedString::from(id), label)
                .leading(Icon::new(icon).size(IconSize::XSmall).color(colors.subtle_foreground))
                .when_some(trailing, |this, trailing| this.trailing(trailing))
        };

        let subtle = colors.subtle_foreground;
        let section = |rows: &mut Vec<AnyElement>, label: &'static str, mut found: Vec<AnyElement>| {
            if found.is_empty() {
                return;
            }
            rows.push(heading(label, subtle));
            rows.append(&mut found);
        };

        let mut athas: Vec<AnyElement> = Vec::new();
        match account::AccountStore::global(cx) {
            Some(store) if store.read(cx).is_signed_in() => {
                let (name, _) = store.read(cx).identity();
                let plan = store.read(cx).plan_label();
                athas.push(
                    row("account-athas".into(), name, IconName::Sparkle, Some(plan.to_string()))
                        .on_click(cx.listener(|this, _, window, cx| this.open_settings_page(Some("account"), window, cx)))
                        .into_any_element(),
                );
            }
            Some(store) => athas.push(
                row("account-sign-in".into(), "Sign in to Athas".into(), IconName::SignIn, None)
                    .on_click(move |_, _, cx| store.update(cx, |store, cx| store.sign_in(cx)))
                    .into_any_element(),
            ),
            None => {}
        }
        section(&mut rows, "Athas", athas);

        let mut github: Vec<AnyElement> = Vec::new();
        match account::linked_accounts::github(cx) {
            Some(linked) if linked.connected => {
                let login = linked.login.unwrap_or_default();
                let profile = if login.is_empty() { "https://github.com".to_string() } else { format!("https://github.com/{login}") };
                let trailing = if login.is_empty() { "Connected".to_string() } else { login };
                github.push(
                    row("account-github".into(), "GitHub".into(), IconName::BrandGithub, Some(trailing))
                        .on_click(move |_, _, cx| cx.open_outbound(&profile))
                        .into_any_element(),
                );
            }
            _ => {
                let integrations = urls.integrations();
                github.push(
                    row("account-github-connect".into(), "Connect GitHub".into(), IconName::BrandGithub, None)
                        .on_click(move |_, _, cx| cx.open_outbound(&integrations))
                        .into_any_element(),
                );
            }
        }
        section(&mut rows, "GitHub", github);

        let mut agent_rows: Vec<AnyElement> = Vec::new();
        let agents = crate::sidebar::installed_agents(cx);
        if agents.is_empty() {
            agent_rows.push(
                row("account-install-agent".into(), "Install an agent…".into(), IconName::Plus, None)
                    .on_click(cx.listener(|this, _, window, cx| this.open_settings_page(Some("ai"), window, cx)))
                    .into_any_element(),
            );
        }
        for agent in &agents {
            agent_rows.push(
                SidebarListItem::new(gpui::SharedString::from(format!("account-agent-{}", agent.id)), agent.name.clone())
                    .leading(agent_ui::model_vendor::agent_mark(&agent.id, px(12.), colors.subtle_foreground))
                    .trailing(agent.source.clone())
                    .on_click(cx.listener(|this, _, window, cx| this.open_settings_page(Some("ai"), window, cx)))
                    .into_any_element(),
            );
        }
        section(&mut rows, "Agents", agent_rows);

        let mut provider_rows: Vec<AnyElement> = Vec::new();
        let providers = crate::sidebar::provider_keys(cx);
        if providers.is_empty() {
            provider_rows.push(
                row("account-add-key".into(), "Add an API key…".into(), IconName::Plus, None)
                    .on_click(cx.listener(|this, _, window, cx| this.open_settings_page(Some("ai"), window, cx)))
                    .into_any_element(),
            );
        }
        for provider in &providers {
            provider_rows.push(
                row(format!("account-key-{}", provider.id), provider.name.clone(), agent_ui::model_vendor::provider_icon(&provider.id), Some(provider.masked.clone()))
                    .on_click(cx.listener(|this, _, window, cx| this.open_settings_page(Some("ai"), window, cx)))
                    .into_any_element(),
            );
        }
        section(&mut rows, "Model providers", provider_rows);

        let actions = vec![
            Button::icon("accounts-settings", IconName::Settings)
                .variant(ButtonVariant::Ghost)
                .size(ButtonSize::Small)
                .tooltip("Account settings")
                .on_click(cx.listener(|this, _, window, cx| this.open_settings_page(Some("account"), window, cx)))
                .into_any_element(),
        ];
        let empty = EmptyState::new("No accounts").icon(IconName::UserCircle).message("Sign in, connect GitHub or add an API key.");
        panel(
            "accounts-panel",
            "Accounts",
            None, actions, None, list("accounts-list", rows, empty, &self.secondary_scroll, cx), cx)
    }
}
