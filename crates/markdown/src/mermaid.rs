//! Mermaid diagrams in markdown: a `mermaid` code fence is drawn as the diagram it describes,
//! rendered to SVG in pure Rust (`mermaid-svg`) and shown as an image, so it scrolls and themes
//! with the rest of the document on every platform, with no webview. A fence that does not parse
//! falls back to the code it was written as, so nothing is lost.
//!
//! Diagram text is untrusted: it comes from whatever file or message is on screen. Rendering
//! therefore happens off the UI thread, in `util::contained` (the renderer can panic on hostile
//! input, and recurses into nested groups), and only after bounds on the *parsed* diagram reject sources whose layout would loop
//! or grow without limit. While a diagram renders the fence shows as code; it swaps to the image
//! once ready. Each rendered fence retains its pending/completed result, including failures, so
//! cache eviction cannot restart a visible diagram. The shared LRU keeps only 256 unretained
//! results; weak lookups reuse retained results without extending their lifetime.

use std::{
    collections::{HashMap, HashSet, VecDeque},
    hash::{Hash, Hasher},
    sync::{Arc, Mutex, MutexGuard, OnceLock, Weak},
    time::Duration,
};

use gpui::{AnyElement, App, AppContext as _, AsyncApp, ElementId, Hsla, Image, ImageFormat, ImageSource, IntoElement, RenderOnce, Task, Window};
use theme::ActiveTheme;

/// How much diagram source we will lay out at all: enough for any real diagram, small enough
/// that a hostile file cannot pin a core building a giant graph.
const MAX_SOURCE_BYTES: usize = 32 * 1024;
const MAX_SOURCE_LINES: usize = 1000;
/// Packet diagrams loop over every bit in their fields; cap the address space so a field like
/// `0-4294967295` cannot spin the renderer for billions of iterations.
const MAX_PACKET_BITS: u64 = 4096;
/// Gantt charts draw one axis tick and one excluded-day band per day of the project span, and
/// stretch working-day durations over excluded days. Cap the span (~10 years) so a task like
/// `2026-01-01, 1000000000d` cannot spin the renderer for billions of days.
const MAX_GANTT_DAYS: f64 = 3660.0;
const MAX_GANTT_TASKS: usize = 512;
/// Total calendar-day visits while resolving working-day durations, including explicit excluded
/// dates. Bound the validation itself as well as the dependency's subsequent stretching loops.
const MAX_GANTT_EXCLUDE_STEPS: usize = 32_768;
/// Radar charts draw one graticule ring per `ticks`; cap it so `ticks 4294967295` cannot loop.
const MAX_RADAR_TICKS: u32 = 64;
/// Block grid geometry sanity: columns, spans and spaces this wide draw degenerate canvases.
const MAX_BLOCK_COLUMNS: usize = 4096;
/// The edges a flowchart is laid out with, Mermaid's own `maxEdges` default: `a & b --> c & d`
/// multiplies, so a few KB can ask for tens of thousands.
const MAX_FLOW_EDGES: usize = 500;
/// The same multiplication, bounded before the parser carries it out.
const MAX_LINE_AMPERSANDS: usize = 64;
/// Flowchart subgraphs. Parsing and layout recurse into them, and a stack that overflows takes
/// the app down with no panic to catch, so this is counted in the text, before the parser.
const MAX_SUBGRAPHS: usize = 100;
/// States holding states: each level lays out everything inside it again.
const MAX_COMPOSITE_STATES: usize = 100;
/// Stack for one render: several times what the deepest diagram the limits let through uses.
const RENDER_STACK_BYTES: usize = 32 * 1024 * 1024;
/// How long a fence has to stay as it is before it is drawn. A reply being streamed, or a
/// document being typed in, changes it many times a second, and every state is its own diagram.
const SETTLE: Duration = Duration::from_millis(200);
/// Completed results kept by the shared LRU. Rendered elements retain their own result handles,
/// so evicting from this LRU never restarts work for an active fence.
const MAX_READY: usize = 256;
/// Concurrent background renders, and renders waiting for a slot. Both bounded so a document
/// with many diagrams schedules a fixed amount of work rather than one task per fence.
const MAX_RENDERING: usize = 4;
const MAX_QUEUED: usize = 64;

/// Draw a fence, retaining its result for as long as this stable element id is rendered. The
/// source remains visible while queued, on failure or when no queue slot is available. `image`
/// gives each surface its usual image layout without owning the cache lifecycle itself.
pub fn diagram(
    id: impl Into<ElementId>,
    source: &str,
    fallback: AnyElement,
    image: impl FnOnce(ImageSource, &App) -> AnyElement + 'static,
) -> impl IntoElement {
    DiagramView { id: id.into(), source: source.to_string(), fallback, image: Box::new(image) }
}

#[derive(IntoElement)]
struct DiagramView {
    id: ElementId,
    source: String,
    fallback: AnyElement,
    image: Box<dyn FnOnce(ImageSource, &App) -> AnyElement>,
}

#[derive(Default)]
struct RetainedDiagram {
    key: Option<u64>,
    result: Option<Arc<DiagramResult>>,
    /// The last picture drawn here, shown until its successor is ready.
    shown: Option<Arc<Image>>,
    settled: bool,
    _settle: Option<Task<()>>,
}

