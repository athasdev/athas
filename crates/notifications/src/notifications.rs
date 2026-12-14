//! Notifications (`features/notifications`): what the app reports — a save that failed, an agent
//! that finished — kept in a short history, and shown as a toast when it arrives.

use std::rc::Rc;

#[cfg(target_os = "macos")]
mod native;

use ui::scale::px;
use gpui::{AnyElement, App, Global, SharedString, Window, div, prelude::*};
use theme::ActiveTheme;
use ui::{Button, ButtonSize, ButtonVariant, Icon, IconName, IconSize, typography};
use workspace::now_ms;

/// The history keeps this many of each category, newest first, so a busy source (GitHub's
/// inbox) cannot push the others out.
const MAX_NOTIFICATIONS: usize = 20;
/// How long a toast stays before it fades.
pub const TOAST_MS: u64 = 4000;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NotificationKind {
    Success,
    Warning,
    Error,
    Info,
}

/// Who a notification comes from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NotificationCategory {
    Athas,
    Agent,
    GitHub,
}

/// A button on a toast (`showToast({ action })`).
#[derive(Clone)]
pub struct NotificationAction {
    pub label: SharedString,
    pub handler: Rc<dyn Fn(&mut Window, &mut App)>,
}

impl NotificationAction {
    pub fn new(label: impl Into<SharedString>, handler: impl Fn(&mut Window, &mut App) + 'static) -> Self {
        Self { label: label.into(), handler: Rc::new(handler) }
    }
}

impl std::fmt::Debug for NotificationAction {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("NotificationAction").field("label", &self.label).finish()
    }
}

#[derive(Clone)]
pub struct Notification {
    pub id: SharedString,
    pub message: SharedString,
    pub description: Option<SharedString>,
    pub kind: NotificationKind,
    pub category: NotificationCategory,
    pub created_at: u64,
    pub read: bool,
    pub action: Option<NotificationAction>,
    /// A quieter second button beside `action`, such as Cancel or another way to fix it.
    pub secondary_action: Option<NotificationAction>,
    pub tertiary_action: Option<NotificationAction>,
    /// Stays until closed (`duration: 0`) instead of fading.
    pub sticky: bool,
    /// Runs when the user closes the toast.
    pub on_dismiss: Option<Rc<dyn Fn(&mut App)>>,
}

impl std::fmt::Debug for Notification {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Notification")
            .field("id", &self.id)
            .field("message", &self.message)
            .field("kind", &self.kind)
            .field("action", &self.action)
            .field("sticky", &self.sticky)
            .finish()
    }
}

/// What a toast offers beyond its message.
#[derive(Default)]
pub struct ToastOptions {
    pub action: Option<NotificationAction>,
    pub secondary_action: Option<NotificationAction>,
    pub tertiary_action: Option<NotificationAction>,
    pub sticky: bool,
    pub on_dismiss: Option<Rc<dyn Fn(&mut App)>>,
}

#[derive(Default)]
pub struct Notifications {
    items: Vec<Notification>,
    /// Ids of notifications shown as toasts right now.
    toasts: Vec<SharedString>,
    /// Toasts that report what the user just did ("Link copied") and are not kept: they show and
    /// fade, and never reach the Inbox or its unread count.
    passing: Vec<Notification>,
    next_id: u64,
    /// Sources still fetching their first list, such as the GitHub inbox: the Inbox shows them
    /// loading instead of empty.
    loading: Vec<NotificationCategory>,
}

impl Global for Notifications {}

/// Whether the pointer is over the toasts: the stack spreads out to show every toast, as
/// Sonner's does, and folds back behind the newest when it leaves.
#[derive(Default)]
pub struct ToastStackHover(pub bool);

impl Global for ToastStackHover {}

impl Notifications {
    pub fn items(&self) -> &[Notification] {
        &self.items
    }

    pub fn unread(&self) -> usize {
        self.items.iter().filter(|item| !item.read).count()
    }

    pub fn toasts(&self) -> impl Iterator<Item = &Notification> {
        self.toasts.iter().filter_map(|id| self.items.iter().chain(&self.passing).find(|item| item.id == *id))
    }

