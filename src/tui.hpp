#pragma once
#include "tny.hpp"
#include <iostream>
#include <sys/ioctl.h>
#include <unistd.h>

namespace tny {
// Keep ordinary terminal line editing and use a scrolling region for streamed output.
inline string display(string_view text, bool multiline = true) {
    string safe(text);
    for (char &c : safe)
        if (((unsigned char)c < 32 && !(multiline && (c == '\n' || c == '\t'))) || c == 127)
            c = '?';
    return safe;
}

class Screen {
    bool active;

  public:
    explicit Screen(bool enable) : active(enable && isatty(STDOUT_FILENO)) {
        if (active) std::cout << "\033[?1049h\033[2J\033[4;1H";
    }
    ~Screen() {
        if (active) std::cout << "\033[r\033[0m\033[?1049l" << std::flush;
    }
    void prompt(const Config &cfg, const string &auth, const string &session) const {
        if (active) {
            winsize ws{};
            ioctl(STDOUT_FILENO, TIOCGWINSZ, &ws);
            auto width = ws.ws_col ? ws.ws_col - 1 : 79;
            if (!ws.ws_row || ws.ws_row >= 6) {
                auto row = [width](const string &s) { return prefix(display(s, false), width); };
                std::cout << "\0337\033[4;" << (ws.ws_row ? ws.ws_row : 24) << "r\033[H"
                          << "\033[2K\033[1;36m"
                          << row(" tny  |  " + cfg.model + "  |  " + auth +
                                 (cfg.confirm ? "  |  ask" : "  |  full access"))
                          << "\033[0m"
                          << "\033[2;1H\033[2K"
                          << row(" " +
                                 (!cfg.save         ? "ephemeral"
                                  : session.empty() ? string("new session")
                                                    : session) +
                                 "  |  " + cfg.cwd.string())
                          << "\033[3;1H\033[2K\033[2m"
                          << row(" /help   /login   /sessions   /resume ID   /new   /quit")
                          << "\033[0m\0338";
            } else std::cout << "\033[r";
        }
        std::cout << (active ? "\033[1;36m> \033[0m" : "> ") << std::flush;
    }
};
} // namespace tny
