//! The extension manager (`src/extensions/ui/components/extensions-view.tsx`): the catalog
//! by category with search, each extension's page, install, update, uninstall, enable and
//! disable with progress and errors; and the icon theme picker.

mod detail;
mod extension_dialog;
mod extension_view;
mod icon_theme_picker;
mod install_prompt;
mod local_models;
#[cfg(not(target_family = "wasm"))]
mod model_hub;
mod sandbox_actions;
mod tool_watch;
pub mod ui_extensions;
mod widgets;

use ui::CardFill as _;
use extensions::sandboxes::{Account, SandboxInventory};
use extensions::{CatalogEntry, CatalogSource, ExtensionKind, ExtensionStatus, Extensions};
use ui::scale::px;
use gpui::{
    AnyElement, App, Context, EventEmitter, FocusHandle, Focusable, KeyBinding, ScrollHandle,
    SharedString, Subscription, Window, actions, div, prelude::*,
};
use theme::{ActiveTheme, ThemeColors};
use ui::{
    Button, ButtonSize, ButtonVariant, EmptyState, Icon, IconName, IconSize, InputAppearance, TextInput, TextInputEvent,
    WithScrollbar, metrics, typography,
};

pub use extension_dialog::ExtensionDialog;
pub use extension_view::{ExtensionView, Surface as ExtensionViewSurface};
pub use icon_theme_picker::IconThemePickerDelegate;
pub use install_prompt::prompt_for_path as prompt_install_for_path;
use widgets::{extension_icon, operation_label};

/// How often an open integration page re-lists its running sandboxes while the window is in front.
const SANDBOX_POLL: std::time::Duration = std::time::Duration::from_secs(30);

actions!(extensions_ui, [Back, FocusSearch]);

/// Binds the view's keys; call once at start-up.
pub fn init(cx: &mut App) {
    ui::bind_keys_once(cx, "extensions_ui", |cx| {
        cx.bind_keys([
            KeyBinding::new("escape", Back, Some("Extensions")),
            KeyBinding::new("cmd-f", FocusSearch, Some("Extensions")),
            KeyBinding::new("ctrl-f", FocusSearch, Some("Extensions")),
        ]);
    });
    tool_watch::init(cx);
    ui_extensions::init(cx);
    extensions::local_models::init(cx);
}

/// What the view asks of the workbench.
#[derive(Clone, Debug, PartialEq)]
pub enum ExtensionsViewEvent {
    /// The tab's title: "Integrations", or the name of the extension whose page is open.
    TitleChanged(SharedString),
    /// Open the colour theme picker, after a theme extension was installed.
    SelectTheme,
    /// Open the icon theme picker.
    SelectIconTheme,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Scope {
    #[default]
    Browse,
    Installed,
    Updates,
}

impl Scope {
    fn id(self) -> &'static str {
        match self {
            Self::Browse => "all",
            Self::Installed => "installed",
            Self::Updates => "updates",
        }
    }

    fn admits(self, status: &ExtensionStatus) -> bool {
        match self {
            Self::Browse => true,
            Self::Installed => status.installed || status.operation.is_some(),
            Self::Updates => status.can_update(),
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Filter {
    scope: Scope,
    kind: Option<ExtensionKind>,
}

impl Filter {
    fn from_setting(value: &str) -> Self {
        let (scope, kind) = value.split_once(':').unwrap_or((value, ""));
        let scope = match scope {
            "installed" => Scope::Installed,
            "updates" => Scope::Updates,
            _ => return Self { scope: Scope::Browse, kind: ExtensionKind::from_id(value) },
        };
        Self { scope, kind: ExtensionKind::from_id(kind) }
    }

    fn setting(self) -> String {
        match (self.scope, self.kind) {
            (_, None) => self.scope.id().into(),
            (Scope::Browse, Some(kind)) => kind.id().into(),
            (scope, Some(kind)) => format!("{}:{}", scope.id(), kind.id()),
        }
    }
}

/// What the Models category narrows its list to.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum ModelFilter {
    #[default]
    All,
    Fits,
    Coding,
    Vision,
    Reasoning,
}

impl ModelFilter {
    const ALL: [ModelFilter; 5] = [ModelFilter::All, ModelFilter::Fits, ModelFilter::Coding, ModelFilter::Vision, ModelFilter::Reasoning];

    fn id(self) -> &'static str {
        match self {
            ModelFilter::All => "all",
            ModelFilter::Fits => "fits",
            ModelFilter::Coding => "coding",
            ModelFilter::Vision => "vision",
            ModelFilter::Reasoning => "reasoning",
        }
    }

    fn label(self) -> &'static str {
        match self {
            ModelFilter::All => "All",
            ModelFilter::Fits => "Fits this machine",
            ModelFilter::Coding => "Coding",
            ModelFilter::Vision => "Vision",
            ModelFilter::Reasoning => "Reasoning",
        }
    }
}

#[derive(Default)]
struct CatalogPage {
    entries: Vec<(CatalogEntry, ExtensionStatus)>,
    kinds: Vec<ExtensionKind>,
    installed: usize,
    updates: usize,
}

