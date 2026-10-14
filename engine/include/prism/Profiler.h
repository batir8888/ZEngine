// Prism Engine — lightweight CPU profiler: named scopes accumulated per frame with a short history.
#pragma once

#include <deque>

#include "prism/Core.h"

namespace prism {

class Profiler {
public:
    static constexpr int kHistory = 240;

    struct Track {
        std::string name;
        std::vector<float> history;   // ring buffer, milliseconds per frame
        float last = 0, average = 0, peak = 0;
        double accum = 0;             // current frame
    };

    static Profiler& Get();

    // Call once per frame (editor main loop / player loop); closes the current frame.
    void NextFrame();
    void Add(const char* name, double ms);   // `name` must stay valid (a string literal)
    const std::deque<Track*>& Tracks() const { return order_; }   // stable order of first use
    int WriteIndex() const { return writeIndex_; }
    uint64_t Frames() const { return frames_; }
    void Reset();

    struct Scope {
        const char* name;
        std::chrono::steady_clock::time_point start;
        explicit Scope(const char* n) : name(n), start(std::chrono::steady_clock::now()) {}
        ~Scope() {
            Profiler::Get().Add(name, std::chrono::duration<double, std::milli>(std::chrono::steady_clock::now() - start).count());
        }
    };

private:
    Track* FindOrCreate(const char* name);
    std::unordered_map<const char*, Track*> byPointer_;   // scope names are string literals: pointer lookup first
    std::unordered_map<std::string, std::unique_ptr<Track>> tracks_;
    std::deque<Track*> order_;
    int writeIndex_ = 0;
    uint64_t frames_ = 0;
    std::mutex mutex_;
};

#define PRISM_PROFILE_CAT2(a, b) a##b
#define PRISM_PROFILE_CAT(a, b) PRISM_PROFILE_CAT2(a, b)
#define PRISM_PROFILE(name) ::prism::Profiler::Scope PRISM_PROFILE_CAT(prism_scope_, __LINE__)(name)

// Resident memory of the process in megabytes (0 when unavailable).
double ProcessMemoryMB();

}  // namespace prism
