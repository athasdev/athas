use super::{ACCOUNT, go_to_sign_in, query, with_app};
use crate::billing::*;
use crate::cloud::{Plan as AccountPlan, WebsiteAccount};
use account::widgets;
use gpui::{App, Context, Entity, Window, div, prelude::*};
use theme::ActiveTheme;
use ui::{Button, ButtonVariant, IconName, Tabs, TabsSize, TabsTrigger, TextInput, metrics, typography};
use wasm_bindgen::prelude::*;

#[wasm_bindgen]
extern "C" {
    #[wasm_bindgen(js_name = athasBillingData)]
    fn load(done: JsValue);
    #[wasm_bindgen(js_name = athasBillingAction)]
    fn send(method: &str, path: &str, body: &str, external: bool, done: JsValue);
}

pub(super) fn open(cx: &mut App) {
    workbench_api::open_settings(cx, Some("billing"), None);
}

#[derive(Default)]
pub(super) struct Billing {
    data: Option<Data>,
    wallet: Option<Wallet>,
    history: Option<History>,
    busy: bool,
    error: Option<String>,
    notice: Option<String>,
    annual: bool,
    usage: bool,
    requests: bool,
    comparing: bool,
    confirming: bool,
    amount: u16,
    seats: Option<Entity<TextInput>>,
    limit: Option<Entity<TextInput>>,
}

fn field(value: String, name: &'static str, window: &mut Window, cx: &mut Context<Billing>) -> Entity<TextInput> {
    let input = cx.new(|cx| TextInput::new(window, cx).placeholder(name));
    input.update(cx, |input, cx| input.set_text(value, cx));
    cx.observe(&input, |_, _, cx| cx.notify()).detach();
    input
}

fn date(value: &str) -> &str {
    value.split('T').next().unwrap_or(value)
}

fn line() -> gpui::Div {
    div().flex().flex_wrap().items_center().justify_between().gap(metrics::space_md())
}

fn detail(text: impl Into<gpui::SharedString>, cx: &App) -> gpui::Div {
    div().text_size(typography::text_sm()).text_color(cx.theme().colors.muted_foreground).child(text.into())
}

fn heading(text: &'static str) -> gpui::Div {
    div().text_size(typography::text_base()).font_weight(typography::SEMIBOLD).child(text)
}

impl Billing {
    fn reload(&mut self, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        self.busy = true;
        self.error = None;
        self.confirming = false;
        let view = cx.weak_entity();
        load(Closure::once_into_js(move |data: String, wallet: String, history: String| {
            with_app(|cx| {
                let _ = view.update(cx, |this, cx| {
                    this.busy = false;
                    let first_load = this.data.is_none();
                    this.data = serde_json::from_str(&data).ok();
                    if let Some(data) = &this.data {
                        if first_load && !query("panel").unwrap_or_default().contains("cycle=") {
                            this.annual = data.subscription.as_ref().and_then(|s| s.cycle.as_deref()) == Some("annual");
                        }
                        ACCOUNT.with_borrow_mut(|account| {
                            if let Some(WebsiteAccount::SignedIn { plan, cloud_editor, .. }) = account {
                                *plan = if data.status == "pro" { AccountPlan::Pro } else { AccountPlan::Free };
                                *cloud_editor = data.capabilities.as_ref().and_then(|c| c.cloud_editor).unwrap_or(false);
                            }
                        });
                    }
                    this.wallet = serde_json::from_str(&wallet).ok();
                    this.history = serde_json::from_str(&history).ok();
                    if this.data.is_none() {
                        this.error = Some("Could not load your subscription. Check your connection and refresh.".into());
                    }
                    if let (Some(input), Some(wallet)) = (&this.limit, &this.wallet) {
                        input.update(cx, |input, cx| input.set_text((wallet.cap_micros as f64 / 1e6).to_string(), cx));
                    }
                    cx.notify();
                });
            });
        }));
        cx.notify();
    }

