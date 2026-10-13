// Prism Engine — running project tests (FR-PLY-06): shared by the editor's Test Runner window and `--run-tests`.
#pragma once

#include "prism/Core.h"

namespace prism {

class Engine;

struct TestResult {
    std::string id, status, message, stack, output;   // status: Passed, Failed, Skipped, Inconclusive
    double duration = 0;
    Json performance = Json::array();
};

class TestSession {
public:
    // Tests discovered in the loaded script assemblies: [{id, name, fullName, className, assembly, mode, kind, categories, ignored?}].
    static Json List(Engine& engine);

    // Starts a run of Edit Mode ("edit") or Play Mode ("play") tests; `ids` empty = every test of that mode.
    // The open scene is saved and restored when the run ends; Play Mode tests run in an empty scene in Play mode.
    bool Start(Engine& engine, const std::string& mode, const std::vector<std::string>& ids, std::string& error,
               const std::string& filter = {}, const std::vector<std::string>& categories = {});
    // Advances the run by one frame. In Play mode the caller ticks the engine as usual.
    void Update(Engine& engine, float dt);
    void Cancel(Engine& engine);
    bool Running() const { return running_; }

    const std::vector<TestResult>& Results() const { return results_; }
    int Total() const { return total_; }
    int Done() const { return (int)results_.size(); }
    const std::string& Current() const { return current_; }
    const std::string& Mode() const { return mode_; }
    int Count(const std::string& status) const;
    // NUnit 3 XML of the last run.
    bool WriteReport(Engine& engine, const fs::path& path);

    // Blocking run (command line / CI): Play Mode runs tick the engine at 60 Hz. Returns false on errors or failures.
    static bool RunBlocking(Engine& engine, const std::string& mode, const std::string& filter, const fs::path& resultsXml,
                            std::string& summary);

private:
    void Finish(Engine& engine);

    bool running_ = false;
    std::string mode_ = "edit", current_;
    int total_ = 0;
    std::vector<TestResult> results_;
    Json savedScene_;
    std::string savedScenePath_;
    bool savedDirty_ = false;
};

}  // namespace prism
