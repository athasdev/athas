//! The dev bridge: carries out what `athas-cli dev …` asks of this running build -- a screenshot
//! of a window, synthetic pointer and key input, a command, a recording -- so a UI change can be
//! checked in the window that is already open.
//!
//! Compiled only with the `dev-bridge` feature, and it answers only when Athas was started with
//! `ATHAS_DEV_BRIDGE=1`: whoever reaches the socket can read the screen and type into the window.

mod record;

use std::{
    path::Path,
    sync::{OnceLock, mpsc},
    time::{Duration, Instant},
};

use anyhow::{Context as _, Result, anyhow, bail};
use cli::{
    dev::{Button, DevCommand, Target},
    protocol::Reply,
};
use futures::{
    StreamExt,
    channel::mpsc::{UnboundedSender, unbounded},
};
use gpui::{
    AnyWindowHandle, App, AppContext as _, AsyncApp, Global, Keystroke, Modifiers, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, Pixels,
    PlatformInput, Point, ScrollDelta, ScrollEvent, ScrollSource, TouchPhase, Window, point, px,
};
use image::RgbaImage;
use serde_json::{Value, json};

use crate::PlatformState;

/// The listener thread serves one client at a time, so it must not wait on the app forever.
const REPLY_TIMEOUT: Duration = Duration::from_secs(20);
const LONGEST_WAIT: Duration = Duration::from_secs(15);
/// Time for what an input set off (deferred updates, a menu opening) to run before the reply.
const SETTLE: Duration = Duration::from_millis(40);
const STABLE_POLL: Duration = Duration::from_millis(120);

struct Request {
    window: Option<u64>,
    command: DevCommand,
    reply: mpsc::Sender<Reply>,
}

static REQUESTS: OnceLock<UnboundedSender<Request>> = OnceLock::new();

/// What a recording draws over its frames, since synthetic input moves no cursor and presses no
/// visible key: where the pointer is, when it last clicked, and the last key input.
#[derive(Default)]
struct Marks {
    pointer: Option<Point<Pixels>>,
    clicked: Option<Instant>,
    caption: Option<(String, Instant)>,
}

impl Global for Marks {}

fn caption(text: String, cx: &mut App) {
    cx.default_global::<Marks>().caption = Some((text, Instant::now()));
}

fn enabled() -> bool {
    std::env::var("ATHAS_DEV_BRIDGE").is_ok_and(|value| value == "1")
}

/// Hands a command to the main thread and waits for its answer. Runs on the listener thread.
pub(crate) fn request(window: Option<u64>, command: DevCommand) -> Reply {
    let refuse = |message: &str| Reply::Error { message: message.into() };
    if !enabled() {
        return refuse("the dev bridge is off: start Athas with ATHAS_DEV_BRIDGE=1");
    }
    let Some(requests) = REQUESTS.get() else { return refuse("Athas is still starting") };
    let (reply, answer) = mpsc::channel();
    if requests.unbounded_send(Request { window, command, reply }).is_err() {
        return refuse("Athas is quitting");
    }
    answer.recv_timeout(REPLY_TIMEOUT).unwrap_or_else(|_| refuse("Athas did not answer in time"))
}

pub(crate) fn start(cx: &mut App) {
    if !enabled() {
        return;
    }
    let (sender, mut receiver) = unbounded();
    if REQUESTS.set(sender).is_err() {
        return;
    }
    ui::inspect::enable();
    cx.spawn(async move |cx| {
        while let Some(Request { window, command, reply }) = receiver.next().await {
            let answer = match run(window, command, cx).await {
                Ok(data) => Reply::Dev { data },
                Err(error) => Reply::Error { message: format!("{error:#}") },
            };
            reply.send(answer).ok();
        }
    })
    .detach();
}