impl RenderOnce for DiagramView {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let colors = &cx.theme().colors;
        let dark = cx.theme().appearance.is_dark();
        let palette = Palette {
            bg: hex(colors.background),
            fg: hex(colors.foreground),
            muted: hex(colors.muted_foreground),
            node: hex(colors.raised),
            stroke: hex(colors.border_strong),
        };
        let key = cache_key(&self.source, &palette, dark);
        let state = window.use_keyed_state((self.id, "mermaid"), cx, |_, _| RetainedDiagram::default());
        let (retained, settled, shown) = state.update(cx, |state, cx| {
            if state.key != Some(key) {
                state.key = Some(key);
                // One that is already drawn, here or elsewhere, has nothing to wait for.
                state.result = lock_cache().existing(key);
                state.settled = false;
                state._settle = state.result.is_none().then(|| {
                    cx.spawn(async move |state, cx| {
                        cx.background_executor().timer(SETTLE).await;
                        let _ = state.update(cx, |state, cx| {
                            state.settled = true;
                            cx.notify();
                        });
                    })
                });
            }
            (state.result.clone(), state.settled, state.shown.clone())
        });
        let draw = move |picture: Option<Arc<Image>>, cx: &App| match picture {
            Some(picture) => (self.image)(ImageSource::Image(picture), cx),
            None => self.fallback,
        };
        let result = if let Some(result) = retained {
            result
        } else if !settled {
            return draw(shown, cx);
        } else {
            let request = lock_cache().request(key, &self.source, &palette.theme(dark));
            let result = match request {
                Request::Done(result) | Request::Pending(result) => result,
                Request::Admitted(result) => {
                    cx.spawn(async move |cx| pump(cx)).detach();
                    result
                }
                Request::Deferred => return draw(shown, cx),
            };
            // Retain the pending handle, not just completed images: a batch may finish and
            // exceed the LRU before any of these elements gets its next frame.
            state.update(cx, |state, _| state.result = Some(result.clone()));
            result
        };
        let image = result.image.lock().unwrap().clone();
        match image {
            Some(picture) => {
                state.update(cx, |state, _| state.shown = picture.clone());
                draw(picture, cx)
            }
            None => draw(shown, cx),
        }
    }
}

/// Starts queued renders up to the concurrency limit. Each completion stores its result, pumps
/// the next queued job and redraws, so a document with more diagrams than slots settles without
/// ever scheduling the same diagram twice.
fn pump(cx: &AsyncApp) {
    while let Some((key, source, theme)) = lock_cache().next_job() {
        let render = cx.background_spawn(async move { render_guarded(&source, &theme) });
        cx.spawn(async move |cx| {
            let image = render.await.map(|svg| Arc::new(Image::from_bytes(ImageFormat::Svg, svg.into_bytes())));
            lock_cache().finish(key, image);
            pump(cx);
            cx.refresh();
        })
        .detach();
    }
}

/// The renderer, contained: a panic on hostile input becomes a fallback to the code, not a crash
/// of the whole app. Runs on a background thread, never the UI thread. Parsing and the work
/// bounds run inside the same guard, so even a parser panic on hostile input is contained.
fn render_guarded(source: &str, theme: &mermaid_svg::Theme) -> Option<String> {
    util::contained::contained(RENDER_STACK_BYTES, || {
        if !source_within_bounds(source) {
            return None;
        }
        let (diagram, meta) = mermaid_svg::parse_with_meta(source).ok()?;
        if !diagram_within_bounds(&diagram, &meta) {
            return None;
        }
        mermaid_svg::render_with(source, theme).ok()
    })
    .flatten()
}

/// Cheap overall size limits, before any parsing.
fn source_within_bounds(source: &str) -> bool {
    source.len() <= MAX_SOURCE_BYTES
        && source.lines().count() <= MAX_SOURCE_LINES
        && source.lines().all(|line| line.matches('&').count() <= MAX_LINE_AMPERSANDS)
        && source.matches("subgraph").count() <= MAX_SUBGRAPHS
}

/// Work limits on the *parsed* diagram and its effective config, checked inside the guard before
/// layout. Reading the parsed AST (not the raw text) means comments, titles and config cannot
/// bypass the bounds. Each diagram kind caps the numeric settings its renderer loops over.
fn diagram_within_bounds(diagram: &mermaid_svg::Diagram, meta: &mermaid_svg::DiagramMeta) -> bool {
    match diagram {
        // Packet diagrams loop over rows x bits-per-row; bound both the bit address space and
        // the row width, since frontmatter `packet.bitsPerRow` can widen rows past the fields.
        mermaid_svg::Diagram::Packet(packet) => {
            let last_bit = packet.fields.iter().map(|field| field.end).max().unwrap_or(0);
            let bits_per_row = meta
                .config
                .get("packet.bitsPerRow")
                .and_then(|value| value.parse::<u32>().ok())
                .filter(|value| *value >= 1)
                .unwrap_or(packet.config.bits_per_row);
            u64::from(last_bit) <= MAX_PACKET_BITS && u64::from(bits_per_row) <= MAX_PACKET_BITS
        }
        mermaid_svg::Diagram::Flowchart(flowchart) => flowchart.edges.len() <= MAX_FLOW_EDGES,
        mermaid_svg::Diagram::State(state) => state.composites.len() <= MAX_COMPOSITE_STATES,
        mermaid_svg::Diagram::Gantt(gantt) => gantt_within_bounds(gantt),
        mermaid_svg::Diagram::Radar(radar) => radar.ticks.unwrap_or(5) <= MAX_RADAR_TICKS,
        mermaid_svg::Diagram::Block(block) => block_within_bounds(block),
        _ => true,
    }
}

/// Resolve the same schedule as `mermaid-svg` (including its epoch-based implicit starts and
/// unknown/forward dependency fallbacks), but with bounded date arithmetic and exclusion scans.
/// The final span bounds both axis ticks and excluded-day bands; summing explicit dates and
/// durations is insufficient because it misses implicit starts and parallel/dependent tasks.
fn gantt_within_bounds(gantt: &mermaid_svg::ast::GanttDiagram) -> bool {
    gantt_schedule_within_bounds(gantt).is_some()
}

