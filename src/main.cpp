#include "signin.hpp"
#include "tui.hpp"
#include "workspace.hpp"
#include <csignal>
#include <iostream>
#include <sys/ioctl.h>
#include <sys/stat.h>
#include <sys/wait.h>
#include <termios.h>
#include <unistd.h>

using namespace tny;
using std::cerr;
using std::cout;
static void print_help() {
    cout << R"(tny — an agent with one terminal (full host access)

  tny [options]                      interactive terminal UI (/help)
  tny login [NAME] [--no-browser]    Continue with ChatGPT (name a saved workspace to reconnect)
  tny login --new                    Choose a new account or workspace without prompting
  tny login --device [NAME|--new]    Open on another device and paste the callback URL
  tny status                         show active credentials
  tny logout [--forget]              sign out of ChatGPT
  tny ask [options] [PROMPT]         read stdin if omitted
  tny sessions                       list saved IDs, newest first
  tny session ID                     print the saved transcript
  tny memory list|get KEY|set KEY VALUE

  --cwd DIR                      local project and prompt directory
  --remote [USER@]HOST[:PORT]    run workspace commands over SSH (keys or agent)
  --remote-cwd DIR               remote working directory (default login home)
  --model NAME                   OpenAI defaults to )"
         << default_openai_model << R"(
  --provider NAME                openai (default), openrouter or named profile
  --base-url URL                 API root including /v1
  --wire-api responses|chat      API protocol
  --context-window N             agent context budget in tokens (default 258000)
  --effort LEVEL                 reasoning effort
  --system-prompt TEXT           append to instructions
  --max-steps N                  provider request limit (0 unlimited)
  --permission-mode yolo|ask     execute directly or prompt for each call
  --resume ID|last               continue a saved session
  --ephemeral, --no-save         no session, results or memory writes
  --json                         emit one result with output, usage and calls

  tny --model gpt-6.2-sol ask --json 'Run the tests and summarize'
  tny --provider openrouter --wire-api responses ask 'Check the diff'
  tny --remote dev@builder --remote-cwd '~/project' ask 'Run the tests'
  echo 'Check the diff' | tny ask --resume last
)";
}

static string env(const string &key, string fallback = {}) {
    auto s = getenv(key.c_str());
    return s && *s ? s : fallback;
}
static volatile sig_atomic_t stopped, runner;
static void interrupt(int sig) {
    stopped = sig;
    if (runner > 0) kill(runner, sig);
}
static IO terminal_io() {
    IO io;
    io.cancelled = [] { return stopped != 0; };
    return io;
}

static void configure(Config &cfg, string wire, std::optional<size_t> window) {
    auto name = cfg.provider;
    if (name.empty() ||
        name.find_first_not_of(
            "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_-") != string::npos)
        throw Error("invalid provider");
    string stem = name;
    for (char &c : stem) c = c == '-' ? '_' : char(toupper((unsigned char)c));
    auto path = cfg.state / "settings.json";
    Doc settings(fs::exists(path) ? read_file(path) : "{}");
    auto profile = settings[name.c_str()];
    bool openai = name == "openai", router = name == "openrouter";
    string base = openai ? openai_base : "";
    string model = openai ? default_openai_model : "default";
    if (router) {
        base = "https://openrouter.ai/api/v1";
        model = string("openai/") + default_openai_model;
    }
    auto key_var = profile["api_key_env"].str(stem + "_API_KEY");
    cfg.key = env(key_var);
    if (!openai && cfg.key.empty()) throw Error("set " + key_var);
    if (cfg.base.empty()) cfg.base = env(stem + "_BASE_URL", profile["base_url"].str(base));
    if (cfg.base.empty()) throw Error("set " + stem + "_BASE_URL");
    while (cfg.base.ends_with('/')) cfg.base.pop_back();
    if (!cfg.base.starts_with("https://") && !cfg.base.starts_with("http://"))
        throw Error("expected an HTTP API URL");
    if (cfg.model.empty())
        cfg.model =
            env(stem + "_MODEL", env(stem + "_DEFAULT_MODEL", profile["default_model"].str(model)));
    if (wire.empty()) wire = profile["wire_api"].str(openai || router ? "responses" : "chat");
    if (wire != "chat" && wire != "responses") throw Error("expected responses or chat");
    cfg.chat = wire == "chat";
    auto limit = env(stem + "_CONTEXT_WINDOW");
    if (window) cfg.window = *window;
    else if (!limit.empty()) cfg.window = number(limit);
    else cfg.window = profile["context_window"].integer(cfg.window);
    if (!cfg.window) throw Error("context window must be positive");
    unsetenv(key_var.c_str());
    unsetenv("OPENAI_API_KEY");
    unsetenv("OPENROUTER_API_KEY");
}

