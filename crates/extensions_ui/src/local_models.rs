//! A local model's page: each size with how it would run on this machine, what this machine has,
//! and the engine that runs them (Athas's own, or Ollama where it has no build).

use extensions::local_models::{self, Backend, Engine, Fit, LocalModels, Ollama, SystemProfile, format_bytes, format_memory};
use extensions::manifest::LocalModelContribution;
use extensions::{CatalogEntry, ExtensionStatus};
use gpui::{AnyElement, App, ClickEvent, Context, SharedString, div, prelude::*};
use theme::ThemeColors;
use ui::scale::px;
use ui::{Button, ButtonSize, ButtonVariant, Icon, IconName, IconSize, OpenOutbound, metrics, typography};

use crate::ExtensionsView;
use crate::widgets::progress_bar;

const OLLAMA_DOWNLOAD: &str = "https://ollama.com/download";

pub(crate) fn fit_badge(fit: Fit) -> ui::Badge {
    ui::Badge::new(fit.label()).tone(match fit {
        Fit::Good => ui::Tone::Success,
        Fit::Tight | Fit::Slow => ui::Tone::Warning,
        Fit::TooLarge | Fit::NoDisk => ui::Tone::Danger,
    })
}

/// `Qwen · 1.5B–32B`, the line under a model family's name.
pub(crate) fn family_label(entry: &CatalogEntry) -> String {
    let sizes: Vec<&str> = entry.manifest.local_models().map(|model| model.parameters.split(' ').next().unwrap_or_default()).collect();
    match (sizes.first(), sizes.last()) {
        (Some(first), Some(last)) if first != last => format!("{} · {first}–{last}", entry.manifest.publisher),
        (Some(only), _) => format!("{} · {only}", entry.manifest.publisher),
        _ => entry.manifest.publisher.clone(),
    }
}

/// What a catalog card shows on the right for a model family: the same control every
/// integration has. Install downloads the size recommended for this machine.
pub(crate) fn card_state(entry: &CatalogEntry, status: &ExtensionStatus, cx: &mut Context<ExtensionsView>) -> AnyElement {
    use crate::widgets::{CardAction, card_action};
    let id = entry.manifest.id.clone();
    let models = LocalModels::get(cx);
    let recommended = models.and_then(|models| models.recommended(&entry.manifest)).cloned();
    let ready = models.is_some_and(LocalModels::ready);
    let action = if let Some(extensions::Operation::Installing(fraction)) = status.operation {
        CardAction::Busy(if fraction > 0. { format!("Installing {}%", (fraction * 100.).round() as u32) } else { "Installing".into() })
    } else if matches!(status.operation, Some(extensions::Operation::Uninstalling)) {
        CardAction::Busy("Removing".into())
    } else if status.installed {
        CardAction::Installed
    } else if status.error.is_some() {
        CardAction::Attention("Failed")
    } else if let Some(models) = models
        && let Some(system) = &models.system
        && recommended.is_none()
    {
        let smallest = entry.manifest.local_models().min_by_key(|model| model.size);
        let fit = smallest.map_or(Fit::TooLarge, |model| local_models::fit(model, system, false).0);
        CardAction::Unavailable(fit.label())
    } else {
        CardAction::Install
    };
    let install = matches!(action, CardAction::Install) && ready;
    let tooltip = match (&action, &recommended) {
        (CardAction::Install, Some(model)) => Some(format!("Install {} · {}", model.name, format_bytes(model.size))),
        _ => None,
    };
    let tag = recommended.map(|model| model.id);
    card_action(SharedString::from(format!("model-action-{id}")), action, tooltip, cx.listener(move |this, _, _, cx| {
        cx.stop_propagation();
        match (&tag, install) {
            (Some(tag), true) => local_models::pull(tag, cx),
            _ => this.open_extension(&id, cx),
        }
    }))
}

