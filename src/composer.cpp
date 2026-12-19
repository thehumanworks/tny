#include "composer.hpp"
#include "signin.hpp"
#include <algorithm>
#include <fcntl.h>
#include <strings.h>
#include <sys/stat.h>
#include <unistd.h>

namespace tny {
using Clock = std::chrono::steady_clock;
static constexpr size_t max_text = 65536;
static constexpr auto letters = "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_-";
static constexpr std::pair<string_view, string_view> commands[] = {
    {"help", "show shortcuts"},
    {"model", "choose a model from this provider"},
    {"effort", "set reasoning effort"},
    {"new", "start a new session"},
    {"recall", "quote a previous chat"},
    {"resume", "continue a saved session"},
    {"sessions", "list saved IDs"},
    {"remote", "switch SSH workspace or disconnect"},
    {"rename", "title this session"},
    {"login", "continue with ChatGPT"},
    {"status", "show active credentials"},
    {"logout", "sign out of ChatGPT"},
    {"clear", "discard pending shell output"},
    {"quit", "leave tny"},
    {"exit", "leave tny"}};
static char picker(string_view command) {
    if (command == "/model") return 'M';
    if (command == "/effort") return 'E';
    if (command == "/resume") return 'S';
    if (command == "/recall") return 'R';
    return 0;
}
static bool builtin(string_view name) {
    return std::any_of(std::begin(commands), std::end(commands),
                       [&](auto &c) { return name == c.first; });
}
static bool valid(string_view name) {
    return !name.empty() && name.size() <= 128 && name.find_first_not_of(letters) == name.npos;
}
static bool clean(string_view s, bool path = false) {
    if (text_prefix(s.data(), s.size()) != s.size()) return false;
    for (unsigned char c : s)
        if ((c < 32 && (path || (c != '\n' && c != '\t' && c != '\r'))) || c == 127) return false;
    return true;
}

// Presets and skills belong to the person running the harness. Local project
// entries take precedence over the home directory even when the shell is remote.
static vector<fs::path> roots(const Config &cfg, char kind) {
    vector<fs::path> out;
    auto add = [&](const fs::path &base) {
        auto dir = base / ".agents" / (kind == '$' ? "skills" : "prompts");
        std::error_code ec;
        if (fs::is_directory(dir, ec) && !fs::is_symlink(dir, ec) &&
            !fs::is_symlink(dir.parent_path(), ec))
            out.push_back(dir);
    };
    for (auto path = cfg.cwd;; path = path.parent_path()) {
        add(path);
        std::error_code ec;
        if (path == path.root_path() || fs::exists(path / ".git", ec)) break;
    }
    add(cfg.state.parent_path());
    return out;
}

static string load(const Config &cfg, char kind, const string &name) {
    if (!valid(name)) return {};
    for (auto &root : roots(cfg, kind)) {
        auto path = kind == '$' ? root / name / "SKILL.md" : root / (name + ".md");
        std::error_code ec;
        if (kind == '$' && fs::is_symlink(path.parent_path(), ec)) continue;
        int fd = open(path.c_str(), O_RDONLY | O_NOFOLLOW | O_CLOEXEC | O_NONBLOCK);
        if (fd < 0) {
            if (errno == ENOENT) continue;
            break;
        }
        struct stat st{};
        char buffer[max_text];
        ssize_t n = -1;
        if (fstat(fd, &st) == 0 && S_ISREG(st.st_mode) && st.st_size > 0 &&
            size_t(st.st_size) <= max_text)
            n = read(fd, buffer, st.st_size);
        close(fd);
        if (n <= 0 || n != st.st_size || !clean({buffer, size_t(n)})) break;
        string body(buffer, n);
        body.erase(body.find_last_not_of("\r\n") + 1);
        if (body.find_first_not_of(" \t\n\r") != body.npos) return body;
        break;
    }
    if (kind == '/') throw Error("cannot read prompt · use UTF-8 up to 64 KiB");
    return {};
}

string skills(const Config &cfg, string_view prompt) {
    string out;
    vector<string> seen;
    for (size_t i = 0; (i = prompt.find('$', i)) != prompt.npos;) {
        size_t first = ++i;
        if (i > 1 && !isspace((unsigned char)prompt[i - 2])) continue;
        auto end = prompt.find_first_not_of(letters, i);
        auto token = prompt.substr(first, end - first);
        if (!valid(token)) continue;
        string name(token);
        if (std::find(seen.begin(), seen.end(), name) != seen.end()) continue;
        auto body = load(cfg, '$', name);
        if (body.empty()) continue;
        out += "\n\nSkill $" + name + "\n" + body;
        if (out.size() > 4 * max_text) throw Error("selected skills exceed 256 KiB");
        seen.push_back(name);
    }
    return out;
}

vector<Choice> Composer::choices(char type) {
    vector<Choice> entries;
    if (type == 'E') return options.efforts(cfg);
    if (type == 'R' || type == 'S') {
        if (type == 'S') entries.push_back({"last", "most recent"});
        size_t budget = 8 << 20;
        for (auto &id : sessions(cfg)) {
            if (type == 'R' && id == session) continue;
            auto path = session_root(cfg) / id / "session.json";
            string title;
            std::error_code ec;
            auto size = fs::file_size(path, ec);
            if (!ec && size <= budget && size <= 1 << 20) {
                budget -= size;
                try {
                    title = Doc(read_file(path))["title"].str();
                } catch (const Error &) {}
            }
            entries.push_back({id, title});
        }
        return entries;
    }
    if (type == '/')
        for (auto &[name, desc] : commands) entries.push_back({string(name), string(desc)});
    std::map<string, string> catalog;
    for (auto &dir : roots(cfg, type)) {
        std::error_code ec;
        for (auto &entry : fs::directory_iterator(dir, ec)) {
            auto p = entry.path();
            auto name = p.filename().string();
            if (type == '/') {
                if (!name.ends_with(".md")) continue;
                name.resize(name.size() - 3);
                if (builtin(name)) continue;
            } else {
                if (entry.is_symlink(ec)) continue;
                p /= "SKILL.md";
            }
            if (valid(name) && fs::is_regular_file(fs::symlink_status(p, ec)))
                catalog.try_emplace(name, type == '/' ? "prompt" : "skill");
        }
    }
    for (auto &[name, desc] : catalog) entries.push_back({name, desc});
    return entries;
}

// Substitution scans the template once. Field values can contain arbitrary
// braces or command prefixes without being reparsed as fields or commands.
string Form::expand() {
    string out;
    size_t from = 0;
    for (size_t i = 0; (i = body.find("{{", i)) != body.npos;) {
        size_t start = i;
        i += 2;
        auto a = body.find_first_not_of(" \t", i);
        if (a == body.npos) break;
        auto b = body.find_first_not_of(letters, a);
        if (b == body.npos) break;
        auto end = body.find_first_not_of(" \t", b);
        if (end == body.npos || body.compare(end, 2, "}}") ||
            !valid(string_view(body).substr(a, b - a)))
            continue;
        auto name = body.substr(a, b - a);
        auto it =
            std::find_if(fields.begin(), fields.end(), [&](auto &f) { return f.name == name; });
        if (it == fields.end()) {
            if (fields.size() == 16) throw Error("a prompt can have up to 16 fields");
            fields.push_back({name, {}});
            it = fields.end() - 1;
        }
        out.append(body, from, start - from);
        out += it->detail;
        if (out.size() > max_text) throw Error("expanded prompt exceeds 64 KiB");
        from = i = end + 2;
    }
    out.append(body, from);
    if (out.size() > max_text) throw Error("expanded prompt exceeds 64 KiB");
    return out;
}

static string recalled(const Config &cfg, const string &id) {
    Session chat(cfg, id);
    const Message *pending = nullptr, *user = nullptr, *answer = nullptr;
    for (size_t i = 0; i < chat.messages.size(); ++i) {
        auto &m = chat.messages[i];
        if (m.role == "user") pending = chat.view.active(i) ? &m : nullptr;
        if (pending && m.role == "assistant" && m.calls.empty() && !m.content.empty() &&
            chat.view.active(i)) {
            user = pending;
            answer = &m;
            pending = nullptr;
        }
    }
    if (!answer) throw Error("no completed exchange to quote");
    string out = "Quoted context from chat " + id;
    auto add = [&](string role, const Message &m) {
        out += "\n> " + role + " · ";
        auto n = m.visible_bytes ? m.visible_bytes : m.content.size();
        auto text = prefix(m.content, std::min(n, size_t(4096)));
        for (unsigned char c : text) {
            if (c == '$') out += '\\';
            if (c == '\n') out += "\n> ";
            else out += c < 32 || c == 127 ? ' ' : char(c);
        }
        if (text.size() < n) out += "…";
    };
    add("User", *user);
    add("Assistant", *answer);
    return out + "\n\n";
}

static constexpr auto listing = R"(git ls-files -z --cached --others --exclude-standard -- . ||
exec find . -type d \( -name .git -o -name .tny -o -name node_modules -o -name build \
-o -name dist -o -name target -o -name vendor -o -name .cache -o -name __pycache__ \
-o -name .venv \) -prune -o -type f -print0)";

