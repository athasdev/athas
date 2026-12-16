//! An extension's page (`extension-detail-view.tsx`): what it is, what it adds, what it may
//! do, and the actions that install, update, remove, enable or disable it.

use extensions::{
    CatalogEntry, ExtensionManifest, ExtensionStatus, McpServerConfig, Operation, ToolDescriptor, ToolKind, ToolState,
    ToolStatuses, manifest::ToolRuntime,
};
use ui::scale::px;
use ui::OpenOutbound;
use gpui::{AnyElement, ClickEvent, Context, Hsla, SharedString, div, img, prelude::*,};
use theme::{ActiveTheme, ThemeColors};
use ui::{Button, ButtonSize, ButtonVariant, Icon, IconName, IconSize, Switch, WithScrollbar, metrics, pane_header, typography};

use crate::{
    ExtensionsView, ExtensionsViewEvent,
    widgets::{extension_icon, format_size, operation_label, progress_bar, status_badge},
};

/// Files the icon theme preview shows.
const ICON_PREVIEW: &[(&str, bool)] =
    &[("src", true), ("main.rs", false), ("index.ts", false), ("package.json", false), ("README.md", false), ("Dockerfile", false)];

pub(crate) fn render(
    view: &mut ExtensionsView,
    entry: &CatalogEntry,
    colors: &ThemeColors,
    cx: &mut Context<ExtensionsView>,
) -> AnyElement {
    let manifest = entry.manifest.clone();
    let status = extensions::get(cx).status(&manifest.id, settings::get(cx), cx);

    let embedded = view.embedded();
    let kind = entry.kind;
    let breadcrumb = pane_header(cx)
        .px(if embedded { px(0.) } else { metrics::space_lg() })
        .child(
            Button::icon("extension-back", IconName::ArrowLeft)
                .size(ButtonSize::Small)
                .tooltip("Back to Integrations")
                .on_click(cx.listener(|this, _, _, cx| this.back(cx))),
        )
        .child(
            ui::Breadcrumb::new("integration-path")
                .item("Integrations", cx.listener(|this, _, _, cx| this.show_category("all", cx)))
                .item(kind.label(), cx.listener(move |this, _, _, cx| this.show_category(kind.id(), cx)))
                .page(manifest.display_name.clone()),
        );


    let header = ui::Card::new().layout(ui::CardLayout::Flush).radius(metrics::island_radius()).child(
        div()
            .flex()
            .flex_col()
            .gap(metrics::space_xl())
            .p(metrics::space::page())
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(metrics::space_xl())
                    .child(extension_icon(entry, metrics::control_md() * 2., colors))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .gap(metrics::space_sm())
                            .child(
                                div()
                                    .flex()
                                    .flex_wrap()
                                    .items_center()
                                    .gap(metrics::space_md())
                                    .child(div().text_size(typography::text_lg()).font_weight(typography::SEMIBOLD).child(manifest.display_name.clone()))
                                    .children(status_badge(&status, colors)),
                            )
                            .child(div().text_size(typography::text_sm()).text_color(colors.subtle_foreground)
                                .child(crate::widgets::version_label(entry, &status))),
                    ),
            )
            .child(div().text_size(typography::text_base()).line_height(gpui::relative(1.5)).text_color(colors.muted_foreground).child(manifest.description.clone()))
            .child(render_actions(entry, &status, colors, cx)),
    );

    let tool_statuses = extensions::get(cx).tool_statuses(&manifest.id);
    // `ExtensionDetailView`: Details first, then what it contributes.
    let mut sections = vec![section("What’s included", render_contributions(entry, colors, cx), colors)];
    if let Some(sandboxes) = render_running_sandboxes(view, entry, &status, colors, cx) {
        let provider = entry.manifest.sandbox_providers().next().map(|provider| provider.id.clone());
        let refresh = provider.map(|provider| {
            Button::new("sandboxes-refresh", "Refresh")
                .leading_icon(IconName::ArrowClockwise)
                .variant(ButtonVariant::Ghost)
                .size(ButtonSize::Small)
                .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| this.refresh_sandboxes(&provider, cx)))
                .into_any_element()
        });
        sections.insert(0, section_with_action("Sandboxes", sandboxes, refresh, colors));
        if let Some(snapshots) = render_saved_snapshots(view, entry, colors, cx) {
            sections.insert(1, section("Saved Snapshots", snapshots, colors));
        }
    }
    if let Some(keys) = render_sandbox_keys(view, entry, &status, colors, cx) {
        let tuist = manifest.sandbox_providers().any(|provider| matches!(provider.id.as_str(), "tuist-linux" | "tuist-macos"));
        sections.insert(0, section(if tuist { "Connection" } else { "API Key" }, keys, colors));
    }
    if let Some(statuses) = &tool_statuses {
        sections.push(section_with_action("Language Tools", render_tools(&manifest, statuses, colors), tools_action(&manifest.id, statuses, cx), colors));
    }
    for skill in manifest.skills() {
        let Some(markdown) = &skill.content else { continue };
        let (_, _, instructions) = extensions::skills::parse_skill_file(markdown);
        let text = instructions.strip_prefix(&format!("# {}\n", skill.name)).unwrap_or(&instructions).trim();
        if !text.is_empty() {
            let preview = div()
                .p(metrics::space_xl())
                .text_size(typography::text_sm())
                .line_height(typography::text_sm() * 1.6)
                .text_color(colors.foreground)
                .child(text.to_owned());
            sections.push(section("Instructions", preview.into_any_element(), colors));
        }
    }
    if let Some(permissions) = render_permissions(&manifest, colors) {
        sections.push(section("Permissions", permissions, colors));
    }

    let body = div()
        .flex()
        .flex_col()
        .gap(metrics::space::page())
        .w_full()
        .when(!embedded, |this| this.max_w(px(800.)).mx_auto().px(metrics::space_2xl()).pt(metrics::space_xl()).pb(metrics::space::broad()))
        .child(header)
        .children(status.error.clone().map(|error| render_error(&manifest.id, error, colors, cx)))
        .children(
            tool_statuses
                .as_ref()
                .filter(|_| status.installed && status.error.is_none())
                .and_then(ToolStatuses::issue)
                .map(|(kind, message)| render_tool_issue(kind, message, colors)),
        )
        .children(sections);

    // As a page of Settings the page scrolls the extension; on its own the view does.
    if embedded {
        return div().flex().flex_col().w_full().gap(px(12.)).child(breadcrumb).child(body).into_any_element();
    }
    div()
        .flex()
        .flex_col()
        .flex_1()
        .min_h_0()
        .child(breadcrumb)
        .child(div().id("extension-detail").flex_1().min_h_0().overflow_y_scroll().child(body).scrollbar_with(&view.detail_scroll))
        .into_any_element()
}

