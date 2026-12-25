//! What is left of a Claude or ChatGPT subscription's rate-limit windows, for the composer.
//!
//! Neither agent reports this over ACP, but both CLIs can be asked directly:
//!
//! - Claude Code keeps its subscription's OAuth sign-in in the login Keychain ("Claude
//!   Code-credentials"), or in `~/.claude/.credentials.json` where there is no Keychain. Its own
//!   `/usage` asks `api.anthropic.com/api/oauth/usage` with that token, and so does this. The
//!   token is only read, never refreshed: refreshing rotates it, which would sign Claude Code out.
//!   An expired token answers nothing until Claude Code next runs and refreshes it.
//! - Codex answers `account/rateLimits/read` on its app-server for a ChatGPT sign-in.

use serde_json::Value;

/// One rate-limit window, such as the five-hour session or the week.
#[derive(Clone, Debug, PartialEq)]
pub struct PlanWindow {
    /// `5-hour`, `Weekly`, `Weekly Opus`.
    pub label: String,
    /// 0 to 100.
    pub used_percent: f32,
    /// When it starts over, in Unix seconds.
    pub resets_at: Option<i64>,
}

impl PlanWindow {
    /// Spend as it stands at `now`: a window past its reset has started over.
    pub fn used_at(&self, now: i64) -> f32 {
        match self.resets_at {
            Some(resets) if resets <= now => 0.,
            _ => self.used_percent.clamp(0., 100.),
        }
    }
}

/// A subscription's windows, tightest first is up to the caller.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct PlanUsage {
    /// `max`, `pro`, `plus`, `prolite`.
    pub plan: Option<String>,
    pub windows: Vec<PlanWindow>,
}

/// `api/oauth/usage`: `{ five_hour: { utilization, resets_at }, seven_day: …, seven_day_opus: … }`,
/// each window `null` when the plan has none.
pub fn parse_claude(value: &Value, plan: Option<String>) -> Option<PlanUsage> {
    const WINDOWS: [(&str, &str); 4] = [
        ("five_hour", "5-hour"),
        ("seven_day", "Weekly"),
        ("seven_day_opus", "Weekly Opus"),
        ("seven_day_sonnet", "Weekly Sonnet"),
    ];
    let windows: Vec<PlanWindow> = WINDOWS
        .iter()
        .filter_map(|(key, label)| {
            let window = value.get(key).filter(|window| window.is_object())?;
            let used_percent = window.get("utilization").and_then(Value::as_f64)? as f32;
            let resets_at = window
                .get("resets_at")
                .and_then(Value::as_str)
                .and_then(|text| chrono::DateTime::parse_from_rfc3339(text).ok())
                .map(|at| at.timestamp());
            Some(PlanWindow { label: label.to_string(), used_percent, resets_at })
        })
        .collect();
    (!windows.is_empty()).then_some(PlanUsage { plan, windows })
}

/// A window's length as it is spoken of: `5-hour`, `Weekly`, `Daily`, else `3-day`/`2-hour`.
fn window_label(minutes: i64) -> String {
    match minutes {
        300 => "5-hour".into(),
        1440 => "Daily".into(),
        10080 => "Weekly".into(),
        minutes if minutes > 0 && minutes % 1440 == 0 => format!("{}-day", minutes / 1440),
        minutes if minutes > 0 && minutes % 60 == 0 => format!("{}-hour", minutes / 60),
        minutes => format!("{minutes}-minute"),
    }
}

