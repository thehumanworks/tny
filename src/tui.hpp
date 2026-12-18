#pragma once
#include "tny.hpp"

namespace tny {
struct Draft {
    string text;
    bool literal = false;
};

class Screen {
    bool active;
    vector<Draft> history;

  public:
    explicit Screen(bool enable);
    ~Screen();
    void reset() { history.clear(); }
    std::optional<Draft> prompt(const Config &, const string &auth, const string &session,
                                bool has_output, const IO &);
};
string display(string_view text, bool multiline = true);
string skills(const Config &, string_view prompt);
} // namespace tny