/// The header's actions: the recommended size to download, or what is downloading.
pub(crate) fn render_actions(entry: &CatalogEntry, colors: &ThemeColors, cx: &mut Context<ExtensionsView>) -> AnyElement {
    let row = div().flex().flex_wrap().items_center().gap(metrics::space_md());
    if cfg!(target_family = "wasm") {
        return row.child(muted("Local models run in the desktop app.", colors)).into_any_element();
    }
    let Some(models) = LocalModels::get(cx) else { return row.into_any_element() };
    if let Some((tag, pull)) = entry.manifest.local_models().find_map(|model| Some((model.id.clone(), models.pulls.get(&model.id)?.clone()))) {
        return row
            .child(progress_bar(pull.fraction(), px(160.), colors))
            .child(muted(pull.status.clone(), colors))
            .child(Button::new("model-cancel", "Cancel").variant(ButtonVariant::Ghost).size(ButtonSize::Small)
                .on_click(move |_: &ClickEvent, _, cx| local_models::cancel_pull(&tag, cx)))
            .into_any_element();
    }
    if !models.ready() {
        return match models.recommended(&entry.manifest) {
            Some(model) => row.child(muted(format!("Recommended for this machine: {} · {}", model.name, format_bytes(model.size)), colors)),
            None if models.system.is_some() => row.child(muted("No size of this model fits this machine.", colors)),
            None => row,
        }
        .into_any_element();
    }
    let installed: Vec<&LocalModelContribution> = entry.manifest.local_models().filter(|model| models.is_installed(&model.id)).collect();
    if let Some(model) = installed.last() {
        let tag = model.id.clone();
        let in_use = local_models::in_use(&tag, cx);
        let note = match &models.engine {
            Engine::Starting if models.backend == Backend::BuiltIn => "Starting the engine…".to_string(),
            _ => format!("{} on this machine", model.name),
        };
        return row
            .child(Button::new("model-use", if in_use { "In Use" } else { "Use in Chat" })
                .leading_icon(IconName::ChatBubbleText)
                .variant(ButtonVariant::Accent)
                .size(ButtonSize::Small)
                .disabled(in_use)
                .on_click(move |_: &ClickEvent, _, cx| local_models::use_model(&tag, cx)))
            .child(muted(note, colors))
            .into_any_element();
    }
    let Some(model) = models.recommended(&entry.manifest) else {
        return row.child(muted("No size of this model fits this machine.", colors)).into_any_element();
    };
    let tag = model.id.clone();
    row.child(Button::new("model-download", format!("Install {}", model.parameters.split(' ').next().unwrap_or_default()))
            .leading_icon(IconName::Download)
            .variant(ButtonVariant::Accent)
            .size(ButtonSize::Small)
            .on_click(move |_: &ClickEvent, _, cx| local_models::pull(&tag, cx)))
        .child(muted(format!("{} · recommended for this machine", format_bytes(model.size)), colors))
        .into_any_element()
}

/// What stands between the user and a working model: Athas's engine failing to start, or, where
/// Ollama runs the models, Ollama missing, stopped or remote.
pub(crate) fn render_ollama_notice(colors: &ThemeColors, cx: &mut Context<ExtensionsView>) -> Option<AnyElement> {
    if cfg!(target_family = "wasm") {
        return None;
    }
    let models = LocalModels::get(cx)?;
    if models.backend == Backend::BuiltIn {
        let Engine::Failed(error) = &models.engine else { return None };
        let retry = Button::new("engine-retry", "Try again").leading_icon(IconName::ArrowClockwise).variant(ButtonVariant::Accent).size(ButtonSize::Small)
            .on_click(|_: &ClickEvent, _, cx| local_models::restart_engine(cx));
        return Some(notice("The model engine did not start", error.to_string(), Some(retry.into_any_element()), None, colors));
    }
    let (title, body, action): (&str, String, Option<AnyElement>) = match &models.ollama {
        Ollama::Running { .. } | Ollama::Unknown => return None,
        Ollama::Missing => (
            "Ollama is not installed",
            "Athas runs local models through Ollama. Install it and this page picks it up.".into(),
            Some(Button::new("ollama-install", "Get Ollama").leading_icon(IconName::OpenExternal).variant(ButtonVariant::Accent).size(ButtonSize::Small)
                .on_click(|_: &ClickEvent, _, cx| cx.open_outbound(OLLAMA_DOWNLOAD)).into_any_element()),
        ),
        Ollama::Stopped { .. } => (
            "Ollama is not running",
            "Ollama is installed on this machine but is not answering.".into(),
            Some(Button::new("ollama-start", if models.starting { "Starting…" } else { "Start Ollama" }).leading_icon(IconName::Play).variant(ButtonVariant::Accent).size(ButtonSize::Small)
                .disabled(models.starting)
                .on_click(|_: &ClickEvent, _, cx| local_models::start_ollama(cx)).into_any_element()),
        ),
        Ollama::Remote => (
            "Ollama points at Ollama Cloud",
            "Models download onto a local Ollama server. Change the server address in Settings > AI to use one.".into(),
            None,
        ),
    };
    // No Check Again: the page asks again on its own while Ollama is missing or stopped
    // (`ExtensionsView::follow_selected`).
    let error = models.errors.get("ollama").cloned();
    Some(notice(title, error.map_or(body, |error| error.to_string()), action, None, colors))
}

