# Athas: working rules

Athas is a native Rust app built on GPUI for desktop. Work happens on the `gpui` branch;
`main` still holds the old React/TypeScript/Tauri app, kept for reference.

- `crates/`: the app, every crate of it, in one workspace with one `Cargo.lock`.
- Every crate is declared once in the root `[workspace.dependencies]`, and so is any outside
  dependency more than one crate uses; crates take them with `<name>.workspace = true` (adding
  features locally), so every crate builds the same version. (A few, such as `tokio`, `dirs` and
  `base64`, are still per crate: the crates ask for different majors or default features.)
- `extensions/official/`: the extension manifests (read by `crates/extensions`,
  `crates/lsp_client` and `crates/agent_ui`, and by tests).

Working notes live in `.notes/`, untracked (excluded in `.git/info/exclude`): remaining work and
test findings (`REMAINING.md`, `BUGS.md`, `BUGHUNT.md`), the task log (`WORKLOG.md`), port status
(`PORTING.md`, regenerate with `python3 .notes/scripts/porting.py`), the file-by-file audits
(`audits/`) and `visual-parity.md`. `.notes/scripts/disk.sh` reports and sweeps the build caches:
`target/` grows by GBs per build and cargo never collects the dead artifacts, so sweep instead of
`cargo clean` (a sweep keeps the newest artifacts; a clean costs a cold rebuild). Most of the
dead weight is the fingerprint directories under `target/debug/build` and the old incremental
sessions, which `cargo sweep` does not know about; `disk.sh sweep` prunes those too (and
`disk.sh prune` does only that, skipping itself while a build is running).

## Iteration loop (the user tests the running app)

**The app restarts itself.** `.notes/scripts/watch.sh` runs `cargo watch`: it kills the running
app, rebuilds and relaunches on every change under `crates/` or `extensions/`. Check it
is up at the start of a session (`pgrep -f cargo-watch`); if it is not, start it and leave it
running for the rest of the session:

```
nohup .notes/scripts/watch.sh > /tmp/athas-watch.log 2>&1 &
```

So do not run `cargo run -p athas` yourself, and do not ask the user to restart: the window they
are looking at is already the current code. Read `/tmp/athas-watch.log` for build errors and
panics, in place of a run log of your own.

Keep the loop short. For a UI change the user asked for:

1. Edit.
2. `cargo check -p <crate>` for the crate you changed. The watcher shares one `target/`, so a
   check queues behind a rebuild in flight rather than doubling the GBs.
3. Nothing: the watcher has already put the change on screen.

Run the slower checks once per batch, not after every edit:
- `cargo test -p <crate> --lib` for the crates you touched.
- A look at the change when it is visual: `athas-cli dev screenshot` of the running window (see
  the dev bridge below), or a headless snapshot (`cargo run -p ai_snapshot -- out.png dark session
  1280 820`, or `athas_snapshot`) for a state with fixture data. Look at the PNG.

Batch the user's feedback: do every item of a message before the watcher's rebuild settles, so
the user sees one new window rather than one per edit.

Don't spawn subagents for this kind of interactive UI work: they share `target/`, wait on each
other's build lock, and one agent's half-finished edit breaks the other's build. Do it yourself.

## Seeing the running app (the dev bridge)

A development build started with the dev bridge answers `athas-cli dev …` on its local socket: it
screenshots the window that is open, takes synthetic pointer and key input, runs a command by its
id, and records a GIF. Check a UI change with it yourself, in the window the user is looking at,
before asking them to look.

`.notes/scripts/watch.sh` already builds with the feature and starts the app with the variable
set, so the window in front of the user answers the bridge. To start one by hand:

```
cargo build -p athas -p cli --features athas/dev-bridge
ATHAS_DEV_BRIDGE=1 target/debug/athas
```

Then:

```
target/debug/athas-cli dev windows                        # which window, project and build
target/debug/athas-cli dev screenshot out.png --clip 0,0,520,420
target/debug/athas-cli dev describe --role button         # the controls: name, place, reachable
target/debug/athas-cli dev click --name "Open project…"   # or click 171,20; also hover, scroll, key, type
target/debug/athas-cli dev drag 170,198 170,96            # press, carry, let go; --hold keeps it down, `drop` lets go
target/debug/athas-cli dev command workbench.toggleDiagnostics
target/debug/athas-cli dev a11y                           # the accessibility tree a screen reader gets
target/debug/athas-cli dev wait --stable                  # until the window stops changing
target/debug/athas-cli dev run steps.json --record flow.gif
```

