//! What a sandbox on a provider's page can do beyond being stopped: a shell, a desktop, a port
//! on a URL, a fork, a snapshot kept by name, a sandbox from a snapshot. Boat is the provider
//! that offers all of it, so these are Boat's, called from the rows the page already lists.
//!
//! Every action is one blocking call on the background executor. While it runs, the row says
//! what it is doing; when it ends, the page says what came of it in one line, and the list is
//! asked again rather than guessed at.

use gpui::{AnyElement, ClickEvent, Context, SharedString, Window, div, prelude::*};
use theme::ThemeColors;
use ui::scale::px;
use ui::{Button, ButtonSize, ButtonVariant, IconName, metrics, typography};

use crate::ExtensionsView;

/// Whether the rows of `provider` offer more than Stop.
pub(crate) fn has_actions(provider: &str) -> bool {
    #[cfg(not(target_family = "wasm"))]
    return provider == sandbox::boat::ID;
    #[cfg(target_family = "wasm")]
    {
        let _ = provider;
        false
    }
}

/// A question asked under one sandbox's row before an action that needs an answer.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Prompt {
    pub sandbox: String,
    pub kind: PromptKind,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum PromptKind {
    Create,
    /// Which port to put on a URL.
    Port,
    /// What to call the snapshot.
    Snapshot,
    /// Delete for good, asked once more.
    Delete,
    /// Delete a saved snapshot, asked once more. `sandbox` holds its name.
    DeleteSnapshot,
}

/// A saved snapshot as the page shows it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct SnapshotRow {
    pub name: String,
    pub ready: bool,
    pub detail: String,
}

/// What a finished action leaves behind.
#[cfg(not(target_family = "wasm"))]
enum Done {
    Notice(String),
    OpenUrl { url: String, notice: String },
    Desktop { url: String, id: String },
    Terminal { command: String, notice: String },
}

impl ExtensionsView {
    pub(crate) fn sandbox_prompt(&self) -> Option<&Prompt> {
        self.sandbox_prompt.as_ref()
    }

    pub(crate) fn sandbox_busy(&self, sandbox: &str) -> Option<SharedString> {
        self.sandbox_busy.get(sandbox).cloned()
    }

    pub(crate) fn sandbox_notice(&self) -> Option<&(SharedString, bool)> {
        self.sandbox_notice.as_ref()
    }

    pub(crate) fn saved_snapshots(&self) -> Option<&[SnapshotRow]> {
        self.saved_snapshots.as_deref()
    }

    pub(crate) fn prompt_field(&self) -> gpui::Entity<ui::TextInput> {
        self.prompt_input.clone()
    }

    pub(crate) fn render_sandbox_menu(&self) -> Option<AnyElement> {
        self.open_menu.as_ref().map(|menu| menu.render().into_any_element())
    }

    /// The menu behind a row's `…`: everything that row's sandbox can do in its state.
    pub(crate) fn deploy_sandbox_menu(&mut self, provider: &str, sandbox: &sandbox::Listed, window: &mut Window, cx: &mut Context<Self>) {
        let this = cx.entity().downgrade();
        let id = sandbox.id.clone();
        let running = sandbox.is_running();
        let item = |label: &str, icon: IconName, act: Box<dyn Fn(&mut ExtensionsView, &mut Window, &mut Context<ExtensionsView>)>| {
            let this = this.clone();
            ui::MenuItem::new(label.to_string()).icon(icon).on_select(move |window, cx| {
                this.update(cx, |view, cx| act(view, window, cx)).ok();
            })
        };
        let mut entries: Vec<ui::MenuEntry> = Vec::new();
        if running {
            let shell = id.clone();
            entries.push(item("Open Terminal", IconName::Terminal, Box::new(move |view, _, cx| view.open_shell(&shell, cx))).into());
            let desktop = id.clone();
            entries.push(item("Open Desktop", IconName::Monitor, Box::new(move |view, _, cx| view.open_desktop(&desktop, cx))).into());
            let port = id.clone();
            entries.push(item("Open a Port…", IconName::Globe, Box::new(move |view, window, cx| view.ask(&port, PromptKind::Port, window, cx))).into());
            entries.push(ui::MenuEntry::Separator);
        }
        let fork = id.clone();
        entries.push(item("Fork", IconName::GitBranch, Box::new(move |view, _, cx| view.fork_sandbox(&fork, cx))).into());
        let snapshot = id.clone();
        entries.push(item("Save Snapshot…", IconName::Save, Box::new(move |view, window, cx| view.ask(&snapshot, PromptKind::Snapshot, window, cx))).into());
        entries.push(ui::MenuEntry::Separator);
        if running {
            let (stop, provider) = (id.clone(), provider.to_string());
            entries.push(item("Stop", IconName::Stop, Box::new(move |view, _, cx| view.stop_sandbox(&provider, &stop, cx))).into());
        } else {
            let resume = id.clone();
            entries.push(item("Resume", IconName::Play, Box::new(move |view, _, cx| view.resume_sandbox(&resume, cx))).into());
        }
        let delete = id.clone();
        entries.push(item("Delete…", IconName::Trash, Box::new(move |view, window, cx| view.ask(&delete, PromptKind::Delete, window, cx))).destructive().into());
        let position = window.mouse_position();
        self.open_menu = Some(ui::OpenMenu::new(format!("sandbox-actions-{id}"), entries, position, gpui::Anchor::TopRight, window, cx, |this, _| {
            this.open_menu = None
        }));
        cx.notify();
    }