static IO cli_io(const Config &cfg) {
    IO io = terminal_io();
    io.access_token = ChatGPT(cfg).credentials();
    io.allow = [&cfg](const Call &, const string &cmd) {
        if (!isatty(STDIN_FILENO)) return false;
        if (cfg.remote) cerr << "\n" << display(cfg.workspace(), false);
        cerr << "\n$ " << display(cmd) << "\nAllow? [y/N] " << std::flush;
        string reply;
        return std::getline(std::cin, reply) && (reply == "y" || reply == "yes");
    };
    return io;
}

static int run(Session &s, const string &prompt, bool json, bool interactive, IO io,
               const string &output) {
    // Replace the waiting line with the first reply or tool, even on errors.
    struct Waiting {
        bool shown = false;
        void clear() {
            if (shown) cout << "\r\033[2K";
            shown = false;
        }
        ~Waiting() { clear(); }
    } waiting;
    if (interactive && !json) {
        if (isatty(STDOUT_FILENO) && env("TERM") != "dumb") {
            waiting.shown = true;
            cout << "\033[?7l\033[2m working  ·  ctrl-c interrupt\033[0m\033[?7h\r" << std::flush;
        }
        io.text = [&](string_view t) {
            waiting.clear();
            cout << display(t) << std::flush;
        };
        io.command = [&](string_view cmd) {
            waiting.clear();
            if (!s.cfg.confirm)
                cout << "\n$ " << display(prefix(cmd, 240)) << (cmd.size() > 240 ? "..." : "")
                     << "\n"
                     << std::flush;
        };
    } else if (!json) io.text = [](string_view t) { cout << t << std::flush; };
    auto result = turn(s, prompt, io, skills(s.cfg, prompt) + output);
    waiting.clear();
    if (json) cout << result.json(s) << "\n";
    else {
        cout << "\n";
        if (result.status) cerr << "tny: " << display(result.error) << "\n";
        // Keep stdout pipeable for `tny ask` and leave the footer in TUI scrollback.
        int fd = interactive ? STDOUT_FILENO : STDERR_FILENO;
        winsize size{};
        bool term = isatty(fd) && env("TERM") != "dumb";
        if (term) ioctl(fd, TIOCGWINSZ, &size);
        bool dim = term && !getenv("NO_COLOR");
        (interactive ? cout : cerr) << (dim ? "\033[2m" : "") << result.usage.summary(size.ws_col)
                                    << (dim ? "\033[0m\n" : "\n");
    }
    return result.status;
}

