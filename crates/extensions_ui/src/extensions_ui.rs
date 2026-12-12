//! The extension manager (`src/extensions/ui/components/extensions-view.tsx`): the catalog
//! by category with search, each extension's page, install, update, uninstall, enable and
//! disable with progress and errors; and the icon theme picker.

mod detail;
mod extension_dialog;
mod extension_view;
mod icon_theme_picker;
mod install_prompt;
mod sandbox_actions;
mod tool_watch;
pub mod ui_extensions;
mod widgets;

use extensions::{CatalogEntry, CatalogSource, ExtensionKind, ExtensionStatus, Extensions};
use ui::scale::px;
use gpui::{
    AnyElement, App, Context, EventEmitter, FocusHandle, Focusable, KeyBinding, ScrollHandle,
    SharedString, Subscription, Window, actions, div, prelude::*,
};
use theme::{ActiveTheme, ThemeColors};
use ui::{
    Button, ButtonSize, ButtonVariant, EmptyState, Icon, IconName, IconSize, InputAppearance, TextInput, TextInputEvent,
    TooltipExt, WithScrollbar, metrics, typography,
};

pub use extension_dialog::ExtensionDialog;
pub use extension_view::{ExtensionView, Surface as ExtensionViewSurface};
pub use icon_theme_picker::IconThemePickerDelegate;
pub use install_prompt::prompt_for_path as prompt_install_for_path;
use widgets::{extension_icon, operation_label};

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

/// The category filter: everything, what is installed, or one kind.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Filter {
    All,
    Installed,
    Kind(ExtensionKind),
}

impl Filter {
    fn from_setting(value: &str) -> Self {
        if value == "installed" {
            return Filter::Installed;
        }
        ExtensionKind::from_id(value).map_or(Filter::All, Filter::Kind)
    }

    fn setting(self) -> &'static str {
        match self {
            Filter::All => "all",
            Filter::Installed => "installed",
            Filter::Kind(kind) => kind.id(),
        }
    }

    /// Whether the catalog heads its rows by kind: one heading per kind when the filter mixes
    /// them, a single heading of its own when it does not.
    fn grouped(self) -> bool {
        !matches!(self, Filter::Kind(_))
    }

    fn admits(self, entry: &CatalogEntry, status: &ExtensionStatus) -> bool {
        match self {
            Filter::All => true,
            Filter::Installed => status.installed || status.operation.is_some(),
            Filter::Kind(kind) => entry.kind == kind,
        }
    }
}

