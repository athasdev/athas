//! `athas-cli dev …`: looks at and drives a running development build of Athas over the channel,
//! so a UI change can be checked in the window that is already open.
//!
//! The app answers only when it was built with its `dev-bridge` feature and started with
//! `ATHAS_DEV_BRIDGE=1`. Coordinates are the window's logical pixels, from its top left corner.

use std::{
    path::{Path, PathBuf},
    time::Duration,
};

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::{
    protocol::{self, Message, Reply},
    transport,
};

pub const DEV_HELP_TEXT: &str = r#"Athas dev bridge

Usage:
  athas-cli dev windows
  athas-cli dev screenshot <out.png> [--clip <x>,<y>,<width>,<height>]
  athas-cli dev describe [--name <text>] [--role <role>]
  athas-cli dev a11y
  athas-cli dev hover <x>,<y> | --name <name> [--role <role>]
  athas-cli dev click <x>,<y> | --name <name> [--role <role>]  [--right | --double]
  athas-cli dev drag <from> <to> [--hold]
  athas-cli dev drop <x>,<y> | --name <name> [--role <role>]
  athas-cli dev scroll <x>,<y> <pixels-down>
  athas-cli dev key <keystroke>...
  athas-cli dev type <text>
  athas-cli dev command <command-id>
  athas-cli dev wait <milliseconds>
  athas-cli dev wait --stable [--timeout <milliseconds>]
  athas-cli dev run <steps.json> [--record <out.gif>]
  athas-cli dev record stop

Options:
  --window <id>   The window to act on, from `dev windows`; the one in front without it

Coordinates are logical pixels from the window's top left corner. Keystrokes are written
as in keymap.json: cmd-shift-p, escape, enter.

`a11y` prints the accessibility tree the window gives a screen reader, starting it if no
assistive technology has asked for it yet.

`describe` lists the controls in the window: role, name, where its middle is (`at`), its box,
and whether a press there would reach it. Roles: button, menu_item, tab, row, input, checkbox,
switch. `--name` on describe matches part of a name; on hover and click it is the whole name,
and it must pick out one control a press can reach.

A steps file is a JSON array run in order, one action per object:
  [{"click": "flint"}, {"wait": "stable"}, {"screenshot": "menu.png"}, {"key": "escape"}]
Actions: hover, click, right_click, double_click (a name, [x, y], or {"name": .., "role": ..}),
drag ([from, to], each a name or [x, y]), drop (a target), scroll ([x, y, pixels-down]), key,
type, command (a string), wait (milliseconds or "stable"), screenshot (a path).

`drag` presses at the first target, moves to the second and lets go there. With `--hold` it
keeps the button down, so a screenshot catches what the drag is over; `drop` then lets go --
on the same target or another one.

`record stop` ends a recording a `run --record` left running when it was interrupted, and
writes what it caught.
"#;

/// How long `run --record` holds the first and the last state on screen.
const RECORD_LEAD: Duration = Duration::from_millis(600);
const RECORD_TAIL: Duration = Duration::from_millis(900);
const STABLE_TIMEOUT_MS: u64 = 3000;
/// A wait or the end of a recording answers later than the channel's own few seconds allow.
#[cfg(unix)]
const REPLY_WAIT: Duration = Duration::from_secs(30);
/// An app that is still starting has its socket on disk before it listens there.
const STARTING_RETRIES: u32 = 15;
const STARTING_PAUSE: Duration = Duration::from_millis(200);

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Button {
    Left,
    Right,
}

/// What the app carries out. Paths are absolute: the app's working directory is not the caller's.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "command", rename_all = "snake_case")]
pub enum DevCommand {
    Windows,
    Screenshot { path: PathBuf, clip: Option<[f32; 4]> },
    Describe { name: Option<String>, role: Option<String> },
    Accessibility,
    Hover { target: Target },
    Click { target: Target, button: Button, count: usize },
    Drag { from: Target, to: Target, hold: bool },
    Drop { target: Target },
    Scroll { x: f32, y: f32, down: f32 },
    Key { keystrokes: Vec<String> },
    Type { text: String },
    Command { id: String },
    WaitStable { timeout_ms: u64 },
    RecordStart { path: PathBuf },
    RecordStop,
}

/// Where a pointer action lands: a point, or the middle of the control with this name.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum Target {
    At { x: f32, y: f32 },
    Named { name: String, role: Option<String> },
}

