/* Export the actual C step function as a finite table for TLC. */
#include "completion.h"
#include <stdio.h>

#define NAME(x) [IDX_##x] = #x
static const char *const states[] = {NAME(EMPTY), NAME(LOADING), NAME(PENDING), NAME(READY),
                                     NAME(FAILED)};
static const char *const events[] = {NAME(OPEN), NAME(ACCEPT), NAME(EDIT),
                                     NAME(DONE), NAME(ERROR),  NAME(RESET)};
static const char *const actions[] = {NAME(NONE), NAME(LAUNCH), NAME(INSERT)};

int main(void) {
    puts("---- MODULE CompiledIndex ----\nStep(s, e) == CASE");
    for (size_t i = 0; i < sizeof states / sizeof *states; i++) {
        for (size_t j = 0; j < sizeof events / sizeof *events; j++) {
            index_state phase = (index_state)i;
            index_action effect = index_step(&phase, (index_event)j);
            printf("  %s s = \"%s\" /\\ e = \"%s\" -> <<\"%s\", \"%s\">>\n", i || j ? "[]" : "  ",
                   states[i], events[j], states[phase], actions[effect]);
        }
    }
    puts("====");
    return ferror(stdout) ? 1 : 0;
}