    fn submit(&mut self, action: Action, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        self.busy = true;
        self.error = None;
        self.notice = None;
        let (method, path, body) = action.request();
        let external = !matches!(action, Action::Switch | Action::Limit(_));
        let view = cx.weak_entity();
        send(
            method,
            path,
            &body.to_string(),
            external,
            Closure::once_into_js(move |error: String| {
                with_app(|cx| {
                    let _ = view.update(cx, |this, cx| {
                        this.busy = false;
                        if !error.is_empty() {
                            this.error = Some(error);
                        } else if let Action::Limit(cap) = action {
                            if let Some(wallet) = &mut this.wallet {
                                wallet.cap_micros = cap;
                            }
                            this.notice = Some("Monthly limit saved.".into());
                        } else if action == Action::Switch {
                            this.notice = Some("Upgrade requested. Refresh to check your subscription.".into());
                            this.confirming = false;
                            if let Some(data) = &mut this.data {
                                data.billing.plus_upgrade = None;
                            }
                        } else {
                            this.notice = Some("Refresh after returning from the billing provider.".into());
                        }
                        cx.notify();
                    });
                });
            }),
        );
        cx.notify();
    }

    fn action(&self, id: &'static str, label: &'static str, action: Action, cx: &Context<Self>) -> Button {
        Button::new(id, label).disabled(self.busy).on_click(cx.listener(move |this, _, _, cx| this.submit(action, cx)))
    }

