//! What is left on the accounts the agents run on, for the composer.
//!
//! Two accounts can answer. The Athas account reports its included credit with the plan, so it
//! costs nothing to read. GitHub answers for Copilot from `/copilot_internal/user` — see
//! `crates/github/src/copilot.rs` for why that endpoint and not a documented one — which is a
//! request, so it is fetched in the background and cached.
//!
//! Claude and Codex subscriptions report their rate-limit windows (the five-hour session, the
//! week) to their own CLIs, not over ACP; `agent_ui::plan_usage` asks the same places the CLIs do,
//! and each window gets a row. The other ACP agents publish no quota, so they have no row rather
//! than one that guesses.

use agent_ui::hosted_usage::{self, Level};
use agent_ui::plan_usage::{self, PlanUsage};
use gpui::{App, Global};
#[cfg(not(target_family = "wasm"))]
use gpui::AppContext as _;
use ui::{Button, ButtonSize, ButtonVariant, IconName, MenuEntry, MenuItem, MenuMeter, OpenOutbound, ProgressTone};
use workspace::now_ms;

/// How long Copilot's allowance is shown before it is asked for again. It moves per request, but
/// the composer is ambient — a minute of staleness is cheaper than a request per render.
const COPILOT_TTL_MS: u64 = 5 * 60 * 1000;

/// The Claude and Codex windows are asked for as often: the CLIs keep them current while they run,
/// and Anthropic's endpoint refuses clients that poll it faster.
const PLAN_TTL_MS: u64 = 5 * 60 * 1000;

/// When it was last asked for, and the answer (`None` once a request came back empty).
struct Cached<T>(u64, Option<T>);

impl<T> Default for Cached<T> {
    fn default() -> Self {
        Self(0, None)
    }
}

impl<T: 'static> Global for Cached<T> {}

/// The two subscriptions are cached apart, so each has its own global.
#[derive(Clone, PartialEq)]
struct ClaudePlan(PlanUsage);
#[derive(Clone, PartialEq)]
struct CodexPlan(PlanUsage);

/// One account's standing, as the composer draws it.
#[derive(Clone, Debug, PartialEq)]
pub struct UsageRow {
    pub id: &'static str,
    pub icon: IconName,
    /// The account, such as `Claude` or `Copilot`.
    pub label: String,
    /// Which allowance of the account: `5-hour`, `Weekly`, `Premium requests`.
    pub window: String,
    /// The plan, as the menu's heading names it: `Max`, `Pro Lite`.
    pub plan: Option<String>,
    /// Under the bar, such as `Resets in 3h 20m`.
    pub note: Option<String>,
    /// What is left, such as `764 left` or `$4.20 left`.
    pub value: String,
    /// The whole story, for the tooltip.
    pub detail: String,
    /// How much of the allowance is spent, 0 to 100.
    pub used_percent: f32,
    pub tone: ProgressTone,
    /// Where clicking the row goes.
    pub url: String,
}

/// The tone a share of spend reads as: the last fifth is worth noticing, nothing left is a problem.
fn tone_for(used_percent: f32) -> ProgressTone {
    if used_percent >= 100. {
        ProgressTone::Error
    } else if used_percent >= 80. {
        ProgressTone::Warning
    } else {
        ProgressTone::Accent
    }
}

/// `1500` as `1,500`, which is how an allowance reads.
fn grouped(count: i64) -> String {
    let digits = count.abs().to_string();
    let mut out = String::with_capacity(digits.len() + digits.len() / 3);
    for (index, digit) in digits.chars().enumerate() {
        if index > 0 && (digits.len() - index) % 3 == 0 {
            out.push(',');
        }
        out.push(digit);
    }
    if count < 0 { format!("-{out}") } else { out }
}

/// `2026-12-01` as `Dec 1`, the way the Athas row says its reset. The day is already the
/// account's own reset date, so it is read as written rather than shifted into local time.
fn reset_label(date: &str) -> Option<String> {
    const MONTHS: [&str; 12] = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];
    let (month, day) = date.get(..10)?.split_once('-').and_then(|(_, rest)| rest.split_once('-'))?;
    let month = MONTHS.get(month.parse::<usize>().ok()?.checked_sub(1)?)?;
    let day: u32 = day.parse().ok()?;
    (1..=31).contains(&day).then(|| format!("{month} {day}"))
}

