//! How the app prints a size and how long ago something was, in one place: four crates each had
//! their own `format_size` and three had their own `relative_time`, and they disagreed — the same
//! file read 1.5 MB on an extension card and 1.4 MB in the viewer.

use std::path::Path;

/// A path as a row label: relative to the project when it is inside it, whole otherwise. A path
/// that *is* the project keeps its own name rather than becoming an empty label.
pub fn display_path(path: &Path, root: Option<&Path>) -> String {
    match root.and_then(|root| path.strip_prefix(root).ok()) {
        Some(relative) if !relative.as_os_str().is_empty() => relative.to_string_lossy().into_owned(),
        _ => path.to_string_lossy().into_owned(),
    }
}

/// A file size as the app prints it: binary units, one decimal, and no trailing `.0`.
/// `512 B`, `1.5 KB`, `1 MB`, `3.2 GB`.
pub fn file_size(bytes: u64) -> String {
    const UNITS: [&str; 4] = ["KB", "MB", "GB", "TB"];
    if bytes < 1024 {
        return format!("{bytes} B");
    }
    let mut value = bytes as f64 / 1024.;
    let mut unit = 0;
    while value >= 1024. && unit + 1 < UNITS.len() {
        value /= 1024.;
        unit += 1;
    }
    let value = format!("{value:.1}");
    format!("{} {}", value.strip_suffix(".0").unwrap_or(&value), UNITS[unit])
}

/// How long something took: `42s`, `2m 05s`, `1h 03m`
/// (`formatTerminalCommandDuration`, `lib/elapsed-time.ts`).
pub fn duration(seconds: u64) -> String {
    let (hours, minutes, rest) = (seconds / 3600, (seconds % 3600) / 60, seconds % 60);
    if hours > 0 {
        format!("{hours}h {minutes:02}m")
    } else if minutes > 0 {
        format!("{minutes}m {rest:02}s")
    } else {
        format!("{rest}s")
    }
}

/// How long ago something was, in words: `just now`, `5 minutes ago`, `3 days ago`, `2 years
/// ago`. For a commit, a blame line, a saved passkey — anywhere there is room for the sentence.
///
/// The two other forms, so a fourth is not written: [`relative_short`] for the `3m` at the end of
/// a sidebar row, and [`crate::date::format_relative_time`] for the `Intl.RelativeTimeFormat`
/// wording the workbench uses, which says `yesterday` and `last month`.
pub fn relative_phrase(elapsed_seconds: i64) -> String {
    let elapsed = elapsed_seconds.max(0);
    let unit = |count: i64, word: &str| format!("{count} {word}{} ago", if count == 1 { "" } else { "s" });
    match elapsed {
        0..60 => "just now".into(),
        60..3600 => unit(elapsed / 60, "minute"),
        3600..86_400 => unit(elapsed / 3600, "hour"),
        86_400..2_592_000 => unit(elapsed / 86_400, "day"),
        2_592_000..31_536_000 => unit(elapsed / 2_592_000, "month"),
        _ => unit(elapsed / 31_536_000, "year"),
    }
}

/// How long ago something was, in the few letters that fit at the end of a row: `now`, `3m`,
/// `5h`, `2d`, `3w`, `4mo`, `1y`.
pub fn relative_short(elapsed_ms: u64) -> String {
    let seconds = elapsed_ms / 1000;
    let minutes = seconds / 60;
    let hours = minutes / 60;
    let days = hours / 24;
    match () {
        _ if minutes < 1 => "now".to_string(),
        _ if hours < 1 => format!("{minutes}m"),
        _ if days < 1 => format!("{hours}h"),
        _ if days < 7 => format!("{days}d"),
        _ if days < 30 => format!("{}w", days / 7),
        _ if days < 365 => format!("{}mo", days / 30),
        _ => format!("{}y", days / 365),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_path_label_is_relative_to_the_project() {
        let root = Path::new("/p");
        assert_eq!(display_path(Path::new("/p/src/a.rs"), Some(root)), "src/a.rs");
        assert_eq!(display_path(Path::new("/q/a.rs"), Some(root)), "/q/a.rs");
        assert_eq!(display_path(Path::new("/p"), Some(root)), "/p");
        assert_eq!(display_path(Path::new("/p/a.rs"), None), "/p/a.rs");
    }

    #[test]
    fn sizes_are_binary_with_no_trailing_zero() {
        assert_eq!(file_size(512), "512 B");
        assert_eq!(file_size(1536), "1.5 KB");
        assert_eq!(file_size(1024 * 1024), "1 MB");
        assert_eq!(file_size(18_967), "18.5 KB");
        assert_eq!(file_size(12_337_474), "11.8 MB");
        assert_eq!(file_size(3 * 1024 * 1024 * 1024), "3 GB");
    }

    #[test]
    fn durations_grow_a_unit_at_a_time() {
        assert_eq!(duration(0), "0s");
        assert_eq!(duration(42), "42s");
        assert_eq!(duration(125), "2m 05s");
        assert_eq!(duration(3720), "1h 02m");
        assert_eq!(duration(3780), "1h 03m");
    }

    #[test]
    fn phrases_say_how_long_ago() {
        assert_eq!(relative_phrase(-5), "just now");
        assert_eq!(relative_phrase(59), "just now");
        assert_eq!(relative_phrase(60), "1 minute ago");
        assert_eq!(relative_phrase(5 * 60), "5 minutes ago");
        assert_eq!(relative_phrase(3 * 86_400), "3 days ago");
        assert_eq!(relative_phrase(2 * 31_536_000), "2 years ago");
    }

    #[test]
    fn the_short_form_fits_a_row() {
        assert_eq!(relative_short(20_000), "now");
        assert_eq!(relative_short(3 * 60_000), "3m");
        assert_eq!(relative_short(5 * 3_600_000), "5h");
        assert_eq!(relative_short(2 * 86_400_000), "2d");
        assert_eq!(relative_short(21 * 86_400_000), "3w");
        assert_eq!(relative_short(120 * 86_400_000), "4mo");
        assert_eq!(relative_short(400 * 86_400_000), "1y");
    }
}
