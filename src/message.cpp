#include "tny.hpp"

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

string Usage::json() const {
    return R"({"input_tokens":)" + to_string(input) + R"(,"output_tokens":)" + to_string(output) +
           R"(,"cached_input_tokens":)" + to_string(cached) + R"(,"requests":)" +
           to_string(requests) + "}";
}
string Result::json(const Session &s) const {
    return R"({"session_id":)" + quote(s.cfg.save ? s.id : "") + R"(,"model":)" +
           quote(s.cfg.model) + R"(,"provider":)" + quote(s.cfg.provider) + R"(,"exit_code":)" +
           to_string(status) + R"(,"output":)" + quote(output) + R"(,"error":)" + quote(error) +
           R"(,"tool_calls":[)" + calls + R"(],"usage":)" + usage.json() + "}";
}
} // namespace tny
