#include "tui.hpp"
#include "signin.hpp"
#include <algorithm>
#include <set>

namespace tny {
static bool token(string_view s, size_t limit) {
    return !s.empty() && s.size() <= limit &&
           std::all_of(s.begin(), s.end(), [](unsigned char c) { return c > 32 && c < 127; });
}

vector<Choice> ModelOptions::parse(const Config &cfg, string_view body) {
    Doc result(body);
    bool plan = result["models"].array();
    auto list = plan ? result["models"] : result["data"];
    if (!list.array()) throw Error("invalid model list");
    if (list.count() > 65536) throw Error("model list too large");

    // ChatGPT ranks its visible models. API-key catalogs commonly provide
    // unsorted IDs with creation timestamps instead.
    struct Entry {
        size_t created;
        Value item;
    };
    vector<Entry> entries;
    size_t i, count;
    yyjson_val *raw;
    yyjson_arr_foreach(list.v, i, count, raw) {
        Value row{raw};
        if ((row["visibility"] || (plan && cfg.key.empty())) && row["visibility"].str() != "list")
            continue;
        entries.push_back({yyjson_get_uint(row["created"].v), row});
    }
    if (!plan)
        std::stable_sort(entries.begin(), entries.end(),
                         [](auto &a, auto &b) { return a.created > b.created; });

    vector<Choice> out;
    std::set<string> seen;
    ModelOptions next;
    for (auto &entry : entries) {
        auto m = entry.item;
        string id = plan ? m["slug"].str(m["id"].str()) : m["id"].str();
        if (!token(id, 256) || !seen.insert(id).second) continue;
        auto label = m["display_name"].str(m["name"].str());
        if (label == id || label.size() > 256) label.clear();
        if (id == cfg.model) label = label.empty() ? "current" : "current · " + label;
        auto efforts = m["supported_reasoning_levels"];
        if (!efforts) efforts = m["supported_reasoning_efforts"];
        if (efforts.array()) {
            auto &values = next.levels[id];
            for (size_t k = 0; k < std::min(size_t(32), efforts.count()); ++k) {
                auto item = efforts.at(k);
                auto value = item.str(item["effort"].str());
                if (token(value, 32) && value != "default" &&
                    std::find(values.begin(), values.end(), value) == values.end())
                    values.push_back(value);
            }
        }
        out.push_back({std::move(id), std::move(label)});
    }
    if (out.empty()) throw Error("no available models");
    levels = std::move(next.levels);
    return out;
}

vector<Choice> ModelOptions::efforts(const Config &cfg) const {
    vector<Choice> out{
        {"default", cfg.effort.empty() ? "current · provider decides" : "provider decides"}};
    auto add = [&](const string &level) {
        out.push_back({level, level == cfg.effort ? "current" : ""});
    };
    auto it = levels.find(cfg.model);
    if (it != levels.end()) {
        for (auto &level : it->second) add(level);
    } else {
        for (auto level : {"low", "medium", "high", "xhigh", "max"}) add(level);
        if (cfg.base != openai_base || cfg.model != default_openai_model) {
            add("none");
            add("minimal");
        }
    }
    return out;
}

void ModelOptions::apply(Config &cfg, string_view command) const {
    bool model = command.starts_with("/model ");
    auto value = command.substr(model ? 7 : 8);
    value = value.substr(0, value.find_last_not_of(' ') + 1);
    auto supported = [&](string_view effort) {
        if (effort.empty()) return true;
        for (auto &entry : efforts(cfg))
            if (entry.name == effort) return true;
        return false;
    };
    if (model) {
        if (!token(value, 256)) throw Error("expected /model ID");
        cfg.model = value;
        if (!supported(cfg.effort)) cfg.effort.clear();
    } else {
        if (!token(value, 32) || !supported(value)) throw Error("choose a listed /effort level");
        cfg.effort = value == "default" ? "" : value;
    }
}
} // namespace tny