/// A target as a steps file writes it.
#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(untagged)]
pub enum Place {
    At([f32; 2]),
    Name(String),
    Named { name: String, role: Option<String> },
}

impl From<Place> for Target {
    fn from(place: Place) -> Self {
        match place {
            Place::At([x, y]) => Target::At { x, y },
            Place::Name(name) => Target::Named { name, role: None },
            Place::Named { name, role } => Target::Named { name, role },
        }
    }
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Step {
    Hover(Place),
    Click(Place),
    RightClick(Place),
    DoubleClick(Place),
    Drag([Place; 2]),
    Drop(Place),
    Scroll([f32; 3]),
    Key(String),
    Type(String),
    Command(String),
    Wait(Wait),
    Screenshot(PathBuf),
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(untagged)]
pub enum Wait {
    Milliseconds(u64),
    Until(WaitUntil),
}

#[derive(Clone, Copy, Debug, PartialEq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WaitUntil {
    Stable,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Action {
    Send(DevCommand),
    Sleep(Duration),
}

#[derive(Clone, Debug, PartialEq)]
pub enum Work {
    Actions(Vec<Action>),
    Run { steps: PathBuf, record: Option<PathBuf> },
}

#[derive(Clone, Debug, PartialEq)]
pub struct Invocation {
    pub window: Option<u64>,
    pub work: Work,
}

fn absolute(path: &str, cwd: &Path) -> PathBuf {
    let path = Path::new(path);
    if path.is_absolute() { path.to_path_buf() } else { cwd.join(path) }
}

fn numbers<const N: usize>(text: &str) -> Result<[f32; N], String> {
    let parts: Vec<f32> = text.split(',').map(|part| part.trim().parse::<f32>()).collect::<Result<_, _>>().map_err(|_| format!("`{text}` is not {N} numbers separated by commas"))?;
    parts.try_into().map_err(|_| format!("`{text}` is not {N} numbers separated by commas"))
}

fn take_value(args: &mut Vec<String>, option: &str) -> Result<Option<String>, String> {
    let Some(index) = args.iter().position(|arg| arg == option) else { return Ok(None) };
    if index + 1 >= args.len() {
        return Err(format!("{option} needs a value"));
    }
    args.remove(index);
    Ok(Some(args.remove(index)))
}

fn take_flag(args: &mut Vec<String>, flag: &str) -> bool {
    match args.iter().position(|arg| arg == flag) {
        Some(index) => {
            args.remove(index);
            true
        }
        None => false,
    }
}

fn one<'a>(args: &'a [String], what: &str) -> Result<&'a str, String> {
    match args {
        [value] => Ok(value),
        _ => Err(format!("expected {what}")),
    }
}

fn target(args: &mut Vec<String>) -> Result<Target, String> {
    let (name, role) = (take_value(args, "--name")?, take_value(args, "--role")?);
    match (name, args.as_slice()) {
        (Some(name), []) => Ok(Target::Named { name, role }),
        (None, [at]) if role.is_none() => {
            let [x, y] = numbers(at)?;
            Ok(Target::At { x, y })
        }
        _ => Err("expected <x>,<y> or --name <name> [--role <role>]".into()),
    }
}

impl Step {
    pub fn action(self, cwd: &Path) -> Action {
        let click = |place: Place, button, count| Action::Send(DevCommand::Click { target: place.into(), button, count });
        match self {
            Step::Hover(place) => Action::Send(DevCommand::Hover { target: place.into() }),
            Step::Click(at) => click(at, Button::Left, 1),
            Step::RightClick(at) => click(at, Button::Right, 1),
            Step::DoubleClick(at) => click(at, Button::Left, 2),
            Step::Drag([from, to]) => Action::Send(DevCommand::Drag { from: from.into(), to: to.into(), hold: false }),
            Step::Drop(at) => Action::Send(DevCommand::Drop { target: at.into() }),
            Step::Scroll([x, y, down]) => Action::Send(DevCommand::Scroll { x, y, down }),
            Step::Key(keys) => Action::Send(DevCommand::Key { keystrokes: keys.split_whitespace().map(str::to_string).collect() }),
            Step::Type(text) => Action::Send(DevCommand::Type { text }),
            Step::Command(id) => Action::Send(DevCommand::Command { id }),
            Step::Wait(Wait::Milliseconds(ms)) => Action::Sleep(Duration::from_millis(ms)),
            Step::Wait(Wait::Until(WaitUntil::Stable)) => Action::Send(DevCommand::WaitStable { timeout_ms: STABLE_TIMEOUT_MS }),
            Step::Screenshot(path) => Action::Send(DevCommand::Screenshot { path: cwd.join(path), clip: None }),
        }
    }
}