fn notice(title: &str, body: String, action: Option<AnyElement>, secondary: Option<AnyElement>, colors: &ThemeColors) -> AnyElement {
    div()
        .flex()
        .items_center()
        .gap(metrics::space_lg())
        .px(metrics::space_xl())
        .py(metrics::space_lg())
        .rounded(metrics::radius_lg())
        .bg(colors.warning_soft)
        .child(Icon::new(IconName::Warning).size(IconSize::Small).color(colors.warning))
        .child(
            div()
                .flex()
                .flex_col()
                .flex_1()
                .min_w_0()
                .gap(metrics::space_xs())
                .text_size(typography::text_sm())
                .child(div().font_weight(typography::MEDIUM).text_color(colors.foreground).child(title.to_string()))
                .child(div().text_color(colors.muted_foreground).child(body)),
        )
        .children(action)
        .children(secondary)
        .into_any_element()
}

/// One row per size: what it is, how it would run here, and its actions.
pub(crate) fn render_sizes(entry: &CatalogEntry, colors: &ThemeColors, cx: &mut Context<ExtensionsView>) -> AnyElement {
    let built_in = LocalModels::get(cx).is_none_or(|models| models.backend == Backend::BuiltIn);
    let models: Vec<LocalModelContribution> = entry.manifest.local_models().cloned().collect();
    let count = models.len();
    let mut list = div().flex().flex_col();
    for (index, model) in models.iter().enumerate() {
        let mut facts = vec![model.parameters.clone(), model.quantization.clone(), format_bytes(model.size)];
        if model.context_length > 0 {
            facts.push(format!("{}K context", model.context_length / 1024));
        }
        facts.extend(model.capabilities.iter().map(|capability| capitalized(capability)));
        if built_in && let Some(file) = &model.hugging_face {
            facts.push(file.repo.clone());
        }
        list = list.child(model_row("size", index, model, facts, index + 1 == count, true, colors, cx));
    }
    list.into_any_element()
}

