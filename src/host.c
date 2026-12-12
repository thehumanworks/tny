#ifdef __APPLE__
#define _DARWIN_C_SOURCE
#endif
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

struct capture execute(const char *cwd, const char *command, int timeout_s, size_t limit,
                       int (*cancelled)(void *), void *opaque) {
    struct capture out = {.status = 125, .problem = "cannot launch command"};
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
            char *argv[] = {"sh", "-c", (char *)command, NULL};
            if (!posix_spawnattr_setflags(&attr, POSIX_SPAWN_SETPGROUP | POSIX_SPAWN_SETSIGDEF) &&
                !posix_spawnattr_setpgroup(&attr, 0) &&
                !posix_spawnattr_setsigdefault(&attr, &defaults) &&
                !posix_spawn_file_actions_addclose(&actions, p[0]) &&
                !posix_spawn_file_actions_addopen(&actions, 0, "/dev/null", O_RDONLY, 0) &&
                !posix_spawn_file_actions_adddup2(&actions, p[1], 1) &&
                !posix_spawn_file_actions_adddup2(&actions, p[1], 2) &&
                (p[1] <= 2 || !posix_spawn_file_actions_addclose(&actions, p[1])) &&
                !posix_spawn_file_actions_addchdir_np(&actions, cwd) &&
                posix_spawn(&pid, TNY_SHELL, &actions, &attr, argv, environ))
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
    int64_t end = now_ms() + timeout_s * 1000LL;
    size_t cap = 0;
    int status = 0;
    int exited = -1;
    out.problem = NULL;
    struct pollfd fd = {.fd = p[0], .events = POLLIN};
    for (;;) {
        if (cancelled(opaque)) {
            out.status = 130;
            out.problem = "interrupted";
            break;
        }
        int64_t left = end - now_ms();
        if (left <= 0) {
            out.status = 124;
            out.problem = "command timed out";
            break;
        }
        if (fd.fd == -1) {
            /* A process can close stdout well before it exits. */
            pid_t r = waitpid(pid, &status, WNOHANG);
            if (r == pid) {
                out.status = WIFEXITED(status) ? WEXITSTATUS(status) : 128 + WTERMSIG(status);
                break;
            }
            if (r < 0 && errno != EINTR) {
                out.problem = "wait failed";
                pid = -1;
                break;
            }
        }
        if (fd.fd < 0) {
#ifdef SYS_pidfd_open
            if (exited == -1) exited = (int)syscall(SYS_pidfd_open, pid, 0);
#endif
            struct pollfd child = {.fd = exited, .events = POLLIN};
            poll(&child, 1, exited >= 0 ? (left < 100 ? (int)left : 100) : 1);
            continue;
        }
        int r = poll(&fd, 1, left < 100 ? (int)left : 100);
        if (r == 0 || (r < 0 && errno == EINTR)) continue;
        if (r < 0) {
            out.problem = "poll failed";
            break;
        }
        if (cap == out.size) {
            size_t n = cap ? cap * 2 : 8192;
            if (n > limit + 1) n = limit + 1;
            char *data = realloc(out.data, n);
            if (!data) {
                out.problem = "capture allocation failed";
                break;
            }
            out.data = data;
            cap = n;
        }
        ssize_t n = read(p[0], out.data + out.size, cap - out.size);
        if (n < 0 && (errno == EINTR || errno == EAGAIN)) continue;
        if (n < 0) {
            out.problem = "read failed";
            break;
        }
        if (!n) fd.fd = -1;
        out.size += (size_t)n;
        if (out.size > limit) {
            out.size = limit;
            out.problem = "output limit exceeded";
            break;
        }
    }
    if (exited >= 0) close(exited);
    if (out.problem && pid > 0) {
        /* The unreaped leader pins this process group. */
        kill(-pid, SIGKILL);
        kill(pid, SIGKILL);
        while (waitpid(pid, NULL, 0) < 0 && errno == EINTR) {}
    }
    close(p[0]);
    return out;
}
