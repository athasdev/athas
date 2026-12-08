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
use ui::{Button, ButtonSize, ButtonVariant, EmptyState, Icon, IconName, IconSize, InputAppearance, TextInput, TextInputEvent, metrics, typography};

use super::{SettingSkill, Skill, SkillRoots, SkillSource, marketplace::{self, MarketplaceSkill}};
use crate::composer::{Composer, ComposerEvent};

/// Which skills the library shows. A skill is installed once it is in the library -- saved in
/// settings, in the project, in the user's folder or shipped by an extension; the rest are the
/// catalog's, which can be installed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SkillFilter {
    All,
    Installed,
    Available,
}

impl SkillFilter {
    const ALL: [SkillFilter; 3] = [SkillFilter::All, SkillFilter::Installed, SkillFilter::Available];

    fn label(self) -> &'static str {
        match self {
            SkillFilter::All => "All",
            SkillFilter::Installed => "Installed",
            SkillFilter::Available => "Available",
        }
    }
}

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
    /// Showing the catalog's skills rather than the library.
    browsing: bool,
    /// Which skills the list shows, and in what order.
    filter: SkillFilter,
    sort: SkillSort,
    /// Only skills from this source, when one is picked.
    source: Option<&'static str>,
    /// Ids of catalog skills being installed or updated.
    installing: std::collections::HashSet<String>,
    marketplace_error: Option<String>,
    install_tasks: Vec<Task<()>>,
    /// A skill whose editor opens once the library has loaded (a skill's "Edit…").
    pending_edit: Option<String>,
    /// The skill in front shown in the workbench's own editor, made when the choice changes.
    preview: Option<(String, Entity<editor::Editor>)>,
    /// The sort or filter menu, while one is open.
    menu: Option<ui::OpenMenu>,
    /// The list's sections folded away.
    folded: std::collections::HashSet<&'static str>,
    /// A catalog skill the user opened to read before installing it, and its instructions once
    /// they have been fetched from the skill's own source.
    selected_catalog: Option<String>,
    /// What each catalog skill said, kept for the session: going back to one already read must
    /// not fetch it again.
    catalog_bodies: std::collections::HashMap<String, Result<String, String>>,
    /// Fetches in flight. They are kept rather than replaced: dropping one cancels it, and a
    /// skill clicked past on the way to another would have to be fetched all over again.
    catalog_fetches: Vec<Task<()>>,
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

/// The icon a skill's source wears in the list, so a row says where it came from without a word
/// of it.
fn source_icon(source: &SkillSource) -> IconName {
    match source {
        SkillSource::Settings => IconName::Sparkle,
        SkillSource::Project(_) => IconName::Folder,
        SkillSource::User(_) => IconName::House,
        SkillSource::Extension(_) => IconName::PuzzlePiece,
    }
}

impl SkillsView {
    /// The library for `project` (its `.athas/skills/`), or skills of no project.
    pub fn new(project: Option<std::path::PathBuf>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        Self::with_roots(SkillRoots::new(project), window, cx)
    }

    pub fn with_roots(roots: SkillRoots, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let search = cx.new(|cx| TextInput::new(window, cx).placeholder("Search skills").appearance(InputAppearance::Search).leading_icon(IconName::Search).shortcut("⌘F"));
        let mut subscriptions = vec![cx.subscribe(&search, |this, _, event: &TextInputEvent, cx| {
            if let TextInputEvent::Changed(query) = event {
                this.query = query.to_string();
                cx.notify();
            }
        })];
        if cx.try_global::<settings::SettingsStore>().is_some() {
            subscriptions.push(cx.observe_global::<settings::SettingsStore>(|this, cx| this.reload(cx)));
        }
        let mut this = Self {
            roots,
            skills: None,
            search,
            query: String::new(),
            selected: None,
            editor: None,
            loading: None,
            browsing: false,
            filter: SkillFilter::All,
            sort: SkillSort::Name,
            source: None,
            installing: Default::default(),
            marketplace_error: None,
            install_tasks: Vec::new(),
            pending_edit: None,
            preview: None,
            menu: None,
            folded: std::collections::HashSet::new(),
            selected_catalog: None,
            catalog_bodies: std::collections::HashMap::new(),
            catalog_fetches: Vec::new(),
            confirm: None,
            _subscriptions: subscriptions,
        };
        this.reload(cx);
        this
    }

