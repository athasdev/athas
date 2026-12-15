use super::*;

#[derive(Clone, Copy, PartialEq)]
pub(super) enum Scope {
    All,
    Files,
    Sessions,
}

impl Scope {
    pub(super) fn key(self) -> &'static str {
        match self {
            Self::All => "all",
            Self::Files => "files",
            Self::Sessions => "sessions",
        }
    }

    pub(super) fn placeholder(self) -> &'static str {
        match self {
            Self::All => "Search file contents and sessions…",
            Self::Files => "Search in files…",
            Self::Sessions => "Search by session title, project or agent…",
        }
    }
}

#[derive(PartialEq)]
pub struct SearchSession {
    pub id: String,
    pub title: String,
    pub project: Option<String>,
    pub agent: String,
    pub activity: u64,
}

fn matching_sessions(sessions: &[SearchSession], query: &str, options: SearchOptions) -> Vec<usize> {
    let Ok(pattern) = query::replacement_regex(query, options) else {
        return Vec::new();
    };
    sessions
        .iter()
        .enumerate()
        .filter_map(|(index, session)| {
            (pattern.is_match(&session.title)
                || pattern.is_match(&session.agent)
                || session.project.as_ref().is_some_and(|name| pattern.is_match(name)))
            .then_some(index)
        })
        .collect()
}

impl SearchView {
    pub fn set_history(&mut self, mut sessions: Vec<SearchSession>, recent: Vec<PathBuf>, cx: &mut Context<Self>) {
        sessions.sort_by_key(|s| std::cmp::Reverse(s.activity));
        if self.sessions == sessions && self.recent == recent {
            return;
        }
        self.recent = recent;
        if matches!(self.selected, Some(Row::Recent(_))) {
            self.selected = None;
        }
        self.sessions = sessions;
        self.filter_sessions(cx);
        cx.notify();
    }

    pub(super) fn set_scope(&mut self, scope: Scope, cx: &mut Context<Self>) {
        if self.scope == scope {
            return;
        }
        self.scope = scope;
        self.query_input
            .update(cx, |input, cx| input.set_placeholder(scope.placeholder(), cx));
        self.search(false, false, cx);
    }

    pub(super) fn filter_sessions(&mut self, cx: &App) {
        if matches!(self.selected, Some(Row::Session(_))) {
            self.selected = None;
        }
        self.hits = if self.scope == Scope::Files {
            Vec::new()
        } else {
            matching_sessions(&self.sessions, &self.query(cx), self.options)
        };
        self.session_scroll.scroll_to_item(0, gpui::ScrollStrategy::Top);
    }

    pub(super) fn show_recent(&self, cx: &App) -> bool {
        self.scope != Scope::Sessions && !self.recent.is_empty() && self.query_input.read(cx).text().is_empty()
    }

    pub(super) fn recent_results(&self, cx: &mut Context<Self>) -> AnyElement {
        let rows = gpui::uniform_list(
            "search-recent",
            self.recent.len(),
            cx.processor(|this, range: Range<usize>, _, cx| {
                range
                    .map(|index| {
                        let path = &this.recent[index];
                        let relative = this.roots.iter().find_map(|root| path.strip_prefix(root).ok()).unwrap_or(path);
                        let folder = relative.parent().unwrap_or(Path::new("")).to_string_lossy().into_owned();
                        let row = ui::SidebarListItem::new(("recent-file", index), file_name(path))
                            .in_content()
                            .leading_icon(IconName::File)
                            .detail(folder)
                            .active(this.selected == Some(Row::Recent(index)))
                            .on_click(cx.listener(move |this, _, _, cx| this.activate(Row::Recent(index), cx)));
                        div().id(("recent-file-drag", index)).on_drag(ui::DraggedEntry::file(path), ui::DraggedEntry::preview).child(row)
                    })
                    .collect::<Vec<_>>()
            }),
        )
        .track_scroll(&self.recent_scroll)
        .flex_1()
        .min_h_0();
        div()
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .px(metrics::space_md())
            .child(ui::SectionLabel::new("Recent files"))
            .child(ui::with_scrollbar(
                rows,
                ui::Scrollbar::uniform("search-recent-scroll", &self.recent_scroll),
            ))
            .into_any_element()
    }

