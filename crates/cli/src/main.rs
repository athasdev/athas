//! `athas`: hands paths, lines and commands to a running Athas, starting it when needed.

mod commands;

use std::{path::Path, process::ExitCode, time::Duration};

use cli::{
    CliRequest, HELP_TEXT,
    args::with_wait_marker,
    launch, parse_cli,
    protocol::{self, Message, Reply},
    transport, wait,
};

const LAUNCH_TIMEOUT: Duration = Duration::from_secs(20);
const WAIT_POLL: Duration = Duration::from_millis(200);
/// While waiting, how many polls pass between checks that Athas is still running.
const POLLS_PER_PING: u32 = 10;

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.first().map(String::as_str) {
        Some("help" | "-h" | "--help") => {
            print!("{HELP_TEXT}");
            return ExitCode::SUCCESS;
        }
        Some("-v" | "--version") => {
            println!("athas {}", env!("CARGO_PKG_VERSION"));
            return ExitCode::SUCCESS;
        }
        // Debug builds only: a shipped `athas dev` opens the folder `dev`.
        #[cfg(debug_assertions)]
        Some("dev") => return dev(&args[1..]),
        _ => {}
    }
    match run(&args) {
        Ok(code) => code,
        Err(message) => {
            eprintln!("athas: {message}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(debug_assertions)]
fn dev(args: &[String]) -> ExitCode {
    if matches!(args.first().map(String::as_str), None | Some("help" | "-h" | "--help")) {
        print!("{}", cli::dev::DEV_HELP_TEXT);
        return ExitCode::SUCCESS;
    }
    let outcome = std::env::current_dir()
        .map_err(|error| format!("could not read the working directory: {error}"))
        .and_then(|cwd| cli::dev::parse(args, &cwd))
        .and_then(|invocation| {
            let socket = transport::socket_path().ok_or("could not find the Athas data folder")?;
            cli::dev::execute(&socket, invocation)
        });
    match outcome {
        Ok(results) => {
            for result in results {
                println!("{}", serde_json::to_string_pretty(&result).unwrap_or_default());
            }
            ExitCode::SUCCESS
        }
        Err(message) => {
            eprintln!("athas dev: {message}");
            ExitCode::FAILURE
        }
    }
}

fn run(args: &[String]) -> Result<ExitCode, String> {
    let cwd = std::env::current_dir().map_err(|error| format!("could not read the working directory: {error}"))?;
    if commands::local(args)? {
        return Ok(ExitCode::SUCCESS);
    }
    let mut parsed = parse_cli(args, &cwd)
        .ok_or("invalid arguments, URL or path. Run athas --help for usage.")?;
    let socket = transport::socket_path().ok_or("could not find the Athas data folder")?;

    commands::prepare_files(&mut parsed.requests)?;
    if !parsed.wait {
        open(&socket, parsed.requests)?;
        return Ok(ExitCode::SUCCESS);
    }
    let marker = wait::create_marker().map_err(|error| format!("could not create the wait marker: {error}"))?;
    let marker_text = marker.to_string_lossy().into_owned();
    if let Err(error) = open(&socket, with_wait_marker(parsed.requests, &marker_text)) {
        wait::release_marker(&marker_text).ok();
        return Err(error);
    }
    let mut polls = 0;
    while marker.exists() {
        std::thread::sleep(WAIT_POLL);
        polls += 1;
        if polls % POLLS_PER_PING == 0 && !protocol::ping(&socket) {
            wait::release_marker(&marker_text).ok();
            return Err("Athas quit before the files were closed".into());
        }
    }
    Ok(ExitCode::SUCCESS)
}

fn open(socket: &Path, requests: Vec<CliRequest>) -> Result<(), String> {
    let status = matches!(requests.as_slice(), [CliRequest::Status]);
    let message = Message::Open { requests };
    let mut stream = match transport::connect(socket) {
        Ok(stream) => stream,
        Err(error) if status && matches!(error.kind(), std::io::ErrorKind::NotFound | std::io::ErrorKind::ConnectionRefused) => {
            println!("Athas is not running");
            return Ok(());
        }
        Err(error) if status => return Err(error.to_string()),
        Err(_) => {
            launch::launch_and_wait(socket, LAUNCH_TIMEOUT).map_err(|error| format!("could not start Athas: {error}"))?;
            transport::connect(socket).map_err(|error| format!("could not reach Athas: {error}"))?
        }
    };
    // Once sent, a request may already be running even if the reply is lost.
    let reply = protocol::exchange(&mut stream, &message).map_err(|error| format!("could not confirm the request: {error}"))?;
    match reply {
        Reply::Ok | Reply::Dev { .. } => Ok(()),
        Reply::Output { text } => {
            println!("{text}");
            Ok(())
        }
        Reply::Error { message } => Err(message),
    }
}