    fn toggle(&self, id: &'static str, labels: [&'static str; 2], active: bool, set: fn(&mut Self, bool), cx: &Context<Self>) -> Tabs {
        let view = cx.weak_entity();
        Tabs::new(id, labels.iter().map(|label| TabsTrigger::new(*label, *label)).collect(), labels[active as usize])
            .size(TabsSize::Medium)
            .natural()
            .on_change(move |value, _, cx| {
                let _ = view.update(cx, |this, cx| {
                    set(this, value.as_ref() == labels[1]);
                    cx.notify();
                });
            })
    }

    fn current(&self, data: &Data, cx: &Context<Self>) -> gpui::Div {
        let current = data.current();
        let subscription = data.subscription.as_ref();
        let plan = data.plans.iter().find(|p| p.id == current);
        let annual = subscription.and_then(|s| s.cycle.as_deref()) == Some("annual");
        let name = plan.map(|p| p.name.as_str()).unwrap_or(match current {
            "enterprise" => "Enterprise",
            "team" => "Team",
            "pro" => "Pro",
            "free" => "Free",
            _ => "Plus",
        });
        let mut description = if current == "team" {
            format!("Seat provided by {}", data.team.as_ref().unwrap().name)
        } else if current == "enterprise" {
            "Managed by your organization".into()
        } else if let Some(plus) = &data.billing.plus_upgrade {
            price(plus.price_usd, plus.cycle == "annual")
        } else if let Some(plan) = plan {
            price(if annual { plan.annual_price_usd } else { plan.monthly_price_usd }, annual)
        } else {
            "Legacy subscription".into()
        };
        if let Some(sub) = subscription {
            if let Some(end) = &sub.ends_at {
                description.push_str(&format!(" · Ends {}", date(end)));
            } else if let Some(renew) = &sub.renews_at {
                description.push_str(&format!(" · Renews {}", date(renew)));
            }
        }
        let credit = data.credits();
        let mut card = div()
            .flex()
            .flex_col()
            .gap(metrics::space_xl())
            .p(metrics::space_xl())
            .rounded(metrics::radius_lg())
            .bg(cx.theme().colors.raised)
            .shadow(cx.theme().shadows.raised.clone())
            .child(
                line()
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(metrics::space_sm())
                            .child(div().text_size(typography::text_lg()).font_weight(typography::SEMIBOLD).child(format!("Athas {name}")))
                            .child(detail(description, cx)),
                    )
                    .when(data.billing.has_billing_account || matches!(current, "plus" | "pro"), |row| {
                        row.child(
                            self.action("portal", "Manage billing", Action::Portal, cx).variant(ButtonVariant::Outline).trailing_icon(IconName::OpenExternal),
                        )
                    }),
            );
        if credit.allowance_cents > 0. {
            let spent = 1. - credit.remaining_cents / credit.allowance_cents;
            card = card.child(
                div()
                    .flex()
                    .flex_col()
                    .gap(metrics::space_md())
                    .child(
                        line()
                            .child(heading(if current == "team" { "Shared AI credit" } else { "Included AI credit" }))
                            .child(detail(format!("${:.2} left of {}", credit.remaining_cents / 100., dollars(credit.allowance_cents / 100.)), cx)),
                    )
                    .child(widgets::meter(spent as f32, cx))
                    .child(detail(format!("{} requests · Resets {}", credit.requests_count, date(&credit.period_end)), cx)),
            );
        }
        card
    }

    fn plans(&self, data: &Data, window: &mut Window, cx: &mut Context<Self>) -> gpui::Div {
        let current = data.current();
        let mut rows = Vec::new();
        let mut body = div().flex().flex_col().gap(metrics::space_lg()).child(line().child(heading("Plans")).child(self.toggle(
            "cycle",
            ["Monthly", "Annual"],
            self.annual,
            |this, value| this.annual = value,
            cx,
        )));
        for plan in &data.plans {
            let team = plan.id == "team";
            let annual = self.annual && plan.id != "free";
            let amount = if annual { plan.annual_price_usd } else { plan.monthly_price_usd };
            let enabled = plan.cta.kind == "checkout" && !plan.cta.disabled && !(annual && plan.cta.annual_disabled);
            let mut controls = div().flex().items_center().gap(metrics::space_md());
            let mut description = if let Some(credit) = plan.included_monthly_credit_usd.filter(|v| *v > 0.) {
                format!("{} AI credit per month{}", dollars(credit), if team { " per seat" } else { "" })
            } else {
                "Local editor and your own API keys".to_owned()
            };
            let unit = if plan.cta.kind == "contact" {
                "Custom".into()
            } else if team {
                format!("{} per seat", price(amount, annual))
            } else {
                price(amount, annual)
            };
            if plan.id == current {
                controls = controls.child(ui::Badge::new("Current plan").tone(ui::Tone::Accent));
            } else if team {
                let input = self.seats.as_ref().unwrap();
                let seats = input.read(cx).text().trim().parse::<u16>().ok().filter(|n| (2..=500).contains(n));
                controls = controls.child(detail("Seats", cx)).child(div().w(metrics::control_lg() * 2.).child(input.clone())).child(
                    self.action("team-checkout", "Start a team", Action::Checkout { annual, seats: Some(seats.unwrap_or(2)) }, cx)
                        .variant(ButtonVariant::Outline)
                        .disabled(self.busy || !enabled || seats.is_none()),
                );
                if let Some(count) = seats {
                    description = format!("{} for {count} seats", price(amount * f64::from(count), annual));
                    if let Some(credit) = plan.included_monthly_credit_usd {
                        description.push_str(&format!(" · {} shared AI credit/month", dollars(credit * f64::from(count))));
                    }
                } else {
                    description = "Enter between 2 and 500 seats.".into();
                }
            } else if plan.id == "pro" && current == "plus" && data.billing.plus_upgrade.is_some() {
                controls = controls.child(Button::new("review-plus", "Review upgrade").on_click(cx.listener(|this, _, _, cx| {
                    this.confirming = true;
                    cx.notify();
                })));
            } else if plan.id == "pro" && matches!(current, "free" | "team") {
                controls = controls.child(
                    self.action("pro-checkout", "Get Pro", Action::Checkout { annual, seats: None }, cx)
                        .variant(ButtonVariant::Accent)
                        .disabled(!enabled || self.busy),
                );
            } else if plan.id == "free" && matches!(current, "pro" | "plus") {
                controls = controls.child(
                    self.action("downgrade", "Cancel in portal", Action::Portal, cx).variant(ButtonVariant::Ghost).trailing_icon(IconName::OpenExternal),
                );
            } else if plan.cta.kind == "contact" {
                controls = controls.child(Button::new("enterprise-contact", "Contact sales").on_click(|_, _, _| super::open_website_page("/enterprise")));
                description = "Organization policies and dedicated support".into();
            }
            if !enabled && plan.cta.kind == "checkout" && plan.id != current && !(current == "plus" && plan.id == "pro") {
                description = if annual { "Annual checkout is unavailable." } else { "Checkout is unavailable." }.into();
            }
            let title = format!("{}  ·  {unit}", plan.name);
            let row = widgets::row(title, Some(description.into()), controls, cx);
            rows.push(row);
        }
        body = body.child(widgets::section(None, rows, cx));
        if let Some(plus) = data.billing.plus_upgrade.as_ref().filter(|_| self.confirming) {
            let annual = plus.cycle == "annual";
            body = body.child(widgets::row(
                "Switch to Pro?",
                Some(
                    format!("{} → {}. The prorated difference is charged today.", price(plus.price_usd, annual), price(plus.switch_to.price_usd, annual))
                        .into(),
                ),
                div()
                    .flex()
                    .gap(metrics::space_md())
                    .child(Button::new("keep-plus", "Keep Plus").disabled(self.busy).on_click(cx.listener(|this, _, _, cx| {
                        this.confirming = false;
                        cx.notify();
                    })))
                    .child(self.action("confirm-upgrade", "Confirm and pay", Action::Switch, cx).disabled(self.busy || !plus.switch_to.available)),
                cx,
            ));
        }
        body = body.child(Button::new("features", if self.comparing { "Hide features" } else { "Compare features" }).variant(ButtonVariant::Ghost).on_click(
            cx.listener(|this, _, _, cx| {
                this.comparing = !this.comparing;
                cx.notify();
            }),
        ));
        let amount = ui::disclosure_frame("plan-features", self.comparing, window, cx);
        if amount > 0. {
            let features = data
                .plans
                .iter()
                .map(|plan| {
                    widgets::row(plan.name.clone(), Some(plan.features.iter().map(|v| v.label.as_str()).collect::<Vec<_>>().join(" · ").into()), div(), cx)
                })
                .collect();
            body = body.children(ui::disclosure_body("plan-features", amount, widgets::section(None, features, cx), window, cx));
        }
        body
    }

    fn usage(&self, cx: &Context<Self>) -> gpui::Div {
        let mut body = div().flex().flex_col().gap(metrics::space_xl());
        if let Some(wallet) = self.wallet.as_ref().filter(|wallet| wallet.enabled != Some(false)) {
            let mut topup = div().flex().items_center().gap(metrics::space_md());
            if wallet.checkout_enabled {
                let view = cx.weak_entity();
                let triggers = [10, 20, 50, 100].iter().map(|v| TabsTrigger::new(v.to_string(), format!("${v}"))).collect();
                topup = topup
                    .child(Tabs::new("amount", triggers, self.amount.to_string()).natural().on_change(move |amount, _, cx| {
                        let _ = view.update(cx, |this, cx| {
                            this.amount = amount.parse().unwrap_or(20);
                            cx.notify();
                        });
                    }))
                    .child(self.action("topup", "Add credit", Action::TopUp(self.amount), cx).variant(ButtonVariant::Outline));
            }
            let limit = self.limit.as_ref().unwrap();
            let cap = cap_micros(limit.read(cx).text());
            let label = if cap.is_none() {
                "Enter a limit from $0 to $1,000.".to_string()
            } else {
                format!("${:.2} spent this month · Requests stop at the limit", wallet.spent_micros / 1e6)
            };
            let rows = vec![
                widgets::row("Pay-as-you-go balance", Some(format!("${:.2} available", wallet.available_micros / 1e6).into()), topup, cx),
                widgets::row(
                    "Monthly spending limit",
                    Some(label.into()),
                    div().flex().items_center().gap(metrics::space_md()).child("$").child(div().w(metrics::control_lg() * 3.).child(limit.clone())).child(
                        self.action("save-limit", "Save", Action::Limit(cap.unwrap_or_default()), cx)
                            .disabled(self.busy || cap.is_none() || cap == Some(wallet.cap_micros)),
                    ),
                    cx,
                ),
            ];
            body = body.child(widgets::section(None, rows, cx));
        } else if self.wallet.is_none() {
            body = body.child(detail("Balance unavailable. Refresh to try again.", cx));
        }
        body = body.child(line().child(heading("Usage this period")).child(self.toggle(
            "history",
            ["Models", "Requests"],
            self.requests,
            |this, value| this.requests = value,
            cx,
        )));
        let Some(history) = &self.history else {
            return body.child(detail("Usage unavailable. Refresh to try again.", cx));
        };
        if history.requests.is_empty() {
            return body.child(detail("No AI requests this period.", cx));
        }
        let rows = if self.requests {
            history
                .requests
                .iter()
                .map(|r| {
                    widgets::row(
                        r.model.clone(),
                        Some(format!("{} · {}", r.created_at.replace('T', " ").trim_end_matches('Z'), r.status).into()),
                        detail(r.cost_micros.map(|cost| format!("${:.6}", cost / 1e6)).unwrap_or_else(|| "Pending".into()), cx),
                        cx,
                    )
                })
                .collect()
        } else {
            history
                .models
                .iter()
                .map(|m| widgets::row(m.model.clone(), Some(format!("{} requests", m.requests).into()), detail(format!("${:.4}", m.cost_micros / 1e6), cx), cx))
                .collect()
        };
        body.child(widgets::section(None, rows, cx))
    }
}