async fn run(window: Option<u64>, command: DevCommand, cx: &mut AsyncApp) -> Result<Value> {
    let handle = cx.update(|cx| target(window, cx));
    match command {
        DevCommand::Windows => Ok(cx.update(windows)),
        DevCommand::Screenshot { path, clip } => {
            let (image, scale) = cx.update_window(handle?, |_, window, cx| capture(window, cx).map(|image| (image, window.scale_factor())))??;
            let image = match clip {
                Some(clip) => crop(&image, clip, scale)?,
                None => image,
            };
            let (width, height) = image.dimensions();
            let written = path.clone();
            cx.background_executor().spawn(async move { save(&image, &written) }).await?;
            Ok(json!({ "path": path, "width": width, "height": height, "scale": scale }))
        }
        DevCommand::Describe { name, role } => cx.update_window(handle?, |_, window, cx| describe(window, cx, name.as_deref(), role.as_deref()))?,
        DevCommand::Accessibility => {
            let handle = handle?;
            cx.update_window(handle, |_, window, _| wake_accessibility(window))??;
            // GPUI takes the wake-up in on its own turn of the event loop.
            cx.background_executor().timer(SETTLE).await;
            let tree = cx.update_window(handle, |_, window, cx| {
                window.draw(cx).clear(cx);
                let tree = window.debug_a11y_tree_json();
                window.refresh();
                tree
            })?;
            let tree = tree.context("the window builds no accessibility tree: nothing has asked for one")?;
            Ok(serde_json::from_str(&tree)?)
        }
        DevCommand::Hover { target } => {
            input(handle?, cx, move |window, cx| {
                let position = resolve(&target, window, cx)?;
                hover(window, cx, position);
                Ok(())
            })
            .await
        }
        DevCommand::Click { target, button, count } => {
            input(handle?, cx, move |window, cx| {
                let position = resolve(&target, window, cx)?;
                click(window, cx, position, button, count);
                Ok(())
            })
            .await
        }
        DevCommand::Drag { from, to, hold } => {
            input(handle?, cx, move |window, cx| {
                let (from, to) = (resolve(&from, window, cx)?, resolve(&to, window, cx)?);
                press(window, cx, from);
                carry(window, cx, from, to);
                if !hold {
                    release(window, cx, to);
                }
                Ok(())
            })
            .await
        }
        DevCommand::Drop { target } => {
            input(handle?, cx, move |window, cx| {
                let to = resolve(&target, window, cx)?;
                let from = cx.default_global::<Marks>().pointer.unwrap_or(to);
                carry(window, cx, from, to);
                release(window, cx, to);
                Ok(())
            })
            .await
        }
        DevCommand::Scroll { x, y, down } => {
            input(handle?, cx, move |window, cx| {
                let position = point(px(x), px(y));
                hover(window, cx, position);
                let delta = ScrollDelta::Pixels(point(px(0.), px(-down)));
                window.dispatch_event(PlatformInput::Scroll(ScrollEvent { position, delta, modifiers: Modifiers::default(), touch_phase: TouchPhase::Moved, source: ScrollSource::Pointer }), cx);
                Ok(())
            })
            .await
        }
        DevCommand::Key { keystrokes } => {
            input(handle?, cx, move |window, cx| {
                caption(keystrokes.join(" "), cx);
                for text in keystrokes {
                    // `Keystroke::parse` keeps its argument for the error it may return.
                    let text: &'static str = Box::leak(text.into_boxed_str());
                    let keystroke = Keystroke::parse(text).map_err(|error| anyhow!("`{text}` is not a keystroke: {error}"))?;
                    window.dispatch_keystroke(keystroke, cx);
                }
                Ok(())
            })
            .await
        }
        DevCommand::Type { text } => {
            input(handle?, cx, move |window, cx| {
                caption(format!("type: {text}"), cx);
                for character in text.chars() {
                    window.dispatch_keystroke(typed(character), cx);
                }
                Ok(())
            })
            .await
        }
        DevCommand::Command { id } => {
            input(handle?, cx, move |window, cx| {
                let action = cx.try_global::<keymap::CommandRegistry>().and_then(|registry| registry.action(&id)).with_context(|| format!("no command `{id}`"))?;
                caption(format!("run: {id}"), cx);
                window.dispatch_action(action, cx);
                Ok(())
            })
            .await
        }
        DevCommand::WaitStable { timeout_ms } => wait_stable(handle?, Duration::from_millis(timeout_ms).min(LONGEST_WAIT), cx).await,
        DevCommand::RecordStart { path } => record::start(handle?, path, cx),
        DevCommand::RecordStop => record::stop(cx).await,
    }
}

fn target(window: Option<u64>, cx: &mut App) -> Result<AnyWindowHandle> {
    match window {
        Some(id) => cx.windows().into_iter().find(|handle| handle.window_id().as_u64() == id).with_context(|| format!("no window {id}; see `dev windows`")),
        None => crate::target_window(cx)
            .map(Into::into)
            .or_else(|| cx.active_window())
            .or_else(|| cx.windows().into_iter().next())
            .context("Athas has no window open"),
    }
}

