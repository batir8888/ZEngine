//! The engine with the managed runtime (port of tests/smoke_testing.cpp): scripts compiled by `Engine::initialize`,
//! background compilation, play mode with script components, and the test framework (discovery, an Edit Mode run
//! with a test that creates scene objects, the NUnit report, scene restore, Play Mode tests over real frames, a
//! filtered blocking run).
//!
//! One test per process: CoreCLR cannot be started twice. PrismEngine.dll comes from `PRISM_MANAGED_DIR` or is
//! built with `dotnet build`; without .NET the test is skipped.

use std::path::{Path, PathBuf};
use std::process::Command;

use prism_engine::{Engine, EngineConfig, PlayState, TestSession, create_project_on_disk};
use prism_script::find_hostfxr;

fn managed_dir() -> Option<PathBuf> {
    if let Some(dir) = std::env::var_os("PRISM_MANAGED_DIR").map(PathBuf::from) {
        return dir.join("PrismEngine.dll").exists().then_some(dir);
    }
    let csproj = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../managed/PrismEngine/PrismEngine.csproj");
    if !csproj.exists() {
        eprintln!("skipped: {} not found", csproj.display());
        return None;
    }
    let out = Path::new(env!("CARGO_TARGET_TMPDIR")).join("prism-managed-engine");
    let status = Command::new("dotnet")
        .arg("build")
        .arg(&csproj)
        .args(["-c", "Release", "-o"])
        .arg(&out)
        .args(["--nologo", "-v:minimal"])
        .env("DOTNET_CLI_TELEMETRY_OPTOUT", "1")
        .env("DOTNET_NOLOGO", "1")
        .status();
    match status {
        Ok(s) if s.success() => Some(out),
        Ok(s) => {
            eprintln!("skipped: dotnet build of PrismEngine failed ({s})");
            None
        }
        Err(e) => {
            eprintln!("skipped: dotnet is not available ({e})");
            None
        }
    }
}

fn write(path: &Path, text: &str) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, text).unwrap();
}

const EDIT_TESTS: &str = r#"using System.Collections.Generic;
using System.Threading.Tasks;
using PrismEngine;
using PrismEngine.Testing;

public class MathTests
{
    static int oneTime;
    int setups;
    [OneTimeSetUp] public void Once() { oneTime++; }
    [SetUp] public void Before() { setups++; }

    [Test] public void Adds() { Assert.AreEqual(4, 2 + 2); }
    [Test] public void FailsOnPurpose() { Assert.AreEqual(5, 2 + 2, "math is hard"); }
    [TestCase(1, 2, 3)]
    [TestCase(2, 2, 4)]
    public void Sum(int a, int b, int c) { Assert.AreEqual(c, a + b); }
    [TestCase(3, ExpectedResult = 9)] public int Square(int x) => x * x;
    static IEnumerable<object[]> Pairs() { yield return new object[] { 1, 1 }; yield return new object[] { 2, 4 }; }
    [TestCaseSource(nameof(Pairs))] public void FromSource(int x, int sq) { Assert.AreEqual(sq, x * x); }
    [Test, Ignore("not ready")] public void Skipped() { }
    [Test] public async Task AsyncWorks() { await Task.Delay(20); await Task.Yield(); Assert.IsTrue(setups > 0); }
    [Test] public void ThrowsCheck() { Assert.Throws<System.ArgumentException>(() => throw new System.ArgumentException("x")); }
    [Test] public void UnexpectedError() { Debug.LogError("oops"); }
    [Test] public void ExpectedError() { LogAssert.Expect(LogType.Error, "fine"); Debug.LogError("fine"); }
    [Test, Performance] public void Perf()
    {
        Measure.Method(() => { var l = new List<int>(); for (int i = 0; i < 1000; i++) l.Add(i); }, 2, 5);
    }
    [Test] public void OneTimeSetUpRanOnce() { Assert.AreEqual(1, oneTime); }
    [Test] public void SceneObjectsInEditMode()
    {
        var go = new GameObject("EditModeObject");
        Assert.IsNotNull(GameObject.Find("EditModeObject"));
    }
}
"#;

const PLAY_TESTS: &str = r#"using System.Collections;
using PrismEngine;
using PrismEngine.Testing;

public class Mover : MonoBehaviour
{
    public float speed = 2f;
    void Update() { transform.position += Vector3.right * speed * Time.deltaTime; }
}

public class Thrower : MonoBehaviour { void Update() { throw new System.Exception("bad"); } }

