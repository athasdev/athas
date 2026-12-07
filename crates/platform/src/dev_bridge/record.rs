//! Records a window to a GIF. The main thread reads a frame back every [`INTERVAL`]; a thread of
//! its own scales it to logical pixels, draws the synthetic pointer on it and encodes it.

use std::{
    cell::Cell,
    fs::File,
    io::BufWriter,
    path::{Path, PathBuf},
    rc::Rc,
    sync::mpsc,
    thread::JoinHandle,
    time::{Duration, Instant},
};

use anyhow::{Context as _, Result, anyhow, bail};
use gpui::{AnyWindowHandle, App, AppContext as _, AsyncApp, Global, Task};
use image::{DynamicImage, RgbaImage, imageops::FilterType};
use serde_json::{Value, json};

use super::Marks;

const INTERVAL: Duration = Duration::from_millis(100);
/// How long the last frame stays before the GIF loops.
const LAST_FRAME: Duration = Duration::from_millis(1200);
const CLICK_RING: Duration = Duration::from_millis(450);
const CAPTION: Duration = Duration::from_millis(1600);
const CAPTION_LENGTH: usize = 48;
/// Output pixels per dot of the caption's 5x7 letters, and the gaps around them.
const DOT: u32 = 2;
const CAPTION_PADDING: u32 = 8;
const CAPTION_MARGIN: u32 = 24;
/// A GIF wider than this is slow to encode and heavy to attach; a larger window is scaled down.
const MAX_WIDTH: u32 = 1280;
/// The encoder's fastest palette search: a UI has few colours, and frames must keep up.
const GIF_SPEED: i32 = 30;
/// Frames waiting for the encoder; a device-pixel frame is several MB, so more are dropped.
const BACKLOG: usize = 3;

struct Shot {
    at: Instant,
    image: RgbaImage,
    scale: f32,
    pointer: Option<(f32, f32)>,
    clicking: bool,
    caption: Option<String>,
}

struct Summary {
    frames: usize,
    duration: Duration,
    size: (u32, u32),
    first: PathBuf,
    last: PathBuf,
}

struct Recording {
    path: PathBuf,
    stop: Rc<Cell<bool>>,
    capture: Task<()>,
    encoder: JoinHandle<Result<Summary>>,
}

#[derive(Default)]
struct Recorder(Option<Recording>);

impl Global for Recorder {}

pub(super) fn is_running(cx: &App) -> bool {
    cx.try_global::<Recorder>().is_some_and(|recorder| recorder.0.is_some())
}

pub(super) fn start(handle: AnyWindowHandle, path: PathBuf, cx: &mut AsyncApp) -> Result<Value> {
    cx.update(|cx| {
        if is_running(cx) {
            bail!("a recording is already running; `athas-cli dev record stop` ends it");
        }
        if path.extension().and_then(|extension| extension.to_str()) != Some("gif") {
            bail!("a recording is written as a .gif");
        }
        if let Some(folder) = path.parent() {
            std::fs::create_dir_all(folder).with_context(|| format!("creating {}", folder.display()))?;
        }
        let file = File::create(&path).with_context(|| format!("creating {}", path.display()))?;
        let (shots, incoming) = mpsc::sync_channel::<Shot>(BACKLOG);
        let encoder = std::thread::Builder::new().name("athas-dev-recorder".into()).spawn({
            let path = path.clone();
            move || encode(file, &path, incoming)
        })?;
        let stop = Rc::new(Cell::new(false));
        let capture = cx.spawn({
            let stop = stop.clone();
            async move |cx| {
                loop {
                    let last = stop.get();
                    let Ok(Ok(shot)) = cx.update_window(handle, |_, window, cx| shoot(window, cx)) else { break };
                    // The last frame must arrive; one in between may be dropped, and the frame
                    // before it then stays up for longer.
                    if last {
                        shots.send(shot).ok();
                        break;
                    }
                    shots.try_send(shot).ok();
                    cx.background_executor().timer(INTERVAL).await;
                }
            }
        });
        cx.default_global::<Recorder>().0 = Some(Recording { path: path.clone(), stop, capture, encoder });
        Ok(json!({ "recording": path }))
    })
}

