#include "composer.hpp"
#include <algorithm>
#include <clocale>
#include <csignal>
#include <cwchar>
#include <iostream>
#include <poll.h>
#include <sys/ioctl.h>
#include <termios.h>
#include <unistd.h>

namespace tny {
using std::cout;
static volatile sig_atomic_t resized;

string display(string_view text, bool multiline) {
    string safe(text);
    for (char &c : safe)
        if (((unsigned char)c < 32 && !(multiline && (c == '\n' || c == '\t'))) || c == 127)
            c = '?';
    return safe;
}

Screen::Screen(bool enable) : active(enable && isatty(STDOUT_FILENO)) {
    if (!active) return;
    setlocale(LC_CTYPE, "");
    struct sigaction action{};
    sigemptyset(&action.sa_mask);
    action.sa_handler = [](int) { resized = 1; };
    sigaction(SIGWINCH, &action, nullptr);
}

// Login, approval and child processes always see the original terminal mode.
struct Editing {
    termios saved{};
    Editing() {
        if (tcgetattr(0, &saved)) throw Error("cannot read terminal mode");
        auto mode = saved;
        mode.c_lflag &= ~(ICANON | ECHO | ISIG | IEXTEN);
        mode.c_iflag &= ~(IXON | ICRNL);
        mode.c_cc[VMIN] = 1;
        mode.c_cc[VTIME] = 0;
        if (tcsetattr(0, TCSANOW, &mode)) throw Error("cannot enter editing mode");
        cout << "\033[?2004h";
    }
    ~Editing() {
        while (tcsetattr(0, TCSANOW, &saved) < 0 && errno == EINTR) {}
        cout << "\033[?2004l\033[0m\033[?7h\033[?25h" << std::flush;
    }
};

static size_t move(string_view s, size_t at, int dir) {
    do {
        if (dir < 0 && at) --at;
        else if (dir > 0 && at < s.size()) ++at;
        else break;
    } while (at < s.size() && (s[at] & 0xc0) == 0x80);
    return at;
}
static int cells(string_view unit) {
    if (unit.size() <= 1) return 1;
    wchar_t wc;
    std::mbstate_t state{};
    if (std::mbrtowc(&wc, unit.data(), unit.size(), &state) != unit.size()) return 1;
    return std::max(0, wcwidth(wc));
}
static string fit(string_view s, int width) {
    size_t i = 0;
    while (i < s.size()) {
        auto end = move(s, i, 1);
        width -= cells(s.substr(i, end - i));
        if (width < 0) break;
        i = end;
    }
    return display(s.substr(0, i), false);
}
static string up(int n) { return n > 0 ? "\033[" + to_string(n) + "A" : ""; }

// Only the editor is transient. Output above it belongs to the terminal's
// primary screen, including the shell's existing scrollback.
struct Panel {
    int row = -1;
    string head, workspace, hint;
    const char *accent = getenv("NO_COLOR") ? "\033[1m" : "\033[1;36m";
    const char *chosen = getenv("NO_COLOR") ? "\033[7m" : "\033[30;46m";
    Panel(const Config &cfg, const string &auth, const string &session, bool output) {
        head = " tny  |  " + cfg.model + (cfg.effort.empty() ? "" : " · " + cfg.effort) + "  |  " +
               auth + (cfg.confirm ? "  |  ask" : "  |  full access");
        string id = !cfg.save ? "ephemeral" : session.empty() ? "new session" : session;
        workspace =
            cfg.remote ? " remote " + cfg.remote.target() + "  |  " + cfg.remote.path + "  |  " + id
                       : " " + id + "  |  " + cfg.cwd.string();
        hint = output ? "shell output attached  ·  /clear to discard"
                      : "@ files   $ skills   / commands   ! shell   ·   /help";
    }

    string erase() {
        if (row < 0) return {};
        // ED at (1,1) sends the entire frame to tmux's history. Erase
        // the first line separately and start ED one cell to the right.
        string clear = "\r" + up(row) + "\033[2K\033[C\033[J\r";
        row = -1;
        return clear;
    }
    ~Panel() { cout << erase(); }

