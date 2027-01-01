use super::{Book, agent_id, file};
use crate::resources::{self, Folders, Item, Library, Tree};
use gpui::{AnyElement, App, ClickEvent, Context, Entity, EventEmitter, FocusHandle, Focusable, Render, Subscription, Window, div, prelude::*};
use std::{
    collections::BTreeSet,
    path::{Path, PathBuf},
};
use theme::ActiveTheme;
use ui::{Button, ButtonSize, EmptyState, IconName, MenuEntry, MenuItem, OpenMenu, TextInput, TextInputEvent, metrics, typography};

/// How often the memory file is read again while the window is in front.
const MEMORY_POLL: std::time::Duration = std::time::Duration::from_secs(5);

pub struct MemoryEvent {
    pub title: String,
    pub body: String,
    pub project: Option<PathBuf>,
}

struct Draft {
    inline: bool,
    id: Option<String>,
    title: Entity<TextInput>,
    body: Entity<editor::MarkdownPreview>,
    agents: BTreeSet<String>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Filter {
    All,
    Pinned,
    Private,
    Shared,
}

pub struct MemoryView {
    filter: Filter,
    by_name: bool,
    project: Option<PathBuf>,
    personal: bool,
    book: Book,
    tree: Tree,
    selected: Option<String>,
    search: Entity<TextInput>,
    query: String,
    draft: Option<Draft>,
    menu: Option<OpenMenu>,
    confirm: Option<(Entity<ui::AlertDialog>, Subscription)>,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<MemoryEvent> for MemoryView {}
impl Focusable for MemoryView {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.search.focus_handle(cx)
    }
}

fn agent_name(id: &str) -> String {
    if id == crate::builtin::AGENT_ID { crate::builtin::NAME.to_owned() } else { crate::acp::agents::display_name(id) }
}
fn audience(ids: &BTreeSet<String>) -> String {
    if ids.is_empty() { "Private".into() } else { ids.iter().map(|id| agent_name(id)).collect::<Vec<_>>().join(", ") }
}

impl Library for MemoryView {
    fn reset_filters(&mut self, cx: &mut Context<Self>) {
        self.filter = Filter::All;
        self.query.clear();
        self.search.update(cx, |input, cx| input.set_text("", cx));
        self.match_selection();
        cx.notify();
    }
    fn cancel_document(&mut self, cx: &mut Context<Self>) {
        self.draft = None;
        self.tree.error = None;
        cx.notify();
    }
    fn open_form(&mut self, existing: bool, window: &mut Window, cx: &mut Context<Self>) {
        let id = self.selected.clone().filter(|_| existing);
        self.edit(id.as_deref(), false, window, cx)
    }
    fn use_selected(&self, cx: &mut Context<Self>) {
        if let Some(n) = self.selected.as_ref().and_then(|id| self.book.notes.get(id)) {
            cx.emit(MemoryEvent { title: n.title.clone(), body: n.body.clone(), project: self.root().map(Path::to_path_buf) });
        }
    }
    fn filters(&mut self, position: gpui::Point<gpui::Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        let mut entries = Vec::new();
        for (filter, label) in [(Filter::All, "All memories"), (Filter::Pinned, "Pinned"), (Filter::Private, "Private"), (Filter::Shared, "Shared with agents")]
        {
            let weak = cx.weak_entity();
            entries.push(
                MenuItem::new(label)
                    .checked(self.filter == filter)
                    .on_select(move |_, cx| {
                        weak.update(cx, |this, cx| {
                            this.filter = filter;
                            this.match_selection();
                            cx.notify();
                        })
                        .ok();
                    })
                    .into(),
            );
        }
        entries.push(MenuEntry::Separator);
        for (by_name, label) in [(false, "Sort by recent"), (true, "Sort by name")] {
            let weak = cx.weak_entity();
            entries.push(
                MenuItem::new(label)
                    .checked(self.by_name == by_name)
                    .on_select(move |_, cx| {
                        weak.update(cx, |this, cx| {
                            this.by_name = by_name;
                            cx.notify();
                        })
                        .ok();
                    })
                    .into(),
            );
        }
        self.menu = Some(OpenMenu::new("memory-filter", entries, position, gpui::Anchor::TopRight, window, cx, |this: &mut Self, _| this.menu = None));
        cx.notify();
    }