fn render_actions(
    entry: &CatalogEntry,
    status: &ExtensionStatus,
    colors: &ThemeColors,
    cx: &mut Context<ExtensionsView>,
) -> AnyElement {
    let id = entry.manifest.id.clone();
    let mut row = div().flex().flex_wrap().items_center().gap(metrics::space_md());

    if let Some(operation) = status.operation {
        let fraction = match operation {
            Operation::Installing(fraction) => fraction,
            Operation::Uninstalling => 1.,
        };
        return row
            .child(progress_bar(fraction, px(160.), colors))
            .child(div().text_size(typography::text_sm()).text_color(colors.muted_foreground).child(operation_label(operation)))
            .into_any_element();
    }

    if status.blocked && !status.installed {
        return row
            .child(Icon::new(IconName::ShieldCheck).size(IconSize::Small).color(colors.warning))
            .child(
                div()
                    .text_size(typography::text_sm())
                    .text_color(colors.muted_foreground)
                    .child("Your organization's extension allowlist does not include this extension."),
            )
            .into_any_element();
    }

    if !status.installed {
        if let Some(native) = entry.native_agent() {
            let guide = native.guide;
            return row
                .child(Button::new("native-install-guide", "Installation guide")
                    .variant(ButtonVariant::Accent)
                    .size(ButtonSize::Small)
                    .on_click(move |_: &ClickEvent, _, cx| cx.open_outbound(guide)))
                .child(Button::new("native-detect", "Check again")
                    .variant(ButtonVariant::Ghost)
                    .size(ButtonSize::Small)
                    .on_click(move |_: &ClickEvent, _, cx| {
                        if let Some(refresh) = cx.try_global::<extensions::AgentHost>().map(|host| host.refresh.clone()) {
                            refresh(cx);
                        }
                    }))
                .into_any_element();
        }
        if let Some(reason) = &status.unavailable {
            return row.child(div().text_size(typography::text_sm()).text_color(colors.muted_foreground).child(reason.clone())).into_any_element();
        }
        let install_id = id.clone();
        let size = entry.manifest.package_for(&platform()).map(|package| format!(" · {}", format_size(package.size)));
        row = row.child(
            Button::new("extension-install", "Install")
                .leading_icon(IconName::Download)
                .variant(ButtonVariant::Accent)
                .size(ButtonSize::Small)
                .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| this.install(&install_id, window, cx))),
        );
        if let Some(size) = size {
            row = row.child(div().text_size(typography::text_sm()).text_color(colors.subtle_foreground).child(size.trim_start_matches(" · ").to_string()));
        }
        return row.into_any_element();
    }

    // Everything that acts on the extension is one joined control: Update, what it contributes,
    // its key, Uninstall. Separately they read as four unrelated buttons on a page that has no
    // other buttons; joined they read as the one place this extension is acted on.
    let mut actions: Vec<AnyElement> = Vec::new();

    if !status.external && !status.blocked && status.unavailable.is_none()
        && let Some(agent) = entry.manifest.agents().next()
        && let Some(host) = cx.try_global::<extensions::AgentHost>()
        && let Some(version) = (host.status)(&agent.id, cx).rollback_version
    {
        let rollback = host.rollback.clone();
        let agent = agent.id.clone();
        actions.push(
            Button::new("agent-rollback", format!("Restore v{version}"))
                .variant(ButtonVariant::Ghost)
                .size(ButtonSize::Small)
                .on_click(move |_, _, cx| rollback(&agent, &version, cx))
                .into_any_element(),
        );
    }

    if !status.can_update() && !status.external && !status.blocked && status.unavailable.is_none()
        && let Some(agent) = entry.manifest.agents().next()
        && let Some(host) = cx.try_global::<extensions::AgentHost>()
        && (host.status)(&agent.id, cx).needs_repair
    {
        let repair_id = id.clone();
        actions.push(
            Button::new("agent-repair", "Repair")
                .size(ButtonSize::Small)
                .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| this.install(&repair_id, window, cx)))
                .into_any_element(),
        );
    }

    if status.can_update() {
        let update_id = id.clone();
        actions.push(
            Button::new("extension-update", "Update")
                .leading_icon(IconName::ArrowClockwise)
                .variant(ButtonVariant::Ghost)
                .size(ButtonSize::Small)
                .tone(ui::ButtonTone::Accent)
                .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| this.install(&update_id, window, cx)))
                .into_any_element(),
        );
    }

    if status.enabled {
        let manifest = &entry.manifest;
        if let Some(theme) = manifest.themes().next() {
            let current = &cx.theme().id;
            let in_use = manifest.themes().any(|theme| theme.id == *current);
            let theme_id = theme.id.clone();
            actions.push(
                Button::new("extension-use-theme", if in_use { "Theme in Use" } else { "Use Theme" })
                    .leading_icon(IconName::Palette)
                    .variant(ButtonVariant::Ghost)
                    .size(ButtonSize::Small)
                    .disabled(in_use)
                    .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| this.use_theme(&theme_id, cx)))
                    .into_any_element(),
            );
        }
        if let Some(icon_theme) = manifest.icon_themes().next() {
            let active = extensions::active_icon_theme_id(cx);
            let in_use = manifest.icon_themes().any(|theme| theme.id == active);
            let icon_theme_id = icon_theme.id.clone();
            let several = manifest.icon_themes().count() > 1;
            actions.push(
                Button::new("extension-use-icons", if in_use { "Icons in Use" } else { "Use Icons" })
                    .leading_icon(IconName::Files)
                    .variant(ButtonVariant::Ghost)
                    .size(ButtonSize::Small)
                    .disabled(in_use && !several)
                    .on_click(cx.listener(move |_, _: &ClickEvent, _, cx| {
                        if several {
                            cx.emit(ExtensionsViewEvent::SelectIconTheme);
                        } else {
                            extensions::set_icon_theme(&icon_theme_id, cx);
                        }
                    }))
                    .into_any_element(),
            );
        }
        // A sandbox provider is installed the moment its manifest is: the provider itself is
        // built into Athas. What is still missing is the key, so that is the action an installed
        // one offers. Making the key is a trip to the provider's dashboard.
        if let Some((provider, url)) = manifest.sandbox_providers().find_map(|provider| Some((provider, provider.api_key_url.clone()?))) {
            let signed_in = crate::sandbox_actions::has_actions(&provider.id) && extensions::sandboxes::SandboxInventory::get(&provider.id, cx).is_some_and(|account| account.masked_key.is_some());
            let (label, icon) = if signed_in { ("Boat dashboard", IconName::OpenExternal) }
                else if matches!(provider.id.as_str(), "tuist-linux" | "tuist-macos") { ("Get a token", IconName::Key) }
                else { ("Get a Key", IconName::Key) };
            actions.push(
                Button::new("extension-sandbox-key", label)
                    .leading_icon(icon)
                    .variant(ButtonVariant::Ghost)
                    .size(ButtonSize::Small)
                    .on_click(move |_: &ClickEvent, _, cx| cx.open_outbound(&url))
                    .into_any_element(),
            );
        }
    }

    if !status.external {
        let uninstall_id = id.clone();
        actions.push(
            Button::new("extension-uninstall", "Uninstall")
                .leading_icon(IconName::Trash)
                .variant(ButtonVariant::Ghost)
                .size(ButtonSize::Small)
                .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| this.uninstall(&uninstall_id, cx)))
                .into_any_element(),
        );
    }

    if !actions.is_empty() {
        let mut group = ui::ButtonGroup::new();
        for (index, action) in actions.into_iter().enumerate() {
            if index > 0 {
                group = group.child(ui::ButtonGroupSeparator::new());
            }
            group = group.child(action);
        }
        row = row.child(group);
    }

    // An agent is its program: there or not, with nothing to switch off in between. One found
    // on the machine is the user's own install, which is why it has no Uninstall here.
    if entry.kind == extensions::ExtensionKind::Agent {
        let notice = entry.manifest.agents().next().and_then(|agent| {
            (cx.try_global::<extensions::AgentHost>()?.status)(&agent.id, cx).check_notice
        });
        if let Some(notice) = notice {
            row = row.child(div().text_size(typography::text_sm()).text_color(colors.muted_foreground).child(notice));
        } else if status.external && !status.can_update() && let Some(native) = entry.native_agent() {
            let guide = native.guide;
            row = row.child(Button::new("agent-guide", "Setup guide").variant(ButtonVariant::Ghost).size(ButtonSize::Small)
                .on_click(move |_, _, cx| cx.open_outbound(guide)));
        }
        return row.into_any_element();
    }

    let enabled = status.enabled;
    let toggle_id = id.clone();
    let view = cx.entity().downgrade();
    row.child(
        div()
            .flex()
            .items_center()
            .gap(px(8.))
            .ml(px(4.))
            .text_size(typography::text_sm())
            .text_color(colors.muted_foreground)
            .child(Switch::new("extension-enabled", enabled).label("Enable extension").on_change(move |enabled, _, cx| {
                view.update(cx, |view, cx| view.set_enabled(&toggle_id, enabled, cx)).ok();
            }))
            .child(if enabled { "Enabled" } else { "Disabled" }),
    )
    .into_any_element()
}