    /// Opens the question under a row, with the field ready to type in when it takes one.
    pub(crate) fn ask(&mut self, sandbox: &str, kind: PromptKind, window: &mut Window, cx: &mut Context<Self>) {
        self.sandbox_prompt = Some(Prompt { sandbox: sandbox.to_string(), kind });
        self.sandbox_notice = None;
        let (placeholder, text) = match kind {
            PromptKind::Port => ("Port, such as 3000", String::new()),
            PromptKind::Snapshot => ("Name, such as before-upgrade", String::new()),
            PromptKind::Create | PromptKind::Delete | PromptKind::DeleteSnapshot => ("", String::new()),
        };
        self.prompt_input.update(cx, |input, cx| {
            input.set_placeholder(placeholder, cx);
            input.set_text(text, cx);
            if matches!(kind, PromptKind::Port | PromptKind::Snapshot) {
                input.focus(window, cx);
            }
        });
        cx.notify();
    }

    pub(crate) fn cancel_prompt(&mut self, cx: &mut Context<Self>) {
        self.sandbox_prompt = None;
        cx.notify();
    }

    /// The prompt's answer, acted on. A port that is not a number says so instead of asking Boat.
    pub(crate) fn confirm_prompt(&mut self, cx: &mut Context<Self>) {
        let Some(prompt) = self.sandbox_prompt.clone() else { return };
        let text = self.prompt_input.read(cx).text().trim().to_string();
        match prompt.kind {
            PromptKind::Create => {
                self.sandbox_prompt = None;
                #[cfg(not(target_family = "wasm"))]
                {
                    self.boat("", "Creating sandbox…", cx, |boat, _| {
                        use sandbox::Provider;
                        let created = boat.create(&sandbox::Spec::default())?;
                        Ok(Done::Notice(format!("Created {}. Open Terminal here or select it in a new session under Sandboxes → Boat.", created.id)))
                    });
                }
            }
            PromptKind::Port => match text.parse::<u16>().ok().filter(|port| *port > 0) {
                Some(port) => {
                    self.sandbox_prompt = None;
                    self.open_port(&prompt.sandbox, port, cx);
                }
                None => self.sandbox_notice = Some(("A port is a number from 1 to 65535.".into(), true)),
            },
            PromptKind::Snapshot => {
                #[cfg(not(target_family = "wasm"))]
                match sandbox::boat::snapshot_name(&text) {
                    Some(name) => {
                        self.sandbox_prompt = None;
                        self.save_snapshot(&prompt.sandbox, name, cx);
                    }
                    None => {
                        self.sandbox_notice = Some(("A name is lowercase letters, digits and dashes, and starts with a letter or digit.".into(), true))
                    }
                }
            }
            PromptKind::Delete => {
                self.sandbox_prompt = None;
                self.delete_sandbox(&prompt.sandbox, cx);
            }
            PromptKind::DeleteSnapshot => {
                self.sandbox_prompt = None;
                self.delete_snapshot(&prompt.sandbox, cx);
            }
        }
        cx.notify();
    }

