//! Searching a session's messages (`utils/message-search.ts`, `stores/chat-message-search.store.ts`,
//! the search row of `chat-header.tsx`). Enter and Shift-Enter step through matching messages.

use gpui::{
    AnyElement, AppContext as _, ClickEvent, Context, Entity, Focusable as _, IntoElement, KeyBinding, ParentElement, Styled, Subscription, Window, actions, div,
    prelude::*,
};
use theme::ActiveTheme;
use ui::{Button, ButtonSize, ButtonVariant, IconName, InputAppearance, TextInput, TextInputEvent, typography};

use crate::{SessionView, thread::Entry};

actions!(agent, [SearchMessages, PreviousMessageMatch]);

pub(crate) fn bind_keys(cx: &mut gpui::App) {
    let search = if cfg!(target_os = "macos") { "cmd-f" } else { "ctrl-f" };
    cx.bind_keys([KeyBinding::new(search, SearchMessages, Some("AgentSession")), KeyBinding::new("shift-enter", PreviousMessageMatch, Some("MessageSearch"))]);
}

pub(crate) struct MessageSearch {
    pub input: Entity<TextInput>,
    pub query: String,
    pub matches: Vec<usize>,
    pub active: usize,
    _subscription: Subscription,
}

fn contains(entry: &Entry, query: &str) -> bool {
    if query.is_empty() { return false; }
    let text = match entry {
        Entry::User(message) => message.text.as_str(),
        Entry::Agent(message) => crate::follow_ups::visible(&message.text),
        _ => return false,
    };
    text.to_lowercase().contains(query)
}

pub fn matches(entries: &[Entry], query: &str) -> Vec<usize> {
    let query = query.trim().to_lowercase();
    entries.iter().enumerate().filter_map(|(i, entry)| contains(entry, &query).then_some(i)).collect()
}

impl SessionView {
    pub(crate) fn toggle_message_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.message_search.is_some() {
            self.close_message_search(window, cx);
            return;
        }
        let input = cx.new(|cx| TextInput::new(window, cx).placeholder("Search messages").appearance(InputAppearance::Search).leading_icon(IconName::Search));
        let subscription = cx.subscribe_in(&input, window, |this, _, event: &TextInputEvent, window, cx| match event {
            TextInputEvent::Changed(query) => {
                let found = matches(&this.transcript.entries, query);
                if let Some(search) = &mut this.message_search {
                    let regroup = search.matches.is_empty() != found.is_empty();
                    if !regroup {
                        for &index in search.matches.iter().chain(&found) {
                            if index < this.list.item_count() { this.list.splice(index..index + 1, 1); }
                        }
                    }
                    search.query = query.trim().to_lowercase();
                    search.matches = found;
                    if regroup { this.activity_runs.take(); this.list.reset(this.transcript.entries.len()); }
                    search.active = 0;
                }
                this.reveal_message_match(cx);
            }
            TextInputEvent::Confirmed => this.step_message_match(1, cx),
            TextInputEvent::Cancelled => this.close_message_search(window, cx),
            _ => {}
        });
        window.focus(&input.focus_handle(cx), cx);
        self.message_search = Some(MessageSearch { input, query: String::new(), matches: Vec::new(), active: 0, _subscription: subscription });
        cx.notify();
    }

    fn close_message_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.message_search.take().is_some_and(|search| !search.matches.is_empty()) {
            self.activity_runs.take();
            self.list.reset(self.transcript.entries.len());
        }
        self.composer.update(cx, |composer, cx| composer.focus(window, cx));
        cx.notify();
    }

    pub(crate) fn step_message_match(&mut self, step: isize, cx: &mut Context<Self>) {
        let Some(search) = &mut self.message_search else { return };
        if search.matches.is_empty() {
            return;
        }
        let old = search.matches[search.active];
        let count = search.matches.len() as isize;
        search.active = (search.active as isize + step).rem_euclid(count) as usize;
        for index in [old, search.matches[search.active]] {
            if index < self.list.item_count() { self.list.splice(index..index + 1, 1); }
        }
        self.reveal_message_match(cx);
    }

    fn reveal_message_match(&mut self, cx: &mut Context<Self>) {
        if let Some(index) = self.message_search.as_ref().and_then(|search| search.matches.get(search.active).copied()) {
            self.list.scroll_to_reveal_item(index);
        }
        cx.notify();
    }

    pub(crate) fn refresh_match(&mut self, index: usize) {
        let Some(search) = self.message_search.as_mut() else { return };
        let Some(entry) = self.transcript.entries.get(index) else { return };
        let was_empty = search.matches.is_empty();
        let active = search.matches.get(search.active).copied();
        match (search.matches.binary_search(&index), contains(entry, &search.query)) {
            (Err(i), true) => search.matches.insert(i, index),
            (Ok(i), false) => { search.matches.remove(i); }
            _ => return,
        }
        search.active = active.and_then(|i| search.matches.binary_search(&i).ok()).unwrap_or(0);
        if was_empty != search.matches.is_empty() { self.list.reset(self.transcript.entries.len()); }
    }

    /// Whether `index` holds the occurrence in front, and whether it holds any.
    pub(crate) fn message_match_state(&self, index: usize) -> (bool, bool) {
        let Some(search) = &self.message_search else { return (false, false) };
        (search.matches.get(search.active) == Some(&index), search.matches.binary_search(&index).is_ok())
    }

    pub(crate) fn render_message_search(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let search = self.message_search.as_ref()?;
        let colors = cx.theme().colors.clone();
        let count = if search.matches.is_empty() { "No results".to_string() } else { format!("Message {} of {}", search.active + 1, search.matches.len()) };
        Some(
            div()
                .key_context("MessageSearch")
                .on_action(cx.listener(|this, _: &PreviousMessageMatch, _, cx| this.step_message_match(-1, cx)))
                .flex_none()
                .flex()
                .items_center()
                .gap(ui::metrics::space())
                .px(ui::metrics::space_lg())
                .py(ui::metrics::space())
                .border_b_1()
                .border_color(colors.border)
                .child(div().flex_1().child(search.input.clone()))
                .child(div().text_size(typography::text_sm()).text_color(colors.subtle_foreground).child(count))
                .child(
                    Button::icon("search-previous", IconName::ChevronUp)
                        .variant(ButtonVariant::Ghost)
                        .size(ButtonSize::Small)
                        .tooltip("Previous match")
                        .shortcut("⇧↩")
                        .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.step_message_match(-1, cx))),
                )
                .child(
                    Button::icon("search-next", IconName::ChevronDown)
                        .variant(ButtonVariant::Ghost)
                        .size(ButtonSize::Small)
                        .tooltip("Next match")
                        .shortcut("↩")
                        .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.step_message_match(1, cx))),
                )
                .child(
                    Button::icon("search-close", IconName::X)
                        .variant(ButtonVariant::Ghost)
                        .size(ButtonSize::Small)
                        .tooltip("Close")
                        .shortcut("⎋")
                        .on_click(cx.listener(|this, _: &ClickEvent, window, cx| this.close_message_search(window, cx))),
                )
                .into_any_element(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::thread::{AgentMessage, UserMessage};

    #[test]
    fn each_matching_message_is_one_scroll_target() {
        let entries = vec![
            Entry::User(UserMessage { text: "Fix the Layout, then the layout store".into(), ..Default::default() }),
            Entry::Agent(AgentMessage { message_id: None, text: "Layout done".into(), ..Default::default() }),
        ];
        assert_eq!(matches(&entries, "layout"), vec![0, 1]);
        assert!(matches(&entries, "  ").is_empty());
    }
}
