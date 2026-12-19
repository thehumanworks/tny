#include "tny.hpp"
#include <cstdio>

namespace tny {
static string basic(const Message &m) {
    return R"({"role":)" + quote(m.role) + R"(,"content":)" + quote(m.content);
}

string Message::json() const {
    string s = basic(*this);
    if (visible_bytes) s += R"(,"visible_bytes":)" + to_string(visible_bytes);
    if (role == "tool") s += R"(,"tool_call_id":)" + quote(id);
    if (!calls.empty()) {
        string list;
        for (auto &c : calls)
            append(list, R"({"type":"function","id":)" + quote(c.id) + R"(,"function":{"name":)" +
                             quote(c.name) + R"(,"arguments":)" + quote(c.args) + "}}");
        s += R"(,"tool_calls":[)" + list + "]";
    }
    if (!reasoning.empty()) s += R"(,"responses_items":[)" + reasoning + "]";
    if (!reasoning_details.empty()) s += R"(,"reasoning_details":[)" + reasoning_details + "]";
    if (!reasoning_text.empty()) s += R"(,"reasoning_content":)" + quote(reasoning_text);
    return s + "}";
}

Message Message::from(Value v) {
    Message m{v["role"].str(), v["content"].str(), v["tool_call_id"].str()};
    m.visible_bytes = v["visible_bytes"].integer();
    if (m.visible_bytes > m.content.size()) throw Error("invalid prompt length");
    if (m.role != "user" && m.role != "assistant" && m.role != "tool")
        throw Error("invalid stored role");
    if ((v["content"] && !v["content"].is_string() && !yyjson_is_null(v["content"].v)) ||
        (m.role == "tool" && m.id.empty()))
        throw Error("unsupported stored message");
    auto calls = v["tool_calls"];
    for (size_t i = 0; i < calls.count(); i++) {
        auto c = calls.at(i);
        m.calls.push_back(
            {c["id"].str(), c["function"]["name"].str(), c["function"]["arguments"].str()});
    }
    auto items = v["responses_items"];
    for (size_t i = 0; i < items.count(); ++i) {
        Value item = items.at(i);
        if (item["type"].str() == "reasoning" && item["encrypted_content"].is_string())
            append(m.reasoning, item.dump());
    }
    auto details = v["reasoning_details"];
    for (size_t i = 0; i < details.count(); ++i) append(m.reasoning_details, details.at(i).dump());
    m.reasoning_text = v["reasoning_content"].str();
    return m;
}

string Message::wire(bool chat) const {
    if (chat) {
        Message copy = *this;
        copy.visible_bytes = 0;
        copy.reasoning.clear();
        return copy.json();
    }
    if (role == "tool")
        return R"({"type":"function_call_output","call_id":)" + quote(id) + R"(,"output":)" +
               quote(content) + "}";
    string items = reasoning;
    if (!content.empty() || calls.empty()) append(items, basic(*this) + "}");
    for (auto &c : calls)
        append(items, R"({"type":"function_call","call_id":)" + quote(c.id) + R"(,"name":)" +
                          quote(c.name) + R"(,"arguments":)" + quote(c.args) + "}");
    return items;
}

static string decimal(double value, int places) {
    char buf[64];
    std::snprintf(buf, sizeof buf, "%.*f", places, value);
    return buf;
}

// Weight cache hits by input tokens over the whole turn. Round the two
// percentages together so they always add to 100, even on a small prompt.
struct Rates {
    string speed, hit, miss;
    explicit Rates(const Usage &u, const char *missing)
        : speed(missing), hit(missing), miss(missing) {
        if (u.complete() && u.model.count() > 0)
            speed = decimal(1000.0 * u.output / u.model.count(), 1);
        if (u.cache_known()) {
            int tenths = int(1000.0 * u.cached / u.input + 0.5);
            auto percent = [](int n) {
                return to_string(n / 10) + (n % 10 ? "." + to_string(n % 10) : "");
            };
            hit = percent(tenths);
            miss = percent(1000 - tenths);
        }
    }
};

string Usage::summary(size_t width) const {
    Rates rate(*this, "n/a");
    auto duration = [](Millis ms) -> string {
        if (ms.count() < 1) return "<1ms";
        if (ms.count() < 1000) return decimal(ms.count(), 0) + "ms";
        return decimal(ms.count() / 1000, 2) + "s";
    };
    string tokens = "tokens n/a";
    if (reported) {
        tokens = to_string(input) + " in " + to_string(output) + " out";
        if (!complete()) tokens += " (partial)";
    }
    string cache =
        cache_known() ? "cache " + rate.hit + "% hit " + rate.miss + "% miss" : "cache n/a";
    string line;
    size_t used = 0;
    auto field = [&](const string &part, size_t reserve = 0) {
        if (used && width && used + 3 + part.size() + reserve > width) {
            line += '\n';
            used = 0;
        }
        line += used ? " · " : " ";
        used += (used ? 3 : 1) + part.size();
        line += part;
    };
    field(rate.speed + " tok/s");
    field("first " + (first ? duration(*first) : "n/a"));
    field("total " + duration(elapsed));
    // Keep the counts and their cache split together when they fit on a line.
    field(tokens, tokens.size() + cache.size() + 4 <= width ? cache.size() + 3 : 0);
    field(cache);
    return line;
}

string Usage::json() const {
    Rates rate(*this, "null");
    return R"({"input_tokens":)" + to_string(input) + R"(,"output_tokens":)" + to_string(output) +
           R"(,"cached_input_tokens":)" + to_string(cached) + R"(,"requests":)" +
           to_string(requests) + R"(,"reported_requests":)" + to_string(reported) +
           R"(,"total_tokens":)" + (complete() ? to_string(input + output) : "null") +
           R"(,"uncached_input_tokens":)" + (cache_known() ? to_string(input - cached) : "null") +
           R"(,"cache_hit_percent":)" + rate.hit + R"(,"cache_miss_percent":)" + rate.miss +
           R"(,"elapsed_ms":)" + decimal(elapsed.count(), 3) + R"(,"ttft_ms":)" +
           (first ? decimal(first->count(), 3) : "null") + R"(,"model_ms":)" +
           decimal(model.count(), 3) + R"(,"tokens_per_second":)" + rate.speed + "}";
}
string Result::json(const Session &s) const {
    return R"({"session_id":)" + quote(s.cfg.save ? s.id : "") + R"(,"model":)" +
           quote(s.cfg.model) + R"(,"provider":)" + quote(s.cfg.provider) + R"(,"exit_code":)" +
           to_string(status) + R"(,"output":)" + quote(output) + R"(,"error":)" + quote(error) +
           R"(,"tool_calls":[)" + calls + R"(],"usage":)" + usage.json() + "}";
}
} // namespace tny