    pub(crate) fn open_shell(&mut self, id: &str, cx: &mut Context<Self>) {
        #[cfg(not(target_family = "wasm"))]
        self.boat(id, "Opening a terminal…", cx, |boat, id| {
            let access = boat.ssh(&id)?;
            Ok(Done::Terminal { command: access.command(), notice: format!("Opened a terminal in {id}.") })
        });
        #[cfg(target_family = "wasm")]
        let _ = (id, cx);
    }

    pub(crate) fn open_desktop(&mut self, id: &str, cx: &mut Context<Self>) {
        #[cfg(not(target_family = "wasm"))]
        self.boat(id, "Starting the desktop…", cx, |boat, id| {
            Ok(match boat.desktop(&id)? {
                sandbox::boat::Desktop::Ready(url) => Done::Desktop { url, id },
                sandbox::boat::Desktop::Starting(message) => Done::Notice(message),
            })
        });
        #[cfg(target_family = "wasm")]
        let _ = (id, cx);
    }

    fn open_port(&mut self, id: &str, port: u16, cx: &mut Context<Self>) {
        #[cfg(not(target_family = "wasm"))]
        self.boat(id, format!("Opening port {port}…"), cx, move |boat, id| {
            let url = boat.expose_port(&id, port, false)?;
            Ok(Done::OpenUrl { notice: format!("Port {port} is at {url} (copied). Only someone with the whole link gets in."), url })
        });
        #[cfg(target_family = "wasm")]
        let _ = (id, port, cx);
    }

    pub(crate) fn fork_sandbox(&mut self, id: &str, cx: &mut Context<Self>) {
        #[cfg(not(target_family = "wasm"))]
        self.boat(id, "Forking…", cx, |boat, id| {
            let copy = boat.fork(&id)?;
            Ok(Done::Notice(format!("Forked {id} into {copy}. It starts from {id}'s newest snapshot.")))
        });
        #[cfg(target_family = "wasm")]
        let _ = (id, cx);
    }

    pub(crate) fn resume_sandbox(&mut self, id: &str, cx: &mut Context<Self>) {
        #[cfg(not(target_family = "wasm"))]
        self.boat(id, "Resuming…", cx, |boat, id| {
            boat.resume(&id)?;
            Ok(Done::Notice(format!("{id} is starting again, with its disk as it was.")))
        });
        #[cfg(target_family = "wasm")]
        let _ = (id, cx);
    }

    #[cfg(not(target_family = "wasm"))]
    fn save_snapshot(&mut self, id: &str, name: String, cx: &mut Context<Self>) {
        self.boat(id, format!("Saving {name}…"), cx, move |boat, id| {
            boat.save_snapshot(&id, &name)?;
            Ok(Done::Notice(format!("Saving {id} as {name}. A new sandbox can start from it once it is ready.")))
        });
    }

    fn delete_sandbox(&mut self, id: &str, cx: &mut Context<Self>) {
        #[cfg(not(target_family = "wasm"))]
        self.boat(id, "Deleting…", cx, |boat, id| {
            boat.delete(&id)?;
            Ok(Done::Notice(format!("Deleted {id} and its disk.")))
        });
        #[cfg(target_family = "wasm")]
        let _ = (id, cx);
    }

    pub(crate) fn start_from_snapshot(&mut self, name: &str, cx: &mut Context<Self>) {
        #[cfg(not(target_family = "wasm"))]
        self.boat(name, "Starting…", cx, |boat, name| {
            let id = boat.start_from_snapshot(&name)?;
            Ok(Done::Notice(format!("Started {id} from {name}.")))
        });
        #[cfg(target_family = "wasm")]
        let _ = (name, cx);
    }

    fn delete_snapshot(&mut self, name: &str, cx: &mut Context<Self>) {
        #[cfg(not(target_family = "wasm"))]
        self.boat(name, "Deleting…", cx, |boat, name| {
            boat.delete_snapshot(&name)?;
            Ok(Done::Notice(format!("Deleted the snapshot {name}.")))
        });
        #[cfg(target_family = "wasm")]
        let _ = (name, cx);
    }

