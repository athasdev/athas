//! The Accounts page: the Athas account, GitHub, the agents installed here and the providers with
//! a key. Each row goes where it is managed.

use gpui::{AnyElement, App, Context, Entity, FocusHandle, Focusable, IntoElement, ScrollHandle, SharedString, WeakEntity, Window, prelude::*};
use theme::ActiveTheme;
use ui::scale::px;
use ui::{Button, ButtonSize, ButtonVariant, EmptyState, Icon, IconName, IconSize, OpenOutbound, SidebarListItem};

use crate::Workbench;

pub(crate) struct AccountsPage {
    workbench: WeakEntity<Workbench>,
    focus: FocusHandle,
    scroll: ScrollHandle,
}

impl Focusable for AccountsPage {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl AccountsPage {
    pub(crate) fn new(workbench: &Entity<Workbench>, cx: &mut Context<Self>) -> Self {
        cx.observe(workbench, |_, _, cx| cx.notify()).detach();
        Self { workbench: workbench.downgrade(), focus: cx.focus_handle(), scroll: ScrollHandle::new() }
    }

    /// A listener that opens a page of Settings.
    fn settings(&self, page: &'static str) -> impl Fn(&gpui::ClickEvent, &mut Window, &mut App) + 'static {
        let workbench = self.workbench.clone();
        move |_, window, cx| {
            workbench.update(cx, |this, cx| this.open_settings_page(Some(page), window, cx)).ok();
        }
    }
}

impl gpui::Render for AccountsPage {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let colors = cx.theme().colors.clone();
        let urls = account::urls(cx);
        let row = |id: String, label: String, icon: IconName, trailing: Option<String>| {
            SidebarListItem::new(SharedString::from(id), label)
                .in_content()
                .leading(Icon::new(icon).size(IconSize::XSmall).color(colors.subtle_foreground))
                .when_some(trailing, |this, trailing| this.trailing(trailing))
        };
        let mut rows: Vec<AnyElement> = Vec::new();
        let section = |rows: &mut Vec<AnyElement>, label: &'static str, mut found: Vec<AnyElement>, cx: &App| {
            if found.is_empty() {
                return;
            }
            rows.push(super::heading(label, rows.is_empty(), cx));
            rows.append(&mut found);
        };

        let mut athas: Vec<AnyElement> = Vec::new();
        match account::AccountStore::global(cx) {
            Some(store) if store.read(cx).is_signed_in() => {
                let (name, _) = store.read(cx).identity();
                let plan = store.read(cx).plan_label();
                athas.push(row("account-athas".into(), name, IconName::Sparkle, Some(plan.to_string())).on_click(self.settings("account")).into_any_element());
            }
            Some(store) => athas.push(
                row("account-sign-in".into(), "Sign in to Athas".into(), IconName::SignIn, None)
                    .on_click(move |_, _, cx| store.update(cx, |store, cx| store.sign_in(cx)))
                    .into_any_element(),
            ),
            None => {}
        }
        section(&mut rows, "Athas", athas, cx);

        let github = match account::linked_accounts::github(cx) {
            Some(linked) if linked.connected => {
                let login = linked.login.unwrap_or_default();
                let profile = if login.is_empty() { "https://github.com".to_string() } else { format!("https://github.com/{login}") };
                let trailing = if login.is_empty() { "Connected".to_string() } else { login };
                row("account-github".into(), "GitHub".into(), IconName::BrandGithub, Some(trailing)).on_click(move |_, _, cx| cx.open_outbound(&profile))
            }
            _ => {
                let integrations = urls.integrations();
                row("account-github-connect".into(), "Connect GitHub".into(), IconName::BrandGithub, None).on_click(move |_, _, cx| cx.open_outbound(&integrations))
            }
        };
        section(&mut rows, "GitHub", vec![github.into_any_element()], cx);

        let agents = crate::sidebar::installed_agents(cx);
        let mut agent_rows: Vec<AnyElement> = Vec::new();
        if agents.is_empty() {
            agent_rows.push(row("account-install-agent".into(), "Install an agent…".into(), IconName::Plus, None).on_click(self.settings("ai")).into_any_element());
        }
        for agent in &agents {
            agent_rows.push(
                SidebarListItem::new(SharedString::from(format!("account-agent-{}", agent.id)), agent.name.clone())
                    .in_content()
                    .leading(agent_ui::model_vendor::agent_mark(&agent.id, px(12.), colors.subtle_foreground))
                    .trailing(agent.source.clone())
                    .on_click(self.settings("ai"))
                    .into_any_element(),
            );
        }
        section(&mut rows, "Agents", agent_rows, cx);

        let providers = crate::sidebar::provider_keys(cx);
        let mut provider_rows: Vec<AnyElement> = Vec::new();
        if providers.is_empty() {
            provider_rows.push(row("account-add-key".into(), "Add an API key…".into(), IconName::Plus, None).on_click(self.settings("ai")).into_any_element());
        }
        for provider in &providers {
            provider_rows.push(
                row(format!("account-key-{}", provider.id), provider.name.clone(), agent_ui::model_vendor::provider_icon(&provider.id), Some(provider.masked.clone()))
                    .on_click(self.settings("ai"))
                    .into_any_element(),
            );
        }
        section(&mut rows, "Model providers", provider_rows, cx);

        let settings = Button::new("accounts-settings", "Account settings")
            .leading_icon(IconName::Settings)
            .variant(ButtonVariant::Ghost)
            .size(ButtonSize::Small)
            .on_click(self.settings("account"))
            .into_any_element();
        let empty = EmptyState::new("No accounts").icon(IconName::UserCircle).message("Sign in, connect GitHub or add an API key.");
        let toolbar = super::toolbar(super::title("Accounts", None, cx), None, vec![settings]);
        super::shell(&self.focus, "accounts-page", toolbar, None, super::list("accounts-page-list", rows, empty, &self.scroll), cx)
    }
}
