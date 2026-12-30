//! Hugging Face in Integrations > Models: search every GGUF model there (the most downloaded
//! when the search is empty), open one to see its files and how each would run on this machine,
//! and download any of them for Athas's engine. Also the models already on this machine.

use std::collections::HashMap;
use std::time::Duration;

use extensions::local_models::hub::{self, HubModel, HubRepo};
use extensions::local_models::{self, Backend, LocalModels, format_bytes};
use extensions::manifest::LocalModelContribution;
use gpui::{AnyElement, ClickEvent, Context, SharedString, Task, div, prelude::*};
use theme::ThemeColors;
use ui::scale::px;
use ui::{Button, ButtonSize, ButtonVariant, Icon, IconName, IconSize, OpenOutbound, WithScrollbar as _, metrics, pane_header, typography};

use crate::local_models::{model_row, muted};
use crate::{ExtensionsView, ExtensionsViewEvent};

const RESULTS: usize = 30;

pub(crate) enum Load<T> {
    Loading,
    Loaded(T),
    Failed(SharedString),
}

#[derive(Default)]
pub(crate) struct Hub {
    /// The search the results are for.
    query: Option<String>,
    results: Option<Load<Vec<HubModel>>>,
    search: Option<Task<()>>,
    /// The repository whose page is open.
    pub(crate) open: Option<HubModel>,
    repos: HashMap<String, Load<HubRepo>>,
    loading: HashMap<String, Task<()>>,
}

impl ExtensionsView {
    /// Searches Hugging Face for what the search field says, once it has stopped changing; does
    /// nothing when the results are already for it. Only where Athas runs the models itself.
    pub(crate) fn hub_search(&mut self, cx: &mut Context<Self>) {
        if LocalModels::get(cx).is_none_or(|models| models.backend != Backend::BuiltIn) {
            return;
        }
        let query = self.search.read(cx).text().trim().to_string();
        if self.hub.query.as_deref() == Some(query.as_str()) {
            return;
        }
        self.hub.query = Some(query.clone());
        if !matches!(self.hub.results, Some(Load::Loaded(_))) {
            self.hub.results = Some(Load::Loading);
        }
        self.hub.search = Some(cx.spawn(async move |this, cx| {
            if !query.is_empty() {
                cx.background_executor().timer(Duration::from_millis(350)).await;
            }
            let search = query.clone();
            let result = cx.background_spawn(async move { hub::search(&search, RESULTS) }).await;
            this.update(cx, |this, cx| {
                if this.hub.query.as_deref() == Some(query.as_str()) {
                    this.hub.results = Some(match result {
                        Ok(models) => Load::Loaded(models),
                        Err(error) => Load::Failed(format!("{error:#}").into()),
                    });
                    cx.notify();
                }
            })
            .ok();
        }));
    }

    fn retry_hub_search(&mut self, cx: &mut Context<Self>) {
        self.hub.query = None;
        self.hub.results = Some(Load::Loading);
        self.hub_search(cx);
        cx.notify();
    }

    pub(crate) fn open_hub_model(&mut self, model: HubModel, cx: &mut Context<Self>) {
        let id = model.id.clone();
        cx.emit(ExtensionsViewEvent::TitleChanged(model.name().to_string().into()));
        self.hub.open = Some(model);
        self.scroll_to_top();
        local_models::refresh(cx);
        if !matches!(self.hub.repos.get(&id), Some(Load::Loaded(_))) {
            self.load_repo(id, cx);
        }
        cx.notify();
    }

    fn load_repo(&mut self, id: String, cx: &mut Context<Self>) {
        self.hub.repos.insert(id.clone(), Load::Loading);
        let task = cx.spawn({
            let id = id.clone();
            async move |this, cx| {
                let repo = id.clone();
                let result = cx.background_spawn(async move { hub::repo(&repo) }).await;
                this.update(cx, |this, cx| {
                    this.hub.loading.remove(&id);
                    this.hub.repos.insert(id, match result {
                        Ok(repo) => Load::Loaded(repo),
                        Err(error) => Load::Failed(format!("{error:#}").into()),
                    });
                    cx.notify();
                })
                .ok();
            }
        });
        self.hub.loading.insert(id, task);
    }

    /// Leaves a repository's page; whether there was one to leave.
    pub(crate) fn close_hub_model(&mut self, cx: &mut Context<Self>) -> bool {
        if self.hub.open.take().is_none() {
            return false;
        }
        cx.emit(ExtensionsViewEvent::TitleChanged("Integrations".into()));
        cx.notify();
        true
    }
}

