//! The skills library (centre view kind `skills`): every skill with where it comes from, search,
//! and an editor for saved skills. "Use" asks the workbench to attach the skill to the active
//! session (`SkillsEvent::Use`, handled with `SessionView::attach_skill`).

use ui::WithScrollbar as _;
use std::sync::Arc;

use ui::scale::px;
use gpui::{
    AnyElement, App, AppContext as _, ClickEvent, Context, Entity, EventEmitter, FocusHandle, Focusable, IntoElement, ParentElement, Render,
    Styled, Subscription, Task, Window, div, prelude::*,
};
use theme::ActiveTheme;
use ui::{Button, ButtonSize, ButtonVariant, EmptyState, IconName, InputAppearance, TextInput, TextInputEvent, metrics, typography};

use super::{SettingSkill, Skill, SkillRoots, SkillSource};
use crate::composer::{Composer, ComposerEvent};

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

gpui::actions!(ai, [FocusSkillSearch]);

const KEY_CONTEXT: &str = "Skills";

/// Binds the key the search field advertises (⌘F / Ctrl+F).
pub(crate) fn bind_keys(cx: &mut App) {
    cx.bind_keys([
        gpui::KeyBinding::new("cmd-f", FocusSkillSearch, Some(KEY_CONTEXT)),
        gpui::KeyBinding::new("ctrl-f", FocusSkillSearch, Some(KEY_CONTEXT)),
    ]);
}

#[derive(Clone, Debug, PartialEq)]
pub enum SkillsEvent {
    /// Attach this skill to the active session's next prompt.
    Use(Skill),
}

struct Editor {
    /// The saved skill being changed; `None` for a new one.
    id: Option<String>,
    title: Entity<TextInput>,
    description: Entity<TextInput>,
    content: Entity<Composer>,
    error: Option<String>,
    _subscription: Subscription,
}

