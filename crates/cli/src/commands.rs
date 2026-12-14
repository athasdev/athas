use std::{fs::File, io, path::Path};

use cli::{
    CliRequest,
    install::{self, CliInstallState},
    launch::{self, Launcher},
    protocol, transport,
};

const COMMANDS: &str = "open diff agent sessions status doctor completions window terminal settings extensions pr issue action remote web help --new-window --reuse-window --wait --cwd --help --version";

fn completions(shell: &str) -> Result<String, String> {
    match shell {
        "bash" => Ok(format!(
            r#"_athas() {{
    local words='{COMMANDS}'
    case "${{COMP_WORDS[1]}}" in
        sessions) words=resume ;;
        extensions) words=install ;;
        completions) words='bash zsh fish' ;;
        *) if (( COMP_CWORD > 1 )); then words=''; fi ;;
    esac
    COMPREPLY=()
    local item
    while IFS= read -r item; do COMPREPLY+=("$item"); done < <(compgen -W "$words" -f -- "${{COMP_WORDS[COMP_CWORD]}}")
}}
complete -o filenames -F _athas athas"#
        )),
        "zsh" => Ok(format!(
            r#"_athas() {{
    if (( CURRENT == 2 )); then
        compadd -- {COMMANDS}
    elif (( CURRENT == 3 )); then
        case "$words[2]" in
            sessions) compadd resume ;;
            extensions) compadd install ;;
            completions) compadd bash zsh fish ;;
        esac
    fi
    _files
}}
compdef _athas athas"#
        )),
        "fish" => Ok(format!(
            "complete -c athas -n '__fish_use_subcommand' -a '{COMMANDS}'\ncomplete -c athas -n '__fish_seen_subcommand_from sessions' -a resume\ncomplete -c athas -n '__fish_seen_subcommand_from extensions' -a install\ncomplete -c athas -n '__fish_seen_subcommand_from completions' -a 'bash zsh fish'"
        )),
        _ => Err("expected athas completions <bash|zsh|fish>".into()),
    }
}

pub fn local(args: &[String]) -> Result<bool, String> {
    match args.first().map(String::as_str) {
        Some("completions") if args.len() == 2 => println!("{}", completions(&args[1])?),
        Some("doctor") if args.len() == 1 => {
            let exe = std::env::current_exe().and_then(dunce::canonicalize).map_err(|e| e.to_string())?;
            let launcher = launch::launcher_for(&exe, std::env::var_os("ATHAS_APP").map(Into::into));
            let socket = transport::socket_path().ok_or("could not locate the app socket")?;
            println!("CLI {}  {}", env!("CARGO_PKG_VERSION"), exe.display());
            let installed = match install::state_for_current_user() {
                CliInstallState::Installed(path) => {
                    println!("Installed command  {}", path.display());
                    dunce::canonicalize(path).is_ok_and(|path| path == exe)
                }
                CliInstallState::Shadowed { by, .. } => {
                    println!("Another command takes precedence  {}", by.display());
                    false
                }
                state => {
                    println!("Command  {state:?}");
                    false
                }
            };
            let available = match launcher {
                Some(Launcher::Binary(path) | Launcher::Bundle(path)) => {
                    println!("Launcher  {}", path.display());
                    path.exists()
                }
                Some(Launcher::BundleId) => {
                    println!("Launch Services  {}", cli::BUNDLE_ID);
                    true
                }
                None => false,
            };
            println!("Socket  {}  {}", socket.display(), if protocol::ping(&socket) { "connected" } else { "not connected" });
            if !available || !installed {
                return Err("check the app installation and run Install Terminal Command in Athas".into());
            }
        }
        _ => return Ok(false),
    }
    Ok(true)
}

pub fn prepare_files(requests: &mut [CliRequest]) -> Result<(), String> {
    if requests.len() != 1 {
        return Ok(());
    }
    let request = requests[0].target_mut();
    let CliRequest::Path { path, is_directory: false, .. } = request else { return Ok(()) };
    if path == "-" {
        let mut file = tempfile::Builder::new().prefix("athas-stdin-").suffix(".txt").tempfile().map_err(|e| e.to_string())?;
        io::copy(&mut io::stdin().lock(), &mut file).map_err(|e| e.to_string())?;
        let (_, saved) = file.keep().map_err(|e| e.to_string())?;
        *path = saved.to_string_lossy().into_owned();
        eprintln!("athas: stdin saved to {path}");
    } else if !Path::new(path).try_exists().map_err(|e| e.to_string())? {
        File::create_new(&*path).map_err(|e| format!("could not create {path}: {e}"))?;
        *path = dunce::canonicalize(&*path).map_err(|e| e.to_string())?.to_string_lossy().into_owned();
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn creates_missing_files_without_truncating_existing_files() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("new.txt");
        let mut parsed = cli::parse_cli(&["-n".into(), "new.txt".into()], dir.path()).unwrap();
        prepare_files(&mut parsed.requests).unwrap();
        assert!(path.is_file());
        std::fs::write(&path, "saved").unwrap();
        prepare_files(&mut parsed.requests).unwrap();
        assert_eq!(std::fs::read_to_string(path).unwrap(), "saved");
    }

    #[test]
    fn completion_scripts_include_the_desktop_commands() {
        for shell in ["bash", "zsh", "fish"] {
            let script = completions(shell).unwrap();
            assert!(script.contains("sessions") && script.contains("resume") && script.contains("install"));
        }
        assert!(completions("unsupported").is_err());
    }
}