/// A downloadable model: its name, how it would run here, and Download, progress, Use or Delete.
/// `catalog` models download by id (an Ollama pull where Ollama runs them); the others, files
/// from Hugging Face, as the model they are.
#[allow(clippy::too_many_arguments)]
pub(crate) fn model_row(
    key: &str,
    index: usize,
    model: &LocalModelContribution,
    facts: Vec<String>,
    last: bool,
    catalog: bool,
    colors: &ThemeColors,
    cx: &mut Context<ExtensionsView>,
) -> AnyElement {
    let models = LocalModels::get(cx);
    let system = models.and_then(|models| models.system.clone());
    let running = models.is_some_and(LocalModels::ready);
    let installed = models.is_some_and(|models| models.is_installed(&model.id));
    let pull = models.and_then(|models| models.pulls.get(&model.id).cloned());
    let deleting = models.is_some_and(|models| models.deleting.contains(&model.id));
    let error = models.and_then(|models| models.errors.get(&model.id).cloned());
    let fit = system.as_ref().map(|system| local_models::fit(model, system, installed));
    let id = |action: &str| SharedString::from(format!("{key}-{action}-{index}"));

    let tag = model.id.clone();
    let actions: AnyElement = if let Some(pull) = &pull {
        let tag = tag.clone();
        div().flex().items_center().gap(metrics::space_md())
            .child(progress_bar(pull.fraction(), px(96.), colors))
            .child(Button::icon(id("cancel"), IconName::X).size(ButtonSize::Small).tooltip("Cancel download")
                .on_click(move |_: &ClickEvent, _, cx| local_models::cancel_pull(&tag, cx)))
            .into_any_element()
    } else if deleting {
        ui::Spinner::new(id("deleting")).label("Removing").compact().into_any_element()
    } else if installed {
        let in_use = local_models::in_use(&tag, cx);
        let (use_tag, delete_tag) = (tag.clone(), tag.clone());
        ui::ButtonGroup::new()
            .child(Button::new(id("use"), if in_use { "In Use" } else { "Use" })
                .variant(ButtonVariant::Ghost).size(ButtonSize::Small).disabled(in_use)
                .on_click(move |_: &ClickEvent, _, cx| local_models::use_model(&use_tag, cx)))
            .child(ui::ButtonGroupSeparator::new())
            .child(Button::icon(id("delete"), IconName::Trash).size(ButtonSize::Small).tooltip("Delete from this machine")
                .on_click(move |_: &ClickEvent, _, cx| local_models::delete(&delete_tag, cx)))
            .into_any_element()
    } else if running && fit.as_ref().is_none_or(|(fit, _)| fit.runs()) {
        let model = model.clone();
        Button::new(id("download"), "Install")
            .leading_icon(IconName::Download)
            .variant(ButtonVariant::Outline)
            .size(ButtonSize::Small)
            .tooltip(format!("Install {}", format_bytes(model.size)))
            .on_click(move |_: &ClickEvent, _, cx| if catalog { local_models::pull(&model.id, cx) } else { local_models::pull_model(model.clone(), cx) })
            .into_any_element()
    } else {
        div().into_any_element()
    };

    let detail: SharedString = match (&error, &pull, &fit) {
        (Some(error), _, _) => error.clone(),
        (_, Some(pull), _) => pull.status.clone().into(),
        (_, _, Some((_, reason))) => reason.clone().into(),
        _ => format!("Needs about {} of memory", format_memory(model.memory_required())).into(),
    };
    let facts: Vec<String> = facts.into_iter().filter(|fact| !fact.is_empty()).collect();

    div()
        .flex()
        .items_center()
        .gap(metrics::space_lg())
        .px(metrics::space_xl())
        .py(metrics::space_lg())
        .when(!last, |row| row.border_b_1().border_color(colors.divider))
        .child(
            div()
                .flex()
                .flex_col()
                .flex_1()
                .min_w_0()
                .gap(metrics::space_xs())
                .child(
                    div()
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .gap(metrics::space_md())
                        .child(div().text_size(typography::text_base()).font_weight(typography::MEDIUM).text_color(colors.foreground).child(model.name.clone()))
                        .children(installed.then(|| ui::Badge::new("Installed").tone(ui::Tone::Success)))
                        .children(fit.as_ref().filter(|_| !installed).map(|(fit, _)| fit_badge(*fit))),
                )
                .child(div().text_size(typography::text_sm()).text_color(colors.subtle_foreground).child(facts.join(" · ")))
                .child(
                    div()
                        .text_size(typography::text_sm())
                        .text_color(if error.is_some() { colors.destructive } else { colors.muted_foreground })
                        .child(detail),
                ),
        )
        .child(div().flex_none().child(actions))
        .into_any_element()
}

/// What this machine has, against which every size is weighed.
pub(crate) fn render_system(colors: &ThemeColors, cx: &App) -> AnyElement {
    let models = LocalModels::get(cx);
    let Some(system) = models.and_then(|models| models.system.clone()) else {
        return div().px(metrics::space_xl()).py(metrics::space_lg()).child(muted("Checking this machine…", colors)).into_any_element();
    };
    let runner = match models {
        Some(models) if models.backend == Backend::BuiltIn => {
            let state = match &models.engine {
                Engine::Running { gpu: true } => "running on the GPU",
                Engine::Running { gpu: false } => "running on the CPU",
                Engine::Starting => "starting",
                Engine::Stopped => "ready; starts with the first model",
                Engine::NotInstalled => "downloads with the first model",
                Engine::Failed(_) => "did not start",
                Engine::Unknown => "checking",
            };
            ("Engine", format!("llama.cpp {} · {state}", local_models::ENGINE_BUILD))
        }
        _ => ("Ollama", match models.map(|models| &models.ollama) {
            Some(Ollama::Running { version: Some(version) }) => format!("Running, version {version}"),
            Some(Ollama::Running { version: None }) => "Running".into(),
            Some(Ollama::Stopped { .. }) => "Installed, not running".into(),
            Some(Ollama::Missing) => "Not installed".into(),
            Some(Ollama::Remote) => "Ollama Cloud".into(),
            _ => "Checking…".into(),
        }),
    };
    let rows = system_rows(&system, runner);
    let count = rows.len();
    let mut list = div().flex().flex_col();
    for (index, (label, value)) in rows.into_iter().enumerate() {
        list = list.child(
            div()
                .flex()
                .gap(metrics::space_lg())
                .px(metrics::space_xl())
                .py(metrics::space_md())
                .when(index + 1 < count, |row| row.border_b_1().border_color(colors.divider))
                .text_size(typography::text_sm())
                .child(div().flex_none().w(px(150.)).text_color(colors.subtle_foreground).child(label))
                .child(div().flex_1().min_w_0().text_color(colors.foreground).child(value)),
        );
    }
    list.into_any_element()
}

