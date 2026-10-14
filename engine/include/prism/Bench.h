// Prism Engine — benchmark recorder: frame times and profiler tracks over a measured window, written as JSON.
//
//   BenchRecorder bench("Meshes5k", 120, 600);   // warm-up frames, measured frames
//   while (...) { ...frame...; Profiler::Get().NextFrame(); bench.EndFrame(); if (bench.Done()) break; }
//   bench.Set("drawCalls", ...); WriteTextFile(path, bench.Result().dump(2));
#pragma once

#include "prism/Core.h"

namespace prism {

class BenchRecorder {
public:
    BenchRecorder(std::string name, int warmupFrames, int measuredFrames);

    // Call once per frame after Profiler::NextFrame(); wall time between calls is the frame time.
    void EndFrame();
    bool Measuring() const { return frame_ >= warmup_; }
    bool Done() const { return frame_ >= warmup_ + measured_; }
    // True on the frame that starts the measured window (snapshot "before" counters here).
    bool FirstMeasuredFrame() const { return frame_ == warmup_; }

    // Extra result fields (renderer stats, memory, managed GC counters, load times...).
    void Set(const std::string& key, Json value) { extra_[key] = std::move(value); }

    Json Result() const;

    // Milliseconds from process creation until now.
    static double ProcessUptimeMs();
    // {"allocated", "gen0", "gen1", "gen2"} of the managed runtime, or an empty object without scripting.
    static Json ManagedGcStats();

private:
    struct Series { std::vector<float> values; };
    std::string name_;
    int warmup_, measured_, frame_ = 0;
    std::chrono::steady_clock::time_point last_;
    bool started_ = false;
    std::vector<float> frameMs_;
    std::map<std::string, Series> tracks_;
    Json extra_ = Json::object();
};

}  // namespace prism
