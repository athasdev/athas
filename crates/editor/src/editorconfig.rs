//! The indentation a project asks for in its `.editorconfig` files (<https://spec.editorconfig.org>).
//!
//! Only `indent_style`, `indent_size` and `tab_width` are read. The files of the folders above the
//! document apply from the outermost in, up to one that says `root = true`, so a subfolder
//! overrides its parents and a later section overrides an earlier one.

use std::path::Path;

use regex::Regex;

/// What the `.editorconfig` files say about one file; `None` where they say nothing.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Indentation {
    /// `indent_style`: tabs, or spaces.
    pub hard_tabs: Option<bool>,
    /// `indent_size`, when it is a number; `tab` leaves the width to `tab_width`.
    indent_size: Option<usize>,
    tab_width: Option<usize>,
}

impl Indentation {
    /// The columns of one level, which are also the columns a tab takes.
    pub fn size(&self, hard_tabs: bool) -> Option<usize> {
        if hard_tabs { self.tab_width.or(self.indent_size) } else { self.indent_size.or(self.tab_width) }
    }

    fn set(&mut self, key: &str, value: &str) {
        let width = || value.parse::<usize>().ok().filter(|width| *width > 0).map(|width| width.min(16));
        match key {
            "indent_style" => match value {
                "tab" => self.hard_tabs = Some(true),
                "space" => self.hard_tabs = Some(false),
                "unset" => self.hard_tabs = None,
                _ => {}
            },
            "indent_size" if matches!(value, "tab" | "unset") => self.indent_size = None,
            "indent_size" => self.indent_size = width().or(self.indent_size),
            "tab_width" if value == "unset" => self.tab_width = None,
            "tab_width" => self.tab_width = width().or(self.tab_width),
            _ => {}
        }
    }

    /// Applies the sections of one file that match `relative`, the document's path below it.
    fn apply(&mut self, config: &str, relative: &str) {
        let mut section = None;
        for line in lines(config) {
            match line {
                Line::Section(glob) => section = Some((glob, None)),
                Line::Pair(key, value) => {
                    if !matches!(key.as_str(), "indent_style" | "indent_size" | "tab_width") {
                        continue;
                    }
                    // Matched on the first key that matters: most sections have none.
                    if let Some((glob, matched)) = &mut section
                        && *matched.get_or_insert_with(|| matches_glob(glob, relative))
                    {
                        self.set(&key, &value);
                    }
                }
            }
        }
    }
}

/// The indentation for the local file at `path`.
pub(crate) fn for_file(path: &Path) -> Indentation {
    let mut configs = Vec::new();
    for folder in path.ancestors().skip(1) {
        let Ok(bytes) = std::fs::read(folder.join(".editorconfig")) else { continue };
        let config = String::from_utf8_lossy(&bytes).into_owned();
        let root = is_root(&config);
        configs.push((folder, config));
        if root {
            break;
        }
    }
    let mut indentation = Indentation::default();
    for (folder, config) in configs.iter().rev() {
        let Ok(relative) = path.strip_prefix(folder) else { continue };
        let relative: Vec<_> = relative.components().map(|part| part.as_os_str().to_string_lossy()).collect();
        indentation.apply(config, &relative.join("/"));
    }
    indentation
}

enum Line<'a> {
    Section(&'a str),
    /// A key and its value, both in lower case.
    Pair(String, String),
}

fn lines(config: &str) -> impl Iterator<Item = Line<'_>> {
    config.trim_start_matches('\u{feff}').lines().filter_map(|line| {
        let line = line.trim();
        if line.starts_with(['#', ';']) {
            return None;
        }
        if let Some(header) = line.strip_prefix('[') {
            return Some(Line::Section(&header[..header.rfind(']')?]));
        }
        let (key, value) = line.split_once('=')?;
        // Older files put a comment after the value.
        let value = value.split([' ', '\t']).find(|word| !word.is_empty())?;
        Some(Line::Pair(key.trim().to_lowercase(), value.to_lowercase()))
    })
}

/// `root = true`, which counts only above the first section.
fn is_root(config: &str) -> bool {
    lines(config)
        .map_while(|line| match line {
            Line::Pair(key, value) => Some((key, value)),
            Line::Section(_) => None,
        })
        .filter(|(key, _)| key == "root")
        .last()
        .is_some_and(|(_, value)| value == "true")
}

