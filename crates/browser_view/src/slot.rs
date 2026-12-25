//! The element a native page sits over. It measures where it lands each frame and makes the page.
//! A page GPUI composites (macOS) is painted as the slot's child, and workbench UI painted after
//! it covers it. Any other page is a window of its own over the slot: the slot finds the floating
//! workbench UI over it, and moves, cuts or hides the page to match.

use gpui::{
    AnyElement, App, Bounds, Element, ElementId, GlobalElementId, InspectorElementId, IntoElement as _, LayoutId, Pixels, Position, Style,
    Window,
};

use crate::{
    frame,
    host::{CreateOptions, HostRef, NativeEvent},
    layout::{self, Occlusion, Plan, PlanInput, Rect},
    native::{self, NativeWebView},
};

pub struct WebviewSlot {
    host: HostRef,
    corner_radius: f64,
}

/// Fills its (positioned) parent with the native page of `host`.
pub fn webview_slot(host: HostRef, corner_radius: f64) -> WebviewSlot {
    WebviewSlot { host, corner_radius }
}

fn rect(bounds: Bounds<Pixels>) -> Rect {
    Rect::new(f64::from(bounds.origin.x), f64::from(bounds.origin.y), f64::from(bounds.size.width), f64::from(bounds.size.height))
}

/// Whether a tab is being dragged over the visible part of the slot, where the pane shows its drop
/// zones and the page steps aside.
fn dragging_over(geometry: Option<Rect>, window: &Window, cx: &App) -> bool {
    let Some(geometry) = geometry else { return false };
    if !cx.has_active_drag() {
        return false;
    }
    let mouse = window.mouse_position();
    let (x, y) = (f64::from(mouse.x), f64::from(mouse.y));
    x >= geometry.x && x <= geometry.x + geometry.width && y >= geometry.y && y <= geometry.y + geometry.height
}

impl Element for WebviewSlot {
    /// The composited page, painted inside the slot.
    type RequestLayoutState = Option<AnyElement>;
    type PrepaintState = Bounds<Pixels>;

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static std::panic::Location<'static>> {
        None
    }

    fn request_layout(&mut self, _: Option<&GlobalElementId>, _: Option<&InspectorElementId>, window: &mut Window, cx: &mut App) -> (LayoutId, Option<AnyElement>) {
        let mut style = Style { position: Position::Absolute, ..Style::default() };
        style.inset.top = ui::scale::px(0.).into();
        style.inset.left = ui::scale::px(0.).into();
        style.size.width = gpui::relative(1.).into();
        style.size.height = gpui::relative(1.).into();
        let composited = self.host.borrow().composited();
        let mut page = composited.map(|view| view.into_any_element());
        let children: Vec<LayoutId> = page.iter_mut().map(|page| page.request_layout(window, cx)).collect();
        (window.request_layout(style, children, cx), page)
    }

    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        page: &mut Option<AnyElement>,
        window: &mut Window,
        cx: &mut App,
    ) -> Bounds<Pixels> {
        let viewport = Bounds { origin: gpui::Point::default(), size: window.viewport_size() };
        let clip = window.content_mask().bounds.intersect(&viewport);
        // Left unpainted, GPUI hides the page, and the drop zones show where it was.
        if dragging_over(layout::visible_slot_geometry(rect(bounds), rect(clip)), window, cx) {
            *page = None;
        }
        if let Some(page) = page {
            page.prepaint(window, cx);
        }
        clip
    }

    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        page: &mut Option<AnyElement>,
        clip: &mut Bounds<Pixels>,
        window: &mut Window,
        cx: &mut App,
    ) {
        frame::painted(&self.host, window, cx);
        let geometry = layout::visible_slot_geometry(rect(bounds), rect(*clip));
        self.host.borrow_mut().painted_bounds = geometry.is_some().then(|| bounds.intersect(clip));
        if let Some(page) = page {
            page.paint(window, cx);
            return;
        }
        let mut holes = match geometry {
            Some(geometry) => {
                let overlays: Vec<Rect> = ui::occlusion::overlays(window, cx).into_iter().map(rect).collect();
                layout::local_holes(geometry, &overlays)
            }
            None => Vec::new(),
        };
        // A tab dragged over the page shows the pane's drop zones there, so the page steps aside.
        if let Some(geometry) = geometry
            && dragging_over(Some(geometry), window, cx)
        {
            holes = vec![Rect::new(0.0, 0.0, geometry.width, geometry.height)];
        }

        let mut host = self.host.borrow_mut();
        if host.unavailable {
            return;
        }
        // A page GPUI will composite can be made under workbench UI, which covers it as it would
        // any element; until it is made there is nothing to cut.
        if host.native.is_none() && cfg!(target_os = "macos") {
            holes.clear();
        }
        let plan = layout::plan(PlanInput {
            geometry,
            holes: &holes,
            created: host.native.is_some(),
            pending: host.pending.is_some(),
            shown: host.is_shown(),
            occlusion: host.occlusion,
            capabilities: native::capabilities(),
        });
        match plan {
            Plan::Hide => host.hide(),
            Plan::Wait => {}
            Plan::Create(geometry) => {
                let Some(content) = host.pending.take() else { return };
                let options = CreateOptions {
                    content,
                    bounds: geometry,
                    zoom: host.zoom,
                    corner_radius: self.corner_radius,
                    key_bindings: host.key_bindings.clone(),
                    events: host.events.clone(),
                };
                match NativeWebView::create(window, cx, options) {
                    Ok(Some(native)) => {
                        // A composited page shows once the slot paints it, on the next frame.
                        if native.composited().is_some() {
                            window.refresh();
                        }
                        host.native = Some(native);
                        host.applied = Some(Some((geometry, Vec::new())));
                    }
                    Ok(None) => host.unavailable = true,
                    Err(error) => {
                        let _ = host.events.unbounded_send(NativeEvent::Failed(error));
                    }
                }
            }
            Plan::Show(geometry) => {
                host.apply(Some((geometry, Vec::new())));
                host.reveal();
            }
            Plan::Capture => {
                host.occlusion = Occlusion::Capturing;
                let events = host.events.clone();
                if let Some(native) = &host.native {
                    native.capture_snapshot(events.clone());
                }
                let _ = events.unbounded_send(NativeEvent::CaptureStarted);
            }
            Plan::Cover(layout) => {
                host.occlusion = Occlusion::Covered;
                host.apply(layout);
            }
        }
    }
}