pub struct ExtensionsView {
    focus_handle: FocusHandle,
    search: gpui::Entity<TextInput>,
    /// The extension whose page is open.
    selected: Option<String>,
    list_scroll: ScrollHandle,
    columns: std::rc::Rc<std::cell::Cell<usize>>,
    detail_scroll: ScrollHandle,
    /// Set when the view is a page of Settings: it flows in that page, which scrolls it.
    page_scroll: Option<ScrollHandle>,
    /// The catalog size the search placeholder was written for.
    placeholder_total: Option<usize>,
    /// The provider whose key is being typed, if any.
    editing_key: Option<String>,
    key_input: gpui::Entity<TextInput>,
    /// Why the last key was refused, when it was.
    key_error: Option<SharedString>,
    /// A key is being checked against the provider right now.
    checking_key: bool,
    /// A sign-in waiting in the browser: the provider, and the code its page shows. Dropping it
    /// is what cancels: the loop asking the provider stops when it is no longer this one.
    signing_in: Option<SigningIn>,
    /// Counts sign-ins, so a loop left over from a cancelled one never mistakes a new one for its own.
    sign_in_attempts: u32,
    /// The `…` menu of a sandbox row, while it is open.
    open_menu: Option<ui::OpenMenu>,
    /// A question asked over the page, such as installing a build with no published checksum.
    confirm: Option<(gpui::Entity<ui::AlertDialog>, Subscription)>,
    /// The question under a sandbox row (a port, a name, a delete), and the field it types in.
    sandbox_prompt: Option<sandbox_actions::Prompt>,
    prompt_input: gpui::Entity<TextInput>,
    /// The sandbox (or snapshot) an action is running on, and what the row says meanwhile.
    sandbox_busy: std::collections::HashMap<String, SharedString>,
    /// What the last action came to; `true` when it failed.
    sandbox_notice: Option<(SharedString, bool)>,
    /// The provider's saved snapshots, once asked.
    saved_snapshots: Option<Vec<sandbox_actions::SnapshotRow>>,
    /// Hugging Face in the Models category.
    #[cfg(not(target_family = "wasm"))]
    hub: model_hub::Hub,
    model_filter: ModelFilter,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<ExtensionsViewEvent> for ExtensionsView {}

impl Focusable for ExtensionsView {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl ExtensionsView {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let search = cx.new(|cx| {
            TextInput::new(window, cx)
                .placeholder("Search integrations")
                .appearance(InputAppearance::Search)
                .leading_icon(IconName::Search)
        });
        #[cfg(not(target_family = "wasm"))]
        let mut last_boat = std::rc::Weak::new();
        let mut subscriptions = vec![
            cx.observe_global::<SandboxInventory>(move |this, cx| {
                #[cfg(not(target_family = "wasm"))]
                if let Some(account) = SandboxInventory::get(sandbox::boat::ID, cx)
                    && !last_boat.ptr_eq(&std::rc::Rc::downgrade(&account))
                    && this.selected.as_ref().and_then(|id| extensions::get(cx).entry(id))
                        .is_some_and(|entry| entry.manifest.sandbox_providers().any(|provider| sandbox_actions::has_actions(&provider.id)))
                {
                    last_boat = std::rc::Rc::downgrade(&account);
                    if account.masked_key.is_some() {
                        this.refresh_snapshots(cx);
                    } else {
                        this.saved_snapshots = None;
                    }
                }
                #[cfg(target_family = "wasm")]
                let _ = this;
                cx.notify();
            }),
            cx.observe_global::<ui_extensions::UiExtensions>(|_, cx| cx.notify()),
            cx.subscribe(&search, |this, input, event: &TextInputEvent, cx| match event {
                TextInputEvent::Changed(_) => {
                    this.scroll_to_top();
                    cx.notify();
                }
                TextInputEvent::Cancelled => input.update(cx, |input, cx| input.set_text("", cx)),
                _ => {}
            }),
            cx.observe_global::<Extensions>(|this, cx| {
                this.sync_search_placeholder(cx);
                cx.notify();
            }),
            cx.observe_global::<settings::SettingsStore>(|_, cx| cx.notify()),
        ];
        // No Refresh or Check Again buttons on an integration's page: coming back to the window
        // checks its tools, machine and sandboxes again, and running sandboxes are re-listed every
        // 30 seconds while the page is in front.
        subscriptions.push(cx.observe_window_activation(window, |this: &mut Self, window, cx| {
            if window.is_window_active() {
                this.follow_selected(true, cx);
            }
        }));
        cx.spawn_in(window, async move |this, cx| {
            loop {
                cx.background_executor().timer(SANDBOX_POLL).await;
                let alive = this.update_in(cx, |this, window, cx| {
                    if window.is_window_active() {
                        this.follow_selected(false, cx);
                    }
                });
                if alive.is_err() {
                    break;
                }
            }
        })
        .detach();
        extensions::local_models::refresh(cx);
        if matches!(extensions::get(cx).catalog_source(), CatalogSource::Empty | CatalogSource::Cached) {
            extensions::refresh_catalog(cx).detach();
        }
        let prompt_input = cx.new(|cx| TextInput::new(window, cx).appearance(InputAppearance::Field));
        subscriptions.push(cx.subscribe(&prompt_input, |this, _, event: &TextInputEvent, cx| match event {
            TextInputEvent::Confirmed => this.confirm_prompt(cx),
            TextInputEvent::Cancelled => this.cancel_prompt(cx),
            _ => {}
        }));
        let key_input = cx.new(|cx| {
            TextInput::new(window, cx).placeholder("Paste the API key").appearance(InputAppearance::Field).masked()
        });
        Self {
            focus_handle: cx.focus_handle(),
            search,
            key_input,
            key_error: None,
            checking_key: false,
            signing_in: None,
            sign_in_attempts: 0,
            open_menu: None,
            confirm: None,
            sandbox_prompt: None,
            prompt_input,
            sandbox_busy: Default::default(),
            sandbox_notice: None,
            saved_snapshots: None,
            #[cfg(not(target_family = "wasm"))]
            hub: Default::default(),
            model_filter: ModelFilter::default(),
            editing_key: None,
            selected: None,
            list_scroll: ScrollHandle::new(),
            columns: std::rc::Rc::new(std::cell::Cell::new(1)),
            detail_scroll: ScrollHandle::new(),
            page_scroll: None,
            placeholder_total: None,
            _subscriptions: subscriptions,
        }
    }

    /// Makes the view a page of Settings: no scroller or title of its own, the page's
    /// `scroll` scrolls it.
    pub fn embed_in_page(&mut self, scroll: ScrollHandle, cx: &mut Context<Self>) {
        self.page_scroll = Some(scroll);
        self.sync_search_placeholder(cx);
    }

    pub(crate) fn embedded(&self) -> bool {
        self.page_scroll.is_some()
    }

    /// Back to the top of whatever scrolls the view.
    pub(crate) fn scroll_to_top(&self) {
        let top = gpui::point(px(0.), px(0.));
        match &self.page_scroll {
            Some(scroll) => scroll.set_offset(top),
            None => {
                self.list_scroll.set_offset(top);
                self.detail_scroll.set_offset(top);
            }
        }
    }

    /// Opens an extension's page.
    pub fn open_extension(&mut self, id: &str, cx: &mut Context<Self>) {
        let Some(entry) = extensions::get(cx).entry(id) else { return };
        self.selected = Some(id.to_string());
        self.editing_key = None;
        #[cfg(not(target_family = "wasm"))]
        for provider in entry.manifest.sandbox_providers() {
            SandboxInventory::refresh(&provider.id, false, cx);
        }
        self.page_scroll.as_ref().unwrap_or(&self.detail_scroll).set_offset(Default::default());
        if entry.kind == ExtensionKind::Model {
            extensions::local_models::refresh(cx);
        }
        extensions::refresh_tool_status(id, cx).detach();
        cx.emit(ExtensionsViewEvent::TitleChanged(entry.manifest.display_name.clone().into()));
        cx.notify();
    }

    /// Shows one category of the catalog (`language`, `theme`, `icon-theme`, … or `all`).
    pub fn show_category(&mut self, category: &str, cx: &mut Context<Self>) {
        self.back(cx);
        self.search.update(cx, |input, cx| input.set_text("", cx));
        self.set_filter(Filter::from_setting(category), cx);
    }

    /// Shows the catalog filtered by `query`.
    pub fn search_for(&mut self, query: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.back(cx);
        self.set_filter(Filter::default(), cx);
        let query = query.to_string();
        self.search.update(cx, |input, cx| {
            input.set_text(query, cx);
            input.focus(window, cx);
        });
    }

    pub(crate) fn back(&mut self, cx: &mut Context<Self>) {
        #[cfg(not(target_family = "wasm"))]
        if self.close_hub_model(cx) {
            return;
        }
        if self.selected.take().is_some() {
            cx.emit(ExtensionsViewEvent::TitleChanged("Integrations".into()));
            cx.notify();
        }
    }

    fn on_back(&mut self, _: &Back, _: &mut Window, cx: &mut Context<Self>) {
        // Escape leaves an extension's page. With the catalog open there is nothing to leave,
        // so it belongs to whatever holds the view — the Settings dialog closes on it.
        #[cfg(not(target_family = "wasm"))]
        let hub_open = self.hub.open.is_some();
        #[cfg(target_family = "wasm")]
        let hub_open = false;
        if self.selected.is_none() && !hub_open {
            cx.propagate();
            return;
        }
        self.back(cx);
    }

    fn on_focus_search(&mut self, _: &FocusSearch, window: &mut Window, cx: &mut Context<Self>) {
        self.back(cx);
        self.search.update(cx, |input, cx| input.focus(window, cx));
    }

