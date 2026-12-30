use ui::CardFill as _;
use gpui::Focusable;
use gpui::{AnyElement, ClickEvent, Context, Entity, Subscription, Window, div, prelude::*};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::PathBuf,
};
use theme::ActiveTheme;
use ui::{Button, ButtonSize, ButtonVariant, IconName, TextInput, TextInputEvent, WithScrollbar, metrics, typography};

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub(crate) struct Folders {
    paths: BTreeSet<String>,
    locations: BTreeMap<String, String>,
}

fn under(path: &str, parent: &str) -> bool {
    path == parent || path.strip_prefix(parent).is_some_and(|rest| rest.starts_with('/'))
}

fn normalize(path: &str) -> Result<String, String> {
    let parts = path.split('/').map(str::trim).collect::<Vec<_>>();
    if parts.len() > 12 || parts.iter().any(|part| matches!(*part, "" | "." | "..") || part.chars().any(char::is_control) || part.chars().count() > 80) {
        return Err("Use up to 12 names separated by /, for example Design/Buttons.".into());
    }
    Ok(parts.join("/"))
}

impl Folders {
    fn insert(&mut self, path: &str) {
        for (at, _) in path.match_indices('/') {
            self.paths.insert(path[..at].into());
        }
        self.paths.insert(path.into());
    }

    fn change(&mut self, action: &Change, input: &str) -> Result<(), String> {
        let path = if matches!(action, Change::Move(_)) && input.trim().is_empty() { String::new() } else { normalize(input)? };
        match action {
            Change::Create => {
                if self.paths.contains(&path) {
                    return Err("This folder already exists.".into());
                }
                self.insert(&path);
            }
            Change::Rename(old) => {
                if *old == path {
                    return Ok(());
                }
                if self.paths.contains(&path) || under(&path, old) {
                    return Err("Choose a new location outside this folder.".into());
                }
                let rename = |p: &str| {
                    if under(p, old) { format!("{path}{}", &p[old.len()..]) } else { p.to_owned() }
                };
                let renamed = self.paths.iter().map(|p| normalize(&rename(p))).collect::<Result<BTreeSet<_>, _>>()?;
                self.paths = renamed;
                self.locations.values_mut().for_each(|p| *p = rename(p));
                self.insert(&path);
            }
            Change::Move(id) => {
                if path.is_empty() {
                    self.locations.remove(id);
                } else {
                    self.insert(&path);
                    self.locations.insert(id.clone(), path);
                }
            }
        }
        Ok(())
    }

    pub fn forget(&mut self, id: &str) {
        self.locations.remove(id);
    }

    pub fn location(&self, id: &str) -> &str {
        self.locations.get(id).map(String::as_str).unwrap_or("")
    }
}

pub fn data_path(file: &str) -> Result<PathBuf, String> {
    paths::data_dir().map(|p| p.join("libraries").join(file)).ok_or_else(|| "Local libraries are unavailable on this device.".into())
}

pub fn read<T: serde::de::DeserializeOwned + Default>(path: &std::path::Path) -> Result<T, String> {
    match std::fs::read(path) {
        Ok(data) => serde_json::from_slice(&data).map_err(|e| format!("Could not read library: {e}")),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(T::default()),
        Err(e) => Err(e.to_string()),
    }
}

#[cfg(not(target_family = "wasm"))]
pub fn write<T: Serialize + serde::de::DeserializeOwned + Default + PartialEq>(path: &std::path::Path, before: &T, after: &T) -> Result<(), String> {
    let dir = path.parent().ok_or("Invalid library path")?;
    std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    let lock = std::fs::OpenOptions::new().create(true).truncate(false).write(true).open(path.with_extension("lock")).map_err(|e| e.to_string())?;
    lock.try_lock().map_err(|_| "Library busy. Try saving again.")?;
    if &read::<T>(path)? != before {
        return Err("Library changed elsewhere. Refresh before saving.".into());
    }
    let mut tmp = tempfile::NamedTempFile::new_in(dir).map_err(|e| e.to_string())?;
    serde_json::to_writer_pretty(&mut tmp, after).map_err(|e| e.to_string())?;
    tmp.as_file().sync_all().map_err(|e| e.to_string())?;
    tmp.persist(path).map_err(|e| e.to_string())?;
    Ok(())
}