/// Parses the arguments after `dev`.
pub fn parse(args: &[String], cwd: &Path) -> Result<Invocation, String> {
    let mut args = args.to_vec();
    let window = take_value(&mut args, "--window")?.map(|id| id.parse::<u64>().map_err(|_| format!("`{id}` is not a window id"))).transpose()?;
    let Some(name) = args.first().cloned() else { return Err("expected a dev command".into()) };
    let mut rest = args.split_off(1);
    let send = |command| Ok(Work::Actions(vec![Action::Send(command)]));
    let work = match name.as_str() {
        "windows" => send(DevCommand::Windows),
        "screenshot" => {
            let clip = take_value(&mut rest, "--clip")?.map(|clip| numbers::<4>(&clip)).transpose()?;
            send(DevCommand::Screenshot { path: absolute(one(&rest, "a file to write")?, cwd), clip })
        }
        "describe" => {
            let (name, role) = (take_value(&mut rest, "--name")?, take_value(&mut rest, "--role")?);
            match rest.as_slice() {
                [] => send(DevCommand::Describe { name, role }),
                _ => Err("expected --name <text> and --role <role> at most".into()),
            }
        }
        "a11y" if rest.is_empty() => send(DevCommand::Accessibility),
        "hover" => send(DevCommand::Hover { target: target(&mut rest)? }),
        "click" => {
            let button = if take_flag(&mut rest, "--right") { Button::Right } else { Button::Left };
            let count = if take_flag(&mut rest, "--double") { 2 } else { 1 };
            send(DevCommand::Click { target: target(&mut rest)?, button, count })
        }
        "drag" => {
            let hold = take_flag(&mut rest, "--hold");
            match rest.as_slice() {
                [from, to] => {
                    let place = |text: &str| -> Result<Target, String> {
                        let [x, y] = numbers(text)?;
                        Ok(Target::At { x, y })
                    };
                    send(DevCommand::Drag { from: place(from)?, to: place(to)?, hold })
                }
                _ => Err("expected <x>,<y> <x>,<y> [--hold]".into()),
            }
        }
        "drop" => send(DevCommand::Drop { target: target(&mut rest)? }),
        "scroll" => match rest.as_slice() {
            [at, down] => {
                let [x, y] = numbers(at)?;
                let [down] = numbers(down)?;
                send(DevCommand::Scroll { x, y, down })
            }
            _ => Err("expected <x>,<y> <pixels-down>".into()),
        },
        "key" if !rest.is_empty() => send(DevCommand::Key { keystrokes: rest }),
        "type" => send(DevCommand::Type { text: one(&rest, "the text to type")?.to_string() }),
        "command" => send(DevCommand::Command { id: one(&rest, "a command id")?.to_string() }),
        "wait" => {
            let stable = take_flag(&mut rest, "--stable");
            let timeout = take_value(&mut rest, "--timeout")?;
            let milliseconds = |text: &str| text.parse::<u64>().map_err(|_| format!("`{text}` is not a number of milliseconds"));
            match (stable, rest.as_slice()) {
                (true, []) => send(DevCommand::WaitStable { timeout_ms: timeout.as_deref().map(milliseconds).transpose()?.unwrap_or(STABLE_TIMEOUT_MS) }),
                (false, [ms]) if timeout.is_none() => Ok(Work::Actions(vec![Action::Sleep(Duration::from_millis(milliseconds(ms)?))])),
                _ => Err("expected <milliseconds> or --stable".into()),
            }
        }
        "run" => {
            let record = take_value(&mut rest, "--record")?.map(|path| absolute(&path, cwd));
            Ok(Work::Run { steps: absolute(one(&rest, "a steps file")?, cwd), record })
        }
        "record" => match rest.as_slice() {
            [stop] if stop == "stop" => send(DevCommand::RecordStop),
            _ => Err("expected `record stop`".into()),
        },
        _ => Err(format!("unknown dev command `{name}`")),
    }?;
    Ok(Invocation { window, work })
}