    pub(crate) fn editing_key(&self) -> Option<&str> {
        self.editing_key.as_deref()
    }

    pub(crate) fn key_field(&self) -> gpui::Entity<TextInput> {
        self.key_input.clone()
    }

    pub(crate) fn start_key_entry(&mut self, provider: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.editing_key = Some(provider.to_string());
        self.key_error = None;
        self.key_input.update(cx, |input, cx| {
            input.set_text("", cx);
            input.focus(window, cx);
        });
        cx.notify();
    }

    pub(crate) fn cancel_key_entry(&mut self, cx: &mut Context<Self>) {
        self.editing_key = None;
        cx.notify();
    }

    /// Checks what was typed against the provider before keeping it: a key is only worth storing
    /// if it works, and the cheapest question that needs one is "what do I have?". An empty field
    /// is a cancel, not a key.
    pub(crate) fn save_key(&mut self, cx: &mut Context<Self>) {
        let Some(provider) = self.editing_key.clone() else { return };
        let key = self.key_input.read(cx).text().trim().to_string();
        if key.is_empty() {
            self.editing_key = None;
            cx.notify();
            return;
        }
        self.key_input.update(cx, |input, cx| input.set_text("", cx));
        self.check_and_keep_key(provider, key, cx);
    }

    /// Asks the provider with `key` and keeps it if the provider answered. Shared by a typed key
    /// and one a browser sign-in handed over.
    fn check_and_keep_key(&mut self, provider: String, key: String, cx: &mut Context<Self>) {
        self.key_error = None;
        self.checking_key = true;
        cx.notify();
        #[cfg(not(target_family = "wasm"))]
        cx.spawn(async move |this, cx| {
            let asked = {
                let provider = provider.clone();
                let key = key.clone();
                cx.background_spawn(async move { client_for(&provider, &key).map(|client| client.list()) }).await
            };
            this.update(cx, |this, cx| {
                this.checking_key = false;
                match asked {
                    // The provider answered: the key works, so it is worth keeping.
                    Some(Ok(listed)) => {
                        this.keep_key(&provider, &key, Ok(listed), cx);
                    }
                    // Refused. Keeping it would only hide the problem until the first command.
                    Some(Err(error)) if error.kind == sandbox::ErrorKind::Auth => {
                        this.key_error = Some(error.message.into());
                    }
                    // Could not be checked -- offline, or the provider is down. The key may well
                    // be right, so it is kept, and the page says it is unchecked rather than good.
                    Some(Err(error)) => {
                        this.keep_key(&provider, &key, Err(error.message.into()), cx);
                    }
                    None => this.key_error = Some("Athas has no client for this provider.".into()),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
        #[cfg(target_family = "wasm")]
        let _ = (provider, key);
    }

    /// Puts a key in the keychain and shows it as saved.
    #[cfg(not(target_family = "wasm"))]
    fn keep_key(&mut self, provider: &str, key: &str, listed: Result<Vec<sandbox::Listed>, SharedString>, cx: &mut Context<Self>) {
        match sandbox::keys::store(provider, key) {
            Ok(()) => {
                SandboxInventory::publish(provider, Account { masked_key: Some(sandbox::keys::mask(key).into()), listed }, cx);
                self.editing_key = None;
            }
            Err(error) => {
                log::error!("The sandbox key could not be saved: {error}");
                self.key_error = Some("This computer's keychain would not keep the key.".into());
            }
        }
    }

    /// The sign-in waiting in the browser, if any.
    pub(crate) fn signing_in(&self) -> Option<&SigningIn> {
        self.signing_in.as_ref()
    }

    /// Signs in in the browser instead of asking for a pasted key: opens the provider's page,
    /// then asks every couple of seconds until the page hands over a key, which is checked and
    /// kept exactly like a typed one.
    pub(crate) fn start_sign_in(&mut self, provider: &str, cx: &mut Context<Self>) {
        #[cfg(not(target_family = "wasm"))]
        {
            /// Long enough for a sign-in by email, which waits on a code in an inbox.
            const GIVE_UP_AFTER: std::time::Duration = std::time::Duration::from_secs(15 * 60);
            const EVERY: std::time::Duration = std::time::Duration::from_secs(2);
            let provider = provider.to_string();
            self.key_error = None;
            self.editing_key = None;
            self.sign_in_attempts += 1;
            let attempt = self.sign_in_attempts;
            self.signing_in = Some(SigningIn { provider: provider.clone(), code: None, url: None, copied: false, attempt });
            cx.notify();
            cx.spawn(async move |this, cx| {
                let started = cx.background_spawn(async move { sandbox::boat::start_sign_in() }).await;
                let sign_in = match started {
                    Ok(sign_in) => sign_in,
                    Err(error) => {
                        this.update(cx, |this, cx| this.end_sign_in(attempt, Some(error.message.into()), cx)).ok();
                        return;
                    }
                };
                let still_ours = this
                    .update(cx, |this, cx| {
                        let Some(signing) = this.signing_in.as_mut().filter(|signing| signing.attempt == attempt) else { return false };
                        signing.code = sign_in.code.clone().map(SharedString::from);
                        signing.url = Some(sign_in.url.clone());
                        cx.open_url(&sign_in.url);
                        cx.notify();
                        true
                    })
                    .unwrap_or(false);
                if !still_ours {
                    return;
                }
                let began = std::time::Instant::now();
                loop {
                    cx.background_executor().timer(EVERY).await;
                    let waiting = this.update(cx, |this, _| this.signing_in.as_ref().is_some_and(|signing| signing.attempt == attempt)).unwrap_or(false);
                    if !waiting {
                        return;
                    }
                    if began.elapsed() > GIVE_UP_AFTER {
                        this.update(cx, |this, cx| this.end_sign_in(attempt, Some("The sign-in was not finished in time. Start it again.".into()), cx)).ok();
                        return;
                    }
                    let asked = {
                        let sign_in = sign_in.clone();
                        cx.background_spawn(async move { sandbox::boat::poll_sign_in(&sign_in) }).await
                    };
                    let message: SharedString = match asked {
                        // Offline for a moment is not a failed sign-in; the page is still open.
                        Ok(sandbox::boat::SignInState::Pending) | Err(_) => continue,
                        Ok(sandbox::boat::SignInState::Done(key)) => {
                            this.update(cx, |this, cx| {
                                if this.signing_in.as_ref().is_some_and(|signing| signing.attempt == attempt) {
                                    this.end_sign_in(attempt, None, cx);
                                    this.check_and_keep_key(provider.clone(), key, cx);
                                }
                            })
                            .ok();
                            return;
                        }
                        Ok(sandbox::boat::SignInState::Expired) => "The sign-in expired before it was finished. Start it again.".into(),
                        Ok(sandbox::boat::SignInState::Refused(why)) => format!("Boat ended the sign-in ({why}).").into(),
                    };
                    this.update(cx, |this, cx| this.end_sign_in(attempt, Some(message), cx)).ok();
                    return;
                }
            })
            .detach();
        }
        #[cfg(target_family = "wasm")]
        let _ = (provider, cx);
    }

    /// Puts the sign-in code on the clipboard, and has its chip say so for a moment.
    pub(crate) fn copy_sign_in_code(&mut self, cx: &mut Context<Self>) {
        let Some(signing) = self.signing_in.as_mut() else { return };
        let Some(code) = signing.code.clone() else { return };
        cx.write_to_clipboard(gpui::ClipboardItem::new_string(code.to_string()));
        signing.copied = true;
        let attempt = signing.attempt;
        cx.notify();
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(std::time::Duration::from_millis(1500)).await;
            this.update(cx, |this, cx| {
                if let Some(signing) = this.signing_in.as_mut().filter(|signing| signing.attempt == attempt) {
                    signing.copied = false;
                    cx.notify();
                }
            })
            .ok();
        })
        .detach();
    }

    /// Opens the sign-in page again, for a browser tab that was closed or lost.
    pub(crate) fn reopen_sign_in(&mut self, cx: &mut Context<Self>) {
        if let Some(url) = self.signing_in.as_ref().and_then(|signing| signing.url.clone()) {
            cx.open_url(&url);
        }
    }

    pub(crate) fn cancel_sign_in(&mut self, cx: &mut Context<Self>) {
        self.signing_in = None;
        cx.notify();
    }

    fn end_sign_in(&mut self, attempt: u32, error: Option<SharedString>, cx: &mut Context<Self>) {
        if self.signing_in.as_ref().is_some_and(|signing| signing.attempt == attempt) {
            self.signing_in = None;
            if error.is_some() {
                self.key_error = error;
            }
            cx.notify();
        }
    }

    pub(crate) fn key_error(&self) -> Option<SharedString> {
        self.key_error.clone()
    }

    pub(crate) fn checking_key(&self) -> bool {
        self.checking_key
    }

    /// Reads the open integration's live state again: its sandboxes always, and with `everything`
    /// its tools and (for a model) this machine too.
    fn follow_selected(&mut self, everything: bool, cx: &mut Context<Self>) {
        let Some(id) = self.selected.clone() else { return };
        let Some(entry) = extensions::get(cx).entry(&id) else { return };
        let providers: Vec<String> = entry.manifest.sandbox_providers().map(|provider| provider.id.clone()).collect();
        let is_model = entry.kind == ExtensionKind::Model;
        let native_agent = entry.native_agent().is_some();
        for provider in providers {
            self.refresh_sandboxes(&provider, cx);
        }
        // Every poll while Ollama is missing or stopped, so installing or starting it shows up.
        let ollama_down = !cfg!(target_family = "wasm") && is_model && local_models::ollama_is_down(cx);
        if is_model && (everything || ollama_down) {
            extensions::local_models::refresh(cx);
        }
        if everything {
            extensions::refresh_tool_status(&id, cx).detach();
            // A native agent's CLI may have been installed in a terminal meanwhile.
            if native_agent && let Some(refresh) = cx.try_global::<extensions::AgentHost>().map(|host| host.refresh.clone()) {
                refresh(cx);
            }
        }
    }

    pub(crate) fn refresh_sandboxes(&mut self, provider: &str, cx: &mut Context<Self>) {
        #[cfg(not(target_family = "wasm"))]
        SandboxInventory::refresh(provider, true, cx);
        #[cfg(target_family = "wasm")]
        let _ = (provider, cx);
    }

    /// Stops one sandbox, then asks again rather than guessing what the list became.
    pub(crate) fn stop_sandbox(&mut self, provider: &str, id: &str, cx: &mut Context<Self>) {
        #[cfg(not(target_family = "wasm"))]
        {
            let (provider, id) = (provider.to_string(), id.to_string());
            cx.spawn(async move |this, cx| {
                {
                    let (provider, id) = (provider.clone(), id.clone());
                    cx.background_spawn(async move {
                        let client = match sandbox::providers::connect(&provider) {
                            Ok(client) => client,
                            Err(error) => {
                                log::error!("The sandbox could not be stopped: {error}");
                                return;
                            }
                        };
                        let listed = sandbox::Listed { id, ..Default::default() };
                        if let Err(error) = client.dispose(&listed.handle(&provider)) {
                            log::error!("The sandbox could not be stopped: {error}");
                        }
                    })
                    .await;
                }
                this.update(cx, |this, cx| this.refresh_sandboxes(&provider, cx)).ok();
            })
            .detach();
        }
        #[cfg(target_family = "wasm")]
        let _ = (provider, id);
    }

    pub(crate) fn remove_key(&mut self, provider: &str, cx: &mut Context<Self>) {
        #[cfg(not(target_family = "wasm"))]
        if let Err(error) = sandbox::keys::clear(provider) {
            log::error!("The sandbox key could not be removed: {error}");
            self.key_error = Some("Could not remove the sandbox key.".into());
            cx.notify();
            return;
        }
        SandboxInventory::publish(provider, Account { masked_key: None, listed: Ok(Vec::new()) }, cx);
        if sandbox_actions::has_actions(provider) {
            self.sandbox_prompt = None;
            self.sandbox_notice = None;
            self.saved_snapshots = None;
        }
        self.editing_key = None;
        cx.notify();
    }

    fn filter(&self, cx: &App) -> Filter {
        Filter::from_setting(&settings::get(cx).extensions_active_tab)
    }

    fn set_filter(&mut self, filter: Filter, cx: &mut Context<Self>) {
        let value = filter.setting();
        settings::update(cx, |settings| settings.extensions_active_tab = value);
        self.scroll_to_top();
        cx.notify();
    }

    /// The mark of the extension whose page is open, as a path or URL and whether it is drawn in
    /// the text colour: the tab holding this view wears it, the way a browser tab wears a
    /// favicon. Without it every integration's tab is the same puzzle piece.
    pub fn open_mark(&self, cx: &App) -> Option<(SharedString, bool)> {
        let entry = extensions::get(cx).entry(self.selected.as_ref()?)?;
        Some(entry.icon?.artwork())
    }

    /// Installs, asking first when the build arrives without a published checksum: Athas pins
    /// the hash of what it downloads and refuses a later build at that address that differs,
    /// but the first download is taken on trust, so it is the user's to take.
    pub(crate) fn install(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        if extensions::get(cx).entry(id).is_some_and(|entry| entry.kind == ExtensionKind::Model) {
            self.open_extension(id, cx);
            return;
        }
        let settings = settings::get(cx);
        if extensions::get(cx).status(id, settings, cx).unverified {
            let name = extensions::get(cx).entry(id).map_or_else(|| id.to_string(), |entry| entry.manifest.display_name.clone());
            let (id, view) = (id.to_string(), cx.entity().downgrade());
            let dialog = ui::AlertDialog::confirm(
                "Install an unverified build",
                format!(
                    "The registry publishes no checksum for {name}'s build on this platform, so Athas cannot check the download against one. It records the hash of what it downloads now, and refuses any later build at the same address that does not match it."
                ),
                ui::ConfirmOptions { confirm_label: "Install".into(), ..Default::default() },
                move |window, cx| {
                    view.update(cx, |this, cx| this.start_install(&id, window, cx)).ok();
                },
                cx,
            );
            let subscription = cx.subscribe_in(&dialog, window, |this, _, _: &gpui::DismissEvent, window, cx| {
                this.confirm = None;
                window.focus(&this.focus_handle, cx);
                cx.notify();
            });
            window.focus(&dialog.focus_handle(cx), cx);
            self.confirm = Some((dialog, subscription));
            cx.notify();
            return;
        }
        self.start_install(id, window, cx);
    }

    fn start_install(&mut self, id: &str, _: &mut Window, cx: &mut Context<Self>) {
        let task = extensions::install(id, cx);
        let theme_extension = extensions::get(cx).entry(id).is_some_and(|entry| entry.kind == ExtensionKind::Theme);
        cx.spawn(async move |this, cx| {
            if task.await.is_ok() && theme_extension {
                this.update(cx, |_, cx| cx.emit(ExtensionsViewEvent::SelectTheme)).ok();
            }
        })
        .detach();
    }

    pub(crate) fn uninstall(&mut self, id: &str, cx: &mut Context<Self>) {
        extensions::uninstall(id, cx).detach();
    }

    pub(crate) fn set_enabled(&mut self, id: &str, enabled: bool, cx: &mut Context<Self>) {
        if let Err(error) = extensions::set_enabled(id, enabled, cx) {
            eprintln!("extensions: {error:#}");
        }
    }

    /// Switches to a colour theme an extension contributed.
    pub(crate) fn use_theme(&mut self, theme_id: &str, cx: &mut Context<Self>) {
        let Some(theme) = theme::registry(cx).get(theme_id) else { return };
        let id = theme_id.to_string();
        settings::update(cx, |settings| {
            settings.theme = id;
            settings.sync_system_theme = false;
        });
        theme::activate(theme, cx);
        cx.refresh_windows();
    }

    fn catalog_page(&self, cx: &App) -> CatalogPage {
        let query = self.search.read(cx).text().trim().to_lowercase();
        let filter = self.filter(cx);
        let extensions = extensions::get(cx);
        let settings = settings::get(cx);
        let mut page = CatalogPage::default();
        for entry in catalog_entries(cx) {
            let status = extensions.status(&entry.manifest.id, settings, cx);
            page.installed += usize::from(status.installed);
            page.updates += usize::from(status.can_update());
            if !filter.scope.admits(&status) {
                continue;
            }
            if !page.kinds.contains(&entry.kind) {
                page.kinds.push(entry.kind);
            }
            if filter.kind.is_some_and(|kind| entry.kind != kind) || !matches_query(&entry, &query) {
                continue;
            }
            if entry.kind == ExtensionKind::Model && !local_models::matches_filter(&entry, self.model_filter, cx) {
                continue;
            }
            page.entries.push((entry, status));
        }
        if let Some(kind) = filter.kind.filter(|kind| !page.kinds.contains(kind)) {
            page.kinds.push(kind);
        }
        page.kinds.sort();
        page.entries.sort_by_cached_key(|(entry, _)| (entry.kind, entry.manifest.display_name.to_lowercase()));
        page
    }

    pub fn page_toolbar(&mut self, cx: &mut Context<Self>) -> Option<AnyElement> {
        if !self.embedded() || self.selected.is_some() {
            return None;
        }
        Some(self.render_header(&self.catalog_page(cx), cx).into_any_element())
    }

    /// How many integrations the search looks through, in its placeholder: the count used to
    /// have a line of its own over the catalog, which is the line the toolbar took.
    fn sync_search_placeholder(&mut self, cx: &mut Context<Self>) {
        if !self.embedded() {
            return;
        }
        let total = catalog_entries(cx).len();
        if self.placeholder_total == Some(total) {
            return;
        }
        self.placeholder_total = Some(total);
        let placeholder = match total {
            0 => "Search integrations...".to_string(),
            total => format!("Search {total} integrations..."),
        };
        self.search.update(cx, |input, cx| input.set_placeholder(placeholder, cx));
    }

    fn render_header(&self, page: &CatalogPage, cx: &mut Context<Self>) -> impl IntoElement {
        let filter = self.filter(cx);
        let colors = cx.theme().colors.clone();
        let scopes = vec![
            ui::TabsTrigger::new("all", "Browse"),
            ui::TabsTrigger::new("installed", "Installed").count(page.installed),
            ui::TabsTrigger::new("updates", "Updates").count(page.updates),
        ];
        let view = cx.weak_entity();
        let navigation = ui::Tabs::new("integration-scope", scopes, filter.scope.id()).wrap().on_change(move |value, _, cx| {
            view.update(cx, |this, cx| this.set_filter(Filter::from_setting(value), cx)).ok();
        });
        let mut categories = vec![ui::TabsTrigger::new("all", "All")];
        for kind in &page.kinds {
            categories.push(ui::TabsTrigger::new(kind.id(), kind.label()).icon(widgets::kind_icon(*kind)));
        }
        let view = cx.weak_entity();
        let kinds = ui::Tabs::new("integration-categories", categories, filter.kind.map_or("all", ExtensionKind::id))
            .size(ui::TabsSize::Small)
            .wrap()
            .on_change(move |value, _, cx| {
                let kind = ExtensionKind::from_id(value);
                view.update(cx, |this, cx| this.set_filter(Filter { kind, ..filter }, cx)).ok();
            });
        div()
            .flex()
            .flex_col()
            .gap(metrics::space_lg())
            .pb(metrics::space_lg())
            .when(self.embedded(), |this| this.pr(metrics::space::broad()))
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .justify_between()
                    .gap(metrics::space_lg())
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .items_center()
                            .gap(metrics::space_xl())
                            .when(!self.embedded(), |this| this.child(
                                div().text_size(typography::text_lg()).font_weight(typography::SEMIBOLD).child("Integrations")
                            ))
                            .child(navigation),
                    )
                    .child(
                        div()
                            .flex()
                            .min_w_0()
                            .items_center()
                            .gap(metrics::space_sm())
                            .child(div().w(px(248.)).min_w_0().child(self.search.clone())),
                    ),
            )
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .justify_between()
                    .gap(metrics::space_md())
                    .pt(metrics::space_lg())
                    .border_t_1()
                    .border_color(colors.divider)
                    .child(kinds)
                    .when(filter.scope == Scope::Updates, |this| this.children(self.render_update_all(page, cx)))
                    .when(filter.kind == Some(ExtensionKind::Model), |this| this.child(self.render_model_filter(cx))),
            )
    }

