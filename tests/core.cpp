#include "stream.hpp"
#include "workspace.hpp"
#include <cassert>
#include <iostream>
using namespace tny;

template <class F> void fails(F fn) {
    try {
        fn();
        assert(false);
    } catch (const Error &) {}
}

static void chunks(bool chat, const string &data) {
    for (size_t k = 0; k <= data.size(); ++k) {
        IO io;
        Usage usage;
        usage.start = Usage::Clock::now();
        usage.requests = 1;
        string rendered;
        io.text = [&](string_view s) { rendered += s; };
        Stream stream(io, usage, chat);
        stream.feed(string_view(data).substr(0, k));
        stream.feed(string_view(data).substr(k));
        Message m = stream.finish();
        assert(rendered == "€" && m.content == rendered && m.calls.size() == 1);
        auto &c = m.calls.front();
        assert(c.name == "terminal" && c.id == "c1" && c.args == R"({"command":"true"})");
        assert(usage.input == 17 && usage.cached == 11 && usage.output == 3);
        assert(usage.first && usage.complete() && usage.cache_known());
        auto saved = m.json();
        assert(Message::from(Doc(saved)).json() == saved);
    }
}

static void selection() {
    Config c;
    c.save = false;
    Session s(c);
    auto &m = s.messages;
    m.emplace_back("user", "choose");
    m.emplace_back("assistant", "");
    m.back().calls = {{"t", "terminal", "{}"}, {"u", "terminal", "{}"}};
    m.emplace_back("tool", "one", "t");
    m.emplace_back("tool", "two", "u");
    m.emplace_back("assistant", "answer");
    m.emplace_back("user", "next");
    m.emplace_back("assistant", "");
    m.back().calls = {{"v", "terminal", "{}"}};
    m.emplace_back("tool", "three", "v");
    // Independent oracle for every subset, each supplied twice in reverse.
    constexpr int group[] = {1, 14, 14, 14, 16, 32, 192, 192};
    for (int mask = 0; mask < 256; ++mask) {
        string list;
        for (int i = 7; i >= 0; --i)
            if (mask & (1 << i)) append(list, to_string(i) + "," + to_string(i));
        auto v = s.select(m.size(), "note", list);
        for (size_t i = 0; i < m.size(); ++i) assert(v.active(i) == bool(mask & group[i]));
        assert(v.active(m.size()));
    }
    for (auto invalid : {"-1", "1,", "3,,1", "0,8", "[2]", "18446744073709551616"})
        fails([&] { s.select(m.size(), "note", invalid); });
    auto preview = s.capture(string(12000, 'a') + "END");
    auto handle = preview.substr(preview.find('@'));
    assert(s.control({"tny", "context", "read", handle, "12000"}, true) == "END");
    auto binary = s.capture(string("\0\1\2", 3));
    assert(s.control({"tny", "context", "read", binary.substr(binary.find('@'))}, true) ==
           "base64: AAEC");
    fails([&] { s.control({"tny", "context", "read", "@../file"}, true); });
    fails([&] { s.control({"tny", "context", "clear"}, false); });
}

int main() {
    selection();
    assert(prefix("A€", 3) == "A" && prefix("A€", 4) == "A€");
    for (auto text : {"\xc0\x80", "\xed\xa0\x80", "\xf4\x90\x80\x80", "\xe0\x80\x80"})
        assert(text_prefix(text, strlen(text)) == 0);
    string data = R"(data: {"type":"response.output_text.delta","delta":"€"}

data: {"type":"response.function_call_arguments.delta","output_index":1,"delta":"{\"command\":"}

data: {"type":"response.function_call_arguments.delta","output_index":1,"delta":"\"true\"}"}

data: {"type":"response.output_item.done","output_index":1,"item":{"type":"function_call","name":"terminal","call_id":"c1","arguments":""}}

)";
    IO io;
    Usage u;
    Stream cut(io, u, false);
    cut.feed(data);
    fails([&] { cut.finish(); });
    chunks(
        false,
        data +
            R"(data: {"type":"response.completed","response":{"status":"completed","usage":{"input_tokens":17,"input_tokens_details":{"cached_tokens":11},"output_tokens":3}}}

)");
    chunks(
        true,
        R"(data: {"choices":[],"usage":{"prompt_tokens":17,"prompt_tokens_details":{"cached_tokens":11},"completion_tokens":1}}

data: {"choices":[{"delta":{"content":"€","tool_calls":[{"index":0,"id":"c1","function":{"name":"terminal","arguments":"{\"command\":"}}]}}]}

data: {"choices":[{"delta":{"tool_calls":[{"index":0,"function":{"arguments":"\"true\"}"}}]},"finish_reason":"tool_calls"}]}

data: {"choices":[],"usage":{"completion_tokens":3}}

data: [DONE]

)");
    Config cfg;
    cfg.cwd = ".";
    Job large(cfg, "yes x", 1, 4096);
    large.wait(io);
    assert(large.child.problem && large.child.size == 4096 && large.child.status == 125);
    Job slow(cfg, "exec 1>&- 2>&-; sleep 9", 1, 4096);
    slow.wait(io);
    assert(slow.child.problem && slow.child.status == 124);
    std::cout << "context subsets, stream splits, capture, timeout OK\n";
}