fn gantt_schedule_within_bounds(gantt: &mermaid_svg::ast::GanttDiagram) -> Option<()> {
    use mermaid_svg::ast::{TaskEnd, TaskStart};

    if gantt.sections.iter().map(|section| section.tasks.len()).sum::<usize>() > MAX_GANTT_TASKS {
        return None;
    }
    let excludes = GanttExcludes::parse(gantt)?;
    let date_format = gantt.date_format.as_deref();
    let mut by_id: HashMap<&str, (f64, f64)> = HashMap::new();
    let mut last_end = 0.0;
    let (mut first_start, mut last_raw_end, mut last_bar_end) = (f64::INFINITY, f64::NEG_INFINITY, f64::NEG_INFINITY);
    let mut exclude_steps = 0;
    for task in gantt.sections.iter().flat_map(|section| &section.tasks) {
        let start = match &task.start {
            TaskStart::Date(text) => parse_datetime_bound(text, date_format)?,
            TaskStart::AfterPrevious => last_end,
            TaskStart::AfterId(ids) => ids.iter().filter_map(|id| by_id.get(id.as_str()).map(|(_, end)| *end)).reduce(f64::max).unwrap_or(last_end),
            _ => return None,
        };
        let duration = match &task.end {
            TaskEnd::Duration(days) => excludes.duration(start, *days, &mut exclude_steps)?,
            TaskEnd::Date(text) => parse_datetime_bound(text, date_format)? - start,
            TaskEnd::UntilId(id) => by_id.get(id.as_str()).map(|(start_at, _)| *start_at - start).unwrap_or(1.0),
            _ => return None,
        };
        if !duration.is_finite() {
            return None;
        }
        let duration = duration.max(0.0);
        let end = start + duration;
        if !start.is_finite() || !end.is_finite() || duration > MAX_GANTT_DAYS {
            return None;
        }
        first_start = first_start.min(start);
        last_raw_end = last_raw_end.max(end);
        last_bar_end = last_bar_end.max(start + duration.max(0.5));
        if last_raw_end - first_start > MAX_GANTT_DAYS {
            return None;
        }
        if let Some(id) = &task.id {
            by_id.insert(id, (start, end));
        }
        last_end = end;
    }
    // Match chart_span's half-day floor for ordinary charts; sub-day charts preserve durations.
    let raw_span = last_raw_end - first_start;
    let span = if raw_span > 0.0 && raw_span < 1.0 { raw_span } else { last_bar_end - first_start };
    if first_start.is_finite() && (!span.is_finite() || span > MAX_GANTT_DAYS) {
        return None;
    }
    Some(())
}

struct GanttExcludes {
    weekdays: [bool; 7],
    dates: HashSet<i64>,
}

impl GanttExcludes {
    fn parse(gantt: &mermaid_svg::ast::GanttDiagram) -> Option<Self> {
        let mut excludes = Self { weekdays: [false; 7], dates: HashSet::new() };
        let weekend = if gantt.weekend.as_deref().is_some_and(|day| day.trim().eq_ignore_ascii_case("friday")) { [5, 6] } else { [6, 0] };
        for token in &gantt.excludes {
            match token.trim().to_ascii_lowercase().as_str() {
                "weekends" => {
                    excludes.weekdays[weekend[0]] = true;
                    excludes.weekdays[weekend[1]] = true;
                }
                "sunday" => excludes.weekdays[0] = true,
                "monday" => excludes.weekdays[1] = true,
                "tuesday" => excludes.weekdays[2] = true,
                "wednesday" => excludes.weekdays[3] = true,
                "thursday" => excludes.weekdays[4] = true,
                "friday" => excludes.weekdays[5] = true,
                "saturday" => excludes.weekdays[6] = true,
                _ => {
                    excludes.dates.insert(parse_datetime_bound(token, gantt.date_format.as_deref())?.floor() as i64);
                }
            }
        }
        // Otherwise stretched_end advances the cursor and end in lockstep forever.
        (!excludes.weekdays.iter().all(|day| *day)).then_some(excludes)
    }

    fn duration(&self, start: f64, days: f64, steps: &mut usize) -> Option<f64> {
        if !days.is_finite() || !(0.0..=MAX_GANTT_DAYS).contains(&days) {
            return None;
        }
        if days < 1.0 || (!self.weekdays.iter().any(|day| *day) && self.dates.is_empty()) {
            return Some(days);
        }
        let first = start.round() as i64;
        let mut end = first.checked_add(days.floor() as i64)?;
        let mut day = first.checked_add(1)?;
        while day <= end {
            *steps += 1;
            if *steps > MAX_GANTT_EXCLUDE_STEPS || (end - first) as f64 > MAX_GANTT_DAYS {
                return None;
            }
            let weekday = (day + 4).rem_euclid(7) as usize;
            if self.weekdays[weekday] || self.dates.contains(&day) {
                end = end.checked_add(1)?;
            }
            day = day.checked_add(1)?;
        }
        Some(end as f64 - start + (days - days.floor()))
    }
}

/// Use the dependency's dateFormat field ordering and include every time component. Restrict
/// fields to valid calendar/clock ranges before civil-date arithmetic; the dependency accepts
/// overflowed components as enormous offsets. Unsupported/invalid dates fall back to code.
fn parse_datetime_bound(text: &str, date_format: Option<&str>) -> Option<f64> {
    let numbers: Vec<i64> = text
        .split(|c: char| !c.is_ascii_digit())
        .filter(|part| !part.is_empty())
        .map(|part| part.parse().ok())
        .collect::<Option<Vec<_>>>()?;
    let order = date_field_order(date_format.unwrap_or("YYYY-MM-DD"));
    let date_fields = order.iter().filter(|field| **field <= 2).count();
    let min_required = if date_fields > 0 { date_fields } else { order.len() };
    if numbers.len() < min_required || numbers.len() > order.len() {
        return None;
    }
    let mut fields = [0i64, 1, 1, 0, 0, 0, 0];
    for (&field, &value) in order.iter().zip(&numbers) {
        fields[field as usize] = value;
    }
    let [year, month, day, hour, minute, second, milli] = fields;
    if !(0..=9999).contains(&year) || !(1..=12).contains(&month) || !(0..24).contains(&hour)
        || !(0..60).contains(&minute) || !(0..60).contains(&second) || !(0..1000).contains(&milli)
    {
        return None;
    }
    let leap = year % 4 == 0 && (year % 100 != 0 || year % 400 == 0);
    let month_days = [31, if leap { 29 } else { 28 }, 31, 30, 31, 30, 31, 31, 30, 31, 30, 31];
    if !(1..=month_days[(month - 1) as usize]).contains(&day) {
        return None;
    }
    let fraction = hour as f64 / 24.0 + minute as f64 / 1440.0 + second as f64 / 86_400.0 + milli as f64 / 86_400_000.0;
    Some(days_from_civil_bound(year, month, day) as f64 + fraction)
}

