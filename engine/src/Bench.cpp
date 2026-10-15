#include "prism/Bench.h"

#include <windows.h>
#include <powrprof.h>   // DEVICE_NOTIFY_SUBSCRIBE_PARAMETERS

#include <algorithm>

#include "prism/Engine.h"
#include "prism/Profiler.h"

namespace prism {

BenchRecorder::BenchRecorder(std::string name, int warmupFrames, int measuredFrames)
    : name_(std::move(name)), warmup_(std::max(warmupFrames, 0)), measured_(std::max(measuredFrames, 1)) {
    frameMs_.reserve((size_t)measured_);
    SetThreadExecutionState(ES_CONTINUOUS | ES_DISPLAY_REQUIRED | ES_SYSTEM_REQUIRED);
    // The notification also reports the current state right after registering.
    DEVICE_NOTIFY_CALLBACK_ROUTINE* onPower = [](PVOID self, ULONG type, PVOID setting) -> ULONG {
        auto* ps = (const POWERBROADCAST_SETTING*)setting;
        if (type == PBT_POWERSETTINGCHANGE && ps && ps->PowerSetting == GUID_CONSOLE_DISPLAY_STATE && ps->DataLength >= sizeof(DWORD) &&
            *(const DWORD*)ps->Data == 0)
            ((BenchRecorder*)self)->displayWasOff_ = true;
        return 0;
    };
    DEVICE_NOTIFY_SUBSCRIBE_PARAMETERS params{onPower, this};
    displayNotify_ = RegisterPowerSettingNotification(&params, &GUID_CONSOLE_DISPLAY_STATE, DEVICE_NOTIFY_CALLBACK);
}

BenchRecorder::~BenchRecorder() {
    if (displayNotify_) UnregisterPowerSettingNotification((HPOWERNOTIFY)displayNotify_);
    SetThreadExecutionState(ES_CONTINUOUS);
}

void BenchRecorder::EndFrame() {
    auto now = std::chrono::steady_clock::now();
    if (!started_) {
        started_ = true;
        last_ = now;
        lastCpuMs_ = ProcessCpuMs();
        ++frame_;
        return;
    }
    float ms = std::chrono::duration<float, std::milli>(now - last_).count();
    double cpu = ProcessCpuMs();
    if (Measuring() && !Done()) {
        if (frameMs_.empty()) { cpuStartMs_ = lastCpuMs_; measureStart_ = last_; }   // the window starts where this frame did
        frameMs_.push_back(ms);
        if ((int)frameMs_.size() == measured_) { cpuEndMs_ = cpu; measureEnd_ = now; }
        for (const Profiler::Track* t : Profiler::Get().Tracks()) tracks_[t->name].values.push_back(t->last);
        if (ms > kLongFrameMs) ++longFrames_;
        if (ms > slowest_.value("ms", 0.0)) {
            Json tracks = Json::object();
            for (const Profiler::Track* t : Profiler::Get().Tracks())
                if (t->last >= 0.05f && t->name != "Frame") tracks[t->name] = t->last;
            slowest_ = Json::object({{"ms", ms}, {"frame", (int)frameMs_.size() - 1}, {"uptimeMs", ProcessUptimeMs()}, {"tracks", tracks}});
        }
    }
    last_ = now;
    lastCpuMs_ = cpu;
    ++frame_;
}

namespace {
Json Summary(std::vector<float> v) {
    Json j = Json::object();
    if (v.empty()) return j;
    std::sort(v.begin(), v.end());
    double sum = 0;
    for (float x : v) sum += x;
    auto pct = [&](double p) { return v[std::min(v.size() - 1, (size_t)(p * (double)(v.size() - 1) + 0.5))]; };
    j["avg"] = sum / (double)v.size();
    j["p50"] = pct(0.50);
    j["p95"] = pct(0.95);
    j["p99"] = pct(0.99);
    j["max"] = v.back();
    return j;
}
}  // namespace

Json BenchRecorder::Result() const {
    Json r = Json::object();
    r["name"] = name_;
    r["frames"] = frameMs_.size();
    Json frame = Summary(frameMs_);
    if (frame.contains("avg") && frame["avg"].get<double>() > 0) frame["fps"] = 1000.0 / frame["avg"].get<double>();
    r["frame"] = frame;
    r["longFrames"] = longFrames_;
    if (cpuEndMs_ > 0) {
        double wall = std::chrono::duration<double, std::milli>(measureEnd_ - measureStart_).count();
        // Percent of one core; above 100 when several threads are busy.
        if (wall > 0) r["cpuPercent"] = (cpuEndMs_ - cpuStartMs_) / wall * 100.0;
        r["cpuMsPerFrame"] = (cpuEndMs_ - cpuStartMs_) / (double)std::max<size_t>(frameMs_.size(), 1);
    }
    if (displayWasOff_) r["displayOff"] = true;   // results are not representative (see the constructor)
    if (!slowest_.empty()) r["slowestFrame"] = slowest_;
    Json tracks = Json::object();
    for (auto& [name, s] : tracks_) {
        if (name == "Frame") continue;   // the loop's own dt; "frame" above is measured here
        Json t = Summary(s.values);
        if (t.contains("avg")) tracks[name] = Json::object({{"avg", t["avg"]}, {"p95", t["p95"]}});
    }
    r["tracks"] = tracks;
    for (auto& [k, v] : extra_.items()) r[k] = v;
    return r;
}

double BenchRecorder::ProcessUptimeMs() {
    FILETIME created, exited, kernel, user, now;
    if (!GetProcessTimes(GetCurrentProcess(), &created, &exited, &kernel, &user)) return 0;
    GetSystemTimePreciseAsFileTime(&now);
    auto ticks = [](const FILETIME& f) { return ((uint64_t)f.dwHighDateTime << 32) | f.dwLowDateTime; };
    return (double)(ticks(now) - ticks(created)) / 10000.0;
}

double BenchRecorder::ProcessCpuMs() {
    FILETIME created, exited, kernel, user;
    if (!GetProcessTimes(GetCurrentProcess(), &created, &exited, &kernel, &user)) return 0;
    auto ticks = [](const FILETIME& f) { return ((uint64_t)f.dwHighDateTime << 32) | f.dwLowDateTime; };
    return (double)(ticks(kernel) + ticks(user)) / 10000.0;
}

Json BenchRecorder::ManagedGcStats() {
    Engine& e = Engine::Get();
    if (!e.Scripts().Ready()) return Json::object();
    Json j = e.Scripts().Call(Json::object({{"cmd", "gcStats"}}));
    return j.is_object() ? j : Json::object();
}

}  // namespace prism