    fn save_document(&mut self, cx: &mut Context<Self>) {
        self.save(cx)
    }
    fn edit_inline(&mut self, view: Entity<editor::MarkdownPreview>, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(id) = self.selected.clone() {
            self.start_edit(Some(&id), false, Some(view), window, cx);
        }
    }
    fn tree(&self) -> &Tree {
        &self.tree
    }
    fn tree_mut(&mut self) -> &mut Tree {
        &mut self.tree
    }
    fn editing(&self) -> bool {
        self.draft.is_some()
    }
    fn persist(&mut self, folders: Folders) -> Result<(), String> {
        let mut next = self.book.clone();
        next.folders = folders;
        self.replace(next)
    }
    fn select(&mut self, id: &str, _: &mut Window, cx: &mut Context<Self>) {
        if self.editing() {
            self.tree.error = Some("Save or cancel your edits first.".into())
        } else {
            self.selected = Some(id.to_owned());
            self.tree.error = None;
        }
        cx.notify();
    }
    fn menu(&mut self, id: &str, position: gpui::Point<gpui::Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        if self.editing() {
            return;
        }
        let Some(note) = self.book.notes.get(id) else {
            return;
        };
        let pin_label = if note.pinned { "Unpin" } else { "Pin to top" };
        let name = id.to_owned();
        let action = |label: &'static str, icon: IconName, f: fn(&mut Self, String, &mut Window, &mut Context<Self>)| {
            let weak = cx.weak_entity();
            let id = name.clone();
            MenuItem::new(label).icon(icon).on_select(move |w, cx| {
                weak.update(cx, |this, cx| f(this, id.clone(), w, cx)).ok();
            })
        };
        let entries = vec![
            action(pin_label, IconName::Pin, |this, id, _, cx| {
                let mut next = this.book.clone();
                if let Some(note) = next.notes.get_mut(&id) {
                    note.pinned = !note.pinned;
                }
                this.commit(next, cx);
            })
            .into(),
            self.move_menu(id, cx),
            action("Duplicate", IconName::Copy, |this, id, w, cx| this.edit(Some(&id), true, w, cx)).into(),
            action("Copy Markdown", IconName::FileText, |this, id, _, cx| {
                if let Some(note) = this.book.notes.get(&id) {
                    cx.write_to_clipboard(gpui::ClipboardItem::new_string(format!("# {}\n\n{}", note.title, note.body)));
                }
            })
            .into(),
            MenuEntry::Separator,
            action("Delete…", IconName::Trash, Self::delete).destructive().into(),
        ];
        self.menu = Some(OpenMenu::new("memory-actions", entries, position, gpui::Anchor::TopRight, window, cx, |this: &mut Self, _| this.menu = None));
        cx.notify();
    }
}

impl MemoryView {
    pub fn new(project: Option<PathBuf>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let search = resources::search("Search memory", window, cx);
        let subs = vec![
            cx.subscribe(&search, |this, _, event: &TextInputEvent, cx| {
                if let TextInputEvent::Changed(s) = event {
                    this.query = s.trim().to_lowercase();
                    if !this.editing() && (!this.query.is_empty() || this.selected.is_none()) {
                        this.selected = this.items().first().map(|v| v.id.clone());
                    }
                    cx.notify();
                }
            }),
            cx.observe_window_activation(window, |this, w, cx| {
                if w.is_window_active() && !this.editing() {
                    this.reload(cx)
                }
            }),
        ];
        // No Refresh button: an agent writes memories while the window is in front, so the file
        // is read again every few seconds (a small JSON read), never in the middle of an edit.
        cx.spawn_in(window, async move |this, cx| {
            loop {
                cx.background_executor().timer(MEMORY_POLL).await;
                let alive = this.update_in(cx, |this, window, cx| {
                    if window.is_window_active() && !this.editing() && this.menu.is_none() && this.confirm.is_none() {
                        this.reload_if_changed(cx);
                    }
                });
                if alive.is_err() {
                    break;
                }
            }
        })
        .detach();
        let mut this = Self {
            filter: Filter::All,
            by_name: false,
            personal: project.is_none(),
            project,
            book: Book::default(),
            tree: Tree::default(),
            search,
            query: String::new(),
            selected: None,
            draft: None,
            menu: None,
            confirm: None,
            _subscriptions: subs,
        };
        this.reload(cx);
        this
    }