/// Field order implied by a `dateFormat`: 0 year, 1 month, 2 day, 3 hour, 4 minute, 5 second,
/// 6 millisecond, sorted by where each token first appears. Mirrors the renderer's parser.
fn date_field_order(format: &str) -> Vec<u8> {
    let candidates = [
        (format.find(['Y', 'y']), 0u8),
        (format.find('M'), 1),
        (format.find(['D', 'd']), 2),
        (format.find(['H', 'h']), 3),
        (format.find('m'), 4),
        (format.find('s'), 5),
        (format.find('S'), 6),
    ];
    let has_full_date = candidates[0].0.is_some() && candidates[1].0.is_some() && candidates[2].0.is_some();
    let has_time = candidates[3..].iter().any(|(position, _)| position.is_some());
    if !has_full_date && !has_time {
        return vec![0, 1, 2];
    }
    let mut present: Vec<(usize, u8)> = candidates.into_iter().filter_map(|(position, field)| position.map(|at| (at, field))).collect();
    present.sort_by_key(|(at, _)| *at);
    present.into_iter().map(|(_, field)| field).collect()
}

/// Days from 1970-01-01 for a proleptic-Gregorian date (Howard Hinnant's `days_from_civil`),
/// matching the renderer's civil-date arithmetic so the bound reads the same span it will draw.
fn days_from_civil_bound(year: i64, month: i64, day: i64) -> i64 {
    let year = if month <= 2 { year - 1 } else { year };
    let era = (if year >= 0 { year } else { year - 399 }) / 400;
    let year_of_era = year - era * 400;
    let day_of_year = (153 * (if month > 2 { month - 3 } else { month + 9 }) + 2) / 5 + day - 1;
    let day_of_era = year_of_era * 365 + year_of_era / 4 - year_of_era / 100 + day_of_year;
    era * 146097 + day_of_era - 719468
}

/// Block grid geometry sanity, recursively through composite groups.
fn block_within_bounds(block: &mermaid_svg::ast::BlockDiagram) -> bool {
    fn items_ok(items: &[mermaid_svg::ast::BlockItem]) -> bool {
        items.iter().all(|item| match item {
            mermaid_svg::ast::BlockItem::Block(block) => block.span <= MAX_BLOCK_COLUMNS,
            mermaid_svg::ast::BlockItem::Space(columns) => *columns <= MAX_BLOCK_COLUMNS,
            mermaid_svg::ast::BlockItem::Group(group) => {
                group.columns.unwrap_or(3) <= MAX_BLOCK_COLUMNS && group.span <= MAX_BLOCK_COLUMNS && items_ok(&group.items)
            }
            mermaid_svg::ast::BlockItem::Edge(_) => true,
            _ => true,
        })
    }
    block.columns.unwrap_or(3) <= MAX_BLOCK_COLUMNS && items_ok(&block.items)
}

/// The Athas colours a diagram is drawn with, as the hex strings Mermaid's theme reads.
struct Palette {
    bg: String,
    fg: String,
    muted: String,
    node: String,
    stroke: String,
}

impl Palette {
    /// A Mermaid theme on the appearance's base, recoloured to sit on the document's background
    /// with the same foreground, nodes and rules as the rest of the surface.
    fn theme(&self, dark: bool) -> mermaid_svg::Theme {
        let mut theme = if dark { mermaid_svg::Theme::dark() } else { mermaid_svg::Theme::default() };
        theme.bg = self.bg.clone().into();
        theme.fg = self.fg.clone().into();
        theme.fg_muted = self.muted.clone().into();
        theme.flow_node_fill = self.node.clone().into();
        theme.flow_node_stroke = self.stroke.clone().into();
        theme.flow_edge_stroke = self.muted.clone().into();
        theme.flow_label_bg = self.bg.clone().into();
        theme.flow_cluster_fill = self.node.clone().into();
        theme.flow_cluster_stroke = self.stroke.clone().into();
        theme.arrow_stroke = self.muted.clone().into();
        theme.actor_fill = self.node.clone().into();
        theme.actor_stroke = self.stroke.clone().into();
        theme.lifeline = self.stroke.clone().into();
        theme.note_fill = self.node.clone().into();
        theme.note_stroke = self.stroke.clone().into();
        theme.activation_fill = self.node.clone().into();
        theme.activation_stroke = self.stroke.clone().into();
        theme.frame_label_fill = self.node.clone().into();
        theme
    }
}

/// Every input that changes the drawn SVG: the source and each palette colour the theme reads.
fn cache_key(source: &str, palette: &Palette, dark: bool) -> u64 {
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    source.hash(&mut hasher);
    dark.hash(&mut hasher);
    palette.bg.hash(&mut hasher);
    palette.fg.hash(&mut hasher);
    palette.muted.hash(&mut hasher);
    palette.node.hash(&mut hasher);
    palette.stroke.hash(&mut hasher);
    hasher.finish()
}

fn hex(color: Hsla) -> String {
    let c = color.to_rgb();
    format!("#{:02x}{:02x}{:02x}", (c.r * 255.).round() as u8, (c.g * 255.).round() as u8, (c.b * 255.).round() as u8)
}

/// A shared slot, retained from admission through completion. Outer None means pending; inner
/// None means a completed failure. A fence holds the slot even when the shared LRU evicts it.
#[derive(Default)]
struct DiagramResult {
    image: Mutex<Option<Option<Arc<Image>>>>,
}

enum Entry {
    Queued { source: String, theme: mermaid_svg::Theme, result: Arc<DiagramResult> },
    Rendering(Arc<DiagramResult>),
    Ready(Arc<DiagramResult>),
}

/// Every admitted request returns a handle, including pending work. This lets a UI element keep
/// its result alive even if more than MAX_READY jobs finish before it next renders.
enum Request {
    Done(Arc<DiagramResult>),
    Pending(Arc<DiagramResult>),
    Deferred,
    Admitted(Arc<DiagramResult>),
}

#[derive(Default)]
struct Cache {
    entries: HashMap<u64, Entry>,
    /// Weak lookups share active results after LRU eviction. Dead lookups are pruned on finish;
    /// they own neither images nor source strings and cannot extend an element's lifetime.
    retained: HashMap<u64, Weak<DiagramResult>>,
    ready_order: VecDeque<u64>,
    ready_count: usize,
    queued: VecDeque<u64>,
    rendering: usize,
}