/// Reads a steps file. Its screenshot paths are relative to the file's own folder.
pub fn read_steps(path: &Path) -> Result<Vec<Action>, String> {
    let text = std::fs::read_to_string(path).map_err(|error| format!("could not read {}: {error}", path.display()))?;
    let steps: Vec<Step> = serde_json::from_str(&text).map_err(|error| format!("{} is not a steps file: {error}", path.display()))?;
    let folder = path.parent().unwrap_or(Path::new("."));
    Ok(steps.into_iter().map(|step| step.action(folder)).collect())
}

fn send(socket: &Path, window: Option<u64>, command: DevCommand) -> Result<Value, String> {
    let mut attempts = 0;
    let stream = loop {
        match transport::connect(socket) {
            Err(error) if error.kind() == std::io::ErrorKind::ConnectionRefused && attempts < STARTING_RETRIES => {
                attempts += 1;
                std::thread::sleep(STARTING_PAUSE);
            }
            stream => break stream,
        }
    };
    let reply = stream.and_then(|mut stream| {
        #[cfg(unix)]
        stream.set_read_timeout(Some(REPLY_WAIT))?;
        protocol::exchange(&mut stream, &Message::Dev { window, command })
    });
    match reply {
        Ok(Reply::Dev { data }) => Ok(data),
        Ok(Reply::Ok) => Ok(Value::Null),
        Ok(Reply::Output { text }) => Ok(Value::String(text)),
        Ok(Reply::Error { message }) => Err(message),
        Err(error) => Err(format!("no development build of Athas answers on {}: {error}", socket.display())),
    }
}

fn perform(socket: &Path, window: Option<u64>, actions: Vec<Action>, results: &mut Vec<Value>) -> Result<(), String> {
    for action in actions {
        match action {
            Action::Sleep(duration) => std::thread::sleep(duration),
            Action::Send(command) => {
                let data = send(socket, window, command)?;
                if !data.is_null() {
                    results.push(data);
                }
            }
        }
    }
    Ok(())
}

