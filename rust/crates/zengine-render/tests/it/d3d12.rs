//! The engine's own D3D12 backend (backlog G-1), under the D3D12 debug layer.
//!
//! Each test runs again in a process of its own (`alone`): D3D12 gives one device per adapter to the whole process,
//! so the info queue would hold the messages of wgpu's DX12 devices of other tests, and turning the debug layer on
//! removes a device created before.

use std::time::{Duration, Instant};
use zengine_render::d3d12::Device;

/// Set in the process `alone` starts.
const ALONE: &str = "ZENGINE_TEST_ALONE";

/// True in the process of its own; elsewhere runs `test` (the full name) there and checks it passed.
fn alone(test: &str) -> bool {
    if std::env::var_os(ALONE).is_some() {
        return true;
    }
    let log = tempfile::NamedTempFile::new().unwrap();
    let out = log.reopen().unwrap();
    let mut child = std::process::Command::new(std::env::current_exe().unwrap())
        .args(["--exact", test, "--nocapture"])
        .env(ALONE, "1")
        .stdout(out.try_clone().unwrap())
        .stderr(out)
        .spawn()
        .unwrap();
    let deadline = Instant::now() + Duration::from_secs(60);
    let status = loop {
        if let Some(status) = child.try_wait().unwrap() {
            break status;
        }
        if Instant::now() > deadline {
            child.kill().unwrap();
            panic!("{test} froze");
        }
        std::thread::sleep(Duration::from_millis(20));
    };
    let output = std::fs::read_to_string(log.path()).unwrap_or_default();
    assert!(status.success(), "{test} failed in its own process:\n{output}");
    // A wrong name runs no test and passes too.
    assert!(output.contains("test result: ok. 1 passed"), "{test} did not run in its own process:\n{output}");
    output.lines().filter(|l| l.starts_with("SKIP")).for_each(|l| eprintln!("{l}"));
    false
}

/// A device with the debug layer, or None (with a SKIP line) where this machine has no D3D12 hardware device or no
/// debug layer (Graphics Tools).
fn device() -> Option<Device> {
    match Device::new(true) {
        Ok(d) => Some(d),
        Err(e) => {
            eprintln!("SKIP: {e}");
            None
        }
    }
}

#[test]
fn clears_a_texture_and_reads_it_back() {
    if !alone("d3d12::clears_a_texture_and_reads_it_back") {
        return;
    }
    let Some(device) = device() else { return };
    let t = device.create_render_texture(5, 3).unwrap();
    let mut list = device.command_list().unwrap();
    list.clear(&t, [1.0, 0.5, 0.0, 1.0]);
    device.submit(list).unwrap();
    let px = device.read_back(&t).unwrap();
    assert_eq!(px.len(), 5 * 3 * 4);
    for p in px.chunks(4) {
        assert_eq!(p[0], 255);
        assert!(p[1].abs_diff(128) <= 1, "{p:?}");
        assert_eq!((p[2], p[3]), (0, 255));
    }

    // A second clear on a texture left in the copy state: the barriers follow the state.
    let mut list = device.command_list().unwrap();
    list.clear(&t, [0.0, 0.0, 1.0, 0.0]);
    device.submit(list).unwrap();
    assert!(device.read_back(&t).unwrap().chunks(4).all(|p| p == [0, 0, 255, 0]));

    let messages = device.debug_messages();
    assert!(messages.is_empty(), "debug layer: {messages:#?}");
    assert!(!device.name.is_empty());
}
