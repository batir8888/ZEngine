//! Panics the code catches and recovers from: the crash handler does not report them, nothing crashed.

use std::cell::Cell;
use std::panic::{AssertUnwindSafe, catch_unwind};

thread_local! {
    static CATCHING: Cell<bool> = const { Cell::new(false) };
}

/// Runs `f`, with a panic in it as an error (its message).
pub fn catch<T>(f: impl FnOnce() -> T) -> Result<T, String> {
    let outer = CATCHING.replace(true);
    let result = catch_unwind(AssertUnwindSafe(f));
    CATCHING.set(outer);
    result.map_err(|p| {
        let text = p.downcast_ref::<&str>().map(|s| s.to_string()).or_else(|| p.downcast_ref::<String>().cloned());
        text.unwrap_or_else(|| "panic".into())
    })
}

/// A panic on this thread right now would be caught by [`catch`] (for panic hooks).
pub fn caught_here() -> bool {
    CATCHING.get()
}