fn platform() -> String {
    #[cfg(not(target_family = "wasm"))]
    return extensions::installer::platform();
    #[cfg(target_family = "wasm")]
    "web".to_string()
}

fn render_error(id: &str, error: SharedString, colors: &ThemeColors, cx: &mut Context<ExtensionsView>) -> AnyElement {
    let id = id.to_string();
    div()
        .flex()
        .items_start()
        .gap(px(8.))
        .px(px(12.))
        .py(px(8.))
        .rounded(metrics::radius_lg())
        .bg(colors.destructive_soft)
        .child(div().pt(px(1.)).child(Icon::new(IconName::WarningCircle).size(IconSize::Small).color(colors.destructive)))
        .child(
            div()
                .flex()
                .flex_col()
                .flex_1()
                .min_w_0()
                .gap(px(2.))
                .text_size(typography::text_sm())
                .child(div().font_weight(typography::MEDIUM).text_color(colors.foreground).child("The extension could not be installed"))
                .child(div().text_color(colors.muted_foreground).child(error)),
        )
        .child(
            Button::icon("extension-dismiss-error", IconName::X)
                .size(ButtonSize::XSmall)
                .tooltip("Dismiss")
                .on_click(cx.listener(move |_, _, _, cx| extensions::dismiss_error(&id, cx))),
        )
        .into_any_element()
}

fn section(title: &'static str, body: AnyElement, colors: &ThemeColors) -> AnyElement {
    section_with_action(title, body, None, colors)
}

fn section_with_action(title: &'static str, body: AnyElement, action: Option<AnyElement>, colors: &ThemeColors) -> AnyElement {
    div()
        .flex()
        .flex_col()
        .gap(px(8.))
        .child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .min_h(px(24.))
                .child(
                    div()
                        .text_size(typography::text_sm())
                        .font_weight(typography::SEMIBOLD)
                        .text_color(colors.foreground)
                        .child(title),
                )
                .children(action),
        )
        .child(ui::Card::new().layout(ui::CardLayout::Flush).radius(metrics::island_radius()).child(body))
        .into_any_element()
}