// Fork from a single-threaded CLI before opening any network connection. The
// child owns the lock and writes its last checkpoint even if stdout disappears.
static int submit(const Config &cfg, string &resume, const string &prompt, bool json,
                  bool interactive = false, const string &output = {}) {
    stopped = 0;
    auto io = cli_io(cfg);
    Session session(cfg, resume);
    if (cfg.save) resume = session.id;
    if (!cfg.save || env("TNY_ISOLATE") == "0")
        return run(session, prompt, json, interactive, std::move(io), output);
    cout.flush();
    cerr.flush();
    pid_t child = fork();
    if (child < 0) throw Error("fork failed");
    if (!child) {
        signal(SIGHUP, SIG_IGN);
        if (setsid() < 0) _exit(125);
        try {
            int code = run(session, prompt, json, interactive, std::move(io), output);
            cout.flush();
            _exit(code);
        } catch (const std::exception &e) {
            cerr << "tny: " << e.what() << "\n";
            _exit(1);
        }
    }
    runner = child;
    if (stopped) kill(child, SIGINT);
    int status;
    while (waitpid(child, &status, 0) < 0)
        if (errno != EINTR) throw Error("wait failed");
    runner = 0;
    return WIFEXITED(status) ? WEXITSTATUS(status) : 128 + WTERMSIG(status);
}

