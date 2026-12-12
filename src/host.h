#pragma once
#include <stddef.h>
#ifdef __cplusplus
extern "C" {
#endif

/* A shell owns a process group. Both pipes and the child are settled before return. */
struct capture {
    char *data;
    size_t size;
    int status;
    const char *problem;
};
struct capture execute(const char *cwd, const char *command, int timeout_s, size_t limit,
                       int (*cancelled)(void *), void *opaque);
size_t text_prefix(const char *s, size_t len);

#ifdef __cplusplus
}
#endif