public class PlayTests
{
    [PrismTest] public IEnumerator MovesOverFrames()
    {
        var go = new GameObject("M");
        go.AddComponent<Mover>();
        yield return null;
        float x0 = go.transform.position.x;
        yield return new WaitForSeconds(0.5f);
        Assert.Greater(go.transform.position.x, x0 + 0.5f);
    }
    [PrismTest] public IEnumerator Nested() { yield return Wait(3); Assert.IsNull(GameObject.Find("M"), "objects of earlier tests are cleaned up"); }
    IEnumerator Wait(int n) { for (int i = 0; i < n; i++) yield return null; }
    [PrismTest] public IEnumerator ExceptionInBehaviourFails() { new GameObject("T").AddComponent<Thrower>(); yield return null; yield return null; }
    [PrismTest, Timeout(200)] public IEnumerator TimesOut() { while (true) yield return null; }
}
"#;

fn status<'a>(s: &'a TestSession, suffix: &str) -> &'a str {
    s.results().iter().find(|r| r.id.ends_with(suffix)).map_or("<missing>", |r| r.status.as_str())
}

#[test]
fn engine_with_managed_scripts() {
    let Some(dir) = managed_dir() else { return };
    if find_hostfxr().is_none() {
        eprintln!("skipped: hostfxr not found (no .NET runtime installed)");
        return;
    }
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join("TestFw");
    assert!(create_project_on_disk(&root, "TestFw"));
    let assets = root.join("Assets");
    write(
        &assets.join("Tests/Editor/Game.EditTests.asmdef"),
        r#"{ "name": "Game.EditTests", "includePlatforms": ["Editor"], "defineConstraints": ["PRISM_INCLUDE_TESTS"] }"#,
    );
    write(&assets.join("Tests/Editor/MathTests.cs"), EDIT_TESTS);
    write(
        &assets.join("Tests/Play/Game.PlayTests.asmdef"),
        r#"{ "name": "Game.PlayTests", "defineConstraints": ["PRISM_INCLUDE_TESTS"] }"#,
    );
    write(&assets.join("Tests/Play/PlayTests.cs"), PLAY_TESTS);

    let engine = Engine::new();
    let cfg = EngineConfig {
        project_root: root.clone(),
        managed_dir: dir,
        audio: false,
        graphics: false,
        ..Default::default()
    };
    assert!(engine.initialize(cfg));
    assert!(engine.scripts().ready());
    assert!(engine.scripts_ok(), "{}", engine.script_diagnostics());
    assert!(engine.scripts().has_type("Spinner") && engine.scripts().has_type("Launcher"));
    assert!(!engine.script_sources_changed());
    assert!(root.join("Library/ScriptAssemblies/Assembly-CSharp.dll").exists());

    // Background compilation after a source change.
    write(&assets.join("Scripts/Extra.cs"), "using PrismEngine;\npublic class Extra : MonoBehaviour { }\n");
    assert!(engine.script_sources_changed());
    assert!(engine.begin_rebuild_scripts_async());
    assert!(engine.script_rebuild_running());
    engine.wait_script_rebuild();
    assert!(!engine.script_rebuild_running());
    assert!(engine.scripts_ok(), "{}", engine.script_diagnostics());
    assert!(engine.scripts().has_type("Extra"));
    // Compile errors keep play mode closed.
    write(&assets.join("Scripts/Broken.cs"), "public class Broken : PrismEngine.MonoBehaviour { int }\n");
    assert!(!engine.rebuild_scripts());
    assert!(engine.script_diagnostics().contains("Broken.cs"));
    assert!(!engine.enter_play());
    std::fs::remove_file(assets.join("Scripts/Broken.cs")).unwrap();
    assert!(engine.rebuild_scripts());

    // Play mode with script components.
    assert!(engine.open_scene("Assets/Scenes/Main.scene"));
    let objects = engine.scene().borrow().objects().len();
    assert!(engine.enter_play());
    for _ in 0..10 {
        engine.tick(1.0 / 60.0);
    }
    assert_eq!(engine.frame_count.get(), 10);
    engine.exit_play();
    assert_eq!(engine.scene().borrow().objects().len(), objects);

    // Discovery.
    let list = TestSession::list(&engine);
    let tests = list.as_array().expect("test list");
    let edit = tests.iter().filter(|t| t["mode"] == "edit").count();
    assert_eq!((edit, tests.len() - edit), (15, 4), "{list}");

    // Edit Mode run.
    {
        let mut s = TestSession::new();
        s.start(&engine, "edit", &[], "", &[]).unwrap();
        for _ in 0..2000 {
            if !s.running() {
                break;
            }
            s.update(&engine, 1.0 / 60.0);
            std::thread::sleep(std::time::Duration::from_millis(1)); // async tests need real time to pass
        }
        assert!(!s.running());
        for r in s.results().iter().filter(|r| r.status != "Passed") {
            println!("  {} {}: {}", r.status, r.id, r.message);
        }
        assert_eq!((s.total(), s.count("Passed"), s.count("Failed"), s.count("Skipped")), (15, 12, 2, 1));
        assert_eq!(status(&s, "MathTests.SceneObjectsInEditMode"), "Passed");
        assert_eq!(status(&s, "MathTests.Sum(1,2,3)"), "Passed");
        assert_eq!(status(&s, "MathTests.Square(3)"), "Passed");
        assert_eq!(status(&s, "MathTests.FromSource(2,4)"), "Passed");
        assert_eq!(status(&s, "MathTests.AsyncWorks"), "Passed");
        assert_eq!(status(&s, "MathTests.ExpectedError"), "Passed");
        assert_eq!(status(&s, "MathTests.OneTimeSetUpRanOnce"), "Passed");
        let f = s.results().iter().find(|r| r.id.ends_with("MathTests.FailsOnPurpose")).unwrap();
        assert!(f.status == "Failed" && f.message.contains("math is hard") && f.message.contains("Expected: 5"));
        assert!(f.stack.contains("(at Assets/Tests/Editor/MathTests.cs:14)"), "{}", f.stack);
        let u = s.results().iter().find(|r| r.id.ends_with("MathTests.UnexpectedError")).unwrap();
        assert!(u.message.contains("Unhandled log message: [Error] oops"));
        let p = s.results().iter().find(|r| r.id.ends_with("MathTests.Perf")).unwrap();
        assert!(p.performance.as_array().is_some_and(|a| a.len() == 1 && a[0]["samples"] == 5));
        let xml = root.join("TestResults/edit.xml");
        assert!(s.write_report(&engine, &xml));
        let text = std::fs::read_to_string(&xml).unwrap();
        assert!(text.contains("<test-run") && text.contains("total=\"15\"") && text.contains("failed=\"2\""));
        assert!(text.contains("name=\"Sum(2,2,4)\"") && text.contains("<![CDATA[math is hard"));
        assert!(text.contains("type=\"TestFixture\""));
    }
    // The scene is as it was (the Edit Mode test created an object).
    assert_eq!(engine.scene().borrow().objects().len(), objects);
    assert!(engine.scene().borrow().find_by_name("EditModeObject").is_none());
    assert_eq!(engine.scene().borrow().path, "Assets/Scenes/Main.scene");
    assert!(!engine.scene_dirty());
    assert_eq!(engine.state(), PlayState::Edit);

    // Play Mode: tests run in an empty scene over real frames.
    {
        let mut s = TestSession::new();
        s.start(&engine, "play", &[], "", &[]).unwrap();
        assert!(engine.state() == PlayState::Playing && engine.scene().borrow().objects().is_empty());
        for _ in 0..2000 {
            if !s.running() {
                break;
            }
            engine.tick(1.0 / 60.0);
            s.update(&engine, 1.0 / 60.0);
            std::thread::sleep(std::time::Duration::from_millis(1)); // [Timeout] is measured in real time
        }
        assert!(!s.running());
        for r in s.results() {
            println!("  play {} {} {}", r.status, r.id, r.message);
        }
        assert_eq!(status(&s, "PlayTests.MovesOverFrames"), "Passed");
        assert_eq!(status(&s, "PlayTests.Nested"), "Passed");
        assert_eq!(status(&s, "PlayTests.ExceptionInBehaviourFails"), "Failed");
        let t = s.results().iter().find(|r| r.id.ends_with("PlayTests.TimesOut")).unwrap();
        assert!(t.status == "Failed" && t.message.contains("200 ms"), "{}", t.message);
        assert_eq!(engine.state(), PlayState::Edit);
    }
    assert_eq!(engine.scene().borrow().objects().len(), objects);
    assert_eq!(engine.scene().borrow().path, "Assets/Scenes/Main.scene");

    // Blocking run with a filter (command-line path).
    let summary = TestSession::run_blocking(&engine, "edit", "MathTests.Sum", &root.join("TestResults/filtered.xml"))
        .expect("filtered run passes");
    assert!(summary.starts_with("2 test(s): 2 passed"), "{summary}");

    engine.shutdown();
    assert!(!engine.scripts().ready());
}