`athas-cli dev --help` lists the rest and the steps file. Act on a control by its name where it
has one: `describe` lists buttons, menu items, tabs, rows, inputs, checkboxes and switches with
where each is and whether a press would reach it. A name must pick out one control a press can
reach: a name shared by two reachable controls, or held only by controls under a menu, is refused
instead of guessed at. A control that `describe` does not list has no
name yet: give its element `.children(ui::inspect::mark(Role::…, || name))`, as `ui::Button`
does, or click it by coordinates. Coordinates are the window's logical pixels from its top left
corner; a screenshot is in device pixels, so divide what you read off it by the `scale` it
reports. A recording is scaled to at most 1280 wide, marks the synthetic pointer
and names the last key input at the bottom, and leaves `flow.first.png` and `flow.last.png`
beside it: look at both. Keep captures under
`.notes/captures/<scenario>/`.

What counts as having checked a change:

- `dev windows` first: the project is the one you mean, and `commit` is the build you mean.
- The step under test is done with real input (`click`, `key`, `type`, `drag`). `dev command`
  gets the window into position; it does not prove what a click does.
- A drag is carried out with the pointer down, so `drag … --hold` and a screenshot catch what
  the drop would land in; `drop` then lets go. Read the row's place from `describe` immediately
  before the drag: a list that sorts by recency moves under you.
- The same steps before the change and after it. For a bug, see it fail first.
- Look at every image you report on, and say what was real input, what was a shortcut, and what
  you did not check.

The window is the user's. Leave it as you found it (close the menu you opened), and do not type
into a session or a terminal. A capture shows their real projects and files, so it goes into a pull
request only when they say so; `athas_snapshot` renders the same UI from fixture data. The bridge is
compiled only with the `dev-bridge` feature and answers only with `ATHAS_DEV_BRIDGE=1`; neither
belongs in a shipped build.

## Every scrolling surface fades at its clipped edge

A list that runs past its box must say so. Whichever edge is hiding a row fades into the plane
behind it (`crates/ui/src/scroll_fade.rs`), and the fade goes flat the moment everything fits --
the scrollbar only shows while you are already scrolling, so the fade is the sign that there is
more. There is no surface this is optional on: a sidebar list, a settings page, a dialog body, a
menu, a popover, a log, a preview inside a card.

The fade rides with the scrollbar, so you get it by attaching the bar the usual way:

- a scrolling div: `.scrollbar(window, cx)` or `.scrollbar_with(&handle)`;
- a `uniform_list` or `list`, which cannot take a child: `ui::with_scrollbar(element, bar)`;
- `ui::ScrollArea`, which builds both itself.

Each has an `_on` twin that names the plane the surface sits on -- `scrollbar_on`,
`scrollbar_with_on`, `with_scrollbar_on`, `ScrollArea::plane` -- because the fade has to be the
colour behind it: `Plane::Content` (the default) for the editor and document areas,
`Plane::Page` for the sidebar and the panels on the chrome, `Plane::Overlay` for menus,
popovers, dialogs and the command surface. The wrong plane shows as a grey band at the edge.