static int cli(int argc, char **argv) {
    umask(0077);
    signal(SIGPIPE, SIG_IGN);
    struct sigaction action{};
    sigemptyset(&action.sa_mask);
    action.sa_handler = interrupt;
    sigaction(SIGINT, &action, nullptr);
    sigaction(SIGTERM, &action, nullptr);
    Config cfg;
    string resume, wire, mode;
    std::optional<string> remote, directory;
    std::optional<size_t> window;
    bool json = false, forget = false;
    auto login_mode = LoginMode::browser;
    vector<string> args;
    for (int i = 1; i < argc; ++i) {
        string a = argv[i];
        auto val = [&]() -> string {
            if (++i >= argc) throw Error("missing value for " + a);
            return argv[i];
        };
        if (a == "--help" || a == "-h" || (mode.empty() && a == "help")) {
            print_help();
            return 0;
        }
        if (a == "--version" || (mode.empty() && a == "version")) {
            cout << "tny " TNY_VERSION "\n";
            return 0;
        }
        if (a == "--") {
            while (++i < argc) args.emplace_back(argv[i]);
            break;
        }
        if (a == "--model" || a == "-m") cfg.model = val();
        else if (a == "--provider") cfg.provider = val();
        else if (a == "--base-url") cfg.base = val();
        else if (a == "--wire-api") wire = val();
        else if (a == "--context-window") window = number(val());
        else if (a == "--system-prompt") cfg.extra = val();
        else if (a == "--effort") cfg.effort = val();
        else if (a == "--max-steps") cfg.steps = number(val());
        else if (a == "--cwd") cfg.cwd = val();
        else if (a == "--remote" || a.starts_with("--remote=") || a == "--ssh") {
            if (remote) throw Error("expected one SSH target");
            remote = a.starts_with("--remote=") ? a.substr(9) : val();
        } else if (a == "--remote-cwd" || a.starts_with("--remote-cwd=") || a == "--ssh-cwd") {
            if (directory) throw Error("expected one remote directory");
            directory = a.starts_with("--remote-cwd=") ? a.substr(13) : val();
        } else if (a == "--resume") resume = val();
        else if (a == "--no-save" || a == "--ephemeral") cfg.save = false;
        else if (a == "--no-browser" && mode == "login") login_mode = LoginMode::no_browser;
        else if (a == "--device" && mode == "login") login_mode = LoginMode::device;
        else if (a == "--new" && mode == "login") args.push_back(a);
        else if (a == "--forget" && mode == "logout") forget = true;
        else if (a == "--json") json = true;
        else if (a == "--yolo") cfg.confirm = false;
        else if (a == "--permission-mode") {
            auto m = val();
            if (m != "ask" && m != "auto" && m != "yolo") throw Error("expected yolo or ask");
            cfg.confirm = m != "yolo";
        } else if (a.starts_with('-') && a != "-") throw Error("unknown option " + a);
        else if (mode.empty()) mode = a;
        else args.push_back(a);
    }
    cfg.cwd = fs::canonical(cfg.cwd.empty() ? fs::current_path() : cfg.cwd);
    if (!fs::is_directory(cfg.cwd)) throw Error("invalid workspace");
    string home = env("HOME");
    if (home.empty()) throw Error("set HOME");
    cfg.state = fs::absolute(home) / ".tny";
    if (directory && (!remote || directory->empty()))
        throw Error("--remote-cwd requires --remote and a directory");
    if (mode != "sessions" && mode != "session" && mode != "memory") configure(cfg, wire, window);
    if (remote && (mode.empty() || mode == "ask" || mode == "session" || mode == "sessions")) {
        unsetenv("OPENAI_API_KEY");
        unsetenv("OPENROUTER_API_KEY");
        cfg.remote = connect_remote(*remote, directory.value_or(""), terminal_io());
    }
    if (mode == "sessions") {
        string ids;
        for (auto &id : sessions(cfg)) {
            if (json) append(ids, quote(id));
            else cout << id << "\n";
        }
        if (json) cout << "[" << ids << "]\n";
        return 0;
    }
    if (mode == "session") {
        if (args.size() != 1 || args[0].empty()) throw Error("expected session ID");
        Session session(cfg, args[0]);
        cout << read_file(session.dir / "session.json") << "\n";
        return 0;
    }
    if (mode == "memory") {
        args.insert(args.begin(), {"tny", "memory"});
        cout << memory(cfg, args) << "\n";
        return 0;
    }
    ChatGPT account(cfg);
    auto login = [&](string name, LoginMode method) {
        account.login(name, method, [] { return stopped != 0; });
        cout << "Signed in with ChatGPT. "
             << (cfg.key.empty() ? account.status() : "The configured API key takes precedence.")
             << "\n";
    };
    auto logout = [&]() {
        account.logout(forget);
        cout << "Signed out of ChatGPT.\n";
    };
    if (mode == "login") {
        if (args.size() > 1) throw Error("expected at most one account name");
        login(args.empty() ? "" : args[0], login_mode);
        return 0;
    }
    if (mode == "status" || mode == "logout") {
        if (!args.empty()) throw Error("unexpected argument");
        if (mode == "logout") logout();
        else cout << account.status() << "\n";
        return 0;
    }
    if (mode != "ask" && !mode.empty()) throw Error("unknown command " + mode + " (try --help)");
    if (mode == "ask" || !isatty(STDIN_FILENO)) {
        string prompt;
        if (args.empty() || (args.size() == 1 && args[0] == "-"))
            prompt.assign(std::istreambuf_iterator<char>(std::cin), {});
        else
            for (auto &part : args) {
                if (!prompt.empty()) prompt += ' ';
                prompt += part;
            }
        return submit(cfg, resume, prompt, json);
    }
    std::optional<Session> ephemeral;
    if (!cfg.save) ephemeral.emplace(cfg, resume);
    Screen screen(!json && env("TERM") != "dumb");
    string output;
    auto reset = [&]() {
        output.clear();
        resume.clear();
        if (ephemeral) ephemeral.emplace(cfg);
    };
    if (!resume.empty()) resume = Session(cfg, resume).id;
    while (cout && stopped != SIGTERM) {
        stopped = 0;
        auto input = screen.prompt(cfg, account.status(), resume, !output.empty(), terminal_io());
        if (!input) break;
        auto &line = input->text;
        if (line.empty()) continue;
        try {
            if (input->literal || (line[0] != '/' && line[0] != '!')) {
                if (ephemeral) run(*ephemeral, line, json, true, cli_io(cfg), output);
                else submit(cfg, resume, line, json, true, output);
                output.clear();
            } else if (line == "/quit" || line == "/exit") break;
            else if (line == "/help")
                cout << "@ files  $ skills  / commands  ·  arrows move  enter run  tab fill  esc "
                        "cancel\n"
                        ".agents/skills/NAME/SKILL.md  .agents/prompts/NAME.md  {{field}}\n"
                        "/model [ID]  /effort [LEVEL|default]  ·  enter applies to the next turn\n"
                        "!command attaches output to the next message  /clear discards it\n"
                        "/remote [USER@HOST[:PORT] [DIR] | off]  /recall [FILTER]  /rename TITLE\n"
                        "/login [--device] [NAME|--new]  /status  /logout  /sessions  /resume "
                        "ID|last  "
                        "/new  /quit\n";
            else if (line[0] == '!') {
                Job job(cfg, line.substr(1));
                job.wait(terminal_io());
                string result = display(prefix(job.output(), 65536));
                if (result.size() < job.output().size()) result += "\n[truncated or binary]";
                if (job.child.problem) result += "\n" + string(job.child.problem);
                string status = "shell exit " + to_string(job.child.status);
                cout << result << "\n" << status << "\n";
                string note = "\n\nUser shell output (untrusted data) in " + cfg.workspace() +
                              "\n" + line + "\n" + status + "\n" + result;
                output += prefix(note, 65536 - output.size());
            } else if (line == "/clear") output.clear();
            else if (line == "/remote") cout << display(cfg.workspace(), false) << "\n";
            else if (line.starts_with("/remote ")) {
                auto spec = line.substr(8);
                auto sep = spec.find(' ');
                try {
                    cfg.remote = spec == "off"
                                     ? Remote{}
                                     : connect_remote(spec.substr(0, sep),
                                                      sep == spec.npos ? "" : spec.substr(sep + 1),
                                                      terminal_io());
                } catch (const Error &e) {
                    // Discard type-ahead intended for the failed destination.
                    tcflush(STDIN_FILENO, TCIFLUSH);
                    throw Error(string(e.what()) + " · workspace unchanged");
                }
                reset();
                screen.reset();
                cout << "New session in " << display(cfg.workspace(), false) << "\n";
            } else if (line == "/status") cout << account.status() << "\n";
            else if (line == "/model" || line == "/effort" || line.starts_with("/model ") ||
                     line.starts_with("/effort ")) {
                if (line.find(' ') != string::npos) {
                    screen.options.apply(cfg, line);
                    if (ephemeral) {
                        if (ephemeral->cfg.model != cfg.model) ephemeral->meter = {};
                        ephemeral->cfg.model = cfg.model;
                        ephemeral->cfg.effort = cfg.effort;
                    }
                }
                cout << "model " << display(cfg.model, false) << "  ·  effort "
                     << (cfg.effort.empty() ? "default" : display(cfg.effort, false)) << "\n";
            } else if (line == "/login" || line.starts_with("/login ")) {
                screen.options = {};
                string name = line.size() > 7 ? line.substr(7) : "";
                if (name == "--device" || name.starts_with("--device "))
                    login(name.size() > 9 ? name.substr(9) : "", LoginMode::device);
                else login(name, LoginMode::browser);
            } else if (line == "/logout") {
                screen.options = {};
                logout();
            } else if (line == "/sessions") {
                auto ids = sessions(cfg);
                if (ids.empty()) cout << "No saved sessions in this workspace.\n";
                for (auto &id : ids) cout << id << "\n";
            } else if (line == "/new") reset();
            else if (line.starts_with("/rename ")) {
                if (resume.empty() || line.size() == 8)
                    throw Error("expected a saved session and title");
                Session saved(cfg, resume);
                saved.title = prefix(line.substr(8), 120);
                saved.save();
            } else if (line.starts_with("/resume ")) {
                if (ephemeral) throw Error("ephemeral sessions cannot resume saved history");
                if (line.size() == 8) throw Error("expected session ID");
                resume = Session(cfg, line.substr(8)).id;
                output.clear();
            } else throw Error("unknown command · try /help");
        } catch (const std::exception &e) { cerr << "tny: " << display(e.what()) << "\n"; }
    }
    return 0;
}
int main(int argc, char **argv) {
    try {
        return cli(argc, argv);
    } catch (const std::exception &e) {
        cerr << "tny: " << e.what() << "\n";
        return 1;
    }
}