    fn render_model_filter(&self, cx: &mut Context<Self>) -> AnyElement {
        let options = ModelFilter::ALL.iter().map(|filter| ui::TabsTrigger::new(filter.id(), filter.label())).collect();
        let view = cx.weak_entity();
        ui::Tabs::new("model-filter", options, self.model_filter.id())
            .size(ui::TabsSize::Small)
            .wrap()
            .on_change(move |value, _, cx| {
                let filter = ModelFilter::ALL.into_iter().find(|filter| filter.id() == value.as_ref()).unwrap_or_default();
                view.update(cx, |this, cx| {
                    this.model_filter = filter;
                    this.scroll_to_top();
                    cx.notify();
                })
                .ok();
            })
            .into_any_element()
    }

    fn render_update_all(&self, page: &CatalogPage, cx: &mut Context<Self>) -> Option<AnyElement> {
        let active = page.entries.iter().filter(|(_, status)| matches!(status.operation, Some(extensions::Operation::Installing(_)))).count();
        if active > 0 {
            return Some(
                Button::new("extensions-update-all", format!("Updating {active}"))
                    .leading(ui::Spinner::new("extensions-update-all-spinner").compact().into_any_element())
                    .size(ButtonSize::Small)
                    .variant(ButtonVariant::Accent)
                    .disabled(true)
                    .into_any_element(),
            );
        }
        let ids: Vec<_> = page.entries.iter()
            .filter(|(_, status)| status.can_update_in_batch())
            .map(|(entry, _)| entry.manifest.id.clone())
            .collect();
        (ids.len() > 1).then(|| {
            Button::new("extensions-update-all", format!("Update {}", ids.len()))
                .leading_icon(IconName::Download)
                .size(ButtonSize::Small)
                .variant(ButtonVariant::Accent)
                .on_click(cx.listener(move |this, _, window, cx| {
                    for id in &ids {
                        if extensions::get(cx).status(id, settings::get(cx), cx).can_update_in_batch() {
                            this.start_install(id, window, cx);
                        }
                    }
                }))
                .into_any_element()
        })
    }

