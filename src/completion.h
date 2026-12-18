#ifndef TNY_TUI_INDEX_H
#define TNY_TUI_INDEX_H

/* A late scan can fill the cache. Only an explicit acceptance with no
 * intervening edit, dismissal or workspace change can change the draft. */
typedef enum { IDX_EMPTY, IDX_LOADING, IDX_PENDING, IDX_READY, IDX_FAILED } index_state;
typedef enum { IDX_OPEN, IDX_ACCEPT, IDX_EDIT, IDX_DONE, IDX_ERROR, IDX_RESET } index_event;
typedef enum { IDX_NONE, IDX_LAUNCH, IDX_INSERT } index_action;

static inline index_action index_step(index_state *state, index_event event) {
    if (event == IDX_RESET) *state = IDX_EMPTY;
    else if (event == IDX_OPEN && (*state == IDX_EMPTY || *state == IDX_FAILED)) {
        *state = IDX_LOADING;
        return IDX_LAUNCH;
    } else if (*state == IDX_LOADING || *state == IDX_PENDING) {
        if (event == IDX_ACCEPT) *state = IDX_PENDING;
        else if (event == IDX_EDIT) *state = IDX_LOADING;
        else if (event == IDX_ERROR) *state = IDX_FAILED;
        else if (event == IDX_DONE) {
            index_action action = *state == IDX_PENDING ? IDX_INSERT : IDX_NONE;
            *state = IDX_READY;
            return action;
        }
    }
    return IDX_NONE;
}

#endif
