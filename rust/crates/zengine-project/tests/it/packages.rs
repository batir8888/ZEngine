//! Ported from tests/smoke_packages.cpp: registries (offline cache, scoped, HTTP), local folders, archives, Git,
//! embedded packages, transitive resolution, pins, errors, mounts, samples and undo. The asset database checks of
//! the C++ test are left to zengine-assets.

use std::io::{BufRead, BufReader, Write};
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde_json::json;
use zengine_core::Json;
use zengine_core::files::{read_text_file, write_text_file};
use zengine_project::{PackageManager, PackageSource, compare_sem_ver, run_process, vcs};

fn pkg(dir: &Path, json: &str) {
    std::fs::create_dir_all(dir).unwrap();
    write_text_file(dir.join("package.json"), json).unwrap();
}

fn builtin_registry() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../packages")
}

fn s(p: &Path) -> String {
    p.to_string_lossy().into_owned()
}

fn generic(p: &Path) -> String {
    s(p).replace('\\', "/")
}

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

fn make_zip(file: &Path, entries: &[(&str, &str)]) {
    let mut z = zip::ZipWriter::new(std::fs::File::create(file).unwrap());
    for (name, text) in entries {
        z.start_file(*name, zip::write::SimpleFileOptions::default()).unwrap();
        z.write_all(text.as_bytes()).unwrap();
    }
    z.finish().unwrap();
}

fn make_tgz(entries: &[(&str, &str)]) -> Vec<u8> {
    let gz = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
    let mut t = tar::Builder::new(gz);
    for (name, text) in entries {
        let mut h = tar::Header::new_gnu();
        h.set_size(text.len() as u64);
        h.set_mode(0o644);
        h.set_cksum();
        t.append_data(&mut h, name, text.as_bytes()).unwrap();
    }
    t.into_inner().unwrap().finish().unwrap()
}

#[test]
fn compare_semantic_versions() {
    assert!(compare_sem_ver("1.2.0", "1.10.0") < 0);
    assert!(compare_sem_ver("2.0.0", "2.0.0-preview.1") > 0);
    assert_eq!(compare_sem_ver("1.0", "1.0.0"), 0);
    assert!(compare_sem_ver("1.0.0-preview.1", "1.0.0-preview.2") < 0);
}