impl Cache {
    fn request(&mut self, key: u64, source: &str, theme: &mermaid_svg::Theme) -> Request {
        match self.entries.get(&key) {
            Some(Entry::Ready(result)) => {
                let result = result.clone();
                self.touch_ready(key);
                return Request::Done(result);
            }
            Some(Entry::Queued { result, .. }) | Some(Entry::Rendering(result)) => return Request::Pending(result.clone()),
            None => {}
        }
        if let Some(result) = self.retained.get(&key).and_then(Weak::upgrade) {
            return Request::Done(result);
        }
        if self.queued.len() >= MAX_QUEUED {
            return Request::Deferred;
        }
        let result = Arc::new(DiagramResult::default());
        self.retained.insert(key, Arc::downgrade(&result));
        self.entries.insert(key, Entry::Queued { source: source.to_string(), theme: theme.clone(), result: result.clone() });
        self.queued.push_back(key);
        Request::Admitted(result)
    }

    /// A result someone already asked for, without asking for it.
    fn existing(&mut self, key: u64) -> Option<Arc<DiagramResult>> {
        match self.entries.get(&key) {
            Some(Entry::Ready(result)) => {
                let result = result.clone();
                self.touch_ready(key);
                Some(result)
            }
            Some(Entry::Queued { result, .. } | Entry::Rendering(result)) => Some(result.clone()),
            None => self.retained.get(&key).and_then(Weak::upgrade),
        }
    }

    fn touch_ready(&mut self, key: u64) {
        if let Some(position) = self.ready_order.iter().position(|queued| *queued == key) {
            self.ready_order.remove(position);
        }
        self.ready_order.push_back(key);
    }

    fn next_job(&mut self) -> Option<(u64, String, mermaid_svg::Theme)> {
        if self.rendering >= MAX_RENDERING {
            return None;
        }
        let key = self.queued.pop_front()?;
        let Some(Entry::Queued { source, theme, result }) = self.entries.remove(&key) else { return None };
        self.entries.insert(key, Entry::Rendering(result));
        self.rendering += 1;
        Some((key, source, theme))
    }

    fn finish(&mut self, key: u64, image: Option<Arc<Image>>) {
        let Some(Entry::Rendering(result)) = self.entries.remove(&key) else { return };
        *result.image.lock().unwrap() = Some(image);
        self.rendering -= 1;
        self.entries.insert(key, Entry::Ready(result));
        self.ready_order.push_back(key);
        self.ready_count += 1;
        while self.ready_count > MAX_READY {
            let Some(oldest) = self.ready_order.pop_front() else { break };
            if matches!(self.entries.get(&oldest), Some(Entry::Ready(_))) {
                self.entries.remove(&oldest);
                self.ready_count -= 1;
            }
        }
        self.retained.retain(|_, result| result.strong_count() > 0);
    }
}

fn lock_cache() -> MutexGuard<'static, Cache> {
    cache().lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