    fn root(&self) -> Option<&Path> {
        if self.personal { None } else { self.project.as_deref() }
    }
    fn scope(&self) -> String {
        self.root().and_then(Path::file_name).map(|name| name.to_string_lossy().into_owned()).unwrap_or_else(|| "All projects".into())
    }
    /// `reload`, but only when the file holds something other than what is shown, so the poll
    /// redraws nothing while nothing changes.
    fn reload_if_changed(&mut self, cx: &mut Context<Self>) {
        if let Ok(book) = file(self.root()).and_then(|path| resources::read::<Book>(&path))
            && book != self.book
        {
            self.reload(cx);
        }
    }

    fn reload(&mut self, cx: &mut Context<Self>) {
        match file(self.root()).and_then(|path| resources::read::<Book>(&path)) {
            Ok(book) => {
                self.tree.folders = book.folders.clone();
                self.tree.error = None;
                self.book = book;
                self.match_selection();
            }
            Err(e) => self.tree.error = Some(e),
        }
        cx.notify();
    }
    fn replace(&mut self, next: Book) -> Result<(), String> {
        self.book.save(self.root(), &next)?;
        self.tree.folders = next.folders.clone();
        self.tree.error = None;
        self.book = next;
        if !self.editing() {
            self.match_selection();
        }
        Ok(())
    }
    fn commit(&mut self, next: Book, cx: &mut Context<Self>) -> bool {
        if let Err(e) = self.replace(next) {
            self.tree.error = Some(e);
            cx.notify();
            return false;
        }
        cx.notify();
        true
    }

    fn match_selection(&mut self) {
        let items = self.items();
        if !items.iter().any(|item| Some(&item.id) == self.selected.as_ref()) {
            self.selected = items.into_iter().next().map(|item| item.id);
        }
    }

    fn items(&self) -> Vec<Item> {
        let mut notes = self.book.ordered();
        if self.by_name {
            notes.sort_by_cached_key(|(_, n)| (!n.pinned, n.title.to_lowercase()));
        }
        notes
            .into_iter()
            .filter(|(_, n)| match self.filter {
                Filter::All => true,
                Filter::Pinned => n.pinned,
                Filter::Private => n.agents.is_empty(),
                Filter::Shared => !n.agents.is_empty(),
            })
            .filter(|(id, n)| {
                self.query.is_empty()
                    || [n.title.as_str(), n.body.as_str(), self.book.folders.location(id), &audience(&n.agents)]
                        .iter()
                        .any(|s| s.to_lowercase().contains(&self.query))
            })
            .map(|(id, n)| Item {
                id: id.clone(),
                title: n.title.clone(),
                icon: if n.pinned {
                    IconName::Pin
                } else if n.agents.is_empty() {
                    IconName::Lock
                } else {
                    IconName::Brain
                },
                hint: format!("{} · {}", n.title, audience(&n.agents)),
            })
            .collect()
    }

    fn edit(&mut self, id: Option<&str>, duplicate: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.start_edit(id, duplicate, None, window, cx);
    }

    fn start_edit(&mut self, id: Option<&str>, duplicate: bool, inline: Option<Entity<editor::MarkdownPreview>>, window: &mut Window, cx: &mut Context<Self>) {
        if self.editing() {
            return;
        }
        self.cancel_change(cx);
        let title = cx.new(|cx| TextInput::new(window, cx).placeholder("Title, e.g. Testing conventions"));
        let editing_body = inline.is_some();
        let body = inline.unwrap_or_else(|| {
            title.update(cx, |input, cx| input.focus(window, cx));
            resources::document(id.and_then(|id| self.book.notes.get(id)).map_or("", |n| n.body.as_str()), window, cx)
        });
        let mut agents = BTreeSet::new();
        if let Some(note) = id.and_then(|id| self.book.notes.get(id)) {
            if !duplicate {
                agents = note.agents.clone();
            }
            title.update(cx, |input, cx| input.set_text(if duplicate { format!("{} copy", note.title) } else { note.title.clone() }, cx));
        }
        self.draft = Some(Draft { inline: editing_body, id: id.filter(|_| !duplicate).map(str::to_owned), title, body, agents });
        cx.notify();
    }