/// Carries the invocation out against the app listening at `socket`, and returns what it reported.
pub fn execute(socket: &Path, invocation: Invocation) -> Result<Vec<Value>, String> {
    let window = invocation.window;
    let mut results = Vec::new();
    match invocation.work {
        Work::Actions(actions) => perform(socket, window, actions, &mut results)?,
        Work::Run { steps, record: None } => perform(socket, window, read_steps(&steps)?, &mut results)?,
        Work::Run { steps, record: Some(path) } => {
            let actions = read_steps(&steps)?;
            send(socket, window, DevCommand::RecordStart { path })?;
            std::thread::sleep(RECORD_LEAD);
            let outcome = perform(socket, window, actions, &mut results);
            std::thread::sleep(RECORD_TAIL);
            results.push(send(socket, window, DevCommand::RecordStop)?);
            outcome?;
        }
    }
    Ok(results)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse_words(words: &[&str]) -> Result<Invocation, String> {
        parse(&words.iter().map(|word| word.to_string()).collect::<Vec<_>>(), Path::new("/work"))
    }

    fn sent(words: &[&str]) -> DevCommand {
        match parse_words(words).unwrap().work {
            Work::Actions(actions) => match actions.as_slice() {
                [Action::Send(command)] => command.clone(),
                other => panic!("expected one command, got {other:?}"),
            },
            other => panic!("expected actions, got {other:?}"),
        }
    }

    #[test]
    fn commands_parse_with_their_options() {
        assert_eq!(sent(&["windows"]), DevCommand::Windows);
        assert_eq!(sent(&["screenshot", "out/a.png", "--clip", "0,10,200,80.5"]), DevCommand::Screenshot { path: "/work/out/a.png".into(), clip: Some([0., 10., 200., 80.5]) });
        let at = |x, y| Target::At { x, y };
        assert_eq!(sent(&["hover", "12.5,40"]), DevCommand::Hover { target: at(12.5, 40.) });
        assert_eq!(sent(&["click", "180,24"]), DevCommand::Click { target: at(180., 24.), button: Button::Left, count: 1 });
        assert_eq!(sent(&["click", "--right", "180,24"]), DevCommand::Click { target: at(180., 24.), button: Button::Right, count: 1 });
        assert_eq!(sent(&["click", "180,24", "--double"]), DevCommand::Click { target: at(180., 24.), button: Button::Left, count: 2 });
        let named = |name: &str, role: Option<&str>| Target::Named { name: name.into(), role: role.map(str::to_string) };
        assert_eq!(sent(&["click", "--name", "Close project"]), DevCommand::Click { target: named("Close project", None), button: Button::Left, count: 1 });
        assert_eq!(sent(&["hover", "--role", "tab", "--name", "main.rs"]), DevCommand::Hover { target: named("main.rs", Some("tab")) });
        assert_eq!(sent(&["describe"]), DevCommand::Describe { name: None, role: None });
        assert_eq!(sent(&["a11y"]), DevCommand::Accessibility);
        assert_eq!(sent(&["describe", "--role", "button", "--name", "new"]), DevCommand::Describe { name: Some("new".into()), role: Some("button".into()) });
        assert_eq!(sent(&["scroll", "300,400", "-120"]), DevCommand::Scroll { x: 300., y: 400., down: -120. });
        assert_eq!(sent(&["key", "cmd-shift-p", "escape"]), DevCommand::Key { keystrokes: vec!["cmd-shift-p".into(), "escape".into()] });
        assert_eq!(sent(&["type", "hello world"]), DevCommand::Type { text: "hello world".into() });
        assert_eq!(sent(&["command", "project.close"]), DevCommand::Command { id: "project.close".into() });
        assert_eq!(sent(&["wait", "--stable"]), DevCommand::WaitStable { timeout_ms: STABLE_TIMEOUT_MS });
        assert_eq!(sent(&["wait", "--stable", "--timeout", "500"]), DevCommand::WaitStable { timeout_ms: 500 });
        assert_eq!(sent(&["record", "stop"]), DevCommand::RecordStop);
    }

    #[test]
    fn the_window_option_goes_anywhere() {
        let invocation = parse_words(&["click", "--window", "7", "1,2"]).unwrap();
        assert_eq!(invocation.window, Some(7));
        assert_eq!(parse_words(&["--window", "7", "windows"]).unwrap().window, Some(7));
    }

    #[test]
    fn a_plain_wait_sleeps_here_and_run_names_its_files() {
        assert_eq!(parse_words(&["wait", "250"]).unwrap().work, Work::Actions(vec![Action::Sleep(Duration::from_millis(250))]));
        assert_eq!(parse_words(&["run", "steps.json", "--record", "/tmp/a.gif"]).unwrap().work, Work::Run { steps: "/work/steps.json".into(), record: Some("/tmp/a.gif".into()) });
    }

    #[test]
    fn what_cannot_be_carried_out_is_refused() {
        for words in [&["click"][..], &["click", "1"], &["click", "a,b"], &["click", "1,2", "--name", "Save"], &["click", "1,2", "--role", "tab"], &["describe", "extra"], &["key"], &["wait"], &["wait", "soon"], &["wait", "5", "--timeout", "9"], &["screenshot"], &["record"], &["record", "start"], &["fly"], &["--window", "x", "windows"], &[]] {
            assert!(parse_words(words).is_err(), "{words:?} should be refused");
        }
    }

    #[test]
    fn a_steps_file_becomes_actions_in_order() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("steps.json");
        std::fs::write(&path, r#"[{"click": [180, 24]}, {"wait": "stable"}, {"wait": 300}, {"screenshot": "menu.png"}, {"key": "cmd-k escape"}, {"double_click": [5, 6]}, {"scroll": [1, 2, 40]}, {"click": "Close project"}, {"hover": {"name": "main.rs", "role": "tab"}}]"#).unwrap();
        assert_eq!(
            read_steps(&path).unwrap(),
            vec![
                Action::Send(DevCommand::Click { target: Target::At { x: 180., y: 24. }, button: Button::Left, count: 1 }),
                Action::Send(DevCommand::WaitStable { timeout_ms: STABLE_TIMEOUT_MS }),
                Action::Sleep(Duration::from_millis(300)),
                Action::Send(DevCommand::Screenshot { path: dir.path().join("menu.png"), clip: None }),
                Action::Send(DevCommand::Key { keystrokes: vec!["cmd-k".into(), "escape".into()] }),
                Action::Send(DevCommand::Click { target: Target::At { x: 5., y: 6. }, button: Button::Left, count: 2 }),
                Action::Send(DevCommand::Scroll { x: 1., y: 2., down: 40. }),
                Action::Send(DevCommand::Click { target: Target::Named { name: "Close project".into(), role: None }, button: Button::Left, count: 1 }),
                Action::Send(DevCommand::Hover { target: Target::Named { name: "main.rs".into(), role: Some("tab".into()) } }),
            ]
        );
        std::fs::write(&path, r#"[{"fly": 1}]"#).unwrap();
        assert!(read_steps(&path).is_err());
    }
}