    fn render_catalog_notice(&self, colors: &ThemeColors, cx: &mut Context<Self>) -> Option<AnyElement> {
        let registry = extensions::get(cx);
        let CatalogSource::Failed(error) = registry.catalog_source().clone() else { return None };
        let message = if registry.catalog().entries().iter().all(|entry| entry.native_agent().is_some()) {
            "Could not load Integrations. Only built-in and installed items are available."
        } else {
            "Could not refresh Integrations. Showing the last saved catalog."
        };
        Some(
            div()
                .flex()
                .items_center()
                .gap(metrics::space_md())
                .mb(metrics::space_lg())
                .px(px(10.))
                .py(metrics::space())
                .rounded(metrics::radius_md())
                .bg(colors.warning_soft)
                .text_size(typography::text_sm())
                .child(Icon::new(IconName::CloudWarning).size(IconSize::Small).color(colors.warning))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .text_color(colors.foreground)
                        .child(format!("{message} {error}")),
                )
                .child(
                    Button::new("extensions-retry", "Retry")
                        .size(ButtonSize::Small)
                        .variant(ButtonVariant::Ghost)
                        .on_click(cx.listener(|_, _, _, cx| extensions::refresh_catalog(cx).detach())),
                )
                .into_any_element(),
        )
    }

    fn render_state(&self, entry: &CatalogEntry, status: &ExtensionStatus, _colors: &ThemeColors, cx: &mut Context<Self>) -> AnyElement {
        if entry.kind == ExtensionKind::Model {
            return local_models::card_state(entry, status, cx);
        }
        use widgets::CardAction;
        let id = entry.manifest.id.clone();
        let name = entry.manifest.display_name.clone();
        let action = if let Some(operation) = status.operation {
            CardAction::Busy(operation_label(operation))
        } else if status.error.is_some() {
            CardAction::Attention("Failed")
        } else if status.installed && has_tool_issue(&id, cx) {
            CardAction::Attention("Needs attention")
        } else if status.can_update() {
            CardAction::Update
        } else if status.installed && !status.enabled {
            CardAction::Attention("Disabled")
        } else if status.installed || status.external {
            CardAction::Installed
        } else if status.blocked {
            CardAction::Unavailable("Blocked")
        } else if status.unavailable.is_some() {
            CardAction::Unavailable("Unavailable")
        } else {
            CardAction::Install
        };
        let acts = matches!(action, CardAction::Install | CardAction::Update);
        let tooltip = match &action {
            CardAction::Install => Some(format!("Install {name}")),
            CardAction::Update => Some(format!("Update {name}")),
            _ => None,
        };
        widgets::card_action(SharedString::from(format!("integration-action-{id}")), action, tooltip, cx.listener(move |this, _, window, cx| {
            cx.stop_propagation();
            if acts {
                this.install(&id, window, cx);
            } else {
                this.open_extension(&id, cx);
            }
        }))
    }

