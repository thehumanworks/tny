#include "tny.hpp"
#include "host.h"
#include <algorithm>
#include <ctime>
#include <fcntl.h>
#include <fstream>
#include <sys/file.h>
#include <unistd.h>

namespace tny {
string stamp(size_t seconds) {
    time_t now = time(nullptr) + seconds;
    struct tm tm{};
    gmtime_r(&now, &tm);
    char buf[32];
    strftime(buf, sizeof buf, "%Y-%m-%dT%H:%M:%SZ", &tm);
    return buf;
}
static string hex(uint64_t n) {
    char s[17];
    snprintf(s, sizeof s, "%016llx", (unsigned long long)n);
    return s;
}
string random_id() {
    uint64_t n;
    if (!std::ifstream("/dev/urandom", std::ios::binary).read((char *)&n, sizeof n))
        throw Error("no system randomness");
    return hex(n);
}
static void check_id(string_view id) {
    if (id.size() != 16 || id.find_first_not_of("0123456789abcdef") != string::npos)
        throw Error("invalid session or result id");
}
string read_file(const fs::path &path) {
    std::ifstream f(path, std::ios::binary | std::ios::ate);
    auto n = f.tellg();
    if (n < 0 || n > 256 * 1024 * 1024)
        throw Error("cannot read file or file too large: " + path.string());
    string data(size_t(n), '\0');
    if (!f.seekg(0).read(data.data(), n)) throw Error("short read: " + path.string());
    return data;
}
string optional_file(const fs::path &p) { return fs::exists(p) ? read_file(p) : ""; }

void publish(const fs::path &path, string_view data, bool sync) {
    string tmp = path.string() + "." + random_id();
    int fd = open(tmp.c_str(), O_WRONLY | O_CREAT | O_EXCL | O_CLOEXEC, 0600);
    if (fd < 0) throw Error("cannot create " + tmp);
    while (!data.empty()) {
        ssize_t n = write(fd, data.data(), data.size());
        if (n < 0 && errno == EINTR) continue;
        if (n <= 0) break;
        data.remove_prefix(size_t(n));
    }
    bool ok = data.empty() && (!sync || fsync(fd) == 0);
    if (close(fd) != 0 || !ok || rename(tmp.c_str(), path.c_str()) != 0) {
        unlink(tmp.c_str());
        throw Error("cannot publish " + path.string());
    }
}
void Lock::acquire(const fs::path &p, bool wait) {
    fd = open(p.c_str(), O_CREAT | O_RDWR | O_CLOEXEC | O_NOFOLLOW, 0600);
    if (fd < 0 || flock(fd, wait ? LOCK_EX : LOCK_EX | LOCK_NB))
        throw Error("busy or inaccessible: " + p.string());
}
Lock::~Lock() {
    if (fd >= 0) close(fd);
}

fs::path session_root(const Config &cfg) {
    // Keep existing workspace identities and session files.
    uint64_t h = 0xcbf29ce484222325ULL;
    for (unsigned char c : cfg.workspace()) h = (h ^ c) * 0x100000001b3ULL;
    return cfg.state / "sessions" / hex(h);
}

vector<string> sessions(const Config &cfg) {
    vector<std::pair<fs::file_time_type, string>> rows;
    if (fs::exists(session_root(cfg)))
        for (auto &entry : fs::directory_iterator(session_root(cfg))) {
            auto id = entry.path().filename().string();
            if (id.size() != 16 || id.find_first_not_of("0123456789abcdef") != string::npos)
                continue;
            auto path = entry.path() / "session.json";
            std::error_code ec;
            auto t = fs::last_write_time(path, ec);
            if (!ec) rows.emplace_back(t, id);
        }
    std::sort(rows.rbegin(), rows.rend());
    vector<string> ids;
    for (auto &row : rows) ids.push_back(row.second);
    return ids;
}

bool View::active(size_t i) const {
    return i >= before || std::binary_search(keep.begin(), keep.end(), i);
}
string View::json() const {
    string indices;
    for (auto i : keep) append(indices, to_string(i));
    return R"({"before":)" + to_string(before) + R"(,"keep":[)" + indices + R"(],"summary":)" +
           quote(note) + "}";
}

Session::Session(Config config, string resume) : cfg(std::move(config)), created(stamp()) {
    if (!cfg.save && !resume.empty()) throw Error("ephemeral sessions cannot resume saved history");
    if (resume == "last") {
        auto ids = sessions(cfg);
        if (ids.empty()) throw Error("no saved sessions in this workspace");
        resume = ids.front();
    }
    id = resume.empty() ? random_id() : resume;
    check_id(id);
    if (!cfg.save) return;
    dir = session_root(cfg) / id;
    if (resume.empty()) {
        if (!fs::create_directories(dir)) throw Error("session id collision");
    } else if (!fs::is_regular_file(dir / "session.json")) throw Error("session not found");
    lock.acquire(dir / "lock");
    if (resume.empty()) return;
    Doc saved(read_file(dir / "session.json"));
    if (saved["id"].str() != id || saved["workspace"].str() != cfg.workspace() ||
        !saved["messages"].array())
        throw Error("invalid session or workspace mismatch");
    created = saved["created"].str(created);
    title = saved["title"].str();
    parent = saved["fork_of"].str();
    auto usage = saved["context_usage"];
    if (usage && saved["model"].str() == cfg.model && saved["backend"].str() == cfg.provider &&
        usage["wire"].str() == (cfg.chat ? "chat" : "responses"))
        meter = {usage["tokens"].integer(), usage["bytes"].integer()};
    size_t i, count;
    yyjson_val *row;
    yyjson_arr_foreach(saved["messages"].v, i, count, row) {
        messages.push_back(Message::from({row}));
        append(history, Value{row}.dump());
        if (messages.back().role == "user") ++turns;
    }
    this->saved = messages.size();
    auto sel = saved["compact"];
    view.before = sel["before"].integer();
    if (sel && (!sel.object() || (sel["keep"] && !sel["keep"].array())))
        throw Error("invalid saved selection");
    if (view.before > messages.size()) throw Error("bad context boundary");
    view.note = sel["summary"].str();
    for (size_t i = 0; i < sel["keep"].count(); ++i) {
        size_t k = sel["keep"].at(i).integer();
        if (k >= view.before || (!view.keep.empty() && k <= view.keep.back()))
            throw Error("bad context selection");
        view.keep.push_back(k);
    }
    // An interrupted command is never executed on resume. Complete its protocol
    // record, making the unknown outcome visible to the next turn.
    size_t k = messages.size();
    while (k && messages[k - 1].role == "tool") --k;
    if (k) {
        auto calls = messages[k - 1].calls;
        for (auto &c : calls) {
            bool answered = false;
            for (size_t i = k; i < messages.size(); ++i)
                if (messages[i].id == c.id) answered = true;
            if (!answered) messages.emplace_back("tool", "interrupted; outcome unknown", c.id);
        }
    }
}

void Session::save(string_view status) {
    if (!cfg.save) return;
    string data = R"({"id":)" + quote(id) + R"(,"workspace":)" + quote(cfg.workspace()) +
                  R"(,"created":)" + quote(created) + R"(,"updated":)" + quote(stamp()) +
                  R"(,"title":)" + quote(title) + R"(,"backend":)" + quote(cfg.provider) +
                  R"(,"model":)" + quote(cfg.model) + R"(,"status":)" + quote(status);
    if (!parent.empty()) data += R"(,"fork_of":)" + quote(parent);
    if (meter.bytes && !cfg.embedded)
        data += R"(,"context_usage":{"tokens":)" + to_string(meter.tokens) + R"(,"bytes":)" +
                to_string(meter.bytes) + R"(,"wire":)" + quote(cfg.chat ? "chat" : "responses") +
                "}";
    if (view.before) data += R"(,"compact":)" + view.json();
    data += R"(,"messages":[)";
    for (; saved < messages.size(); ++saved) {
        append(history, messages[saved].json());
        if (messages[saved].role == "user") ++turns;
    }
    data += history;
    data += R"(],"turns":)" + to_string(turns) + "}";
    if (data.size() > 256 * 1024 * 1024) throw Error("session exceeds storage limit");
    // Intermediate snapshots need atomic process crash recovery. Flush the
    // final snapshot, memory writes and captured results before returning.
    publish(dir / "session.json", data, status != "running");
}

View Session::select(size_t before, string note, string_view indices) const {
    if (before > messages.size()) throw Error("bad boundary");
    vector<bool> marked(before);
    while (!indices.empty()) {
        size_t sep = indices.find(',');
        size_t n = number(indices.substr(0, sep));
        if (n >= before) throw Error("select prior messages from tny context list");
        marked[n] = true;
        if (sep == string_view::npos) break;
        indices.remove_prefix(sep + 1);
        if (indices.empty()) throw Error("trailing comma");
    }
    View next{before, {}, std::move(note)};
    for (size_t i = 0; i < before;) {
        size_t end = i + 1;
        bool take = marked[i];
        if (!messages[i].calls.empty())
            while (end < before && messages[end].role == "tool") take |= marked[end++];
        if (take) {
            if (messages[i].role == "tool") throw Error("unpaired tool result");
            for (size_t k = i; k < end; ++k) next.keep.push_back(k);
        }
        i = end;
    }
    return next;
}

string prefix(string_view s, size_t limit) {
    return string(s.substr(0, text_prefix(s.data(), std::min(limit, s.size()))));
}
static string base64(string_view data) {
    constexpr char alphabet[] = "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    string s = "base64: ";
    for (size_t i = 0; i < data.size(); i += 3) {
        unsigned v = 0;
        for (size_t j = 0; j < 3; ++j)
            v = v * 256 + (i + j < data.size() ? (unsigned char)data[i + j] : 0);
        for (size_t j = 0; j < 4; ++j)
            s += i + j <= data.size() ? alphabet[(v >> (18 - j * 6)) & 63] : '=';
    }
    return s;
}

string Session::capture(string_view data) {
    auto preview = prefix(data, cfg.preview);
    if (preview.size() == data.size()) return preview;
    if (preview.empty()) preview = "[binary output]";
    string handle = random_id();
    if (cfg.save) {
        fs::create_directories(dir / "results");
        auto path = dir / "results" / (handle + ".txt");
        publish(path, data);
        if (cfg.remote) return preview + "\nfull: tny context read @" + handle;
        return preview + "\nfull: " + path.string();
    }
    if (data.size() > 1024 * 1024 - held) return preview + "\n[ephemeral output limit exceeded]";
    blobs.emplace(handle, data);
    held += data.size();
    return preview + "\nfull: tny context read @" + handle;
}

string Session::control(const vector<string> &w, bool single) {
    if (w.size() < 3 || w.size() > 5)
        throw Error("expected context list, read, compact, clear or fork");
    const auto &op = w[2];
    string arg = w.size() > 3 ? w[3] : "", extra = w.size() > 4 ? w[4] : "";
    if (op == "list") {
        size_t i = arg.empty() ? 0 : number(arg);
        string hits;
        for (size_t n = 0; i < messages.size() && n < 16; ++i) {
            const auto &m = messages[i];
            auto raw = m.json();
            if (raw.find(extra) == string::npos) continue;
            append(hits, R"({"index":)" + to_string(i) + R"(,"role":)" + quote(m.role) +
                             R"(,"active":)" + (view.active(i) ? "true" : "false") +
                             R"(,"bytes":)" + to_string(raw.size()) + R"(,"excerpt":)" +
                             quote(prefix(m.content.empty() ? raw : m.content, 160)) + "}");
            ++n;
        }
        return R"({"last_input_tokens":)" + to_string(last_input) + R"(,"context_window":)" +
               to_string(cfg.window) + R"(,"context_percent":)" +
               to_string(cfg.percent(meter.tokens)) + R"(,"messages":[)" + hits +
               R"(],"next_index":)" + to_string(i) + R"(,"complete":)" +
               (i >= messages.size() ? "true" : "false") + "}";
    }
    if (op == "read") {
        size_t off = extra.empty() ? 0 : number(extra);
        string raw;
        if (arg.starts_with('@')) {
            auto key = arg.substr(1);
            check_id(key);
            if (cfg.save) raw = read_file(dir / "results" / (key + ".txt"));
            else if (blobs.contains(key)) raw = blobs.at(key);
            else throw Error("unknown handle");
        } else {
            size_t i = number(arg);
            if (i >= messages.size()) throw Error("unknown message");
            raw = messages[i].json();
        }
        if (off > raw.size()) throw Error("invalid offset");
        auto part = string_view(raw).substr(off, 16384);
        size_t valid = text_prefix(part.data(), part.size());
        if (valid && valid < part.size() && valid + 3 >= part.size() &&
            off + part.size() < raw.size())
            part = part.substr(0, valid);
        string result = valid == part.size() ? string(part) : base64(part);
        if (off + part.size() < raw.size())
            result += "\n[next offset " + to_string(off + part.size()) + "]";
        return result;
    }
    if (!single || messages.empty() || messages.back().calls.size() != 1)
        throw Error("send context changes as a single terminal call");
    if (op == "clear" && w.size() == 3) {
        view = {messages.size() - 1, {}, {}};
        return "context cleared";
    }
    if ((op != "compact" && op != "fork") || w.size() < 4)
        throw Error("use tny context compact 'summary' 0,4 or tny context fork 'summary' 0,4");
    View next = select(messages.size() - 1, arg, extra);
    if (op == "compact") {
        view = std::move(next);
        return "context compacted";
    }
    if (!cfg.save) throw Error("fork requires a saved session");
    Session child(cfg);
    child.parent = id;
    child.title = prefix(arg, 80);
    if (!arg.empty()) child.messages.emplace_back("assistant", arg);
    for (auto i : next.keep) child.messages.push_back(messages[i]);
    child.save();
    return "forked session " + child.id;
}

string memory(const Config &cfg, const vector<string> &w) {
    bool write = w.size() == 5 && w[2] == "set";
    if (write && !cfg.save) throw Error("persistent memory writes unavailable in ephemeral mode");
    auto path = cfg.state / "memories.json";
    Lock lock;
    if (write) {
        fs::create_directories(cfg.state);
        lock.acquire(cfg.state / "memory.lock");
    }
    Doc old(fs::exists(path) ? read_file(path) : "{}");
    if (!old.object()) throw Error("invalid memory store");
    if (w.size() == 3 && w[2] == "list") return old.dump();
    if (w.size() == 4 && w[2] == "get") {
        auto value = old[w[3].c_str()];
        if (!value) throw Error("unknown memory");
        return value.str();
    }
    if (!write || w[3].empty()) throw Error("use memory list, get KEY or set KEY 'VALUE'");
    string obj = quote(w[3]) + ":" + quote(w[4]);
    size_t i, n;
    yyjson_val *k, *v;
    yyjson_obj_foreach(old.v, i, n, k, v) {
        if (Value{k}.str() != w[3]) append(obj, Value{k}.dump() + ":" + Value{v}.dump());
    }
    publish(path, "{" + obj + "}");
    return "saved";
}
} // namespace tny
