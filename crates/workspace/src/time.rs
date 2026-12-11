use web_time::{SystemTime, UNIX_EPOCH};

pub fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_millis() as u64)
        .unwrap_or(0)
}

/// How long ago `then` was, as the sidebar prints it: `now`, `3m`, `5h`, `2d`, `3w`, `4mo`,
/// `1y`. Both times are milliseconds since the epoch, as [`now_ms`] gives them.
pub fn relative_time(then: u64, now: u64) -> String {
    util::format::relative_short(now.saturating_sub(then))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_like_the_sidebar() {
        let now = 10_000_000_000;
        assert_eq!(relative_time(now - 20_000, now), "now");
        assert_eq!(relative_time(now - 3 * 60_000, now), "3m");
        assert_eq!(relative_time(now - 5 * 3_600_000, now), "5h");
        assert_eq!(relative_time(now - 26 * 3_600_000, now), "1d");
    }
}
