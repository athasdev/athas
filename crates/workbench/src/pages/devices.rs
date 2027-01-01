//! The Devices page: your machines, and every session each of them syncs.
//!
//! It was a section the session list unfolded, five sessions a machine, then a column beside the
//! sidebar; it is a page now, with a search over machines and sessions alike.

#![cfg_attr(target_family = "wasm", allow(dead_code))]

use gpui::{AnyElement, App, Context, Entity, FocusHandle, Focusable, IntoElement, ParentElement, ScrollHandle, SharedString, Styled, Subscription, WeakEntity, Window, div};
use theme::ActiveTheme;
use ui::scale::px;
use ui::{Button, ButtonSize, ButtonVariant, EmptyState, Icon, IconName, IconSize, SidebarListItem, TextInput, metrics, typography};

use crate::Workbench;

pub(crate) struct DevicesPage {
    workbench: WeakEntity<Workbench>,
    search: Entity<TextInput>,
    focus: FocusHandle,
    scroll: ScrollHandle,
    _subscriptions: Vec<Subscription>,
}

impl Focusable for DevicesPage {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl DevicesPage {
    pub(crate) fn new(workbench: &Entity<Workbench>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let scroll = ScrollHandle::new();
        let (search, searching) = super::search_input("Search devices and sessions", scroll.clone(), window, cx);
        Self { workbench: workbench.downgrade(), search, focus: cx.focus_handle(), scroll, _subscriptions: vec![searching, cx.observe(workbench, |_, _, cx| cx.notify())] }
    }

    fn open_sharing_settings(&self, window: &mut Window, cx: &mut App) {
        self.workbench.update(cx, |this, cx| this.open_settings_page(Some("account"), window, cx)).ok();
    }
}

#[cfg(not(target_family = "wasm"))]
impl gpui::Render for DevicesPage {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        use collaboration::device_list;

        let Some(workbench) = self.workbench.upgrade() else { return div().into_any_element() };
        let colors = cx.theme().colors.clone();
        let now = workspace::now_ms() as i64;
        let sync_on = device_list::sync_on(cx);
        let settings = Button::icon("devices-sharing-settings", IconName::Settings)
            .variant(ButtonVariant::Ghost)
            .size(ButtonSize::Small)
            .tooltip("Sharing settings")
            .on_click(cx.listener(|this, _, window, cx| this.open_sharing_settings(window, cx)))
            .into_any_element();

        // Signed out there is no account to have machines: the page says so and opens the page
        // that signs in, rather than a list that is empty for a reason it does not give.
        if !account::AccountStore::global(cx).is_some_and(|store| store.read(cx).is_signed_in()) {
            let empty = EmptyState::new("Not signed in").icon(IconName::Laptop).message("Sign in to Athas to see your machines and the sessions they sync.").action(
                Button::new("devices-sign-in", "Sign in").size(ButtonSize::Small).on_click(cx.listener(|this, _, window, cx| this.open_sharing_settings(window, cx))),
            );
            let toolbar = super::toolbar(super::title("Devices", None, cx), None, vec![settings]);
            return super::shell(&self.focus, "devices-page", toolbar, None, super::list("devices-page-list", Vec::new(), empty, &self.scroll), cx);
        }