pub(super) async fn stop(cx: &mut AsyncApp) -> Result<Value> {
    let Recording { path, stop, capture, encoder } = cx.update(|cx| cx.default_global::<Recorder>().0.take()).context("no recording is running")?;
    stop.set(true);
    capture.await;
    let summary = cx.background_executor().spawn(async move { encoder.join() }).await.map_err(|_| anyhow!("the recorder stopped unexpectedly"))??;
    Ok(json!({
        "path": path,
        "frames": summary.frames,
        "duration_ms": summary.duration.as_millis() as u64,
        "width": summary.size.0,
        "height": summary.size.1,
        "first_frame": summary.first,
        "last_frame": summary.last,
    }))
}

fn shoot(window: &mut gpui::Window, cx: &mut App) -> Result<Shot> {
    let image = super::capture(window, cx)?;
    let marks = cx.try_global::<Marks>();
    Ok(Shot {
        at: Instant::now(),
        image,
        scale: window.scale_factor(),
        pointer: marks.and_then(|marks| marks.pointer).map(|position| (f32::from(position.x), f32::from(position.y))),
        clicking: marks.and_then(|marks| marks.clicked).is_some_and(|at| at.elapsed() < CLICK_RING),
        caption: marks.and_then(|marks| marks.caption.as_ref()).filter(|(_, at)| at.elapsed() < CAPTION).map(|(text, _)| text.clone()),
    })
}

/// Writes each change for as long as it stayed on screen. After the first frame only the
/// rectangle that changed is written, and a look that changed nothing is not written at all, so
/// a still window costs one frame however long it is recorded.
fn encode(file: File, path: &Path, shots: mpsc::Receiver<Shot>) -> Result<Summary> {
    let still = |name: &str| path.with_extension(format!("{name}.png"));
    // The `gif` crate directly: `image`'s encoder writes every frame at the origin and clears
    // the canvas between frames, so it cannot write a patch.
    let mut writer = Some(BufWriter::new(file));
    let mut encoder: Option<gif::Encoder<BufWriter<File>>> = None;
    let mut write = |patch: Patch, shown: Duration| -> Result<()> {
        let (width, height) = (u16::try_from(patch.image.width())?, u16::try_from(patch.image.height())?);
        let mut pixels = patch.image.into_raw();
        let mut frame = gif::Frame::from_rgba_speed(width, height, &mut pixels, GIF_SPEED);
        frame.left = u16::try_from(patch.left)?;
        frame.top = u16::try_from(patch.top)?;
        frame.delay = u16::try_from(shown.as_millis() / 10).unwrap_or(u16::MAX);
        frame.dispose = gif::DisposalMethod::Keep;
        let encoder = match &mut encoder {
            Some(encoder) => encoder,
            // The first patch is the whole window, which sizes the canvas.
            None => {
                let mut started = gif::Encoder::new(writer.take().context("the recording was already closed")?, width, height, &[])?;
                started.set_repeat(gif::Repeat::Infinite)?;
                encoder.insert(started)
            }
        };
        Ok(encoder.write_frame(&frame)?)
    };

    let mut screen: Option<RgbaImage> = None;
    let mut held: Option<(Instant, Patch)> = None;
    let mut span: Option<(Instant, Instant)> = None;
    let mut frames = 0;
    for shot in shots {
        let at = shot.at;
        span = Some((span.map_or(at, |(first, _)| first), at));
        let image = compose(shot);
        let patch = match &screen {
            Some(screen) if screen.dimensions() == image.dimensions() => match changed(screen, &image) {
                Some(patch) => patch,
                None => continue,
            },
            // A window resized while it is recorded keeps the canvas it started with.
            Some(_) => continue,
            None => {
                image.save(still("first"))?;
                Patch { left: 0, top: 0, image: image.clone() }
            }
        };
        if let Some((since, previous)) = held.replace((at, patch)) {
            write(previous, at - since)?;
            frames += 1;
        }
        screen = Some(image);
    }
    let (((since, last), (first_at, last_at)), screen) = held.zip(span).zip(screen).context("no frame was captured")?;
    screen.save(still("last"))?;
    write(last, last_at - since + LAST_FRAME)?;
    Ok(Summary { frames: frames + 1, duration: last_at - first_at + LAST_FRAME, size: screen.dimensions(), first: still("first"), last: still("last") })
}

struct Patch {
    left: u32,
    top: u32,
    image: RgbaImage,
}

