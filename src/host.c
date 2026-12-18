#ifdef __linux__
#define _GNU_SOURCE
#include <sys/syscall.h>
#endif
#include "host.h"
#include <errno.h>
#include <fcntl.h>
#include <poll.h>
#include <spawn.h>
extern char **environ;
#include <signal.h>
#include <stdint.h>
#include <stdlib.h>
#include <sys/wait.h>
#include <time.h>
#include <unistd.h>

/* Return the valid UTF-8 prefix. NUL, overlong forms, surrogates and partial
 * code points cannot be spliced into a text preview. */
size_t text_prefix(const char *s, size_t len) {
    size_t i = 0;
    while (i < len) {
        size_t start = i;
        unsigned c = (unsigned char)s[i++];
        if (!c) return start;
        if (c < 128) continue;
        if (c < 194 || c > 244) return start;
        size_t n = c < 224 ? 1 : c < 240 ? 2 : 3;
        if (len - i < n) return start;
        unsigned v = c & (63u >> n);
        for (size_t k = 0; k < n; ++k) {
            unsigned b = (unsigned char)s[i++];
            if ((b & 192) != 128) return start;
            v = v * 64 + (b & 63);
        }
        if ((n == 2 && v < 2048) || (n == 3 && v < 65536) || v > 0x10ffff ||
            (v >= 0xd800 && v <= 0xdfff))
            return start;
    }
    return i;
}

static int64_t now_ms(void) {
    struct timespec ts;
    clock_gettime(CLOCK_MONOTONIC, &ts);
    return (int64_t)ts.tv_sec * 1000 + ts.tv_nsec / 1000000;
}

struct process launch(const char *cwd, const char *const argv[], int timeout_s, size_t limit,
                      int quiet) {
    struct process out = {.pid = -1, .fd = -1, .status = 125, .problem = "cannot launch command"};
    int p[2];
    if (pipe(p)) return out;
    pid_t pid = -1;
    posix_spawn_file_actions_t actions;
    posix_spawnattr_t attr;
    if (fcntl(p[0], F_SETFL, O_NONBLOCK) != -1 && !posix_spawn_file_actions_init(&actions)) {
        if (!posix_spawnattr_init(&attr)) {
            // A new group makes cancellation apply to the whole foreground pipeline.
            sigset_t defaults;
            sigemptyset(&defaults);
            sigaddset(&defaults, SIGPIPE);
            if (!posix_spawnattr_setflags(&attr, POSIX_SPAWN_SETPGROUP | POSIX_SPAWN_SETSIGDEF) &&
                !posix_spawnattr_setpgroup(&attr, 0) &&
                !posix_spawnattr_setsigdefault(&attr, &defaults) &&
                !posix_spawn_file_actions_addclose(&actions, p[0]) &&
                !posix_spawn_file_actions_addopen(&actions, 0, "/dev/null", O_RDONLY, 0) &&
                !posix_spawn_file_actions_adddup2(&actions, p[1], 1) &&
                !(quiet ? posix_spawn_file_actions_addopen(&actions, 2, "/dev/null", O_WRONLY, 0)
                        : posix_spawn_file_actions_adddup2(&actions, p[1], 2)) &&
                (p[1] <= 2 || !posix_spawn_file_actions_addclose(&actions, p[1])) &&
                !posix_spawn_file_actions_addchdir_np(&actions, cwd) &&
                posix_spawnp(&pid, argv[0], &actions, &attr, (char *const *)argv, environ))
                pid = -1;
            posix_spawnattr_destroy(&attr);
        }
        posix_spawn_file_actions_destroy(&actions);
    }
    close(p[1]);
    if (pid <= 0) {
        close(p[0]);
        return out;
    }
    out.pid = pid;
    out.fd = p[0];
    out.deadline = now_ms() + timeout_s * 1000LL;
    out.limit = limit;
    out.problem = NULL;
    return out;
}

static void fail(struct process *p, int code, const char *problem) {
    p->problem = problem;
    p->status = code;
    if (p->fd >= 0) close(p->fd);
    p->fd = -1;
    kill(-p->pid, SIGKILL);
    kill(p->pid, SIGKILL);
    while (waitpid(p->pid, NULL, 0) < 0 && errno == EINTR) {}
    p->pid = -1;
}

void interrupt_process(struct process *p) {
    if (p->pid > 0) fail(p, 130, "interrupted");
}

/* One bounded read per step. A TUI can poll the same fd alongside stdin. */
void advance(struct process *p, int wait_ms) {
    if (p->pid <= 0) return;
    int64_t left = p->deadline - now_ms();
    if (left <= 0) {
        fail(p, 124, "command timed out");
        return;
    }
    if (left < wait_ms) wait_ms = (int)left;
    if (p->fd < 0) {
        // A command can close stdout well before it exits.
        int status;
        pid_t r = waitpid(p->pid, &status, WNOHANG);
        if (r > 0) {
            p->status = WIFEXITED(status) ? WEXITSTATUS(status) : 128 + WTERMSIG(status);
            p->pid = -1;
        } else if (r < 0 && errno != EINTR) {
            p->problem = "wait failed";
            p->pid = -1;
        } else if (wait_ms) {
            struct pollfd child = {.fd = -1, .events = POLLIN};
#ifdef SYS_pidfd_open
            child.fd = (int)syscall(SYS_pidfd_open, p->pid, 0);
#endif
            poll(&child, 1, child.fd >= 0 ? wait_ms : 1);
            if (child.fd >= 0) close(child.fd);
        }
        return;
    }
    struct pollfd fd = {.fd = p->fd, .events = POLLIN};
    int r = poll(&fd, 1, wait_ms);
    if (r <= 0) {
        if (r < 0 && errno != EINTR) fail(p, 125, "poll failed");
        return;
    }
    if (p->size == p->capacity) {
        size_t n = p->capacity ? 2 * p->capacity : 8192;
        if (n > p->limit + 1) n = p->limit + 1;
        char *buf = realloc(p->data, n);
        if (!buf) {
            fail(p, 125, "capture allocation failed");
            return;
        }
        p->data = buf;
        p->capacity = n;
    }
    size_t room = p->capacity - p->size;
    ssize_t n = read(p->fd, p->data + p->size, room < 65536 ? room : 65536);
    if (n < 0) {
        if (errno != EINTR && errno != EAGAIN) fail(p, 125, "read failed");
        return;
    }
    if (!n) {
        close(p->fd);
        p->fd = -1;
        advance(p, 0);
        return;
    }
    p->size += (size_t)n;
    if (p->size > p->limit) {
        p->size = p->limit;
        fail(p, 125, "output limit exceeded");
    }
}
