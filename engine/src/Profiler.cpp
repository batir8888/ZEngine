#include "prism/Profiler.h"

#include <windows.h>
#include <psapi.h>

namespace prism {

Profiler& Profiler::Get() {
    static Profiler p;
    return p;
}

Profiler::Track* Profiler::FindOrCreate(const char* name) {
    if (auto p = byPointer_.find(name); p != byPointer_.end()) return p->second;
    auto it = tracks_.find(name);
    if (it == tracks_.end()) {
        auto t = std::make_unique<Track>();
        t->name = name;
        t->history.assign(kHistory, 0.0f);
        order_.push_back(t.get());
        it = tracks_.emplace(name, std::move(t)).first;
    }
    byPointer_.emplace(name, it->second.get());
    return it->second.get();
}

void Profiler::Add(const char* name, double ms) {
    std::lock_guard<std::mutex> lock(mutex_);
    FindOrCreate(name)->accum += ms;
}

void Profiler::NextFrame() {
    std::lock_guard<std::mutex> lock(mutex_);
    for (Track* t : order_) {
        float v = (float)t->accum;
        t->accum = 0;
        t->history[(size_t)writeIndex_] = v;
        t->last = v;
        // Average and peak over the visible history.
        double sum = 0;
        float peak = 0;
        for (float h : t->history) { sum += h; peak = std::max(peak, h); }
        t->average = (float)(sum / kHistory);
        t->peak = peak;
    }
    writeIndex_ = (writeIndex_ + 1) % kHistory;
    ++frames_;
}

void Profiler::Reset() {
    std::lock_guard<std::mutex> lock(mutex_);
    for (Track* t : order_) {
        std::fill(t->history.begin(), t->history.end(), 0.0f);
        t->accum = 0;
        t->last = t->average = t->peak = 0;
    }
    frames_ = 0;
}

double ProcessMemoryMB() {
    PROCESS_MEMORY_COUNTERS pmc{};
    if (GetProcessMemoryInfo(GetCurrentProcess(), &pmc, sizeof(pmc))) return (double)pmc.WorkingSetSize / (1024.0 * 1024.0);
    return 0;
}

}  // namespace prism