/// The smallest rectangle of `after` holding every pixel that differs from `before`.
fn changed(before: &RgbaImage, after: &RgbaImage) -> Option<Patch> {
    let (width, height) = after.dimensions();
    let stride = width as usize * 4;
    let differs = |row: u32| {
        let range = row as usize * stride..(row as usize + 1) * stride;
        before.as_raw()[range.clone()] != after.as_raw()[range]
    };
    let top = (0..height).find(|row| differs(*row))?;
    let bottom = (top..height).rev().find(|row| differs(*row))?;
    let differs_at = |row: u32, column: u32| before.get_pixel(column, row) != after.get_pixel(column, row);
    let (mut left, mut right) = (width - 1, 0);
    for row in top..=bottom {
        if let Some(first) = (0..left).find(|column| differs_at(row, *column)) {
            left = first;
        }
        if let Some(last) = (right + 1..width).rev().find(|column| differs_at(row, *column)) {
            right = last;
        }
    }
    let (left, right) = (left.min(right), right.max(left));
    let patch_stride = (right - left + 1) as usize * 4;
    let mut pixels = Vec::with_capacity(patch_stride * (bottom - top + 1) as usize);
    for row in top..=bottom {
        let start = row as usize * stride + left as usize * 4;
        pixels.extend_from_slice(&after.as_raw()[start..start + patch_stride]);
    }
    Some(Patch { left, top, image: RgbaImage::from_raw(right - left + 1, bottom - top + 1, pixels)? })
}

fn compose(shot: Shot) -> RgbaImage {
    let (device_width, device_height) = shot.image.dimensions();
    let logical_width = device_width as f32 / shot.scale;
    let shrink = (MAX_WIDTH as f32 / logical_width).min(1.);
    let ratio = shrink / shot.scale;
    let size = |device: u32| ((device as f32 * ratio).round() as u32).max(1);
    // Through `DynamicImage`, whose resize is compiled with the `image` crate's optimisations; the
    // generic `imageops::resize` would be built here, unoptimised, and take a second a frame.
    let mut image = if ratio == 1. { shot.image } else { DynamicImage::ImageRgba8(shot.image).resize_exact(size(device_width), size(device_height), FilterType::Triangle).into_rgba8() };
    if let Some((x, y)) = shot.pointer {
        let at = (x * shrink, y * shrink);
        if shot.clicking {
            ring(&mut image, at, 11., 14., [59, 130, 246]);
        }
        ring(&mut image, at, 0., 6.5, INK);
        ring(&mut image, at, 0., 5., PAPER);
    }
    if let Some(text) = &shot.caption {
        caption(&mut image, text);
    }
    image
}

const INK: [u8; 3] = [24, 24, 27];
const PAPER: [u8; 3] = [255, 255, 255];

/// Writes the last key input in a box at the bottom of the frame, in capitals: the letters are a
/// 5x7 dot font kept here, which is all a recording thread without a text system can draw.
fn caption(image: &mut RgbaImage, text: &str) {
    let letters: Vec<[u8; 7]> = text.chars().take(CAPTION_LENGTH).map(|character| glyph(character.to_ascii_uppercase())).collect();
    if letters.is_empty() {
        return;
    }
    let width = letters.len() as u32 * 6 * DOT - DOT + CAPTION_PADDING * 2;
    let height = 7 * DOT + CAPTION_PADDING * 2;
    if width > image.width() || height + CAPTION_MARGIN > image.height() {
        return;
    }
    let (left, top) = ((image.width() - width) / 2, image.height() - height - CAPTION_MARGIN);
    let mut fill = |x: u32, y: u32, width: u32, height: u32, color: [u8; 3]| {
        for y in y..y + height {
            for x in x..x + width {
                image.get_pixel_mut(x, y).0[..3].copy_from_slice(&color);
            }
        }
    };
    fill(left, top, width, height, INK);
    for (index, rows) in letters.iter().enumerate() {
        for (row, bits) in rows.iter().enumerate() {
            for column in 0..5 {
                if bits & (0b10000 >> column) != 0 {
                    fill(left + CAPTION_PADDING + (index as u32 * 6 + column) * DOT, top + CAPTION_PADDING + row as u32 * DOT, DOT, DOT, PAPER);
                }
            }
        }
    }
}

fn glyph(character: char) -> [u8; 7] {
    GLYPHS.iter().find(|(known, _)| *known == character).map_or(UNKNOWN_GLYPH, |(_, rows)| *rows)
}

const UNKNOWN_GLYPH: [u8; 7] = [0b01110, 0b10001, 0b00001, 0b00010, 0b00100, 0b00000, 0b00100];