static int rank(string_view path, const string &filter) {
    size_t n = filter.size();
    if (!n) return 1;
    if (n > path.size()) return -1;
    // Reject impossible fuzzy hits with at most two memchr calls.
    auto fold = [](unsigned char c) { return c >= 'A' && c <= 'Z' ? c + 32 : c; };
    int first = fold(filter.front());
    if (path.find(char(first)) == path.npos &&
        (first < 'a' || first > 'z' || path.find(char(first - 32)) == path.npos))
        return -1;
    auto base = path.substr(path.rfind('/') + 1);
    auto begins = [&](string_view p) {
        return p.size() >= n && !strncasecmp(p.data(), filter.data(), n);
    };
    if (begins(base)) return n == base.size() ? 0 : 1;
    if (begins(path)) return n == path.size() ? 0 : 1;
    size_t next = 0;
    for (size_t i = 0; i < path.size(); ++i) {
        int c = fold(path[i]);
        if (c == first && begins(path.substr(i))) return i >= path.size() - base.size() ? 2 : 3;
        if (next < n && c == fold(filter[next])) ++next;
    }
    return next == n ? 4 : -1;
}

void Composer::files() {
    if (file_state == IDX_READY && Clock::now() - started > std::chrono::seconds(30)) {
        scan.reset();
        index_step(&file_state, IDX_RESET);
    }
    if (index_step(&file_state, IDX_OPEN) == IDX_LAUNCH) {
        started = Clock::now();
        scan.emplace(cfg, listing, 15, 8 << 20, true);
    }
    if (file_state != IDX_READY) return;
    using Hit = std::tuple<int, size_t, string_view>;
    vector<Hit> best;
    best.reserve(41);
    auto paths = scan->output();
    for (size_t end; (end = paths.find('\0')) != paths.npos;) {
        auto p = paths.substr(0, end);
        paths.remove_prefix(end + 1);
        if (p.starts_with("./")) p.remove_prefix(2);
        if (p.empty() || p.size() > 4096) continue;
        int score = rank(p, query);
        Hit hit{score, p.size(), p};
        if (score < 0 || (best.size() == 40 && hit >= best.back()) || !clean(p, true)) continue;
        best.insert(std::lower_bound(best.begin(), best.end(), hit), hit);
        if (best.size() > 40) best.pop_back();
    }
    for (auto &hit : best) matches.push_back({string(std::get<2>(hit)), {}});
}