/// `account/rateLimits/read`: `{ rateLimits: { primary, secondary, planType } }`, each window
/// `{ usedPercent, windowDurationMins, resetsAt }` or `null`.
pub fn parse_codex(value: &Value) -> Option<PlanUsage> {
    let limits = value.get("rateLimits").filter(|limits| limits.is_object())?;
    let windows: Vec<PlanWindow> = ["primary", "secondary"]
        .iter()
        .filter_map(|key| {
            let window = limits.get(key).filter(|window| window.is_object())?;
            let used_percent = window.get("usedPercent").and_then(Value::as_f64)? as f32;
            let label = window.get("windowDurationMins").and_then(Value::as_i64).map_or_else(|| "Usage".to_string(), window_label);
            Some(PlanWindow { label, used_percent, resets_at: window.get("resetsAt").and_then(Value::as_i64) })
        })
        .collect();
    let plan = limits.get("planType").and_then(Value::as_str).filter(|plan| !plan.is_empty()).map(str::to_string);
    (!windows.is_empty()).then_some(PlanUsage { plan, windows })
}

/// Claude Code's stored sign-in: `{ claudeAiOauth: { accessToken, expiresAt, subscriptionType } }`.
/// `None` for a missing or expired token.
pub fn claude_token(credentials: &str, now_ms: i64) -> Option<(String, Option<String>)> {
    let oauth = serde_json::from_str::<Value>(credentials).ok()?.get("claudeAiOauth")?.clone();
    let token = oauth.get("accessToken").and_then(Value::as_str).filter(|token| !token.is_empty())?;
    if oauth.get("expiresAt").and_then(Value::as_i64).is_some_and(|expires| expires <= now_ms) {
        return None;
    }
    let plan = oauth.get("subscriptionType").and_then(Value::as_str).filter(|plan| !plan.is_empty()).map(str::to_string);
    Some((token.to_string(), plan))
}

#[cfg(not(target_family = "wasm"))]
fn claude_credentials() -> Option<String> {
    #[cfg(target_os = "macos")]
    {
        // Through `security`, as Claude Code itself reads it, so the item's access list already
        // allows it and no Keychain prompt appears.
        let output = crate::agent_registry::process::output(
            crate::background_command("/usr/bin/security").args(["find-generic-password", "-s", "Claude Code-credentials", "-w"]),
            std::time::Duration::from_secs(5),
        )
        .ok()?;
        if output.status.success() {
            let text = String::from_utf8_lossy(&output.stdout).trim().to_string();
            if !text.is_empty() {
                return Some(text);
            }
        }
    }
    let dir = std::env::var_os("CLAUDE_CONFIG_DIR").map(std::path::PathBuf::from).or_else(|| dirs::home_dir().map(|home| home.join(".claude")))?;
    std::fs::read_to_string(dir.join(".credentials.json")).ok()
}

/// Asks Anthropic what is left of the signed-in Claude subscription. Blocking; `None` without a
/// usable sign-in or an answer.
#[cfg(not(target_family = "wasm"))]
pub fn claude_usage() -> Option<PlanUsage> {
    let now_ms = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).ok()?.as_millis() as i64;
    let (token, plan) = claude_token(&claude_credentials()?, now_ms)?;
    let client: ureq::Agent = ureq::Agent::config_builder().timeout_global(Some(std::time::Duration::from_secs(12))).build().into();
    let mut response = client
        .get("https://api.anthropic.com/api/oauth/usage")
        .header("Authorization", &format!("Bearer {token}"))
        .header("anthropic-beta", "oauth-2025-04-20")
        .header("User-Agent", concat!("athas/", env!("CARGO_PKG_VERSION")))
        .call()
        .ok()?;
    let text = response.body_mut().with_config().limit(1 << 20).read_to_string().ok()?;
    let value: Value = serde_json::from_str(&text).ok()?;
    parse_claude(&value, plan)
}

/// Asks a short-lived Codex app-server what is left of the ChatGPT subscription.
#[cfg(not(target_family = "wasm"))]
pub async fn codex_usage(executor: gpui::BackgroundExecutor) -> Option<PlanUsage> {
    parse_codex(&crate::codex::probe::rate_limits(executor).await?)
}

