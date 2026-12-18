#pragma once
#include <stddef.h>
#include <stdint.h>
#include <sys/types.h>
#ifdef __cplusplus
extern "C" {
#endif

/* The unreaped leader pins the process group until output and exit settle. */
struct process {
    pid_t pid;
    int fd, status;
    int64_t deadline;
    char *data;
    size_t size, capacity, limit;
    const char *problem;
};
struct process launch(const char *cwd, const char *const argv[], int timeout_s, size_t limit,
                      int quiet);
void advance(struct process *p, int wait_ms);
void interrupt_process(struct process *p);
size_t text_prefix(const char *s, size_t len);

#ifdef __cplusplus
}
#endif