/// Hugging Face's models as cards for the Models list, after the catalog's, and the line under
/// the list that says where they come from (or that they are loading, or could not load).
pub(crate) fn cards(view: &ExtensionsView, colors: &ThemeColors, cx: &mut Context<ExtensionsView>) -> (Vec<AnyElement>, Option<AnyElement>) {
    let Some(models) = LocalModels::get(cx) else { return (Vec::new(), None) };
    if models.backend != Backend::BuiltIn {
        return (Vec::new(), None);
    }
    let query = view.hub.query.clone().unwrap_or_default();
    let filter = view.model_filter;
    let status: AnyElement = match &view.hub.results {
        None | Some(Load::Loading) => div()
            .flex()
            .items_center()
            .gap(metrics::space_md())
            .child(ui::Spinner::new("hub-loading").compact())
            .child(muted(if query.is_empty() { "Loading models from Hugging Face…" } else { "Searching Hugging Face…" }, colors))
            .into_any_element(),
        Some(Load::Failed(error)) => div()
            .flex()
            .items_center()
            .gap(metrics::space_md())
            .child(Icon::new(IconName::CloudWarning).size(IconSize::Small).color(colors.warning))
            .child(div().flex_1().min_w_0().child(muted(format!("Could not reach Hugging Face: {error}"), colors)))
            .child(Button::new("hub-retry", "Retry").size(ButtonSize::Small).variant(ButtonVariant::Ghost).on_click(cx.listener(|this, _, _, cx| this.retry_hub_search(cx))))
            .into_any_element(),
        Some(Load::Loaded(_)) => {
            let site = format!(
                "https://huggingface.co/models?library=gguf&sort=downloads{}",
                if query.is_empty() { String::new() } else { format!("&search={}", query.replace(' ', "+")) }
            );
            div()
                .flex()
                .items_center()
                .gap(metrics::space_sm())
                .child(muted("Includes GGUF models from Hugging Face, most downloaded first.", colors))
                .child(Button::new("hub-site", "Browse huggingface.co").trailing_icon(IconName::OpenExternal).size(ButtonSize::XSmall).variant(ButtonVariant::Ghost)
                    .on_click(move |_: &ClickEvent, _, cx| cx.open_outbound(&site)))
                .into_any_element()
        }
    };
    let Some(Load::Loaded(results)) = &view.hub.results else { return (Vec::new(), Some(status)) };
    let system = models.system.clone();
    let downloaded: Vec<String> = models.library.iter().filter_map(|record| record.repo.clone()).collect();
    let cards = results
        .iter()
        .enumerate()
        // A repository with a file on this machine is listed by that file's own entry.
        .filter(|(_, model)| !downloaded.contains(&model.id))
        .filter(|(_, model)| match filter {
            crate::ModelFilter::All => true,
            crate::ModelFilter::Fits => estimated_fit(model, system.as_ref()).is_none_or(local_models::Fit::runs),
            crate::ModelFilter::Vision => model.task.as_deref() == Some("image-text-to-text") || crate::local_models::name_matches(filter, &model.id),
            _ => crate::local_models::name_matches(filter, &model.id),
        })
        .map(|(index, model)| card(index, model, colors, cx))
        .collect();
    (cards, Some(status))
}

/// How a repository's usual 4-bit file would run here, from the size its name gives.
fn estimated_fit(model: &HubModel, system: Option<&local_models::SystemProfile>) -> Option<local_models::Fit> {
    let billions = local_models::parameters_from_name(model.name())?;
    let estimate = LocalModelContribution {
        id: String::new(),
        name: String::new(),
        parameters: String::new(),
        quantization: String::new(),
        size: local_models::estimated_size(billions),
        memory: None,
        context_length: 0,
        capabilities: Vec::new(),
        hugging_face: None,
    };
    Some(local_models::fit(&estimate, system?, false).0)
}

fn stats(model: &HubModel) -> String {
    let mut parts = vec![format!("{} downloads", hub::format_count(model.downloads)), format!("{} likes", hub::format_count(model.likes))];
    if let Some(license) = &model.license {
        parts.push(license.clone());
    }
    parts.join(" · ")
}

fn icon_tile(model: &HubModel, size: gpui::Pixels, colors: &ThemeColors) -> AnyElement {
    let glyph = size * 0.6;
    let inner = match local_models::brand_icon(model.name(), model.author()) {
        Some(path) => gpui::svg().path(path).size(glyph).text_color(colors.foreground).into_any_element(),
        None => Icon::new(IconName::Brain).size(IconSize::Custom(glyph)).color(colors.muted_foreground).into_any_element(),
    };
    div()
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .size(size)
        .rounded(if size > px(40.) { metrics::radius_lg() + px(2.) } else { metrics::radius_lg() })
        .bg(colors.raised)
        .border_1()
        .border_color(colors.border)
        .child(inner)
        .into_any_element()
}