void Composer::models() {
    if (model_state == IDX_FAILED) {
        notice = model_error;
        return;
    }
    if (index_step(&model_state, IDX_OPEN) != IDX_LAUNCH) return;
    try {
        auto token = ChatGPT(cfg).credentials();
        request = request_models(cfg, token ? token() : cfg.key);
    } catch (const Error &e) {
        index_step(&model_state, IDX_ERROR);
        notice = model_error = e.what();
    }
}

bool Composer::collect() {
    bool redraw = false;
    if (loading()) {
        collect_files();
        redraw = !loading();
    }
    if (!request) return redraw;
    try {
        auto body = request(STDIN_FILENO, loading() ? scan->child.fd : -1);
        if (!body) return redraw;
        request = {};
        catalog['M'] = options.parse(cfg, *body);
        catalog.erase('E');
    } catch (const Error &e) {
        request = {};
        index_step(&model_state, IDX_ERROR);
        notice = model_error = string("models unavailable · ") + e.what() + " · type an ID";
        return true;
    }
    auto action = index_step(&model_state, IDX_DONE);
    notice.clear();
    dirty = true;
    refresh();
    if (action == IDX_INSERT) accept();
    return true;
}

void Composer::collect_files() {
    auto &child = scan->child;
    advance(&child, 0);
    if (child.pid > 0) return;
    bool partial = child.problem && child.size == child.limit;
    bool failed = child.status && !partial;
    auto action = index_step(&file_state, failed ? IDX_ERROR : IDX_DONE);
    if (failed) {
        scan.reset();
        if (kind == '@') notice = "file search failed";
        return;
    }
    if (kind == '@') {
        notice.clear();
        dirty = true;
        refresh();
        if (action == IDX_INSERT) accept();
        else if (partial) notice = "partial index · 8 MiB limit";
    }
}
void Composer::changed() {
    index_step(&file_state, IDX_EDIT);
    index_step(&model_state, IDX_EDIT);
    hidden = false;
    dirty = true;
    selected = 0;
    notice.clear();
}
void Composer::dismiss(bool clear) {
    changed();
    if (form) {
        draft = {std::move(form->original)};
        form.reset();
    } else if (clear) draft = {};
    hidden = true;
    cursor = draft.text.size();
}
void Composer::refresh() {
    if (!dirty) return;
    dirty = false;
    kind = 0;
    matches.clear();
    auto &s = draft.text;
    if (!hidden && !form && !draft.literal && s.starts_with('/')) {
        start = s.find(' ');
        if (start < cursor) kind = picker(string_view(s).substr(0, start));
    }
    if (kind != 'M' && model_state != IDX_EMPTY) {
        request = {};
        catalog.erase('M');
        index_step(&model_state, IDX_RESET);
    }
    if (!cursor || hidden) return;
    if (!kind) start = s.find_last_of(" \t\n", cursor - 1) + 1;
    if (start == cursor) return;
    if (s[start] == '@' || s[start] == '$') {
        if (!draft.literal && !form && s.starts_with('!')) return;
        kind = s[start];
    } else if (!start && s[0] == '/' && !form && !draft.literal) kind = '/';
    if (!kind) return;
    query = s.substr(start + 1, cursor - start - 1);
    if (kind == '@') {
        files();
        return;
    }
    if (kind == 'M') {
        models();
        if (model_state != IDX_READY) return;
    } else if (!catalog.contains(kind)) catalog[kind] = choices(kind);
    for (auto &c : catalog.at(kind)) {
        if (rank(c.name, query) < 0 &&
            ((kind != 'R' && kind != 'S' && kind != 'M') || rank(c.detail, query) < 0))
            continue;
        matches.push_back(c);
    }
    if (!query.empty())
        std::stable_sort(matches.begin(), matches.end(), [&](auto &a, auto &b) {
            auto score = [&](auto &m) {
                int n = rank(m.name, query);
                return n < 0 ? 5 : n;
            };
            return score(a) < score(b);
        });
    if (kind == '$')
        for (size_t i = 0; i < std::min(size_t(8), matches.size()); ++i) {
            auto body = load(cfg, '$', matches[i].name);
            if (!body.starts_with("---")) continue;
            auto at = body.find("\ndescription:");
            if (at == body.npos || at > body.find("\n---")) continue;
            at += 13;
            at = body.find_first_not_of(" \t", at);
            if (at != body.npos)
                matches[i].detail = body.substr(at, body.find_first_of("\r\n", at) - at);
        }
}

