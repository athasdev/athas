use super::{ACCOUNT, dashboard, go_to_sign_in, open_website_page, profile::input, query, with_app};
use crate::cloud::WebsiteAccount;
use account::widgets;
use gpui::{App, Context, Entity, Window, div, prelude::*};
use serde::Deserialize;
use serde_json::json;
use theme::ActiveTheme;
use ui::{Button, ButtonTone, ButtonVariant, TextInput, metrics, typography};
use wasm_bindgen::prelude::*;

#[wasm_bindgen]
extern "C" {
    #[wasm_bindgen(js_name = athasConnectGithub)]
    fn connect_github(done: JsValue);
}

pub(super) fn open(cx: &mut App) {
    workbench_api::open_settings(cx, Some("integrations"), None);
}

#[derive(Clone, Copy, PartialEq)]
enum Provider {
    Github,
    Linear,
    Vercel,
    Sentry,
}

impl Provider {
    fn info(self) -> (&'static str, &'static str, &'static str, &'static str) {
        match self {
            Self::Github => ("github", "GitHub", "Open repositories in cloud workspaces.", "https://github.com/settings/connections/applications"),
            Self::Linear => ("linear", "Linear", "Sync assigned issues with a personal API key with read access.", "https://linear.app/settings/api"),
            Self::Vercel => ("vercel", "Vercel", "Sync deployments for your personal account or team.", "https://vercel.com/account/settings/tokens"),
            Self::Sentry => ("sentry", "Sentry", "Sync organization issues with an event:read token.", "https://sentry.io/settings/account/api/auth-tokens/"),
        }
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Marketplace {
    connections: Vec<Connection>,
    github_configured: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Connection {
    provider: String,
    account_login: Option<String>,
    context: Option<String>,
    last_error: Option<String>,
    last_synced_at: Option<String>,
}

#[derive(Default)]
pub(super) struct Integrations {
    data: Option<Marketplace>,
    busy: bool,
    loaded: bool,
    error: Option<String>,
    notice: Option<String>,
    editing: Option<(Provider, bool)>,
    fields: Option<(Entity<TextInput>, Entity<TextInput>)>,
}

impl Integrations {
    fn refresh(&mut self, cx: &mut Context<Self>) {
        self.loaded = true;
        self.busy = true;
        let view = cx.weak_entity();
        dashboard::request("GET", "/api/integrations", None, move |result, cx| {
            let _ = view.update(cx, |this, cx| {
                this.busy = false;
                match result.and_then(|r| serde_json::from_value::<Marketplace>(r).map_err(|_| "Could not read connections.".to_string())) {
                    Ok(data) => {
                        let github = data.connections.iter().any(|c| c.provider == "github");
                        ACCOUNT.with_borrow_mut(|account| {
                            if let Some(WebsiteAccount::SignedIn { github_connected, .. }) = account {
                                *github_connected = github
                            }
                        });
                        this.data = Some(data);
                        dashboard::updated(cx);
                    }
                    Err(error) => this.error = Some(error),
                }
                cx.notify();
            });
        });
        cx.notify();
    }

    fn edit(&mut self, provider: Provider, disconnect: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.error = None;
        self.notice = None;
        self.editing = Some((provider, disconnect));
        self.fields = None;
        if !disconnect {
            let context = self.connection(provider).and_then(|c| c.context.as_deref()).unwrap_or_default();
            self.fields = Some((input("Access token", "", true, window, cx), input("Slug", context, false, window, cx)));
        }
        cx.notify();
    }

    fn connection(&self, provider: Provider) -> Option<&Connection> {
        self.data.as_ref()?.connections.iter().find(|item| item.provider == provider.info().0)
    }

    fn github(&mut self, cx: &mut Context<Self>) {
        self.error = None;
        self.notice = Some("Complete authorization in the GitHub tab.".into());
        self.busy = true;
        let view = cx.weak_entity();
        connect_github(Closure::once_into_js(move |message: String| {
            with_app(|cx| {
                let _ = view.update(cx, |this, cx| {
                    this.notice = None;
                    this.error = (!message.is_empty()).then_some(message);
                    this.refresh(cx);
                });
            });
        }));
        cx.notify();
    }

    fn save(&mut self, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        let Some((provider, disconnect)) = self.editing else { return };
        let (id, name, _, _) = provider.info();
        let body = if disconnect {
            None
        } else {
            let Some((token, context)) = &self.fields else { return };
            let key = token.read(cx).text().trim();
            let slug = context.read(cx).text().trim();
            if key.len() < 8 || key.len() > 4096 || (provider == Provider::Sentry && slug.is_empty()) {
                self.error = Some("Enter a valid token and complete all required fields.".into());
                cx.notify();
                return;
            }
            let body = json!({"token":key,"context":slug});
            token.update(cx, |input, cx| input.set_text("", cx));
            Some(body)
        };
        self.busy = true;
        self.error = None;
        let view = cx.weak_entity();
        dashboard::request(if disconnect { "DELETE" } else { "POST" }, &format!("/api/integrations/{id}"), body, move |result, cx| {
            let _ = view.update(cx, |this, cx| {
                this.busy = false;
                match result {
                    Ok(_) => {
                        this.editing = None;
                        this.fields = None;
                        this.notice = Some(format!("{name} {}.", if disconnect { "disconnected" } else { "connected" }));
                        this.refresh(cx);
                    }
                    Err(error) => this.error = Some(error),
                }
                cx.notify();
            });
        });
        cx.notify();
    }
}

impl Render for Integrations {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if !matches!(ACCOUNT.with_borrow(Clone::clone), Some(WebsiteAccount::SignedIn { .. })) {
            return Button::new("integrations-sign-in", "Sign in to manage integrations").on_click(|_, _, _| go_to_sign_in()).into_any_element();
        }
        if !self.loaded {
            if query("panel").is_some_and(|path| path.starts_with("/dashboard/settings/integrations?error=")) {
                self.error = Some("GitHub authorization was not completed.".into());
            }
            self.refresh(cx);
        }
        let mut body = div().flex().flex_col().gap(metrics::space_lg()).text_size(typography::text_sm()).child(
            div()
                .flex()
                .justify_between()
                .items_center()
                .child(div().text_size(typography::text_lg()).font_weight(typography::SEMIBOLD).child("Integrations"))
                .child(
                    Button::new("reload-connections", if self.busy { "Working…" } else { "Refresh" })
                        .variant(ButtonVariant::Ghost)
                        .disabled(self.busy || self.editing.is_some())
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.error = None;
                            this.notice = None;
                            this.refresh(cx);
                        })),
                ),
        );
        if let Some(text) = &self.error {
            body = body.child(widgets::error_text(text.clone(), cx));
        }
        if let Some(text) = &self.notice {
            body = body.child(div().text_color(cx.theme().colors.muted_foreground).child(text.clone()));
        }
        let Some(data) = &self.data else { return body.into_any_element() };
        let mut rows = vec![];
        for provider in [Provider::Github, Provider::Linear, Provider::Vercel, Provider::Sentry] {
            let (id, name, hint, setup) = provider.info();
            let connection = self.connection(provider);
            let github = provider == Provider::Github;
            let unavailable = github && !data.github_configured && connection.is_none();
            let mut detail = if unavailable { "GitHub authorization is unavailable.".to_owned() } else { hint.to_owned() };
            let mut controls = div().flex().items_center().gap(metrics::space_md());
            let disabled = self.busy || self.editing.is_some();
            if let Some(item) = connection {
                detail = item.account_login.as_ref().map(|login| format!("Connected as {login}")).unwrap_or_else(|| "Connected".into());
                if let Some(time) = &item.last_synced_at {
                    detail.push_str(&format!(" · Last sync {}", widgets::relative_time(Some(time))));
                }
                if let Some(error) = &item.last_error {
                    detail.push_str(&format!(" · {error}"));
                }
                controls = controls
                    .child(
                        Button::new(format!("{id}-edit"), if github { "Permissions" } else { "Reconnect" })
                            .variant(ButtonVariant::Outline)
                            .disabled(disabled)
                            .on_click(
                                cx.listener(move |this, _, window, cx| if github { open_website_page(setup) } else { this.edit(provider, false, window, cx) }),
                            ),
                    )
                    .child(
                        Button::new(format!("{id}-disconnect"), "Disconnect")
                            .variant(ButtonVariant::Ghost)
                            .disabled(disabled)
                            .on_click(cx.listener(move |this, _, window, cx| this.edit(provider, true, window, cx))),
                    );
            } else {
                controls = controls.child(
                    Button::new(format!("{id}-connect"), "Connect")
                        .variant(ButtonVariant::Outline)
                        .disabled(disabled || unavailable)
                        .on_click(cx.listener(move |this, _, window, cx| if github { this.github(cx) } else { this.edit(provider, false, window, cx) })),
                );
            }
            let mut row = div().flex().flex_col().child(widgets::row(name, Some(detail.into()), controls, cx));
            let open = self.editing.is_some_and(|(p, _)| p == provider);
            let mut editor = div().flex().flex_col().gap(metrics::space_lg()).p(metrics::space_lg());
            if let Some((_, disconnect)) = self.editing.filter(|(p, _)| *p == provider) {
                if disconnect {
                    editor = editor.child(format!("Disconnect {name} from Athas? Access to this integration will stop."));
                } else if let Some((token, context)) = &self.fields {
                    editor =
                        editor.child(widgets::field(if provider == Provider::Linear { "Personal API key" } else { "Access token" }, token.clone(), None, cx));
                    if matches!(provider, Provider::Sentry | Provider::Vercel) {
                        editor = editor.child(widgets::field(
                            if provider == Provider::Vercel { "Team slug (optional)" } else { "Organization slug" },
                            context.clone(),
                            None,
                            cx,
                        ));
                    }
                }
                editor = editor.child(
                    div()
                        .flex()
                        .items_center()
                        .justify_end()
                        .gap(metrics::space_md())
                        .when(!disconnect, |row| {
                            row.child(
                                Button::new("setup", "Create token")
                                    .variant(ButtonVariant::Ghost)
                                    .trailing_icon(ui::IconName::OpenExternal)
                                    .on_click(move |_, _, _| open_website_page(setup)),
                            )
                        })
                        .child(Button::new("cancel-connection", "Cancel").disabled(self.busy).on_click(cx.listener(|this, _, _, cx| {
                            this.editing = None;
                            this.fields = None;
                            this.error = None;
                            cx.notify();
                        })))
                        .child(
                            Button::new("submit-connection", if disconnect { "Confirm disconnect" } else { "Save connection" })
                                .disabled(self.busy)
                                .tone(if disconnect { ButtonTone::Danger } else { ButtonTone::Accent })
                                .on_click(cx.listener(|this, _, _, cx| this.save(cx))),
                        ),
                );
            }
            row = row.children(ui::disclosure(("integration", rows.len()), open, editor, window, cx));
            rows.push(row.into_any_element());
        }
        body.child(widgets::section(None, rows, cx)).into_any_element()
    }
}