fn windows(cx: &mut App) -> Value {
    let target = target(None, cx).ok().map(|handle| handle.window_id());
    let workbenches = cx.try_global::<PlatformState>().map(PlatformState::window_handles).unwrap_or_default();
    let project_of = |id, cx: &App| {
        let workbench = workbenches.iter().find(|handle| handle.window_id() == id)?.read(cx).ok()?;
        workbench.state().active_project().map(|project| project.path.clone())
    };
    let windows: Vec<Value> = cx
        .windows()
        .into_iter()
        .filter_map(|handle| {
            let id = handle.window_id();
            let project = project_of(id, cx);
            handle
                .update(cx, |_, window, _| {
                    let size = window.viewport_size();
                    json!({
                        "id": id.as_u64(),
                        "title": window.window_title(),
                        "project": project,
                        "width": f32::from(size.width),
                        "height": f32::from(size.height),
                        "scale": window.scale_factor(),
                        "active": window.is_window_active(),
                        "target": target == Some(id),
                    })
                })
                .ok()
        })
        .collect();
    json!({
        "pid": std::process::id(),
        "commit": std::env::var("ATHAS_DEV_COMMIT").ok(),
        "recording": record::is_running(cx),
        "windows": windows,
    })
}

/// AccessKit builds a window's tree once something asks its content view for its accessibility
/// children, as a screen reader does. Asking from inside the app needs no permission.
#[cfg(target_os = "macos")]
fn wake_accessibility(window: &Window) -> Result<()> {
    use objc2::{msg_send, runtime::AnyObject};
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};

    let RawWindowHandle::AppKit(handle) = HasWindowHandle::window_handle(window)?.as_raw() else { bail!("the window has no AppKit view") };
    let view = handle.ns_view.as_ptr() as *mut AnyObject;
    // SAFETY: on the main thread, with the view of a window that is open; a nil window or
    // content view answers nil, which the next message ignores.
    unsafe {
        let ns_window: *mut AnyObject = msg_send![view, window];
        let content: *mut AnyObject = msg_send![ns_window, contentView];
        let _children: *mut AnyObject = msg_send![content, accessibilityChildren];
    }
    Ok(())
}

#[cfg(not(target_os = "macos"))]
fn wake_accessibility(_: &Window) -> Result<()> {
    Ok(())
}

const ROLES: [&str; 7] = ["button", "menu_item", "tab", "row", "input", "checkbox", "switch"];

struct Control {
    role: &'static str,
    name: String,
    bounds: gpui::Bounds<Pixels>,
    reachable: bool,
}

/// The named controls of the window as it would be drawn now, in paint order. Whether each can
/// be reached is asked of the frame drawn here, so it holds until the window changes.
fn controls(window: &mut Window, cx: &mut App) -> Vec<Control> {
    window.draw(cx).clear(cx);
    let controls = ui::inspect::marks(window, cx)
        .into_iter()
        .map(|mark| Control { role: mark.role.as_str(), name: mark.name.to_string(), bounds: mark.bounds, reachable: mark.is_reachable(window) })
        .collect();
    window.refresh();
    controls
}

fn known_role(role: Option<&str>) -> Result<()> {
    match role {
        Some(role) if !ROLES.contains(&role) => bail!("`{role}` is not a role; the roles are {}", ROLES.join(", ")),
        _ => Ok(()),
    }
}

fn describe(window: &mut Window, cx: &mut App, name: Option<&str>, role: Option<&str>) -> Result<Value> {
    known_role(role)?;
    let wanted = name.map(str::to_lowercase);
    let round = |pixels: Pixels| (f32::from(pixels) * 10.).round() / 10.;
    let listed: Vec<Value> = controls(window, cx)
        .into_iter()
        .filter(|control| role.is_none_or(|role| control.role == role))
        .filter(|control| wanted.as_ref().is_none_or(|wanted| control.name.to_lowercase().contains(wanted)))
        .map(|control| {
            let (bounds, centre) = (control.bounds, control.bounds.center());
            json!({
                "role": control.role,
                "name": control.name,
                "at": [round(centre.x), round(centre.y)],
                "box": [round(bounds.origin.x), round(bounds.origin.y), round(bounds.size.width), round(bounds.size.height)],
                "reachable": control.reachable,
            })
        })
        .collect();
    Ok(json!({ "controls": listed }))
}

/// Where a pointer action lands. A name has to pick out one control a press can reach: two
/// reachable ones with the same name, or only ones under a menu, are refused with what was found.
fn resolve(target: &Target, window: &mut Window, cx: &mut App) -> Result<Point<Pixels>> {
    let (name, role) = match target {
        Target::At { x, y } => return Ok(point(px(*x), px(*y))),
        Target::Named { name, role } => (name, role.as_deref()),
    };
    known_role(role)?;
    pick(&controls(window, cx), name, role)
}

