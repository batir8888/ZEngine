// Prism Engine — worker threads for parallel work (asset decoding, imports).
//
//   JobSystem::Get().ParallelFor(items.size(), [&](size_t i) { Decode(items[i]); });   // returns when all are done
//   JobSystem::Get().Submit([] { ... });                                                 // fire and forget
//
// Jobs must not touch engine state that the main thread uses at the same time (scene, asset caches, GPU device).
#pragma once

#include <atomic>
#include <condition_variable>
#include <deque>
#include <mutex>
#include <thread>

#include "prism/Core.h"

namespace prism {

class JobSystem {
public:
    static JobSystem& Get();
    ~JobSystem();

    void Submit(std::function<void()> job);
    // Runs fn(i) for every i in [0, count) on the workers and the calling thread; returns when every call returned.
    void ParallelFor(size_t count, const std::function<void(size_t)>& fn);
    int WorkerCount() const { return (int)workers_.size(); }

private:
    JobSystem();
    void Run();

    std::vector<std::thread> workers_;
    std::deque<std::function<void()>> queue_;
    std::mutex mutex_;
    std::condition_variable wake_;
    bool stop_ = false;
};

}  // namespace prism