    void submit(const Draft &draft) {
        cout << erase() << accent << "> \033[0m" << display(draft.text) << "\n";
    }
    void draw(const Composer &c) {
        winsize size{};
        ioctl(1, TIOCGWINSZ, &size);
        int h = size.ws_row ? size.ws_row : 24, w = size.ws_col ? size.ws_col : 80;
        // Leave space for terminal reflow on resize. Keep the remote
        // destination visible even when a menu replaces the normal footer.
        int meta = h >= 7 && !c.kind ? 2 : h >= 5 && (!c.kind || c.cfg.remote) ? 1 : 0;
        int width = std::max(1, w - 5);
        string frame = "\033[?25l" + erase() + "\033[?7l";
        vector<string> lines(1);
        int column = 0, cx = 0, cy = 0;
        auto s = string_view(c.draft.text);
        for (size_t i = 0;;) {
            auto next = move(s, i, 1);
            auto unit = s.substr(i, next - i);
            int n = cells(unit);
            if (column + n > width && unit != "\n") {
                lines.emplace_back();
                column = 0;
            }
            if (i == c.cursor) {
                cx = column;
                cy = int(lines.size()) - 1;
            }
            if (i == s.size()) break;
            if (unit == "\n") {
                lines.emplace_back();
                column = 0;
            } else {
                lines.back() += unit == "\t" ? " " : unit;
                column += n;
            }
            i = next;
        }
        int count = std::clamp(int(lines.size()), 1, std::clamp(h / 3, 1, 6));
        int first = std::max(0, cy - count + 1);
        int menu = std::min({int(c.matches.size()), std::clamp((h - 3) / 3, 1, 6),
                             std::max(0, h - meta - count - 1)});
        for (int i = 0; i < count; ++i) {
            if (i) frame += "\r\n";
            frame += accent;
            frame += first + i ? "  " : "> ";
            frame += "\033[0m" + display(lines[first + i], false);
        }
        int offset = std::max(0, int(c.selected) - menu + 1);
        for (int i = 0; i < menu; ++i) {
            auto &m = c.matches[offset + i];
            string mark = (c.kind == '/' || c.kind == '$') ? string(1, c.kind) : "";
            bool current = offset + i == int(c.selected);
            string item = (current ? " › " : "   ") + mark + m.name;
            // Keep the model list compact on reflow. Show the full label
            // for the highlighted model and the one already in use.
            if (!m.detail.empty() && (c.kind != 'M' || current || m.name == c.cfg.model))
                item += "  ·  " + m.detail;
            frame += "\r\n";
            frame += (current ? chosen : "\033[2m") + fit(item, w - 1) + "\033[0m";
        }
        string status = hint;
        if (c.draft.literal) status = "review  ·  enter send   ctrl-c discard";
        if (c.form)
            status =
                c.form->fields[c.form->current].name + "  " + to_string(c.form->current + 1) + "/" +
                to_string(c.form->fields.size()) +
                (c.form->current + 1 == c.form->fields.size() ? "  ·  enter review   esc cancel"
                                                              : "  ·  enter next   esc cancel");
        if (c.kind) {
            if (!c.matches.empty()) {
                status = to_string(c.selected + 1) + "/" + to_string(c.matches.size());
                if (c.kind == '/' || c.kind == 'S')
                    status += " · ↑↓  enter run  tab fill  esc close";
                else if (c.kind == 'M' || c.kind == 'E')
                    status += " · ↑↓  enter apply  tab fill  esc close";
                else status += "  ·  ↑↓ move   tab select   esc close";
            } else if (c.kind == 'M')
                status = c.request ? "loading models…" : "no matches · enter to use this ID";
            else status = c.kind == '@' && c.loading() ? "searching…" : "no matches";
        }
        if (!c.notice.empty()) status = c.notice;
        if (h > 1) frame += "\r\n\033[2m" + fit(" " + status, w - 1) + "\033[0m";
        if (meta) {
            auto &title = meta == 1 && c.cfg.remote ? workspace : head;
            frame += "\r\n" + string(accent) + fit(title, w - 1) + "\033[0m";
            if (w > int(title.size()) + 14)
                frame += "\033[" + to_string(w - 9) + "G\033[2mv" TNY_VERSION "\033[0m";
            if (meta == 2) frame += "\r\n\033[2m" + fit(workspace, w - 1) + "\033[0m";
        }
        row = cy - first;
        int last = meta + menu + count - 1 + (h > 1);
        frame += "\r" + up(last - row) + "\033[" + to_string(std::min(w, 3 + cx)) + "G";
        cout << frame << "\033[?7h\033[?25h" << std::flush;
    }
};
static bool ready(int ms) {
    pollfd p{0, POLLIN, 0};
    return poll(&p, 1, ms) > 0;
}
static int byte() {
    unsigned char c;
    return read(0, &c, 1) == 1 ? c : -1;
}

static string escape() {
    string seq;
    while (seq.size() < 24 && ready(35)) {
        int c = byte();
        if (c < 0) break;
        seq += char(c);
        if (seq == "[" || seq == "O") continue;
        if (c < 32 || c >= 64) break;
    }
    return seq;
}
static string paste() {
    string out;
    bool over = false;
    while (!out.ends_with("\033[201~")) {
        int k = byte();
        if (k < 0) throw Error("incomplete paste");
        out += k == '\r' ? '\n' : char(k);
        if (out.size() > 65536 + 6) {
            over = true;
            out.erase(0, 32768);
        }
    }
    if (over) throw Error("paste exceeds 64 KiB");
    out.resize(out.size() - 6);
    return display(out);
}

std::optional<Draft> Screen::prompt(const Config &cfg, const string &auth, const string &session,
                                    bool has_output, const IO &io) {
    if (!active) {
        if (cfg.remote) cout << display(cfg.workspace(), false) << " ";
        cout << "> " << std::flush;
        Draft line;
        if (!std::getline(std::cin, line.text)) return {};
        return line;
    }
    Editing mode;
    Panel panel(cfg, auth, session, has_output);
    Composer c(cfg, session, options);
    size_t index = history.size();
    Draft original;
    auto &s = c.draft.text;
    auto &pos = c.cursor;
    bool redraw = true;
    for (;;) {
        if (io.cancelled()) return {};
        if (redraw || resized) {
            resized = 0;
            c.refresh();
            panel.draw(c);
            redraw = false;
        }
        int fd = c.loading() ? c.scan->child.fd : -1;
        pollfd fds[] = {{0, POLLIN, 0}, {fd, POLLIN, 0}};
        int rc = poll(fds, 2, c.request ? 0 : c.loading() ? (fd < 0 ? 2 : 100) : -1);
        if (rc < 0) {
            if (errno != EINTR) throw Error("terminal input failed");
            redraw = true;
            continue;
        }
        try {
            if ((c.request || c.loading()) && !fds[0].revents) redraw = c.collect();
            if (!fds[0].revents) continue;
            int key = byte();
            if (key < 0 || (key == 4 && s.empty() && !c.form)) return {};
            string seq = key == 27 ? escape() : "";
            if (key == '\r' || key == '\n') {
                if (c.enter()) {
                    if (!s.empty()) {
                        panel.submit(c.draft);
                        if (history.size() >= 64) history.erase(history.begin());
                        history.push_back(c.draft);
                    }
                    return c.draft;
                }
            } else if (key == 3 || (key == 27 && seq.empty())) c.dismiss(key == 3);
            else if (key == '\t') c.accept();
            else if (seq == "[A" || seq == "[B" || key == 16 || key == 14) {
                bool up = seq == "[A" || key == 16;
                c.refresh();
                if (!c.matches.empty()) {
                    size_t n = c.matches.size();
                    c.selected = (c.selected + (up ? n - 1 : 1)) % n;
                } else if (!c.form && !c.request && (up ? index > 0 : index < history.size())) {
                    if (index == history.size()) original = c.draft;
                    if (up) --index;
                    else ++index;
                    c.draft = index == history.size() ? original : history[index];
                    pos = s.size();
                    c.changed();
                }
            } else {
                c.changed();
                if (key == 1 || seq == "[H" || seq == "OH" || seq == "[1~") pos = 0;
                else if (key == 5 || seq == "[F" || seq == "OF" || seq == "[4~") pos = s.size();
                else if (key == 2 || seq == "[D") pos = move(s, pos, -1);
                else if (key == 6 || seq == "[C") pos = move(s, pos, 1);
                else if (key == 4 || seq == "[3~") s.erase(pos, move(s, pos, 1) - pos);
                else if (key == 11) s.erase(pos);
                else if (key == 8 || key == 127 || key == 21 || key == 23) {
                    auto old = pos;
                    if (key == 21) pos = 0;
                    else if (key == 23) {
                        while (pos && isspace((unsigned char)s[pos - 1])) --pos;
                        while (pos && !isspace((unsigned char)s[pos - 1])) --pos;
                    } else pos = move(s, pos, -1);
                    s.erase(pos, old - pos);
                    if (s.empty()) c.draft.literal = false;
                } else {
                    string text;
                    if (seq == "[200~") {
                        text = paste();
                        c.draft.literal = true;
                    } else if (seq == "\r" || seq == "\n") text = "\n";
                    else if (key >= 32) {
                        text = char(key);
                        size_t n = key < 128 ? 1 : key < 224 ? 2 : key < 240 ? 3 : 4;
                        while (text.size() < n && ready(35)) text += char(byte());
                    }
                    if (text_prefix(text.data(), text.size()) != text.size())
                        throw Error("expected UTF-8 text");
                    if (s.size() + text.size() > 65536) throw Error("draft exceeds 64 KiB");
                    s.insert(pos, text);
                    pos += text.size();
                }
            }
            redraw = !ready(0);
        } catch (const Error &e) {
            c.notice = e.what();
            redraw = true;
        }
    }
}
} // namespace tny
