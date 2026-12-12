/// A skill's title as a command: "Write release notes" becomes `write-release-notes`.
pub fn command_name(title: &str) -> String {
    let mut name = String::new();
    for ch in title.trim().chars() {
        if ch.is_alphanumeric() {
            name.extend(ch.to_lowercase());
        } else if !name.ends_with('-') && !name.is_empty() {
            name.push('-');
        }
    }
    name.trim_end_matches('-').to_string()
}

/// A `SKILL.md`: its front matter's `name` and `description`, and the instructions after it.
pub fn parse_skill_file(text: &str) -> (Option<String>, Option<String>, String) {
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let Some(rest) = text.strip_prefix("---") else { return (None, None, text.trim().to_string()) };
    let Some(end) = rest.find("\n---") else { return (None, None, text.trim().to_string()) };
    let (front, body) = (&rest[..end], &rest[end + 4..]);
    let field = |key: &str| {
        front.lines().find_map(|line| {
            let (name, value) = line.split_once(':')?;
            (name.trim() == key).then(|| value.trim().trim_matches(['"', '\'']).to_string()).filter(|value| !value.is_empty())
        })
    };
    (field("name"), field("description"), body.trim().to_string())
}
