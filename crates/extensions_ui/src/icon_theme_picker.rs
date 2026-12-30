//! Picks the file icon theme (`icon-theme-selector`), previewing each one in the file tree as
//! the selection moves.

use std::sync::Arc;

use extensions::IconTheme;
use ui::scale::px;
use gpui::{AnyElement, App, Context, SharedString, Window, div, img, prelude::*,};
use palette::{FuzzyMatch, PaletteRow, Picker, PickerDelegate, fuzzy_match};
use theme::ActiveTheme;
use ui::{IconName, IconSize};

/// A folder and files every theme draws in its row.
const PREVIEW: &[(&str, bool)] = &[("src", true), ("main.rs", false), ("index.ts", false), ("package.json", false)];

pub struct IconThemePickerDelegate {
    themes: Vec<Arc<IconTheme>>,
    /// For a theme the catalog offers but nothing has installed, the extension to fetch when it
    /// is picked, by the theme's index.
    installs: std::collections::HashMap<usize, String>,
    original: String,
    matches: Vec<(usize, FuzzyMatch)>,
    selected: usize,
    /// The query has just changed: the selection going back to the top previews nothing, so
    /// the file tree does not swap icons on every keystroke.
    query_changed: bool,
    query: String,
}

impl IconThemePickerDelegate {
    pub fn new(cx: &App) -> Self {
        let mut themes = extensions::get(cx).icon_themes().to_vec();
        // Then the catalog's, which install when they are chosen. Icon themes are picked here
        // and nowhere else now, so the ones that are not installed have to be here to be found.
        let mut installs = std::collections::HashMap::new();
        for (extension, theme) in extensions::get(cx).catalog_icon_themes(settings::get(cx), cx) {
            installs.insert(themes.len(), extension);
            themes.push(theme);
        }
        Self { themes, installs, original: settings::get(cx).icon_theme.clone(), matches: Vec::new(), selected: 0, query_changed: false, query: String::new() }
    }

    fn preview(&self, cx: &mut App) {
        let Some((index, _)) = self.matches.get(self.selected) else { return };
        // A theme that is not installed is not in the registry the file tree reads, so there is
        // nothing to preview it with: the tree keeps the theme in use, and the row's own icons
        // are what the reader judges it by.
        match self.installs.contains_key(index) {
            true => extensions::preview_icon_theme(None, cx),
            false => extensions::preview_icon_theme(Some(&self.themes[*index].id), cx),
        }
    }
}

impl PickerDelegate for IconThemePickerDelegate {
    fn placeholder(&self) -> SharedString {
        "Search icon themes...".into()
    }

    fn match_count(&self) -> usize {
        self.matches.len()
    }

    fn selected_index(&self) -> usize {
        self.selected
    }

    fn set_selected_index(&mut self, index: usize, cx: &mut Context<Picker<Self>>) {
        if std::mem::take(&mut self.query_changed) {
            return;
        }
        self.selected = index;
        self.preview(cx);
    }

    fn update_matches(&mut self, query: &str, _: &mut Window, _: &mut Context<Picker<Self>>) {
        let shown = self.matches.get(self.selected).map(|(index, _)| *index);
        self.matches = self
            .themes
            .iter()
            .enumerate()
            .filter_map(|(index, theme)| fuzzy_match(query, &theme.name).map(|matched| (index, matched)))
            .collect();
        if query.trim().is_empty() {
            // Stay on the theme the tree shows: the one in use when the picker opens.
            let shown = shown.or_else(|| self.themes.iter().position(|theme| theme.id == self.original));
            self.selected = self.matches.iter().position(|(index, _)| Some(*index) == shown).unwrap_or(0);
        } else {
            self.matches.sort_by(|a, b| b.1.score.cmp(&a.1.score));
            self.selected = 0;
        }
        // The picker's first search, with the field still empty, changes nothing to skip.
        self.query_changed = self.query != query;
        self.query = query.to_owned();
    }

    fn section_label(&self, index: usize) -> Option<SharedString> {
        let theme = self.matches.get(index)?.0;
        let section = |index: usize| match (self.installs.contains_key(&index), self.themes[index].bundled) {
            (true, _) => "Available",
            (false, true) => "Built in",
            (false, false) => "Installed",
        };
        let previous = index.checked_sub(1).and_then(|previous| self.matches.get(previous));
        match previous {
            Some((previous, _)) if section(*previous) == section(theme) => None,
            _ => Some(section(theme).into()),
        }
    }

    fn render_match(&self, index: usize, selected: bool, _: &mut Window, cx: &mut Context<Picker<Self>>) -> AnyElement {
        let (theme_index, matched) = &self.matches[index];
        let theme = &self.themes[*theme_index];
        let colors = &cx.theme().colors;
        let dark = cx.theme().appearance.is_dark();
        let subtle = if selected { colors.primary_foreground } else { colors.muted_foreground };
        // A row like every palette row: the theme's folder icon where a command has its icon,
        // the name, then the theme's own file icons on the right where a shortcut would be.
        let folder = theme.icon("src", true, false, dark).map(|source| img(source).size(px(14.)).into_any_element());
        let leading = folder.unwrap_or_else(|| ui::Icon::new(IconName::Files).size(IconSize::Small).color(subtle).into_any_element());
        let files: Vec<_> = PREVIEW
            .iter()
            .filter(|(_, is_dir)| !is_dir)
            .filter_map(|(name, _)| Some(img(theme.icon(name, false, false, dark)?).size(px(14.))))
            .collect();
        let mut row = PaletteRow::new(theme.name.clone()).leading(leading).highlights(matched.positions.clone()).selected(selected);
        let accessory = div()
            .flex()
            .items_center()
            .gap(ui::metrics::space())
            .children(files)
            // Not here yet: picking it fetches it first.
            .when(self.installs.contains_key(theme_index), |this| this.child(ui::Icon::new(IconName::Download).size(IconSize::Small).color(subtle)))
            // The theme in use is ticked, as a menu ticks its checked item.
            .when(theme.id == self.original, |this| this.child(ui::Icon::new(IconName::Check).size(IconSize::Small).color(subtle)));
        row = row.accessory(accessory);
        row.into_any_element()
    }

    fn confirm(&mut self, index: usize, _: &mut Window, cx: &mut Context<Picker<Self>>) -> bool {
        let Some((theme_index, _)) = self.matches.get(index) else { return false };
        let id = self.themes[*theme_index].id.clone();
        extensions::preview_icon_theme(None, cx);
        // The theme only reaches the registry with its extension, so it is asked for after.
        let Some(extension) = self.installs.get(theme_index).cloned() else {
            extensions::set_icon_theme(&id, cx);
            return true;
        };
        let task = extensions::install(&extension, cx);
        cx.spawn(async move |_, cx| {
            if task.await.is_ok() {
                cx.update(|cx| extensions::set_icon_theme(&id, cx));
            }
        })
        .detach();
        true
    }

    fn dismissed(&mut self, _: &mut Window, cx: &mut Context<Picker<Self>>) {
        extensions::preview_icon_theme(None, cx);
    }

}
