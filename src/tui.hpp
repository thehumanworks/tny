#pragma once
#include "tny.hpp"

namespace tny {
struct Draft {
    string text;
    bool literal = false;
};
struct Choice {
    string name, detail;
};
struct ModelOptions {
    std::map<string, vector<string>> levels;
    vector<Choice> parse(const Config &, string_view body);
    vector<Choice> efforts(const Config &) const;
    void apply(Config &, string_view command) const;
};

class Screen {
    bool active;
    vector<Draft> history;

  public:
    ModelOptions options;
    explicit Screen(bool enable);
    void reset() { history.clear(); }
    std::optional<Draft> prompt(const Config &, const string &auth, const string &session,
                                bool has_output, const IO &);
};
string display(string_view text, bool multiline = true);
string skills(const Config &, string_view prompt);
} // namespace tny