    pub fn has_toast(&self, id: &str) -> bool {
        self.toasts.iter().any(|toast| toast.as_ref() == id)
    }

    /// Whether `category` (any, for `None`) is still fetching its first list.
    pub fn is_loading(&self, category: Option<NotificationCategory>) -> bool {
        self.loading.iter().any(|loading| category.is_none_or(|category| category == *loading))
    }

    pub fn get(&self, id: &str) -> Option<&Notification> {
        self.items.iter().chain(&self.passing).find(|item| item.id.as_ref() == id)
    }
}

/// Whether a notification belongs in the Inbox, not only in a toast. The Inbox keeps what the
/// user may need to come back to: failures, warnings that explain themselves, anything with a
/// button or that stays, and what agents report. Plain confirmations of the user's own action
/// ("Link copied", "Settings exported") and plain hints ("Open a local file first.") only toast.
fn keeps_history(kind: NotificationKind, category: NotificationCategory, description: &Option<SharedString>, options: &ToastOptions) -> bool {
    options.action.is_some()
        || options.secondary_action.is_some()
        || options.tertiary_action.is_some()
        || options.sticky
        || category == NotificationCategory::Agent
        || kind == NotificationKind::Error
        || (kind == NotificationKind::Warning && description.is_some())
}

/// Shows a notification as a toast and, when it is worth coming back to, keeps it in the
/// history. A notification with the id of an earlier one replaces it, as a progress message
/// that later succeeds does.
pub fn notify(
    cx: &mut App,
    kind: NotificationKind,
    category: NotificationCategory,
    message: impl Into<SharedString>,
    description: Option<SharedString>,
    id: Option<SharedString>,
) -> SharedString {
    notify_with(cx, kind, category, message, description, id, ToastOptions::default())
}

/// [`notify`] with a button, or a toast that stays until it is closed.
pub fn notify_with(
    cx: &mut App,
    kind: NotificationKind,
    category: NotificationCategory,
    message: impl Into<SharedString>,
    description: Option<SharedString>,
    id: Option<SharedString>,
    options: ToastOptions,
) -> SharedString {
    let store = cx.default_global::<Notifications>();
    let id = id.unwrap_or_else(|| {
        store.next_id += 1;
        format!("notification-{}", store.next_id).into()
    });
    let kept = keeps_history(kind, category, &description, &options);
    store.items.retain(|item| item.id != id);
    store.passing.retain(|item| item.id != id);
    let notification = Notification {
        id: id.clone(),
        message: message.into(),
        description,
        kind,
        category,
        created_at: now_ms(),
        // A passing toast is seen as it shows; it has nothing to read later.
        read: !kept,
        action: options.action,
        secondary_action: options.secondary_action,
        tertiary_action: options.tertiary_action,
        sticky: options.sticky,
        on_dismiss: options.on_dismiss,
    };
    if kept {
        insert_newest(&mut store.items, notification);
    } else {
        store.passing.push(notification);
    }
    store.toasts.retain(|toast| *toast != id);
    store.toasts.push(id.clone());
    if store.toasts.len() > 3 {
        store.toasts.remove(0);
    }
    let shown = store.toasts.clone();
    store.passing.retain(|item| shown.contains(&item.id));
    id
}

/// Keeps a notification in the history without a toast, such as an item of a GitHub inbox.
/// One with the id of an earlier one replaces it where it is.
pub fn record(
    cx: &mut App,
    kind: NotificationKind,
    category: NotificationCategory,
    message: impl Into<SharedString>,
    description: Option<SharedString>,
    id: SharedString,
    action: Option<NotificationAction>,
) {
    let store = cx.default_global::<Notifications>();
    let notification = Notification {
        id: id.clone(),
        message: message.into(),
        description,
        kind,
        category,
        created_at: now_ms(),
        read: false,
        action,
        secondary_action: None,
        tertiary_action: None,
        sticky: false,
        on_dismiss: None,
    };
    match store.items.iter_mut().find(|item| item.id == id) {
        Some(existing) => *existing = Notification { read: existing.read, created_at: existing.created_at, ..notification },
        None => insert_newest(&mut store.items, notification),
    }
}