fn system_rows(system: &SystemProfile, runner: (&'static str, String)) -> Vec<(&'static str, String)> {
    let mut rows = vec![
        ("Memory", format!("{} total · {} free now", format_memory(system.total_memory), format_memory(system.available_memory))),
        ("Accelerator", system.accelerator()),
    ];
    if let Some(budget) = system.gpu_budget() {
        rows.push(("GPU memory budget", format!("About {}", format_memory(budget))));
    }
    let chip = match system.cores {
        Some(cores) if !system.chip.is_empty() => format!("{} · {cores} cores", system.chip),
        _ => system.chip.clone(),
    };
    if !chip.is_empty() {
        rows.push(("Processor", chip));
    }
    rows.push((
        "Free disk",
        match system.free_disk {
            Some(free) => format!("{free} at {}", system.models_dir.display(), free = format_bytes(free)),
            None => "Unknown".into(),
        },
    ));
    if !system.os.is_empty() {
        rows.push(("System", system.os.clone()));
    }
    rows.push(runner);
    rows
}

pub(crate) fn muted(text: impl Into<SharedString>, colors: &ThemeColors) -> impl IntoElement {
    div().text_size(typography::text_sm()).text_color(colors.muted_foreground).child(text.into())
}

pub(crate) fn capitalized(word: &str) -> String {
    let mut chars = word.chars();
    chars.next().map(|first| first.to_uppercase().chain(chars).collect()).unwrap_or_default()
}

/// Whether a model's name says it is for `filter`: coding, images, or reasoning.
pub(crate) fn name_matches(filter: crate::ModelFilter, name: &str) -> bool {
    let name = name.to_lowercase();
    let has = |words: &[&str]| words.iter().any(|word| name.contains(word));
    match filter {
        crate::ModelFilter::Coding => has(&["coder", "code", "devstral", "codestral"]),
        crate::ModelFilter::Vision => has(&["-vl", "vl-", "vision", "llava", "pixtral"]),
        crate::ModelFilter::Reasoning => has(&["-r1", "r1-", "think", "reason", "qwq", "gpt-oss"]),
        crate::ModelFilter::All | crate::ModelFilter::Fits => true,
    }
}

/// Whether a catalog model family belongs under `filter`.
pub(crate) fn matches_filter(entry: &CatalogEntry, filter: crate::ModelFilter, cx: &App) -> bool {
    let manifest = &entry.manifest;
    let capable = |capability: &str| manifest.local_models().any(|model| model.capabilities.iter().any(|have| have == capability));
    match filter {
        crate::ModelFilter::All => true,
        crate::ModelFilter::Fits => LocalModels::get(cx).is_none_or(|models| models.system.is_none() || models.status(manifest).installed || models.recommended(manifest).is_some()),
        crate::ModelFilter::Coding => capable("code") || name_matches(filter, &manifest.display_name),
        crate::ModelFilter::Vision => capable("vision") || name_matches(filter, &manifest.display_name),
        crate::ModelFilter::Reasoning => capable("thinking") || name_matches(filter, &manifest.display_name),
    }
}

/// Whether the Ollama notice is up (not installed, or installed and not answering) and no check
/// is under way, so the page keeps asking until it comes up.
pub(crate) fn ollama_is_down(cx: &App) -> bool {
    LocalModels::get(cx).is_some_and(|models| {
        models.backend != Backend::BuiltIn && !models.checking && matches!(models.ollama, Ollama::Missing | Ollama::Stopped { .. })
    })
}
