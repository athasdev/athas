use serde::Deserialize;
use serde_json::{Value, json};

pub fn is_billing_link(path: &str) -> bool {
    matches!(path.split(['?', '#']).next(), Some("billing" | "/dashboard/billing" | "/dashboard/settings" | crate::cloud::pages::BILLING))
}

#[derive(Deserialize)]
pub struct Data {
    pub status: String,
    pub capabilities: Option<Capabilities>,
    pub subscription: Option<Subscription>,
    pub team: Option<Team>,
    pub plans: Vec<Plan>,
    pub billing: Details,
    pub intelligence: Intelligence,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Capabilities {
    pub cloud_editor: Option<bool>,
}

#[derive(Deserialize)]
pub struct Subscription {
    pub plan: String,
    pub cycle: Option<String>,
    pub renews_at: Option<String>,
    pub ends_at: Option<String>,
}

#[derive(Deserialize)]
pub struct Team {
    pub name: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Details {
    pub has_billing_account: bool,
    pub plus_upgrade: Option<Legacy>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Legacy {
    pub cycle: String,
    pub price_usd: f64,
    pub switch_to: Upgrade,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Upgrade {
    pub price_usd: f64,
    pub available: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Plan {
    pub id: String,
    pub name: String,
    pub monthly_price_usd: f64,
    pub annual_price_usd: f64,
    pub included_monthly_credit_usd: Option<f64>,
    pub features: Vec<Feature>,
    pub cta: Cta,
}

#[derive(Deserialize)]
pub struct Feature {
    pub label: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Cta {
    pub disabled: bool,
    pub annual_disabled: bool,
    pub kind: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Intelligence {
    pub credits: Credits,
    pub team_credits: Option<Credits>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Credits {
    pub allowance_cents: f64,
    pub remaining_cents: f64,
    pub period_end: String,
    pub requests_count: u64,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Wallet {
    pub enabled: Option<bool>,
    pub checkout_enabled: bool,
    pub available_micros: f64,
    pub spent_micros: f64,
    pub cap_micros: u64,
}

#[derive(Deserialize)]
pub struct History {
    pub models: Vec<Model>,
    pub requests: Vec<Request>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Model {
    pub model: String,
    pub requests: u64,
    pub cost_micros: f64,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Request {
    pub model: String,
    pub created_at: String,
    pub cost_micros: Option<f64>,
    pub status: String,
}

impl Data {
    pub fn current(&self) -> &'static str {
        if self.status != "pro" {
            return "free";
        }
        match self.subscription.as_ref().map(|s| s.plan.as_str()) {
            Some("teams") if self.team.is_some() => "team",
            Some("plus") => "plus",
            Some("enterprise") => "enterprise",
            _ => "pro",
        }
    }

    pub fn credits(&self) -> &Credits {
        if self.current() == "team" {
            if let Some(credits) = &self.intelligence.team_credits {
                return credits;
            }
        }
        &self.intelligence.credits
    }
}

pub fn dollars(amount: f64) -> String {
    if amount.fract() == 0. { format!("${amount:.0}") } else { format!("${amount:.2}") }
}

pub fn price(amount: f64, annual: bool) -> String {
    format!("{}/{}", dollars(amount), if annual { "year" } else { "month" })
}

pub fn cap_micros(input: &str) -> Option<u64> {
    let dollars = input.trim().parse::<f64>().ok()?;
    (0.0..=1000.0).contains(&dollars).then(|| (dollars * 1e6).round() as u64)
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Action {
    Portal,
    Checkout { annual: bool, seats: Option<u16> },
    TopUp(u16),
    Limit(u64),
    Switch,
}

impl Action {
    pub fn request(self) -> (&'static str, &'static str, Value) {
        match self {
            Self::Portal => ("POST", "/api/billing/portal", json!({})),
            Self::Checkout { annual, seats } => {
                let cycle = if annual { "annual" } else { "monthly" };
                match seats {
                    Some(seats) => ("POST", "/api/billing/team/checkout", json!({ "cycle": cycle, "seats": seats })),
                    None => (
                        "POST",
                        "/api/billing/checkout",
                        json!({ "plan": "pro", "cycle": cycle, "redirectPath": "/dashboard/settings/billing?checkout=success" }),
                    ),
                }
            }
            Self::TopUp(amount) => ("POST", "/api/ai/checkout", json!({ "amount": amount })),
            Self::Limit(micros) => ("PATCH", "/api/ai/wallet", json!({ "capMicros": micros })),
            Self::Switch => ("POST", "/api/billing/switch-plan", json!({})),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn old_links_stay_inside_settings() {
        for link in ["billing", "/dashboard/settings/billing?cycle=annual&plan=pro", "/dashboard/settings/billing?checkout=success", "/dashboard/billing"] {
            assert!(is_billing_link(link));
        }
        assert!(!is_billing_link("/dashboard/settings/account?next=billing"));
    }

    #[test]
    fn team_uses_the_shared_allowance_only_for_a_team_seat() {
        let credit = |amount| json!({"allowanceCents":amount,"remainingCents":0,"periodEnd":"2027-01-01","requestsCount":1});
        let mut data: Data = serde_json::from_value(json!({
            "status":"pro","subscription":{"plan":"teams"},"team":{"name":"Example"},
            "billing":{"hasBillingAccount":false},"plans":[],
            "intelligence":{"credits":credit(2000),"teamCredits":credit(8000)}
        }))
        .unwrap();
        assert_eq!(data.current(), "team");
        assert_eq!(data.credits().allowance_cents, 8000.);
        data.subscription.as_mut().unwrap().plan = "pro".into();
        assert_eq!(data.current(), "pro");
        assert_eq!(data.credits().allowance_cents, 2000.);
    }

    #[test]
    fn limits_use_microdollars() {
        assert_eq!(cap_micros(" 12.34 "), Some(12_340_000));
        assert_eq!(cap_micros("0"), Some(0));
        for invalid in ["", "NaN", "-1", "1000.01"] {
            assert_eq!(cap_micros(invalid), None);
        }
    }

    #[test]
    fn team_and_personal_orders_are_separate() {
        let (_, url, body) = Action::Checkout { annual: true, seats: Some(4) }.request();
        assert_eq!(url, "/api/billing/team/checkout");
        assert_eq!(body, json!({"cycle":"annual","seats":4}));
        let (_, url, body) = Action::Checkout { annual: false, seats: None }.request();
        assert_eq!(url, "/api/billing/checkout");
        assert_eq!(body["cycle"], "monthly");
        assert!(!body.as_object().unwrap().contains_key("seats"));
    }
}