fn insert_newest(items: &mut Vec<Notification>, notification: Notification) {
    let category = notification.category;
    items.insert(0, notification);
    let mut kept = 0;
    items.retain(|item| {
        if item.category != category {
            return true;
        }
        kept += 1;
        kept <= MAX_NOTIFICATIONS
    });
}

pub fn info(cx: &mut App, message: impl Into<SharedString>) -> SharedString {
    notify(cx, NotificationKind::Info, NotificationCategory::Athas, message, None, None)
}

pub fn error(cx: &mut App, message: impl Into<SharedString>, description: Option<SharedString>) -> SharedString {
    notify(cx, NotificationKind::Error, NotificationCategory::Athas, message, description, None)
}

pub fn remove(cx: &mut App, id: &SharedString) {
    dismiss_toast(cx, id);
    cx.default_global::<Notifications>().items.retain(|item| item.id != *id);
}

pub fn dismiss_toast(cx: &mut App, id: &SharedString) {
    let store = cx.default_global::<Notifications>();
    store.toasts.retain(|toast| toast != id);
    store.passing.retain(|item| item.id != *id);
}

/// The user closed the toast: puts it away and tells whoever asked (`toast:dismissed`).
pub fn close_toast(cx: &mut App, id: &SharedString) {
    let on_dismiss = cx.default_global::<Notifications>().get(id).and_then(|item| item.on_dismiss.clone());
    dismiss_toast(cx, id);
    if let Some(on_dismiss) = on_dismiss {
        on_dismiss(cx);
    }
}

/// Marks `category` as fetching its first list, or done.
pub fn set_loading(cx: &mut App, category: NotificationCategory, loading: bool) {
    if cx.try_global::<Notifications>().is_some_and(|store| store.loading.contains(&category) == loading) {
        return;
    }
    let store = cx.default_global::<Notifications>();
    store.loading.retain(|item| *item != category);
    if loading {
        store.loading.push(category);
    }
}

pub fn mark_read(cx: &mut App, id: &SharedString) {
    if !cx.try_global::<Notifications>().and_then(|store| store.items.iter().find(|item| item.id == *id)).is_some_and(|item| !item.read) {
        return;
    }
    if let Some(item) = cx.default_global::<Notifications>().items.iter_mut().find(|item| item.id == *id) {
        item.read = true;
    }
}

pub fn mark_all_read(cx: &mut App) {
    for item in &mut cx.default_global::<Notifications>().items {
        item.read = true;
    }
}

pub fn clear(cx: &mut App) {
    let store = cx.default_global::<Notifications>();
    store.items.clear();
    store.passing.clear();
    store.toasts.clear();
}

/// Minutes after midnight of `HH:MM`.
fn minutes_of(time: &str) -> Option<u32> {
    settings::is_time_of_day(time).then(|| {
        let (hours, minutes) = time.split_once(':').unwrap_or_default();
        hours.parse::<u32>().unwrap_or(0) * 60 + minutes.parse::<u32>().unwrap_or(0)
    })
}

/// Whether `now` (minutes after midnight) falls in quiet hours from `start` to `end`: start
/// included, end excluded, crossing midnight when the end is earlier; equal times mean none.
pub fn is_within_quiet_hours(now: u32, start: &str, end: &str) -> bool {
    let (Some(start), Some(end)) = (minutes_of(start), minutes_of(end)) else { return false };
    if start == end {
        false
    } else if start < end {
        now >= start && now < end
    } else {
        now >= start || now < end
    }
}

/// The user's limits on OS notifications (`os-notification-policy.ts`): none during quiet hours,
/// and none while an Athas window has focus when they asked for background-only ones.
pub fn can_send_os_notification(cx: &App) -> bool {
    let Some(settings) = cx.try_global::<settings::SettingsStore>().map(|_| settings::get(cx)) else { return false };
    if settings.notification_quiet_hours {
        use chrono::Timelike as _;
        let now = chrono::Local::now();
        if is_within_quiet_hours(now.hour() * 60 + now.minute(), &settings.notification_quiet_hours_start, &settings.notification_quiet_hours_end) {
            return false;
        }
    }
    !(settings.notifications_only_in_background && cx.active_window().is_some())
}