/// One line of a section: a label column and its value.
/// The key each of this extension's sandbox providers is reached with: what is saved, and the
/// one place to type a new one. Only for an installed extension -- a provider that is not on is
/// not asking for anything.
fn render_sandbox_keys(
    view: &ExtensionsView,
    entry: &CatalogEntry,
    status: &ExtensionStatus,
    colors: &ThemeColors,
    cx: &mut Context<ExtensionsView>,
) -> Option<AnyElement> {
    if !status.installed {
        return None;
    }
    // Only the providers that want a key. Docker's row would be a field with nothing to type
    // in it and a Remove button for a key that cannot exist.
    #[cfg(not(target_family = "wasm"))]
    let providers: Vec<_> = entry
        .manifest
        .sandbox_providers()
        .filter(|provider| sandbox::providers::auth(&provider.id) == Some(sandbox::providers::Auth::ApiKey))
        .cloned()
        .collect();
    #[cfg(target_family = "wasm")]
    let providers: Vec<_> = entry.manifest.sandbox_providers().cloned().collect();
    if providers.is_empty() {
        return None;
    }
    let rows = providers.into_iter().enumerate().map(|(index, provider)| {
        let id = provider.id.clone();
        let tuist = matches!(id.as_str(), "tuist-linux" | "tuist-macos");
        let editing = view.editing_key() == Some(id.as_str());
        let account = extensions::sandboxes::SandboxInventory::get(&id, cx);
        let saved = account.as_ref().map(|account| account.masked_key.clone());
        let unavailable = account.as_ref().is_some_and(|account| account.key_unavailable());
        #[cfg(not(target_family = "wasm"))]
        let signs_in = sandbox::providers::signs_in(&id);
        #[cfg(target_family = "wasm")]
        let signs_in = false;
        let signing_in = view.signing_in().filter(|signing| signing.provider == id);
        let detail: SharedString = match &saved {
            _ if signing_in.is_some() => match signing_in.and_then(|signing| signing.code.clone()) {
                Some(_) => "Finish signing in in the browser. The page shows this code:".into(),
                None => format!("Opening {}'s sign-in in the browser…", provider.name).into(),
            },
            _ if view.checking_key() => format!("Checking the key with {}…", provider.name).into(),
            Some(Some(_)) if tuist && editing => "Shared by Tuist Linux and macOS. Leave Token blank to keep the saved token.".into(),
            _ if tuist && editing => "Enter your token and the account that should own the sandboxes. Shared by both platforms.".into(),
            _ if editing => "The key is kept in this computer's keychain, never in settings.".into(),
            Some(Some(mask)) if tuist => format!("Shared Tuist connection · {mask}. Removing it disconnects both platforms.").into(),
            Some(Some(mask)) => format!("Saved in the keychain · {mask}").into(),
            Some(None) if unavailable => "Couldn’t read the API key. Allow keychain access and try again.".into(),
            Some(None) if signs_in => "Sign in to create and manage Linux sandboxes here.".into(),
            Some(None) => "Not set. Athas cannot reach this provider without it.".into(),
            None => "Checking the keychain…".into(),
        };
        let control = if editing && tuist {
            let this = cx.entity().downgrade();
            div()
                .flex().flex_col().w_full().max_w(metrics::dock_default_width()).gap(metrics::space::cozy())
                .child(div().flex().flex_col().gap(metrics::space::snug())
                    .child("Token").child(view.key_field()))
                .child(div().flex().flex_col().gap(metrics::space::snug())
                    .child("Account").child(view.tuist_account_input.clone()))
                .child(ui::AccordionItem::new("tuist-advanced", "Advanced settings")
                    .aria_label("Advanced settings")
                    .open(view.tuist_advanced)
                    .on_toggle(move |open, _, cx| {
                        this.update(cx, |this, cx| { this.tuist_advanced = open; cx.notify(); }).ok();
                    })
                    .child(div().flex().flex_col().gap(metrics::space::snug())
                        .child("Server URL").child(view.tuist_server_input.clone())
                        .child(div().text_color(colors.muted_foreground).child("Only send your token to a server you trust."))))
                .child(div().flex().gap(metrics::space::cozy())
                    .child(Button::new(("sandbox-key-save", index), "Save connection")
                        .variant(ButtonVariant::Accent).size(ButtonSize::Small)
                        .disabled(view.checking_key())
                        .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.save_key(cx))))
                    .child(Button::new(("sandbox-key-cancel", index), "Cancel")
                        .variant(ButtonVariant::Ghost).size(ButtonSize::Small)
                        .disabled(view.checking_key())
                        .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.cancel_key_entry(cx)))))
                .into_any_element()
        } else if editing {
            div()
                .flex()
                .items_center()
                .gap(px(6.))
                .child(div().w(px(260.)).child(view.key_field()))
                .child(
                    Button::new(("sandbox-key-save", index), "Save")
                        .variant(ButtonVariant::Accent)
                        .size(ButtonSize::Small)
                        .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.save_key(cx))),
                )
                .child(
                    Button::new(("sandbox-key-cancel", index), "Cancel")
                        .variant(ButtonVariant::Ghost)
                        .size(ButtonSize::Small)
                        .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.cancel_key_entry(cx))),
                )
                .into_any_element()
        } else if signing_in.is_some() {
            ui::ButtonGroup::new()
                .child(
                    Button::new(("sandbox-sign-in-reopen", index), "Open Page")
                        .leading_icon(IconName::OpenExternal)
                        .variant(ButtonVariant::Ghost)
                        .size(ButtonSize::Small)
                        .disabled(signing_in.is_some_and(|signing| signing.url.is_none()))
                        .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.reopen_sign_in(cx))),
                )
                .child(ui::ButtonGroupSeparator::new())
                .child(
                    Button::new(("sandbox-sign-in-cancel", index), "Cancel")
                        .variant(ButtonVariant::Ghost)
                        .size(ButtonSize::Small)
                        .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.cancel_sign_in(cx))),
                )
                .into_any_element()
        } else if unavailable {
            let provider = id.clone();
            Button::new(("sandbox-retry-key", index), "Retry")
                .leading_icon(IconName::ArrowClockwise)
                .variant(ButtonVariant::Ghost)
                .size(ButtonSize::Small)
                .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| this.refresh_sandboxes(&provider, cx)))
                .into_any_element()
        } else {
            let has_key = matches!(saved, Some(Some(_)));
            let edit_id = id.clone();
            let remove_id = id.clone();
            let sign_in_id = id.clone();
            // Signing in is the way most people have: no dashboard, no copying a key. Pasting
            // one stays beside it for a key made with narrower scopes.
            let sign_in = (signs_in && !has_key).then(|| {
                Button::new(("sandbox-sign-in", index), format!("Sign In with {}", provider.name))
                    .variant(ButtonVariant::Accent)
                    .size(ButtonSize::Small)
                    .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| this.start_sign_in(&sign_in_id, cx)))
            });
            let mut group = ui::ButtonGroup::new().child(
                Button::new(("sandbox-key-edit", index), if tuist { if has_key { "Edit connection" } else { "Connect Tuist" } } else if has_key { "Replace" } else { "Add Key" })
                    .leading_icon(IconName::Key)
                    .variant(ButtonVariant::Ghost)
                    .size(ButtonSize::Small)
                    .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| this.start_key_entry(&edit_id, window, cx))),
            );
            if has_key {
                group = group.child(ui::ButtonGroupSeparator::new()).child(
                    Button::new(("sandbox-key-remove", index), "Remove")
                        .variant(ButtonVariant::Ghost)
                        .size(ButtonSize::Small)
                        .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| this.remove_key(&remove_id, cx))),
                );
            }
            div().flex().items_center().gap(metrics::space::cozy()).children(sign_in).child(group).into_any_element()
        };
        let name = div()
            .flex()
            .items_center()
            .gap(px(6.))
            .child(provider.name.clone())
            .when(matches!(saved, Some(Some(_))), |this| {
                this.child(Icon::new(IconName::CheckCircle).size(IconSize::XSmall).color(colors.success))
            });
        div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap(px(12.))
            .px(px(12.))
            .py(px(8.))
            .border_b_1()
            .border_color(colors.divider)
            .text_size(typography::text_sm())
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_w(px(200.))
                    .gap(px(2.))
                    .child(div().text_color(colors.foreground).child(name))
                    .child(div().text_color(colors.muted_foreground).child(detail))
                    .children(signing_in.and_then(|signing| signing.code.clone().map(|code| (code, signing.copied))).map(|(code, copied)| {
                        // The code is the thing to compare with the page, or to type there:
                        // one click puts it on the clipboard.
                        div().flex().pt(metrics::space::snug()).child(
                            Button::new(("sandbox-sign-in-code", index), code)
                                .leading_icon(if copied { IconName::Check } else { IconName::Copy })
                                .variant(ButtonVariant::Outline)
                                .size(ButtonSize::Small)
                                .tooltip(if copied { "Copied" } else { "Copy the code" })
                                .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.copy_sign_in_code(cx))),
                        )
                    })),
            )
            .child(control)
            .into_any_element()
    });
    let error = view.key_error().map(|message| {
        div()
            .px(px(12.))
            .py(px(8.))
            .text_size(typography::text_sm())
            .text_color(colors.destructive)
            .border_b_1()
            .border_color(colors.divider)
            .child(message)
    });
    Some(
        div()
            .flex()
            .flex_col()
            .children(rows)
            .children(error)
            .into_any_element(),
    )
}

