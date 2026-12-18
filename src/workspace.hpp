#pragma once
#include "tny.hpp"
#include "host.h"

namespace tny {
// All workspace processes, including the completion scan, take this route.
struct Job {
    process child;
    Job(const Config &, const string &script, int timeout = 120, size_t limit = 16 << 20,
        bool quiet = false);
    Job(const Job &) = delete;
    Job &operator=(const Job &) = delete;
    ~Job() {
        interrupt_process(&child);
        free(child.data);
    }
    void wait(const IO &io);
    string_view output() const { return {child.data ? child.data : "", child.size}; }
    string text(const IO &io);
};

Remote connect_remote(string target, const string &dir, const IO &io);
} // namespace tny
