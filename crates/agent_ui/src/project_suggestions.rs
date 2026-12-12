/// `formatCompactRelativeDate` for an RFC 3339 time: "just now", "5m ago", "2h ago",
/// "yesterday", "3d ago", then `M/D/YYYY`; the text itself when it is not a time.
pub fn compact_relative_date(text: &str, now_ms: u64) -> String {
    let Ok(then) = chrono::DateTime::parse_from_rfc3339(text) else { return text.to_string() };
    let millis = now_ms as i64 - then.timestamp_millis();
    let (minutes, hours, days) = (millis.div_euclid(60_000), millis.div_euclid(3_600_000), millis.div_euclid(86_400_000));
    if minutes < 1 {
        "just now".into()
    } else if minutes < 60 {
        format!("{minutes}m ago")
    } else if hours < 24 {
        format!("{hours}h ago")
    } else if days == 1 {
        "yesterday".into()
    } else if days < 7 {
        format!("{days}d ago")
    } else {
        then.with_timezone(&chrono::Local).format("%-m/%-d/%Y").to_string()
    }
}

/// `formatFileSize`: "0 B", "512.0 B", "1.5 KB", up to GB.
pub fn format_file_size(bytes: u64) -> String {
    if bytes == 0 {
        return "0 B".into();
    }
    const UNITS: [&str; 4] = ["B", "KB", "MB", "GB"];
    let unit = ((bytes as f64).ln() / 1024f64.ln()).floor().min(3.) as i32;
    format!("{:.1} {}", bytes as f64 / 1024f64.powi(unit), UNITS[unit as usize])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dates_and_sizes_read_as_in_lists() {
        let now = chrono::DateTime::parse_from_rfc3339("2026-11-13T12:00:00Z").unwrap().timestamp_millis() as u64;
        assert_eq!(compact_relative_date("2026-11-13T11:59:30Z", now), "just now");
        assert_eq!(compact_relative_date("2026-11-13T11:15:00Z", now), "45m ago");
        assert_eq!(compact_relative_date("2026-11-12T10:00:00Z", now), "yesterday");
        assert_eq!(compact_relative_date("2026-11-09T12:00:00Z", now), "4d ago");
        assert_eq!(compact_relative_date("soon", now), "soon");
        assert_eq!(format_file_size(0), "0 B");
        assert_eq!(format_file_size(1536), "1.5 KB");
        assert_eq!(format_file_size(3 * 1024 * 1024 * 1024 * 1024), "3072.0 GB");
    }
}