pub struct ExtensionsView {
    focus_handle: FocusHandle,
    search: gpui::Entity<TextInput>,
    /// The extension whose page is open.
    selected: Option<String>,
    list_scroll: ScrollHandle,
    detail_scroll: ScrollHandle,
    /// Set when the view is a page of Settings: it flows in that page, which scrolls it.
    page_scroll: Option<ScrollHandle>,
    /// The catalog size the search placeholder was written for.
    placeholder_total: Option<usize>,
    /// What the keychain holds for each sandbox provider whose page has been opened, masked.
    /// `None` is "asked, and there is none"; a missing entry is "not asked yet", so `render`
    /// never has to go to the keychain itself.
    sandbox_keys: std::collections::HashMap<String, Option<SharedString>>,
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
    sandbox_busy: Option<(String, SharedString)>,
    /// What the last action came to; `true` when it failed.
    sandbox_notice: Option<(SharedString, bool)>,
    /// The provider's saved snapshots, once asked.
    saved_snapshots: Option<Vec<sandbox_actions::SnapshotRow>>,
    /// How many updates Update All set out to install, while it is running. The catalog says how
    /// many are left, so the two together are the count the button shows.
    update_all_total: Option<usize>,
    /// What each provider says the account has, once a key has been checked.
    sandboxes: std::collections::HashMap<String, Vec<sandbox::Listed>>,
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
                .appearance(InputAppearance::Field)
                .appearance(InputAppearance::Search).leading_icon(IconName::Search)
        });
        let mut subscriptions = vec![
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
            sandbox_keys: std::collections::HashMap::new(),
            sandboxes: std::collections::HashMap::new(),
            key_error: None,
            checking_key: false,
            signing_in: None,
            sign_in_attempts: 0,
            open_menu: None,
            confirm: None,
            sandbox_prompt: None,
            prompt_input,
            sandbox_busy: None,
            sandbox_notice: None,
            saved_snapshots: None,
            update_all_total: None,
            editing_key: None,
            selected: None,
            list_scroll: ScrollHandle::new(),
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
        self.load_sandbox_keys(&entry, cx);
        self.scroll_to_top();
        extensions::refresh_tool_status(id, cx).detach();
        cx.emit(ExtensionsViewEvent::TitleChanged(entry.manifest.display_name.clone().into()));
        cx.notify();
    }

    /// Shows one category of the catalog (`language`, `theme`, `icon-theme`, … or `all`).
    pub fn show_category(&mut self, category: &str, cx: &mut Context<Self>) {
        self.back(cx);
        let filter = Filter::from_setting(category).setting().to_string();
        settings::update(cx, |settings| settings.extensions_active_tab = filter);
        cx.notify();
    }

    /// Shows the catalog filtered by `query`.
    pub fn search_for(&mut self, query: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.back(cx);
        let query = query.to_string();
        self.search.update(cx, |input, cx| {
            input.set_text(query, cx);
            input.focus(window, cx);
        });
    }

    pub(crate) fn back(&mut self, cx: &mut Context<Self>) {
        if self.selected.take().is_some() {
            self.scroll_to_top();
            cx.emit(ExtensionsViewEvent::TitleChanged("Integrations".into()));
            cx.notify();
        }
    }

    fn on_back(&mut self, _: &Back, _: &mut Window, cx: &mut Context<Self>) {
        // Escape leaves an extension's page. With the catalog open there is nothing to leave,
        // so it belongs to whatever holds the view — the Settings dialog closes on it.
        if self.selected.is_none() {
            cx.propagate();
            return;
        }
        self.back(cx);
    }

    fn on_focus_search(&mut self, _: &FocusSearch, window: &mut Window, cx: &mut Context<Self>) {
        self.back(cx);
        self.search.update(cx, |input, cx| input.focus(window, cx));
    }

    /// Asks the keychain for this extension's provider keys, off the main thread: a keychain can
    /// take a moment, and on Linux it can be a prompt. `render` only ever reads the answer.
    fn load_sandbox_keys(&mut self, entry: &CatalogEntry, cx: &mut Context<Self>) {
        #[cfg(not(target_family = "wasm"))]
        {
            let providers: Vec<String> = entry
                .manifest
                .sandbox_providers()
                .map(|provider| provider.id.clone())
                .filter(|id| !self.sandbox_keys.contains_key(id))
                .collect();
            if providers.is_empty() {
                return;
            }
            cx.spawn(async move |this, cx| {
                let read = cx
                    .background_spawn(async move {
                        providers
                            .into_iter()
                            .map(|id| {
                                let masked = sandbox::keys::get(&id).map(|key| SharedString::from(sandbox::keys::mask(&key)));
                                (id, masked)
                            })
                            .collect::<Vec<_>>()
                    })
                    .await;
                this.update(cx, |this, cx| {
                    // Every provider that can be asked, which is the ones with a key and the
                    // ones that never wanted one.
                    let askable: Vec<String> = read
                        .iter()
                        .filter(|(id, masked)| masked.is_some() || sandbox::providers::auth(id) == Some(sandbox::providers::Auth::None))
                        .map(|(id, _)| id.clone())
                        .collect();
                    this.sandbox_keys.extend(read);
                    for provider in askable {
                        this.refresh_sandboxes(&provider, cx);
                    }
                    cx.notify();
                })
                .ok();
            })
            .detach();
        }
        #[cfg(target_family = "wasm")]
        let _ = entry;
    }

    /// What is known about `provider`'s key: `None` while it is still being read.
    pub(crate) fn sandbox_key(&self, provider: &str) -> Option<Option<SharedString>> {
        self.sandbox_keys.get(provider).cloned()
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
                        this.keep_key(&provider, &key, cx);
                        this.sandboxes.insert(provider.clone(), listed);
                        if sandbox_actions::has_actions(&provider) {
                            this.refresh_snapshots(cx);
                        }
                    }
                    // Refused. Keeping it would only hide the problem until the first command.
                    Some(Err(error)) if error.kind == sandbox::ErrorKind::Auth => {
                        this.key_error = Some(error.message.into());
                    }
                    // Could not be checked -- offline, or the provider is down. The key may well
                    // be right, so it is kept, and the page says it is unchecked rather than good.
                    Some(Err(error)) => {
                        this.keep_key(&provider, &key, cx);
                        this.key_error = Some(format!("Saved, but it could not be checked. {}", error.message).into());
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
    fn keep_key(&mut self, provider: &str, key: &str, _cx: &mut Context<Self>) {
        match sandbox::keys::store(provider, key) {
            Ok(()) => {
                self.sandbox_keys.insert(provider.to_string(), Some(SharedString::from(sandbox::keys::mask(key))));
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

    pub(crate) fn provider_sandboxes(&self, provider: &str) -> Option<&[sandbox::Listed]> {
        self.sandboxes.get(provider).map(Vec::as_slice)
    }

    /// Asks the provider what the account has. Called when a page with a saved key opens, and
    /// after a sandbox is stopped.
    pub(crate) fn refresh_sandboxes(&mut self, provider: &str, cx: &mut Context<Self>) {
        if sandbox_actions::has_actions(provider) {
            self.refresh_snapshots(cx);
        }
        #[cfg(not(target_family = "wasm"))]
        {
            let provider = provider.to_string();
            cx.spawn(async move |this, cx| {
                let listed = {
                    let provider = provider.clone();
                    cx.background_spawn(async move { sandbox::providers::connect(&provider).and_then(|client| client.list()).ok() }).await
                };
                this.update(cx, |this, cx| {
                    if let Some(listed) = listed {
                        this.sandboxes.insert(provider, listed);
                        cx.notify();
                    }
                })
                .ok();
            })
            .detach();
        }
        #[cfg(target_family = "wasm")]
        let _ = provider;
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
        }
        self.sandbox_keys.insert(provider.to_string(), None);
        self.editing_key = None;
        cx.notify();
    }

    fn filter(&self, cx: &App) -> Filter {
        Filter::from_setting(&settings::get(cx).extensions_active_tab)
    }

    fn set_filter(&mut self, filter: Filter, cx: &mut Context<Self>) {
        let value = filter.setting().to_string();
        settings::update(cx, |settings| settings.extensions_active_tab = value);
        self.scroll_to_top();
        cx.notify();
    }

    /// The mark of the extension whose page is open, as a path or URL and whether it is drawn in
    /// the text colour: the tab holding this view wears it, the way a browser tab wears a
    /// favicon. Without it every integration's tab is the same puzzle piece.
    pub fn open_mark(&self, cx: &App) -> Option<(SharedString, bool)> {
        let entry = extensions::get(cx).entry(self.selected.as_ref()?)?;
        match entry.icon? {
            extensions::ExtensionIcon::Embedded { path, monochrome } => Some((path.into(), monochrome)),
            extensions::ExtensionIcon::Remote(url) => Some((url.into(), false)),
        }
    }

    /// Installs, asking first when the build arrives without a published checksum: Athas pins
    /// the hash of what it downloads and refuses a later build at that address that differs,
    /// but the first download is taken on trust, so it is the user's to take.
    pub(crate) fn install(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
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

    fn visible_entries(&self, cx: &App) -> Vec<(CatalogEntry, ExtensionStatus)> {
        let query = self.search.read(cx).text().trim().to_lowercase();
        let filter = self.filter(cx);
        let extensions = extensions::get(cx);
        let settings = settings::get(cx);
        let mut entries: Vec<(CatalogEntry, ExtensionStatus)> = catalog_entries(cx)
            .into_iter()
            .filter(|entry| query.is_empty() || matches_query(entry, &query))
            .map(|entry| {
                let status = extensions.status(&entry.manifest.id, settings, cx);
                (entry, status)
            })
            .filter(|(entry, status)| filter.admits(entry, status))
            .collect();
        entries.sort_by(|(a, _), (b, _)| {
            (a.kind, a.manifest.display_name.to_lowercase()).cmp(&(b.kind, b.manifest.display_name.to_lowercase()))
        });
        entries
    }

    /// How many integrations the catalog could show, and how many it does.
    fn counts(&self, visible: usize, cx: &App) -> String {
        let extensions = extensions::get(cx);
        let total = catalog_entries(cx).len();
        let narrowed = visible != total;
        let mut detail = if narrowed {
            format!("{visible} of {total} integrations")
        } else {
            format!("{total} integration{}", if total == 1 { "" } else { "s" })
        };
        // Counted over what this page lists: the themes, colour and icon, are installed from
        // Settings and are not part of the number beside it.
        let settings = settings::get(cx);
        let themes = extensions::get(cx)
            .entries()
            .iter()
            .filter(|entry| is_theme(entry.kind))
            .filter(|entry| extensions.status(&entry.manifest.id, settings, cx).installed)
            .count();
        let installed = extensions.installed_count(cx).saturating_sub(themes);
        if installed > 0 {
            detail.push_str(&format!(" · {installed} installed"));
        }
        detail
    }

    /// The bar Settings pins above the page: the categories, the updates button and the search
    /// on one line, so the catalog scrolls under a toolbar that stays put. `None` while an
    /// extension's own page is open, which has a breadcrumb of its own instead.
    pub fn page_toolbar(&mut self, cx: &mut Context<Self>) -> Option<AnyElement> {
        if !self.embedded() || self.selected.is_some() {
            return None;
        }
        let extensions = extensions::get(cx);
        let settings = settings::get(cx);
        let updates = extensions
            .entries()
            .iter()
            .filter(|entry| extensions.status(&entry.manifest.id, settings, cx).update_available)
            .count();
        Some(
            div()
                .flex()
                .items_center()
                .gap(px(8.))
                .w_full()
                .min_w_0()
                // Settings floats its close button over the top right corner of the page.
                .pr(px(32.))
                .child(div().flex().flex_1().min_w_0().child(self.render_filters(cx)))
                .when(updates > 0, |this| {
                    this.child(
                        Button::new("extensions-update-all", format!("Update {updates}"))
                            .leading_icon(IconName::Download)
                            .size(ButtonSize::Small)
                            .variant(ButtonVariant::Accent)
                            .on_click(cx.listener(|_, _, _, cx| extensions::update_all(cx).detach())),
                    )
                })
                .child(div().flex_none().w(px(196.)).child(self.search.clone()))
                .into_any_element(),
        )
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

    /// The page's header (`WorkbenchContent`): "Integrations" over the count, the search at the
    /// end. On its own; as a page of Settings the toolbar carries the search instead.
    fn render_header(&self, visible: usize, colors: &ThemeColors, cx: &mut Context<Self>) -> impl IntoElement {
        let extensions = extensions::get(cx);
        let settings = settings::get(cx);
        let updates = extensions
            .entries()
            .iter()
            .filter(|entry| extensions.status(&entry.manifest.id, settings, cx).update_available)
            .count();
        let mut detail = self.counts(visible, cx);
        if updates > 0 {
            detail.push_str(&format!(" · {updates} update{}", if updates == 1 { "" } else { "s" }));
        }
        let embedded = self.embedded();
        div()
            .flex()
            .flex_wrap()
            .items_center()
            .justify_between()
            .gap(px(16.))
            .mb(if embedded { px(12.) } else { px(16.) })
            // Settings floats its close button over the top right corner of the page.
            .when(embedded, |this| this.pr(px(32.)))
            .min_w_0()
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_w(px(224.))
                    .when(!embedded, |this| {
                        this.child(
                            div()
                                .text_size(typography::text_lg())
                                .line_height(px(21.))
                                .font_weight(typography::MEDIUM)
                                .text_color(colors.foreground)
                                .child("Integrations"),
                        )
                    })
                    .child(
                        div()
                            .when(!embedded, |this| this.mt(px(2.)))
                            .text_size(typography::text_sm())
                            .line_height(px(20.))
                            .text_color(colors.subtle_foreground)
                            .child(detail),
                    ),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .children(self.render_update_all(updates, cx))
                    .child(div().w(px(196.)).child(self.search.clone())),
            )
    }

    /// Update All, and what it is doing while it runs: `3/7`, counted from how many updates are
    /// left against how many it started with, with the spinner in place of its icon. A button
    /// that only greys out says an update is running but not how far along it is, and these are
    /// downloads -- the one thing the reader wants is whether it is moving.
    fn render_update_all(&self, updates: usize, cx: &mut Context<Self>) -> Option<impl IntoElement> {
        match self.update_all_total {
            Some(total) => {
                let done = total.saturating_sub(updates).min(total);
                Some(
                    Button::new("extensions-update-all", format!("{done}/{total}"))
                        .leading(ui::Spinner::new("extensions-update-all-spinner").compact().into_any_element())
                        .size(ButtonSize::Small)
                        .variant(ButtonVariant::Accent)
                        .disabled(true),
                )
            }
            None if updates > 0 => Some(
                Button::new("extensions-update-all", "Update All")
                    .leading_icon(IconName::Download)
                    .size(ButtonSize::Small)
                    .variant(ButtonVariant::Accent)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.update_all_total = Some(updates);
                        let task = extensions::update_all(cx);
                        cx.spawn(async move |this, cx| {
                            task.await.ok();
                            this.update(cx, |this, cx| {
                                this.update_all_total = None;
                                cx.notify();
                            })
                            .ok();
                        })
                        .detach();
                    })),
            ),
            None => None,
        }
    }

        /// "Installed" is not a category -- a theme stays a theme once it is installed -- so it is a
        /// switch among the header's controls rather than a tab among the kinds. It turns off by
        /// going back to "All", which is the filter it replaced.
        fn render_installed_toggle(&self, cx: &mut Context<Self>) -> Option<impl IntoElement> {
            if extensions::get(cx).installed_count(cx) == 0 {
                return None;
            }
            let showing_installed = self.filter(cx) == Filter::Installed;
            Some(
                Button::new("extensions-installed-filter", "Installed")
                    // The size of a chip beside it: it is one of the filters, and reads as one.
                    .size(ButtonSize::Medium)
                    .variant(ButtonVariant::Ghost)
                    .filled_when_active()
                    .active(showing_installed)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.set_filter(if showing_installed { Filter::All } else { Filter::Installed }, cx);
                    })),
            )
        }

        /// The category tabs: a segmented control, labels only, one per kind the catalog holds.
    fn render_filters(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let active = self.filter(cx);
        let entries = catalog_entries(cx);
        let mut triggers = vec![ui::TabsTrigger::new(Filter::All.setting(), "All")];
        for kind in ExtensionKind::ALL {
            if entries.iter().any(|entry| entry.kind == kind) {
                triggers.push(ui::TabsTrigger::new(Filter::Kind(kind).setting(), kind.label()));
            }
        }
        let view = cx.entity().downgrade();
        // Installed rides at the end of this row rather than up beside the search: it narrows the
        // catalog like the kinds beside it do, and read there it is plainly one of the filters.
        div()
            .id("extensions-filters")
            .flex()
            .items_center()
            .gap(px(8.))
            .when(!self.embedded(), |this| this.flex_none().mb(px(12.)))
            .min_w_0()
            .child(
                div().min_w_0().child(
                    ui::Tabs::new("extensions-filter-tabs", triggers, active.setting()).wrap().on_change(move |value, _, cx| {
                        let filter = Filter::from_setting(value);
                        view.update(cx, |this, cx| this.set_filter(filter, cx)).ok();
                    }),
                ),
            )
            .child(div().flex_1().min_w_0())
            .children(self.render_installed_toggle(cx))
    }

    fn render_catalog_notice(&self, colors: &ThemeColors, cx: &mut Context<Self>) -> Option<AnyElement> {
        let registry = extensions::get(cx);
        let CatalogSource::Failed(error) = registry.catalog_source().clone() else { return None };
        let message = if registry.catalog().entries().is_empty() {
            "Could not load Integrations. Only installed items are available."
        } else {
            "Could not refresh Integrations. Showing the last saved catalog."
        };
        Some(
            div()
                .flex()
                .items_center()
                .gap(px(8.))
                .mb(px(12.))
                .px(px(10.))
                .py(px(6.))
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

    /// What an integration's state looks like on a catalog card: one glyph, in the colour the
    /// state has everywhere else. A grid of ninety cards cannot carry "Install", "Installed",
    /// "Update" and "Disabled" as words -- four labels of four widths down three columns is what
    /// the eye lands on instead of the names -- so the state is a mark in the same place and at
    /// the same size on every card, and the word for it is in its tooltip.
    fn render_state(&self, entry: &CatalogEntry, status: &ExtensionStatus, colors: &ThemeColors, cx: &mut Context<Self>) -> AnyElement {
        let id = entry.manifest.id.clone();
        // A state that can be acted on is a button; one that is only true is a glyph.
        let glyph = |icon: IconName, color: gpui::Hsla, tooltip: &'static str| {
            div()
                .id("extension-state")
                .flex()
                .flex_none()
                .items_center()
                .justify_center()
                .size(metrics::chrome_hit_target())
                .child(Icon::new(icon).size(IconSize::Small).color(color))
                .anchored_tooltip(move || ui::Tooltip::new(tooltip))
                .into_any_element()
        };
        if let Some(operation) = status.operation {
            let label = operation_label(operation);
            return div()
                .id("extension-busy")
                .flex()
                .flex_none()
                .items_center()
                .justify_center()
                .size(metrics::chrome_hit_target())
                .child(ui::Spinner::new(SharedString::from(format!("extension-busy-{id}"))).compact())
                .anchored_tooltip(move || ui::Tooltip::new(label.clone()))
                .into_any_element();
        }
        if status.error.is_some() {
            return glyph(IconName::Warning, colors.destructive, "Failed to install");
        }
        if status.update_available {
            let update_id = id.clone();
            return Button::icon(SharedString::from(format!("extension-update-{id}")), IconName::Download)
                .size(ButtonSize::Small)
                .tone(ui::ButtonTone::Accent)
                .tooltip("Update")
                .on_click(cx.listener(move |this, _, window, cx| {
                    cx.stop_propagation();
                    this.install(&update_id, window, cx);
                }))
                .into_any_element();
        }
        if status.blocked {
            return glyph(IconName::Lock, colors.warning, "Blocked");
        }
        if status.installed {
            if has_tool_issue(&id, cx) {
                return glyph(IconName::Warning, colors.warning, "Installed, with an issue");
            }
            if !status.enabled {
                return glyph(IconName::Pause, colors.muted_foreground, "Disabled");
            }
            return glyph(IconName::Check, colors.success, "Installed");
        }
        let install_id = id.clone();
        Button::icon(SharedString::from(format!("extension-install-{id}")), IconName::Plus)
            .size(ButtonSize::Small)
            .tooltip("Install")
            .on_click(cx.listener(move |this, _, window, cx| {
                // The card opens the extension's page; its button only installs.
                cx.stop_propagation();
                this.install(&install_id, window, cx);
            }))
            .into_any_element()
    }

    /// One catalog card: the mark, the name, and the state's glyph at the end. Three to a line.
    /// The names are what the catalog is read by, so a card holds nothing else -- the sentence
    /// that explains an integration belongs on its own page, where there is room to read it.
    fn render_row(&self, entry: &CatalogEntry, status: &ExtensionStatus, colors: &ThemeColors, cx: &mut Context<Self>) -> AnyElement {
        let id = entry.manifest.id.clone();
        let open_id = id.clone();
        let view = cx.entity().downgrade();
        div()
            .id(SharedString::from(format!("extension-{id}")))
            .group(ROW_GROUP)
            .flex()
            .items_center()
            .gap(px(10.))
            .h(px(56.))
            .pl(px(10.))
            .pr(px(6.))
            .rounded(metrics::radius_lg())
            // Nothing at rest: no fill and no outline, so the page is the marks and the names and
            // the grid they stand in. The card appears under the pointer, as a row does.
            .hover(|style| style.bg(colors.accent))
            .child(extension_icon(entry, px(32.), colors))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_size(typography::text_sm())
                    .font_weight(typography::MEDIUM)
                    .text_color(colors.foreground)
                    .child(entry.manifest.display_name.clone()),
            )
            .child(self.render_state(entry, status, colors, cx))
            .on_click(move |_, _, cx| {
                view.update(cx, |this, cx| this.open_extension(&open_id, cx)).ok();
            })
            .into_any_element()
    }

    fn render_catalog(&self, entries: &[(CatalogEntry, ExtensionStatus)], colors: &ThemeColors, cx: &mut Context<Self>) -> AnyElement {
        if entries.is_empty() {
            let searching = !self.search.read(cx).text().trim().is_empty();
            return div()
                .flex()
                .min_h(px(256.))
                .items_center()
                .justify_center()
                .child(
                    EmptyState::new("No integrations found").icon(IconName::Package).when(searching, |state| {
                        state.action(
                            Button::new("extensions-clear-search", "Clear search")
                                .size(ButtonSize::Small)
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.search.update(cx, |input, cx| input.set_text("", cx));
                                })),
                        )
                    }),
                )
                .into_any_element();
        }
        // "All" with an empty search is the way in, not a list of ninety: a few of every kind in
        // the order the kinds matter, and a way into each one's own list. Anything narrower --
        // a kind, Installed, a search -- is already a list, and shows all of what it found.
        if self.filter(cx) == Filter::All && self.search.read(cx).text().trim().is_empty() {
            return self.render_landing(entries, colors, cx);
        }
        let grouped = self.filter(cx).grouped();
        let mut sections: Vec<AnyElement> = Vec::new();
        let mut rows: Vec<AnyElement> = Vec::new();
        let mut current_kind: Option<ExtensionKind> = None;
        let mut count = 0;
        for (entry, status) in entries {
            if grouped
                && let Some(kind) = current_kind.filter(|kind| *kind != entry.kind)
            {
                sections.push(self.section(kind.label(), count, std::mem::take(&mut rows), None, colors));
            }
            if current_kind != Some(entry.kind) {
                count = 0;
            }
            count += 1;
            current_kind = Some(entry.kind);
            rows.push(self.render_row(entry, status, colors, cx));
        }
        if let Some(kind) = current_kind {
            let title = if grouped { kind.label() } else { self.filter_label(cx) };
            sections.push(self.section(title, count, rows, None, colors));
        }
        div().flex().flex_col().gap(px(20.)).children(sections).into_any_element()
    }

    /// The first page: every kind that has anything, cut to [`LANDING_PER_KIND`], each with the
    /// way into its own list when there is more behind it.
    fn render_landing(&self, entries: &[(CatalogEntry, ExtensionStatus)], colors: &ThemeColors, cx: &mut Context<Self>) -> AnyElement {
        let mut sections: Vec<AnyElement> = Vec::new();
        for kind in ExtensionKind::ALL {
            let of_kind: Vec<&(CatalogEntry, ExtensionStatus)> = entries.iter().filter(|(entry, _)| entry.kind == kind).collect();
            if of_kind.is_empty() {
                continue;
            }
            let rows = of_kind.iter().take(LANDING_PER_KIND).map(|(entry, status)| self.render_row(entry, status, colors, cx)).collect();
            let more = (of_kind.len() > LANDING_PER_KIND).then(|| {
                let view = cx.entity().downgrade();
                Button::new(SharedString::from(format!("extensions-show-all-{}", kind.id())), format!("All {}", of_kind.len()))
                    .size(ButtonSize::Small)
                    .variant(ButtonVariant::Ghost)
                    .trailing_icon(IconName::ArrowRight)
                    .on_click(move |_, _, cx| {
                        view.update(cx, |this, cx| this.set_filter(Filter::Kind(kind), cx)).ok();
                    })
                    .into_any_element()
            });
            sections.push(self.section(kind.label(), of_kind.len(), rows, more, colors));
        }
        div().flex().flex_col().gap(px(20.)).children(sections).into_any_element()
    }

    /// A headed section of the catalog: the kind, how many it holds, and the way into its own
    /// list at the end of the heading. The heading keeps the rows' own inset, so the kind sits
    /// over the names rather than over their icons.
    fn section(&self, title: &'static str, count: usize, rows: Vec<AnyElement>, action: Option<AnyElement>, colors: &ThemeColors) -> AnyElement {
        div()
            .flex()
            .flex_col()
            .min_w_0()
            .gap(px(6.))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .h(px(26.))
                    .px(px(2.))
                    .text_size(typography::text_caption())
                    .child(div().font_weight(typography::MEDIUM).text_color(colors.subtle_foreground).child(title))
                    // The count, unless the way into the kind's own list already carries it.
                    .when(action.is_none(), |this| this.child(div().text_color(colors.muted_foreground).child(count.to_string())))
                    .child(div().flex_1().min_w_0())
                    .children(action),
            )
            .child(self.grid(rows))
            .into_any_element()
    }

    /// Cards three to a line, in a grid that keeps its columns on the last line so one odd card
    /// does not stretch across the page. As a page of Settings the column is too narrow for
    /// three, so there it is one.
    fn grid(&self, cells: Vec<AnyElement>) -> AnyElement {
        let columns = if self.embedded() { 1 } else { 3 };
        let mut cells = cells.into_iter().peekable();
        let mut lines: Vec<AnyElement> = Vec::new();
        while cells.peek().is_some() {
            let line: Vec<AnyElement> = cells.by_ref().take(columns).collect();
            let empty = columns - line.len();
            lines.push(
                div()
                    .flex()
                    .gap(px(8.))
                    .children(line.into_iter().map(|cell| div().flex_1().min_w_0().child(cell)))
                    .children((0..empty).map(|_| div().flex_1()))
                    .into_any_element(),
            );
        }
        div().flex().flex_col().gap(px(8.)).children(lines).into_any_element()
    }

    /// The column the page is read in: the header and the catalog under it share it, or the
    /// categories would sit over a list that starts somewhere else. One column of lines, wide
    /// enough for a name and the sentence that explains it.
    fn page_width(&self, element: gpui::Div) -> gpui::Div {
        element.flex().flex_col().w_full().max_w(px(1040.)).mx_auto().px(px(24.))
    }

    fn filter_label(&self, cx: &App) -> &'static str {
        match self.filter(cx) {
            Filter::All => "All",
            Filter::Installed => "Installed",
            Filter::Kind(kind) => kind.label(),
        }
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