fn cache() -> &'static Mutex<Cache> {
    static CACHE: OnceLock<Mutex<Cache>> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(Cache::default()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::{InteractiveElement as _, ParentElement as _, Styled as _, div};

    #[test]
    fn renders_the_common_diagram_kinds_to_svg() {
        for source in [
            "flowchart LR\n  A[Start] --> B{Done?}\n  B -- yes --> C[Ship]\n  B -- no --> A",
            "sequenceDiagram\n  Alice->>Bob: Hello\n  Bob-->>Alice: Hi",
            "pie title Pets\n  \"Dogs\" : 3\n  \"Cats\" : 2",
            "classDiagram\n  Animal <|-- Dog\n  Animal : +int age",
            "stateDiagram-v2\n  [*] --> Idle\n  Idle --> Running",
        ] {
            let svg = mermaid_svg::render(source).unwrap();
            assert!(svg.starts_with("<svg"), "expected an svg for {source:?}");
        }
    }

    #[test]
    fn a_fence_that_is_not_a_diagram_does_not_render() {
        assert!(mermaid_svg::render("this is not a mermaid diagram").is_err());
    }

    #[test]
    fn the_theme_follows_the_appearance() {
        let palette = Palette { bg: "#101014".into(), fg: "#e6e6e9".into(), muted: "#9a9aa2".into(), node: "#1c1c22".into(), stroke: "#3a3a44".into() };
        assert_eq!(palette.theme(true).bg, "#101014");
        assert_eq!(palette.theme(false).fg, "#e6e6e9");
        assert_eq!(palette.theme(true).flow_node_fill, "#1c1c22");
    }

    #[test]
    fn a_hostile_packet_range_is_rejected_before_layout() {
        let theme = mermaid_svg::Theme::default();
        // Huge bit address space: rejected by the parsed-diagram bounds, never laid out.
        assert!(render_guarded("packet-beta\n4294967295: \"field\"", &theme).is_none());
        // A comment on the header must not hide the packet from the bounds.
        assert!(render_guarded("packet-beta %% comment\n0-1000000000: \"field\"", &theme).is_none());
        // Frontmatter row width widens the loop past the field ranges; still rejected.
        assert!(render_guarded("---\nconfig:\n  packet:\n    bitsPerRow: 1000000000\n---\npacket-beta\n0: \"field\"", &theme).is_none());
        // A small packet, and a title containing a colon, are accepted.
        assert!(render_guarded("packet-beta\n0-15: \"Source\"\n16-31: \"Dest\"", &theme).is_some());
        assert!(render_guarded("packet-beta\ntitle TCP: header\n0-15: \"field\"", &theme).is_some());
        // A relative width that overflows the parser's u32 cursor: contained by the guard in
        // debug, rejected by the bounds in release; never laid out either way.
        assert!(render_guarded("packet-beta\n0-1: \"a\"\n+4294967295: \"b\"", &theme).is_none());
    }

    #[test]
    fn a_hostile_gantt_span_is_rejected_before_layout() {
        let theme = mermaid_svg::Theme::default();
        // A billion-day duration, and a span across millennia, never reach the per-day loops.
        assert!(render_guarded("gantt\n dateFormat YYYY-MM-DD\n tickInterval 1day\n Task : 2026-01-01, 1000000000d", &theme).is_none());
        assert!(render_guarded("gantt\n dateFormat YYYY-MM-DD\n Task : 0001-01-01, 9999-12-31", &theme).is_none());
        // A normal chart renders, in the default and a custom date format alike.
        assert!(render_guarded("gantt\n dateFormat YYYY-MM-DD\n section S\n Task : 2026-01-01, 3d", &theme).is_some());
        assert!(render_guarded("gantt\n dateFormat DD.MM.YYYY\n section S\n Task : 01.01.2026, 2d", &theme).is_some());
        assert!(render_guarded("gantt\n dateFormat DD.MM.YYYY\n Task : 01.01.0001, 31.12.9999", &theme).is_none());
    }

    #[test]
    fn gantt_datetime_components_cannot_bypass_the_span_limit() {
        // Validate without rendering: these previously requested billions of axis ticks.
        for (format, date) in [
            ("YYYY-MM-DD HH:mm", "2026-01-01 24000000000:00"),
            ("YYYY-MM-DD HH:mm", "2026-01-01 00:1440000000000"),
            ("YYYY-MM-DD HH:mm:ss", "2026-01-01 00:00:86400000000000"),
            ("YYYY-MM-DD HH:mm:ss.SSS", "2026-01-01 00:00:00.86400000000000000"),
            ("YYYY-MM-DD", "9223372036854775807-01-01"),
        ] {
            let source = format!("gantt\n dateFormat {format}\n tickInterval 1day\n A : 2026-01-01, 1d\n B : {date}, 1d");
            let (diagram, meta) = mermaid_svg::parse_with_meta(&source).unwrap();
            assert!(!diagram_within_bounds(&diagram, &meta), "accepted {date}");
        }
        let source = "gantt\n dateFormat YYYY-MM-DD HH:mm:ss.SSS\n A : 2026-01-01 23:59:59.999, 1h\n B : 2026-01-02 01:00:00.001, 2h";
        assert!(render_guarded(source, &mermaid_svg::Theme::default()).is_some());
    }

    #[test]
    fn gantt_datetimes_validate_calendar_and_clock_fields() {
        let format = Some("YYYY-MM-DD HH:mm:ss.SSS");
        let expected = 12.0 / 24.0 + 34.0 / 1440.0 + 56.0 / 86_400.0 + 789.0 / 86_400_000.0;
        assert_eq!(parse_datetime_bound("1970-01-01 12:34:56.789", format), Some(expected));
        assert_eq!(parse_datetime_bound("12:00", Some("HH:mm")), Some(days_from_civil_bound(0, 1, 1) as f64 + 0.5));
        assert!(parse_datetime_bound("2024-02-29", None).is_some());
        for date in [
            "2026-02-29", "2024-02-30", "2026-00-01", "2026-13-01", "2026-01-00", "2026-01-32", "10000-01-01",
            "1970-01-01 24:00:00.000", "1970-01-01 00:60:00.000", "1970-01-01 00:00:60.000", "1970-01-01 00:00:00.1000",
        ] {
            assert!(parse_datetime_bound(date, format).is_none(), "accepted invalid datetime {date}");
        }
    }

    #[test]
    fn gantt_span_includes_implicit_and_unresolved_dependency_starts() {
        for first in ["1d", "after missing, 1d", "until future"] {
            for date in ["2026-01-01", "2740000-01-01"] {
                let source = format!("gantt\n dateFormat YYYY-MM-DD\n tickInterval 1day\n A : {first}\n B : {date}, 1d");
                let (diagram, meta) = mermaid_svg::parse_with_meta(&source).unwrap();
                assert!(!diagram_within_bounds(&diagram, &meta), "ignored epoch start: {first}");
            }
        }
        let theme = mermaid_svg::Theme::default();
        assert!(render_guarded("gantt\n A : 1d\n B : 2d", &theme).is_some());
        assert!(render_guarded("gantt\n A : a, 2026-01-01, 1d\n B : after a, 2d\n C : after missing, 1d", &theme).is_some());
    }

    #[test]
    fn excludes_covering_every_weekday_are_rejected() {
        let theme = mermaid_svg::Theme::default();
        // All seven weekdays excluded makes the renderer's working-day stretch loop forever.
        assert!(render_guarded("gantt\n dateFormat YYYY-MM-DD\n excludes sunday, monday, tuesday, wednesday, thursday, friday, saturday\n section S\n T : 2026-01-01, 1d", &theme).is_none());
        assert!(render_guarded("gantt\n dateFormat YYYY-MM-DD\n excludes weekends, monday, tuesday, wednesday, thursday, friday\n section S\n T : 2026-01-01, 1d", &theme).is_none());
        // Six excluded days stretch a duration sevenfold; the bound accounts for the stretch.
        assert!(render_guarded("gantt\n dateFormat YYYY-MM-DD\n excludes monday, tuesday, wednesday, thursday, friday, saturday\n section S\n T : 2026-01-01, 600d", &theme).is_none());
        assert!(render_guarded("gantt\n dateFormat YYYY-MM-DD\n excludes monday, tuesday, wednesday, thursday, friday, saturday\n section S\n T : 2026-01-01, 400d", &theme).is_some());
        // An ordinary weekend-excluded chart still renders.
        assert!(render_guarded("gantt\n dateFormat YYYY-MM-DD\n excludes weekends\n section S\n T : 2026-01-01, 10d", &theme).is_some());
    }

    #[test]
    fn gantt_resolves_parallel_tasks_and_dependency_fallbacks() {
        let mut source = String::from("gantt\n dateFormat YYYY-MM-DD\n");
        // Parallel tasks must not be summed into a fictitious centuries-long project.
        for index in 0..MAX_GANTT_TASKS {
            source.push_str(&format!(" T{index} : 2026-01-01, 100d\n"));
        }
        let (diagram, meta) = mermaid_svg::parse_with_meta(&source).unwrap();
        assert!(diagram_within_bounds(&diagram, &meta));
        let source = "gantt\n A : a, 2026-01-01, 1d\n B : b, 2026-01-03, 1d\n C : after a b, 1d\n D : after missing, 1d\n E : until unknown\n F : 2026-01-07, until a";
        assert!(render_guarded(source, &mermaid_svg::Theme::default()).is_some());
    }

    #[test]
    fn gantt_bounds_explicit_excluded_dates_and_total_stretch_work() {
        let source = "gantt\n dateFormat YYYY-MM-DD\n excludes 2026-01-02, 2026-01-03\n T : 2026-01-01, 3659d";
        let (diagram, meta) = mermaid_svg::parse_with_meta(source).unwrap();
        assert!(!diagram_within_bounds(&diagram, &meta));
        let mut source = String::from("gantt\n dateFormat YYYY-MM-DD\n excludes weekends\n");
        for index in 0..400 {
            source.push_str(&format!(" T{index} : 2026-01-01, 100d\n"));
        }
        let (diagram, meta) = mermaid_svg::parse_with_meta(&source).unwrap();
        assert!(!diagram_within_bounds(&diagram, &meta), "unbounded aggregate exclusion scans");
    }

    #[test]
    fn a_hostile_radar_ring_count_is_rejected() {
        let theme = mermaid_svg::Theme::default();
        assert!(render_guarded("radar-beta\n axis A, B\n curve c{1, 2}\n ticks 4294967295", &theme).is_none());
        assert!(render_guarded("radar-beta\n axis A, B\n curve c{1, 2}\n ticks 4", &theme).is_some());
    }

    #[test]
    fn oversized_block_geometry_is_rejected() {
        let theme = mermaid_svg::Theme::default();
        assert!(render_guarded("block-beta\n columns 1000000000\n a", &theme).is_none());
        assert!(render_guarded("block-beta\n columns 3\n a b c", &theme).is_some());
    }

    #[test]
    fn oversized_source_is_rejected_before_layout() {
        assert!(!source_within_bounds(&"flowchart LR\n".repeat(MAX_SOURCE_LINES + 1)));
        assert!(!source_within_bounds(&"x".repeat(MAX_SOURCE_BYTES + 1)));
        assert!(source_within_bounds("flowchart LR\n  A --> B"));
    }

    #[test]
    fn a_flowchart_that_multiplies_its_edges_is_rejected() {
        let theme = mermaid_svg::Theme::default();
        let names = |prefix: &str, count: usize| (0..count).map(|index| format!("{prefix}{index}")).collect::<Vec<_>>().join(" & ");
        // 3 KB of text, 90,000 edges: minutes of layout.
        assert!(render_guarded(&format!("flowchart LR\n{} --> {}", names("a", 300), names("b", 300)), &theme).is_none());
        assert!(render_guarded(&format!("flowchart LR\n{} --> {}", names("a", 30), names("b", 30)), &theme).is_none());
        assert!(render_guarded(&format!("flowchart LR\n{} --> {}", names("a", 5), names("b", 5)), &theme).is_some());
    }

    #[test]
    fn deeply_nested_subgraphs_cannot_overflow_the_stack() {
        let theme = mermaid_svg::Theme::default();
        let nested = |depth: usize| {
            let open: String = (0..depth).map(|index| format!("subgraph s{index}\n a{index}\n")).collect();
            format!("flowchart LR\n{open}{}", "end\n".repeat(depth))
        };
        assert!(render_guarded(&nested(MAX_SUBGRAPHS), &theme).is_some());
        // An overflow here would end the test process, not fail the assertion.
        assert!(render_guarded(&nested(MAX_SUBGRAPHS + 1), &theme).is_none());
    }

    #[test]
    fn the_cache_key_follows_every_palette_colour() {
        let base = Palette { bg: "#101014".into(), fg: "#e6e6e9".into(), muted: "#9a9aa2".into(), node: "#1c1c22".into(), stroke: "#3a3a44".into() };
        let mut muted_changed = Palette { bg: base.bg.clone(), fg: base.fg.clone(), muted: "#ffffff".into(), node: base.node.clone(), stroke: base.stroke.clone() };
        assert_ne!(cache_key("flowchart LR\n A-->B", &base, true), cache_key("flowchart LR\n A-->B", &muted_changed, true));
        muted_changed.muted = base.muted.clone();
        assert_eq!(cache_key("flowchart LR\n A-->B", &base, true), cache_key("flowchart LR\n A-->B", &muted_changed, true));
    }

    #[test]
    fn a_diagram_is_scheduled_once_until_it_finishes() {
        let theme = mermaid_svg::Theme::default();
        let mut cache = Cache::default();
        assert!(matches!(cache.request(1, "s", &theme), Request::Admitted(_)));
        assert!(matches!(cache.request(1, "s", &theme), Request::Pending(_)));
        assert_eq!(cache.queued.len(), 1);
        let (key, _, _) = cache.next_job().unwrap();
        assert_eq!(key, 1);
        // Still not rescheduled while rendering.
        assert!(matches!(cache.request(1, "s", &theme), Request::Pending(_)));
        cache.finish(1, None);
        assert!(matches!(cache.request(1, "s", &theme), Request::Done(_)));
        assert!(cache.queued.is_empty());
    }

    #[test]
    fn failed_renders_are_cached_not_retried() {
        let theme = mermaid_svg::Theme::default();
        let mut cache = Cache::default();
        let Request::Admitted(retained) = cache.request(1, "s", &theme) else { panic!("expected admission") };
        let (key, _, _) = cache.next_job().unwrap();
        cache.finish(key, None);
        for _ in 0..10 {
            let Request::Done(result) = cache.request(1, "s", &theme) else { panic!("retried failure") };
            assert!(Arc::ptr_eq(&retained, &result));
            assert!(matches!(*result.image.lock().unwrap(), Some(None)));
        }
        assert!(cache.queued.is_empty());
        assert_eq!(cache.rendering, 0);
    }

    #[test]
    fn the_queue_and_concurrency_are_bounded() {
        let theme = mermaid_svg::Theme::default();
        let mut cache = Cache::default();
        for key in 0..1000u64 {
            let _ = cache.request(key, "s", &theme);
        }
        assert!(cache.queued.len() <= MAX_QUEUED);
        assert_eq!(cache.rendering, 0);
        let mut started = 0;
        while cache.next_job().is_some() {
            started += 1;
        }
        assert_eq!(started, MAX_RENDERING);
        assert_eq!(cache.rendering, MAX_RENDERING);
        assert!(cache.next_job().is_none());
    }

    #[test]
    fn queued_and_rendering_entries_are_never_evicted() {
        let theme = mermaid_svg::Theme::default();
        let mut cache = Cache::default();
        for key in 0..MAX_READY as u64 {
            let _ = cache.request(key, "s", &theme);
            let (taken, _, _) = cache.next_job().unwrap();
            cache.finish(taken, None);
        }
        assert_eq!(cache.ready_count, MAX_READY);
        // Two in flight: one rendering, one still queued.
        let _ = cache.request(9000, "s", &theme);
        let _ = cache.request(9001, "s", &theme);
        let _ = cache.request(9002, "s", &theme);
        let _ = cache.request(9003, "s", &theme);
        let (rendering, _, _) = cache.next_job().unwrap();
        assert_eq!(rendering, 9000);
        let (second, _, _) = cache.next_job().unwrap();
        assert_eq!(second, 9001);
        let (third, _, _) = cache.next_job().unwrap();
        assert_eq!(third, 9002);
        // Completing more results forces eviction, which must skip both in-flight states.
        cache.finish(9000, None);
        cache.finish(9001, None);
        assert!(matches!(cache.entries.get(&9002), Some(Entry::Rendering(_))));
        assert!(matches!(cache.entries.get(&9003), Some(Entry::Queued { .. })));
        assert!(cache.ready_count <= MAX_READY);
        assert!(!cache.entries.contains_key(&0), "least-recently-used result evicted");
    }

    #[test]
    fn completed_results_evict_least_recently_used() {
        let theme = mermaid_svg::Theme::default();
        let mut cache = Cache::default();
        for key in 0..MAX_READY as u64 {
            let _ = cache.request(key, "s", &theme);
            let (taken, _, _) = cache.next_job().unwrap();
            cache.finish(taken, None);
        }
        // Touching key 0 makes key 1 the least recently used.
        assert!(matches!(cache.request(0, "s", &theme), Request::Done(_)));
        let _ = cache.request(MAX_READY as u64, "s", &theme);
        let (taken, _, _) = cache.next_job().unwrap();
        cache.finish(taken, None);
        assert!(cache.entries.contains_key(&0));
        assert!(!cache.entries.contains_key(&1));
        assert!(cache.entries.contains_key(&(MAX_READY as u64)));
    }

    #[test]
    fn a_document_exceeding_capacity_settles_without_repeated_renders() {
        let theme = mermaid_svg::Theme::default();
        for count in [MAX_READY + 1, 511, 1024] {
            for successful in [false, true] {
                let mut cache = Cache::default();
                // Like DiagramView, retain each slot from its first admitted request, before
                // completion. The LRU may evict results before the element next gets a frame.
                let mut retained = HashMap::new();
                let mut started = vec![0; count];
                let image = successful.then(|| Arc::new(Image::from_bytes(ImageFormat::Svg, b"<svg xmlns='http://www.w3.org/2000/svg' width='1' height='1'/>".to_vec())));
                for _ in 0..60 {
                    for key in 0..count {
                        match cache.request(key as u64, "flowchart LR\n A-->B", &theme) {
                            Request::Done(result) | Request::Pending(result) | Request::Admitted(result) => {
                                if let Some(previous) = retained.insert(key, result.clone()) {
                                    assert!(Arc::ptr_eq(&previous, &result));
                                }
                            }
                            Request::Deferred => {}
                        }
                    }
                    // Finish each admitted batch before drawing again, including failed renders.
                    while let Some((key, _, _)) = cache.next_job() {
                        started[key as usize] += 1;
                        cache.finish(key, image.clone());
                    }
                }
                assert!(started.iter().all(|count| *count == 1), "render counts: {started:?}");
                assert_eq!(retained.len(), count);
                for result in retained.values() {
                    let result = result.image.lock().unwrap();
                    assert!(result.is_some());
                    assert_eq!(result.as_ref().unwrap().is_some(), successful);
                }
                assert!(cache.queued.is_empty());
                assert_eq!(cache.rendering, 0);
                assert_eq!(cache.ready_count, MAX_READY);
                // Closing those elements releases evicted results; the weak index is pruned
                // on the next completion and the shared cache remains bounded.
                retained.clear();
                let _ = cache.request(100_000, "s", &theme);
                let (key, _, _) = cache.next_job().unwrap();
                cache.finish(key, None);
                assert_eq!(cache.retained.len(), MAX_READY);
            }
        }
    }

    #[test]
    fn a_document_within_capacity_renders_each_diagram_once() {
        let theme = mermaid_svg::Theme::default();
        let mut cache = Cache::default();
        let keys: Vec<u64> = (0..200).collect();
        let mut spawned = 0;
        // Many redraws of a document whose diagrams all fit the cache: each renders exactly once.
        for _ in 0..50 {
            for &key in &keys {
                let _ = cache.request(key, "flowchart LR\n A-->B", &theme);
            }
            while let Some((taken, _, _)) = cache.next_job() {
                spawned += 1;
                cache.finish(taken, None);
            }
        }
        assert_eq!(spawned, keys.len());
        assert_eq!(cache.ready_count, keys.len());
        assert!(cache.queued.is_empty());
    }

    struct Fence(&'static str);

    impl gpui::Render for Fence {
        fn render(&mut self, _: &mut Window, _: &mut gpui::Context<Self>) -> impl IntoElement {
            let code = div().debug_selector(|| "code".into()).size_full().into_any_element();
            div().size_full().child(diagram("fence", self.0, code, |_, _| div().debug_selector(|| "picture".into()).size_full().into_any_element()))
        }
    }

    #[gpui::test]
    fn a_fence_being_written_is_drawn_once_it_stops_changing(cx: &mut gpui::TestAppContext) {
        cx.executor().allow_parking();
        cx.update(|cx| theme::init(cx, None, theme::Appearance::Dark, false));
        let (fence, cx) = cx.add_window_view(|_, _| Fence("flowchart LR\n A"));
        let renders = || lock_cache().entries.len();
        for source in ["flowchart LR\n A --", "flowchart LR\n A --> B", "flowchart LR\n A --> B\n B --> C"] {
            cx.executor().advance_clock(SETTLE / 2);
            fence.update(cx, |fence, cx| {
                fence.0 = source;
                cx.notify();
            });
            cx.run_until_parked();
        }
        assert_eq!(renders(), 0, "a fence still being written was rendered");
        assert!(cx.debug_bounds("code").is_some());

        cx.executor().advance_clock(SETTLE);
        cx.run_until_parked();
        assert_eq!(renders(), 1);
        assert!(cx.debug_bounds("picture").is_some());

        // The next change keeps the picture up until its successor is known, here to be none.
        fence.update(cx, |fence, cx| {
            fence.0 = "not a diagram";
            cx.notify();
        });
        cx.run_until_parked();
        assert!(cx.debug_bounds("picture").is_some());
        cx.executor().advance_clock(SETTLE);
        cx.run_until_parked();
        assert!(cx.debug_bounds("code").is_some());
        assert!(cx.debug_bounds("picture").is_none());
    }
}