/// What the account has right now, with what each one is made of and when the provider will
/// stop it. The point of a key is that this can be asked at all, so it is the first thing a
/// working key shows.
fn render_running_sandboxes(
    view: &ExtensionsView,
    entry: &CatalogEntry,
    status: &ExtensionStatus,
    colors: &ThemeColors,
    cx: &mut Context<ExtensionsView>,
) -> Option<AnyElement> {
    if !status.installed {
        return None;
    }
    let provider = entry.manifest.sandbox_providers().next()?;
    let id = provider.id.clone();
    // A key is the price of asking, for the providers that charge it. Docker is asked straight
    // away, because there is nothing to authenticate.
    #[cfg(not(target_family = "wasm"))]
    let needs_key = sandbox::providers::auth(&id) == Some(sandbox::providers::Auth::ApiKey);
    #[cfg(target_family = "wasm")]
    let needs_key = true;
    let account = extensions::sandboxes::SandboxInventory::get(&id, cx);
    if needs_key && account.as_ref().is_none_or(|account| account.masked_key.is_none()) {
        return None;
    }
    let line = |content: AnyElement| {
        div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap(px(12.))
            .px(px(12.))
            .py(px(8.))
            .border_b_1()
            .border_color(colors.divider)
            .text_size(typography::text_sm())
            .child(content)
    };
    let has_actions = crate::sandbox_actions::has_actions(&id);
    // What the last action came to, above the rows it was about.
    let notice = view.sandbox_notice().filter(|_| has_actions).map(|(message, failed)| {
        line(div().text_color(if *failed { colors.destructive } else { colors.muted_foreground }).child(message.clone()).into_any_element()).into_any_element()
    });
    let section = div().flex().flex_col().children(notice);
    let listed = match account.as_ref().map(|account| account.listed.as_deref()) {
        Some(Ok(listed)) => listed,
        result => {
            let message = match result {
                Some(Err(error)) => format!("Couldn’t load sandboxes. {error}"),
                _ => "Loading sandboxes…".to_string(),
            };
            return Some(section.child(line(div().text_color(colors.muted_foreground).child(message).into_any_element())).into_any_element());
        }
    };
    let section = if !status.enabled {
        section.child(line(div().text_color(colors.muted_foreground).child(format!("Enable {} to use it in a chat.", provider.name)).into_any_element()))
    } else if has_actions {
        use crate::sandbox_actions::PromptKind;
        if let Some(prompt) = view.sandbox_prompt().filter(|prompt| prompt.kind == PromptKind::Create) {
            section.child(crate::sandbox_actions::render_prompt(view, prompt, colors, cx))
        } else {
            let create = Button::new("boat-new-sandbox", view.sandbox_busy("").unwrap_or_else(|| "New sandbox".into()))
                .leading_icon(IconName::Plus)
                .variant(ButtonVariant::Accent)
                .size(ButtonSize::Small)
                .disabled(view.sandbox_busy("").is_some())
                .on_click(cx.listener(|this, _: &ClickEvent, window, cx| this.ask("", PromptKind::Create, window, cx)));
            if listed.is_empty() {
                let empty = ui::EmptyState::new("No Boat sandboxes yet")
                    .message("Create a Linux sandbox here. Open its terminal or select it from the environment menu in a new chat under Sandboxes → Boat.")
                    .action(create);
                section.child(div().flex().justify_center().py(metrics::space_lg()).child(empty))
            } else {
                let hint = div().flex_1().min_w_0().text_color(colors.muted_foreground)
                    .child("In a new chat, open the environment menu and choose Sandboxes → Boat.");
                section.child(line(hint.into_any_element()).child(create))
            }
        }
    } else if listed.is_empty() {
        let hint = format!("In a new chat, open the environment menu and choose Sandboxes → {} → New sandbox.", provider.name);
        section.child(line(div().text_color(colors.muted_foreground).child(hint).into_any_element()))
    } else {
        section
    };
    let rows = listed.iter().enumerate().flat_map(|(index, sandbox)| {
        let stop_id = sandbox.id.clone();
        let provider_id = id.clone();
        let busy = view.sandbox_busy(&sandbox.id);
        let state: SharedString = match &busy {
            Some(what) => what.clone(),
            None if sandbox.is_running() => "Running".into(),
            None => capitalized(&sandbox.state).into(),
        };
        let mut detail = vec![sandbox.template.clone()].into_iter().filter(|part| !part.is_empty()).collect::<Vec<_>>();
        if sandbox.cpus > 0 {
            detail.push(format!("{} vCPU", sandbox.cpus));
        }
        if sandbox.memory_mb > 0 {
            detail.push(match sandbox.memory_mb % 1024 {
                0 => format!("{} GB", sandbox.memory_mb / 1024),
                _ => format!("{} MB", sandbox.memory_mb),
            });
        }
        if let Some(left) = sandbox.ends_at.as_deref().and_then(time_left) {
            detail.push(left);
        }
        let row = line(
            div()
                .flex()
                .flex_col()
                .flex_1()
                .min_w(px(200.))
                .gap(px(2.))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(8.))
                        .child(mono(sandbox.id.clone(), colors))
                        .child(div().text_color(colors.muted_foreground).child(state)),
                )
                .child(div().text_color(colors.subtle_foreground).child(detail.join(" · ")))
                .into_any_element(),
        )
        .child(if has_actions {
            // The thing most often wanted first, then everything else behind `…`.
            let primary = match sandbox.is_running() {
                true => Button::new(("sandbox-terminal", index), "Terminal")
                    .leading_icon(IconName::Terminal)
                    .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| this.open_shell(&stop_id, cx))),
                false => Button::new(("sandbox-resume", index), "Resume")
                    .leading_icon(IconName::Play)
                    .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| this.resume_sandbox(&stop_id, cx))),
            };
            let listed = sandbox.clone();
            let menu_provider = provider_id.clone();
            div()
                .flex()
                .items_center()
                .gap(metrics::space::snug())
                .child(primary.variant(ButtonVariant::Ghost).size(ButtonSize::Small).disabled(busy.is_some()))
                .child(
                    Button::icon(("sandbox-more", index), IconName::Dots)
                        .variant(ButtonVariant::Ghost)
                        .size(ButtonSize::Small)
                        .tooltip("More")
                        .disabled(busy.is_some())
                        .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| this.deploy_sandbox_menu(&menu_provider, &listed, window, cx))),
                )
                .into_any_element()
        } else {
            Button::new(("sandbox-stop", index), "Stop")
                .variant(ButtonVariant::Ghost)
                .size(ButtonSize::Small)
                .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| this.stop_sandbox(&provider_id, &stop_id, cx)))
                .into_any_element()
        })
        .into_any_element();
        let prompt = view
            .sandbox_prompt()
            .filter(|prompt| prompt.sandbox == sandbox.id && prompt.kind != crate::sandbox_actions::PromptKind::DeleteSnapshot)
            .cloned()
            .map(|prompt| crate::sandbox_actions::render_prompt(view, &prompt, colors, cx));
        std::iter::once(row).chain(prompt).collect::<Vec<_>>()
    });
    Some(section.children(rows).into_any_element())
}