/// Shows a notification from the OS when the policy allows it. Returns whether one was sent.
pub fn send_os_notification(cx: &App, title: &str, body: &str) -> bool {
    if !can_send_os_notification(cx) {
        return false;
    }
    os_notify(title, body)
}

/// [`send_os_notification`] with a second line under the title (macOS only) and the system
/// notification sound when `sound` is set (macOS; other systems play their own).
pub fn send_os_notification_with(cx: &App, title: &str, subtitle: Option<&str>, body: &str, sound: bool) -> bool {
    if !can_send_os_notification(cx) {
        return false;
    }
    os_notify_with_sound(title, subtitle, body, sound)
}

#[cfg(target_os = "macos")]
fn os_notify(title: &str, body: &str) -> bool {
    os_notify_with_sound(title, None, body, false)
}

#[cfg(target_os = "macos")]
fn os_notify_with_sound(title: &str, subtitle: Option<&str>, body: &str, sound: bool) -> bool {
    // In the app bundle the banner is Athas's own, so clicking it brings Athas forward as the
    // original's (Tauri's notification plugin) does; a bare binary falls back to `osascript`.
    if native::bundled() {
        native::send(title, subtitle, body, sound);
        return true;
    }
    let quote = |text: &str| text.replace('\\', "\\\\").replace('"', "\\\"");
    let mut script = format!("display notification \"{}\" with title \"{}\"", quote(body), quote(title));
    if let Some(subtitle) = subtitle.filter(|subtitle| !subtitle.is_empty()) {
        script.push_str(&format!(" subtitle \"{}\"", quote(subtitle)));
    }
    if sound {
        script.push_str(" sound name \"Glass\"");
    }
    std::process::Command::new("osascript").arg("-e").arg(script).spawn().is_ok()
}

#[cfg(not(target_os = "macos"))]
fn os_notify_with_sound(title: &str, _subtitle: Option<&str>, body: &str, _sound: bool) -> bool {
    os_notify(title, body)
}

#[cfg(all(unix, not(target_os = "macos"), not(target_family = "wasm")))]
fn os_notify(title: &str, body: &str) -> bool {
    std::process::Command::new("notify-send").args(["--app-name=Athas", title, body]).spawn().is_ok()
}

/// A toast through the WinRT notification API in PowerShell, under PowerShell's own app id (an
/// unregistered one shows nothing).
#[cfg(any(windows, test))]
fn windows_toast_script(title: &str, body: &str) -> String {
    let quote = |text: &str| {
        let escaped = text.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;");
        escaped.replace('\'', "''")
    };
    format!(
        "[Windows.UI.Notifications.ToastNotificationManager, Windows.UI.Notifications, ContentType = WindowsRuntime] > $null; \
         [Windows.Data.Xml.Dom.XmlDocument, Windows.Data.Xml.Dom.XmlDocument, ContentType = WindowsRuntime] > $null; \
         $xml = New-Object Windows.Data.Xml.Dom.XmlDocument; \
         $xml.LoadXml('<toast><visual><binding template=\"ToastGeneric\"><text>{}</text><text>{}</text></binding></visual></toast>'); \
         $toast = New-Object Windows.UI.Notifications.ToastNotification $xml; \
         [Windows.UI.Notifications.ToastNotificationManager]::CreateToastNotifier('{{1AC14E77-02E7-4E5D-B744-2EB1AE5198B7}}\\WindowsPowerShell\\v1.0\\powershell.exe').Show($toast)",
        quote(title),
        quote(body)
    )
}

#[cfg(windows)]
fn os_notify(title: &str, body: &str) -> bool {
    use std::os::windows::process::CommandExt as _;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    std::process::Command::new("powershell.exe")
        .args(["-NoProfile", "-NonInteractive", "-ExecutionPolicy", "Bypass", "-Command", &windows_toast_script(title, body)])
        .creation_flags(CREATE_NO_WINDOW)
        .spawn()
        .is_ok()
}

#[cfg(target_family = "wasm")]
fn os_notify(_: &str, _: &str) -> bool {
    false
}