#[rustfmt::skip]
const GLYPHS: [(char, [u8; 7]); 46] = [
    (' ', [0b00000, 0b00000, 0b00000, 0b00000, 0b00000, 0b00000, 0b00000]),
    ('A', [0b01110, 0b10001, 0b10001, 0b11111, 0b10001, 0b10001, 0b10001]),
    ('B', [0b11110, 0b10001, 0b10001, 0b11110, 0b10001, 0b10001, 0b11110]),
    ('C', [0b01110, 0b10001, 0b10000, 0b10000, 0b10000, 0b10001, 0b01110]),
    ('D', [0b11110, 0b10001, 0b10001, 0b10001, 0b10001, 0b10001, 0b11110]),
    ('E', [0b11111, 0b10000, 0b10000, 0b11110, 0b10000, 0b10000, 0b11111]),
    ('F', [0b11111, 0b10000, 0b10000, 0b11110, 0b10000, 0b10000, 0b10000]),
    ('G', [0b01110, 0b10001, 0b10000, 0b10111, 0b10001, 0b10001, 0b01111]),
    ('H', [0b10001, 0b10001, 0b10001, 0b11111, 0b10001, 0b10001, 0b10001]),
    ('I', [0b01110, 0b00100, 0b00100, 0b00100, 0b00100, 0b00100, 0b01110]),
    ('J', [0b00111, 0b00010, 0b00010, 0b00010, 0b00010, 0b10010, 0b01100]),
    ('K', [0b10001, 0b10010, 0b10100, 0b11000, 0b10100, 0b10010, 0b10001]),
    ('L', [0b10000, 0b10000, 0b10000, 0b10000, 0b10000, 0b10000, 0b11111]),
    ('M', [0b10001, 0b11011, 0b10101, 0b10101, 0b10001, 0b10001, 0b10001]),
    ('N', [0b10001, 0b11001, 0b10101, 0b10011, 0b10001, 0b10001, 0b10001]),
    ('O', [0b01110, 0b10001, 0b10001, 0b10001, 0b10001, 0b10001, 0b01110]),
    ('P', [0b11110, 0b10001, 0b10001, 0b11110, 0b10000, 0b10000, 0b10000]),
    ('Q', [0b01110, 0b10001, 0b10001, 0b10001, 0b10101, 0b10010, 0b01101]),
    ('R', [0b11110, 0b10001, 0b10001, 0b11110, 0b10100, 0b10010, 0b10001]),
    ('S', [0b01111, 0b10000, 0b10000, 0b01110, 0b00001, 0b00001, 0b11110]),
    ('T', [0b11111, 0b00100, 0b00100, 0b00100, 0b00100, 0b00100, 0b00100]),
    ('U', [0b10001, 0b10001, 0b10001, 0b10001, 0b10001, 0b10001, 0b01110]),
    ('V', [0b10001, 0b10001, 0b10001, 0b10001, 0b10001, 0b01010, 0b00100]),
    ('W', [0b10001, 0b10001, 0b10001, 0b10101, 0b10101, 0b11011, 0b10001]),
    ('X', [0b10001, 0b10001, 0b01010, 0b00100, 0b01010, 0b10001, 0b10001]),
    ('Y', [0b10001, 0b10001, 0b01010, 0b00100, 0b00100, 0b00100, 0b00100]),
    ('Z', [0b11111, 0b00001, 0b00010, 0b00100, 0b01000, 0b10000, 0b11111]),
    ('0', [0b01110, 0b10001, 0b10011, 0b10101, 0b11001, 0b10001, 0b01110]),
    ('1', [0b00100, 0b01100, 0b00100, 0b00100, 0b00100, 0b00100, 0b01110]),
    ('2', [0b01110, 0b10001, 0b00001, 0b00010, 0b00100, 0b01000, 0b11111]),
    ('3', [0b11110, 0b00001, 0b00001, 0b01110, 0b00001, 0b00001, 0b11110]),
    ('4', [0b00010, 0b00110, 0b01010, 0b10010, 0b11111, 0b00010, 0b00010]),
    ('5', [0b11111, 0b10000, 0b11110, 0b00001, 0b00001, 0b10001, 0b01110]),
    ('6', [0b00110, 0b01000, 0b10000, 0b11110, 0b10001, 0b10001, 0b01110]),
    ('7', [0b11111, 0b00001, 0b00010, 0b00100, 0b01000, 0b01000, 0b01000]),
    ('8', [0b01110, 0b10001, 0b10001, 0b01110, 0b10001, 0b10001, 0b01110]),
    ('9', [0b01110, 0b10001, 0b10001, 0b01111, 0b00001, 0b00010, 0b01100]),
    ('-', [0b00000, 0b00000, 0b00000, 0b11111, 0b00000, 0b00000, 0b00000]),
    ('+', [0b00000, 0b00100, 0b00100, 0b11111, 0b00100, 0b00100, 0b00000]),
    ('.', [0b00000, 0b00000, 0b00000, 0b00000, 0b00000, 0b01100, 0b01100]),
    (',', [0b00000, 0b00000, 0b00000, 0b00000, 0b01100, 0b00100, 0b01000]),
    (':', [0b00000, 0b01100, 0b01100, 0b00000, 0b01100, 0b01100, 0b00000]),
    ('/', [0b00001, 0b00001, 0b00010, 0b00100, 0b01000, 0b10000, 0b10000]),
    ('_', [0b00000, 0b00000, 0b00000, 0b00000, 0b00000, 0b00000, 0b11111]),
    ('<', [0b00010, 0b00100, 0b01000, 0b10000, 0b01000, 0b00100, 0b00010]),
    ('>', [0b01000, 0b00100, 0b00010, 0b00001, 0b00010, 0b00100, 0b01000]),
];

