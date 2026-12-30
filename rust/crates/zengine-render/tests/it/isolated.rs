//! Run graphics tests that change process-wide driver settings in a separate process.

use std::time::{Duration, Instant};

/// Set in the process `alone` starts.
pub const ALONE: &str = "ZENGINE_TEST_ALONE";

/// True in the process of its own; elsewhere runs `test` (the full name) there and checks it passed.
pub fn alone(test: &str) -> bool {
    alone_with(test, &[])
}

/// [`alone`] with environment variables for the test's own process.
pub fn alone_with(test: &str, env: &[(&str, &std::ffi::OsStr)]) -> bool {
    if std::env::var_os(ALONE).is_some() {
        return true;
    }
    let log = tempfile::NamedTempFile::new().unwrap();
    let out = log.reopen().unwrap();
    let mut child = std::process::Command::new(std::env::current_exe().unwrap())
        .args(["--exact", test, "--nocapture"])
        .env(ALONE, "1")
        .envs(env.iter().copied())
        .stdout(out.try_clone().unwrap())
        .stderr(out)
        .spawn()
        .unwrap();
    let pid = child.id();
    let deadline = Instant::now() + Duration::from_secs(300);
    let status = loop {
        if let Some(status) = child.try_wait().unwrap() {
            break status;
        }
        if Instant::now() > deadline {
            let _ = child.kill();
            let _ = child.wait();
            let output = std::fs::read_to_string(log.path()).unwrap_or_default();
            panic!("{test} froze (PID {pid}):\n{output}");
        }
        std::thread::sleep(Duration::from_millis(20));
    };
    let output = std::fs::read_to_string(log.path()).unwrap_or_default();
    assert!(status.success(), "{test} failed in its own process (PID {pid}, {status}):\n{output}");
    // A wrong name runs no test and passes too.
    assert!(output.contains("test result: ok. 1 passed"), "{test} did not run in its own process:\n{output}");
    output.lines().filter(|l| l.starts_with("SKIP") || l.starts_with("NOTE")).for_each(|l| eprintln!("{l}"));
    false
}