    fn render_card(&self, entry: &CatalogEntry, status: &ExtensionStatus, colors: &ThemeColors, cx: &mut Context<Self>) -> AnyElement {
        let manifest = &entry.manifest;
        let id = manifest.id.clone();
        let name: SharedString = manifest.display_name.clone().into();
        let publisher = widgets::version_label(entry, status);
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
                    .child(extension_icon(entry, metrics::pane_header(), colors))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .flex_1()
                            .min_w_0()
                            .gap(metrics::space_xs())
                            .child(div().truncate().text_size(typography::text_base()).font_weight(typography::SEMIBOLD).child(name.clone()))
                            .child(div().truncate().text_size(typography::text_caption()).text_color(colors.subtle_foreground).child(publisher)),
                    )
                    .child(self.render_state(entry, status, colors, cx)),
            )
            .child(
                div()
                    .h(line * 2.)
                    .line_height(line)
                    .text_color(colors.muted_foreground)
                    .text_ellipsis()
                    .line_clamp(2)
                    .child(summary(&manifest.description).to_string()),
            );
        div()
            .id(SharedString::from(format!("extension-{id}")))
            .relative()
            .min_w_0()
            .role(gpui::Role::Button)
            .aria_label(name.clone())
            .children(ui::inspect::mark(ui::inspect::Role::Row, || name))
            .child(ui::Card::new().variant(ui::CardVariant::Interactive).layout(ui::CardLayout::Flush).radius(metrics::island_radius()).child(body))
            .on_click(cx.listener(move |this, _, _, cx| this.open_extension(&id, cx)))
            .into_any_element()
    }

    fn render_managed_row(&self, entry: &CatalogEntry, status: &ExtensionStatus, colors: &ThemeColors, cx: &mut Context<Self>) -> AnyElement {
        let id = entry.manifest.id.clone();
        let mut description = widgets::version_label(entry, status);
        if let Some(error) = &status.error {
            description = error.to_string();
        } else if status.unverified && status.can_update() {
            description.push_str(" · Requires confirmation");
        }
        let name = entry.manifest.display_name.clone();
        let row = ui::Item::new(SharedString::from(format!("manage-{id}")))
            .variant(ui::ItemVariant::List)
            .media(ui::ItemMedia::Element(extension_icon(entry, metrics::control_lg(), colors)))
            .title(name.clone())
            .description(description)
            .action(self.render_state(entry, status, colors, cx))
            .action(Icon::new(IconName::ChevronRight).size(IconSize::XSmall).color(colors.subtle_foreground))
            .on_click(cx.listener(move |this, _, _, cx| this.open_extension(&id, cx)));
        row.into_any_element()
    }

    fn render_catalog(&self, page: &CatalogPage, colors: &ThemeColors, cx: &mut Context<Self>) -> AnyElement {
        let filter = self.filter(cx);
        let searching = !self.search.read(cx).text().trim().is_empty();
        let models = filter.kind == Some(ExtensionKind::Model) && filter.scope == Scope::Browse && !cfg!(target_family = "wasm");
        let columns = if self.embedded() { 1 } else { self.columns.get() };
        #[cfg(not(target_family = "wasm"))]
        let (hub_cards, hub_status) = if models { model_hub::cards(self, colors, cx) } else { (Vec::new(), None) };
        #[cfg(target_family = "wasm")]
        let (hub_cards, hub_status): (Vec<AnyElement>, Option<AnyElement>) = (Vec::new(), None);
        if page.entries.is_empty() && hub_cards.is_empty() && hub_status.is_none() {
            let loading = matches!(extensions::get(cx).catalog_source(), CatalogSource::Loading);
            let (title, action) = if searching {
                ("No integrations found", Some("Clear search"))
            } else if filter.kind.is_some() {
                ("No integrations in this category", Some("All categories"))
            } else if loading {
                ("Loading integrations…", None)
            } else if filter.scope == Scope::Updates {
                ("No updates available", Some("Browse integrations"))
            } else if filter.scope == Scope::Installed {
                ("No integrations installed", Some("Browse integrations"))
            } else {
                ("No integrations available", None)
            };
            let state = EmptyState::new(title).icon(IconName::Package).when_some(action, |state, label| {
                state.action(Button::new("reset-integrations", label).size(ButtonSize::Small).on_click(cx.listener(move |this, _, _, cx| {
                    if searching {
                        this.search.update(cx, |input, cx| input.set_text("", cx));
                    } else if filter.kind.is_some() {
                        this.set_filter(Filter { kind: None, ..filter }, cx);
                    } else {
                        this.set_filter(Filter::default(), cx);
                    }
                })))
            });
            return div().flex().min_h(px(256.)).items_center().justify_center().child(state).into_any_element();
        }
        let preview = filter == Filter::default() && !searching;
        let mut sections = div().flex().flex_col().gap(metrics::space_2xl());
        if models {
            // The catalog's models and Hugging Face's, one list like every other category's.
            let count = page.entries.len() + hub_cards.len();
            let header = div()
                .flex()
                .items_center()
                .min_h(metrics::control_sm())
                .gap(metrics::space_md())
                .child(div().font_weight(typography::SEMIBOLD).text_size(typography::text_base()).child(ExtensionKind::Model.label()))
                .child(ui::Badge::new(count.to_string()));
            let mut cards: Vec<AnyElement> = page.entries.iter().map(|(entry, status)| self.render_card(entry, status, colors, cx)).collect();
            cards.extend(hub_cards);
            let grid = div().grid().grid_cols(columns as u16).gap(metrics::space_lg()).children(cards);
            return sections
                .child(div().flex().flex_col().gap(metrics::space_md()).child(header).child(grid).children(hub_status))
                .into_any_element();
        }
        for group in page.entries.chunk_by(|a, b| a.0.kind == b.0.kind) {
            let kind = group[0].0.kind;
            let limit = if preview { columns } else { group.len() };
            let header = div()
                .flex()
                .items_center()
                .min_h(metrics::control_sm())
                .gap(metrics::space_md())
                .child(div().font_weight(typography::SEMIBOLD).text_size(typography::text_base()).child(kind.label()))
                .child(ui::Badge::new(group.len().to_string()))
                .child(div().flex_1())
                .when(group.len() > limit, |this| {
                    this.child(
                        Button::new(SharedString::from(format!("all-{}", kind.id())), "View all")
                            .size(ButtonSize::Small)
                            .variant(ButtonVariant::Ghost)
                            .trailing_icon(IconName::ArrowRight)
                            .tooltip(format!("View all {}", kind.label()))
                            .on_click(cx.listener(move |this, _, _, cx| this.set_filter(Filter { kind: Some(kind), ..filter }, cx))),
                    )
                });
            let items = if filter.scope == Scope::Browse {
                let cards = group.iter().take(limit).map(|(entry, status)| self.render_card(entry, status, colors, cx));
                div().grid().grid_cols(columns as u16).gap(metrics::space_lg()).children(cards).into_any_element()
            } else {
                let rows = group.iter().map(|(entry, status)| self.render_managed_row(entry, status, colors, cx));
                ui::Card::new().layout(ui::CardLayout::List).radius(metrics::island_radius()).children(rows).into_any_element()
            };
            sections = sections.child(div().flex().flex_col().gap(metrics::space_md()).child(header).child(items));
        }
        sections.into_any_element()
    }

    /// The column the page is read in: the header and the catalog under it share it, or the
    /// categories would sit over a list that starts somewhere else. One column of lines, wide
    /// enough for a name and the sentence that explains it.
    fn page_width(&self, element: gpui::Div) -> gpui::Div {
        element.flex().flex_col().w_full().max_w(px(1080.)).mx_auto().px(metrics::space_2xl())
    }

}