    fn save(&mut self, cx: &mut Context<Self>) {
        let Some(draft) = &self.draft else { return };
        let title = draft.title.read(cx).text().trim().to_owned();
        let body = draft.body.update(cx, |view, cx| view.finish_edit(cx));
        if title.is_empty() || body.trim().is_empty() {
            self.tree.error = Some("Add a title and a memory before saving.".into());
            cx.notify();
            return;
        }
        if !draft.agents.is_empty() && body.len() + title.len() + 16 > super::PROMPT_BYTES {
            self.tree.error = Some("Shared memories must fit in 12 KiB. Shorten this note or keep it private.".into());
            cx.notify();
            return;
        }
        let id = draft.id.clone().unwrap_or_else(|| {
            let nanos = web_time::SystemTime::now().duration_since(web_time::UNIX_EPOCH).unwrap_or_default().as_nanos();
            format!("memory-{nanos:x}")
        });
        let mut next = self.book.clone();
        let note = next.notes.entry(id.clone()).or_default();
        note.title = title;
        note.body = body;
        note.agents = draft.agents.clone();
        note.updated = workspace::now_ms() as i64;
        if self.commit(next, cx) {
            self.draft = None;
            self.filter = Filter::All;
            self.search.update(cx, |s, cx| s.set_text("", cx));
            self.selected = Some(id);
        }
    }

    fn delete(&mut self, id: String, window: &mut Window, cx: &mut Context<Self>) {
        let Some(note) = self.book.notes.get(&id) else {
            return;
        };
        let weak = cx.weak_entity();
        let dialog = ui::AlertDialog::confirm(
            "Delete memory",
            format!("Delete “{}”? This removes the local note. Messages already sent keep their context.", note.title),
            ui::ConfirmOptions { confirm_label: "Delete".into(), cancel_label: "Cancel".into(), destructive: true },
            move |_, cx| {
                weak.update(cx, |this, cx| {
                    let mut next = this.book.clone();
                    next.notes.remove(&id);
                    next.folders.forget(&id);
                    this.commit(next, cx);
                })
                .ok();
            },
            cx,
        );
        let sub = cx.subscribe_in(&dialog, window, |this, _, _: &gpui::DismissEvent, _, cx| {
            this.confirm = None;
            cx.notify();
        });
        window.focus(&dialog.focus_handle(cx), cx);
        self.confirm = Some((dialog, sub));
        cx.notify();
    }

    fn choose_agents(&mut self, position: gpui::Point<gpui::Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        let Some(draft) = &self.draft else { return };
        let selected = draft.agents.clone();
        let weak = cx.weak_entity();
        let clear = weak.clone();
        let mut entries = vec![
            MenuItem::new("Private")
                .icon(IconName::Lock)
                .checked(selected.is_empty())
                .on_select(move |_, cx| {
                    clear
                        .update(cx, |this, cx| {
                            if let Some(d) = &mut this.draft {
                                d.agents.clear();
                                cx.notify()
                            }
                        })
                        .ok();
                })
                .into(),
            MenuEntry::Separator,
        ];
        let mut choices = crate::agent_registry::new_chat_agents(cx).into_iter().map(|(id, _)| agent_id(&id).to_owned()).collect::<BTreeSet<_>>();
        choices.insert(crate::codex::AGENT_ID.into());
        choices.extend(selected.clone());
        for id in choices {
            let weak = weak.clone();
            entries.push(
                MenuItem::new(agent_name(&id))
                    .checked(selected.contains(&id))
                    .on_select(move |_, cx| {
                        weak.update(cx, |this, cx| {
                            if let Some(draft) = &mut this.draft
                                && !draft.agents.remove(&id)
                            {
                                draft.agents.insert(id.clone());
                            }
                            cx.notify();
                        })
                        .ok();
                    })
                    .into(),
            )
        }
        self.menu = Some(OpenMenu::new("memory-agents", entries, position, gpui::Anchor::TopLeft, window, cx, |this: &mut Self, _| this.menu = None));
        cx.notify();
    }