/// The hover group of a catalog row, so its Install shows only under the pointer.
const ROW_GROUP: &str = "extension-row";

/// How many of a kind the first page shows before it sends the reader to that kind's own list:
/// one line of the grid, so every kind is a line and the page is read down the headings.
const LANDING_PER_KIND: usize = 3;

fn has_tool_issue(id: &str, cx: &App) -> bool {
    extensions::get(cx).tool_statuses(id).is_some_and(|statuses| statuses.issue().is_some())
}

fn matches_query(entry: &CatalogEntry, query: &str) -> bool {
    let manifest = &entry.manifest;
    let contains = |text: &str| text.to_lowercase().contains(query);
    contains(&manifest.display_name)
        || contains(&manifest.description)
        || contains(&manifest.publisher)
        || contains(&manifest.id)
        || contains(entry.kind.label())
        || manifest.languages().any(|language| contains(&language.id) || language.extensions.iter().any(|ext| contains(ext)))
        || manifest.mcp_servers().any(|server| contains(&server.id))
}

impl Render for ExtensionsView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let colors = cx.theme().colors.clone();
        let body = match self.selected.clone().and_then(|id| extensions::get(cx).entry(&id)) {
            Some(entry) => detail::render(self, &entry, &colors, cx),
            None => {
                let entries = self.visible_entries(cx);
                let embedded = self.embedded();
                // Embedded, the header's count sits in the search placeholder and its categories
                // in the toolbar Settings pins above the page, which also scrolls the catalog.
                if embedded {
                    div()
                    .flex()
                    .flex_col()
                    .w_full()
                    .children(self.render_catalog_notice(&colors, cx))
                        .child(self.render_catalog(&entries, &colors, cx))
                        .into_any_element()
                } else {
                    // The title, the count and the categories stay put; only the catalog moves under
                    // them. Scrolled, the catalog fades out behind the header the way every other
                    // clipped list in Athas does, so the row cut off at the top says it is cut off.
                    let header = self
                        .page_width(div().pt(px(20.)))
                        .children(self.render_catalog_notice(&colors, cx))
                        .child(self.render_header(entries.len(), &colors, cx))
                        .child(self.render_filters(cx));
                    let catalog = div()
                        .id("extensions-list")
                        .flex_1()
                        .min_h_0()
                        .overflow_y_scroll()
                        .child(self.page_width(div().pb(px(20.))).child(self.render_catalog(&entries, &colors, cx)))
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
            .when(!self.embedded(), |this| this.min_h_0().size_full().bg(colors.background))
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
