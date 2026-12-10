//! A panic has to reach the log file: on Windows nothing else does, so a crash report's log used
//! to stop at the last record before the crash (athasdev/athas#874). A test of its own, because
//! it starts the process-wide logger and sends stderr to the log.

#[test]
fn a_panic_is_written_to_the_log() {
    let home = tempfile::tempdir().unwrap();
    // SAFETY: the test binary runs this test alone, before any thread of its own reads HOME.
    unsafe {
        std::env::set_var("HOME", home.path());
        std::env::set_var("XDG_DATA_HOME", home.path().join("data"));
    }
    let path = logging::init().expect("the log opens under the temporary home");

    let panicked = std::panic::catch_unwind(|| panic!("a message of its own"));
    assert!(panicked.is_err());

    let log = std::fs::read_to_string(&path).unwrap();
    let line = log.lines().find(|line| line.contains("panicked at")).unwrap_or_else(|| panic!("no panic in {log}"));
    assert!(line.contains("[ERROR]"), "{line}");
    assert!(line.contains("a message of its own"), "{line}");
    assert!(line.contains("tests/panic_log.rs"), "{line}");
}