#[cfg(target_family = "wasm")]
pub fn write<T>(_: &std::path::Path, _: &T, _: &T) -> Result<(), String> {
    Err("Available in the desktop app.".into())
}

#[derive(Clone)]
pub(crate) struct LibraryDrag {
    owner: gpui::EntityId,
    change: Change,
    parent: String,
    label: String,
}

impl LibraryDrag {
    fn accepts(&self, owner: gpui::EntityId, target: &str) -> bool {
        self.owner == owner && self.parent != target && !matches!(&self.change, Change::Rename(path) if under(target, path))
    }
}

impl gpui::Render for LibraryDrag {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        ui::drag_preview(self.label.clone(), Some(IconName::Folder), cx)
    }
}

#[derive(Clone)]
pub(crate) enum Change {
    Create,
    Rename(String),
    Move(String),
}
struct Rename {
    change: Change,
    input: Entity<TextInput>,
    _sub: Subscription,
}

#[derive(Default)]
pub struct Tree {
    document: Option<InlineDocument>,
    pub folders: Folders,
    collapsed: BTreeSet<String>,
    editor: Option<Rename>,
    pub error: Option<String>,
}

pub struct Item {
    pub id: String,
    pub title: String,
    pub icon: IconName,
    pub hint: String,
}

gpui::actions!(ai, [FocusResourceSearch]);

const KEY_CONTEXT: &str = "ResourceLibrary";

/// Binds the key the search field advertises (⌘F / Ctrl+F).
pub(crate) fn bind_keys(cx: &mut gpui::App) {
    cx.bind_keys([
        gpui::KeyBinding::new("cmd-f", FocusResourceSearch, Some(KEY_CONTEXT)),
        gpui::KeyBinding::new("ctrl-f", FocusResourceSearch, Some(KEY_CONTEXT)),
    ]);
}

pub fn search(placeholder: &'static str, window: &mut Window, cx: &mut gpui::App) -> Entity<TextInput> {
    cx.new(|cx| TextInput::new(window, cx).placeholder(placeholder).appearance(ui::InputAppearance::Search).leading_icon(IconName::Search).shortcut("⌘F"))
}

pub fn footer() -> gpui::Div {
    div().flex().flex_none().items_center().justify_between().p(metrics::space_md()).h(metrics::pane_header())
}

struct InlineDocument {
    id: String,
    original: String,
    view: Entity<editor::MarkdownPreview>,
    _subscription: Subscription,
}

pub fn document(text: &str, window: &mut Window, cx: &mut gpui::App) -> Entity<editor::MarkdownPreview> {
    cx.new(|cx| editor::MarkdownPreview::embedded(text, window, cx))
}

pub fn document_form(
    title: &Entity<TextInput>,
    label: &'static str,
    field: impl IntoElement,
    view: &Entity<editor::MarkdownPreview>,
    cx: &gpui::App,
) -> AnyElement {
    let row = |name: &'static str, control: AnyElement| {
        div()
            .flex()
            .flex_col()
            .gap(metrics::space_sm())
            .child(div().text_size(typography::text_caption()).text_color(cx.theme().colors.muted_foreground).child(name))
            .child(div().flex().items_center().min_w_0().h(metrics::control_lg()).child(control))
    };
    let metadata = editor::MarkdownPreview::page_column()
        .flex_none()
        .pt(metrics::space_xl())
        .gap(metrics::space_md())
        .child(row("Title", div().flex_1().min_w_0().child(title.clone()).into_any_element()))
        .child(row(label, field.into_any_element()));
    div().flex().flex_col().size_full().min_h_0().child(metadata).child(div().flex_1().min_h_0().child(view.clone())).into_any_element()
}

pub struct Heading {
    pub id: String,
    pub title: String,
    pub copy_hint: &'static str,
    pub badge: &'static str,
    pub hint: String,
    pub editable: bool,
}

pub struct Layout<'a> {
    pub id: &'static str,
    pub search: &'a Entity<TextInput>,
    pub sidebar: gpui::Div,
    pub header: AnyElement,
    pub detail: AnyElement,
    pub menu: Option<&'a ui::OpenMenu>,
    pub confirm: Option<&'a (Entity<ui::AlertDialog>, Subscription)>,
}

