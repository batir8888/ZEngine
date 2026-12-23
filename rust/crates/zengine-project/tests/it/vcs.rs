//! Ported from tests/smoke_vcs.cpp: the Git provider against a throwaway repository (skipped when git is missing).

use std::path::Path;
use std::time::{Duration, Instant};

use zengine_core::files::{read_text_file, write_text_file};
use zengine_project::vcs::{self, VcsState};
use zengine_project::{GitProvider, VcsProvider, run_process};

fn s(v: &[&str]) -> Vec<String> {
    v.iter().map(|x| x.to_string()).collect()
}

/// Git marks objects read-only; make everything writable so the temp folder can be removed.
fn make_writable(dir: &Path) {
    let Ok(rd) = std::fs::read_dir(dir) else { return };
    for e in rd.flatten() {
        let p = e.path();
        if let Ok(m) = std::fs::symlink_metadata(&p) {
            let mut perm = m.permissions();
            #[allow(clippy::permissions_set_readonly_false)]
            perm.set_readonly(false);
            let _ = std::fs::set_permissions(&p, perm);
            if m.is_dir() {
                make_writable(&p);
            }
        }
    }
}

#[test]
fn state_names_and_registry() {
    assert_eq!(VcsState::Conflicted.name(), "Conflicted");
    assert_eq!(VcsState::Unchanged.name(), "Unchanged");
    assert!(vcs::find("Git").is_some());
    assert!(vcs::find("Perforce").is_none());
    assert_eq!(vcs::providers()[0].name(), "Git");
}

#[test]
fn run_process_errors_and_timeout() {
    let r = run_process("zengine-no-such-program", &["x"], Path::new(""), None);
    assert!(!r.ok && r.output.contains("Could not start"));

    let start = Instant::now();
    let r = if cfg!(windows) {
        run_process("ping", &["-n", "30", "127.0.0.1"], Path::new(""), Some(Duration::from_millis(300)))
    } else {
        run_process("sleep", &["30"], Path::new(""), Some(Duration::from_millis(300)))
    };
    assert!(!r.ok && r.output.ends_with("(timed out)"), "{}", r.output);
    assert!(start.elapsed() < Duration::from_secs(10));
}

#[test]
fn with_meta_files() {
    let tmp = tempfile::tempdir().unwrap();
    write_text_file(tmp.path().join("Assets/a.txt"), "x").unwrap();
    write_text_file(tmp.path().join("Assets/a.txt.meta"), "{}").unwrap();
    let files = vcs::with_meta_files(tmp.path(), &s(&["Assets/a.txt", "Assets/a.txt.meta", "Assets/b.txt"]));
    assert_eq!(files, s(&["Assets/a.txt", "Assets/a.txt.meta", "Assets/b.txt"]));
}

#[test]
fn git_provider() {
    let git = vcs::find("Git").expect("Git is registered by default");
    if !git.available() {
        eprintln!("vcs test: git not installed, skipped");
        return;
    }
    let tmp = tempfile::tempdir().unwrap();
    let repo = tmp.path().join("repo");
    let project = repo.join("Game"); // the project lives in a sub-folder of the repository
    std::fs::create_dir_all(project.join("Assets")).unwrap();
    std::fs::create_dir_all(project.join("Library")).unwrap();

    assert!(git.init(&repo).ok);
    assert!(git.is_repository(&project));
    assert_eq!(read_text_file(repo.join(".gitignore")).unwrap().lines().next(), Some("/Library/"));
    let t = Some(Duration::from_secs(60));
    run_process("git", &["config", "user.name", "ZEngine Test"], &repo, t);
    run_process("git", &["config", "user.email", "test@zengine.invalid"], &repo, t);
    run_process("git", &["config", "commit.gpgsign", "false"], &repo, t);
    // The generated ignore rules live at the repository root; copy them for the project folder.
    write_text_file(project.join(".gitignore"), "/Library/\n/Temp/\n").unwrap();

    write_text_file(project.join("Assets/a.txt"), "one\n").unwrap();
    write_text_file(project.join("Assets/a.txt.meta"), "{\"guid\":\"x\"}\n").unwrap();
    write_text_file(project.join("Library/cache.bin"), "generated").unwrap();

    let st = git.status(&project).unwrap();
    assert_eq!(st.branch, "(no commits)");
    assert_eq!(st.find("Assets/a.txt").map(|f| f.state), Some(VcsState::Untracked));
    assert!(st.find("Assets/a.txt.meta").is_some());
    assert!(st.find("Library/cache.bin").is_none()); // ignored

    let mut files = vcs::with_meta_files(&project, &s(&["Assets/a.txt"]));
    assert_eq!(files, s(&["Assets/a.txt", "Assets/a.txt.meta"]));
    files.push(".gitignore".into());
    let c = git.commit(&project, &files, "Add a \"quoted\" asset");
    assert!(c.ok, "{}", c.output);
    let st = git.status(&project).unwrap();
    assert!(st.find("Assets/a.txt").is_none() && st.find("Assets/a.txt.meta").is_none());
    assert!(!st.branch.is_empty());

    write_text_file(project.join("Assets/a.txt"), "two\n").unwrap();
    let st = git.status(&project).unwrap();
    assert_eq!(st.find("Assets/a.txt").map(|f| f.state), Some(VcsState::Modified));
    let d = git.diff(&project, "Assets/a.txt");
    assert!(d.ok && d.output.contains("+two"));
    assert!(git.revert(&project, &s(&["Assets/a.txt"])).ok);
    let text = read_text_file(project.join("Assets/a.txt")).unwrap().replace('\r', ""); // core.autocrlf may add CRs
    assert_eq!(text, "one\n");

    // Reverting an added file only stops tracking it.
    write_text_file(project.join("Assets/b.txt"), "new\n").unwrap();
    run_process("git", &["add", "Assets/b.txt"], &project, t);
    let st = git.status(&project).unwrap();
    assert_eq!(st.find("Assets/b.txt").map(|f| (f.state, f.staged)), Some((VcsState::Added, true)));
    assert!(git.revert(&project, &s(&["Assets/b.txt"])).ok);
    assert_eq!(git.status(&project).unwrap().find("Assets/b.txt").map(|f| f.state), Some(VcsState::Untracked));
    assert!(project.join("Assets/b.txt").exists());

    let hist = git.history(&project, "Assets/a.txt", 10);
    assert_eq!(hist.len(), 1);
    assert_eq!(hist[0].message, "Add a \"quoted\" asset");
    assert_eq!(hist[0].author, "ZEngine Test");

    // Deleted files are reported and can be restored.
    std::fs::remove_file(project.join("Assets/a.txt")).unwrap();
    assert_eq!(git.status(&project).unwrap().find("Assets/a.txt").map(|f| f.state), Some(VcsState::Deleted));
    assert!(git.revert(&project, &s(&["Assets/a.txt"])).ok && project.join("Assets/a.txt").exists());

    // Nothing selected; no locking without a remote.
    assert!(!git.commit(&project, &[], "x").ok);
    assert!(!GitProvider::new().supports_locking(&project));

    make_writable(tmp.path());
}