/// `archived` as a row says it: `Archived`.
fn capitalized(word: &str) -> String {
    let mut chars = word.chars();
    chars.next().map(|first| first.to_uppercase().chain(chars).collect()).unwrap_or_default()
}

/// The provider's saved snapshots: each can start a new sandbox, or be deleted.
fn render_saved_snapshots(view: &ExtensionsView, entry: &CatalogEntry, colors: &ThemeColors, cx: &mut Context<ExtensionsView>) -> Option<AnyElement> {
    let provider = entry.manifest.sandbox_providers().next()?;
    if !crate::sandbox_actions::has_actions(&provider.id) {
        return None;
    }
    let snapshots = view.saved_snapshots()?;
    let line = |content: AnyElement| {
        div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap(px(12.))
            .px(px(12.))
            .py(px(8.))
            .border_b_1()
            .border_color(colors.divider)
            .text_size(typography::text_sm())
            .child(content)
    };
    if snapshots.is_empty() {
        return Some(
            line(
                div()
                    .text_color(colors.muted_foreground)
                    .child("Choose Save Snapshot from a sandbox’s ⋯ menu to keep a copy of its disk.")
                    .into_any_element(),
            )
            .into_any_element(),
        );
    }
    let rows = snapshots.iter().enumerate().flat_map(|(index, snapshot)| {
        let busy = view.sandbox_busy(&snapshot.name);
        let detail: SharedString = busy.clone().unwrap_or_else(|| snapshot.detail.clone().into());
        let (start, delete) = (snapshot.name.clone(), snapshot.name.clone());
        let row = line(
            div()
                .flex()
                .flex_col()
                .flex_1()
                .min_w(px(200.))
                .gap(px(2.))
                .child(mono(snapshot.name.clone(), colors))
                .child(div().text_color(colors.subtle_foreground).child(detail))
                .into_any_element(),
        )
        .child(
            div()
                .flex()
                .items_center()
                .gap(metrics::space::snug())
                .child(
                    Button::new(("snapshot-start", index), "New Sandbox")
                        .leading_icon(IconName::Play)
                        .variant(ButtonVariant::Ghost)
                        .size(ButtonSize::Small)
                        .disabled(!snapshot.ready || busy.is_some())
                        .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| this.start_from_snapshot(&start, cx))),
                )
                .child(
                    Button::icon(("snapshot-delete", index), IconName::Trash)
                        .variant(ButtonVariant::Ghost)
                        .size(ButtonSize::Small)
                        .tooltip("Delete")
                        .disabled(busy.is_some())
                        .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                            this.ask(&delete, crate::sandbox_actions::PromptKind::DeleteSnapshot, window, cx)
                        })),
                ),
        )
        .into_any_element();
        let prompt = view
            .sandbox_prompt()
            .filter(|prompt| prompt.sandbox == snapshot.name && prompt.kind == crate::sandbox_actions::PromptKind::DeleteSnapshot)
            .cloned()
            .map(|prompt| crate::sandbox_actions::render_prompt(view, &prompt, colors, cx));
        std::iter::once(row).chain(prompt).collect::<Vec<_>>()
    });
    Some(div().flex().flex_col().children(rows).into_any_element())
}