pub struct SkillsView {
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
    delete_error: Option<String>,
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
        let search = cx.new(|cx| TextInput::new(window, cx).placeholder("Search").appearance(InputAppearance::Search).leading_icon(IconName::Search).shortcut("⌘F"));
        let mut subscriptions = vec![cx.subscribe(&search, |this, _, event: &TextInputEvent, cx| {
            if let TextInputEvent::Changed(query) = event {
                this.query = query.to_string();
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
            roots,
            skills: None,
            search,
            query: String::new(),
            selected: None,
            editor: None,
            loading: None,
            sort: SkillSort::Name,
            source: None,
            delete_error: None,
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
            SkillSort::Source => skills.sort_by(|a, b| a.source.label().cmp(b.source.label()).then_with(|| a.title.to_lowercase().cmp(&b.title.to_lowercase()))),
        }
    }

    fn visible(&self) -> Vec<Skill> {
        let Some(skills) = &self.skills else { return Vec::new() };
        let mut skills: Vec<Skill> = match self.source {
            Some(source) => skills.iter().filter(|skill| skill.source.label() == source).cloned().collect(),
            None => skills.to_vec(),
        };
        let query = self.query.trim();
        if query.is_empty() {
            self.order(&mut skills);
            return skills;
        }
        crate::mentions::rank(query, skills.iter().map(|skill| (skill.title.as_str(), skill.clone())), skills.len())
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
        let title = cx.new(|cx| TextInput::new(window, cx).placeholder("Title, like Write release notes"));
        let description = cx.new(|cx| TextInput::new(window, cx).placeholder("What it does (optional)"));
        let content = cx.new(Composer::new);
        content.update(cx, |content, cx| content.set_placeholder("Instructions for the agent… (Shift-Enter for a new line)", cx));
        if let Some(skill) = skill {
            title.update(cx, |input, cx| input.set_text(skill.title.clone(), cx));
            description.update(cx, |input, cx| input.set_text(skill.description.clone(), cx));
            content.update(cx, |input, cx| input.set_text(skill.content.clone(), cx));
        }
        let subscription = cx.subscribe(&content, |this, _, event: &ComposerEvent, cx| {
            if matches!(event, ComposerEvent::Submit | ComposerEvent::SubmitNow) {
                this.save(cx);
            }
        });
        title.update(cx, |input, cx| input.focus(window, cx));
        self.editor = Some(Editor {
            id: skill.filter(|skill| skill.source == SkillSource::Settings).map(|skill| skill.id.clone()),
            title,
            description,
            content,
            error: None,
            _subscription: subscription,
        });
        cx.notify();
    }

    fn save(&mut self, cx: &mut Context<Self>) {
        let Some(editor) = &mut self.editor else { return };
        let title = editor.title.read(cx).text().trim().to_string();
        let description = editor.description.read(cx).text().trim().to_string();
        let content = editor.content.read(cx).text().trim().to_string();
        if title.is_empty() || content.is_empty() {
            editor.error = Some("A skill needs a title and instructions".into());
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
        self.selected = Some(id);
        self.reload(cx);
    }

    fn deploy_filter_menu(&mut self, position: gpui::Point<gpui::Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        let weak = cx.weak_entity();
        let mut entries: Vec<ui::MenuEntry> = Vec::new();
        let sources = self.sources();
        entries.push(ui::MenuItem::new("Refresh skills")
            .icon(IconName::ArrowClockwise)
            .on_select({
                let weak = weak.clone();
                move |_, cx| { weak.update(cx, |this, cx| this.reload(cx)).ok(); }
            })
            .into());
        if !sources.is_empty() {
            entries.push(ui::MenuEntry::Separator);
            let any = weak.clone();
            entries.push(
                ui::MenuItem::new("Any source")
                    .checked(self.source.is_none())
                    .on_select(move |_, cx| {
                        any.update(cx, |this, cx| {
                            this.source = None;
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

    /// An installed skill's row, drawn by the shared sidebar row so it sits and highlights
    /// exactly like a file in the tree, a session, or a pull request.
    fn skill_rows(&self, skills: Vec<Skill>, cx: &mut Context<Self>) -> Vec<AnyElement> {
        skills
            .into_iter()
            .enumerate()
            .map(|(index, skill)| {
                let (id, menu_skill) = (skill.id.clone(), skill.clone());
                ui::SidebarListItem::new(("skill-row", index), skill.title.clone())
                    .active(self.selected.as_deref() == Some(skill.id.as_str()))
                    .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                        this.selected = Some(id.clone());
                        this.editor = None;
                        cx.notify();
                    }))
                    .on_secondary_mouse_down(cx.listener(move |this, event: &gpui::MouseDownEvent, window, cx| {
                        cx.stop_propagation();
                        this.deploy_skill_menu(&menu_skill, event.position, window, cx);
                    }))
                    .into_any_element()
            })
            .collect()
    }

    fn render_list(&self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let skills = self.visible();
        if self.skills.is_some() && skills.is_empty() {
            let message = if self.query.trim().is_empty() {
                "Add a skill, or put SKILL.md files in .athas/skills or ~/.claude/skills."
            } else {
                "No skill matches that."
            };
            return div().flex_1().p(metrics::space_xl()).child(EmptyState::new("No skills").message(message).icon(IconName::BookOpen)).into_any_element();
        }
        let rows = self.skill_rows(skills, cx);
        div().id("skill-list").flex_1().min_h_0().overflow_y_scroll().scrollbar_on(ui::Plane::Page, window, cx).px(metrics::space()).flex().flex_col().gap(metrics::space_xs()).children(rows).into_any_element()
    }

    fn render_editor(&self, editor: &Editor, cx: &mut Context<Self>) -> AnyElement {
        let colors = cx.theme().colors.clone();
        let label = |text: &'static str| div().text_size(typography::text_caption()).text_color(colors.muted_foreground).child(text);
        div()
            .flex()
            .flex_col()
            .gap(metrics::space_lg())
            .child(div().flex().flex_col().gap(metrics::space_sm()).child(label("Title")).child(editor.title.clone()))
            .child(div().flex().flex_col().gap(metrics::space_sm()).child(label("Description")).child(editor.description.clone()))
            .child(
                div().flex().flex_col().gap(metrics::space_sm()).child(label("Instructions")).child(
                    div()
                        .min_h(px(160.))
                        .p(px(8.))
                        .rounded(metrics::radius_lg())
                        .border_1()
                        .border_color(colors.border)
                        .bg(colors.field)
                        .child(editor.content.clone()),
                ),
            )
            .when_some(editor.error.clone(), |this, error| this.child(div().text_size(typography::text_sm()).text_color(colors.destructive).child(error)))
            .into_any_element()
    }

    fn render_form_header(&self, editor: &Editor, cx: &mut Context<Self>) -> AnyElement {
        ui::pane_header(cx)
            .child(ui::PaneTitle::new(if editor.id.is_some() { "Edit skill" } else { "New skill" }))
            .child(
                ui::pane_actions()
                    .child(Button::new("skill-cancel", "Cancel").variant(ButtonVariant::Ghost).size(ButtonSize::Small).on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                        this.editor = None;
                        cx.notify();
                    })))
                    .child(Button::new("skill-save", "Save").variant(ButtonVariant::Accent).size(ButtonSize::Small).on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.save(cx)))),
            )
            .into_any_element()
    }

    /// The chosen skill in the workbench's editor. A skill that lives in a file opens that file;
    /// one saved in settings opens as a read-only snapshot, which is what it is.
    fn preview_for(&mut self, skill: &Skill, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        if self.preview.as_ref().is_none_or(|(id, _)| id != &skill.id) {
            let path = match skill.source.file() {
                Some(file) => file.to_path_buf(),
                None => editor::register_snapshot(&format!("skill-{}", skill.id), &format!("{}.md", skill.command()), std::path::Path::new("SKILL.md"), skill.content.clone()),
            };
            let view = cx.new(|cx| {
                let mut editor = editor::Editor::open(path, window, cx);
                // A skill is read, not written: it shows as the document whatever the editor's
                // markdown setting is.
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
        if let Some(file) = skill.source.file() {
            let (reveal, copy) = (file.to_path_buf(), file.display().to_string());
            entries.push(
                ui::MenuItem::new("Reveal in Finder")
                    .icon(IconName::FolderOpen)
                    .on_select(move |_, cx| cx.reveal_path(&reveal))
                    .into(),
            );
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
        self.delete_error = None;
        match skill.source.file() {
            Some(file) => {
                if let Err(error) = std::fs::remove_file(file) {
                    self.delete_error = Some(format!("Could not delete {}: {error}", file.display()));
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
        self.selected = None;
        self.reload(cx);
    }

    fn render_detail_header(&self, skill: &Skill, cx: &mut Context<Self>) -> AnyElement {
        let editable = skill.source == SkillSource::Settings;
        let (use_skill, edit_skill, more_skill) = (skill.clone(), skill.clone(), skill.clone());
        let origin = match &skill.source {
            SkillSource::Settings => "Saved in settings".to_string(),
            SkillSource::Project(path) | SkillSource::User(path) => path.display().to_string(),
            SkillSource::Extension(id) => format!("From the {id} extension"),
        };
        let command = format!("/{}", skill.command());
        let hint = if skill.description.is_empty() {
            origin
        } else {
            format!("{}\n{}", skill.description, origin)
        };
        ui::pane_header(cx)
            .child(
                Button::new("skill-command", command.clone())
                    .variant(ButtonVariant::Ghost)
                    .size(ButtonSize::Small)
                    .shrinkable()
                    .tooltip("Copy slash command")
                    .on_click(move |_, _, cx| cx.write_to_clipboard(gpui::ClipboardItem::new_string(command.clone()))),
            )
            .child(
                div().id("skill-origin").flex_none()
                    .child(ui::Badge::new(skill.source.label()))
                    .tooltip(ui::Tooltip::text(hint)),
            )
            .child(
                ui::pane_actions()
                    .when(editable, |this| {
                        this.child(Button::new("skill-edit", "Edit").variant(ButtonVariant::Default).size(ButtonSize::Small).leading_icon(IconName::Pencil).on_click(
                            cx.listener(move |this, _: &ClickEvent, window, cx| this.edit(Some(&edit_skill), window, cx)),
                        ))
                    })
                    .child(Button::new("skill-use", "Use in session").variant(ButtonVariant::Accent).size(ButtonSize::Small).on_click(cx.listener(
                        move |_, _: &ClickEvent, _, cx| cx.emit(SkillsEvent::Use(use_skill.clone())),
                    )))
                    // Find it on disk, copy its path, delete it -- the things a skill needs that
                    // are not worth a button each.
                    .child({
                        let skill = more_skill.clone();
                        Button::icon("skill-more", IconName::Dots)
                            .size(ButtonSize::Small)
                            .tooltip("More actions")
                            .on_click(cx.listener(move |this, event: &ClickEvent, window, cx| this.deploy_skill_menu(&skill, event.position(), window, cx)))
                    }),
            )
            .into_any_element()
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
        let colors = cx.theme().colors.clone();
        // The skill's name and its actions belong to the page, not to the island: what floats is
        // the file itself.
        let (header, detail) = match (&self.editor, self.selected_skill()) {
            (Some(editor), _) => (
                Some(self.render_form_header(editor, cx)),
                div().id("skill-form").size_full().min_h_0().overflow_y_scroll().scrollbar(window, cx).p(metrics::space_lg()).child(self.render_editor(editor, cx)).into_any_element(),
            ),
            (None, Some(skill)) => {
                let header = self.render_detail_header(&skill, cx);
                let preview = self.preview_for(&skill, window, cx);
                (Some(header), preview)
            }
            (None, None) => {
                self.preview = None;
                (
                    None,
                    div()
                        .size_full()
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(EmptyState::new("Select a skill").message("Choose one from the list or use + to create one.").icon(IconName::BookOpen))
                        .into_any_element(),
                )
            }
        };
        div()
            .id("skills")
            .key_context(KEY_CONTEXT)
            .on_action(cx.listener(|this, _: &FocusSkillSearch, window, cx| {
                window.focus(&this.search.focus_handle(cx), cx);
            }))
            .size_full()
            .flex()
            .flex_row()
            .bg(colors.background)
            .font_family(typography::ui_font())
            .text_size(typography::text_base())
            .text_color(colors.foreground)
            .child(
                div()
                    .w(px(272.))
                    .flex_none()
                    .h_full()
                    .min_h_0()
                    .flex()
                    .flex_col()
                    .child(
                        ui::pane_header(cx)
                            .child(div().flex_1().min_w_0().child(self.search.clone()))
                            .child(
                                Button::icon("skills-filter", IconName::Filter)
                                    .size(ButtonSize::Small)
                                    .tooltip("Filter and sort")
                                    .active(self.source.is_some() || self.sort != SkillSort::Name)
                                    .on_click(cx.listener(|this, event: &ClickEvent, window, cx| this.deploy_filter_menu(event.position(), window, cx))),
                            )
                            .child(
                                Button::icon("skill-new", IconName::Plus)
                                    .size(ButtonSize::Small)
                                    .tooltip("New skill")
                                    .on_click(cx.listener(|this, _: &ClickEvent, window, cx| this.edit(None, window, cx))),
                            ),
                    )
                    .child(self.render_list(window, cx))
                    .children(self.delete_error.as_ref().map(|error| {
                        div().px(metrics::space_md()).text_color(colors.destructive).child(error.clone())
                    }))
                    .child(
                        div().flex_none().p(metrics::space_md()).child(
                            Button::new("browse-skills", "Browse Integrations")
                                .variant(ButtonVariant::Ghost)
                                .size(ButtonSize::Small)
                                .trailing_icon(IconName::ArrowRight)
                                .on_click(|_, _, cx| Self::browse(cx)),
                        ),
                    ),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .min_h_0()
                    .flex()
                    .flex_col()
                    .children(header)
                    .child(
                        ui::island(cx)
                            .flex_1()
                            .mb(metrics::workbench_gap())
                            .mr(metrics::workbench_gap())
                            .p(metrics::island_radius())
                            .child(detail),
                    ),
            )
            .children(self.menu.as_ref().map(|menu| menu.render()))
            .children(self.confirm.as_ref().map(|(dialog, _)| {
                gpui::deferred(
                    div()
                        .id("skill-confirm-layer")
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
    }
}
