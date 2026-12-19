#pragma once
#include "json.hpp"
#include <chrono>
#include <filesystem>
#include <functional>
#include <map>
#include <optional>

namespace tny {
namespace fs = std::filesystem;
inline constexpr char default_openai_model[] = "gpt-6.3-astra";

struct Remote {
    string host, port, path;
    explicit operator bool() const { return !host.empty(); }
    string target() const;
};
struct Config {
    fs::path cwd, state;
    Remote remote;
    string workspace() const;
    string model, base, key, effort, extra, provider = "openai";
    size_t steps = 0, preview = 8192, window = 258000;
    bool chat = false, save = true, confirm = false, embedded = false;
    size_t percent(size_t tokens) const {
        return tokens >= window ? 100 : size_t(100.0 * tokens / window);
    }
};
struct Call {
    string id, name, args;
};
struct Message {
    string role, content, id;
    size_t visible_bytes = 0;
    vector<Call> calls;
    string reasoning, reasoning_text, reasoning_details;
    string json() const;
    static Message from(Value v);
    string wire(bool chat) const;
    Message(string role, string text, string id = {})
        : role(std::move(role)), content(std::move(text)), id(std::move(id)) {}
};
struct View {
    size_t before = 0;
    vector<size_t> keep;
    string note;
    bool active(size_t i) const;
    string json() const;
};
struct Lock {
    int fd = -1;
    Lock() = default;
    Lock(const Lock &) = delete;
    void acquire(const fs::path &path, bool wait = false);
    ~Lock();
};
struct Session {
    Config cfg;
    string id, parent, created, title;
    fs::path dir;
    vector<Message> messages;
    std::map<string, string> blobs;
    size_t held = 0, last_input = 0;
    // Token count and serialized length of the same active request.
    struct {
        size_t tokens = 0, bytes = 0;
    } meter;
    // Serialized append-only transcript. View changes never rewrite its entries.
    string history;
    size_t saved = 0, turns = 0;
    View view;
    Lock lock;
    explicit Session(Config config, string resume = {});
    void save(string_view status = "done");
    View select(size_t before, string note, string_view indices) const;
    string control(const vector<string> &words, bool single);
    string capture(string_view output);
};
struct Tokens {
    size_t input = 0, output = 0, cached = 0;
    size_t reported = 0, cache_reports = 0;
};
struct Usage : Tokens {
    using Clock = std::chrono::steady_clock;
    using Millis = std::chrono::duration<double, std::milli>;
    size_t requests = 0;
    Clock::time_point start{};
    Millis elapsed{}, model{};
    std::optional<Millis> first;
    void mark_output() {
        if (!first) first = Clock::now() - start;
    }
    bool complete() const { return requests && reported == requests; }
    bool cache_known() const { return complete() && input && cache_reports == requests; }
    string json() const;
    string summary(size_t width) const;
};
struct IO {
    std::function<string()> access_token;
    std::function<void(string_view)> command;
    std::function<bool()> cancelled = [] { return false; };
    std::function<void(string_view)> text = [](string_view) {};
    std::function<bool(const Call &, const string &)> allow;
};
struct Result {
    string output, error, calls;
    Usage usage;
    int status = 0;
    string json(const Session &s) const;
};
void publish(const fs::path &path, string_view data, bool sync = true);
string read_file(const fs::path &path);
string optional_file(const fs::path &path);
string memory(const Config &cfg, const vector<string> &words);
string instructions(const Config &cfg, const IO &io);
vector<string> sessions(const Config &cfg);
fs::path session_root(const Config &cfg);
string stamp(size_t seconds = 0);
string random_id();
string prefix(string_view text, size_t limit);
Result turn(Session &session, const string &prompt, IO &io, string_view attachments = {});

// Wait for the model list, keyboard or active file scan. Dropping a pending
// request cancels it without any background threads owned by the editor.
using ModelRequest = std::function<std::optional<string>(int input, int scan)>;
ModelRequest request_models(const Config &, const string &credential);

// A request stream owns one connection cache for the whole turn. The active
// prefix is serialized once and only rebuilt after an explicit view change.
class Provider {
    const Config &cfg;
    void *curl = nullptr;
    string system, input;
    size_t sent = 0;

  public:
    Provider(const Config &, const IO &);
    ~Provider();
    Provider(const Provider &) = delete;
    void reset() {
        sent = 0;
        input.clear();
    }
    Message next(Session &, Usage &, IO &);
};
} // namespace tny