/// Paints the pixels between `inner` and `outer` of `centre`, with soft edges.
fn ring(image: &mut RgbaImage, (centre_x, centre_y): (f32, f32), inner: f32, outer: f32, color: [u8; 3]) {
    let reach = outer.ceil() as i64 + 1;
    let (width, height) = (image.width() as i64, image.height() as i64);
    for y in (centre_y as i64 - reach).max(0)..(centre_y as i64 + reach + 1).min(height) {
        for x in (centre_x as i64 - reach).max(0)..(centre_x as i64 + reach + 1).min(width) {
            let distance = ((x as f32 + 0.5 - centre_x).powi(2) + (y as f32 + 0.5 - centre_y).powi(2)).sqrt();
            let coverage = (outer - distance).clamp(0., 1.).min((distance - inner + 1.).clamp(0., 1.));
            if coverage > 0. {
                let pixel = image.get_pixel_mut(x as u32, y as u32);
                for channel in 0..3 {
                    pixel.0[channel] = (pixel.0[channel] as f32 * (1. - coverage) + color[channel] as f32 * coverage).round() as u8;
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn shot(at: Instant, shade: u8, pointer: Option<(f32, f32)>) -> Shot {
        Shot { at, image: RgbaImage::from_pixel(80, 60, image::Rgba([shade, shade, shade, 255])), scale: 2., pointer, clicking: false, caption: None }
    }

    #[test]
    fn frames_are_scaled_to_logical_pixels_and_carry_the_pointer() {
        let image = compose(shot(Instant::now(), 40, Some((20., 15.))));
        assert_eq!(image.dimensions(), (40, 30));
        assert_eq!(image.get_pixel(20, 15).0, [255, 255, 255, 255]);
        assert_eq!(image.get_pixel(2, 2).0, [40, 40, 40, 255]);
        let near_the_edge = compose(shot(Instant::now(), 40, Some((39.5, 0.))));
        assert_eq!(near_the_edge.dimensions(), (40, 30));

        let wide = Shot { at: Instant::now(), image: RgbaImage::from_pixel(MAX_WIDTH * 4, 400, image::Rgba([0, 0, 0, 255])), scale: 2., pointer: Some((MAX_WIDTH as f32, 100.)), clicking: false, caption: None };
        let wide = compose(wide);
        assert_eq!(wide.dimensions(), (MAX_WIDTH, 100));
        assert_eq!(wide.get_pixel(MAX_WIDTH / 2, 50).0, [255, 255, 255, 255]);
    }

    #[test]
    fn a_still_window_is_written_once() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("flow.gif");
        let (shots, incoming) = mpsc::sync_channel(8);
        let start = Instant::now();
        for (index, shade) in [10, 10, 10, 200, 200].into_iter().enumerate() {
            shots.send(shot(start + INTERVAL * index as u32, shade, None)).unwrap();
        }
        drop(shots);
        let summary = encode(File::create(&path).unwrap(), &path, incoming).unwrap();
        assert_eq!(summary.frames, 2);
        assert_eq!(summary.size, (40, 30));
        assert_eq!(summary.duration, INTERVAL * 4 + LAST_FRAME);
        assert!(summary.first.ends_with("flow.first.png") && summary.first.exists() && summary.last.exists());
        assert!(std::fs::metadata(&path).unwrap().len() > 0);
    }

    #[test]
    fn only_what_changed_is_written_and_it_plays_back_whole() {
        use image::{AnimationDecoder as _, codecs::gif::GifDecoder};

        let mut before = RgbaImage::from_pixel(40, 30, image::Rgba([10, 10, 10, 255]));
        let mut after = before.clone();
        for (x, y) in [(12, 7), (20, 9), (15, 18)] {
            after.put_pixel(x, y, image::Rgba([250, 0, 0, 255]));
        }
        let patch = changed(&before, &after).unwrap();
        assert_eq!((patch.left, patch.top, patch.image.dimensions()), (12, 7, (9, 12)));
        assert_eq!(patch.image.get_pixel(0, 0).0, [250, 0, 0, 255]);
        assert!(changed(&after, &after).is_none());
        before.put_pixel(39, 29, image::Rgba([1, 2, 3, 255]));
        assert_eq!(changed(&after, &before).unwrap().image.dimensions(), (28, 23));

        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("patch.gif");
        let (shots, incoming) = mpsc::sync_channel(4);
        let start = Instant::now();
        let plain = RgbaImage::from_pixel(40, 30, image::Rgba([10, 10, 10, 255]));
        let mut marked = plain.clone();
        for x in 10..20 {
            marked.put_pixel(x, 12, image::Rgba([250, 0, 0, 255]));
        }
        for (index, image) in [plain, marked.clone()].into_iter().enumerate() {
            shots.send(Shot { at: start + INTERVAL * index as u32, image, scale: 1., pointer: None, clicking: false, caption: None }).unwrap();
        }
        drop(shots);
        assert_eq!(encode(File::create(&path).unwrap(), &path, incoming).unwrap().frames, 2);
        let frames = GifDecoder::new(std::io::BufReader::new(File::open(&path).unwrap())).unwrap().into_frames().collect_frames().unwrap();
        assert_eq!(frames.len(), 2);
        assert_eq!(frames[1].buffer().dimensions(), (40, 30));
        assert_eq!(frames[1].buffer().get_pixel(15, 12).0, [250, 0, 0, 255]);
        assert_eq!(frames[1].buffer().get_pixel(5, 5).0, [10, 10, 10, 255]);
    }

    #[test]
    fn the_last_key_input_is_written_at_the_bottom() {
        let frame = |text: &str| compose(Shot { at: Instant::now(), image: RgbaImage::from_pixel(400, 200, image::Rgba([90, 90, 90, 255])), scale: 1., pointer: None, clicking: false, caption: Some(text.into()) });
        let image = frame("i");
        let width = 5 * DOT + CAPTION_PADDING * 2;
        let (left, top) = ((400 - width) / 2, 200 - (7 * DOT + CAPTION_PADDING * 2) - CAPTION_MARGIN);
        assert_eq!(image.get_pixel(left, top).0, [24, 24, 27, 255]);
        assert_eq!(image.get_pixel(left - 1, top).0, [90, 90, 90, 255]);
        // The stem of the I, and the gap beside it.
        let dot = |column: u32, row: u32| image.get_pixel(left + CAPTION_PADDING + column * DOT, top + CAPTION_PADDING + row * DOT).0;
        assert_eq!(dot(2, 3), [255, 255, 255, 255]);
        assert_eq!(dot(0, 3), [24, 24, 27, 255]);
        assert_eq!(dot(1, 0), [255, 255, 255, 255]);

        assert_eq!(frame("cmd-shift-p"), frame("CMD-SHIFT-P"));
        assert_eq!(frame("a caption far too long for a frame this narrow, which is left out"), frame(""));
        assert_ne!(frame("é"), frame(" "), "a letter outside the font still shows something");
    }

    #[test]
    fn a_recording_without_frames_is_an_error() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("empty.gif");
        let (shots, incoming) = mpsc::sync_channel::<Shot>(1);
        drop(shots);
        assert!(encode(File::create(&path).unwrap(), &path, incoming).is_err());
    }
}