/// A Hugging Face model in the same card the catalog's entries use.
fn card(index: usize, model: &HubModel, colors: &ThemeColors, cx: &mut Context<ExtensionsView>) -> AnyElement {
    let name: SharedString = model.name().trim_end_matches("-GGUF").trim_end_matches("-gguf").to_string().into();
    let models = LocalModels::get(cx);
    let installed = models.is_some_and(|models| models.library.iter().any(|record| record.repo.as_deref() == Some(model.id.as_str())));
    let fit = estimated_fit(model, models.and_then(|models| models.system.as_ref()));
    let size = local_models::parameters_from_name(model.name()).map(|billions| format!(" · {}B", billions));
    let open = model.clone();
    use crate::widgets::{CardAction, card_action};
    let action = if installed {
        CardAction::Installed
    } else if model.gated {
        CardAction::Unavailable("Licence")
    } else if let Some(fit) = fit.filter(|fit| !fit.runs()) {
        CardAction::Unavailable(fit.label())
    } else {
        CardAction::Install
    };
    let tooltip = matches!(action, CardAction::Install).then(|| "Choose a size to install".to_string());
    let state = {
        let open = open.clone();
        card_action(SharedString::from(format!("hub-action-{index}")), action, tooltip, cx.listener(move |this, _, _, cx| {
            cx.stop_propagation();
            this.open_hub_model(open.clone(), cx);
        }))
    };
    let mut about = vec![if model.task.as_deref() == Some("image-text-to-text") { "Reads text and images" } else { "Text model" }.to_string()];
    about.push(stats(model));
    let line = typography::text_sm() * 1.5;
    let body = div()
        .flex()
        .flex_col()
        .p(metrics::space_xl())
        .gap(metrics::space_lg())
        .child(
            div()
                .flex()
                .items_center()
                .gap(metrics::space_lg())
                .child(icon_tile(model, metrics::pane_header(), colors))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .flex_1()
                        .min_w_0()
                        .gap(metrics::space_xs())
                        .child(div().truncate().text_size(typography::text_base()).font_weight(typography::SEMIBOLD).child(name.clone()))
                        .child(div().truncate().text_size(typography::text_caption()).text_color(colors.subtle_foreground).child(format!("{}{} · Hugging Face", model.author(), size.unwrap_or_default()))),
                )
                .child(state),
        )
        .child(
            div()
                .h(line * 2.)
                .line_height(line)
                .text_color(colors.muted_foreground)
                .text_ellipsis()
                .line_clamp(2)
                .child(format!("{}.", about.join(". "))),
        );
    div()
        .id(SharedString::from(format!("hub-model-{index}")))
        .relative()
        .min_w_0()
        .role(gpui::Role::Button)
        .aria_label(name.clone())
        .children(ui::inspect::mark(ui::inspect::Role::Row, || name))
        .child(ui::Card::new().variant(ui::CardVariant::Interactive).layout(ui::CardLayout::Flush).radius(metrics::island_radius()).child(body))
        .on_click(cx.listener(move |this, _, _, cx| this.open_hub_model(open.clone(), cx)))
        .into_any_element()
}