    pub(super) fn show_files(&self, cx: &App) -> bool {
        self.scope == Scope::Files
            || (self.scope == Scope::All
                && (self.show_recent(cx)
                    || self.hits.is_empty()
                    || (!self.query_input.read(cx).text().is_empty() && !self.roots.is_empty())))
    }

    pub(super) fn visible_sessions(&self, cx: &App) -> usize {
        if self.show_files(cx) {
            self.hits.len().min(3)
        } else {
            self.hits.len()
        }
    }

    fn session_row(&self, index: usize, cx: &Context<Self>) -> AnyElement {
        let session = &self.sessions[self.hits[index]];
        let detail = session
            .project
            .as_ref()
            .map_or_else(|| session.agent.clone(), |project| format!("{project} · {}", session.agent));
        ui::SidebarListItem::new(("search-session", index), session.title.clone())
            .in_content()
            .leading_icon(IconName::ChatBubbleText)
            .detail(detail)
            .active(self.selected == Some(Row::Session(index)))
            .on_click(cx.listener(move |this, _, _, cx| this.activate(Row::Session(index), cx)))
            .into_any_element()
    }

    pub(super) fn session_results(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let count = self.visible_sessions(cx);
        if count == 0 {
            return (self.scope == Scope::Sessions).then(|| {
                let title = if self.sessions.is_empty() {
                    "No sessions yet"
                } else {
                    "No matching sessions"
                };
                div()
                    .flex()
                    .flex_1()
                    .items_center()
                    .justify_center()
                    .child(EmptyState::new(title).icon(IconName::ChatBubbleText))
                    .into_any_element()
            });
        }
        let title = if self.query_input.read(cx).text().is_empty() {
            "Recent sessions"
        } else {
            "Sessions"
        };
        let mut heading = ui::SectionLabel::new(title);
        if count < self.hits.len() {
            heading = heading.trailing(
                Button::new("all-session-hits", format!("View all {}", self.hits.len()))
                    .size(ButtonSize::Small)
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.set_scope(Scope::Sessions, cx);
                        this.query_input.update(cx, |input, cx| input.focus(window, cx));
                    })),
            );
        }
        let section = div().flex().flex_col().min_h_0().px(metrics::space_md()).child(heading);
        if self.show_files(cx) {
            return Some(
                section
                    .flex_none()
                    .pb(metrics::space_md())
                    .border_b_1()
                    .border_color(cx.theme().colors.divider)
                    .children((0..count).map(|index| self.session_row(index, cx)))
                    .into_any_element(),
            );
        }
        let rows = gpui::uniform_list(
            "search-sessions",
            count,
            cx.processor(|this, range: Range<usize>, _, cx| range.map(|index| this.session_row(index, cx)).collect::<Vec<_>>()),
        )
        .track_scroll(&self.session_scroll)
        .flex_1()
        .min_h_0();
        Some(
            section
                .flex_1()
                .child(ui::with_scrollbar(
                    rows,
                    ui::Scrollbar::uniform("search-session-scroll", &self.session_scroll),
                ))
                .into_any_element(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn searches_session_fields_with_shared_options() {
        let sessions = [SearchSession {
            id: "hidden".into(),
            title: "Design review".into(),
            agent: "Codex".into(),
            project: Some("Athas".into()),
            activity: 1,
        }];
        for term in ["", "review", "codex", "ATHAS"] {
            assert_eq!(matching_sessions(&sessions, term, Default::default()), [0]);
        }
        let regex = SearchOptions {
            use_regex: true,
            case_sensitive: true,
            ..Default::default()
        };
        assert_eq!(matching_sessions(&sessions, "^Des", regex), [0]);
        for term in ["hidden", "^des", "["] {
            assert!(matching_sessions(&sessions, term, regex).is_empty());
        }
    }
}