fn pick(controls: &[Control], name: &str, role: Option<&str>) -> Result<Point<Pixels>> {
    let wanted = name.trim().to_lowercase();
    let named: Vec<&Control> = controls.iter().filter(|control| control.name.trim().to_lowercase() == wanted && role.is_none_or(|role| control.role == role)).collect();
    let reachable: Vec<&&Control> = named.iter().filter(|control| control.reachable).collect();
    let place = |control: &Control| {
        let centre = control.bounds.center();
        format!("{} at {},{}", control.role, f32::from(centre.x).round(), f32::from(centre.y).round())
    };
    match (named.as_slice(), reachable.as_slice()) {
        ([], _) => {
            let near: Vec<&str> = controls.iter().filter(|control| control.name.to_lowercase().contains(&wanted)).map(|control| control.name.as_str()).take(5).collect();
            match near.as_slice() {
                [] => bail!("no control is named `{name}`; `dev describe` lists them"),
                near => bail!("no control is named `{name}`; close: {}", near.join(", ")),
            }
        }
        (_, [one]) => Ok(one.bounds.center()),
        (_, []) => bail!("`{name}` is covered by something in front of it ({})", named.iter().map(|control| place(control)).collect::<Vec<_>>().join("; ")),
        (_, several) => bail!("{} controls are named `{name}`: {}; add --role or click at one's coordinates", several.len(), several.iter().map(|control| place(control)).collect::<Vec<_>>().join("; ")),
    }
}

async fn input(handle: AnyWindowHandle, cx: &mut AsyncApp, act: impl FnOnce(&mut Window, &mut App) -> Result<()>) -> Result<Value> {
    cx.update_window(handle, |_, window, cx| {
        let outcome = act(window, cx);
        window.refresh();
        outcome
    })??;
    cx.background_executor().timer(SETTLE).await;
    Ok(Value::Null)
}

fn hover(window: &mut Window, cx: &mut App, position: Point<Pixels>) {
    cx.default_global::<Marks>().pointer = Some(position);
    window.dispatch_event(PlatformInput::MouseMove(MouseMoveEvent { position, pressed_button: None, modifiers: Modifiers::default() }), cx);
}

fn click(window: &mut Window, cx: &mut App, position: Point<Pixels>, button: Button, count: usize) {
    hover(window, cx, position);
    let marks = cx.default_global::<Marks>();
    marks.clicked = Some(Instant::now());
    // A key pressed a moment ago is not what this click is doing.
    marks.caption = None;
    let button = match button {
        Button::Left => MouseButton::Left,
        Button::Right => MouseButton::Right,
    };
    let modifiers = Modifiers::default();
    for click_count in 1..=count.max(1) {
        window.dispatch_event(PlatformInput::MouseDown(MouseDownEvent { button, position, modifiers, click_count, first_mouse: false }), cx);
        window.dispatch_event(PlatformInput::MouseUp(MouseUpEvent { button, position, modifiers, click_count }), cx);
    }
}

/// How many moves a drag is carried out in: GPUI starts a drag once the pointer has passed its
/// threshold, and the elements on the way see each move, as they would under a real pointer.
const DRAG_STEPS: usize = 8;

fn press(window: &mut Window, cx: &mut App, position: Point<Pixels>) {
    hover(window, cx, position);
    let marks = cx.default_global::<Marks>();
    marks.clicked = Some(Instant::now());
    marks.caption = None;
    let event = MouseDownEvent { button: MouseButton::Left, position, modifiers: Modifiers::default(), click_count: 1, first_mouse: false };
    window.dispatch_event(PlatformInput::MouseDown(event), cx);
}

/// Moves the pointer from one point to another with the button down, in several steps.
fn carry(window: &mut Window, cx: &mut App, from: Point<Pixels>, to: Point<Pixels>) {
    for step in 1..=DRAG_STEPS {
        let part = step as f32 / DRAG_STEPS as f32;
        let position = from + (to - from) * part;
        cx.default_global::<Marks>().pointer = Some(position);
        let event = MouseMoveEvent { position, pressed_button: Some(MouseButton::Left), modifiers: Modifiers::default() };
        window.dispatch_event(PlatformInput::MouseMove(event), cx);
    }
}

fn release(window: &mut Window, cx: &mut App, position: Point<Pixels>) {
    cx.default_global::<Marks>().pointer = Some(position);
    let event = MouseUpEvent { button: MouseButton::Left, position, modifiers: Modifiers::default(), click_count: 1 };
    window.dispatch_event(PlatformInput::MouseUp(event), cx);
}

fn typed(character: char) -> Keystroke {
    let (key, key_char) = match character {
        '\n' => ("enter".to_string(), None),
        '\t' => ("tab".to_string(), None),
        ' ' => ("space".to_string(), Some(" ".to_string())),
        other => (other.to_string(), Some(other.to_string())),
    };
    Keystroke { modifiers: Modifiers::default(), key, key_char }
}

