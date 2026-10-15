// Test framework smoke test: discovery, Edit/Play Mode runs, parameterized/async/coroutine tests, LogAssert,
// performance samples and the NUnit XML report (FR-PLY-06).
#include "TestCompat.h"

#include <cstdio>

#include "prism/Engine.h"
#include "prism/TestSession.h"

using namespace prism;

static int g_failures = 0;
#define CHECK(cond)                                                                                \
    do {                                                                                           \
        if (!(cond)) { std::printf("FAIL %s:%d  %s\n", __FILE__, __LINE__, #cond); ++g_failures; } \
    } while (0)

static fs::path ExeDir() {
    wchar_t buf[MAX_PATH];
    GetModuleFileNameW(nullptr, buf, MAX_PATH);
    return fs::path(buf).parent_path();
}

static const TestResult* Find(const TestSession& s, const std::string& suffix) {
    for (auto& r : s.Results())
        if (r.id.size() >= suffix.size() && r.id.compare(r.id.size() - suffix.size(), suffix.size(), suffix) == 0) return &r;
    return nullptr;
}

static std::string Status(const TestSession& s, const std::string& suffix) {
    const TestResult* r = Find(s, suffix);
    return r ? r->status : "<missing>";
}

int main() {
    fs::path root = ExeDir() / "testfw_smoke_project";
    std::error_code ec;
    fs::remove_all(root, ec);
    CHECK(CreateProjectOnDisk(root, "TestFw"));
    fs::path assets = root / "Assets";

    WriteTextFile(assets / "Tests" / "Editor" / "Game.EditTests.asmdef",
                  R"({ "name": "Game.EditTests", "includePlatforms": ["Editor"], "defineConstraints": ["PRISM_INCLUDE_TESTS"] })");
    WriteTextFile(assets / "Tests" / "Editor" / "MathTests.cs", R"CS(using System.Collections.Generic;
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
)CS");

    WriteTextFile(assets / "Tests" / "Play" / "Game.PlayTests.asmdef",
                  R"({ "name": "Game.PlayTests", "defineConstraints": ["PRISM_INCLUDE_TESTS"] })");
    WriteTextFile(assets / "Tests" / "Play" / "PlayTests.cs", R"CS(using System.Collections;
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
)CS");

    Engine::Config cfg;
    cfg.projectRoot = root;
    cfg.managedDir = ExeDir() / "managed";
    Engine& engine = Engine::Get();
    CHECK(engine.Initialize(cfg));
    CHECK(engine.ScriptsOk());
    if (!engine.ScriptsOk()) std::printf("%s\n", engine.ScriptDiagnostics().c_str());
    CHECK(engine.OpenScene("Assets/Scenes/Main.scene"));
    size_t objectsBefore = engine.GetScene().Objects().size();

    // Discovery.
    Json list = TestSession::List(engine);
    int edit = 0, play = 0;
    for (auto& t : list) (t["mode"] == "edit" ? edit : play)++;
    std::printf("discovered %zu tests: %d edit, %d play\n", list.size(), edit, play);
    CHECK(edit == 15 && play == 4);

    // Edit Mode.
    {
        TestSession s;
        std::string err;
        CHECK(s.Start(engine, "edit", {}, err));
        for (int i = 0; i < 2000 && s.Running(); ++i) {
            s.Update(engine, 1.0f / 60.0f);
            Sleep(1);   // like editor frames: async tests (Task.Delay) need real time to pass
        }
        CHECK(!s.Running());
        std::printf("edit: %d passed, %d failed, %d skipped of %d\n", s.Count("Passed"), s.Count("Failed"), s.Count("Skipped"), s.Total());
        for (auto& r : s.Results()) if (r.status != "Passed") std::printf("  %s %s: %s\n", r.status.c_str(), r.id.c_str(), r.message.c_str());
        CHECK(s.Total() == 15 && s.Count("Passed") == 12 && s.Count("Failed") == 2 && s.Count("Skipped") == 1);
        CHECK(Status(s, "MathTests.Sum(1,2,3)") == "Passed" && Status(s, "MathTests.Square(3)") == "Passed");
        CHECK(Status(s, "MathTests.FromSource(2,4)") == "Passed");
        CHECK(Status(s, "MathTests.AsyncWorks") == "Passed");
        CHECK(Status(s, "MathTests.ExpectedError") == "Passed");
        CHECK(Status(s, "MathTests.OneTimeSetUpRanOnce") == "Passed");
        if (const TestResult* f = Find(s, "MathTests.FailsOnPurpose")) {
            CHECK(f->status == "Failed" && f->message.find("math is hard") != std::string::npos &&
                  f->message.find("Expected: 5") != std::string::npos);
            CHECK(f->stack.find("(at Assets/Tests/Editor/MathTests.cs:14)") != std::string::npos);
        } else CHECK(false);
        if (const TestResult* u = Find(s, "MathTests.UnexpectedError")) CHECK(u->message.find("Unhandled log message: [Error] oops") != std::string::npos);
        if (const TestResult* p = Find(s, "MathTests.Perf")) CHECK(p->performance.size() == 1 && p->performance[0]["samples"] == 5);
        // Reports use the NUnit 3 format.
        fs::path xml = root / "TestResults" / "edit.xml";
        CHECK(s.WriteReport(engine, xml));
        std::string text;
        CHECK(ReadTextFile(xml, text));
        CHECK(text.find("<test-run") != std::string::npos && text.find("total=\"15\"") != std::string::npos);
        CHECK(text.find("failed=\"2\"") != std::string::npos);
        CHECK(text.find("name=\"Sum(2,2,4)\"") != std::string::npos && text.find("<![CDATA[math is hard") != std::string::npos);
        CHECK(text.find("type=\"TestFixture\"") != std::string::npos);
    }
    // The scene is as it was (the Edit Mode test created an object).
    CHECK(engine.GetScene().Objects().size() == objectsBefore && engine.GetScene().FindByName("EditModeObject") == nullptr);
    CHECK(!engine.SceneDirty());

    // Play Mode: tests run in an empty scene over real frames.
    {
        TestSession s;
        std::string err;
        CHECK(s.Start(engine, "play", {}, err));
        CHECK(engine.State() == PlayState::Playing && engine.GetScene().Objects().empty());
        for (int i = 0; i < 2000 && s.Running(); ++i) {
            engine.Tick(1.0f / 60.0f);
            s.Update(engine, 1.0f / 60.0f);
            Sleep(1);   // [Timeout] is measured in real time
        }
        CHECK(!s.Running());
        for (auto& r : s.Results()) std::printf("  play %s %s %s\n", r.status.c_str(), r.id.c_str(), r.message.c_str());
        CHECK(Status(s, "PlayTests.MovesOverFrames") == "Passed");
        CHECK(Status(s, "PlayTests.Nested") == "Passed");
        CHECK(Status(s, "PlayTests.ExceptionInBehaviourFails") == "Failed");
        if (const TestResult* t = Find(s, "PlayTests.TimesOut")) CHECK(t->status == "Failed" && t->message.find("200 ms") != std::string::npos);
        CHECK(engine.State() == PlayState::Edit);
    }
    CHECK(engine.GetScene().Objects().size() == objectsBefore && engine.GetScene().path == "Assets/Scenes/Main.scene");

    // Blocking run with a filter (command-line path).
    {
        std::string summary;
        bool ok = TestSession::RunBlocking(engine, "edit", "MathTests.Sum", root / "TestResults" / "filtered.xml", summary);
        std::printf("%s\n", summary.c_str());
        CHECK(ok && summary.rfind("2 test(s): 2 passed", 0) == 0);
    }

    engine.Shutdown();
    if (g_failures == 0) std::printf("ALL OK\n");
    else std::printf("%d FAILURE(S)\n", g_failures);
    return g_failures == 0 ? 0 : 1;
}
