//! The skills library (centre view kind `skills`): every skill with where it comes from, search,
//! and an editor for saved skills. "Use" asks the workbench to attach the skill to the active
//! session (`SkillsEvent::Use`, handled with `SessionView::attach_skill`).

use std::sync::Arc;

use gpui::{
    AnyElement, App, AppContext as _, Context, Entity, EventEmitter, FocusHandle, Focusable, IntoElement, ParentElement, Render, Styled, Subscription, Task,
    Window, div,
};

use ui::{Button, ButtonSize, ButtonVariant, EmptyState, IconName, TextInput, TextInputEvent};

use super::{SettingSkill, Skill, SkillRoots, SkillSource};
use crate::resources::{self, Folders, Item, Library, Tree};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SkillSort {
    Name,
    Source,
}

impl SkillSort {
    fn label(self) -> &'static str {
        match self {
            SkillSort::Name => "Name",
            SkillSort::Source => "Source",
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum SkillsEvent {
    /// Attach this skill to the active session's next prompt.
    Use(Skill),
}

struct Editor {
    inline: bool,
    /// The saved skill being changed; `None` for a new one.
    id: Option<String>,
    title: Entity<TextInput>,
    description: Entity<TextInput>,
    content: Entity<editor::MarkdownPreview>,
}

pub struct SkillsView {
    tree: Tree,
    roots: SkillRoots,
    skills: Option<Arc<Vec<Skill>>>,
    search: Entity<TextInput>,
    query: String,
    selected: Option<String>,
    editor: Option<Editor>,
    loading: Option<Task<()>>,
    sort: SkillSort,
    /// Only skills from this source, when one is picked.
    source: Option<&'static str>,
    /// A skill whose editor opens once the library has loaded (a skill's "Edit…").
    pending_edit: Option<String>,
    /// The skill in front shown in the workbench's own editor, made when the choice changes.
    preview: Option<(String, Entity<editor::Editor>)>,
    /// The sort or filter menu, while one is open.
    menu: Option<ui::OpenMenu>,
    /// The "delete this" dialog, while it is up.
    confirm: Option<(Entity<ui::AlertDialog>, Subscription)>,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<SkillsEvent> for SkillsView {}

impl Focusable for SkillsView {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.search.focus_handle(cx)
    }
}

impl SkillsView {
    /// The library for `project` (its `.athas/skills/`), or skills of no project.
    pub fn new(project: Option<std::path::PathBuf>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        Self::with_roots(SkillRoots::new(project), window, cx)
    }

    pub fn with_roots(roots: SkillRoots, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let search = resources::search("Search skills", window, cx);
        let mut subscriptions = vec![cx.subscribe(&search, |this, _, event: &TextInputEvent, cx| {
            if let TextInputEvent::Changed(query) = event {
                this.query = query.to_string();
                if !this.editing() {
                    this.match_selection();
                }
                cx.notify();
            }
        })];
        if cx.try_global::<settings::SettingsStore>().is_some() {
            subscriptions.push(cx.observe_global::<settings::SettingsStore>(|this, cx| this.reload(cx)));
        }
        if cx.try_global::<extensions::Extensions>().is_some() {
            subscriptions.push(cx.observe_global::<extensions::Extensions>(|this, cx| this.reload(cx)));
        }
        subscriptions.push(cx.observe_window_activation(window, |this, window, cx| {
            if window.is_window_active() {
                this.reload(cx);
            }
        }));
        let mut this = Self {
            tree: Tree::default(),
            roots,
            skills: None,
            search,
            query: String::new(),
            selected: None,
            editor: None,
            loading: None,
            sort: SkillSort::Name,
            source: None,
            pending_edit: None,
            preview: None,
            menu: None,
            confirm: None,
            _subscriptions: subscriptions,
        };
        this.reload(cx);
        this
    }

    fn browse(cx: &mut App) {
        settings::update(cx, |settings| settings.extensions_active_tab = extensions::ExtensionKind::Skill.id().to_string());
        workbench_api::open_resource(cx, "extensions", "", "Integrations");
    }

    fn reload(&mut self, cx: &mut Context<Self>) {
        if let Ok(folders) = resources::data_path("skill-folders.json").and_then(|path| resources::read(&path)) {
            self.tree.folders = folders;
        }
        let settings = cx.try_global::<settings::SettingsStore>().map(|_| settings::get(cx).ai_skills.clone()).unwrap_or_default();
        let extension_skills = super::extension_skills(cx);
        let roots = self.roots.clone();
        self.loading = Some(cx.spawn(async move |this, cx| {
            let skills = cx.background_spawn(async move { super::load(&settings, &roots, &extension_skills) }).await;
            this.update(cx, |this, cx| {
                if this.selected.as_ref().is_none_or(|id| !skills.iter().any(|skill| &skill.id == id)) {
                    this.selected = skills.first().map(|skill| skill.id.clone());
                }
                if this.selected_skill().as_ref() != skills.iter().find(|skill| Some(&skill.id) == this.selected.as_ref()) {
                    this.preview = None;
                }
                this.skills = Some(Arc::new(skills));
                if !this.editing() {
                    this.match_selection();
                }
                this.loading = None;
                cx.notify();
            })
            .ok();
        }));
    }

    /// The sources the Filter menu offers, with how many skills each has.
    fn sources(&self) -> Vec<(&'static str, usize)> {
        let mut counts: Vec<(&'static str, usize)> = Vec::new();
        for skill in self.skills.iter().flat_map(|skills| skills.iter()) {
            let label = skill.source.label();
            match counts.iter_mut().find(|(name, _)| *name == label) {
                Some((_, count)) => *count += 1,
                None => counts.push((label, 1)),
            }
        }
        counts
    }

    fn order(&self, skills: &mut [Skill]) {
        match self.sort {
            SkillSort::Name => skills.sort_by(|a, b| a.title.to_lowercase().cmp(&b.title.to_lowercase())),
            SkillSort::Source => {
                skills.sort_by(|a, b| a.source.label().cmp(b.source.label()).then_with(|| a.title.to_lowercase().cmp(&b.title.to_lowercase())))
            }
        }
    }

    fn match_selection(&mut self) {
        let matches = self.visible();
        if !matches.iter().any(|skill| Some(&skill.id) == self.selected.as_ref()) {
            self.selected = matches.first().map(|skill| skill.id.clone());
        }
    }

    fn visible(&self) -> Vec<Skill> {
        let Some(skills) = &self.skills else { return Vec::new() };
        let mut skills: Vec<Skill> = match self.source {
            Some("Personal") => skills.iter().filter(|s| matches!(s.source, SkillSource::Settings | SkillSource::User(_))).cloned().collect(),
            Some(source) => skills.iter().filter(|skill| skill.source.label() == source).cloned().collect(),
            None => skills.to_vec(),
        };
        let query = self.query.trim();
        if query.is_empty() {
            self.order(&mut skills);
            return skills;
        }
        let mut matched = crate::mentions::rank(query, skills.iter().map(|skill| (skill.title.as_str(), skill.clone())), skills.len());
        let query = query.to_lowercase();
        for skill in skills {
            if !matched.iter().any(|s| s.id == skill.id)
                && [skill.description.as_str(), skill.content.as_str(), self.tree.folders.location(&skill.id)].iter().any(|s| s.to_lowercase().contains(&query))
            {
                matched.push(skill);
            }
        }
        matched
    }

    fn selected_skill(&self) -> Option<Skill> {
        let id = self.selected.as_ref()?;
        self.skills.as_ref()?.iter().find(|skill| &skill.id == id).cloned()
    }

    /// Selects the skill `id` and opens its editor, once the library has it
    /// (`workbench_api::open_skill`).
    pub fn edit_skill(&mut self, id: String, cx: &mut Context<Self>) {
        self.selected = Some(id.clone());
        self.pending_edit = Some(id);
        cx.notify();
    }

    /// Opens the editor on a saved skill, or on a new one.
    pub fn edit(&mut self, skill: Option<&Skill>, window: &mut Window, cx: &mut Context<Self>) {
        self.start_edit(skill, None, window, cx);
    }

    fn start_edit(&mut self, skill: Option<&Skill>, inline: Option<Entity<editor::MarkdownPreview>>, window: &mut Window, cx: &mut Context<Self>) {
        let title = cx.new(|cx| TextInput::new(window, cx).placeholder("Title, like Write release notes"));
        let description = cx.new(|cx| TextInput::new(window, cx).placeholder("What it does (optional)"));
        if self.editor.is_some() {
            return;
        }
        self.cancel_change(cx);
        let editing_body = inline.is_some();
        let content = inline.unwrap_or_else(|| {
            title.update(cx, |input, cx| input.focus(window, cx));
            resources::document(skill.map_or("", |s| s.content.as_str()), window, cx)
        });
        if let Some(skill) = skill {
            title.update(cx, |input, cx| input.set_text(skill.title.clone(), cx));
            description.update(cx, |input, cx| input.set_text(skill.description.clone(), cx));
        }
        self.editor = Some(Editor {
            inline: editing_body,
            id: skill.filter(|skill| skill.source == SkillSource::Settings).map(|skill| skill.id.clone()),
            title,
            description,
            content,
        });
        cx.notify();
    }

    fn save(&mut self, cx: &mut Context<Self>) {
        let Some(editor) = &mut self.editor else { return };
        let title = editor.title.read(cx).text().trim().to_string();
        let description = editor.description.read(cx).text().trim().to_string();
        let content = editor.content.update(cx, |view, cx| view.finish_edit(cx));
        if title.is_empty() || content.trim().is_empty() {
            self.tree.error = Some("A skill needs a title and instructions".into());
            cx.notify();
            return;
        }
        if cx.try_global::<settings::SettingsStore>().is_none() {
            return;
        }
        let values = settings::get(cx).ai_skills.clone();
        let existing = editor.id.as_ref().and_then(|id| super::setting_skills(&values).into_iter().find(|skill| &skill.id == id));
        let id = editor.id.clone().unwrap_or_else(super::new_id);
        let mut skill = existing.unwrap_or_else(|| SettingSkill { id: id.clone(), ..Default::default() });
        skill.title = title;
        skill.description = (!description.is_empty()).then_some(description);
        skill.content = content;
        if !skill.other.contains_key("source") {
            skill.other.insert("source".into(), "local".into());
        }
        let updated = super::upsert_setting(&values, skill);
        settings::update(cx, |settings| settings.ai_skills = updated);
        self.editor = None;
        self.tree.error = None;
        self.selected = Some(id);
        self.query.clear();
        self.source = None;
        self.search.update(cx, |input, cx| input.set_text("", cx));
        self.reload(cx);
    }

    fn deploy_filter_menu(&mut self, position: gpui::Point<gpui::Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        let weak = cx.weak_entity();
        let mut entries: Vec<ui::MenuEntry> = Vec::new();
        let sources = self.sources();
        entries.push(
            ui::MenuItem::new("Refresh skills")
                .icon(IconName::ArrowClockwise)
                .on_select({
                    let weak = weak.clone();
                    move |_, cx| {
                        weak.update(cx, |this, cx| this.reload(cx)).ok();
                    }
                })
                .into(),
        );
        if !sources.is_empty() {
            entries.push(ui::MenuEntry::Separator);
            let any = weak.clone();
            entries.push(
                ui::MenuItem::new("Any source")
                    .checked(self.source.is_none())
                    .on_select(move |_, cx| {
                        any.update(cx, |this, cx| {
                            this.source = None;
                            this.match_selection();
                            cx.notify();
                        })
                        .ok();
                    })
                    .into(),
            );
            for (source, count) in sources {
                let weak = weak.clone();
                entries.push(
                    ui::MenuItem::new(format!("{source} ({count})"))
                        .checked(self.source == Some(source))
                        .on_select(move |_, cx| {
                            weak.update(cx, |this, cx| {
                                this.source = Some(source);
                                this.match_selection();
                                cx.notify();
                            })
                            .ok();
                        })
                        .into(),
                );
            }
            entries.push(ui::MenuEntry::Separator);
        }
        for sort in [SkillSort::Name, SkillSort::Source] {
            let weak = weak.clone();
            entries.push(
                ui::MenuItem::new(format!("Sort by {}", sort.label().to_lowercase()))
                    .checked(self.sort == sort)
                    .on_select(move |_, cx| {
                        weak.update(cx, |this, cx| {
                            this.sort = sort;
                            cx.notify();
                        })
                        .ok();
                    })
                    .into(),
            );
        }
        self.menu = Some(ui::OpenMenu::new("skills-filter", entries, position, gpui::Anchor::TopRight, window, cx, |this: &mut Self, _| this.menu = None));
        cx.notify();
    }

    fn render_list(&self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let filter = self.source.is_some() || !self.query.trim().is_empty();
        let items = self
            .visible()
            .into_iter()
            .map(|skill| Item { hint: format!("{} · {}", skill.source.label(), skill.title), id: skill.id, title: skill.title, icon: IconName::BookOpen })
            .collect();

        self.render_tree(items, self.selected.as_deref(), filter, EmptyState::new("No skills yet").message("Add a skill or browse integrations."), window, cx)
    }

    fn render_editor(&self, editor: &Editor, cx: &mut Context<Self>) -> AnyElement {
        if editor.inline {
            return editor.content.clone().into_any_element();
        }
        let description = div().flex_1().min_w_0().child(editor.description.clone());
        resources::document_form(&editor.title, "Description", description, &editor.content, cx)
    }

    fn preview_for(&mut self, skill: &Skill, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        if skill.source == SkillSource::Settings {
            return self.inline_document(&skill.id, &skill.content, window, cx).into_any_element();
        }
        if self.preview.as_ref().is_none_or(|(id, _)| id != &skill.id) {
            let path = match skill.source.file() {
                Some(file) => file.to_path_buf(),
                None => editor::register_snapshot(
                    &format!("skill-{}", skill.id),
                    &format!("{}.md", skill.command()),
                    std::path::Path::new("SKILL.md"),
                    skill.content.clone(),
                ),
            };
            let view = cx.new(|cx| {
                let mut editor = editor::Editor::open(path, window, cx);
                editor.show_markdown_rendered(cx);
                editor
            });
            self.preview = Some((skill.id.clone(), view));
        }
        match &self.preview {
            Some((_, view)) => view.clone().into_any_element(),
            None => div().into_any_element(),
        }
    }

    /// A skill's other actions: find its file, copy its path, take it away. A skill saved in
    /// settings is deleted from them; one in a folder is its file, and deleting it deletes that.
    fn deploy_skill_menu(&mut self, skill: &Skill, position: gpui::Point<gpui::Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        let weak = cx.weak_entity();
        let mut entries: Vec<ui::MenuEntry> = Vec::new();
        entries.push(self.move_menu(&skill.id, cx));
        if let Some(file) = skill.source.file() {
            let (reveal, copy) = (file.to_path_buf(), file.display().to_string());
            entries.push(ui::MenuItem::new("Reveal in Finder").icon(IconName::FolderOpen).on_select(move |_, cx| cx.reveal_path(&reveal)).into());
            entries.push(
                ui::MenuItem::new("Copy path")
                    .icon(IconName::Copy)
                    .on_select(move |_, cx| cx.write_to_clipboard(gpui::ClipboardItem::new_string(copy.clone())))
                    .into(),
            );
        }
        if matches!(skill.source, SkillSource::Extension(_)) {
            entries.push(ui::MenuItem::new("Manage in Integrations").icon(IconName::PuzzlePiece).on_select(|_, cx| Self::browse(cx)).into());
        } else {
            if !entries.is_empty() {
                entries.push(ui::MenuEntry::Separator);
            }
            let skill = skill.clone();
            entries.push(
                ui::MenuItem::new("Delete…")
                    .icon(IconName::Trash)
                    .destructive()
                    .on_select(move |window, cx| {
                        let skill = skill.clone();
                        weak.update(cx, |this, cx| this.confirm_delete(&skill, window, cx)).ok();
                    })
                    .into(),
            );
        }
        if entries.is_empty() {
            return;
        }
        self.menu = Some(ui::OpenMenu::new("skill-actions", entries, position, gpui::Anchor::TopRight, window, cx, |this: &mut Self, _| this.menu = None));
        cx.notify();
    }

    fn confirm_delete(&mut self, skill: &Skill, window: &mut Window, cx: &mut Context<Self>) {
        let weak = cx.weak_entity();
        let (title, skill) = (skill.title.clone(), skill.clone());
        let message = match skill.source.file() {
            Some(file) => format!("Delete \u{201c}{title}\u{201d}? {} is removed from disk. This cannot be undone.", file.display()),
            None => format!("Delete \u{201c}{title}\u{201d} from your saved skills? This cannot be undone."),
        };
        let dialog = ui::AlertDialog::confirm(
            "Delete skill",
            message,
            ui::ConfirmOptions { confirm_label: "Delete".into(), cancel_label: "Cancel".into(), destructive: true },
            move |_, cx| {
                weak.update(cx, |this, cx| this.delete_skill(&skill, cx)).ok();
            },
            cx,
        );
        let subscription = cx.subscribe_in(&dialog, window, |this, _, _: &gpui::DismissEvent, _, cx| {
            this.confirm = None;
            cx.notify();
        });
        window.focus(&dialog.focus_handle(cx), cx);
        self.confirm = Some((dialog, subscription));
        cx.notify();
    }

    fn delete_skill(&mut self, skill: &Skill, cx: &mut Context<Self>) {
        self.tree.error = None;
        match skill.source.file() {
            Some(file) => {
                if let Err(error) = std::fs::remove_file(file) {
                    self.tree.error = Some(format!("Could not delete {}: {error}", file.display()));
                    cx.notify();
                    return;
                }
            }
            None => {
                if cx.try_global::<settings::SettingsStore>().is_none() {
                    return;
                }
                let updated = super::remove_setting(&settings::get(cx).ai_skills, &skill.id);
                settings::update(cx, |settings| settings.ai_skills = updated);
            }
        }
        let mut folders = self.tree.folders.clone();
        if !folders.location(&skill.id).is_empty() {
            folders.forget(&skill.id);
            self.tree.error = self.persist(folders).err();
        }
        self.selected = None;
        self.reload(cx);
    }

    fn render_detail_header(&self, skill: &Skill, cx: &mut Context<Self>) -> AnyElement {
        let origin = match &skill.source {
            SkillSource::Settings => "Saved in settings".to_string(),
            SkillSource::Project(path) | SkillSource::User(path) => path.display().to_string(),
            SkillSource::Extension(id) => format!("From the {id} extension"),
        };
        let command = format!("/{}", skill.command());
        let hint = if skill.description.is_empty() { origin } else { format!("{}\n{}", skill.description, origin) };
        self.detail_header(
            resources::Heading {
                id: skill.id.clone(),
                title: command,
                copy_hint: "Copy slash command",
                badge: skill.source.label(),
                hint,
                editable: skill.source == SkillSource::Settings,
            },
            cx,
        )
    }
}

impl Render for SkillsView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.skills.is_some()
            && let Some(id) = self.pending_edit.take()
            && let Some(skill) = self.skills.as_ref().and_then(|skills| skills.iter().find(|skill| skill.id == id).cloned())
        {
            self.edit(Some(&skill), window, cx);
        }
        let (header, detail) = match (&self.editor, self.selected_skill()) {
            (Some(editor), Some(skill)) if editor.inline => (self.form_header(format!("/{}", skill.command()), cx), editor.content.clone().into_any_element()),
            (Some(editor), _) => (self.form_header(if editor.id.is_some() { "Edit skill" } else { "New skill" }, cx), self.render_editor(editor, cx)),
            (None, Some(skill)) => (self.render_detail_header(&skill, cx), self.preview_for(&skill, window, cx)),
            (None, None) => {
                self.preview = None;
                self.empty_page(
                    "Skills",
                    IconName::BookOpen,
                    "Save reusable instructions or browse integrations.",
                    "Create skill",
                    self.source.is_some() || !self.query.trim().is_empty(),
                    cx,
                )
            }
        };
        let scope = match self.source {
            Some("Project") => "project",
            Some("Personal" | "User" | "Saved") => "personal",
            _ => "all",
        };
        let tabs = ui::Tabs::new(
            "skills-scope",
            vec![
                ui::TabsTrigger::new("all", "All").disabled(self.editing()),
                ui::TabsTrigger::new("project", "Project").disabled(self.roots.project.is_none() || self.editing()),
                ui::TabsTrigger::new("personal", "Personal").disabled(self.editing()),
            ],
            scope,
        )
        .on_change(cx.listener(|this, value: &gpui::SharedString, _, cx| {
            if this.editing() {
                return;
            }
            this.source = match value.as_ref() {
                "personal" => Some("Personal"),
                "project" => Some("Project"),
                _ => None,
            };
            this.query.clear();
            this.search.update(cx, |input, cx| input.set_text("", cx));
            this.match_selection();
            cx.notify();
        }));
        let filtered = !matches!(self.source, None | Some("Personal" | "Project")) || self.sort != SkillSort::Name;
        let sidebar = self.sidebar(&self.search, tabs, filtered, "New skill", cx).child(self.render_list(window, cx)).child(
            resources::footer().child(
                div().flex_1().flex().justify_center().child(
                    Button::new("browse-skills", "Browse Integrations")
                        .variant(ButtonVariant::Ghost)
                        .size(ButtonSize::Small)
                        .trailing_icon(IconName::ArrowRight)
                        .on_click(|_, _, cx| Self::browse(cx)),
                ),
            ),
        );
        resources::Layout { id: "skills", search: &self.search, sidebar, header, detail, menu: self.menu.as_ref(), confirm: self.confirm.as_ref() }.render(cx)
    }
}

impl Library for SkillsView {
    fn reset_filters(&mut self, cx: &mut Context<Self>) {
        self.source = None;
        self.query.clear();
        self.search.update(cx, |input, cx| input.set_text("", cx));
        self.match_selection();
        cx.notify();
    }
    fn cancel_document(&mut self, cx: &mut Context<Self>) {
        self.editor = None;
        self.tree.error = None;
        cx.notify();
    }
    fn open_form(&mut self, existing: bool, window: &mut Window, cx: &mut Context<Self>) {
        let skill = self.selected_skill().filter(|_| existing);
        self.edit(skill.as_ref(), window, cx);
    }
    fn use_selected(&self, cx: &mut Context<Self>) {
        if let Some(skill) = self.selected_skill() {
            cx.emit(SkillsEvent::Use(skill));
        }
    }
    fn filters(&mut self, position: gpui::Point<gpui::Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        self.deploy_filter_menu(position, window, cx)
    }
    fn save_document(&mut self, cx: &mut Context<Self>) {
        self.save(cx)
    }
    fn edit_inline(&mut self, view: Entity<editor::MarkdownPreview>, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(skill) = self.selected_skill().filter(|s| s.source == SkillSource::Settings) {
            self.start_edit(Some(&skill), Some(view), window, cx);
        }
    }
    fn tree(&self) -> &Tree {
        &self.tree
    }
    fn tree_mut(&mut self) -> &mut Tree {
        &mut self.tree
    }
    fn editing(&self) -> bool {
        self.editor.is_some()
    }
    fn persist(&mut self, folders: Folders) -> Result<(), String> {
        resources::write(&resources::data_path("skill-folders.json")?, &self.tree.folders, &folders)?;
        self.tree.folders = folders;
        Ok(())
    }
    fn select(&mut self, id: &str, _: &mut Window, cx: &mut Context<Self>) {
        if self.editing() {
            self.tree.error = Some("Save or cancel your edits first.".into());
        } else {
            self.selected = Some(id.to_owned());
        }
        cx.notify();
    }
    fn menu(&mut self, id: &str, position: gpui::Point<gpui::Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        if self.editor.is_none()
            && let Some(skill) = self.skills.iter().flat_map(|s| s.iter()).find(|s| s.id == id).cloned()
        {
            self.deploy_skill_menu(&skill, position, window, cx);
        }
    }
}
