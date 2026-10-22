//! The editor executable exits cleanly. GPU objects left in thread-locals (the window layer keeps the views of
//! render targets shown in panels) used to destroy the device during process exit, after the Vulkan driver had
//! started unloading: an access violation at exit. In-process tests cannot see this, so this one runs the binary.

use std::process::Command;

#[test]
fn editor_exits_with_code_zero() {
    if let Err(e) = zengine_render::Renderer::headless() {
        if std::env::var_os("CI").is_some() {
            return eprintln!("skipped: {e}");
        }
        panic!("{e}");
    }
    let dir = tempfile::tempdir().unwrap();
    let project = dir.path().join("Proj");
    assert!(zengine_engine::create_project_on_disk(&project, "Proj"));
    // The Game view is brought forward and the Frame Debugger opened, so panels show render targets.
    let script = dir.path().join("script.json");
    std::fs::write(
        &script,
        r#"{"steps": [{"wait": 3, "command": "frame-debug"}, {"wait": 5, "command": "frame-event:2"}]}"#,
    )
    .unwrap();
    for extra in [&[][..], &["--test-script", script.to_str().unwrap()][..]] {
        let out = Command::new(env!("CARGO_BIN_EXE_zengine-editor"))
            .arg("--project")
            .arg(&project)
            .args(["--headless", "--frames", "20"])
            .args(extra)
            .env("ZENGINE_EDITOR_USER_DIR", dir.path().join("user"))
            .output()
            .unwrap();
        assert_eq!(
            out.status.code(),
            Some(0),
            "editor {extra:?} exited with {:?}\nstdout: {}\nstderr: {}",
            out.status,
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
    }
}