/// A browser sign-in that has not finished yet.
pub(crate) struct SigningIn {
    pub provider: String,
    /// What the provider's page shows, once it has said.
    pub code: Option<SharedString>,
    /// The sign-in page, to open again if the browser lost it.
    pub url: Option<String>,
    /// The code was just copied, so its chip says so for a moment.
    pub copied: bool,
    attempt: u32,
}

/// The client for a provider Athas speaks to, by the id its manifest declares. A provider in a
/// manifest this build has no client for is nothing Athas can do anything with.
///
/// `key` is the one being checked or saved rather than the one in the keychain, so a key can be
/// tried before it is kept. A provider that takes no key is reached without one.
#[cfg(not(target_family = "wasm"))]
fn client_for(provider: &str, key: &str) -> Option<Box<dyn sandbox::Provider>> {
    match sandbox::providers::auth(provider)? {
        sandbox::providers::Auth::ApiKey => sandbox::providers::with_key(provider, key),
        _ => sandbox::providers::connect(provider).ok(),
    }
}

/// What the Integrations page may list: everything in the catalog but the themes, colour and
/// icon. A theme is picked by looking at it -- in Settings > Appearance, where each is drawn in
/// its own colours or its own icons and installs when it is chosen. Listed here as well it was a
/// second, worse way to the same thing: a row of text for something nobody picks by its name.
fn catalog_entries(cx: &App) -> Vec<CatalogEntry> {
    extensions::get(cx).entries().into_iter().filter(|entry| !is_theme(entry.kind)).collect()
}

/// The kinds Settings picks and the catalog therefore does not list.
fn is_theme(kind: ExtensionKind) -> bool {
    matches!(kind, ExtensionKind::Theme | ExtensionKind::IconTheme)
}

fn summary(description: &str) -> &str {
    description.split_once(". ").map_or(description, |(sentence, _)| &description[..=sentence.len()])
}

fn column_count(width: gpui::Pixels) -> usize {
    if width >= px(940.) { 3 } else if width >= px(620.) { 2 } else { 1 }
}

fn has_tool_issue(id: &str, cx: &App) -> bool {
    extensions::get(cx).tool_statuses(id).is_some_and(|statuses| statuses.issue().is_some())
}

fn matches_query(entry: &CatalogEntry, query: &str) -> bool {
    let manifest = &entry.manifest;
    let native = entry.native_agent().is_some();
    query.split_whitespace().all(|word| {
        if entry.kind == ExtensionKind::Agent && matches!(word, "native" | "acp") {
            return native == (word == "native");
        }
        let contains = |text: &str| text.to_lowercase().contains(word);
        contains(&manifest.display_name)
            || contains(&manifest.description)
            || contains(&manifest.publisher)
            || contains(&manifest.id)
            || contains(entry.kind.label())
            || manifest.languages().any(|language| contains(&language.id) || language.extensions.iter().any(|ext| contains(ext)))
            || manifest.skills().any(|skill| {
                skill.tags.iter().any(|tag| contains(tag))
                    || contains(&format!("/{}", extensions::skills::command_name(&skill.name)))
            })
            || manifest.mcp_servers().any(|server| contains(&server.id))
            || manifest.agents().any(|agent| contains(&agent.binary_name) || contains(&agent.id))
    })
}

