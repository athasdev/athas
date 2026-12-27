use std::{path::PathBuf, rc::Rc, sync::Arc};

use ui::scale::px;
use gpui::{AnyElement, App, Context, PathPromptOptions, SharedString, Window, div, prelude::*,};
use theme::{ActiveTheme, GlobalTheme, Theme};
use ui::{Button, ButtonSize, ButtonVariant, Icon, IconName, IconSize};

use crate::{FuzzyMatch, Picker, PickerDelegate, PaletteRow, fuzzy_match};

/// Picks a colour theme, previewing each one as the selection moves (`theme-selector.tsx`).
pub struct ThemePickerDelegate {
    themes: Vec<Arc<Theme>>,
    original: Arc<Theme>,
    matches: Vec<(usize, FuzzyMatch)>,
    selected: usize,
    /// The filter tab: every theme, the light ones or the dark ones.
    tab: Tab,
    /// The query has just changed. The selection going back to the top then is not a pick, so
    /// it previews nothing: previewing the top match on every keystroke re-themed the whole
    /// window as you typed.
    query_changed: bool,
    query: String,
    on_pick: Rc<dyn Fn(&Arc<Theme>, &mut Window, &mut App)>,
    /// Imports a theme file and returns the theme it picked.
    on_import: Option<Rc<dyn Fn(PathBuf, &mut App) -> Option<Arc<Theme>>>>,
    on_open_settings: Option<Rc<dyn Fn(&mut Window, &mut App)>>,
    on_back: Option<Rc<dyn Fn(&mut Window, &mut App)>>,
}

#[derive(Clone, Copy, PartialEq)]
enum Tab {
    All,
    Light,
    Dark,
}

const TABS: [(Tab, &str); 3] = [(Tab::All, "All"), (Tab::Light, "Light"), (Tab::Dark, "Dark")];

/// A theme as a dot the size of a row's icon: its background, with its accent beside it.
pub fn theme_preview(theme: &Theme) -> impl IntoElement + use<> {
    let colors = &theme.colors;
    div()
        .flex()
        .flex_none()
        .size(px(14.))
        .rounded_full()
        .overflow_hidden()
        .border_1()
        .border_color(colors.border_strong)
        .child(div().h_full().flex_1().bg(colors.background))
        .child(div().h_full().flex_1().bg(theme.own_primary()))
}

impl ThemePickerDelegate {
    pub fn new(
        themes: Vec<Arc<Theme>>,
        cx: &App,
        on_pick: impl Fn(&Arc<Theme>, &mut Window, &mut App) + 'static,
    ) -> Self {
        Self {
            themes,
            original: cx.theme().clone(),
            matches: Vec::new(),
            selected: 0,
            tab: Tab::All,
            query_changed: false,
            query: String::new(),
            on_pick: Rc::new(on_pick),
            on_import: None,
            on_open_settings: None,
            on_back: None,
        }
    }

    /// Shows the back button in front of the search field (the palette's `popView`).
    pub fn on_back(mut self, back: impl Fn(&mut Window, &mut App) + 'static) -> Self {
        self.on_back = Some(Rc::new(back));
        self
    }

    /// Shows the upload button, which imports a theme file and picks it.
    pub fn on_import(mut self, import: impl Fn(PathBuf, &mut App) -> Option<Arc<Theme>> + 'static) -> Self {
        self.on_import = Some(Rc::new(import));
        self
    }

    /// Shows the button that opens Appearance settings.
    pub fn on_open_settings(mut self, open: impl Fn(&mut Window, &mut App) + 'static) -> Self {
        self.on_open_settings = Some(Rc::new(open));
        self
    }

    /// The theme the selection is on, before the matches change under it.
    fn selected_theme(&self) -> Option<usize> {
        self.matches.get(self.selected).map(|(index, _)| *index)
    }

    fn preview(&self, cx: &mut App) {
        if let Some((index, _)) = self.matches.get(self.selected) {
            theme::activate(self.themes[*index].clone(), cx);
            cx.refresh_windows();
        }
    }
}

impl PickerDelegate for ThemePickerDelegate {
    fn placeholder(&self) -> SharedString {
        "Search themes...".into()
    }

    fn match_count(&self) -> usize {
        self.matches.len()
    }

    fn selected_index(&self) -> usize {
        self.selected
    }

    fn set_selected_index(&mut self, index: usize, cx: &mut Context<Picker<Self>>) {
        if std::mem::take(&mut self.query_changed) {
            // The picker asks for the top row after every search; the selection the search
            // chose stands, and the window keeps the theme it is showing.
            return;
        }
        self.selected = index;
        self.preview(cx);
    }

    fn update_matches(&mut self, query: &str, _: &mut Window, _: &mut Context<Picker<Self>>) {
        let tab = self.tab;
        let shown = self.selected_theme().unwrap_or_else(|| self.themes.iter().position(|theme| theme.id == self.original.id).unwrap_or(0));
        self.matches = self
            .themes
            .iter()
            .enumerate()
            .filter(|(_, theme)| match tab {
                Tab::All => true,
                Tab::Light => !theme.appearance.is_dark(),
                Tab::Dark => theme.appearance.is_dark(),
            })
            .filter_map(|(index, theme)| {
                fuzzy_match(query, &theme.name).map(|matched| (index, matched))
            })
            .collect();
        if query.trim().is_empty() {
            // Light themes, then dark, each in the order they are listed.
            self.matches.sort_by_key(|(index, _)| self.themes[*index].appearance.is_dark());
        } else {
            self.matches.sort_by(|a, b| b.1.score.cmp(&a.1.score));
        }
        // With no query the selection stays on the theme the window shows (the one in use when
        // the picker opens); with one it is on the best match, so Return picks what you typed.
        self.selected = if query.trim().is_empty() {
            self.matches.iter().position(|(index, _)| *index == shown).unwrap_or(0)
        } else {
            0
        };
        // The picker's first search, with the field still empty, changes nothing to skip.
        self.query_changed = self.query != query;
        self.query = query.to_owned();
    }