impl Layout<'_> {
    pub fn render<V: Library>(self, cx: &mut Context<V>) -> AnyElement {
        let colors = cx.theme().colors.clone();
        let search = self.search.focus_handle(cx);
        div()
            .id(self.id)
            .key_context(KEY_CONTEXT)
            .capture_key_down(cx.listener(|this, event: &gpui::KeyDownEvent, _, cx| {
                let key = &event.keystroke;
                if this.editing() && key.key == "s" && (key.modifiers.platform || key.modifiers.control) && !key.modifiers.shift && !key.modifiers.alt {
                    cx.stop_propagation();
                    this.save_document(cx);
                }
            }))
            .on_action(move |_: &FocusResourceSearch, w, cx| w.focus(&search, cx))
            .size_full()
            .flex()
            .card_fill(cx)
            .font_family(typography::ui_font())
            .text_size(typography::text_base())
            .text_color(colors.foreground)
            .child(self.sidebar)
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .min_h_0()
                    .flex()
                    .flex_col()
                    .child(self.header)
                    .child(ui::island(cx).flex_1().mb(metrics::workbench_gap()).mr(metrics::workbench_gap()).p(metrics::island_radius()).child(self.detail)),
            )
            .children(self.menu.map(|m| m.render()))
            .children(self.confirm.map(|(dialog, _)| {
                gpui::deferred(
                    div()
                        .id("resource-confirm-layer")
                        .absolute()
                        .inset_0()
                        .bg(colors.scrim)
                        .flex()
                        .items_center()
                        .justify_center()
                        .occlude()
                        .child(dialog.clone()),
                )
                .with_priority(2)
            }))
            .into_any_element()
    }
}