    fn reload(&mut self, cx: &mut Context<Self>) {
        let settings = cx.try_global::<settings::SettingsStore>().map(|_| settings::get(cx).ai_skills.clone()).unwrap_or_default();
        let extension_skills = super::extension_skills(cx);
        let roots = self.roots.clone();
        self.loading = Some(cx.spawn(async move |this, cx| {
            let skills = cx.background_spawn(async move { super::load(&settings, &roots, &extension_skills) }).await;
            this.update(cx, |this, cx| {
                // Only when nothing at all is open: a catalog skill the user is reading must
                // not be shoved aside by a reload picking the first installed one.
                if this.selected.is_none() && this.selected_catalog.is_none() {
                    this.selected = skills.first().map(|skill| skill.id.clone());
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
        self.browsing = false;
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

    /// The catalog's skills matching the search.
    /// Opens the Marketplace tab (the snapshot harness).
    pub fn show_marketplace(&mut self, open_first: bool, cx: &mut Context<Self>) {
        self.filter = SkillFilter::Available;
        self.browsing = true;
        self.editor = None;
        if open_first && let Some(first) = self.marketplace_skills(cx).first().cloned() {
            self.open_catalog_skill(first, cx);
        }
        cx.notify();
    }

    fn marketplace_skills(&self, cx: &App) -> Vec<MarketplaceSkill> {
        let Some(extensions) = cx.try_global::<extensions::Extensions>() else { return Vec::new() };
        let base_url = extensions.cdn_base_url().unwrap_or(extensions::CDN_BASE_URL);
        let skills = marketplace::from_catalog(&extensions.entries(), base_url);
        let query = self.query.trim();
        if query.is_empty() {
            return skills;
        }
        crate::mentions::rank(query, skills.iter().map(|skill| (skill.title.as_str(), skill.clone())), skills.len())
    }

    fn saved_skills(cx: &App) -> Vec<SettingSkill> {
        if cx.try_global::<settings::SettingsStore>().is_none() {
            return Vec::new();
        }
        super::setting_skills(&settings::get(cx).ai_skills)
    }

    /// Installs a catalog skill into the library, or brings an installed one up to date.
    fn install(&mut self, skill: MarketplaceSkill, cx: &mut Context<Self>) {
        if !self.installing.insert(skill.id.clone()) {
            return;
        }
        self.marketplace_error = None;
        cx.notify();
        let install = marketplace::install(skill.clone(), cx);
        let task = cx.spawn(async move |this, cx| {
            let result = install.await;
            this.update(cx, |this, cx| {
                this.installing.remove(&skill.id);
                match result {
                    Ok(id) => {
                        this.selected = Some(id);
                        this.reload(cx);
                    }
                    Err(error) => this.marketplace_error = Some(error),
                }
                cx.notify();
            })
            .ok();
        });
        self.install_tasks.retain(|task| !task.is_ready());
        self.install_tasks.push(task);
    }

    /// Everything that shapes the list, in one menu: what it shows, from where, in what order.
    /// Three controls in the rail's title row was two too many for a list of this size.
    fn deploy_filter_menu(&mut self, position: gpui::Point<gpui::Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        let weak = cx.weak_entity();
        let mut entries: Vec<ui::MenuEntry> = Vec::new();
        for filter in SkillFilter::ALL {
            let weak = weak.clone();
            entries.push(
                ui::MenuItem::new(filter.label())
                    .checked(self.filter == filter)
                    .on_select(move |_, cx| {
                        weak.update(cx, |this, cx| {
                            this.filter = filter;
                            this.browsing = filter == SkillFilter::Available;
                            if this.browsing {
                                this.editor = None;
                            }
                            cx.notify();
                        })
                        .ok();
                    })
                    .into(),
            );
        }
        let sources = self.sources();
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
        }
        entries.push(ui::MenuEntry::Separator);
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

    /// Everything at once: what is installed, then what the catalog still offers.
    fn render_all(&self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let installed = self.visible();
        let saved = Self::saved_skills(cx);
        let available: Vec<MarketplaceSkill> = self.marketplace_skills(cx).into_iter().filter(|skill| marketplace::installed(&saved, &skill.id).is_none()).collect();
        if installed.is_empty() && available.is_empty() {
            let message = if self.query.trim().is_empty() { "Add a skill, or install one from the catalog." } else { "No skill matches that." };
            return div().p(px(16.)).child(EmptyState::new("No skills").message(message).icon(IconName::BookOpen)).into_any_element();
        }
        // `SectionHeader` over `disclosure_body`, which is what a sidebar section is in this app
        // -- Source Control's and GitHub's Pull requests and Issues are drawn the same way. The
        // page accordion (`AccordionItem`) is a different thing and reads like one.
        let mut column: Vec<AnyElement> = Vec::new();
        let mut section = |id: &'static str, label: &'static str, count: usize, rows: Vec<AnyElement>, this: &Self, window: &mut Window, cx: &mut Context<Self>| {
            let open = !this.folded.contains(id);
            column.push(
                ui::SectionHeader::new(id, label, open)
                    .count(count)
                    .on_toggle(cx.listener(move |this: &mut Self, _: &ClickEvent, _, cx| {
                        if !this.folded.remove(id) {
                            this.folded.insert(id);
                        }
                        cx.notify();
                    }))
                    .into_any_element(),
            );
            // The rows are a pass over what the section holds, so they are built only while it is
            // open or still on its way shut.
            let body_id = gpui::SharedString::from(format!("skills-section-body-{id}"));
            let amount = ui::disclosure_frame(body_id.clone(), open, window, cx);
            if amount > 0. {
                let body = div().flex().flex_col().px(px(8.)).pb(px(4.)).children(rows);
                column.extend(ui::disclosure_body(body_id, amount, body, window, cx).map(IntoElement::into_any_element));
            }
        };
        if !installed.is_empty() {
            let (count, rows) = (installed.len(), self.skill_rows(installed, cx));
            section("installed", "Installed", count, rows, self, window, cx);
        }
        if !available.is_empty() {
            let (count, rows) = (available.len(), self.catalog_rows(available, &saved, cx));
            section("available", "Available", count, rows, self, window, cx);
        }
        drop(section);
        div()
            .id("skill-all")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .scrollbar(window, cx)
            .pt(metrics::sidebar_list_top())
            .pb(px(12.))
            .flex()
            .flex_col()
            .gap(px(2.))
            .children(column)
            .into_any_element()
    }

    /// A catalog skill's row: the same sidebar row, with its install where an installed row
    /// keeps its tick.
    fn catalog_rows(&self, skills: Vec<MarketplaceSkill>, saved: &[SettingSkill], cx: &mut Context<Self>) -> Vec<AnyElement> {
        let colors = cx.theme().colors.clone();
        skills
            .into_iter()
            .enumerate()
            .map(|(index, skill)| {
                let installed = marketplace::installed(saved, &skill.id);
                let busy = self.installing.contains(&skill.id);
                let update = installed.is_some_and(|installed| marketplace::has_update(installed, &skill));
                let button = match (installed, busy, update) {
                    (_, true, _) => Button::new(("marketplace-install", index), if installed.is_some() { "Updating…" } else { "Installing…" }).disabled(true),
                    (Some(_), false, true) => Button::new(("marketplace-install", index), "Update").variant(ButtonVariant::Default),
                    (Some(_), false, false) => Button::new(("marketplace-install", index), "Installed").variant(ButtonVariant::Ghost).leading_icon(IconName::Check).disabled(true),
                    (None, false, _) => Button::new(("marketplace-install", index), "Install").variant(ButtonVariant::Default),
                };
                let (target, open) = (skill.clone(), skill.clone());
                ui::SidebarListItem::new(("marketplace-skill", index), skill.title.clone())
                    .active(self.selected_catalog.as_deref() == Some(skill.id.as_str()))
                    .leading(Icon::new(skill.origin.icon()).size(IconSize::XSmall).color(colors.subtle_foreground))
                    .description(skill.description.clone())
                    .trailing(button.size(ButtonSize::XSmall).on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                        cx.stop_propagation();
                        this.install(target.clone(), cx);
                    })))
                    .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| this.open_catalog_skill(open.clone(), cx)))
                    .into_any_element()
            })
            .collect()
    }

    fn render_marketplace(&self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let colors = cx.theme().colors.clone();
        let skills = self.marketplace_skills(cx);
        let saved = Self::saved_skills(cx);
        if skills.is_empty() {
            let message = if self.query.trim().is_empty() { "The extension catalog offers no skills yet." } else { "No skill matches that." };
            return div().p(px(16.)).child(EmptyState::new("No skills").message(message).icon(IconName::BookOpen)).into_any_element();
        }
        let rows = self.catalog_rows(skills, &saved, cx);
        div()
            .id("marketplace-list")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .scrollbar(window, cx)
            .px(px(6.))
            .py(px(4.))
            .flex()
            .flex_col()
            .gap(px(1.))
            .when_some(self.marketplace_error.clone(), |this, error| this.child(div().px(px(8.)).py(px(4.)).text_size(typography::text_sm()).text_color(colors.destructive).child(error)))
            .children(rows)
            .into_any_element()
    }

    /// An installed skill's row, drawn by the shared sidebar row so it sits and highlights
    /// exactly like a file in the tree, a session, or a pull request.
    fn skill_rows(&self, skills: Vec<Skill>, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let colors = cx.theme().colors.clone();
        skills
            .into_iter()
            .enumerate()
            .map(|(index, skill)| {
                let (id, menu_skill) = (skill.id.clone(), skill.clone());
                ui::SidebarListItem::new(("skill-row", index), skill.title.clone())
                    .active(self.selected.as_deref() == Some(skill.id.as_str()))
                    .leading(Icon::new(source_icon(&skill.source)).size(IconSize::XSmall).color(colors.subtle_foreground))
                    .description(if skill.description.is_empty() { format!("/{}", skill.command()) } else { skill.description.clone() })
                    .trailing(Icon::new(IconName::CheckCircle).size(IconSize::XSmall).color(colors.success))
                    .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                        this.selected = Some(id.clone());
                        this.selected_catalog = None;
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
            return div().p(px(16.)).child(EmptyState::new("No skills").message(message).icon(IconName::BookOpen)).into_any_element();
        }
        let rows = self.skill_rows(skills, cx);
        div().id("skill-list").flex_1().min_h_0().overflow_y_scroll().scrollbar(window, cx).px(px(6.)).py(px(4.)).flex().flex_col().gap(px(1.)).children(rows).into_any_element()
    }

    fn render_editor(&self, editor: &Editor, cx: &mut Context<Self>) -> AnyElement {
        let colors = cx.theme().colors.clone();
        let label = |text: &'static str| div().text_size(typography::text_caption()).text_color(colors.muted_foreground).child(text);
        div()
            .flex()
            .flex_col()
            .gap(px(12.))
            .child(div().text_size(typography::text_lg()).font_weight(typography::SEMIBOLD).child(if editor.id.is_some() { "Edit skill" } else { "New skill" }))
            .child(div().flex().flex_col().gap(px(4.)).child(label("Title")).child(editor.title.clone()))
            .child(div().flex().flex_col().gap(px(4.)).child(label("Description")).child(editor.description.clone()))
            .child(
                div().flex().flex_col().gap(px(4.)).child(label("Instructions")).child(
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
            .child(
                div()
                    .flex()
                    .gap(px(6.))
                    .justify_end()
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
            entries.push(ui::MenuItem::new("Manage extensions").icon(IconName::PuzzlePiece).on_select(|_, cx| workbench_api::open_settings(cx, Some("ai"), Some("Skills"))).into());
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
        match skill.source.file() {
            Some(file) => {
                if let Err(error) = std::fs::remove_file(file) {
                    self.marketplace_error = Some(format!("Could not delete {}: {error}", file.display()));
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

    /// Opens a catalog skill and fetches what it says, so it can be read before it is installed.
    fn open_catalog_skill(&mut self, skill: MarketplaceSkill, cx: &mut Context<Self>) {
        let id = skill.id.clone();
        self.selected = None;
        self.editor = None;
        self.selected_catalog = Some(id.clone());
        if self.catalog_bodies.get(&id).is_some_and(Result::is_ok) {
            cx.notify();
            return;
        }
        // A failure is not kept: trying again is what clicking it again should do.
        self.catalog_bodies.remove(&id);
        let fetch = marketplace::preview(skill, cx);
        let task = cx.spawn(async move |this, cx| {
            let body = fetch.await;
            this.update(cx, |this, cx| {
                this.catalog_bodies.insert(id, body);
                cx.notify();
            })
            .ok();
        });
        self.catalog_fetches.retain(|task| !task.is_ready());
        self.catalog_fetches.push(task);
        cx.notify();
    }

    fn selected_catalog_skill(&self, cx: &App) -> Option<MarketplaceSkill> {
        let id = self.selected_catalog.as_ref()?;
        self.marketplace_skills(cx).into_iter().find(|skill| &skill.id == id)
    }

    /// A catalog skill the user opened: what it is and where it comes from, with its install.
    fn render_catalog_header(&self, skill: &MarketplaceSkill, cx: &mut Context<Self>) -> AnyElement {
        let colors = cx.theme().colors.clone();
        let saved = Self::saved_skills(cx);
        let installed = marketplace::installed(&saved, &skill.id).is_some();
        let busy = self.installing.contains(&skill.id);
        let target = skill.clone();
        let meta = [skill.author.clone(), skill.version.clone().map(|version| format!("v{version}")), skill.license.clone()]
            .into_iter()
            .flatten()
            .collect::<Vec<_>>()
            .join(" · ");
        div()
            .flex()
            .flex_col()
            .flex_none()
            .gap(px(6.))
            .pt(px(10.))
            .pb(px(10.))
            .pr(metrics::workbench_gap())
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .child(div().flex_1().min_w_0().truncate().text_size(typography::text_lg()).font_weight(typography::SEMIBOLD).child(skill.title.clone()))
                    .child(
                        match (installed, busy) {
                            (_, true) => Button::new("catalog-install", "Installing…").disabled(true),
                            (true, false) => Button::new("catalog-install", "Installed").variant(ButtonVariant::Ghost).leading_icon(IconName::Check).disabled(true),
                            (false, false) => Button::new("catalog-install", "Install").variant(ButtonVariant::Accent),
                        }
                        .size(ButtonSize::Small)
                        .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| this.install(target.clone(), cx))),
                    ),
            )
            .when(!meta.is_empty(), |this| this.child(div().truncate().text_size(typography::text_sm()).text_color(colors.subtle_foreground).child(meta)))
            .child(div().text_color(colors.muted_foreground).child(skill.description.clone()))
            .into_any_element()
    }

    /// What a catalog skill says, read from its own source rather than installed to be seen.
    fn render_catalog_body(&mut self, skill: &MarketplaceSkill, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let content = skill.content.clone().or_else(|| self.catalog_bodies.get(&skill.id).and_then(|body| body.as_ref().ok()).cloned());
        if let Some(content) = content {
            let key = format!("catalog-{}", skill.id);
            if self.preview.as_ref().is_none_or(|(id, _)| id != &key) {
                let path = editor::register_snapshot(&key, &format!("{}.md", skill.title), std::path::Path::new("SKILL.md"), content);
                let view = cx.new(|cx| {
                    let mut editor = editor::Editor::open(path, window, cx);
                    editor.show_markdown_rendered(cx);
                    editor
                });
                self.preview = Some((key, view));
            }
            return match &self.preview {
                Some((_, view)) => view.clone().into_any_element(),
                None => div().into_any_element(),
            };
        }
        self.preview = None;
        let failed = self.catalog_bodies.get(&skill.id).and_then(|body| body.as_ref().err()).cloned();
        div()
            .size_full()
            .flex()
            .items_center()
            .justify_center()
            .child(match failed {
                Some(error) => EmptyState::new("Could not read this skill").message(error).icon(IconName::WarningCircle),
                None => EmptyState::new("Reading…").message("Fetching the skill's instructions from its source.").icon(IconName::BookOpen),
            })
            .into_any_element()
    }

    /// The skill's name, where it lives and what can be done with it. It sits on the page above
    /// the island, not inside it: what floats is the file.
    fn render_detail_header(&self, skill: &Skill, cx: &mut Context<Self>) -> AnyElement {
        let colors = cx.theme().colors.clone();
        let editable = skill.source == SkillSource::Settings;
        let (use_skill, edit_skill, more_skill) = (skill.clone(), skill.clone(), skill.clone());
        let origin = match &skill.source {
            SkillSource::Settings => "Saved in settings".to_string(),
            SkillSource::Project(path) | SkillSource::User(path) => path.display().to_string(),
            SkillSource::Extension(id) => format!("From the {id} extension"),
        };
        div()
            .flex()
            .flex_col()
            .flex_none()
            .gap(px(6.))
            .pt(px(10.))
            .pb(px(10.))
            .pr(metrics::workbench_gap())
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .child(div().flex_1().min_w_0().truncate().text_size(typography::text_lg()).font_weight(typography::SEMIBOLD).child(skill.title.clone()))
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
            .child(
                div()
                    .flex()
                    .gap(px(8.))
                    .text_size(typography::text_sm())
                    .text_color(colors.subtle_foreground)
                    .child(div().font_family(typography::MONO_FONT).text_color(colors.muted_foreground).child(format!("/{}", skill.command())))
                    .child(div().min_w_0().truncate().child(origin)),
            )
            .when(!skill.description.is_empty(), |this| this.child(div().truncate().text_color(colors.muted_foreground).child(skill.description.clone())))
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
                None,
                div().id("skill-form").size_full().min_h_0().overflow_y_scroll().scrollbar(window, cx).p(px(20.)).child(self.render_editor(editor, cx)).into_any_element(),
            ),
            (None, Some(skill)) => {
                let header = self.render_detail_header(&skill, cx);
                let preview = self.preview_for(&skill, window, cx);
                (Some(header), preview)
            }
            (None, None) => {
                // The editor is kept across frames by whoever drew it: throwing it away here
                // made a new one every frame, and an editor that is replaced before it has laid
                // out shows one empty line.
                match self.selected_catalog_skill(cx) {
                    Some(skill) => {
                        let header = self.render_catalog_header(&skill, cx);
                        let body = self.render_catalog_body(&skill, window, cx);
                        (Some(header), body)
                    }
                    None => {
                        self.preview = None;
                        (
                        None,
                        div()
                            .size_full()
                            .flex()
                            .items_center()
                            .justify_center()
                            .child(EmptyState::new("Pick a skill").message("Type / in the composer to attach one to a prompt.").icon(IconName::BookOpen))
                            .into_any_element(),
                        )
                    }
                }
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
            // A sidebar and one content pane, with no header over them: the tab already says
            // Skills, so what a header would hold -- Library, Marketplace, New skill -- belongs
            // with the list it switches. Only the content floats.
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
                    // Title, then the controls that shape the list -- sort, filter, new -- then
                    // the search, then what the list is filtered to. Each row answers the one
                    // under it.
                    .child(
                        div()
                            .flex()
                            .flex_none()
                            .items_center()
                            .gap(metrics::chrome_gap())
                            .h(px(32.))
                            .px(px(8.))
                            .child(div().flex_1().min_w_0().truncate().font_weight(typography::MEDIUM).child("Skills"))
                            .child(
                                Button::icon("skills-filter", IconName::Filter)
                                    .size(ButtonSize::Small)
                                    .tooltip("What the list shows")
                                    .active(self.filter != SkillFilter::All || self.source.is_some() || self.sort != SkillSort::Name)
                                    .on_click(cx.listener(|this, event: &ClickEvent, window, cx| this.deploy_filter_menu(event.position(), window, cx))),
                            )
                            .child(
                                Button::icon("skill-new", IconName::Plus)
                                    .size(ButtonSize::Small)
                                    .tooltip("New skill")
                                    .on_click(cx.listener(|this, _: &ClickEvent, window, cx| this.edit(None, window, cx))),
                            ),
                    )
                    .child(div().px(px(8.)).pb(px(6.)).child(self.search.clone()))
                    .child(match self.filter {
                        SkillFilter::Available => self.render_marketplace(window, cx),
                        SkillFilter::Installed => self.render_list(window, cx),
                        SkillFilter::All => self.render_all(window, cx),
                    }),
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
                        div()
                            .flex_1()
                            .min_w_0()
                            .min_h_0()
                            .mb(metrics::workbench_gap())
                            .mr(metrics::workbench_gap())
                            .flex()
                            .flex_col()
                            .overflow_hidden()
                            // The editor is inset by the island's corner, not a hairline: GPUI
                            // masks content to a rectangle, so a child that reaches the edge
                            // paints its square corners over the curve and the island reads as
                            // cut off. Inset by the radius, the curve is the island's own fill.
                            .p(metrics::island_radius())
                            .rounded(metrics::island_radius())
                            .bg(colors.background)
                            .shadow(cx.theme().shadows.popover.clone())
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
