//! Progress of long operations that block the calling thread (opening a project, imports, builds): code reports the
//! stage it is in and how far the operation got; a UI that shows it installs a hook (the editor's start-up screen).
//! The hook is per thread: reports from other threads, and from inside the hook, are dropped.

use std::cell::RefCell;

/// Receives (stage, fraction 0..1 of the whole operation).
pub type Hook = Box<dyn FnMut(&str, f32)>;

thread_local! {
    static HOOK: RefCell<Option<Hook>> = const { RefCell::new(None) };
}

/// Installs this thread's hook (None removes it) and returns the previous one.
pub fn set_hook(hook: Option<Hook>) -> Option<Hook> {
    HOOK.with(|h| std::mem::replace(&mut *h.borrow_mut(), hook))
}

/// Reports that the operation is in `stage` ("Compiling scripts") and `fraction` (0..1) of it is done.
pub fn report(stage: &str, fraction: f32) {
    HOOK.with(|h| {
        if let Ok(mut h) = h.try_borrow_mut()
            && let Some(f) = h.as_mut()
        {
            f(stage, fraction.clamp(0.0, 1.0));
        }
    });
}