impl Render for Billing {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if !matches!(ACCOUNT.with_borrow(Clone::clone), Some(WebsiteAccount::SignedIn { .. })) {
            return Button::new("billing-sign-in", "Sign in to view billing").on_click(|_, _, _| go_to_sign_in()).into_any_element();
        }
        if self.seats.is_none() {
            let link = query("panel").unwrap_or_default();
            self.annual = link.split(['?', '&']).any(|p| p == "cycle=annual");
            self.usage = link.split(['?', '&']).any(|p| p == "section=usage");
            self.amount = 20;
            self.seats = Some(field("2".into(), "Seats", window, cx));
            self.limit = Some(field(String::new(), "Monthly limit in USD", window, cx));
            self.reload(cx);
        }
        let mut body = div().flex().flex_col().gap(metrics::space_xl()).text_size(typography::text_sm()).child(
            line().child(self.toggle("billing-section", ["Subscription", "Credit & usage"], self.usage, |this, value| this.usage = value, cx)).child(
                Button::new("billing-refresh", if self.busy { "Loading…" } else { "Refresh" }).variant(ButtonVariant::Ghost).disabled(self.busy).on_click(
                    cx.listener(|this, _, _, cx| {
                        this.notice = None;
                        this.reload(cx);
                    }),
                ),
            ),
        );
        if let Some(error) = &self.error {
            body = body.child(widgets::error_text(error.clone(), cx));
        } else if let Some(notice) = &self.notice {
            body = body.child(detail(notice.clone(), cx));
        }
        if let Some(data) = &self.data {
            body = body.child(self.current(data, cx));
            if self.usage {
                body = body.child(self.usage(cx));
            } else {
                body = body.child(self.plans(data, window, cx));
            }
        }
        body.into_any_element()
    }
}