    fn detail(&mut self, window: &mut Window, cx: &mut Context<Self>) -> (AnyElement, AnyElement) {
        if let Some(d) = &self.draft {
            if d.inline {
                return (self.form_header(d.title.read(cx).text().to_string(), cx), d.body.clone().into_any_element());
            }
            let header = self.form_header(if d.id.is_some() { "Edit memory" } else { "New memory" }, cx);
            let label = if d.agents.is_empty() {
                "Private · Only on this device"
            } else if self.book.paused {
                "Automatic inclusion paused"
            } else if self.personal {
                "Auto-include across projects"
            } else {
                "Auto-include in this project"
            };
            let control = div()
                .flex()
                .min_w_0()
                .items_center()
                .gap(metrics::space_md())
                .child(
                    Button::new("memory-share", audience(&d.agents))
                        .size(ButtonSize::Small)
                        .shrinkable()
                        .leading_icon(if d.agents.is_empty() { IconName::Lock } else { IconName::Brain })
                        .trailing_icon(IconName::ChevronDown)
                        .tooltip("Choose agents")
                        .on_click(cx.listener(|this, event: &ClickEvent, w, cx| this.choose_agents(event.position(), w, cx))),
                )
                .child(ui::Badge::new(self.scope()).truncate());
            return (header, resources::document_form(&d.title, label, control, &d.body, cx));
        }
        if let Some(id) = self.selected.as_ref()
            && let Some(note) = self.book.notes.get(id)
        {
            let folder = self.tree.folders.location(id);
            let location = if folder.is_empty() { self.scope() } else { format!("{} / {folder}", self.scope()) };
            let badge = if note.agents.is_empty() {
                "Private"
            } else if self.book.paused {
                "Paused"
            } else {
                "Auto-include"
            };
            let hint = format!("{} · {}\n{}", location, workspace::relative_time(note.updated as u64, workspace::now_ms()), audience(&note.agents));
            let header =
                self.detail_header(resources::Heading { id: id.clone(), title: note.title.clone(), copy_hint: "Copy title", badge, hint, editable: true }, cx);
            let (id, text) = (id.clone(), note.body.clone());
            return (header, self.inline_document(&id, &text, window, cx).into_any_element());
        }
        self.empty_page("Memory", IconName::Brain, "Save preferences and project decisions. Each memory starts private.", "Create memory", self.filtered(), cx)
    }
    fn filtered(&self) -> bool {
        self.filter != Filter::All || !self.query.is_empty()
    }
}

impl Render for MemoryView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let colors = cx.theme().colors.clone();
        let (header, body) = self.detail(window, cx);
        let tabs = ui::Tabs::new(
            "memory-scope",
            vec![
                ui::TabsTrigger::new("project", "Project").disabled(self.project.is_none() || self.editing()),
                ui::TabsTrigger::new("personal", "Personal").disabled(self.editing()),
            ],
            if self.personal { "personal" } else { "project" },
        )
        .on_change(cx.listener(|this, value: &gpui::SharedString, _, cx| {
            let personal = value.as_ref() == "personal";
            if this.personal == personal || this.editing() {
                return;
            }
            this.personal = personal;
            this.filter = Filter::All;
            this.book = Book::default();
            this.tree = Tree::default();
            this.selected = None;
            this.query.clear();
            this.search.update(cx, |s, cx| s.set_text("", cx));
            this.reload(cx);
        }));
        let empty = EmptyState::new("No memories yet").message(if self.personal {
            "Personal memories apply across projects."
        } else {
            "Project memories stay in this workspace."
        });
        let list = self.render_tree(self.items(), self.selected.as_deref(), self.filtered(), empty, window, cx);
        let sidebar = self.sidebar(&self.search, tabs, self.filter != Filter::All || self.by_name, "New memory", cx).child(list).child(
            resources::footer()
                .child(ui::Switch::new("memory-pause", self.book.paused).label("Pause auto-include").on_change({
                    let weak = cx.weak_entity();
                    move |paused, _, cx| {
                        weak.update(cx, |this, cx| {
                            let mut next = this.book.clone();
                            next.paused = paused;
                            this.commit(next, cx);
                        })
                        .ok();
                    }
                }))
                .child(div().flex_1().px(metrics::space_sm()).text_size(typography::text_sm()).text_color(colors.muted_foreground).child(if self.book.paused {
                    "Auto-include paused"
                } else {
                    "Pause auto-include"
                }))

        );
        let detail = body;
        resources::Layout { id: "memory", search: &self.search, sidebar, header, detail, menu: self.menu.as_ref(), confirm: self.confirm.as_ref() }.render(cx)
    }
}
