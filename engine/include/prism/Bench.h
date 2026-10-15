// Prism Engine — benchmark recorder: frame times and profiler tracks over a measured window, written as JSON.
//
//   BenchRecorder bench("Meshes5k", 120, 600);   // warm-up frames, measured frames
//   while (...) { ...frame...; Profiler::Get().NextFrame(); bench.EndFrame(); if (bench.Done()) break; }
//   bench.Set("drawCalls", ...); WriteTextFile(path, bench.Result().dump(2));
#pragma once

#include <atomic>

#include "prism/Core.h"

namespace prism {

class BenchRecorder {
public:
    // Keeps the display awake while it exists: with the panel powered off (display-off timeout) the desktop
    // compositor blocks a windowed Present for ~500 ms now and then, which would show up as a frame time.
    BenchRecorder(std::string name, int warmupFrames, int measuredFrames);
    ~BenchRecorder();
    BenchRecorder(const BenchRecorder&) = delete;
    BenchRecorder& operator=(const BenchRecorder&) = delete;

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
    // CPU time (user + kernel, all threads) the process has used so far, in milliseconds.
    static double ProcessCpuMs();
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
    // The slowest measured frame with its profiler tracks, and how many frames took over kLongFrameMs: tells a
    // one-off hitch (Present blocking, a lazy load) apart from a slow average.
    static constexpr float kLongFrameMs = 50.0f;
    int longFrames_ = 0;
    Json slowest_ = Json::object();
    // Process CPU time and wall time over the measured window: CPU use of a paced (idle) run.
    double cpuStartMs_ = 0, cpuEndMs_ = 0, lastCpuMs_ = 0;
    std::chrono::steady_clock::time_point measureStart_, measureEnd_;
    void* displayNotify_ = nullptr;           // GUID_CONSOLE_DISPLAY_STATE registration
    std::atomic<bool> displayWasOff_{false};  // set from the notification thread; flagged in Result()
    Json extra_ = Json::object();
};

}  // namespace prism