/// The window as it would be drawn now. The frame on screen can be older than the state, so this
/// draws a fresh one and reads it back off screen; that draw showed nothing, hence the refresh.
fn capture(window: &mut Window, cx: &mut App) -> Result<RgbaImage> {
    window.draw(cx).clear(cx);
    let image = window.render_to_image();
    window.refresh();
    image
}

fn crop(image: &RgbaImage, [x, y, width, height]: [f32; 4], scale: f32) -> Result<RgbaImage> {
    let device = |logical: f32| (logical * scale).round().max(0.) as u32;
    let (x, y) = (device(x).min(image.width()), device(y).min(image.height()));
    let (width, height) = (device(width).min(image.width() - x), device(height).min(image.height() - y));
    if width == 0 || height == 0 {
        bail!("the clip lies outside the window");
    }
    Ok(image::imageops::crop_imm(image, x, y, width, height).to_image())
}

fn save(image: &RgbaImage, path: &Path) -> Result<()> {
    if let Some(folder) = path.parent() {
        std::fs::create_dir_all(folder).with_context(|| format!("creating {}", folder.display()))?;
    }
    image.save(path).with_context(|| format!("writing {}", path.display()))
}

/// Waits until two looks at the window, `STABLE_POLL` apart, show the same pixels.
async fn wait_stable(handle: AnyWindowHandle, timeout: Duration, cx: &mut AsyncApp) -> Result<Value> {
    let started = Instant::now();
    let mut previous: Option<RgbaImage> = None;
    loop {
        let image = cx.update_window(handle, |_, window, cx| capture(window, cx))??;
        let stable = previous.as_ref().is_some_and(|previous| previous.as_raw() == image.as_raw());
        if stable || started.elapsed() >= timeout {
            return Ok(json!({ "stable": stable, "waited_ms": started.elapsed().as_millis() as u64 }));
        }
        previous = Some(image);
        cx.background_executor().timer(STABLE_POLL).await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_clip_is_taken_in_logical_pixels_and_kept_inside_the_window() {
        let image = RgbaImage::from_fn(200, 100, |x, y| image::Rgba([x as u8, y as u8, 0, 255]));
        let clipped = crop(&image, [10., 5., 30., 20.], 2.).unwrap();
        assert_eq!(clipped.dimensions(), (60, 40));
        assert_eq!(clipped.get_pixel(0, 0), image.get_pixel(20, 10));
        assert_eq!(crop(&image, [90., 40., 50., 50.], 2.).unwrap().dimensions(), (20, 20));
        assert!(crop(&image, [150., 0., 10., 10.], 2.).is_err());
    }

    #[test]
    fn a_name_picks_one_control_a_press_can_reach() {
        let control = |role, name: &str, x: f32, reachable| Control { role, name: name.into(), bounds: gpui::Bounds::new(point(px(x), px(10.)), gpui::size(px(40.), px(20.))), reachable };
        let controls = [
            control("button", "Save", 0., true),
            control("button", "Close", 100., false),
            control("menu_item", "Close", 200., true),
            control("tab", "main.rs", 300., true),
            control("row", "main.rs", 400., true),
            control("button", "Hidden", 500., false),
        ];
        assert_eq!(pick(&controls, " save ", None).unwrap(), point(px(20.), px(20.)));
        assert_eq!(pick(&controls, "Close", None).unwrap(), point(px(220.), px(20.)), "the one a press can reach");
        assert_eq!(pick(&controls, "main.rs", Some("tab")).unwrap(), point(px(320.), px(20.)));

        let refused = |name, role| pick(&controls, name, role).unwrap_err().to_string();
        assert!(refused("main.rs", None).starts_with("2 controls are named `main.rs`: tab at 320,20; row at 420,20"));
        assert!(refused("Hidden", None).contains("covered"));
        assert!(refused("Close", Some("button")).contains("covered"));
        assert_eq!(refused("Sav", None), "no control is named `Sav`; close: Save");
        assert!(refused("Nothing", None).contains("`dev describe` lists them"));
        assert!(known_role(Some("link")).is_err() && known_role(Some("tab")).is_ok() && known_role(None).is_ok());
    }

    #[test]
    fn typed_characters_reach_the_text_input() {
        assert_eq!(typed('a').key_char.as_deref(), Some("a"));
        assert_eq!((typed(' ').key.as_str(), typed(' ').key_char.as_deref()), ("space", Some(" ")));
        assert_eq!((typed('\n').key.as_str(), typed('\n').key_char), ("enter", None));
    }
}