        let query = super::query(&self.search, cx).to_lowercase();
        let found = |text: &str| query.is_empty() || text.to_lowercase().contains(&query);
        let mut devices = device_list::devices(cx).to_vec();
        if !devices.iter().any(|device| device.here) {
            devices.push(device_list::this_device(now));
        }
        let elsewhere = devices.iter().filter(|device| !device.here).count();
        let renaming = workbench.read(cx).device_rename.as_ref().map(|(key, input, ..)| (key.clone(), input.clone()));
        let mut rows: Vec<AnyElement> = Vec::new();
        for device in &devices {
            // A machine whose name matches shows all its sessions; otherwise only the sessions
            // that match, under it.
            let device_found = found(&device.name) || found(device.platform.label());
            let sessions: Vec<_> = device.sessions.iter().filter(|session| device_found || found(&session.title)).collect();
            if !device_found && sessions.is_empty() {
                continue;
            }
            let presence = device_list::presence_of(device, now);
            let dot = match presence {
                device_list::Presence::Active => colors.success,
                device_list::Presence::Idle => colors.warning,
                device_list::Presence::Away => colors.subtle_foreground,
            };
            let synced = Some(device.last_seen).filter(|at| *at > 0).map(|at| workspace::relative_time(at as u64, now as u64));
            let detail = match (device.here, synced) {
                (false, Some(synced)) => format!("{} · {synced}", device.platform.label()),
                _ => device.platform.label().to_string(),
            };
            rows.push(super::heading(if device.here { "This device" } else { presence.label() }, rows.is_empty(), cx));
            // Rename turns the row into a field here too, where the menu that starts it is.
            match renaming.as_ref().filter(|(key, _)| *key == device.key) {
                Some((_, input)) => rows.push(
                    div()
                        .flex()
                        .w_full()
                        .items_center()
                        .gap(metrics::chrome_gap())
                        .min_h(metrics::list_row())
                        .px(metrics::space())
                        .py(metrics::space_xs())
                        .rounded(metrics::radius_md())
                        .bg(colors.selected)
                        .child(Icon::new(device.platform.icon()).size(IconSize::XSmall).color(colors.subtle_foreground))
                        .child(div().flex_1().min_w_0().py(metrics::space_sm()).border_b_1().border_color(colors.primary).child(input.clone()))
                        .into_any_element(),
                ),
                None => {
                    let (menu_key, menu_name) = (device.key.clone(), device.name.clone());
                    let workbench = self.workbench.clone();
                    rows.push(
                        SidebarListItem::new(SharedString::from(format!("devices-page-{}", device.id)), device.name.clone())
                            .in_content()
                            .leading(Icon::new(device.platform.icon()).size(IconSize::XSmall).color(colors.muted_foreground))
                            .detail(detail)
                            .indicator(Some(div().flex_none().size(px(6.)).rounded_full().bg(dot)))
                            .trailing(format!("{} session{}", device.sessions.len(), if device.sessions.len() == 1 { "" } else { "s" }))
                            // The same menu the sidebar's row opens: a machine is named in one way
                            // wherever it is listed.
                            .on_secondary_mouse_down(move |event, window, cx| {
                                cx.stop_propagation();
                                let (key, name, position) = (menu_key.clone(), menu_name.clone(), event.position);
                                workbench
                                    .update(cx, |this, cx| {
                                        let entries = this.device_menu_entries(&key, &name, cx);
                                        this.show_menu("device-context", entries, position, gpui::Anchor::TopLeft, window, cx);
                                    })
                                    .ok();
                            })
                            .into_any_element(),
                    );
                }
            }
            if device.sessions.is_empty() {
                rows.push(
                    div()
                        .pl(metrics::space_lg())
                        .child(ui::quiet_note(if sync_on { "No sessions synced yet" } else { "Session sync is off" }, cx).px(metrics::space()).py(metrics::space_xs()))
                        .into_any_element(),
                );
                continue;
            }
            let here = device.here;
            rows.extend(sessions.into_iter().map(|session| {
                let age = Some(session.updated_at).filter(|at| *at > 0).map(|at| workspace::relative_time(at as u64, now as u64));
                let label = if session.title.trim().is_empty() { "Untitled session".to_string() } else { session.title.clone() };
                let (share_id, title, source) = (session.share_id.clone(), session.title.clone(), session.source_id.clone());
                let workbench = self.workbench.clone();
                div()
                    .pl(metrics::space_lg())
                    .child(
                        SidebarListItem::new(SharedString::from(format!("devices-page-session-{}", session.share_id)), label)
                            .in_content()
                            .leading(Icon::new(IconName::ChatBubbleText).size(IconSize::XSmall).color(colors.subtle_foreground))
                            .trailing(div().text_size(typography::text_caption()).text_color(colors.subtle_foreground).children(age))
                            .on_click(move |_, window, cx| {
                                let (share_id, title, source) = (share_id.clone(), title.clone(), source.clone());
                                workbench
                                    .update(cx, |this, cx| match (here, source) {
                                        (true, Some(id)) => this.open_session(workspace::SessionId(id), window, cx),
                                        (true, None) => {}
                                        (false, _) => this.update_state(cx, |state| state.open_resource(collaboration::DEVICE_SESSION_KIND, &share_id, &title)),
                                    })
                                    .ok();
                            }),
                    )
                    .into_any_element()
            }));
        }
        // Sync off, the list is only ever this machine: the row that turns it on sits under it.
        if !sync_on && query.is_empty() {
            rows.push(
                SidebarListItem::new("devices-sync-off", "Turn on session sync")
                    .in_content()
                    .leading(Icon::new(IconName::CloudSlash).size(IconSize::XSmall).color(colors.subtle_foreground))
                    .on_click(cx.listener(|this, _, window, cx| this.open_sharing_settings(window, cx)))
                    .into_any_element(),
            );
        }
        let empty = match query.is_empty() {
            true => EmptyState::new("No devices yet").icon(IconName::Laptop).message("Sign in to Athas on another machine with session sync on, and its sessions show up here."),
            false => EmptyState::new("No matching devices or sessions").icon(IconName::Search).message("Try another search."),
        };
        let detail = match elsewhere {
            0 => "Only this one".to_string(),
            1 => "1 other".to_string(),
            count => format!("{count} others"),
        };
        let toolbar = super::toolbar(super::title("Devices", Some(detail), cx), Some(&self.search), vec![settings]);
        super::shell(&self.focus, "devices-page", toolbar, None, super::list("devices-page-list", rows, empty, &self.scroll), cx)
    }
}
