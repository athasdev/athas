# Athas: working rules

Athas is a native Rust app built on GPUI (desktop + wasm). Work happens on the `gpui` branch;
`main` still holds the old React/TypeScript/Tauri app, kept for reference.

- `crates/`: the app.
- `core/`: the original Athas Rust crates, a workspace of its own. Its members -- git, project,
  github, docker, wsl, browser, claude-ide, runtime, ... -- are the ones the app still uses by
  path; edit them here like any other code.
- `core/`'s excluded directories (`ai`, `lsp`, `terminal`, `remote`, `extensions`, `tooling`,
  `debugger`) are the Tauri-era originals the GPUI app has replaced, kept as the port's
  reference. Nothing builds them: they are out of the workspace so their `tauri -> gtk -> glib`
  tree stays out of `core/Cargo.lock`, where it drew a security alert for a dependency the app
  never ships. Read them; do not add a dependency on one.
- `extensions/official/`: the extension manifests (read by `crates/extensions`,
  `crates/lsp_client` and `crates/agent_ui`, and by tests).

Working notes live in `.notes/`, untracked (excluded in `.git/info/exclude`): remaining work and
test findings (`REMAINING.md`, `BUGS.md`, `BUGHUNT.md`), the task log (`WORKLOG.md`), port status
(`PORTING.md`, regenerate with `python3 .notes/scripts/porting.py`), the file-by-file audits
(`audits/`) and `visual-parity.md`. `.notes/scripts/disk.sh` reports and sweeps the build caches:
`target/` grows by GBs per build and cargo never collects the dead artifacts, so sweep instead of
`cargo clean` (a sweep keeps the newest artifacts; a clean costs a cold rebuild).

## Iteration loop (the user tests the running app)

**The app restarts itself.** `.notes/scripts/watch.sh` runs `cargo watch`: it kills the running
app, rebuilds and relaunches on every change under `crates/`, `core/` or `extensions/`. Check it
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
- The wasm check (`cargo check --target wasm32-unknown-unknown -p athas_web`) only before
  handing off a larger change.

Batch the user's feedback: do every item of a message before the watcher's rebuild settles, so
the user sees one new window rather than one per edit.

Don't spawn subagents for this kind of interactive UI work: they share `target/`, wait on each
other's build lock, and one agent's half-finished edit breaks the other's build. Do it yourself.

## Seeing the running app (the dev bridge)

A development build started with the dev bridge answers `athas-cli dev …` on its local socket: it
screenshots the window that is open, takes synthetic pointer and key input, runs a command by its
id, and records a GIF. Check a UI change with it yourself, in the window the user is looking at,
before asking them to look.

```
cargo build -p athas -p cli --features athas/dev-bridge
ATHAS_DEV_BRIDGE=1 target/debug/athas
```

(`.notes/scripts/run.sh` does both, and sets `ATHAS_DEV_COMMIT` to the commit it built.) Then:

```
target/debug/athas-cli dev windows                        # which window, project and build
target/debug/athas-cli dev screenshot out.png --clip 0,0,520,420
target/debug/athas-cli dev describe --role button         # the controls: name, place, reachable
target/debug/athas-cli dev click --name "Open project…"   # or click 171,20; also hover, scroll, key, type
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
- The step under test is done with real input (`click`, `key`, `type`). `dev command` gets the
  window into position; it does not prove what a click does.
- The same steps before the change and after it. For a bug, see it fail first.
- Look at every image you report on, and say what was real input, what was a shortcut, and what
  you did not check.

The window is the user's. Leave it as you found it (close the menu you opened), and do not type
into a session or a terminal. A capture shows their real projects and files, so it goes into a pull
request only when they say so; `athas_snapshot` renders the same UI from fixture data. The bridge is
compiled only with the `dev-bridge` feature and answers only with `ATHAS_DEV_BRIDGE=1`; neither
belongs in a shipped build.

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
