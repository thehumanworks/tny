#pragma once
#include "tui.hpp"
#include "workspace.hpp"
#include "completion.h"
#include <chrono>

namespace tny {
struct Form {
    string original, body;
    vector<Choice> fields;
    size_t current = 0;
    string expand();
};

// A composer owns its scan until submit or cancellation. A workspace change
// cannot inherit another prompt's worker, cached paths or pending Tab.
struct Composer {
    const Config &cfg;
    const string &session;
    ModelOptions &options;
    Draft draft;
    size_t cursor = 0, selected = 0;
    vector<Choice> matches;
    char kind = 0;
    string notice;
    std::optional<Form> form;
    std::optional<Job> scan;
    ModelRequest request;

    Composer(const Config &cfg, const string &session, ModelOptions &options)
        : cfg(cfg), session(session), options(options) {}
    void changed();
    void dismiss(bool clear);
    void refresh();
    bool loading() const { return file_state == IDX_LOADING || file_state == IDX_PENDING; }
    bool collect();
    void accept();
    bool enter();

  private:
    index_state file_state = IDX_EMPTY;
    index_state model_state = IDX_EMPTY;
    std::chrono::steady_clock::time_point started;
    size_t start = 0;
    bool hidden = false, dirty = true;
    string query;
    string model_error;
    std::map<char, vector<Choice>> catalog;
    vector<Choice> choices(char type);
    void files();
    void models();
    void collect_files();
    void choose_prompt(const string &name);
    void review(string text);
};
} // namespace tny