/// Copilot's row, when the plan meters the allowance.
pub fn copilot_row(allowance: &github_panel::copilot::CopilotAllowance) -> Option<UsageRow> {
    let premium = allowance.premium.as_ref().filter(|quota| quota.is_metered())?;
    let used_percent = premium.used_fraction() * 100.;
    let mut detail = format!("{} of {} premium requests left", grouped(premium.remaining), grouped(premium.entitlement));
    let resets = allowance.resets_on.as_deref().and_then(reset_label);
    if let Some(resets) = resets.as_deref() {
        detail.push_str(&format!(" · resets {resets}"));
    }
    Some(UsageRow {
        id: "copilot",
        icon: IconName::BrandGithub,
        label: "Copilot".into(),
        window: "Premium requests".into(),
        plan: None,
        note: Some(match resets {
            Some(resets) => format!("{} of {} · resets {resets}", grouped(premium.remaining), grouped(premium.entitlement)),
            None => format!("{} of {}", grouped(premium.remaining), grouped(premium.entitlement)),
        }),
        value: format!("{} left", grouped(premium.remaining)),
        detail,
        used_percent,
        tone: tone_for(used_percent),
        url: "https://github.com/settings/copilot".to_string(),
    })
}

/// The Athas account's row, when the plan includes credit.
pub fn athas_row(usage: &hosted_usage::HostedUsage, account_url: String) -> UsageRow {
    let used_percent = usage.used_percent as f32;
    let value = match usage.level {
        Level::Exhausted => "none left".to_string(),
        Level::IncludedExhausted => {
            let balance = usage.wallet_balance_cents.unwrap_or(0);
            format!("{} balance", hosted_usage::format_cents(balance))
        }
        _ => format!("{} left", hosted_usage::format_cents(usage.remaining_cents)),
    };
    let mut detail = format!(
        "{} of {} included credit left",
        hosted_usage::format_cents(usage.remaining_cents),
        hosted_usage::format_cents(usage.allowance_cents)
    );
    if let Some(resets) = usage.resets.as_deref() {
        detail.push_str(&format!(" · resets {resets}"));
    }
    UsageRow {
        id: "athas",
        icon: IconName::Sparkle,
        label: "Athas AI".into(),
        window: "Included credit".into(),
        plan: None,
        note: usage.resets.as_deref().map(|resets| format!("Resets {resets}")),
        value,
        detail,
        used_percent,
        tone: tone_for(used_percent),
        url: account_url,
    }
}

/// The cached answer of type `T`, asking again through `fetch` once it is older than `ttl`. `None`
/// until the first answer arrives. With `keep`, an empty answer leaves the last one in place: a
/// Claude token expires between runs of Claude Code, and the windows it last reported still hold.
fn cached<T: Clone + PartialEq + 'static>(
    ttl: u64,
    keep: bool,
    fetch: impl FnOnce(&mut App) -> Option<gpui::Task<Option<T>>> + 'static,
    cx: &mut App,
) -> Option<T> {
    let (asked_at, value) = {
        let cached = cx.default_global::<Cached<T>>();
        (cached.0, cached.1.clone())
    };
    if asked_at == 0 || now_ms().saturating_sub(asked_at) > ttl {
        // Mark the request before spawning it, so the next render does not start another.
        cx.default_global::<Cached<T>>().0 = now_ms();
        // `rows` runs while the composer renders, so the request is started after it, as the
        // app's other background reads are.
        cx.defer(move |cx| {
            let Some(fetch) = fetch(cx) else { return };
            cx.spawn(async move |cx| {
                let fetched = fetch.await;
                cx.update(|cx| {
                    let cached = cx.default_global::<Cached<T>>();
                    if (fetched.is_some() || !keep) && cached.1 != fetched {
                        cached.1 = fetched;
                        cx.refresh_windows();
                    }
                });
            })
            .detach();
        });
    }
    value
}

#[cfg(not(target_family = "wasm"))]
fn claude_plan(cx: &mut App) -> Option<PlanUsage> {
    cached(PLAN_TTL_MS, true, |cx| Some(cx.background_spawn(async { plan_usage::claude_usage().map(ClaudePlan) })), cx).map(|plan| plan.0)
}

#[cfg(not(target_family = "wasm"))]
fn codex_plan(cx: &mut App) -> Option<PlanUsage> {
    cached(
        PLAN_TTL_MS,
        true,
        |cx| {
            let executor = cx.background_executor().clone();
            Some(cx.background_spawn(async move { plan_usage::codex_usage(executor).await.map(CodexPlan) }))
        },
        cx,
    )
    .map(|plan| plan.0)
}

/// The web build has neither CLI to ask.
#[cfg(target_family = "wasm")]
fn claude_plan(_: &mut App) -> Option<PlanUsage> {
    None
}

#[cfg(target_family = "wasm")]
fn codex_plan(_: &mut App) -> Option<PlanUsage> {
    None
}