void Composer::review(string text) {
    form.reset();
    draft = {std::move(text), true};
    cursor = draft.text.size();
    changed();
    hidden = true;
}
void Composer::choose_prompt(const string &name) {
    Form next{draft.text, load(cfg, '/', name), {}};
    auto text = next.expand();
    if (next.fields.empty()) review(std::move(text));
    else {
        form = std::move(next);
        draft = {};
        cursor = 0;
        changed();
    }
}

void Composer::accept() {
    refresh();
    if (kind == 'M' && request) {
        index_step(&model_state, IDX_ACCEPT);
        notice = "loading models · Tab queued";
        return;
    }
    if (kind == '@' && (file_state == IDX_LOADING || file_state == IDX_PENDING)) {
        index_step(&file_state, IDX_ACCEPT);
        notice = "searching · Tab queued";
        return;
    }
    if (matches.empty()) return;
    string name = matches[selected].name;
    bool submenu = false;
    if (kind == 'R') return review(recalled(cfg, name));
    if (kind == 'M' || kind == 'E' || kind == 'S') {
        name = draft.text.substr(0, start + 1) + name;
        cursor = draft.text.size();
    } else if (kind == '/') {
        if (!builtin(name)) return choose_prompt(name);
        name = "/" + name;
        submenu = picker(name);
        if (submenu || name == "/remote" || name == "/rename") name += ' ';
    } else {
        if (kind == '$') name = "$" + name;
        else if (name.find_first_of(" \"\\$!") != name.npos) name = quote(name);
        name += ' ';
    }
    if (kind != '@' && kind != '$') start = 0;
    if (draft.text.size() - (cursor - start) + name.size() > max_text)
        throw Error("draft exceeds 64 KiB");
    draft.text.replace(start, cursor - start, name);
    cursor = start + name.size();
    changed();
    hidden = !submenu;
}
bool Composer::enter() {
    auto &s = draft.text;
    refresh();
    if (file_state == IDX_PENDING || model_state == IDX_PENDING) return false;
    if (form) {
        auto end = s.find_last_not_of(" \r\t\n");
        if (end == s.npos) throw Error("enter text for this field");
        form->fields[form->current].detail = s.substr(0, end + 1);
        if (form->current + 1 == form->fields.size()) review(form->expand());
        else {
            ++form->current;
            draft = {};
            cursor = 0;
            changed();
        }
        return false;
    }
    if (draft.literal || !s.starts_with('/')) return true;
    // Dispatch the highlighted command. Tab fills it for review instead.
    if (kind == '/' && cursor == s.size() && !matches.empty()) {
        if (!builtin(matches[selected].name)) {
            choose_prompt(matches[selected].name);
            return draft.literal; // A prompt with fields still needs input.
        }
        s = "/" + matches[selected].name;
        cursor = s.size();
    }
    if (picker(s) || s == "/rename") {
        s += ' ';
        cursor = s.size();
        changed();
        return false;
    }
    if (kind == 'M' || kind == 'E') {
        if (!matches.empty()) accept();
        else if (query.empty()) return false;
        return true;
    }
    if (kind == 'S' || kind == 'R') {
        if (matches.empty()) throw Error("no matching saved chat");
        accept();
        return kind == 'S';
    }
    auto name = s.substr(1);
    if (valid(name) && !builtin(name)) {
        choose_prompt(name);
        return false;
    }
    return true;
}
} // namespace tny
