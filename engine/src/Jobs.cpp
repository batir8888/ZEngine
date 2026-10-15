#include "prism/Jobs.h"

namespace prism {

JobSystem& JobSystem::Get() {
    static JobSystem instance;
    return instance;
}

JobSystem::JobSystem() {
    unsigned hw = std::max(2u, std::thread::hardware_concurrency());
    unsigned n = std::min(hw - 1, 15u);   // the main thread works too (ParallelFor)
    for (unsigned i = 0; i < n; ++i) workers_.emplace_back([this] { Run(); });
}

JobSystem::~JobSystem() {
    {
        std::lock_guard<std::mutex> lock(mutex_);
        stop_ = true;
    }
    wake_.notify_all();
    for (std::thread& t : workers_) t.join();
}

void JobSystem::Submit(std::function<void()> job) {
    {
        std::lock_guard<std::mutex> lock(mutex_);
        queue_.push_back(std::move(job));
    }
    wake_.notify_one();
}

void JobSystem::Run() {
    for (;;) {
        std::function<void()> job;
        {
            std::unique_lock<std::mutex> lock(mutex_);
            wake_.wait(lock, [this] { return stop_ || !queue_.empty(); });
            if (queue_.empty()) return;   // stopping
            job = std::move(queue_.front());
            queue_.pop_front();
        }
        job();
    }
}

void JobSystem::ParallelFor(size_t count, const std::function<void(size_t)>& fn) {
    if (count == 0) return;
    if (count == 1 || workers_.empty()) {
        for (size_t i = 0; i < count; ++i) fn(i);
        return;
    }
    // Every participant takes the next index until none is left; the caller waits for the helpers it started.
    struct Shared {
        std::atomic<size_t> next{0};
        std::atomic<int> running{0};
        std::mutex m;
        std::condition_variable done;
    };
    auto shared = std::make_shared<Shared>();
    auto work = [shared, &fn, count] {
        for (size_t i; (i = shared->next.fetch_add(1)) < count;) fn(i);
    };
    int helpers = (int)std::min<size_t>(workers_.size(), count - 1);
    shared->running = helpers;
    for (int h = 0; h < helpers; ++h)
        Submit([shared, work] {
            work();
            if (shared->running.fetch_sub(1) == 1) {
                std::lock_guard<std::mutex> lock(shared->m);
                shared->done.notify_all();
            }
        });
    work();
    std::unique_lock<std::mutex> lock(shared->m);
    shared->done.wait(lock, [&] { return shared->running.load() == 0; });
}

}  // namespace prism