    /// Boat's page as a signed-in account sees it, for the snapshot tool: a running sandbox
    /// with a question open under it, a stopped one, and saved snapshots.
    #[doc(hidden)]
    pub fn show_boat_fixture(&mut self, scene: &str, window: &mut Window, cx: &mut Context<Self>) {
        let provider = "boat".to_string();
        let masked_key = Some("boat_…a1b2".into());
        if matches!(scene, "empty" | "create") {
            extensions::sandboxes::SandboxInventory::publish(&provider, extensions::sandboxes::Account { masked_key, listed: Ok(Vec::new()) }, cx);
            self.saved_snapshots = Some(Vec::new());
            if scene == "create" {
                self.ask("", PromptKind::Create, window, cx);
            }
            cx.notify();
            return;
        }
        let running = sandbox::Listed {
            id: "bx_f7k2q9hd".into(),
            template: "default".into(),
            state: "running".into(),
            cpus: 4,
            memory_mb: 8 * 1024,
            ..Default::default()
        };
        let stopped = sandbox::Listed { id: "bx_m3p8w2ka".into(), template: "large".into(), state: "stopped".into(), cpus: 8, memory_mb: 16 * 1024, ..Default::default() };
        extensions::sandboxes::SandboxInventory::publish(&provider, extensions::sandboxes::Account { masked_key, listed: Ok(vec![running, stopped]) }, cx);
        self.saved_snapshots = Some(vec![
            SnapshotRow { name: "before-upgrade".into(), ready: true, detail: "1.4 GB · from bx_f7k2q9hd".into() },
            SnapshotRow { name: "node-22-base".into(), ready: false, detail: "saving · from bx_m3p8w2ka".into() },
        ]);
        self.sandbox_notice = Some(("Port 3000 is at https://bx-f7k2q9hd-3000.on.boat.dev?_token=… (copied).".into(), false));
        if self.sandbox_prompt.is_none() {
            self.ask("bx_f7k2q9hd", PromptKind::Snapshot, window, cx);
        }
        cx.notify();
    }

    /// Asks Boat for the saved snapshots. Called with the sandbox list.
    pub(crate) fn refresh_snapshots(&mut self, cx: &mut Context<Self>) {
        #[cfg(not(target_family = "wasm"))]
        cx.spawn(async move |this, cx| {
            let listed = cx.background_spawn(async move { sandbox::boat::from_keychain().and_then(|boat| boat.saved_snapshots()) }).await;
            this.update(cx, |this, cx| {
                if let Ok(listed) = listed {
                    this.saved_snapshots = Some(listed.into_iter().map(snapshot_row).collect());
                    cx.notify();
                }
            })
            .ok();
        })
        .detach();
        #[cfg(target_family = "wasm")]
        let _ = cx;
    }

    /// Runs one Boat call for `target` (a sandbox id, or a snapshot's name) in the background,
    /// marks the row busy meanwhile, and then says what happened and lists again.
    #[cfg(not(target_family = "wasm"))]
    fn boat(
        &mut self,
        target: &str,
        what: impl Into<SharedString>,
        cx: &mut Context<Self>,
        job: impl FnOnce(&sandbox::boat::Boat, String) -> sandbox::Result<Done> + Send + 'static,
    ) {
        if self.sandbox_busy.contains_key(target) {
            return;
        }
        let target = target.to_string();
        self.sandbox_busy.insert(target.clone(), what.into());
        self.sandbox_notice = None;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let done = {
                let target = target.clone();
                cx.background_spawn(async move { sandbox::boat::from_keychain().and_then(|boat| job(&boat, target)) }).await
            };
            this.update(cx, |this, cx| {
                this.sandbox_busy.remove(&target);
                this.sandbox_notice = Some(match done {
                    Ok(Done::Notice(notice)) => (notice.into(), false),
                    Ok(Done::Desktop { url, id }) => (open_desktop_tab(&id, url, cx), false),
                    Ok(Done::OpenUrl { url, notice }) => {
                        cx.write_to_clipboard(gpui::ClipboardItem::new_string(url.clone()));
                        cx.open_url(&url);
                        (notice.into(), false)
                    }
                    Ok(Done::Terminal { command, notice }) => {
                        workbench_api::run_in_terminal(cx, command, None);
                        (notice.into(), false)
                    }
                    Err(error) => (error.message.into(), true),
                });
                this.refresh_sandboxes(sandbox::boat::ID, cx);
                cx.notify();
            })
            .ok();
        })
        .detach();
    }
}