/// How long the provider will leave a sandbox alone, from the moment it says it will stop it.
/// `None` when the time has passed or cannot be read: a countdown that has run out says nothing.
fn time_left(ends_at: &str) -> Option<String> {
    let ends = chrono::DateTime::parse_from_rfc3339(ends_at).ok()?;
    let minutes = (ends.timestamp() - chrono::Utc::now().timestamp()) / 60;
    match minutes {
        ..=0 => None,
        1..=59 => Some(format!("stops in {minutes}m")),
        _ => Some(format!("stops in {}h{:02}m", minutes / 60, minutes % 60)),
    }
}

fn item(label: impl Into<SharedString>, value: impl IntoElement, detail: Option<SharedString>, colors: &ThemeColors) -> AnyElement {
    div()
        .flex()
        .gap(px(12.))
        .px(px(12.))
        .py(px(8.))
        .border_b_1()
        .border_color(colors.divider)
        .text_size(typography::text_sm())
        .child(div().flex_none().w(px(150.)).text_color(colors.subtle_foreground).child(label.into()))
        .child(
            div()
                .flex()
                .flex_col()
                .flex_1()
                .min_w_0()
                .gap(px(2.))
                .text_color(colors.foreground)
                .child(value)
                .children(detail.map(|detail| div().text_color(colors.muted_foreground).child(detail))),
        )
        .into_any_element()
}

fn mono(text: impl Into<SharedString>, colors: &ThemeColors) -> impl IntoElement {
    div()
        .font_family(typography::MONO_FONT)
        .text_size(typography::text_caption())
        .text_color(colors.foreground)
        .child(text.into())
}

/// The tool and how it installs: `prettier (bun)`.
fn tool_line(tool: &ToolDescriptor) -> String {
    let runtime = match tool.runtime {
        ToolRuntime::Bun => "bun",
        ToolRuntime::Node => "node",
        ToolRuntime::Python => "python",
        ToolRuntime::Go => "go",
        ToolRuntime::Rust => "cargo",
        ToolRuntime::Ruby => "gem",
        ToolRuntime::R => "R",
        ToolRuntime::System => "system",
        ToolRuntime::Binary => "binary download",
    };
    let package = tool.package.as_deref().filter(|package| *package != tool.name);
    match package {
        Some(package) => format!("{} ({runtime}, {package})", tool.name),
        None => format!("{} ({runtime})", tool.name),
    }
}

fn swatch(color: Option<&String>) -> Option<AnyElement> {
    let color: Hsla = theme::parse_color(color?)?.into();
    Some(div().size(px(14.)).rounded_full().bg(color).border_1().border_color(gpui::black().opacity(0.15)).into_any_element())
}

fn render_contributions(entry: &CatalogEntry, colors: &ThemeColors, cx: &mut Context<ExtensionsView>) -> AnyElement {
    let manifest = &entry.manifest;
    let mut items = Vec::new();

    for language in manifest.languages() {
        let mut files: Vec<String> = language.extensions.clone();
        files.extend(language.filenames.iter().cloned());
        items.push(item(
            "Language",
            div().child(language.aliases.first().cloned().unwrap_or_else(|| language.id.clone())),
            (!files.is_empty()).then(|| files.join("  ").into()),
            colors,
        ));
    }
    for theme in manifest.themes() {
        let swatches = div()
            .flex()
            .items_center()
            .gap(px(6.))
            .children(["background", "surface", "foreground", "primary"].into_iter().filter_map(|key| swatch(theme.colors.get(key))))
            .child(div().pl(px(4.)).child(theme.name.clone()));
        let appearance = if theme.appearance == "light" { "Light" } else { "Dark" };
        items.push(item("Colour theme", swatches, Some(theme.description.clone().map_or(appearance.into(), |description| format!("{appearance} · {description}").into())), colors));
    }
    let dark = cx.theme().appearance.is_dark();
    for contribution in manifest.icon_themes() {
        let loaded = extensions::get(cx).icon_theme(&contribution.id).cloned();
        let value = div().flex().flex_col().gap(px(6.)).child(contribution.name.clone()).children(loaded.map(|theme| {
            div().flex().items_center().gap(px(12.)).children(ICON_PREVIEW.iter().filter_map(|(name, is_dir)| {
                let source = theme.icon(name, *is_dir, false, dark)?;
                Some(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(4.))
                        .text_size(typography::text_caption())
                        .text_color(colors.muted_foreground)
                        .child(img(source).size(px(16.)))
                        .child(name.to_string()),
                )
            }))
        }));
        items.push(item("Icon theme", value, contribution.description.clone().map(Into::into), colors));
    }
    for server in manifest.mcp_servers() {
        let (transport, target) = match &server.config {
            McpServerConfig::Stdio { command, args, .. } => ("stdio", format!("{command} {}", args.join(" "))),
            McpServerConfig::Http { url, .. } => ("HTTP", url.clone()),
            McpServerConfig::Sse { url, .. } => ("SSE", url.clone()),
        };
        let needs = match &server.config {
            McpServerConfig::Stdio { env, .. } => env.clone(),
            McpServerConfig::Http { headers, .. } | McpServerConfig::Sse { headers, .. } => headers.clone(),
        };
        let mut detail = server.setup_note.clone().unwrap_or_default();
        if !needs.is_empty() && detail.is_empty() {
            detail = format!("Needs {}", needs.join(", "));
        }
        items.push(item(
            format!("MCP server ({transport})"),
            div().flex().flex_col().gap(px(2.)).child(server.name.clone()).child(mono(target.trim().to_string(), colors)),
            (!detail.is_empty()).then(|| detail.into()),
            colors,
        ));
    }
    for agent in manifest.agents() {
        let install = agent
            .install
            .as_ref()
            .and_then(|install| install.get("package").or_else(|| install.get("runtime")))
            .and_then(|value| value.as_str())
            .map(|package| format!("Catalog package · {package}"));
        items.push(item(
            if entry.native_agent().is_some() { "Native agent" } else { "ACP agent" },
            div().flex().flex_col().gap(px(2.)).child(agent.name.clone()).child(mono(agent.binary_name.clone(), colors)),
            install.map(Into::into),
            colors,
        ));
    }
    for skill in manifest.skills() {
        let command = format!("/{}", extensions::skills::command_name(&skill.name));
        let tags = (!skill.tags.is_empty()).then(|| skill.tags.join(" · ").into());
        items.push(item("Skill command", mono(command, colors), tags, colors));
    }
    for provider in manifest.sandbox_providers() {
        items.push(item("Sandbox", div().child(provider.name.clone()), provider.description.clone().map(Into::into), colors));
    }
    for integration in manifest.integrations() {
        items.push(item("App", div().child(integration.name.clone()), integration.description.clone().map(Into::into), colors));
    }
    if manifest.ai_providers().next().is_some() || manifest.main.is_some() {
        items.push(item("Extension view", div().child("Runs its own view inside Athas"), None, colors));
    }
    if items.is_empty() {
        items.push(item("Nothing", div().text_color(colors.muted_foreground).child("This extension declares no contributions."), None, colors));
    }
    div().flex().flex_col().children(items).into_any_element()
}