fn matches_glob(glob: &str, relative: &str) -> bool {
    let (pattern, ranges) = glob_pattern(glob);
    let Ok(regex) = Regex::new(&pattern) else { return false };
    let Some(captures) = regex.captures(relative) else { return false };
    // A range in an alternative that was not taken has no capture.
    ranges.iter().enumerate().all(|(index, (low, high))| {
        captures.get(index + 1).is_none_or(|number| number.as_str().parse::<i64>().is_ok_and(|number| (*low..=*high).contains(&number)))
    })
}

/// A section's glob as a regular expression, and the bounds of each `{1..9}` in it, one for each
/// capture group.
fn glob_pattern(glob: &str) -> (String, Vec<(i64, i64)>) {
    let mut pattern = String::from("^");
    // A glob with no slash names a file in any folder below.
    if !glob.contains('/') {
        pattern.push_str("(?:.*/)?");
    }
    let mut rest = glob.strip_prefix('/').unwrap_or(glob);
    if let Some(after) = rest.strip_prefix("**/") {
        pattern.push_str("(?:.*/)?");
        rest = after;
    }
    let mut ranges = Vec::new();
    let mut depth = 0;
    while let Some(ch) = rest.chars().next() {
        let after = &rest[ch.len_utf8()..];
        rest = after;
        match ch {
            '\\' => {
                if let Some(escaped) = after.chars().next() {
                    push_literal(&mut pattern, escaped);
                    rest = &after[escaped.len_utf8()..];
                }
            }
            '/' if after.starts_with("**/") => {
                pattern.push_str("/(?:.*/)?");
                rest = &after[3..];
            }
            '*' if after.starts_with('*') => {
                pattern.push_str(".*");
                rest = &after[1..];
            }
            '*' => pattern.push_str("[^/]*"),
            '?' => pattern.push_str("[^/]"),
            '[' => match after.find(']').map(|end| (&after[..end], &after[end + 1..])) {
                Some((class, tail)) if !class.is_empty() && !class.contains('/') => {
                    let (negated, class) = class.strip_prefix('!').map_or((false, class), |class| (true, class));
                    pattern.push_str(if negated { "[^/" } else { "[" });
                    for ch in class.chars() {
                        if ch == '-' { pattern.push(ch) } else { push_literal(&mut pattern, ch) }
                    }
                    pattern.push(']');
                    rest = tail;
                }
                _ => pattern.push_str(r"\["),
            },
            '{' => match closing_brace(after) {
                Some((end, _)) if number_range(&after[..end]).is_some() => {
                    ranges.extend(number_range(&after[..end]));
                    pattern.push_str(r"([+-]?\d+)");
                    rest = &after[end + 1..];
                }
                Some((_, true)) => {
                    pattern.push_str("(?:");
                    depth += 1;
                }
                // `{single}` and an unclosed brace stand for themselves.
                Some((end, false)) => {
                    pattern.push_str(&regex::escape(&format!("{{{}}}", &after[..end])));
                    rest = &after[end + 1..];
                }
                None => pattern.push_str(r"\{"),
            },
            ',' if depth > 0 => pattern.push('|'),
            '}' if depth > 0 => {
                pattern.push(')');
                depth -= 1;
            }
            ch => push_literal(&mut pattern, ch),
        }
    }
    pattern.push('$');
    (pattern, ranges)
}

fn push_literal(pattern: &mut String, ch: char) {
    pattern.push_str(&regex::escape(ch.encode_utf8(&mut [0; 4])));
}

/// Where the brace opened just before `text` closes, and whether a comma of its own splits it.
fn closing_brace(text: &str) -> Option<(usize, bool)> {
    let (mut depth, mut alternatives, mut escaped) = (0, false, false);
    for (index, ch) in text.char_indices() {
        if std::mem::take(&mut escaped) {
            continue;
        }
        match ch {
            '\\' => escaped = true,
            '{' => depth += 1,
            '}' if depth == 0 => return Some((index, alternatives)),
            '}' => depth -= 1,
            ',' if depth == 0 => alternatives = true,
            _ => {}
        }
    }
    None
}