/// A subscription's rows, one per window: `Claude · 5-hour` with `66% left`, and the reset and
/// plan in the detail.
pub fn plan_rows(id: &'static str, icon: IconName, name: &str, usage: &PlanUsage, url: &str, now: i64) -> Vec<UsageRow> {
    let plan = usage.plan.as_deref().map(plan_usage::plan_label);
    usage
        .windows
        .iter()
        .map(|window| {
            let used_percent = window.used_at(now);
            let left = (100. - used_percent).max(0.);
            let mut detail = format!("{:.0}% of the {} limit used", used_percent, window.label.to_lowercase());
            let resets = window.resets_at.filter(|resets| *resets > now).map(|resets| plan_usage::reset_label(resets, now));
            if let Some(resets) = resets.as_deref() {
                detail.push_str(&format!(" · resets {resets}"));
            }
            if let Some(plan) = plan.as_deref() {
                detail.push_str(&format!(" · {plan}"));
            }
            UsageRow {
                id,
                icon,
                label: name.to_string(),
                window: window.label.clone(),
                plan: plan.clone(),
                note: resets.map(|resets| format!("Resets {resets}")),
                value: format!("{left:.0}% left"),
                detail,
                used_percent,
                tone: tone_for(used_percent),
                url: url.to_string(),
            }
        })
        .collect()
}

/// Sample rows the headless snapshot draws instead of live accounts, so the composer can be seen
/// without signing in.
#[derive(Default)]
struct SampleUsage(Option<Vec<UsageRow>>);

impl Global for SampleUsage {}

/// Draws `rows` in the composer in place of the real accounts.
pub fn set_sample_rows(rows: Vec<UsageRow>, cx: &mut App) {
    cx.set_global(SampleUsage(Some(rows)));
}

/// Every account with something to report, in the order the composer shows them. Empty when no
/// account is connected, which is what keeps the composer out of the way.
pub fn rows(cx: &mut App) -> Vec<UsageRow> {
    if let Some(sample) = cx.try_global::<SampleUsage>().and_then(|sample| sample.0.clone()) {
        return sample;
    }
    let mut rows = Vec::new();
    let athas = account::AccountStore::global(cx).and_then(|store| {
        let store = store.read(cx);
        store
            .is_signed_in()
            .then(|| store.subscription().and_then(|subscription| subscription.credits.as_ref()).and_then(hosted_usage::usage))
            .flatten()
    });
    if let Some(usage) = athas {
        rows.push(athas_row(&usage, account::urls(cx).billing()));
    }
    let now = (now_ms() / 1000) as i64;
    if let Some(usage) = claude_plan(cx) {
        rows.extend(plan_rows("claude", IconName::BrandClaude, "Claude", &usage, "https://claude.ai/settings/usage", now));
    }
    if let Some(usage) = codex_plan(cx) {
        rows.extend(plan_rows("codex", IconName::BrandOpenai, "Codex", &usage, "https://chatgpt.com/codex/settings/usage", now));
    }
    let copilot = cached(COPILOT_TTL_MS, false, github_panel::copilot::allowance, cx);
    if let Some(allowance) = copilot {
        rows.extend(copilot_row(&allowance));
    }
    rows
}

/// The usage source behind a session's agent: `claude` for Claude Code, `codex` for Codex,
/// `copilot` for the Copilot CLI, `athas` for the built-in agent. `None` for an agent whose
/// account reports nothing.
pub fn source_for(agent: &str) -> Option<&'static str> {
    let agent = agent.strip_prefix(extensions::AGENT_ID_PREFIX).unwrap_or(agent);
    let agent = agent_ui::acp::agents::catalog_id(agent);
    if agent.contains("claude") {
        Some("claude")
    } else if agent.contains("codex") {
        Some("codex")
    } else if agent.contains("copilot") {
        Some("copilot")
    } else if agent == agent_ui::builtin::AGENT_ID || agent == "athas-agent" {
        Some("athas")
    } else {
        None
    }
}

/// The rows the session's agent draws on, and everyone else's.
fn split(rows: Vec<UsageRow>, agent: &str) -> (Vec<UsageRow>, Vec<UsageRow>) {
    let source = source_for(agent);
    rows.into_iter().partition(|row| Some(row.id) == source)
}

fn tightest(rows: &[UsageRow]) -> Option<&UsageRow> {
    rows.iter().max_by(|a, b| a.used_percent.total_cmp(&b.used_percent))
}

