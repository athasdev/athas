//! Work that may panic or recurse deeply on input nobody vouched for, kept from taking the app
//! with it.

const CONTAINED_THREAD: &str = "athas-contained";

/// Runs `work` on a thread of its own with `stack_size` bytes of stack and waits for it. A panic
/// comes back as `None`. The thread's name tells the crash reporter that a panic on it was
/// expected and the app goes on (see [`is_contained`]). Blocks: call it off the UI thread.
///
/// A stack that runs out still ends the process, so bound how deep `work` can go as well.
pub fn contained<R: Send>(stack_size: usize, work: impl FnOnce() -> R + Send) -> Option<R> {
    std::thread::scope(|scope| {
        let thread = std::thread::Builder::new().name(CONTAINED_THREAD.into()).stack_size(stack_size).spawn_scoped(scope, work).ok()?;
        thread.join().ok()
    })
}

/// Whether the current thread is one [`contained`] started, so a panic on it is not a crash.
pub fn is_contained() -> bool {
    std::thread::current().name() == Some(CONTAINED_THREAD)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_panic_comes_back_as_none() {
        assert_eq!(contained(64 * 1024, || 7), Some(7));
        assert!(contained(64 * 1024, || -> u8 { panic!("hostile input") }).is_none());
    }

    #[test]
    fn only_contained_work_says_so() {
        assert!(!is_contained());
        assert_eq!(contained(64 * 1024, is_contained), Some(true));
    }
}