#[test]
fn package_manager() {
    let tmp = tempfile::tempdir().unwrap();
    let work = tmp.path();
    let project = work.join("Project");
    std::fs::create_dir_all(project.join("Assets")).unwrap();
    std::fs::create_dir_all(project.join("Packages")).unwrap();
    let builtin = builtin_registry();
    assert!(builtin.join("com.zengine.motion/1.1.0/package.json").exists());

    // A scoped registry for com.acme.*, and a default registry that also (wrongly) offers com.acme.tools.
    let acme = work.join("AcmeRegistry");
    let other = work.join("OtherRegistry");
    pkg(&acme.join("tools-2.0.0"), r#"{"name":"com.acme.tools","version":"2.0.0","displayName":"Acme Tools"}"#);
    pkg(&other.join("tools-3.0.0"), r#"{"name":"com.acme.tools","version":"3.0.0"}"#);
    pkg(&other.join("future"), r#"{"name":"com.other.future","version":"1.0.0","zengine":"99.0.0"}"#);
    // A local package that needs a newer com.zengine.motion than debug-gizmos does.
    let local = work.join("Local/com.local.thing");
    pkg(&local, r#"{"name":"com.local.thing","version":"0.1.0","dependencies":{"com.zengine.motion":"1.1.0"}}"#);
    write_text_file(local.join("Runtime/Thing.cs"), "public class Thing {}\n").unwrap();
    // An archive.
    make_zip(
        &work.join("zip-pkg.zip"),
        &[
            ("package/package.json", r#"{"name":"com.zip.pkg","version":"1.0.0"}"#),
            ("package/Runtime/Zip.cs", "class Zip {}\n"),
        ],
    );
    // A Git repository with a tag.
    let repo = work.join("gitpkg.git");
    pkg(&repo, r#"{"name":"com.git.pkg","version":"0.3.0"}"#);
    let have_git = vcs::find("Git").is_some_and(|g| g.available());
    if have_git {
        let t = Some(Duration::from_secs(60));
        run_process("git", &["init", "-q"], &repo, t);
        run_process("git", &["config", "user.name", "ZEngine Test"], &repo, t);
        run_process("git", &["config", "user.email", "test@zengine.invalid"], &repo, t);
        run_process("git", &["config", "commit.gpgsign", "false"], &repo, t);
        run_process("git", &["add", "-A"], &repo, t);
        assert!(run_process("git", &["commit", "-q", "-m", "v0.3.0"], &repo, t).ok);
        run_process("git", &["tag", "v0.3.0"], &repo, t);
    } else {
        eprintln!("packages test: git not installed, Git package skipped");
    }
    // An embedded package.
    pkg(&project.join("Packages/com.embedded.kit"), r#"{"name":"com.embedded.kit","version":"1.0.0"}"#);

    let mut manifest = json!({
        "dependencies": {
            "com.zengine.debug-gizmos": "1.0.0",
            "com.acme.tools": "2.0.0",
            "com.local.thing": "file:../../Local/com.local.thing",
            "com.zip.pkg": "file:../../zip-pkg.zip",
        }
    });
    if have_git {
        let url = format!("git+file:///{}#v0.3.0", generic(&repo).trim_start_matches('/'));
        manifest["dependencies"]["com.git.pkg"] = url.into();
    }
    manifest["scopedRegistries"] = json!([{ "name": "Acme", "url": s(&acme), "scopes": ["com.acme"] }]);
    manifest["registry"] = s(&other).into();

    let mut pm = PackageManager::new();
    pm.set_project(&project, &builtin);
    assert!(pm.save_manifest(&manifest));
    let mut errors = Vec::new();
    assert!(pm.resolve(&mut errors), "{errors:?}");
    let motion = pm.find("com.zengine.motion").unwrap();
    // The highest request wins.
    assert!(motion.info.version == "1.1.0" && !motion.direct && motion.depth == 1);
    assert_eq!(motion.required_by.len(), 2);
    assert_eq!(motion.source, PackageSource::Builtin);
    let acme_tools = pm.find("com.acme.tools").unwrap();
    assert!(acme_tools.registry == "Acme" && acme_tools.info.version == "2.0.0");
    assert_eq!(pm.versions_of("com.acme.tools").len(), 1); // the other registry may not serve the scope
    assert_eq!(pm.find("com.local.thing").map(|p| p.source), Some(PackageSource::Local));
    assert_eq!(pm.find("com.zip.pkg").map(|p| p.source), Some(PackageSource::Archive));
    assert!(pm.find("com.zip.pkg").unwrap().dir.join("Runtime/Zip.cs").exists());
    assert_eq!(pm.find("com.embedded.kit").map(|p| p.source), Some(PackageSource::Embedded));
    if have_git {
        let g = pm.find("com.git.pkg").unwrap();
        assert!(g.source == PackageSource::Git && g.git_hash.len() == 40 && g.info.version == "0.3.0");
    }
    assert_eq!(pm.latest_version("com.zengine.motion"), "1.1.0");
    assert!(pm.read_changelog("com.zengine.motion").contains("1.1.0"));
    assert_eq!(pm.generation(), 1);

    // The lock file keeps the C++ key order.
    let lock: Json =
        serde_json::from_str(&read_text_file(project.join("Packages/packages-lock.json")).unwrap()).unwrap();
    let m = &lock["dependencies"]["com.zengine.motion"];
    let keys: Vec<&str> = m.as_object().unwrap().keys().map(String::as_str).collect();
    assert_eq!(keys, ["version", "depth", "source", "spec", "registry", "dependencies"]);
    assert_eq!(m["source"], "builtin");
    assert_eq!(m["spec"], "dependency");
    assert_eq!(lock["dependencies"]["com.embedded.kit"]["source"], "embedded");
    if have_git {
        assert_eq!(lock["dependencies"]["com.git.pkg"]["hash"].as_str().unwrap().len(), 40);
        // A second resolve reuses the pinned commit.
        assert!(pm.resolve(&mut errors), "{errors:?}");
    }

    // Samples are copied into Assets.
    let sample = pm.import_sample("com.zengine.motion", 0);
    assert_eq!(sample.as_deref(), Some("Assets/Samples/Motion Helpers/1.1.0/Orbiting Lights"));
    assert!(project.join("Assets/Samples/Motion Helpers/1.1.0/Orbiting Lights/OrbitingLightsSetup.cs").exists());
    assert!(pm.import_sample("com.zengine.motion", 5).is_none());

    // A direct pin wins over what dependencies ask for.
    assert!(pm.add_dependency("com.zengine.motion", "1.0.0"));
    assert!(pm.resolve(&mut errors), "{errors:?}");
    let motion = pm.find("com.zengine.motion").unwrap();
    assert!(motion.info.version == "1.0.0" && motion.direct);

    // Errors keep the previous resolution: unknown version, incompatible editor version.
    assert!(pm.add_dependency("com.zengine.motion", "5.0.0"));
    assert!(!pm.resolve(&mut errors));
    assert!(!errors.is_empty() && errors[0].contains("5.0.0"), "{errors:?}");
    assert_eq!(pm.find("com.zengine.motion").unwrap().info.version, "1.0.0");
    assert!(pm.can_undo());
    assert!(pm.undo_last_change());
    assert_eq!(pm.manifest()["dependencies"]["com.zengine.motion"], "1.0.0");
    assert!(pm.add_dependency("com.other.future", "1.0.0"));
    assert!(!pm.resolve(&mut errors));
    assert!(errors.iter().any(|e| e.contains("requires ZEngine 99.0.0")), "{errors:?}");
    assert!(pm.remove_dependency("com.other.future"));
    assert!(!pm.remove_dependency("com.other.future"));

    // Removing a dependency drops the packages only it needed; the manifest keeps its order.
    assert!(pm.remove_dependency("com.zengine.debug-gizmos"));
    let deps: Vec<String> = pm.manifest()["dependencies"].as_object().unwrap().keys().cloned().collect();
    assert_eq!(deps[..3], ["com.acme.tools", "com.local.thing", "com.zip.pkg"]);
    assert!(pm.resolve(&mut errors), "{errors:?}");
    assert!(pm.find("com.zengine.debug-gizmos").is_none() && pm.find("com.zengine.motion").is_some());

    // Mounts are readable without the manager (player builds, the script compiler).
    let mounts = PackageManager::read_mounts(&project);
    assert_eq!(mounts.len(), pm.resolved().len());
    assert_eq!(mounts, pm.mounts().into_iter().map(|(n, p)| (n, PathBuf::from(generic(&p)))).collect::<Vec<_>>());

    make_writable(work);
}

#[test]
fn read_mounts_without_resolving() {
    let tmp = tempfile::tempdir().unwrap();
    let project = tmp.path();
    pkg(&project.join("Packages/b-folder"), r#"{"name":"com.b","version":"1.0.0"}"#);
    pkg(&project.join("Packages/a-folder"), r#"{"name":"com.a","version":"1.0.0"}"#);
    std::fs::create_dir_all(project.join("Packages/not-a-package")).unwrap();
    let m = PackageManager::read_mounts(project);
    assert_eq!(m.iter().map(|(n, _)| n.as_str()).collect::<Vec<_>>(), ["com.a", "com.b"]);
}

/// Serves `files` (path -> body) over HTTP/1.0 until the test ends.
fn serve(files: Vec<(String, Vec<u8>)>) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(mut stream) = stream else { continue };
            let mut reader = BufReader::new(stream.try_clone().unwrap());
            let mut line = String::new();
            let _ = reader.read_line(&mut line);
            loop {
                let mut h = String::new();
                if reader.read_line(&mut h).unwrap_or(0) == 0 || h == "\r\n" || h == "\n" {
                    break;
                }
            }
            let path = line.split_whitespace().nth(1).unwrap_or("/").to_owned();
            let (status, body) = match files.iter().find(|(p, _)| *p == path) {
                Some((_, b)) => ("200 OK", b.clone()),
                None => ("404 Not Found", Vec::new()),
            };
            let head = format!("HTTP/1.0 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", body.len());
            let _ = stream.write_all(head.as_bytes());
            let _ = stream.write_all(&body);
        }
    });
    format!("http://{addr}/")
}

#[test]
fn http_registry_with_tgz_archives() {
    let tgz = make_tgz(&[
        ("package/package.json", r#"{"name":"com.web.pkg","version":"1.2.0","dependencies":{"com.web.dep":"0.1.0"}}"#),
        ("package/Runtime/Web.cs", "class Web {}\n"),
    ]);
    let dep = make_tgz(&[("package.json", r#"{"name":"com.web.dep","version":"0.1.0"}"#)]);
    let index = json!({ "packages": [
        { "name": "com.web.pkg", "version": "1.2.0", "dependencies": { "com.web.dep": "0.1.0" }, "archive": "web-1.2.0.tgz" },
        { "name": "com.web.pkg", "version": "1.3.0-preview.1", "archive": "missing.tgz" },
        { "name": "com.web.dep", "version": "0.1.0", "archive": "dep-0.1.0.tgz" },
    ]});
    let url = serve(vec![
        ("/index.json".into(), index.to_string().into_bytes()),
        ("/web-1.2.0.tgz".into(), tgz),
        ("/dep-0.1.0.tgz".into(), dep),
    ]);

    let tmp = tempfile::tempdir().unwrap();
    let project = tmp.path().join("Project");
    let mut pm = PackageManager::new();
    pm.set_project(&project, Path::new(""));
    assert!(pm.save_manifest(&json!({ "dependencies": { "com.web.pkg": "1.2.0" }, "registry": url })));
    assert_eq!(pm.registries().len(), 1);
    assert_eq!(pm.versions_of("com.web.pkg"), ["1.3.0-preview.1", "1.2.0"]);
    assert_eq!(pm.latest_version("com.web.pkg"), "1.2.0");
    let mut errors = Vec::new();
    assert!(pm.resolve(&mut errors), "{errors:?}");
    let p = pm.find("com.web.pkg").unwrap();
    assert!(p.source == PackageSource::Registry && p.registry == "Default" && p.direct);
    assert!(p.dir.join("Runtime/Web.cs").exists());
    let d = pm.find("com.web.dep").unwrap();
    assert!(!d.direct && d.depth == 1 && d.required_by == ["com.web.pkg"]);

    // A version whose archive cannot be downloaded is an error.
    assert!(pm.add_dependency("com.web.pkg", "1.3.0-preview.1"));
    assert!(!pm.resolve(&mut errors));
    assert!(errors[0].contains("Download failed"), "{errors:?}");
}

#[test]
fn bad_specs_are_errors() {
    let tmp = tempfile::tempdir().unwrap();
    let project = tmp.path().join("Project");
    pkg(&tmp.path().join("wrong"), r#"{"name":"com.actually.other","version":"1.0.0"}"#);
    let mut pm = PackageManager::new();
    pm.set_project(&project, Path::new(""));
    assert!(pm.save_manifest(&json!({ "dependencies": {
        "com.number": 1,
        "com.missing": "file:../../nowhere",
        "com.wrong": "file:../../wrong",
    }})));
    let mut errors = Vec::new();
    assert!(!pm.resolve(&mut errors));
    assert_eq!(errors.len(), 3, "{errors:?}");
    assert!(errors[0].contains("must be a string"));
    assert!(errors[1].contains("neither a folder nor an archive"));
    assert!(errors[2].contains("is named 'com.actually.other'"));
    assert!(pm.resolved().is_empty() && pm.generation() == 0);
}

#[test]
fn resolve_without_registry_deps_skips_http_registry() {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};

    let hits = Arc::new(AtomicUsize::new(0));
    let hits_srv = hits.clone();
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    std::thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            hits_srv.fetch_add(1, Ordering::SeqCst);
            let mut s = stream;
            let _ = s.write_all(b"HTTP/1.0 500 Error\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
        }
    });

    let tmp = tempfile::tempdir().unwrap();
    let project = tmp.path().join("Project");
    pkg(&project.join("Packages/com.emb.only"), r#"{"name":"com.emb.only","version":"1.0.0"}"#);
    let mut pm = PackageManager::new();
    pm.set_project(&project, Path::new(""));
    assert!(pm.save_manifest(&json!({ "dependencies": {}, "registry": format!("http://{addr}/") })));
    let mut errors = Vec::new();
    assert!(pm.resolve(&mut errors), "{errors:?}");
    assert_eq!(hits.load(Ordering::SeqCst), 0, "resolve() must not contact HTTP registries without registry deps");
}