pub trait Library: Sized + 'static {
    fn tree(&self) -> &Tree;
    fn tree_mut(&mut self) -> &mut Tree;
    fn persist(&mut self, folders: Folders) -> Result<(), String>;
    fn select(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>);
    fn menu(&mut self, id: &str, position: gpui::Point<gpui::Pixels>, window: &mut Window, cx: &mut Context<Self>);
    fn editing(&self) -> bool;
    fn save_document(&mut self, cx: &mut Context<Self>);
    fn cancel_document(&mut self, cx: &mut Context<Self>);
    fn reset_filters(&mut self, cx: &mut Context<Self>);
    fn open_form(&mut self, existing: bool, window: &mut Window, cx: &mut Context<Self>);
    fn use_selected(&self, cx: &mut Context<Self>);
    fn filters(&mut self, position: gpui::Point<gpui::Pixels>, window: &mut Window, cx: &mut Context<Self>);

    fn sidebar(&self, search: &Entity<TextInput>, tabs: ui::Tabs, filtered: bool, add: &'static str, cx: &mut Context<Self>) -> gpui::Div {
        div()
            .w(ui::scale::px(272.))
            .flex_none()
            .h_full()
            .min_h_0()
            .flex()
            .flex_col()
            .child(
                ui::pane_header(cx)
                    .child(div().flex_1().min_w_0().child(search.clone()))
                    .child(
                        Button::icon("library-filter", IconName::Filter)
                            .size(ButtonSize::Small)
                            .tooltip("Filter and sort")
                            .active(filtered)
                            .disabled(self.editing())
                            .on_click(cx.listener(|this, event: &ClickEvent, w, cx| this.filters(event.position(), w, cx))),
                    )
                    .child(self.folder_button(cx))
                    .child(
                        Button::icon("library-create", IconName::Plus)
                            .size(ButtonSize::Small)
                            .tooltip(add)
                            .disabled(self.editing())
                            .on_click(cx.listener(|this, _: &ClickEvent, w, cx| this.open_form(false, w, cx))),
                    ),
            )
            .child(div().px(metrics::space_md()).pb(metrics::space_md()).child(tabs))
    }

    fn form_header(&self, title: impl Into<gpui::SharedString>, cx: &mut Context<Self>) -> AnyElement {
        ui::pane_header(cx)
            .child(ui::PaneTitle::new(title))
            .child(
                ui::pane_actions()
                    .child(
                        Button::new("library-cancel", "Cancel")
                            .size(ButtonSize::Small)
                            .variant(ButtonVariant::Ghost)
                            .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.cancel_document(cx))),
                    )
                    .child(
                        Button::new("library-save", "Save")
                            .size(ButtonSize::Small)
                            .variant(ButtonVariant::Accent)
                            .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.save_document(cx))),
                    ),
            )
            .into_any_element()
    }

    fn detail_header(&self, heading: Heading, cx: &mut Context<Self>) -> AnyElement {
        let Heading { id, title, copy_hint, badge, hint, editable } = heading;
        ui::pane_header(cx)
            .child(
                Button::new("library-title", title.clone())
                    .variant(ButtonVariant::Ghost)
                    .size(ButtonSize::Small)
                    .shrinkable()
                    .tooltip(copy_hint)
                    .on_click(move |_, _, cx| cx.write_to_clipboard(gpui::ClipboardItem::new_string(title.clone()))),
            )
            .child(div().id("library-origin").flex_none().child(ui::Badge::new(badge)).tooltip(ui::Tooltip::text(hint)))
            .child(
                ui::pane_actions()
                    .when(editable, |actions| {
                        actions.child(
                            Button::icon("library-edit", IconName::Pencil)
                                .size(ButtonSize::Small)
                                .tooltip("Edit")
                                .on_click(cx.listener(|this, _: &ClickEvent, w, cx| this.open_form(true, w, cx))),
                        )
                    })
                    .child(
                        Button::new("library-use", "Use in session")
                            .size(ButtonSize::Small)
                            .variant(ButtonVariant::Accent)
                            .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.use_selected(cx))),
                    )
                    .child(
                        Button::icon("library-actions", IconName::Dots)
                            .size(ButtonSize::Small)
                            .tooltip("More actions")
                            .on_click(cx.listener(move |this, event: &ClickEvent, w, cx| this.menu(&id, event.position(), w, cx))),
                    ),
            )
            .into_any_element()
    }

    fn empty_page(
        &self,
        name: &'static str,
        icon: IconName,
        message: &'static str,
        create: &'static str,
        filtered: bool,
        cx: &mut Context<Self>,
    ) -> (AnyElement, AnyElement) {
        let empty = if filtered {
            ui::EmptyState::new("No matches").icon(IconName::Search).message("Try another search or change the filters.").action(
                Button::new("library-reset", "Clear filters")
                    .size(ButtonSize::Small)
                    .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.reset_filters(cx))),
            )
        } else {
            ui::EmptyState::new(name).icon(icon).message(message).action(
                Button::new("library-first", create)
                    .variant(ButtonVariant::Accent)
                    .leading_icon(IconName::Plus)
                    .on_click(cx.listener(|this, _: &ClickEvent, w, cx| this.open_form(false, w, cx))),
            )
        };
        (
            ui::pane_header(cx).child(ui::PaneTitle::new(name)).into_any_element(),
            div().size_full().flex().items_center().justify_center().child(empty).into_any_element(),
        )
    }
    fn edit_inline(&mut self, view: Entity<editor::MarkdownPreview>, window: &mut Window, cx: &mut Context<Self>);

    fn inline_document(&mut self, id: &str, text: &str, window: &mut Window, cx: &mut Context<Self>) -> Entity<editor::MarkdownPreview> {
        if let Some(doc) = &self.tree().document
            && doc.id == id
            && doc.original == text
        {
            return doc.view.clone();
        }
        let view = document(text, window, cx);
        let sub = cx.subscribe_in(&view, window, |this, view, _: &editor::MarkdownEdited, window, cx| {
            if !this.editing() && this.tree().document.as_ref().is_some_and(|doc| &doc.view == view) {
                this.tree_mut().document = None;
                this.edit_inline(view.clone(), window, cx);
            }
        });
        self.tree_mut().document = Some(InlineDocument { id: id.into(), original: text.into(), view: view.clone(), _subscription: sub });
        view
    }

    fn relocate(&mut self, change: &Change, path: &str, cx: &mut Context<Self>) {
        let mut next = self.tree().folders.clone();
        let result = next.change(change, path).and_then(|_| self.persist(next));
        if result.is_ok() {
            self.tree_mut().collapsed.retain(|parent| !under(path, parent));
        }
        self.tree_mut().error = result.err();
        cx.notify();
    }

    fn drop_into(&mut self, drag: &LibraryDrag, parent: &str, cx: &mut Context<Self>) {
        cx.stop_propagation();
        if !drag.accepts(cx.entity_id(), parent) || self.editing() || self.tree().editor.is_some() {
            return;
        }
        let path = match &drag.change {
            Change::Rename(old) => {
                let name = old.rsplit('/').next().unwrap_or(old);
                if parent.is_empty() { name.to_owned() } else { format!("{parent}/{name}") }
            }
            Change::Move(_) => parent.to_owned(),
            Change::Create => return,
        };
        self.relocate(&drag.change, &path, cx)
    }

    fn start_folder(&mut self, parent: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.start_change(Change::Create, if parent.is_empty() { String::new() } else { format!("{parent}/") }, window, cx)
    }
    fn move_menu(&self, id: &str, cx: &Context<Self>) -> ui::MenuEntry {
        let folders = &self.tree().folders;
        let mut items = Vec::new();
        for path in std::iter::once("").chain(folders.paths.iter().map(String::as_str)) {
            let label = if path.is_empty() { "Library root" } else { path };
            let current = path == folders.location(id);
            let weak = cx.weak_entity();
            let (id, path) = (id.to_owned(), path.to_owned());
            items.push(
                ui::MenuItem::new(label.to_string())
                    .checked(current)
                    .on_select(move |_, cx| {
                        weak.update(cx, |this, cx| this.relocate(&Change::Move(id.clone()), &path, cx)).ok();
                    })
                    .into(),
            );
        }
        let weak = cx.weak_entity();
        let id = id.to_string();
        items.push(ui::MenuEntry::Separator);
        items.push(
            ui::MenuItem::new("New folder…")
                .icon(IconName::FolderPlus)
                .on_select(move |w, cx| {
                    weak.update(cx, |this, cx| this.move_item(id.clone(), w, cx)).ok();
                })
                .into(),
        );
        ui::MenuItem::new("Move to folder").icon(IconName::Folder).submenu(items).into()
    }

    fn move_item(&mut self, id: String, window: &mut Window, cx: &mut Context<Self>) {
        let name = self.tree().folders.location(&id).to_owned();
        self.start_change(Change::Move(id), name, window, cx);
    }
    fn start_change(&mut self, change: Change, name: String, window: &mut Window, cx: &mut Context<Self>) {
        let input = cx.new(|cx| TextInput::new(window, cx).placeholder("Folder / Subfolder"));
        let sub = cx.subscribe(&input, |this, _, event: &TextInputEvent, cx| match event {
            TextInputEvent::Confirmed => this.finish_change(cx),
            TextInputEvent::Cancelled => this.cancel_change(cx),
            _ => {}
        });
        input.update(cx, |field, cx| {
            field.set_text(name, cx);
            field.focus(window, cx)
        });
        self.tree_mut().error = None;
        self.tree_mut().editor = Some(Rename { change, input, _sub: sub });
        cx.notify();
    }
    fn cancel_change(&mut self, cx: &mut Context<Self>) {
        self.tree_mut().editor = None;
        self.tree_mut().error = None;
        cx.notify();
    }
    fn finish_change(&mut self, cx: &mut Context<Self>) {
        let Some(editor) = &self.tree().editor else {
            return;
        };
        let mut folders = self.tree().folders.clone();
        let input = editor.input.read(cx).text().to_string();
        let result = folders.change(&editor.change, &input).and_then(|_| self.persist(folders));
        match result {
            Ok(()) => {
                self.tree_mut().collapsed.clear();
                self.cancel_change(cx);
            }
            Err(err) => {
                self.tree_mut().error = Some(err);
                cx.notify();
            }
        }
    }
    fn folder_button(&self, cx: &mut Context<Self>) -> Button {
        Button::icon("library-add-folder", IconName::FolderPlus)
            .size(ButtonSize::Small)
            .tooltip("New folder")
            .disabled(self.editing())
            .on_click(cx.listener(|this, _: &ClickEvent, window, cx| this.start_folder("", window, cx)))
    }
    fn render_tree(
        &self,
        items: Vec<Item>,
        selected: Option<&str>,
        filter: bool,
        empty: ui::EmptyState,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let tree = self.tree();
        let colors = cx.theme().colors.clone();
        let mut rows: Vec<AnyElement> = Vec::new();
        let mut groups: BTreeMap<&str, Vec<&Item>> = BTreeMap::new();
        let mut counts: BTreeMap<&str, usize> = BTreeMap::new();
        for item in &items {
            let path = tree.folders.location(&item.id);
            groups.entry(path).or_default().push(item);
            if !path.is_empty() {
                *counts.entry(path).or_default() += 1;
                for (at, _) in path.match_indices('/') {
                    *counts.entry(&path[..at]).or_default() += 1;
                }
            }
        }
        let mut paths: Vec<&str> = tree.folders.paths.iter().map(String::as_str).collect();
        paths.sort_by(|a, b| a.split('/').cmp(b.split('/')));
        paths.push("");
        for path in paths {
            let depth = path.split('/').count();
            let indent = |level: usize| metrics::space_lg() * level.min(5) as f32;
            if !path.is_empty() {
                let count = counts.get(path).copied().unwrap_or_default();
                if filter && count == 0 {
                    continue;
                }
                if !filter && path.match_indices('/').any(|(at, _)| tree.collapsed.contains(&path[..at])) {
                    continue;
                }
                let open = filter || !tree.collapsed.contains(path);
                let (toggle, add, rename, remove) = (path.to_owned(), path.to_owned(), path.to_owned(), path.to_owned());
                let idx = rows.len();
                let target = path.to_owned();
                let owner = cx.entity_id();
                let check = target.clone();
                let parent = path.rsplit_once('/').map_or("", |(parent, _)| parent).to_owned();
                let drag = LibraryDrag { owner, parent, change: Change::Rename(path.to_owned()), label: path.to_owned() };
                let folder = ui::FolderRow::new(("library-folder", idx), path.rsplit('/').next().unwrap_or_default().to_owned(), open).count(count).on_toggle(
                    cx.listener(move |this, _: &ClickEvent, _, cx| {
                        if filter {
                            return;
                        }
                        if !this.tree_mut().collapsed.remove(&toggle) {
                            this.tree_mut().collapsed.insert(toggle.clone());
                        }
                        cx.notify();
                    }),
                );
                rows.push(
                    div()
                        .flex()
                        .items_center()
                        .id(("folder-drop", idx))
                        .rounded(metrics::radius_md())
                        .when(!self.editing() && !filter && tree.editor.is_none(), |row| {
                            row.on_drag(drag, |data, _, _, cx| cx.new(|_| data.clone()))
                                .drag_over::<LibraryDrag>(move |style, drag, _, cx| {
                                    if drag.accepts(owner, &check) { style.bg(cx.theme().colors.primary_soft) } else { style }
                                })
                                .on_drop(cx.listener(move |this, drag: &LibraryDrag, _, cx| this.drop_into(drag, &target, cx)))
                        })
                        .pl(indent(depth - 1))
                        .child(div().flex_1().min_w_0().child(folder))
                        .when(!self.editing() && !filter, |row| {
                            row.child(
                                Button::icon(("folder-add", idx), IconName::Plus)
                                    .size(ButtonSize::XSmall)
                                    .tooltip("New subfolder")
                                    .on_click(cx.listener(move |this, _: &ClickEvent, w, cx| this.start_folder(&add, w, cx))),
                            )
                            .child(Button::icon(("folder-edit", idx), IconName::Pencil).size(ButtonSize::XSmall).tooltip("Rename or move folder").on_click(
                                cx.listener(move |this, _: &ClickEvent, w, cx| this.start_change(Change::Rename(rename.clone()), rename.clone(), w, cx)),
                            ))
                            .when(
                                count == 0 && !tree.folders.paths.iter().any(|other| other != path && under(other, path)),
                                |row| {
                                    row.child(
                                        Button::icon(("folder-remove", idx), IconName::Trash).size(ButtonSize::XSmall).tooltip("Remove empty folder").on_click(
                                            cx.listener(move |this, _: &ClickEvent, _, cx| {
                                                let mut f = this.tree().folders.clone();
                                                f.paths.retain(|p| !under(p, &remove));
                                                f.locations.retain(|_, p| !under(p, &remove));
                                                this.tree_mut().error = this.persist(f).err();
                                                cx.notify();
                                            }),
                                        ),
                                    )
                                },
                            )
                        })
                        .into_any_element(),
                );
                if !open {
                    continue;
                }
            }
            for item in groups.get(path).into_iter().flatten() {
                let id = item.id.clone();
                let menu_id = id.clone();
                let row = ui::SidebarListItem::new(("library-item", rows.len()), item.title.clone())
                    .leading_icon(item.icon)
                    .active(selected == Some(id.as_str()))
                    .text_tooltip(item.hint.clone())
                    .on_click(cx.listener(move |this, _: &ClickEvent, w, cx| this.select(&id, w, cx)))
                    .on_secondary_mouse_down(cx.listener(move |this, event: &gpui::MouseDownEvent, w, cx| {
                        cx.stop_propagation();
                        this.menu(&menu_id, event.position, w, cx);
                    }));
                let drag = LibraryDrag { owner: cx.entity_id(), parent: path.to_owned(), change: Change::Move(item.id.clone()), label: item.title.clone() };
                rows.push(
                    div()
                        .id(("library-drag", rows.len()))
                        .when(!self.editing() && !filter && tree.editor.is_none(), |row| row.on_drag(drag, |data, _, _, cx| cx.new(|_| data.clone())))
                        .pl(indent(if path.is_empty() { 0 } else { depth }))
                        .child(row)
                        .into_any_element(),
                );
            }
        }
        if !filter && !self.editing() && tree.editor.is_none() && !tree.folders.paths.is_empty() {
            let owner = cx.entity_id();
            rows.push(
                div()
                    .id("library-drop-root")
                    .drag_over::<LibraryDrag>(move |style, drag, _, cx| {
                        if drag.accepts(owner, "") { style.bg(cx.theme().colors.primary_soft) } else { style }
                    })
                    .flex_1()
                    .min_h(metrics::control_md())
                    .on_drop(cx.listener(|this, drag: &LibraryDrag, _, cx| this.drop_into(drag, "", cx)))
                    .child(
                        div()
                            .id("library-drop-label")
                            .invisible()
                            .p(metrics::space_sm())
                            .rounded(metrics::radius_md())
                            .text_size(typography::text_caption())
                            .child("Move to library root")
                            .drag_over::<LibraryDrag>(move |style, drag, _, _| if drag.accepts(owner, "") { style.visible() } else { style }),
                    )
                    .into_any_element(),
            );
        }
        let form = tree.editor.as_ref().map(|editor| {
            let title = match editor.change {
                Change::Create => "New folder",
                Change::Rename(_) => "Rename or move folder",
                Change::Move(_) => "Move to folder · Blank for root",
            };
            div()
                .flex()
                .flex_col()
                .px(metrics::space_md())
                .gap(metrics::space_sm())
                .child(
                    div()
                        .flex()
                        .items_center()
                        .child(div().flex_1().text_size(typography::text_caption()).child(title))
                        .child(
                            Button::icon("cancel-folder", IconName::X)
                                .size(ButtonSize::XSmall)
                                .tooltip("Cancel folder edit")
                                .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.cancel_change(cx))),
                        )
                        .child(
                            Button::icon("save-folder", IconName::Check)
                                .size(ButtonSize::XSmall)
                                .tooltip("Apply folder")
                                .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.finish_change(cx))),
                        ),
                )
                .child(editor.input.clone())
        });
        div()
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .gap(metrics::space_sm())
            .children(form)
            .children(tree.error.as_ref().map(|err| div().px(metrics::space_md()).text_color(colors.destructive).child(err.clone())))
            .child(
                div()
                    .id("library-list")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .scrollbar_on(ui::Plane::Page, window, cx)
                    .px(metrics::space())
                    .flex()
                    .flex_col()
                    .gap(metrics::space_xs())
                    .when(rows.is_empty() && !filter, |list| list.child(div().p(metrics::space_lg()).child(empty)))
                    .children(rows),
            )
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn nested_moves_respect_boundaries_and_keep_descendants() {
        let mut f = Folders::default();
        f.change(&Change::Move("a".into()), " UI / Mobile / iOS ").unwrap();
        f.change(&Change::Move("b".into()), "UI Kit").unwrap();
        assert!(f.change(&Change::Rename("UI".into()), "UI/Mobile/Other").is_err());
        f.change(&Change::Rename("UI".into()), "Design/App").unwrap();
        assert_eq!(f.location("a"), "Design/App/Mobile/iOS");
        assert_eq!(f.location("b"), "UI Kit");
        assert!(f.change(&Change::Create, "x/../y").is_err());
        f.change(&Change::Move("a".into()), "").unwrap();
        assert_eq!(f.location("a"), "");
    }
}