fn number_range(text: &str) -> Option<(i64, i64)> {
    let (low, high) = text.split_once("..")?;
    let (low, high) = (low.parse::<i64>().ok()?, high.parse::<i64>().ok()?);
    Some((low.min(high), low.max(high)))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write(root: &Path, path: &str, text: &str) {
        let path = root.join(path);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }

    /// The style and the width one level takes in it.
    fn resolved(path: &Path) -> (Option<bool>, Option<usize>) {
        let indentation = for_file(path);
        (indentation.hard_tabs, indentation.size(indentation.hard_tabs.unwrap_or(false)))
    }

    #[test]
    fn spaces_for_most_files_and_tabs_for_the_makefile() {
        let dir = tempfile::tempdir().unwrap();
        write(dir.path(), ".editorconfig", "root = true\n\n[*]\nindent_style = space\nindent_size = 2\n\n[Makefile]\nindent_style = tab\ntab_width = 8\n");
        assert_eq!(resolved(&dir.path().join("src/main.rs")), (Some(false), Some(2)));
        assert_eq!(resolved(&dir.path().join("Makefile")), (Some(true), Some(8)));
        assert_eq!(resolved(&dir.path().join("lib/Makefile")), (Some(true), Some(8)));
    }

    #[test]
    fn a_subfolder_overrides_its_parent_and_keeps_the_rest() {
        let dir = tempfile::tempdir().unwrap();
        write(dir.path(), ".editorconfig", "root = true\n[*]\nindent_style = tab\nindent_size = 8\n");
        write(dir.path(), "web/.editorconfig", "[*.ts]\nindent_size = 3\n");
        assert_eq!(resolved(&dir.path().join("web/src/a.ts")), (Some(true), Some(3)));
        assert_eq!(resolved(&dir.path().join("web/src/a.rs")), (Some(true), Some(8)));
        // `root` cuts the parent off.
        write(dir.path(), "web/.editorconfig", "root = true\n[*.ts]\nindent_size = 3\n");
        assert_eq!(resolved(&dir.path().join("web/src/a.ts")), (None, Some(3)));
        assert_eq!(resolved(&dir.path().join("web/src/a.rs")), (None, None));
    }

    #[test]
    fn reads_what_the_format_allows() {
        let mut found = Indentation::default();
        found.apply("\u{feff}; note\r\n[*]\r\nIndent_Style=TAB\r\nindent_size = 4 ; old comment\r\n", "a.c");
        assert_eq!((found.hard_tabs, found.size(true)), (Some(true), Some(4)));
        found.apply("[*]\nindent_size = tab\ntab_width = 6\n", "a.c");
        assert_eq!((found.size(true), found.size(false)), (Some(6), Some(6)));
        // Values that mean nothing change nothing, and a width stays usable.
        found.apply("[*]\nindent_style = wide\nindent_size = 0\ntab_width = lots\n", "a.c");
        assert_eq!((found.hard_tabs, found.size(true)), (Some(true), Some(6)));
        found.apply("[*]\ntab_width = 400\n", "a.c");
        assert_eq!(found.size(true), Some(16));
        found.apply("[*]\nindent_style = unset\nindent_size = unset\ntab_width = unset\n", "a.c");
        assert_eq!(found, Indentation::default());
        // Keys above the first section are not rules.
        found.apply("indent_size = 4\n", "a.c");
        assert_eq!(found, Indentation::default());
        assert!(!is_root("[*]\nroot = true\n") && is_root("Root = True\n[*]\n"));
    }

    #[test]
    fn globs() {
        for (glob, path, expected) in [
            ("*", "a/b.rs", true),
            ("*.rs", "a/b.rs", true),
            ("*.rs", "a/b.rsx", false),
            ("/*.rs", "b.rs", true),
            ("/*.rs", "a/b.rs", false),
            ("src/*.rs", "src/b.rs", true),
            ("src/*.rs", "src/a/b.rs", false),
            ("src/**.rs", "src/a/b.rs", true),
            ("src/**/b.rs", "src/b.rs", true),
            ("src/**/b.rs", "src/x/y/b.rs", true),
            ("**/b.rs", "b.rs", true),
            ("?.rs", "b.rs", true),
            ("?.rs", "bb.rs", false),
            ("*.{js,ts}", "a.ts", true),
            ("*.{js,ts}", "a.rs", false),
            ("*.{c,{h,hpp}}", "a.hpp", true),
            ("{package.json,*.yml}", "x/ci.yml", true),
            ("{single}.c", "{single}.c", true),
            ("{single}.c", "single.c", false),
            ("{a,b", "{a,b", true),
            ("file{1..12}.c", "file12.c", true),
            ("file{1..12}.c", "file13.c", false),
            ("{a,v{1..3}}.c", "a.c", true),
            ("[ab].c", "b.c", true),
            ("[!ab].c", "b.c", false),
            ("[a-c].c", "b.c", true),
            ("[ab.c", "[ab.c", true),
            (r"\*.c", "*.c", true),
            (r"\*.c", "a.c", false),
            ("a+b.c", "a+b.c", true),
        ] {
            assert_eq!(matches_glob(glob, path), expected, "{glob} on {path}");
        }
    }
}