fn render_tool_issue(kind: ToolKind, message: SharedString, colors: &ThemeColors) -> AnyElement {
    div()
        .flex()
        .items_start()
        .gap(px(8.))
        .px(px(12.))
        .py(px(8.))
        .rounded(metrics::radius_lg())
        .bg(colors.destructive_soft)
        .child(div().pt(px(1.)).child(Icon::new(IconName::WarningCircle).size(IconSize::Small).color(colors.destructive)))
        .child(
            div()
                .flex()
                .flex_col()
                .flex_1()
                .min_w_0()
                .gap(px(2.))
                .text_size(typography::text_sm())
                .child(div().font_weight(typography::MEDIUM).text_color(colors.foreground).child(format!("The {} could not be installed", kind.label().to_lowercase())))
                .child(div().text_color(colors.muted_foreground).child(message)),
        )
        .into_any_element()
}

/// Install, reinstall or check the tools again, unless they are installing.
fn tools_action(id: &str, statuses: &ToolStatuses, cx: &mut Context<ExtensionsView>) -> Option<AnyElement> {
    if statuses.is_installing() {
        return None;
    }
    let all_installed = statuses.iter().all(|(_, state)| *state == ToolState::Installed);
    let install_id = id.to_string();
    let check_id = id.to_string();
    Some(
        div()
            .flex()
            .items_center()
            .gap(px(4.))
            .child(
                Button::icon("extension-tools-check", IconName::ArrowClockwise)
                    .size(ButtonSize::Small)
                    .tooltip("Check Again")
                    .on_click(cx.listener(move |_, _: &ClickEvent, _, cx| extensions::refresh_tool_status(&check_id, cx).detach())),
            )
            .child(
                Button::new("extension-tools-install", if all_installed { "Reinstall Tools" } else { "Install Tools" })
                    .leading_icon(IconName::Download)
                    .size(ButtonSize::Small)
                    .variant(if statuses.missing() { ButtonVariant::Accent } else { ButtonVariant::Ghost })
                    .on_click(cx.listener(move |_, _: &ClickEvent, _, cx| extensions::install_tools(&install_id, cx).detach())),
            )
            .into_any_element(),
    )
}

fn render_tools(manifest: &ExtensionManifest, statuses: &ToolStatuses, colors: &ThemeColors) -> AnyElement {
    let rows = statuses.iter().filter_map(|(kind, state)| {
        let tool = kind.descriptor(manifest)?;
        let state_element: AnyElement = match state {
            ToolState::Installing(fraction) => div()
                .flex()
                .items_center()
                .gap(px(8.))
                .text_size(typography::text_caption())
                .text_color(colors.muted_foreground)
                .child(progress_bar(*fraction, px(96.), colors))
                .child(if *fraction > 0. { format!("{}%", (fraction * 100.).round() as u32) } else { "Installing".into() })
                .into_any_element(),
            ToolState::Installed => ui::Badge::new("Installed").tone(ui::Tone::Success).into_any_element(),
            ToolState::NotInstalled => ui::Badge::new("Not installed").into_any_element(),
            ToolState::Failed(_) => ui::Badge::new("Failed").tone(ui::Tone::Danger).into_any_element(),
            ToolState::Unknown => ui::Badge::new("Checking").into_any_element(),
        };
        let detail = match state {
            ToolState::Failed(message) => Some(message.clone()),
            _ => (!tool.args.is_empty()).then(|| tool.args.join(" ").into()),
        };
        Some(item(
            kind.label(),
            div()
                .flex()
                .items_center()
                .justify_between()
                .gap(px(8.))
                .child(div().min_w_0().truncate().child(tool_line(tool)))
                .child(div().flex_none().child(state_element)),
            detail,
            colors,
        ))
    });
    div().flex().flex_col().children(rows.collect::<Vec<_>>()).into_any_element()
}

fn render_permissions(manifest: &ExtensionManifest, colors: &ThemeColors) -> Option<AnyElement> {
    let permissions = manifest.permissions.as_ref()?;
    let mut items = Vec::new();
    if !permissions.network.is_empty() {
        items.push(item("Network", mono(permissions.network.join("  "), colors), None, colors));
    }
    let flags = [
        (permissions.secrets, "Secrets", "Stores tokens in the system keychain"),
        (permissions.workspace.as_deref() == Some("read"), "Workspace", "Reads files in the open project"),
        (permissions.open_external, "Open links", "Opens pages in the browser"),
        (permissions.clipboard_write, "Clipboard", "Writes to the clipboard"),
    ];
    for (granted, label, description) in flags {
        if granted {
            items.push(item(label, div().child(description), None, colors));
        }
    }
    if !permissions.settings.is_empty() {
        items.push(item("Settings", mono(permissions.settings.join("  "), colors), None, colors));
    }
    (!items.is_empty()).then(|| div().flex().flex_col().children(items).into_any_element())
}
