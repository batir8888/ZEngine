//! Ported from tests/smoke_core.cpp (TestProjectLock, TestProjectVersion).

use zengine_core::files::{read_text_file, write_text_file};
use zengine_project::{
    EDITOR_VERSION, PROJECT_FORMAT, ProjectLock, VersionCheck, check_project_version, compare_versions,
    read_project_version, upgrade_project,
};

#[test]
fn project_lock() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    {
        let mut a = ProjectLock::new();
        let mut b = ProjectLock::new();
        assert!(a.acquire(root).is_ok() && a.held());
        // A second editor is refused and learns who holds the project.
        assert_eq!(b.acquire(root), Err(std::process::id()));
        assert!(!b.held());
        a.release();
        assert!(!a.held());
        assert!(b.acquire(root).is_ok()); // a released lock can be taken over
        assert!(root.join("Temp").join("EditorLock").exists());
    }
    // The lock file disappears with its owner on Windows (FILE_FLAG_DELETE_ON_CLOSE); on Unix the flock goes away
    // and the file is reused.
    #[cfg(windows)]
    assert!(!root.join("Temp").join("EditorLock").exists());
    let mut c = ProjectLock::new();
    // The CLI probes for a running editor and immediately reopens the lock for offline writes.
    for _ in 0..100 {
        assert!(c.acquire(root).is_ok());
        c.release();
    }
}

#[test]
fn activate_unknown_process() {
    assert!(!ProjectLock::activate_process_window(0));
}

#[test]
fn project_version() {
    assert!(compare_versions("0.4.0", "0.10.0") < 0);
    assert_eq!(compare_versions("1.2", "1.2.0"), 0);
    assert!(compare_versions("6000.6.0f1", "6000.5.9") > 0);

    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    std::fs::create_dir_all(root.join("ProjectSettings")).unwrap();
    write_text_file(root.join(".gitignore"), "/Library/\n").unwrap();

    // A project from before version files: older, upgraded step by step.
    let v = read_project_version(root);
    assert!(v.editor_version.is_empty() && v.format == 1);
    assert_eq!(check_project_version(&v), VersionCheck::Older);
    let mut log = Vec::new();
    assert!(upgrade_project(root, &mut log));
    assert_eq!(log.len(), (PROJECT_FORMAT - 1) as usize);
    let ignore = read_text_file(root.join(".gitignore")).unwrap();
    assert_eq!(ignore, "/Library/\n/Temp/\n");
    let v = read_project_version(root);
    assert!(v.editor_version == EDITOR_VERSION && v.format == PROJECT_FORMAT);
    assert_eq!(check_project_version(&v), VersionCheck::Same);
    // Same file format as the C++ editor.
    assert_eq!(
        read_text_file(root.join("ProjectSettings").join("ProjectVersion.json")).unwrap(),
        format!("{{\n  \"editorVersion\": \"{EDITOR_VERSION}\",\n  \"formatVersion\": 2\n}}\n")
    );

    // A newer editor's project is reported as such.
    let file = root.join("ProjectSettings").join("ProjectVersion.json");
    write_text_file(&file, r#"{"editorVersion":"99.0.0","formatVersion":2}"#).unwrap();
    assert_eq!(check_project_version(&read_project_version(root)), VersionCheck::Newer);
    write_text_file(&file, r#"{"editorVersion":"0.1.0","formatVersion":99}"#).unwrap();
    assert_eq!(check_project_version(&read_project_version(root)), VersionCheck::Newer);
}