/// `in 3h 20m` within a day, else the local date, such as `Dec 23`.
pub fn reset_label(resets_at: i64, now: i64) -> String {
    let left = resets_at - now;
    if left <= 0 {
        return "now".into();
    }
    if left < 24 * 3600 {
        let (hours, minutes) = (left / 3600, (left % 3600 + 59) / 60);
        let (hours, minutes) = if minutes == 60 { (hours + 1, 0) } else { (hours, minutes) };
        return match (hours, minutes) {
            (0, minutes) => format!("in {minutes}m"),
            (hours, 0) => format!("in {hours}h"),
            (hours, minutes) => format!("in {hours}h {minutes}m"),
        };
    }
    chrono::DateTime::from_timestamp(resets_at, 0)
        .map(|at| at.with_timezone(&chrono::Local).format("%a %b %-d").to_string())
        .unwrap_or_default()
}

/// `prolite` as `Pro Lite`, `max` as `Max`.
pub fn plan_label(plan: &str) -> String {
    match plan {
        "prolite" => "Pro Lite".into(),
        plan => {
            let mut chars = plan.chars();
            chars.next().map(|first| first.to_uppercase().chain(chars).collect()).unwrap_or_default()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn reads_claudes_windows() {
        let value = json!({
            "five_hour": { "utilization": 34.0, "resets_at": "2026-12-19T15:00:00+00:00" },
            "seven_day": { "utilization": 61.5, "resets_at": "2026-12-23T09:00:00.120Z" },
            "seven_day_opus": null,
            "extra_usage": { "is_enabled": false },
        });
        let usage = parse_claude(&value, Some("max".into())).unwrap();
        assert_eq!(usage.plan.as_deref(), Some("max"));
        assert_eq!(usage.windows.len(), 2);
        assert_eq!(usage.windows[0].label, "5-hour");
        assert_eq!(usage.windows[0].resets_at, Some(1797692400));
        assert_eq!(usage.windows[1].label, "Weekly");
        assert!((usage.windows[1].used_percent - 61.5).abs() < f32::EPSILON);
        assert_eq!(parse_claude(&json!({ "five_hour": null }), None), None);
    }

    #[test]
    fn reads_codexs_windows() {
        let value = json!({ "rateLimits": {
            "primary": { "usedPercent": 12, "windowDurationMins": 10080, "resetsAt": 1797935314 },
            "secondary": null,
            "planType": "prolite",
        }});
        let usage = parse_codex(&value).unwrap();
        assert_eq!(usage.plan.as_deref(), Some("prolite"));
        assert_eq!(usage.windows, vec![PlanWindow { label: "Weekly".into(), used_percent: 12., resets_at: Some(1797935314) }]);
        assert_eq!(window_label(300), "5-hour");
        assert_eq!(window_label(4320), "3-day");
        assert_eq!(parse_codex(&json!({ "rateLimits": null })), None);
    }

    #[test]
    fn reads_claude_codes_sign_in() {
        let stored = r#"{"claudeAiOauth":{"accessToken":"t","expiresAt":2000,"subscriptionType":"max"}}"#;
        assert_eq!(claude_token(stored, 1000), Some(("t".into(), Some("max".into()))));
        assert_eq!(claude_token(stored, 3000), None);
        assert_eq!(claude_token("{}", 0), None);
    }

    #[test]
    fn a_window_past_its_reset_starts_over() {
        let window = PlanWindow { label: "5-hour".into(), used_percent: 90., resets_at: Some(100) };
        assert_eq!(window.used_at(50), 90.);
        assert_eq!(window.used_at(100), 0.);
    }

    #[test]
    fn says_when_it_resets() {
        assert_eq!(reset_label(100 + 3 * 3600 + 20 * 60, 100), "in 3h 20m");
        assert_eq!(reset_label(100 + 45 * 60, 100), "in 45m");
        assert_eq!(reset_label(100 + 2 * 3600, 100), "in 2h");
        assert_eq!(reset_label(50, 100), "now");
        assert_eq!(plan_label("prolite"), "Pro Lite");
        assert_eq!(plan_label("max"), "Max");
    }
}