/// A repository's page: what it is, and each of its files with how it would run here.
pub(crate) fn render_page(view: &mut ExtensionsView, model: &HubModel, colors: &ThemeColors, cx: &mut Context<ExtensionsView>) -> AnyElement {
    let embedded = view.embedded();
    let breadcrumb = pane_header(cx)
        .px(if embedded { px(0.) } else { metrics::space_lg() })
        .child(
            Button::icon("hub-back", IconName::ArrowLeft)
                .size(ButtonSize::Small)
                .tooltip("Back to Models")
                .on_click(cx.listener(|this, _, _, cx| {
                    this.close_hub_model(cx);
                })),
        )
        .child(
            ui::Breadcrumb::new("hub-path")
                .item("Integrations", cx.listener(|this, _, _, cx| {
                    this.close_hub_model(cx);
                    this.show_category("all", cx);
                }))
                .item("Models", cx.listener(|this, _, _, cx| {
                    this.close_hub_model(cx);
                }))
                .page(model.name().trim_end_matches("-GGUF").to_string()),
        );

    let page = format!("https://huggingface.co/{}", model.id);
    let header = ui::Card::new().layout(ui::CardLayout::Flush).radius(metrics::island_radius()).child(
        div()
            .flex()
            .flex_col()
            .gap(metrics::space_lg())
            .p(metrics::space::page())
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(metrics::space_xl())
                    .child(icon_tile(model, metrics::control_md() * 2., colors))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .flex_1()
                            .min_w_0()
                            .gap(metrics::space_sm())
                            .child(div().text_size(typography::text_lg()).font_weight(typography::SEMIBOLD).child(model.name().trim_end_matches("-GGUF").to_string()))
                            .child(div().text_size(typography::text_sm()).text_color(colors.subtle_foreground).child(format!("{} · {}", model.author(), stats(model)))),
                    ),
            )
            .child(
                div().flex().items_center().gap(metrics::space_md()).child(
                    Button::new("hub-open-page", "Model card on Hugging Face")
                        .leading_icon(IconName::OpenExternal)
                        .size(ButtonSize::Small)
                        .variant(ButtonVariant::Outline)
                        .on_click(move |_: &ClickEvent, _, cx| cx.open_outbound(&page)),
                ),
            ),
    );

    let system = LocalModels::get(cx).and_then(|models| models.system.clone());
    let files: AnyElement = match view.hub.repos.get(&model.id) {
        None | Some(Load::Loading) => div()
            .flex()
            .items_center()
            .gap(metrics::space_md())
            .p(metrics::space_xl())
            .child(ui::Spinner::new("hub-files-loading").compact())
            .child(muted("Reading the repository's files…", colors))
            .into_any_element(),
        Some(Load::Failed(error)) => div().p(metrics::space_xl()).child(muted(format!("Could not read the repository: {error}"), colors)).into_any_element(),
        Some(Load::Loaded(repo)) if repo.gated => div()
            .p(metrics::space_xl())
            .child(muted("This repository asks you to sign in and accept its licence on Hugging Face before downloading, which Athas cannot do for you yet. Look for the same model in another repository.", colors))
            .into_any_element(),
        Some(Load::Loaded(repo)) if repo.files.is_empty() => div()
            .p(metrics::space_xl())
            .child(muted(if repo.skipped_split > 0 { "This repository only has split GGUF files, which Athas cannot download yet." } else { "This repository has no GGUF file Athas can run." }, colors))
            .into_any_element(),
        Some(Load::Loaded(repo)) => {
            let repo = repo.clone();
            let recommended = hub::preferred(&repo.files, |file| {
                system.as_ref().is_none_or(|system| local_models::fit(&hub::model(model, file), system, false).0 == local_models::Fit::Good)
            })
            .map(|file| file.path.clone());
            let count = repo.files.len();
            let mut list = div().flex().flex_col();
            for (index, file) in repo.files.iter().enumerate() {
                let entry = hub::model(model, file);
                let folder = file.path.rsplit_once('/').map(|(folder, _)| folder.to_string()).unwrap_or_default();
                let facts = vec![format_bytes(file.size), folder, if recommended.as_deref() == Some(file.path.as_str()) { "Recommended".to_string() } else { String::new() }];
                list = list.child(model_row("hub", index, &entry, facts, index + 1 == count, false, colors, cx));
            }
            if repo.skipped_split > 0 {
                list = list.child(div().px(metrics::space_xl()).py(metrics::space_lg()).border_t_1().border_color(colors.divider).child(muted(
                    format!("{} split file{} not shown: Athas cannot download those yet.", repo.skipped_split, if repo.skipped_split == 1 { "" } else { "s" }),
                    colors,
                )));
            }
            list.into_any_element()
        }
    };
    let files_section = div()
        .flex()
        .flex_col()
        .gap(metrics::space_md())
        .child(div().text_size(typography::text_sm()).font_weight(typography::SEMIBOLD).text_color(colors.foreground).child("Sizes"))
        .child(ui::Card::new().layout(ui::CardLayout::Flush).radius(metrics::island_radius()).child(files));

    let body = div()
        .flex()
        .flex_col()
        .gap(metrics::space::page())
        .w_full()
        .when(!embedded, |this| this.max_w(px(800.)).mx_auto().px(metrics::space_2xl()).pt(metrics::space_xl()).pb(metrics::space::broad()))
        .child(header)
        .child(files_section);
    if embedded {
        return div().flex().flex_col().w_full().gap(metrics::space_lg()).child(breadcrumb).child(body).into_any_element();
    }
    div()
        .flex()
        .flex_col()
        .flex_1()
        .min_h_0()
        .child(breadcrumb)
        .child(div().id("hub-detail").flex_1().min_h_0().overflow_y_scroll().child(body).scrollbar_with(&view.detail_scroll))
        .into_any_element()
}