/// The composer's usage control: a ring for the agent's tightest allowance, or every account's
/// when the agent's own reports nothing.
pub(crate) fn usage_button(workbench: gpui::WeakEntity<crate::Workbench>, agent: &str, cx: &mut App) -> Button {
    let button = Button::new("composer-usage", "Usage")
        .icon_only()
        .size(ButtonSize::Small)
        .variant(ButtonVariant::Ghost);
    let (own, others) = split(rows(cx), agent);
    let button = match tightest(&own).or_else(|| tightest(&others)) {
        Some(row) => button
            .leading(ui::ProgressCircle::new(row.used_percent).tone(row.tone))
            .tooltip(format!("{} {} · {}", row.label, row.window, row.value)),
        None => button.leading(ui::ProgressCircle::new(0.)).tooltip("Usage · No allowance reported"),
    };
    let agent = agent.to_string();
    button.on_click(move |event, window, cx| {
        workbench.update(cx, |this, cx| {
            let entries = this.usage_entries(&agent, cx);
            let mut position = event.position();
            position.y -= ui::metrics::control_sm();
            this.show_menu("composer-usage", entries, position, gpui::Anchor::BottomRight, window, cx);
        }).ok();
    })
}

/// A row as a meter: the allowance, what is left, a bar of what is spent, and when it resets.
fn meter(row: &UsageRow) -> MenuEntry {
    MenuMeter {
        label: row.window.clone().into(),
        value: row.value.clone().into(),
        percent: row.used_percent,
        tone: row.tone,
        note: row.note.clone().map(Into::into),
    }
    .into()
}

/// `Claude · Max`: an account's heading over its meters.
fn heading(row: &UsageRow) -> MenuEntry {
    MenuEntry::Label(match row.plan.as_deref() {
        Some(plan) => format!("{} · {plan}", row.label),
        None => row.label.clone(),
    }.into())
}

/// Every account's meters, one heading per account, in the order the rows come.
fn meters(rows: &[UsageRow]) -> Vec<MenuEntry> {
    let mut entries = Vec::new();
    for (index, row) in rows.iter().enumerate() {
        if index == 0 || rows[index - 1].id != row.id {
            if index > 0 {
                entries.push(MenuEntry::Separator);
            }
            entries.push(heading(row));
        }
        entries.push(meter(row));
    }
    entries
}

