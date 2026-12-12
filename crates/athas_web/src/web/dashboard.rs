use super::{ACCOUNT, WebsiteFetch, go_to_sign_in, query, website_account, with_app};
use crate::cloud::{Fetch, Plan, WebsiteAccount, pages};
use account::widgets;
use gpui::{App, Context, Entity, Global, Window, div, prelude::*};
use serde::Deserialize;
use ui::{Button, ButtonVariant, metrics};
use wasm_bindgen::prelude::*;

#[wasm_bindgen]
extern "C" {
    #[wasm_bindgen(js_name = athasAccountRequest)]
    fn send(method: &str, path: &str, body: &str, done: JsValue);
    #[wasm_bindgen(js_name = athasAccountPanel)]
    fn show_panel(path: &str, close: JsValue);
    #[wasm_bindgen(js_name = athasAccountSummary)]
    fn load_summary(done: JsValue);
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Summary {
    available_micros: i64,
    spent_micros: i64,
    session_count: usize,
    sessions_enabled: bool,
    sessions: Vec<Session>,
    teams_access: bool,
    enterprise_access: bool,
    active: String,
    workspaces: Vec<Workspace>,
}

#[derive(Deserialize)]
struct Workspace {
    id: String,
    name: String,
}

#[derive(Deserialize)]
struct Session {
    id: String,
    title: String,
}

#[derive(Default)]
struct Dashboard {
    summary: Option<Result<Summary, ()>>,
    loading: bool,
    switch_failed: bool,
    generation: u64,
    profile: Option<Entity<super::profile::Profile>>,
}

struct Account(Entity<Dashboard>);
impl Global for Account {}

pub(super) fn install(cx: &mut App) {
    let view = cx.new(|_| Dashboard::default());
    let billing = cx.new(|_| super::billing::Billing::default());
    let integrations = cx.new(|_| super::integrations::Integrations::default());
    cx.set_global(settings_ui::WebsiteAccountView {
        account: view.clone().into(),
        billing: billing.into(),
        integrations: integrations.into(),
    });
    cx.set_global(Account(view));
}

pub(super) fn open_link(cx: &mut App) -> bool {
    let Some(path) = query("panel") else {
        return false;
    };
    if !matches!(website_account(), Some(WebsiteAccount::SignedIn { .. })) {
        go_to_sign_in();
        return true;
    }
    if crate::billing::is_billing_link(&path) {
        super::billing::open(cx);
        return true;
    }
    let page = path.split(['?', '#']).next().unwrap_or_default();
    if matches!(page, pages::INTEGRATIONS | "integrations") {
        super::integrations::open(cx);
        return true;
    }
    workbench_api::open_settings(cx, Some("account"), None);
    if !matches!(page, "overview" | "account" | pages::ACCOUNT | "/dashboard/settings/profile") {
        panel(&path);
    }
    true
}

pub(super) fn request(method: &str, path: &str, body: Option<serde_json::Value>, done: impl FnOnce(Result<serde_json::Value, String>, &mut App) + 'static) {
    let body = body.map(|body| body.to_string()).unwrap_or_default();
    send(method, path, &body, Closure::once_into_js(move |text: String, error: String| {
        let result = if error.is_empty() {
            serde_json::from_str(&text).map_err(|_| "Unexpected response from Athas.".to_string())
        } else { Err(error) };
        with_app(move |cx| done(result, cx));
    }));
}

pub(super) fn updated(cx: &mut App) {
    let view = cx.global::<Account>().0.clone();
    view.update(cx, |_, cx| cx.notify());
    cx.refresh_windows();
}

fn panel(path: &str) {
    show_panel(
        path,
        Closure::once_into_js(|| {
            ACCOUNT.set(None);
            website_account();
            with_app(|cx| {
                let view = cx.global::<Account>().0.clone();
                view.update(cx, |this, cx| {
                    this.summary = None;
                    this.refresh(cx);
                });
                cx.refresh_windows();
            });
        }),
    );
}

fn button(id: &'static str, label: &'static str, path: impl Into<String>) -> Button {
    let path = path.into();
    Button::new(id, label)
        .variant(ButtonVariant::Outline)
        .on_click(move |_, _, _| panel(&path))
}

impl Dashboard {
    fn refresh(&mut self, cx: &mut Context<Self>) {
        self.loading = true;
        self.generation += 1;
        let generation = self.generation;
        let view = cx.weak_entity();
        load_summary(Closure::once_into_js(move |json: String| {
            with_app(|cx| {
                let _ = view.update(cx, |this, cx| {
                    if this.generation == generation {
                        this.loading = false;
                        this.summary = Some(serde_json::from_str(&json).map_err(|_| ()));
                        cx.notify();
                    }
                });
            });
        }));
        cx.notify();
    }

    fn switch_workspace(&mut self, id: &str, cx: &mut Context<Self>) {
        let body = serde_json::json!({"workspaceId": id}).to_string();
        self.switch_failed = !matches!(
            WebsiteFetch.fetch("POST", "/api/workspace", Some(&body)),
            Ok((200, _))
        );
        if !self.switch_failed {
            self.refresh(cx);
        }
        cx.notify();
    }
}

impl Render for Dashboard {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let Some(WebsiteAccount::SignedIn {
            user,
            plan,
            github_connected,
            ..
        }) = ACCOUNT.with_borrow(Clone::clone)
        else {
            return Button::new("web-sign-in", "Sign In")
                .on_click(|_, _, _| go_to_sign_in())
                .into_any_element();
        };
        if !self.loading && self.summary.is_none() {
            self.refresh(cx);
        }
        let summary = self
            .summary
            .as_ref()
            .and_then(|result| result.as_ref().ok());
        let plan = if plan == Plan::Pro { "Pro" } else { "Free" };
        let credit = summary.map(|data| {
            format!(
                "AI credit · ${:.2} available · ${:.2} spent",
                data.available_micros as f64 / 1e6,
                data.spent_micros as f64 / 1e6
            )
        });
        let sync = summary.map(|data| {
            format!(
                "{} synced · Sync {}",
                data.session_count,
                if data.sessions_enabled { "on" } else { "off" }
            )
        });
        let profile = self.profile.get_or_insert_with(|| cx.new(|cx| super::profile::Profile::new(&user, window, cx)));
        let mut rows = vec![
            widgets::row(
                format!("Athas {plan}"),
                credit.map(Into::into),
                Button::new("billing", "Billing & usage").variant(ButtonVariant::Outline).on_click(|_, _, cx| super::billing::open(cx)),
                cx,
            ),
            widgets::row(
                "GitHub",
                Some(
                    if github_connected {
                        "Connected"
                    } else {
                        "Not connected"
                    }
                    .into(),
                ),
                Button::new("integrations", "Integrations").variant(ButtonVariant::Outline).on_click(|_, _, cx| super::integrations::open(cx)),
                cx,
            ),
            widgets::row(
                "AI models",
                None,
                button("models", "Configure", "/dashboard/settings/intelligence"),
                cx,
            ),
            widgets::row(
                "Cloud sessions",
                sync.map(Into::into),
                div()
                    .flex()
                    .gap(metrics::space())
                    .child(button(
                        "sync",
                        "Sync & sharing",
                        "/dashboard/settings/sessions",
                    ))
                    .child(button("sessions", "View all", "/dashboard/sessions")),
                cx,
            ),
        ];
        if let Some(data) = summary {
            if data.teams_access {
                rows.push(widgets::row(
                    "Team",
                    None,
                    button("members", "Manage members", "/dashboard/settings/team"),
                    cx,
                ));
            }
            if data.enterprise_access {
                rows.push(widgets::row(
                    "Enterprise",
                    None,
                    button(
                        "enterprise",
                        "Manage policies",
                        "/dashboard/settings/enterprise",
                    ),
                    cx,
                ));
            }
        }
        let mut body = div()
            .flex()
            .flex_col()
            .gap(metrics::space_xl())
            .child(profile.clone())
            .child(widgets::section(Some("Services"), rows, cx));
        if let Some(data) = summary {
            if data.workspaces.len() > 1 {
                let rows = data
                    .workspaces
                    .iter()
                    .enumerate()
                    .map(|(index, space)| {
                        let id = space.id.clone();
                        let active = id == data.active;
                        widgets::row(
                            space.name.clone(),
                            None,
                            Button::new(
                                ("switch-workspace", index),
                                if active { "Active" } else { "Switch" },
                            )
                            .disabled(active || self.loading)
                            .on_click(
                                cx.listener(move |this, _, _, cx| this.switch_workspace(&id, cx)),
                            ),
                            cx,
                        )
                    })
                    .collect();
                body = body.child(widgets::section(Some("Workspaces"), rows, cx));
            }
            if !data.sessions.is_empty() {
                let rows = data
                    .sessions
                    .iter()
                    .enumerate()
                    .map(|(index, session)| {
                        let path = format!(
                            "/dashboard/sessions/{}",
                            crate::cloud::encode_component(&session.id)
                        );
                        widgets::row(
                            session.title.clone(),
                            None,
                            Button::new(("open-session", index), "Open")
                                .on_click(move |_, _, _| panel(&path)),
                            cx,
                        )
                    })
                    .collect();
                body = body.child(widgets::section(Some("Recent sessions"), rows, cx));
            }
        }
        let status = if self.loading {
            "Refreshing…"
        } else if self.switch_failed {
            "Could not switch workspace"
        } else if summary.is_none() {
            "Could not load usage and sessions"
        } else {
            "Usage and sessions"
        };
        body.child(widgets::row(
            status,
            None,
            Button::new("refresh-account", "Refresh")
                .disabled(self.loading)
                .on_click(cx.listener(|this, _, _, cx| this.refresh(cx))),
            cx,
        ))
        .into_any_element()
    }
}