#[cfg(not(target_family = "wasm"))]
fn snapshot_row(snapshot: sandbox::boat::SavedSnapshot) -> SnapshotRow {
    let mut detail = Vec::new();
    match snapshot.status.as_str() {
        "ready" => {}
        "" => {}
        other => detail.push(other.to_string()),
    }
    if let Some(bytes) = snapshot.size_bytes.filter(|bytes| *bytes > 0) {
        detail.push(size_label(bytes));
    }
    if !snapshot.source.is_empty() {
        detail.push(format!("from {}", snapshot.source));
    }
    SnapshotRow { ready: snapshot.status == "ready", name: snapshot.name, detail: detail.join(" · ") }
}

fn size_label(bytes: u64) -> String {
    const GB: f64 = 1024. * 1024. * 1024.;
    const MB: f64 = 1024. * 1024.;
    match bytes as f64 {
        size if size >= GB => format!("{:.1} GB", size / GB),
        size => format!("{:.0} MB", (size / MB).max(1.)),
    }
}

/// The question under a row: a field and its button, or a sentence and a button that deletes.
pub(crate) fn render_prompt(view: &ExtensionsView, prompt: &Prompt, colors: &ThemeColors, cx: &mut Context<ExtensionsView>) -> AnyElement {
    let (question, confirm, variant): (SharedString, &str, ButtonVariant) = match prompt.kind {
        PromptKind::Create => (
            format!("Start a sandbox with a {}-minute timeout? Boat charges may apply.", sandbox::DEFAULT_TIMEOUT_SECONDS / 60).into(),
            "Create sandbox",
            ButtonVariant::Accent,
        ),
        PromptKind::Port => ("Put a port on a link. The link carries a token: only someone with all of it gets in.".into(), "Open", ButtonVariant::Accent),
        PromptKind::Snapshot => ("Keep this disk under a name. A new sandbox can start from it.".into(), "Save", ButtonVariant::Accent),
        PromptKind::Delete => (format!("Delete {} and its disk for good? Saved snapshots stay.", prompt.sandbox).into(), "Delete", ButtonVariant::Destructive),
        PromptKind::DeleteSnapshot => (format!("Delete the snapshot {} for good?", prompt.sandbox).into(), "Delete", ButtonVariant::Destructive),
    };
    let takes_text = matches!(prompt.kind, PromptKind::Port | PromptKind::Snapshot);
    div()
        .flex()
        .flex_wrap()
        .items_center()
        .gap(metrics::space::base())
        .px(metrics::space_lg())
        .py(metrics::space_md())
        .border_b_1()
        .border_color(colors.divider)
        .bg(colors.surface)
        .text_size(typography::text_sm())
        .child(div().flex_1().min_w(px(200.)).text_color(colors.muted_foreground).child(question))
        .when(takes_text, |this| this.child(div().w(px(220.)).child(view.prompt_field())))
        .child(
            Button::new("sandbox-prompt-confirm", confirm)
                .variant(variant)
                .size(ButtonSize::Small)
                .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.confirm_prompt(cx))),
        )
        .child(
            Button::new("sandbox-prompt-cancel", "Cancel")
                .variant(ButtonVariant::Ghost)
                .size(ButtonSize::Small)
                .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.cancel_prompt(cx))),
        )
        .into_any_element()
}

#[cfg(not(target_family = "wasm"))]
fn open_desktop_tab(id: &str, url: String, cx: &mut gpui::App) -> SharedString {
    workbench_api::open_browser_tab(cx, url);
    format!("Opened {id}’s desktop in an Athas tab.").into()
}

#[cfg(test)]
mod tests {
    #[cfg(not(target_family = "wasm"))]
    #[test]
    fn desktop_opens_one_athas_tab_with_the_complete_url() {
        gpui::TestAppContext::single().update(|cx| {
            let url = "https://desktop.example.test/?token=a%2Bb#connect".to_string();
            let notice = super::open_desktop_tab("bx_test", url.clone(), cx);
            assert_eq!(workbench_api::take(cx), vec![workbench_api::OpenRequest::BrowserTab { url }]);
            assert!(!notice.contains("token"));
        });
    }

    #[test]
    fn a_size_reads_in_the_unit_that_fits_it() {
        assert_eq!(super::size_label(3 * 1024 * 1024 * 1024 / 2), "1.5 GB");
        assert_eq!(super::size_label(300 * 1024 * 1024), "300 MB");
        assert_eq!(super::size_label(10), "1 MB");
    }
}