impl Render for ExtensionsView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let colors = cx.theme().colors.clone();
        #[cfg(not(target_family = "wasm"))]
        if self.selected.is_none() && self.filter(cx).kind == Some(ExtensionKind::Model) {
            self.hub_search(cx);
        }
        #[cfg(not(target_family = "wasm"))]
        let hub_page = self.hub.open.clone();
        let body = match self.selected.clone().and_then(|id| extensions::get(cx).entry(&id)) {
            Some(entry) => detail::render(self, &entry, &colors, cx),
            #[cfg(not(target_family = "wasm"))]
            None if let Some(model) = hub_page => model_hub::render_page(self, &model, &colors, cx),
            None => {
                let page = self.catalog_page(cx);
                let embedded = self.embedded();
                // Embedded, the header's count sits in the search placeholder and its categories
                // in the toolbar Settings pins above the page, which also scrolls the catalog.
                if embedded {
                    div()
                    .flex()
                    .flex_col()
                    .w_full()
                    .children(self.render_catalog_notice(&colors, cx))
                        .child(self.render_catalog(&page, &colors, cx))
                        .into_any_element()
                } else {
                    // The title, the count and the categories stay put; only the catalog moves under
                    // them. Scrolled, the catalog fades out behind the header the way every other
                    // clipped list in Athas does, so the row cut off at the top says it is cut off.
                    let header = self
                        .page_width(div().pt(metrics::space_2xl()))
                        .children(self.render_catalog_notice(&colors, cx))
                        .child(self.render_header(&page, cx));
                    let columns = self.columns.clone();
                    let measure = gpui::canvas(move |bounds, window, _| {
                        let count = column_count(bounds.size.width);
                        if columns.replace(count) != count {
                            window.refresh();
                        }
                    }, |_, _, _, _| {}).w_full().h_0();
                    let catalog = div()
                        .id("extensions-list")
                        .flex_1()
                        .min_h_0()
                        .overflow_y_scroll()
                        .child(self.page_width(div().pt(metrics::space_md()).pb(metrics::space::broad())).child(measure).child(self.render_catalog(&page, &colors, cx)))
                        .scrollbar_with(&self.list_scroll);
                    div()
                        .flex()
                        .flex_col()
                        .flex_1()
                        .min_h_0()
                        .child(div().flex_none().w_full().child(header))
                        .child(catalog)
                        .into_any_element()
                }
            }
        };
        div()
            .key_context("Extensions")
            .track_focus(&self.focus_handle)
            .on_action(cx.listener(Self::on_back))
            .on_action(cx.listener(Self::on_focus_search))
            .flex()
            .flex_col()
            // Embedded it is one block of a Settings page, which gives it its width and ground.
            // It must keep its full height there: a block that may shrink (`min_h_0`, the
            // default `flex-shrink`) is squeezed into the page instead of scrolling it.
            // On its own it is a centre tab beside the editors, so it stands on the same ground
            // they do. `surface` is the chrome's colour and left a seam down the tab strip.
            .when(!self.embedded(), |this| this.min_h_0().size_full().card_fill(cx))
            .when(self.embedded(), |this| this.w_full().flex_none())
            .text_color(colors.foreground)
            .font_family(typography::ui_font())
            .child(body)
            .children(self.render_sandbox_menu())
            // Anchored to the window: embedded in Settings this view is taller than the window
            // and the page scrolls it, so a scrim over the view itself would centre the dialog
            // off screen.
            .children(self.confirm.as_ref().map(|(dialog, _)| {
                let viewport = window.viewport_size();
                gpui::deferred(
                    gpui::anchored().position(gpui::point(px(0.), px(0.))).child(
                        div()
                            .id("extensions-confirm")
                            .occlude()
                            .w(viewport.width)
                            .h(viewport.height)
                            .bg(colors.scrim)
                            .flex()
                            .items_center()
                            .justify_center()
                            .child(dialog.clone()),
                    ),
                )
                .with_priority(3)
            }))
    }
}

#[cfg(test)]
mod catalog_tests {
    use super::*;

    #[test]
    fn summaries_preserve_dotted_names_and_the_first_sentence() {
        assert_eq!(summary("Run Node.js here. More details."), "Run Node.js here.");
        assert_eq!(summary("Open a browser"), "Open a browser");
    }

    #[test]
    fn category_and_scope_round_trip_with_legacy_settings() {
        for scope in [Scope::Browse, Scope::Installed, Scope::Updates] {
            for kind in [None, Some(ExtensionKind::Agent), Some(ExtensionKind::Skill)] {
                let filter = Filter { scope, kind };
                assert_eq!(Filter::from_setting(&filter.setting()), filter);
            }
        }
        assert_eq!(Filter::from_setting("ai").setting(), "agent");
        assert_eq!(Filter::from_setting("unknown"), Filter::default());
    }

    #[test]
    fn search_combines_protocol_publisher_and_program_across_fields() {
        let catalog = extensions::Catalog::fixture();
        let agent = catalog.get("athas.agent.gemini-cli").unwrap();
        assert!(matches_query(agent, "acp   google gemini"));
        assert!(!matches_query(agent, "acp google unrelated"));
    }

    #[test]
    #[cfg(not(target_family = "wasm"))]
    fn native_search_ignores_legacy_protocol_suffixes() {
        let catalog = extensions::Catalog::bundled().with_native_agents();
        let results: Vec<_> = catalog.entries().iter().filter(|entry| entry.kind == ExtensionKind::Agent && matches_query(entry, "native")).collect();
        assert_eq!(results.len(), 3);
        for entry in results {
            assert!(entry.native_agent().is_some());
            assert!(matches_query(entry, "native cli"));
            assert!(!matches_query(entry, "acp"));
            assert!(matches_query(entry, &entry.manifest.agents[0].binary_name));
        }
    }

    #[test]
    fn marketplace_labels_distinguish_installed_and_catalog_versions() {
        let catalog = extensions::Catalog::fixture();
        for entry in catalog.entries().iter().filter(|entry| entry.kind != ExtensionKind::Model) {
            assert!(widgets::version_label(entry, &ExtensionStatus::default()).contains(" · v"), "{}", entry.path);
        }
        let qwen = catalog.get("athas.model.qwen2-5-coder").unwrap();
        assert_eq!(widgets::version_label(qwen, &ExtensionStatus::default()), "Qwen · 1.5B–32B");
        let agent = catalog.get("athas.agent.codex-acp").unwrap();
        let version = agent.manifest.agents().next().unwrap().install_version().unwrap();
        let external = ExtensionStatus { installed: true, external: true, ..Default::default() };
        assert!(widgets::version_label(agent, &external).ends_with(&format!("Catalog v{version}")));
        let installed = ExtensionStatus { installed: true, installed_version: Some("1.2.3".into()), update_version: Some("2.0.0".into()), ..Default::default() };
        assert!(widgets::version_label(agent, &installed).ends_with("v1.2.3 → v2.0.0"));
        assert!(matches_query(catalog.get("athas.skill.accessibility-audit").unwrap(), "wcag keyboard"));
        assert!(matches_query(catalog.get("athas.skill.api-contract").unwrap(), "/api-contract-review"));
    }

    #[test]
    fn updates_include_builds_that_require_individual_review() {
        let status = ExtensionStatus { installed: true, update_version: Some("2.0.0".into()), unverified: true, ..Default::default() };
        assert!(Scope::Installed.admits(&status));
        assert!(Scope::Updates.admits(&status));
        assert!(!status.can_update_in_batch());
        assert!(!Scope::Updates.admits(&ExtensionStatus { blocked: true, ..status }));
    }
}