/// One toast: the kind's mark, the message, its detail and a close button.
pub fn render_toast(notification: &Notification, on_close: impl Fn(&mut Window, &mut App) + 'static, cx: &App) -> AnyElement {
    let theme = cx.theme();
    let colors = &theme.colors;
    let close = Rc::new(on_close);
    // `ui/sonner.tsx`: 18px icons in the text colour (errors take the warning glyph), 356px cards
    // with 16px padding and a 12px radius, normal-weight 20px lines, and a close button that
    // appears on hover in the corner.
    let icon = match notification.kind {
        NotificationKind::Success => IconName::CheckCircle,
        NotificationKind::Info => IconName::Info,
        NotificationKind::Warning | NotificationKind::Error => IconName::Warning,
    };
    let group = SharedString::from(format!("toast-{}", notification.id));
    div()
        .id(gpui::ElementId::Name(notification.id.clone()))
        .group(group.clone())
        .relative()
        .flex()
        .items_start()
        .gap(px(6.))
        .w(px(356.))
        .p(px(16.))
        .rounded(ui::metrics::radius_xl())
        .bg(colors.overlay)
        .shadow(theme.shadows.popover.clone())
        .font_family(typography::ui_font())
        .child(div().flex_none().pt(px(1.)).child(Icon::new(icon).size(IconSize::Custom(px(18.))).color(colors.foreground)))
        .child(
            div()
                .flex()
                .flex_col()
                .flex_1()
                .min_w_0()
                .pr(px(32.))
                .text_size(typography::text_sm())
                .line_height(px(20.))
                .child(div().text_color(colors.foreground).child(notification.message.clone()))
                .children(notification.description.clone().map(|description| div().text_color(colors.muted_foreground).child(description)))
                .when(notification.action.is_some() || notification.secondary_action.is_some() || notification.tertiary_action.is_some(), |this| {
                    // The fix first and filled, a second way out quieter beside it.
                    let button = |id: &'static str, action: &NotificationAction, variant: ButtonVariant| {
                        let handler = action.handler.clone();
                        Button::new(id, action.label.clone()).variant(variant).size(ButtonSize::Small).on_click(move |_, window, cx| handler(window, cx))
                    };
                    this.child(
                        div()
                            .flex()
                            .flex_wrap()
                            .gap(px(6.))
                            .pt(px(8.))
                            .children(notification.action.as_ref().map(|action| button("toast-action", action, ButtonVariant::Accent)))
                            .children(notification.secondary_action.as_ref().map(|action| button("toast-secondary-action", action, ButtonVariant::Outline)))
                            .children(notification.tertiary_action.as_ref().map(|action| button("toast-tertiary-action", action, ButtonVariant::Ghost))),
                    )
                }),
        )
        .child(
            div()
                .id("toast-close")
                .absolute()
                .top(px(8.))
                .right(px(8.))
                .flex()
                .items_center()
                .justify_center()
                .size(px(18.))
                .rounded(ui::metrics::radius_md())
                .invisible()
                .group_hover(group, |style| style.visible())
                .hover(|style| style.bg(colors.accent))
                .child(Icon::new(IconName::X).size(IconSize::Small).color(colors.subtle_foreground))
                .on_click(move |_, window, cx| close(window, cx)),
        )
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn windows_toasts_escape_their_text() {
        let script = windows_toast_script("Ada's <build>", "done & \"green\"");
        assert!(script.contains("<text>Ada''s &lt;build&gt;</text><text>done &amp; &quot;green&quot;</text>"));
        assert!(script.contains("{1AC14E77-02E7-4E5D-B744-2EB1AE5198B7}\\WindowsPowerShell\\v1.0\\powershell.exe"));
        assert!(!script.contains('\n'));
    }

    #[test]
    fn quiet_hours_cross_midnight() {
        let at = |h: u32, m: u32| h * 60 + m;
        assert!(is_within_quiet_hours(at(23, 0), "22:00", "08:00"));
        assert!(is_within_quiet_hours(at(7, 59), "22:00", "08:00"));
        assert!(!is_within_quiet_hours(at(8, 0), "22:00", "08:00"));
        assert!(is_within_quiet_hours(at(12, 30), "12:00", "13:00"));
        assert!(!is_within_quiet_hours(at(13, 0), "12:00", "13:00"));
        assert!(!is_within_quiet_hours(at(12, 0), "12:00", "12:00"));
        assert!(!is_within_quiet_hours(at(12, 0), "noon", "13:00"));
    }

    #[gpui::test]
    fn the_policy_follows_the_settings(cx: &mut gpui::TestAppContext) {
        cx.update(|cx| {
            assert!(!can_send_os_notification(cx), "no settings, no OS notifications");
            settings::init(cx, settings::Settings::default(), None);
            assert!(can_send_os_notification(cx));
            settings::update(cx, |settings| {
                settings.notification_quiet_hours = true;
                settings.notification_quiet_hours_start = "00:00".into();
                settings.notification_quiet_hours_end = "23:59".into();
            });
            use chrono::Timelike as _;
            let now = chrono::Local::now();
            assert_eq!(can_send_os_notification(cx), now.hour() == 23 && now.minute() == 59);
        });
    }

    #[gpui::test]
    fn a_notification_stays_unread_until_it_is_read(cx: &mut gpui::TestAppContext) {
        let first = cx.update(|cx| error(cx, "before", None));
        cx.update(|cx| error(cx, "after", None));
        cx.run_until_parked();
        cx.update(|cx| {
            assert_eq!(cx.global::<Notifications>().unread(), 2);
            mark_read(cx, &first);
            let store = cx.global::<Notifications>();
            assert_eq!(store.unread(), 1);
            assert!(store.get(&first).is_some_and(|item| item.read));
            mark_all_read(cx);
            assert_eq!(cx.global::<Notifications>().unread(), 0);
        });
    }

    #[gpui::test]
    fn notify_keeps_a_short_history_per_category(cx: &mut gpui::TestAppContext) {
        cx.update(|cx| {
            notify(cx, NotificationKind::Error, NotificationCategory::Agent, "agent", None, None);
            for index in 0..25 {
                error(cx, format!("message {index}"), None);
                record(cx, NotificationKind::Info, NotificationCategory::GitHub, format!("pr {index}"), None, format!("gh-{index}").into(), None);
            }
            let store = cx.global::<Notifications>();
            let count = |category| store.items().iter().filter(|item| item.category == category).count();
            assert_eq!(count(NotificationCategory::Athas), MAX_NOTIFICATIONS);
            assert_eq!(count(NotificationCategory::GitHub), MAX_NOTIFICATIONS);
            assert_eq!(count(NotificationCategory::Agent), 1, "a busy source does not push the others out");
            assert_eq!(store.items()[0].message.as_ref(), "pr 24");
            assert_eq!(store.toasts().count(), 3);
        });
    }

    #[gpui::test]
    fn confirmations_only_toast(cx: &mut gpui::TestAppContext) {
        cx.update(|cx| {
            info(cx, "Link copied");
            notify(cx, NotificationKind::Success, NotificationCategory::Athas, "Settings exported", None, None);
            notify(cx, NotificationKind::Warning, NotificationCategory::Athas, "Open a local file first.", None, None);
            let store = cx.global::<Notifications>();
            assert!(store.items().is_empty(), "confirmations and plain hints are not kept");
            assert_eq!(store.unread(), 0);
            assert_eq!(store.toasts().count(), 3, "but they still show");

            error(cx, "Save failed", None);
            notify(cx, NotificationKind::Warning, NotificationCategory::Athas, "keymap.json: 1 entry skipped", Some("bad key".into()), None);
            notify_with(
                cx,
                NotificationKind::Success,
                NotificationCategory::Athas,
                "Update ready",
                None,
                None,
                ToastOptions { action: Some(NotificationAction::new("Restart", |_, _| {})), ..Default::default() },
            );
            assert_eq!(cx.global::<Notifications>().items().len(), 3, "failures, explained warnings and actionable ones are kept");
            assert_eq!(cx.global::<Notifications>().passing.len(), 0, "passing toasts leave with the stack's oldest");
        });
    }
}
