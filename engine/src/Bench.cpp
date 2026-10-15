#include "prism/Bench.h"

#include <algorithm>
#include <cstdio>
#include <cstdlib>
#include <cstring>

#include "prism/WinCompat.h"
#ifdef _WIN32
#include <powrprof.h>   // DEVICE_NOTIFY_SUBSCRIBE_PARAMETERS
#else
#include <time.h>
#include <unistd.h>
#endif

#include "prism/Engine.h"
#include "prism/Profiler.h"

namespace prism {

BenchRecorder::BenchRecorder(std::string name, int warmupFrames, int measuredFrames)
    : name_(std::move(name)), warmup_(std::max(warmupFrames, 0)), measured_(std::max(measuredFrames, 1)) {
    frameMs_.reserve((size_t)measured_);
#ifdef _WIN32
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
#endif
}

BenchRecorder::~BenchRecorder() {
#ifdef _WIN32
    if (displayNotify_) UnregisterPowerSettingNotification((HPOWERNOTIFY)displayNotify_);
    SetThreadExecutionState(ES_CONTINUOUS);
#endif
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

#ifdef _WIN32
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
#else
double BenchRecorder::ProcessUptimeMs() {
    // Process start (clock ticks since boot, field 22 of /proc/self/stat) against the machine's uptime.
    FILE* f = std::fopen("/proc/self/stat", "r");
    if (!f) return 0;
    char buf[1024] = {};
    size_t n = std::fread(buf, 1, sizeof(buf) - 1, f);
    std::fclose(f);
    const char* p = std::strrchr(buf, ')');   // the command name may contain spaces
    if (!p || n == 0) return 0;
    unsigned long long start = 0;
    int field = 3;                            // the character after ')' begins field 3 (state)
    for (++p; *p && field < 22; ++p)
        if (*p == ' ') ++field;
    if (field != 22) return 0;
    start = std::strtoull(p, nullptr, 10);
    timespec ts{};
    clock_gettime(CLOCK_BOOTTIME, &ts);
    double up = (double)ts.tv_sec + (double)ts.tv_nsec * 1e-9;
    double began = (double)start / (double)sysconf(_SC_CLK_TCK);
    return std::max(0.0, (up - began) * 1000.0);
}

double BenchRecorder::ProcessCpuMs() {
    timespec ts{};
    if (clock_gettime(CLOCK_PROCESS_CPUTIME_ID, &ts) != 0) return 0;
    return (double)ts.tv_sec * 1000.0 + (double)ts.tv_nsec * 1e-6;
}
#endif

Json BenchRecorder::ManagedGcStats() {
    Engine& e = Engine::Get();
    if (!e.Scripts().Ready()) return Json::object();
    Json j = e.Scripts().Call(Json::object({{"cmd", "gcStats"}}));
    return j.is_object() ? j : Json::object();
}

}  // namespace prism
