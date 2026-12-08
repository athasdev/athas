//! Starting again after a launch that did not finish.
//!
//! A marker file is written as the app starts and removed as it quits, so a marker still there
//! at the next launch means the one before it went down without quitting. The window material is
//! the first thing held back: a blurred window is drawn through the compositor, and the crash
//! reports that reach us from Windows machines with older integrated graphics name it (#854).
//! The app opens opaque instead, and the setting is left alone, so the next clean start has
//! glass again.
//!
//! The marker is written again straight away, so a run that goes down once more falls back once
//! more, and a run that quits clears it.

use std::sync::atomic::{AtomicBool, Ordering};

static RECOVERING: AtomicBool = AtomicBool::new(false);

#[cfg(not(target_family = "wasm"))]
fn marker() -> Option<std::path::PathBuf> {
    crate::data_dir().map(|dir| dir.join("running"))
}

/// Reads the marker and writes it again, before anything that could bring the app down. Returns
/// whether the launch before this one ended without quitting.
#[cfg(not(target_family = "wasm"))]
pub fn begin() -> bool {
    let Some(path) = marker() else { return false };
    let recovering = path.exists();
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).ok();
    }
    std::fs::write(&path, b"").ok();
    RECOVERING.store(recovering, Ordering::Relaxed);
    recovering
}

/// Clears the marker: the app is quitting of its own accord.
#[cfg(not(target_family = "wasm"))]
pub fn finished() {
    if let Some(path) = marker() {
        std::fs::remove_file(path).ok();
    }
}

#[cfg(target_family = "wasm")]
pub fn begin() -> bool {
    false
}

#[cfg(target_family = "wasm")]
pub fn finished() {}

/// Whether this launch follows one that did not finish.
pub fn recovering() -> bool {
    RECOVERING.load(Ordering::Relaxed)
}

#[cfg(all(test, not(target_family = "wasm")))]
mod tests {
    use super::*;

    /// The marker is a file beside the app's data; these drive the logic through a path of their
    /// own, since `begin` reads the real one.
    fn cycle(path: &std::path::Path) -> bool {
        let recovering = path.exists();
        std::fs::write(path, b"").unwrap();
        recovering
    }

    #[test]
    fn a_launch_that_never_quit_is_noticed_once() {
        let dir = tempfile::tempdir().unwrap();
        let marker = dir.path().join("running");

        assert!(!cycle(&marker), "the first launch has nothing to recover from");
        assert!(marker.exists(), "and leaves the marker while it runs");

        // It goes down without quitting: the marker stays.
        assert!(cycle(&marker), "the launch after it knows");
        assert!(cycle(&marker), "and so does the one after that, while they keep going down");

        std::fs::remove_file(&marker).unwrap();
        assert!(!cycle(&marker), "a launch that quits clears it");
    }

    #[test]
    fn nothing_is_recovered_from_until_begin_says_so() {
        assert!(!recovering(), "the flag is off until a launch sets it");
    }
}
