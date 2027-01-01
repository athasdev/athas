# Packaging and the desktop layer

## macOS bundle

```sh
scripts/bundle-mac.sh                          # debug build, dev identity -> target/debug/bundle/Athas.app
scripts/bundle-mac.sh --release                # shipping build -> target/release/bundle/
scripts/bundle-mac.sh --release --dev-identity # optimised, but still dev.athas.gpui
scripts/bundle-mac.sh --no-build               # bundle the binaries already built
```

The bundle holds:

| Path | What |
|---|---|
| `Contents/MacOS/athas` | the app (the Tauri bundle's executable name, which its updater relaunches) |
| `Contents/MacOS/athas-cli` | the `athas` terminal command |
| `Contents/Resources/icon.icns` | the icon from `packaging/icons` (copied from the Tauri app; `ATHAS_ICON_DIR` picks another folder; a folder with only `icon.png` is converted with `sips` and `iconutil`) |
| `Contents/Info.plist` | bundle id `dev.athas.gpui`, or `com.code.athas` for `--release`; version from `[workspace.package]` in `Cargo.toml`; the `athas` URL scheme, the Tauri app's document types plus folders, usage strings |

`--release` builds with `ATHAS_IDENTITY=release` (see `crates/paths` and
[release-migration.md](release-migration.md)) and also writes `Athas_<arch>.app.tar.gz` (the
updater archive; signed with `tauri signer` when `ATHAS_SIGN_UPDATE=1` and
`TAURI_SIGNING_PRIVATE_KEY` are set) and `Athas_<version>_<arch>.dmg`. It refuses a version that
is not newer than the last Tauri release.

The binaries are cloned (`cp -c`), so a debug bundle takes no extra disk until they are rebuilt.
`ATHAS_SIGN_IDENTITY="Developer ID Application: …"` signs the bundle with the hardened runtime
and `scripts/macos/Athas.entitlements` (`-` signs ad hoc); with `APPLE_ID`, `APPLE_PASSWORD` and
`APPLE_TEAM_ID` as well, `--release` notarizes and staples the app and the DMG. Windows and Linux
packages come from the Tauri bundler on the prebuilt binary (`packaging/tauri`).

Note: Launch Services may register any bundle it finds, so a debug bundle in `target/` can start
answering `athas://` links. Delete it when you are done with it.

## Single instance and the `athas` command

The first Athas listens on a Unix domain socket in its data folder
(`~/Library/Application Support/dev.athas.gpui/athas.sock`, `dev.athas.app` for shipping builds, `athas-dev.sock` for debug builds; a
named pipe `\\.\pipe\athas-<user>` on Windows; `ATHAS_SOCKET` overrides it). A second launch, or
the `athas` command, sends its requests there as one JSON line and gets one back:

```json
{"version":1,"message":{"type":"open","requests":[{"kind":"path","path":"/src/main.rs","is_directory":false,"line":12,"column":4,"wait_marker":null}]}}
{"type":"ok"}
```

The app replies after handling the request on the UI thread. A successful reply confirms that
the tab opened or the operation started. Terminal commands and remote connections can still
fail later. If confirmation times out, the command reports an error and does not resend the request.

When the socket cannot be reached, the command starts Athas (`open -a` on the bundle it ships in, the `athas`
binary next to it, or `open -b` with the build's bundle id; `ATHAS_APP` overrides) and waits for the socket.
`athas --wait` works with either `--new-window` or `--reuse-window`. It creates an empty marker
in `$TMPDIR/athas-cli-wait/` and returns once Athas deletes
it: when every file it sent was opened and closed, when a file did not open within 15 seconds, or
when Athas quits.

"CLI: Install Terminal Command" (`platform::InstallCliCommand`) links `~/.local/bin/athas` to the
bundle's `athas-cli` and adds `~/.local/bin` to the shell's PATH when no startup file mentions it.
Launchers the Tauri app wrote there are replaced; any other file of that name is left alone.

### Terminal examples

| Command | Behavior |
| --- | --- |
| `athas notes.txt` | Opens the file, creating it if the parent directory exists. Only a single file argument can create a file. |
| `git log -5 \| athas -` | Saves stdin to a private temporary file and opens it. The CLI prints its path to stderr and leaves it available for edits. |
| `athas diff old.rs new.rs` | Opens both files in a native comparison tab. |
| `athas agent "Explain this project" --cwd .` | Starts a session with the default agent and sends the prompt immediately. |
| `athas sessions` | Lists non-archived sessions with history across open windows, most recent first. |
| `athas sessions resume <id>` | Focuses the window and session identified by the first column. |
| `athas extensions install <id>` | Requests installation from the catalog. Check Integrations for download progress and the final result. |
| `athas status` | Lists running windows and their projects without launching the app. |
| `athas doctor` | Checks the installed command, app launcher and socket connection. |

For shell completion, run `source <(athas completions bash)` in Bash, `source <(athas completions zsh)`
in Zsh after `compinit`, or `athas completions fish | source` in Fish.

## Links

`athas://open?path=…&line=…&column=…` (and `type=directory|web|remote|terminal|settings`),
`athas://settings?tab=…`, `athas://extension/install/<id>` and `athas://mcp/install?…` are read by
`platform::deep_link`, as the Tauri app read them. Terminals, remotes and MCP installs are not
supported by the GPUI workbench yet and say so. Files opened from Finder or dropped on the Dock
arrive as `file://` URLs.

## Updates

Release builds check `https://athas.dev/api/update/stable` (channel from the `updateChannel`
setting, sent as `X-Athas-Update-Channel`) ten seconds after launch and every twelve hours while
`autoCheckForUpdates` is on. A newer version raises a notification; "Download Update" downloads
the archive for this platform, checks its minisign signature against the updater key (and the
version named in the signature, as tauri-plugin-updater 2.14 does), installs it (the bundle
swapped on macOS, the AppImage replaced on Linux, the setup run on Windows) and restarts.

The GPUI build ships as the next release of the Tauri app through the same endpoint; see
[release-migration.md](release-migration.md).

## Window state

The window's bounds, display and maximized/fullscreen state are saved half a second after they
change, and on quit, to `window-state.json` in the data folder, and restored on the next launch.
A display that is gone, or a place no display shows, centres the saved size on the main display.
