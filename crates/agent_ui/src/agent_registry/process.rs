use std::{
    fs::File,
    io::{Read, Seek, SeekFrom},
    process::{Command, Output, Stdio},
    time::{Duration, Instant},
};

pub(crate) fn output(command: &mut Command, limit: Duration) -> Result<Output, String> {
    super::with_search_path(command);
    bounded(command, limit).map_err(|e| format!("{}: {e}", command.get_program().to_string_lossy()))
}

fn bounded(command: &mut Command, limit: Duration) -> std::io::Result<Output> {
    let stdout = tempfile::tempfile()?;
    let stderr = tempfile::tempfile()?;
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        command.process_group(0);
    }
    let mut child = command.stdin(Stdio::null()).stdout(stdout.try_clone()?).stderr(stderr.try_clone()?).spawn()?;
    let started = Instant::now();
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) if started.elapsed() < limit => std::thread::sleep(Duration::from_millis(40)),
            result => {
                #[cfg(unix)]
                // The child leads its own process group, including any package scripts.
                unsafe { libc::kill(-(child.id() as i32), libc::SIGKILL); }
                let _ = child.kill();
                let _ = child.wait();
                return Err(result.err().unwrap_or_else(|| std::io::Error::new(std::io::ErrorKind::TimedOut, "The command timed out. Try again.")));
            }
        }
    };
    let read = |mut file: File, tail: bool| -> std::io::Result<Vec<u8>> {
        let start = if tail { file.metadata()?.len().saturating_sub(65536) } else { 0 };
        file.seek(SeekFrom::Start(start))?;
        let mut bytes = Vec::new();
        file.take(1 << 20).read_to_end(&mut bytes)?;
        Ok(bytes)
    };
    Ok(Output { status, stdout: read(stdout, false)?, stderr: read(stderr, true)? })
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    #[test]
    fn kills_hung_probes_and_keeps_diagnostic_output() {
        let error = bounded(Command::new("/bin/sh").args(["-c", "sleep 30"]), Duration::from_millis(80)).unwrap_err();
        assert_eq!(error.kind(), std::io::ErrorKind::TimedOut);
        let result = bounded(Command::new("/bin/sh").args(["-c", "echo failed >&2; exit 3"]), Duration::from_secs(3)).unwrap();
        assert_eq!(result.status.code(), Some(3));
        assert_eq!(result.stderr, b"failed\n");
    }
}
