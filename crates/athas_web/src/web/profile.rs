use super::{ACCOUNT, dashboard};
use crate::cloud::{WebsiteAccount, WebsiteUser};
use account::widgets;
use gpui::{Context, Entity, Window, div, prelude::*};
use serde_json::json;
use theme::ActiveTheme;
use ui::{Button, ButtonTone, ButtonVariant, TextInput, metrics, typography};

pub(super) fn input(label: &'static str, value: &str, secret: bool, window: &mut Window, cx: &mut gpui::App) -> Entity<TextInput> {
    let field = cx.new(|cx| {
        let input = TextInput::new(window, cx).placeholder(label);
        if secret { input.masked() } else { input }
    });
    if !value.is_empty() {
        field.update(cx, |field, cx| field.set_text(value.to_owned(), cx));
    }
    field
}

#[derive(Clone, Copy, PartialEq)]
enum Mode {
    Edit,
    Password,
    Delete,
}

pub(super) struct Profile {
    name: Entity<TextInput>,
    email: Entity<TextInput>,
    panel: Option<Mode>,
    fields: Vec<Entity<TextInput>>,
    busy: bool,
    message: Option<Result<&'static str, String>>,
}

impl Profile {
    pub(super) fn new(user: &WebsiteUser, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let name = input("Full name", user.name.as_deref().unwrap_or_default(), false, window, cx);
        let email = input("Email", &user.email, false, window, cx);
        for field in [&name, &email] {
            cx.subscribe(field, |this, _, event, cx| {
                if matches!(event, ui::TextInputEvent::Changed(_)) {
                    this.message = None;
                    cx.notify();
                }
            })
            .detach();
        }
        Self { name, email, panel: None, fields: Vec::new(), busy: false, message: None }
    }

    fn toggle(&mut self, mode: Mode, window: &mut Window, cx: &mut Context<Self>) {
        self.message = None;
        self.fields.clear();
        if self.panel == Some(mode) {
            self.panel = None;
        } else {
            self.panel = Some(mode);
            self.fields = match mode {
                Mode::Password => vec![
                    input("Current password", "", true, window, cx),
                    input("New password", "", true, window, cx),
                    input("Confirm password", "", true, window, cx),
                ],
                Mode::Delete => vec![input("Password", "", true, window, cx), input("Type DELETE", "", false, window, cx)],
                Mode::Edit => vec![],
            };
        }
        cx.notify();
    }

    fn submit(&mut self, mode: Mode, cx: &mut Context<Self>) {
        if self.busy || (mode != Mode::Edit && self.panel != Some(mode)) {
            return;
        }
        let read = |field: &Entity<TextInput>| field.read(cx).text().to_string();
        let (method, path, body) = match mode {
            Mode::Edit => ("PATCH", "/api/account", json!({"name":read(&self.name).trim(),"email":read(&self.email).trim()})),
            Mode::Password => {
                let next = read(&self.fields[1]);
                if next != read(&self.fields[2]) {
                    self.message = Some(Err("Passwords do not match.".into()));
                    cx.notify();
                    return;
                }
                ("PATCH", "/api/account/password", json!({"currentPassword":read(&self.fields[0]),"newPassword":next}))
            }
            Mode::Delete => {
                if read(&self.fields[1]) != "DELETE" || read(&self.fields[0]).is_empty() {
                    self.message = Some(Err("Enter your password and type DELETE to confirm.".into()));
                    cx.notify();
                    return;
                }
                ("DELETE", "/api/account", json!({"password":read(&self.fields[0]),"confirm":"DELETE"}))
            }
        };
        for field in &self.fields {
            field.update(cx, |input, cx| input.set_text("", cx));
        }
        self.busy = true;
        self.message = None;
        self.set_disabled(true, cx);
        let view = cx.weak_entity();
        dashboard::request(method, path, Some(body), move |result, cx| {
            let _ = view.update(cx, |this, cx| {
                this.busy = false;
                this.set_disabled(false, cx);
                let result = result.and_then(|response| match mode {
                    Mode::Edit => {
                        let user = crate::cloud::parse_user(response.get("user")).ok_or("Could not read the updated profile.")?;
                        this.name.update(cx, |input, cx| input.set_text(user.name.clone().unwrap_or_default(), cx));
                        this.email.update(cx, |input, cx| input.set_text(user.email.clone(), cx));
                        ACCOUNT.with_borrow_mut(|account| {
                            if let Some(WebsiteAccount::SignedIn { user: current, .. }) = account {
                                *current = user;
                            }
                        });
                        dashboard::updated(cx);
                        Ok("Profile saved.")
                    }
                    Mode::Password => Ok("Password changed."),
                    Mode::Delete => {
                        if let Some(window) = web_sys::window() {
                            let _ = window.location().replace("/");
                        }
                        Ok("Account deleted.")
                    }
                });
                if result.is_ok() {
                    this.panel = None;
                    this.fields.clear();
                }
                this.message = Some(result);
                cx.notify();
            });
        });
        cx.notify();
    }