With glass on, `Plane::Page` is a see-through tint, and a fade of it laid over the same tint
doubles into a dark stripe with a hard edge. So over a see-through plane a vertical edge draws a
hairline in the divider colour instead, and `faded_scroll_x` paints nothing: the strip fades its
items with `ui::side_fade_opacity` (see the centre's tabs). The helpers decide this themselves;
do not paint a gradient of `colors.window` or `colors.surface` by hand.

`ui::faded_scroll`, `faded_list_scroll` and `faded_uniform_scroll` wrap an element that already
has its bar elsewhere; `faded_scroll_x` is the sideways one, for a strip of tabs. Reading the
offset needs a `ScrollHandle`, so a surface with nowhere to keep one keeps it on its view (see
`MarkdownField::slash_scroll`) rather than going without.

Code blocks are the exception: they scroll sideways and a fade over them would dim the code.

## Every section opens with the same motion

A section that folds -- a box in the session rail, a panel's section, an accordion on a page, a
tool call in the transcript, a row in the Inbox -- opens through `ui::disclosure`
(`crates/ui/src/disclosure.rs`): the body grows to its own height and fades in over
`DISCLOSURE_MOTION`, and folds back the same way. Appearing between two frames reads as a
redraw; this reads as the section opening, and it is one movement everywhere.

Two halves, so a section whose rows cost something to build skips them while it is shut:

```rust
let amount = ui::disclosure_frame(id, open, window, cx);   // 0 shut, 1 open, between while moving
if amount > 0. {
    let body = /* build the rows */;
    column = column.children(ui::disclosure_body(id, amount, body, window, cx));
}
```

`ui::disclosure(id, open, body, window, cx)` is both at once, for a body that is already built;
`Accordion`, `AccordionItem` and `Collapsible` call it themselves. Both return an `Option`, so
give them to `children` rather than `child` -- a shut section must add no row and no gap to the
column it is in. The `id` has to be stable: the motion is kept under it between frames.

Not for a tree (the file tree, the outline, a diff's hunks): a row that unfolds other rows in a
virtualised list is not a section, and the list measures its own heights.

## Build from `crates/ui`, do not build beside it

Every piece of chrome the app draws already exists in `crates/ui`: `Button`, `Tab`, `Badge`,
`Icon`, `TextInput`, `Accordion`/`AccordionItem`, `EmptyState`, `AlertDialog`, `OpenMenu`,
`Tooltip`, `Card`, `Checkbox`, `Select`, the scroll helpers. Reach for one before writing a div.
`cargo run -p ui --example ui_gallery` draws them all: it is the catalogue, and it also shows how
each is meant to be used -- a count in an accordion's trigger is a `Badge`, not a styled `div`,
and copying the gallery is how a surface ends up looking like the rest of the app.

- **Use the component, then its options.** If something is nearly right, add the option to the
  component (`Tab::closable`, `Button::icon_size`, `InputAppearance::Search`) rather than
  rebuilding it locally. The next surface that needs it then gets it for free, and the first one
  cannot drift.
- **One shape per kind of thing.** A search field is a pill wherever it turns up; a tab is a
  pill; a control is `radius_md`. When a shape changes, change it in `crates/ui` and let every
  call site follow -- never style one view to match a screenshot.
- **Spacing is `metrics::space`**, radii and sizes are the other `metrics` constants, colours are
  `cx.theme().colors`. A literal `px(14.)` or a hand-mixed colour is how two surfaces that should
  match stop matching.
- **A control stands on the control ladder** (`metrics::control_xs/sm/md/lg` = 20/24/28/32) and
  takes its corner from its height (`metrics::control_radius`): 20 rounds at 4, 24 and 28 at 6,
  32 at 8, after Apple's rule that a corner belongs to the size of the thing it is on. `Button`
  and `Tabs` share one `SizeSpec`, so a chip is a button-shaped chip -- give a strip the size of
  the buttons it sits with (`TabsSize::Small` beside `ButtonSize::Small`, `Medium` for a page's
  own navigation). A pill is for the things that are capsules whatever their size: a search
  field, a badge, a document tab.
- A hand-rolled version of something `ui` has is a bug even when it looks right: it will not
  follow the next theme, token or shape change.
- A view that fills a workbench card (a tab's page, a session, a tool) fills itself with
  `.card_fill(cx)` (`ui::CardFill`), never `.bg(colors.background)`. GPUI clips children to a
  square, so a square fill shows past the card's rounded corner, an opaque corner over glass.

## GPUI re-entrancy (this crashed the app several times)

An entity can't be read or updated while it is being updated. These all panic
("already being updated" / "RefCell already mutably borrowed"):

- `view.read(cx)` / `view.update(cx, …)` on an entity from inside that entity's own `render`,
  its listeners, or anything they call synchronously. Pass `&self` data in instead.
- Reading a `ListState` (`viewport_bounds`, `bounds_for_item`, `is_scrolled_to_end`,
  `logical_scroll_top`, …) from inside that list's item callback or its scroll handler.
  Measure in `render` before the list lays out; defer scroll-handler work with `cx.defer`.
- Building menu rows with closures that `view.read(cx)` and calling them right away while the
  view is updating. Give the builder the data; read the entity only in callbacks that run later.

When the app crashes, read the backtrace from the run log (or
`~/Library/Logs/dev.athas.gpui/Athas.log`); find the first `panicked at` and its `crates/` frames.

## Accessibility

GPUI gives a screen reader a tree of the window, built only while an assistive technology is
attached. An element is in it when it has an id and a role; nothing else is.

- Build a control from `ui` where one fits: `Button`, the menu and its items, `Tab`,
  `SidebarListItem`, `FolderRow`, `Checkbox`, `Switch` and `TextInput` carry their role, name
  and state.
- A control drawn by hand needs `.id(…)`, `.role(gpui::Role::…)` and `.aria_label(…)` for its
  name: text children are not read out. Give it its state too (`aria_selected`, `aria_expanded`,
  `aria_toggled`). The name is what a person would call it; an element id is not a name, so a
  control with no label and no tooltip goes without one.
- Two elements with a role and the same id under the same parents panic a debug build while the
  tree is built ("Duplicate a11y node id"), and one of them is dropped without a word in a
  release build. Rows built in a loop take their index or key in the id.
- `athas-cli dev a11y` prints the tree of the running window, starting it as a screen reader
  would. Look at a new screen with it once: the controls are there under their names, and a
  duplicate id shows itself as the panic above. It does not tell how the screen sounds; that
  takes VoiceOver.

## Safety

- Commit only when the user asks; one commit per task. Never push without being asked: a tag
  push publishes a release. Prefer the Edit tool; check `git diff` after a scripted edit.
- Never run `tauri bundle`, `tauri signer`, `codesign` or `notarytool` (production signing keys
  are in the shell environment).
- The dev build uses its own data folder (`dev.athas.gpui`); it does not touch the Tauri app.
- Keep the `[profile.*]` settings in `Cargo.toml` unless the user agrees to a change.