impl crate::Workbench {
    pub(crate) fn usage_entries(&self, agent: &str, cx: &mut gpui::Context<Self>) -> Vec<MenuEntry> {
        let mut entries = Vec::new();
        let (own, others) = split(rows(cx), agent);
        if own.is_empty() {
            entries.extend(meters(&others));
        } else {
            entries.extend(meters(&own));
            if let Some(row) = own.first().filter(|row| !row.url.is_empty()) {
                let url = row.url.clone();
                entries.push(MenuItem::new(format!("{} usage", row.label)).icon(row.icon).external().on_select(move |_, cx| cx.open_outbound(&url)).into());
            }
            if !others.is_empty() {
                entries.push(MenuEntry::Separator);
                entries.push(MenuItem::new("Other usage").icon(IconName::Activity).submenu(meters(&others)).into());
            }
        }
        if !entries.is_empty() {
            entries.push(MenuEntry::Separator);
        }
        entries.push(MenuEntry::Label("Open sessions".into()));
        let spend = self.session_spend(cx);
        if spend.is_empty() {
            entries.push(MenuEntry::Text("No usage reported yet.".into()));
        }
        for agent in spend {
            entries.push(MenuEntry::Text(format!("{} · {} · {}", agent.name, agent.value(), agent.detail()).into()));
        }
        let billing = account::urls(cx).billing();
        let weak = cx.weak_entity();
        entries.push(MenuEntry::Separator);
        entries.push(MenuItem::new("Plan & Billing").icon(IconName::CreditCard).external()
            .on_select(move |_, cx| cx.open_outbound(&billing)).into());
        entries.push(MenuItem::new("AI settings").icon(IconName::Sparkle)
            .on_select(move |window, cx| {
                weak.update(cx, |this, cx| this.open_settings_page(Some("ai"), window, cx)).ok();
            }).into());
        entries
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use github_panel::copilot::{CopilotAllowance as Allowance, CopilotQuota};

    fn quota(remaining: i64, entitlement: i64) -> CopilotQuota {
        CopilotQuota { unlimited: false, remaining, entitlement, percent_remaining: 0. }
    }

    #[test]
    fn each_agent_reads_its_own_account() {
        assert_eq!(source_for("claude-code"), Some("claude"));
        assert_eq!(source_for("claude-acp"), Some("claude"));
        assert_eq!(source_for("codex"), Some("codex"));
        assert_eq!(source_for("acp.codex-acp"), Some("codex"));
        assert_eq!(source_for("github-copilot-cli"), Some("copilot"));
        assert_eq!(source_for("athas"), Some("athas"));
        assert_eq!(source_for("gemini"), None);
    }

    #[test]
    fn a_subscriptions_windows_become_rows() {
        let usage = PlanUsage {
            plan: Some("max".into()),
            windows: vec![
                plan_usage::PlanWindow { label: "5-hour".into(), used_percent: 34., resets_at: Some(100 + 3 * 3600) },
                plan_usage::PlanWindow { label: "Weekly".into(), used_percent: 90., resets_at: Some(50) },
            ],
        };
        let rows = plan_rows("claude", IconName::BrandClaude, "Claude", &usage, "u", 100);
        assert_eq!((rows[0].window.as_str(), rows[0].value.as_str()), ("5-hour", "66% left"));
        assert_eq!(rows[0].note.as_deref(), Some("Resets in 3h"));
        assert_eq!(rows[0].plan.as_deref(), Some("Max"));
        // A window past its reset has started over.
        assert_eq!((rows[1].value.as_str(), rows[1].note.as_deref()), ("100% left", None));
        let (own, others) = split(rows.clone(), "claude-code");
        assert_eq!((own.len(), others.len()), (2, 0));
        let (own, others) = split(rows, "codex");
        assert_eq!((own.len(), others.len()), (0, 2));
    }

    #[test]
    fn groups_thousands() {
        assert_eq!(grouped(0), "0");
        assert_eq!(grouped(764), "764");
        assert_eq!(grouped(1500), "1,500");
        assert_eq!(grouped(1234567), "1,234,567");
    }

    #[test]
    fn reads_the_reset_day() {
        assert_eq!(reset_label("2026-12-01").as_deref(), Some("Dec 1"));
        assert_eq!(reset_label("2026-12-01T00:00:00.000Z").as_deref(), Some("Dec 1"));
        assert_eq!(reset_label("whenever"), None);
    }

    #[test]
    fn copilots_row_says_what_is_left() {
        let allowance = Allowance {
            plan: Some("individual".into()),
            premium: Some(quota(764, 1500)),
            resets_on: Some("2026-12-01".into()),
        };
        let row = copilot_row(&allowance).unwrap();
        assert_eq!(row.value, "764 left");
        assert_eq!(row.detail, "764 of 1,500 premium requests left · resets Dec 1");
        assert_eq!(row.tone, ProgressTone::Accent);
        assert!((row.used_percent - 49.066).abs() < 0.01);
    }

    #[test]
    fn an_unmetered_or_spent_allowance() {
        // Unlimited and no-entitlement plans have nothing to draw.
        let unlimited = Allowance { premium: Some(CopilotQuota { unlimited: true, ..quota(0, 1500) }), ..Default::default() };
        assert_eq!(copilot_row(&unlimited), None);
        assert_eq!(copilot_row(&Allowance::default()), None);
        // The last fifth warns; nothing left reads as a problem.
        let low = Allowance { premium: Some(quota(100, 1500)), ..Default::default() };
        assert_eq!(copilot_row(&low).unwrap().tone, ProgressTone::Warning);
        let spent = Allowance { premium: Some(quota(0, 1500)), ..Default::default() };
        let spent = copilot_row(&spent).unwrap();
        assert_eq!(spent.tone, ProgressTone::Error);
        assert_eq!(spent.value, "0 left");
    }

    #[test]
    fn the_athas_row_follows_the_level() {
        let usage = hosted_usage::HostedUsage {
            used_percent: 25,
            level: Level::Ok,
            remaining_cents: 750,
            allowance_cents: 1000,
            wallet_balance_cents: None,
            resets: Some("Dec 1".into()),
        };
        let row = athas_row(&usage, "https://athas.dev/account".into());
        assert_eq!(row.value, "$7.50 left");
        assert_eq!(row.detail, "$7.50 of $10.00 included credit left · resets Dec 1");

        let spent = hosted_usage::HostedUsage { used_percent: 100, level: Level::IncludedExhausted, remaining_cents: 0, wallet_balance_cents: Some(420), ..usage.clone() };
        assert_eq!(athas_row(&spent, String::new()).value, "$4.20 balance");
        let dry = hosted_usage::HostedUsage { level: Level::Exhausted, wallet_balance_cents: None, ..spent };
        let dry = athas_row(&dry, String::new());
        assert_eq!(dry.value, "none left");
        assert_eq!(dry.tone, ProgressTone::Error);
    }
}
