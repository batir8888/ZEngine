#include "prism/TestSession.h"

#include <chrono>
#include <thread>

#include "prism/Engine.h"
#include "prism/SceneSerializer.h"

namespace prism {

Json TestSession::List(Engine& engine) {
    Json r = engine.Scripts().TestCommand(Json::object({{"cmd", "list"}}));
    return r.is_object() && r.contains("tests") ? r["tests"] : Json::array();
}

bool TestSession::Start(Engine& engine, const std::string& mode, const std::vector<std::string>& ids, std::string& error,
                        const std::string& filter, const std::vector<std::string>& categories) {
    error.clear();
    if (running_) { error = "A test run is already in progress"; return false; }
    if (engine.State() != PlayState::Edit) { error = "Exit Play mode before running tests"; return false; }
    if (engine.ScriptSourcesChanged()) engine.RebuildScripts();
    if (!engine.ScriptsOk()) { error = "Fix the script compile errors first"; return false; }

    mode_ = mode;
    results_.clear();
    current_.clear();
    // The tests may change the scene freely; it comes back as it was.
    Scene& scene = engine.GetScene();
    savedScene_ = SceneSerializer::Save(scene);
    savedScenePath_ = scene.path;
    savedDirty_ = engine.SceneDirty();
    if (mode == "play") {
        // Enter Play first: it may reload the script assemblies, and the run must use the reloaded types.
        scene.Clear();
        scene.name = "Test Scene";
        scene.path.clear();
        if (!engine.EnterPlay()) {
            error = "Could not enter Play mode";
            Finish(engine);
            return false;
        }
    }
    Json reply = engine.Scripts().TestCommand(
        Json::object({{"cmd", "start"}, {"mode", mode}, {"ids", ids}, {"filter", filter}, {"categories", categories}}));
    if (!reply.is_object() || !reply.contains("count")) {
        error = "The scripting runtime does not support tests";
        Finish(engine);
        return false;
    }
    total_ = reply["count"].get<int>();
    running_ = true;
    return true;
}

void TestSession::Update(Engine& engine, float dt) {
    if (!running_) return;
    // Play mode was stopped from outside (e.g. the Stop button): the runner ends the run on this step.
    if (mode_ == "play" && engine.State() == PlayState::Edit) engine.Scripts().TestCommand(Json::object({{"cmd", "cancel"}}));
    Json reply = engine.Scripts().TestCommand(Json::object({{"cmd", "step"}, {"dt", dt}}));
    if (!reply.is_object()) {
        Log::Error("Test runner stopped responding");
        Finish(engine);
        return;
    }
    current_ = reply.value("current", std::string());
    if (reply.contains("results"))
        for (auto& r : reply["results"]) {
            TestResult t;
            t.id = r.value("id", std::string());
            t.status = r.value("status", std::string());
            t.message = r.value("message", std::string());
            t.stack = r.value("stack", std::string());
            t.output = r.value("output", std::string());
            t.duration = r.value("duration", 0.0);
            if (r.contains("performance")) t.performance = r["performance"];
            results_.push_back(std::move(t));
        }
    if (!reply.value("running", false)) Finish(engine);
}

void TestSession::Cancel(Engine& engine) {
    if (!running_) return;
    engine.Scripts().TestCommand(Json::object({{"cmd", "cancel"}}));
    Update(engine, 0.0f);   // the runner skips the current test and ends the run
    if (running_) Finish(engine);
}

void TestSession::Finish(Engine& engine) {
    running_ = false;
    current_.clear();
    if (engine.State() != PlayState::Edit) engine.ExitPlay();
    if (!savedScene_.is_null()) {
        Scene& scene = engine.GetScene();
        SceneSerializer::Load(scene, savedScene_);
        scene.path = savedScenePath_;
        if (savedDirty_) engine.MarkSceneDirty();
        else engine.ClearSceneDirty();
        savedScene_ = Json();
    }
    Log::Info("Tests finished ({} mode): {} passed, {} failed, {} skipped", mode_ == "play" ? "Play" : "Edit", Count("Passed"),
              Count("Failed"), Count("Skipped"));
}

int TestSession::Count(const std::string& status) const {
    int n = 0;
    for (auto& r : results_) n += r.status == status;
    return n;
}

bool TestSession::WriteReport(Engine& engine, const fs::path& path) {
    Json reply = engine.Scripts().TestCommand(Json::object({{"cmd", "report"}, {"path", Narrow(fs::absolute(path).wstring())}}));
    if (reply.is_object() && reply.value("ok", false)) return true;
    Log::Error("Could not write the test report: {}", reply.is_object() ? reply.value("error", std::string("unknown error")) : std::string("no reply"));
    return false;
}

bool TestSession::RunBlocking(Engine& engine, const std::string& mode, const std::string& filter, const fs::path& resultsXml,
                              std::string& summary) {
    TestSession s;
    std::string error;
    if (!s.Start(engine, mode, {}, error, filter)) { summary = error; return false; }
    auto t0 = std::chrono::steady_clock::now();
    while (s.Running()) {
        if (engine.State() != PlayState::Edit) engine.Tick(1.0f / 60.0f);
        else std::this_thread::sleep_for(std::chrono::milliseconds(1));   // async tests wait for real time
        s.Update(engine, 1.0f / 60.0f);
        if (std::chrono::steady_clock::now() - t0 > std::chrono::minutes(30)) {   // safety net for hung tests
            s.Cancel(engine);
            break;
        }
    }
    bool reportOk = resultsXml.empty() || s.WriteReport(engine, resultsXml);
    int failed = s.Count("Failed");
    summary = std::format("{} test(s): {} passed, {} failed, {} skipped, {} inconclusive", s.Total(), s.Count("Passed"), failed,
                          s.Count("Skipped"), s.Count("Inconclusive"));
    for (auto& r : s.Results())
        if (r.status == "Failed") summary += "\n  FAILED " + r.id + "\n    " + r.message;
    if (!reportOk) summary += "\nCould not write " + Narrow(resultsXml.wstring());
    return failed == 0 && reportOk;
}

}  // namespace prism