    fn section_label(&self, index: usize) -> Option<SharedString> {
        if self.tab != Tab::All || self.matches.iter().any(|(_, matched)| !matched.positions.is_empty()) {
            return None;
        }
        let dark = |ix: usize| self.matches.get(ix).map(|(theme, _)| self.themes[*theme].appearance.is_dark());
        let here = dark(index)?;
        (index == 0 || dark(index - 1) != Some(here)).then(|| if here { "Dark".into() } else { "Light".into() })
    }

    fn tabs(&self) -> Vec<(SharedString, bool)> {
        TABS.iter().map(|(tab, label)| (SharedString::from(*label), *tab == self.tab)).collect()
    }

    fn tab_icon(&self, index: usize) -> Option<IconName> {
        match TABS.get(index)?.0 {
            Tab::All => None,
            Tab::Light => Some(IconName::Sun),
            Tab::Dark => Some(IconName::Moon),
        }
    }

    fn select_tab(&mut self, index: usize, _: &mut Window, _: &mut Context<Picker<Self>>) {
        if let Some((tab, _)) = TABS.get(index) {
            self.tab = *tab;
        }
    }

    fn render_match(&self, index: usize, selected: bool, _: &mut Window, cx: &mut Context<Picker<Self>>) -> AnyElement {
        let (theme_index, matched) = &self.matches[index];
        let theme = &self.themes[*theme_index];
        // The name and its swatch, nothing else. A theme was described by a line of copy ("Light
        // variant with warm, cozy colors") that said less than the swatch beside it and made
        // every row of forty-eight two lines tall.
        let mut row = PaletteRow::new(theme.name.clone())
            .leading(theme_preview(theme))
            .highlights(matched.positions.clone())
            .selected(selected);
        if theme.id == self.original.id {
            // The theme in use is ticked, as a menu ticks its checked item.
            let color = if selected { cx.theme().colors.primary_foreground } else { cx.theme().colors.muted_foreground };
            row = row.accessory(Icon::new(IconName::Check).size(IconSize::Small).color(color));
        }
        row.into_any_element()
    }

    fn confirm(&mut self, index: usize, window: &mut Window, cx: &mut Context<Picker<Self>>) -> bool {
        let Some((theme_index, _)) = self.matches.get(index) else { return false };
        let theme = self.themes[*theme_index].clone();
        theme::activate(theme.clone(), cx);
        (self.on_pick)(&theme, window, cx);
        cx.refresh_windows();
        true
    }

    fn dismissed(&mut self, _: &mut Window, cx: &mut Context<Picker<Self>>) {
        cx.set_global(GlobalTheme(self.original.clone()));
        cx.refresh_windows();
    }

    fn shows_return_hint(&self) -> bool {
        false
    }

    fn leading_element(&self, _: &mut Window, cx: &mut Context<Picker<Self>>) -> Option<AnyElement> {
        let back = self.on_back.clone()?;
        Some(
            Button::icon("theme-picker-back", IconName::ChevronLeft)
                .variant(ButtonVariant::Ghost)
                .size(ButtonSize::Small)
                .tooltip("Back to commands")
                .on_click(cx.listener(move |picker, _, window, cx| {
                    picker.dismiss(window, cx);
                    let back = back.clone();
                    window.defer(cx, move |window, cx| back(window, cx));
                }))
                .into_any_element(),
        )
    }

    fn header_actions(&self, _: &mut Window, cx: &mut Context<Picker<Self>>) -> Vec<AnyElement> {
        let mut actions = Vec::new();
        if let Some(import) = self.on_import.clone() {
            actions.push(
                Button::icon("theme-picker-upload", IconName::Upload)
                    .variant(ButtonVariant::Ghost)
                    .size(ButtonSize::Small)
                    .tooltip("Upload theme")
                    .on_click(cx.listener(move |_, _, window, cx| {
                        let paths = cx.prompt_for_paths(PathPromptOptions { files: true, directories: false, multiple: false, prompt: Some("Import".into()) });
                        let import = import.clone();
                        cx.spawn_in(window, async move |this, cx| {
                            let Ok(Ok(Some(paths))) = paths.await else { return };
                            let Some(path) = paths.into_iter().next() else { return };
                            this.update_in(cx, |picker, window, cx| {
                                if let Some(theme) = import(path, cx) {
                                    picker.delegate.original = theme;
                                    picker.dismiss(window, cx);
                                }
                            })
                            .ok();
                        })
                        .detach();
                    }))
                    .into_any_element(),
            );
        }
        if let Some(open) = self.on_open_settings.clone() {
            actions.push(
                Button::icon("theme-picker-settings", IconName::Settings)
                    .variant(ButtonVariant::Ghost)
                    .size(ButtonSize::Small)
                    .tooltip("Open appearance settings")
                    .on_click(cx.listener(move |picker, _, window, cx| {
                        picker.dismiss(window, cx);
                        let open = open.clone();
                        window.defer(cx, move |window, cx| open(window, cx));
                    }))
                    .into_any_element(),
            );
        }
        actions
    }
}