    fn set_disabled(&self, disabled: bool, cx: &mut Context<Self>) {
        for input in [&self.name, &self.email].into_iter().chain(&self.fields) {
            input.update(cx, |input, cx| input.set_disabled(disabled, cx));
        }
    }
}

impl Render for Profile {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let dirty = ACCOUNT.with_borrow(|account| match account {
            Some(WebsiteAccount::SignedIn { user, .. }) => {
                self.name.read(cx).text().trim() != user.name.as_deref().unwrap_or_default() || self.email.read(cx).text().trim() != user.email
            }
            _ => false,
        });
        let toggle = |id, label, mode| {
            Button::new(id, if self.panel == Some(mode) { "Cancel" } else { label })
                .variant(ButtonVariant::Ghost)
                .disabled(self.busy)
                .on_click(cx.listener(move |this, _, window, cx| this.toggle(mode, window, cx)))
        };
        let mut body = div().flex().flex_col().gap(metrics::space_lg()).child(
            div()
                .flex()
                .flex_col()
                .gap(metrics::space_lg())
                .rounded(metrics::radius_lg())
                .bg(cx.theme().colors.raised)
                .p(metrics::space_xl())
                .child(widgets::field("Full name", self.name.clone(), None, cx))
                .child(widgets::field("Email", self.email.clone(), None, cx))
                .child(
                    div()
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .justify_between()
                        .gap(metrics::space_md())
                        .child(
                            div().flex().flex_wrap().gap(metrics::space_md()).child(toggle("password-form", "Change password", Mode::Password)).child(toggle(
                                "delete-form",
                                "Delete account…",
                                Mode::Delete,
                            )),
                        )
                        .child(
                            Button::new("save-profile", "Save changes")
                                .variant(ButtonVariant::Accent)
                                .disabled(self.busy || self.panel.is_some() || !dirty)
                                .on_click(cx.listener(|this, _, _, cx| this.submit(Mode::Edit, cx))),
                        ),
                ),
        );
        let mut section = div().flex().flex_col().gap(metrics::space_lg());
        if let Some(mode) = self.panel {
            let deleting = mode == Mode::Delete;
            if deleting {
                section = section.child(widgets::error_text("Deleting your account permanently removes your data. This cannot be undone.", cx));
            }
            let labels: &[&str] =
                if deleting { &["Password", "Type DELETE to confirm"] } else { &["Current password", "New password", "Confirm new password"] };
            for (field, label) in self.fields.iter().zip(labels) {
                section = section.child(widgets::field(*label, field.clone(), (*label == "New password").then(|| "Use at least 8 characters.".into()), cx));
            }
            section = section.child(
                div().flex().justify_end().child(
                    Button::new("profile-confirm", if deleting { "Permanently delete account" } else { "Update password" })
                        .tone(if deleting { ButtonTone::Danger } else { ButtonTone::Accent })
                        .disabled(self.busy)
                        .on_click(cx.listener(move |this, _, _, cx| this.submit(mode, cx))),
                ),
            );
        }
        body = body.children(ui::disclosure("account-security", self.panel.is_some(), section, window, cx));
        if self.busy {
            body = body.child(div().text_size(typography::text_sm()).child("Saving…"));
        }
        if let Some(message) = &self.message {
            body = match message {
                Ok(text) => body.child(div().text_size(typography::text_sm()).text_color(cx.theme().colors.success).child(*text)),
                Err(text) => body.child(widgets::error_text(text.clone(), cx)),
            };
        }
        body
    }
}
